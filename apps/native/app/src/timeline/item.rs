//! What the timeline draws, line by line. `live` makes these off the UI thread; `Hash` tells which changed.
use gpui_kit::SharedString;
pub use rs3_core::state::worklog::Block;
use rs3_core::workspace::relations::Standing;
use rs3_wire::generated::OrchestrationV2TurnItem as TurnItem;
use std::{
    hash::{Hash, Hasher},
    ops::Deref,
    sync::Arc,
};

/// The text of a message: shared with the records, or its own copy while more is appended.
#[derive(Clone, Debug)]
pub enum Text {
    Shared(Arc<TurnItem>),
    Own(String),
}

impl Deref for Text {
    type Target = str;
    fn deref(&self) -> &str {
        match self {
            Text::Own(text) => text,
            Text::Shared(item) => match &**item {
                TurnItem::AssistantMessage(item) => &item.text,
                TurnItem::ProposedPlan(item) => &item.markdown,
                _ => "",
            },
        }
    }
}

impl Hash for Text {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // The view holds the shared item, so another one cannot get its address while this is shown.
        match self {
            Text::Shared(item) => (Arc::as_ptr(item) as usize, self.len()).hash(state),
            Text::Own(text) => text.hash(state),
        }
    }
}

impl PartialEq for Text {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

/// Something the reader opens and closes.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Fold {
    /// The work of a finished turn.
    Run(SharedString),
    /// The work of an attempt that was replaced.
    Attempt(SharedString),
    /// Steps shown as one line, or the subagents beyond the first few.
    Group(SharedString),
    /// What one step did.
    Step(SharedString),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Unavailable,
    /// A file on the server's machine, as a thread names it.
    File { thread: SharedString, path: SharedString },
    /// An image a tool returned.
    Output { thread: SharedString, item: SharedString, index: usize },
    /// An image on another host, loaded only when the user asks.
    Web(SharedString),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Picture {
    pub source: Source,
    pub name: SharedString,
    pub size: Option<(u32, u32)>,
    /// The file may not exist yet.
    pub pending: bool,
}

#[derive(Clone, Debug, PartialEq, Hash)]
pub struct User {
    pub message: SharedString,
    pub text: SharedString,
    /// Who sent it when it was not the user: an automation, another agent or rs3.
    pub author: Option<SharedString>,
    /// The thread of the agent that sent it.
    pub from: Option<SharedString>,
    /// "Steered", "Not read yet" and the like, and whether it says something went wrong.
    pub delivery: Option<(&'static str, bool)>,
    pub attachments: Vec<crate::model::Attachment>,
    pub at: i64,
    pub after_own: bool,
    pub before_own: bool,
    /// The responses it replies to.
    pub replies: Vec<rs3_core::cite::Replied>,
}

impl User {
    /// Whether only one line of it shows until it is opened: the user's own should be easy to find.
    pub fn folds(&self) -> bool {
        self.author.as_ref().is_some_and(|author| author != "rs3")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Hash)]
pub enum State {
    Running,
    Done,
    Failed,
}

/// A step's look when it is more than a plain one.
#[derive(Clone, Copy, Debug, PartialEq, Hash)]
pub enum Tone {
    Plain,
    Warning,
    Danger,
}

#[derive(Clone, Debug, PartialEq, Hash)]
pub enum Body {
    Closed,
    Open(Vec<Block>),
    Loading,
    Failed(SharedString),
}

#[derive(Clone, Debug, PartialEq, Hash)]
pub struct Step {
    pub diff: Option<SharedString>,
    pub fold: Fold,
    pub label: SharedString,
    pub question: bool,
    /// Shown dimmer after the label, such as the answer to a question.
    pub detail: SharedString,
    pub icon: &'static str,
    pub state: State,
    pub tone: Tone,
    pub at: i64,
    /// Whether opening it shows anything.
    pub opens: bool,
    pub body: Body,
    /// Belongs to an opened group.
    pub nested: bool,
    /// The thread the step made or wrote to.
    pub thread: Option<SharedString>,
    /// Where a tool's own images come from: the thread and the item that hold them.
    pub origin: (SharedString, SharedString),
}

#[derive(Clone, Copy, Debug, PartialEq, Hash)]
pub enum AgentState {
    Waiting,
    Running,
    Idle,
    Done,
    Failed,
    Stopped,
}

#[derive(Clone, Debug, PartialEq, Hash)]
pub struct Agent {
    pub title: SharedString,
    /// The node it runs on, when that is another one, and what is wrong there.
    pub elsewhere: Option<(SharedString, Option<Standing>)>,
    pub detail: SharedString,
    pub state: AgentState,
    pub started: Option<i64>,
    pub ended: Option<i64>,
    pub thread: Option<SharedString>,
}

/// Under the last reply of a turn.
#[derive(Clone, Debug, PartialEq, Hash)]
pub struct Meta {
    pub at: i64,
    /// Set when the reply did not end normally.
    pub status: Option<SharedString>,
    /// The turn to fork from, and the thread it is in.
    pub fork: Option<(SharedString, SharedString)>,
}

#[derive(Clone, Debug, PartialEq, Hash)]
pub enum Kind {
    User(User),
    Reply { text: Text, streaming: bool, meta: Option<Meta> },
    /// The buttons of a reply, below work that followed it.
    Meta { text: Text, meta: Meta },
    Plan { text: Text, streaming: bool },
    Step(Step),
    /// The header of a group of steps.
    Group { fold: Fold, label: SharedString, icon: &'static str, failed: bool, open: bool, at: i64 },
    /// The header of a turn's folded work. `failed` when that could not be loaded.
    Turn { fold: Fold, label: SharedString, open: bool, running: usize, loading: bool, failed: bool },
    /// The header of the running turn. The fold hides its steps.
    Working { since: i64, compacting: bool, fold: Option<(Fold, bool)>, running: usize },
    Thinking { label: SharedString, icon: &'static str, fold: Option<(Fold, bool)> },
    Pictures(Vec<Picture>),
    App { item: SharedString, label: SharedString },
    Divider { icon: &'static str, label: SharedString, detail: SharedString, failed: bool, thread: Option<(SharedString, &'static str)> },
    Agent(Agent),
    MoreAgents { fold: Fold, count: usize, open: bool },
    /// A thread the turn made, repeated under its answer.
    Created { title: SharedString, thread: SharedString },
    Problem { label: SharedString, text: SharedString, warning: bool, at: i64 },
    /// Turns missing above the next line.
    Gap(SharedString),
}

#[derive(Clone, Debug, PartialEq, Hash)]
pub struct Item {
    /// The same as long as the line shows the same thing.
    pub id: SharedString,
    pub kind: Kind,
    /// More steps follow directly.
    pub continues: bool,
}
