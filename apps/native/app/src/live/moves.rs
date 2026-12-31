//! Moving threads between the nodes of a group, and how busy those nodes are.
use super::{Live, Remote, commands::describe};
use futures::{channel::mpsc::{UnboundedReceiver, unbounded}};
use crate::model::{Link, split};
use gpui_kit::{App, AppContext as _, SharedString, Task};
use rs3_core::{moves, net::CallError};
use rs3_wire::{
    Rpc,
    generated::{
        NodeLoadReading, NodeLoadsReadError, NodeLoadsReadErrorNodeLoadsReadErrorReason as LoadsReason, NodeLoadsReadInput, OrchestrationV2ThreadHandoff as Handoff,
        OrchestrationV2ThreadHandoffProgress as Progress, ThreadHandoffCancelInput, ThreadHandoffErrorReason as Reason, ThreadHandoffOptions as Options,
        ThreadHandoffOptionsError as MoveError, ThreadHandoffOptionsInput, ThreadHandoffStartInput, ThreadHandoffStartInputRequired, ThreadHandoffTakeBackInput,
    },
    methods::{NodeLoadsRead, ThreadHandoffCancel, ThreadHandoffOptions, ThreadHandoffStart, ThreadHandoffTakeBack},
};
use std::{sync::Arc, time::Duration};
use tokio::time::timeout;

const ANSWER_LIMIT: Duration = Duration::from_secs(60);
/// A node answers for the others within a few seconds, so a longer silence is a lost answer.
const LOADS_LIMIT: Duration = Duration::from_secs(30);

/// One answer about the load of a group.
pub enum Loads {
    Node(Box<NodeLoadReading>),
    /// The environment is in no group.
    Alone,
    Failed(SharedString),
}

/// Why a move was not done, in words for the user.
pub struct Refused {
    pub text: SharedString,
    pub reason: Option<Reason>,
}

impl From<String> for Refused {
    fn from(text: String) -> Self {
        Self { text: text.into(), reason: None }
    }
}

async fn call<R>(remote: Arc<Remote>, input: R::Input) -> Result<R::Output, Refused>
where
    R: Rpc<Input: Send + Sync, Output: Send, Error = MoveError> + 'static,
{
    match timeout(ANSWER_LIMIT, remote.environment.call::<R>(&input)).await {
        Ok(Ok(answer)) => Ok(answer),
        Ok(Err(error)) => {
            let reason = if let CallError::Failed(MoveError::ThreadHandoffError(error)) = &error { Some(error.reason.clone()) } else { None };
            Err(Refused { reason, ..describe(&error).into() })
        }
        Err(_) => Err("The server did not answer.".to_owned().into()),
    }
}

impl Live {
    fn ask_to_move<R>(&self, key: &str, input: R::Input, cx: &App) -> Task<Result<R::Output, Refused>>
    where
        R: Rpc<Input: Send + Sync + 'static, Output: Send, Error = MoveError> + 'static,
    {
        let Some(remote) = self.remote(key) else { return Task::ready(Err("The environment is not connected.".to_owned().into())) };
        let work = self.runtime.spawn(call::<R>(remote, input));
        cx.background_spawn(async move { work.await.unwrap_or_else(|error| Err(error.to_string().into())) })
    }

    /// Where the thread is in a move to another node.
    pub fn handoff(&self, key: &str) -> Option<Handoff> {
        match self.remote(key)?.listed(split(key).1) {
            Some(shell) => shell.handoff,
            None => self.projection(key, |records| records.thread.handoff.clone()).flatten(),
        }
    }

    /// The copy that a move leaves behind is history: nothing on it can be sent, rewound or answered.
    pub fn is_closed(&self, key: &str) -> bool {
        moves::closed(self.handoff(key).as_ref()).is_some()
    }

    /// Whether the thread's machine has other nodes to go to and this client may move its threads.
    pub fn has_nodes(&self, key: &str) -> bool {
        self.may_operate(key) && self.remote(key).is_some_and(|remote| remote.facts.lock().unwrap().has_nodes)
    }

    /// Where a thread that moved away continues, if this app knows that node.
    pub fn continues_at(&self, key: &str, cx: &App) -> Option<SharedString> {
        let there = moves::continuation(key, self.handoff(key).as_ref(), |there| self.handoff(there))?;
        self.model.read(cx).knows(&there).then(|| there.into())
    }

    /// The copy that a thread left behind leads to where it continues, if this app sees it there and
    /// both nodes answer. Otherwise the copy has something to say itself.
    pub fn leads_to(&self, key: &str, cx: &App) -> Option<SharedString> {
        if matches!(self.handoff(key)?, Handoff::Departed(gone) if gone.progress == Some(Progress::Unreachable)) {
            return None;
        }
        let there = self.continues_at(key, cx)?;
        let model = self.model.read(cx);
        (model.environment(&there).is_some_and(|known| known.link == Link::Connected) && model.thread(&there).is_some()).then_some(there)
    }

    /// Changes when what keeps the thread from moving may have, such as a background task's end.
    pub fn move_stamp(&self, key: &str) -> String {
        let shell = self.remote(key).and_then(|remote| remote.listed(split(key).1));
        shell.map_or(String::new(), |shell| format!("{:?} {:?} {:?} {:?}", shell.status, shell.pending_background_tasks.as_ref().map(Vec::len), shell.running_subagent_count, shell.worktree_path))
    }

    pub fn move_options(&self, key: &str, cx: &App) -> Task<Result<Options, Refused>> {
        self.ask_to_move::<ThreadHandoffOptions>(key, ThreadHandoffOptionsInput { thread_id: split(key).1.into() }, cx)
    }

    /// `request` is the agent's, when the move answers one.
    pub fn start_move(&self, key: &str, node: &str, request: Option<&str>, cx: &App) -> Task<Result<(), Refused>> {
        let input = ThreadHandoffStartInputRequired { environment_id: node.into(), thread_id: split(key).1.into() };
        let input = ThreadHandoffStartInput { turn_item_id: request.map(Into::into), ..input.into() };
        done(self.ask_to_move::<ThreadHandoffStart>(key, input, cx), cx)
    }

    /// Declines `request`. Without one it ends a move that is still waiting, or clears the failed `handoff`.
    pub fn cancel_move(&self, key: &str, request: Option<&str>, handoff: Option<&str>, cx: &App) -> Task<Result<(), Refused>> {
        let input = ThreadHandoffCancelInput { turn_item_id: request.map(Into::into), handoff_id: handoff.map(Into::into), ..ThreadHandoffCancelInput::new(split(key).1) };
        done(self.ask_to_move::<ThreadHandoffCancel>(key, input, cx), cx)
    }

    /// With `abandon` the old copy goes on as it is, without what happened on the other node. That
    /// also ends a move that waits to hear whether the thread arrived.
    pub fn bring_back(&self, key: &str, abandon: bool, cx: &App) -> Task<Result<(), Refused>> {
        let input = ThreadHandoffTakeBackInput { abandon: abandon.then_some(true), ..ThreadHandoffTakeBackInput::new(split(key).1) };
        done(self.ask_to_move::<ThreadHandoffTakeBack>(key, input, cx), cx)
    }

    /// Reads the load of the environment's group. The task ends with the receiver.
    pub fn loads(&self, environment: &str, input: NodeLoadsReadInput) -> UnboundedReceiver<Loads> {
        let (tell, heard) = unbounded();
        let Some(remote) = self.remote(&format!("{environment}/")) else { return heard };
        self.runtime.spawn(async move {
            let read = async {
                let mut readings = remote.environment.stream::<NodeLoadsRead>(&input)?;
                while let Some(reading) = readings.next().await {
                    if tell.unbounded_send(Loads::Node(Box::new(reading?))).is_err() {
                        break;
                    }
                }
                Ok::<_, CallError<NodeLoadsReadError>>(())
            };
            let _ = match timeout(LOADS_LIMIT, read).await {
                Ok(Ok(())) => return,
                Ok(Err(CallError::Failed(NodeLoadsReadError::NodeLoadsReadError(error)))) if error.reason == LoadsReason::NoGroup => tell.unbounded_send(Loads::Alone),
                Ok(Err(error)) => tell.unbounded_send(Loads::Failed(describe(&error).into())),
                Err(_) => tell.unbounded_send(Loads::Failed("The server took too long to answer.".into())),
            };
        });
        heard
    }
}

fn done<T: Send + 'static>(task: Task<Result<T, Refused>>, cx: &App) -> Task<Result<(), Refused>> {
    cx.background_spawn(async move { task.await.map(|_| ()) })
}
