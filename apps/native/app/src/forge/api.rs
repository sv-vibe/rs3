//! Requests to a server from the forge pages, as tasks on the UI thread.
use crate::live::{Live, describe};
use gpui_kit::{App, AppContext as _, Entity, SharedString, Task};
use rs3_core::{forge::list::Row, net::PullRequestDiff};
use rs3_wire::Rpc;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

pub type Answer<T> = Result<T, SharedString>;

/// A merge request, and the environment that reads it.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub environment: SharedString,
    pub project: String,
    pub host: String,
    pub repository: String,
    pub number: i64,
}

impl Target {
    pub fn of(row: &Row) -> Self {
        let entry = &row.entry;
        Self { environment: row.environment.clone().into(), project: entry.project_id.clone(), host: entry.host.clone(), repository: entry.repository.clone(), number: entry.number }
    }

    /// The input of a request about it, with what `more` adds.
    pub fn with(&self, more: Value) -> Value {
        merge(json!({ "projectId": self.project, "host": self.host, "repository": self.repository, "number": self.number }), more)
    }

    /// Names it in this machine's saved data.
    pub fn key(&self) -> String {
        format!("{} {} {} {}", self.environment, self.host.to_lowercase(), self.repository.to_lowercase(), self.number)
    }
}

/// An issue, and the environment that reads it.
#[derive(Clone, Debug, PartialEq)]
pub struct IssueTarget {
    pub environment: SharedString,
    pub project: String,
    pub tracker: String,
    pub host: String,
    pub scope: String,
    pub key: String,
}

impl IssueTarget {
    pub fn with(&self, more: Value) -> Value {
        merge(json!({ "projectId": self.project, "tracker": self.tracker, "host": self.host, "scope": self.scope, "key": self.key }), more)
    }
}

pub fn merge(mut value: Value, more: Value) -> Value {
    if let (Some(value), Value::Object(more)) = (value.as_object_mut(), more) {
        value.extend(more);
    }
    value
}

fn run<T: Send + 'static>(live: &Entity<Live>, work: impl Future<Output = Answer<T>> + Send + 'static, cx: &App) -> Task<Answer<T>> {
    let work = live.read(cx).runtime().spawn(work);
    cx.background_spawn(async move { work.await.unwrap_or_else(|error| Err(error.to_string().into())) })
}

const OFFLINE: &str = "This environment is not connected.";

/// Asks a server once. Dropping the task forgets the answer.
pub fn ask<M>(live: &Entity<Live>, environment: &str, input: Value, cx: &App) -> Task<Answer<M::Output>>
where
    M: Rpc + 'static,
    M::Input: DeserializeOwned + Send + Sync,
    M::Output: Send,
    M::Error: Send + serde::Serialize,
{
    let Some(remote) = live.read(cx).remote(&format!("{environment}/")) else { return Task::ready(Err(OFFLINE.into())) };
    let input = match serde_json::from_value::<M::Input>(input) {
        Ok(input) => input,
        Err(error) => return Task::ready(Err(error.to_string().into())),
    };
    run(live, async move { remote.environment.call::<M>(&input).await.map_err(|error| describe(&error).into()) }, cx)
}

pub fn diff(live: &Entity<Live>, target: &Target, head: Option<String>, more: Value, cx: &App) -> Task<Answer<PullRequestDiff>> {
    let Some(remote) = live.read(cx).remote(&format!("{}/", target.environment)) else { return Task::ready(Err(OFFLINE.into())) };
    let input = target.with(more);
    let reference = target.with(json!({}));
    run(live, async move {
        let result = remote.http.pull_request_diff(&input).await.map_err(|failure| SharedString::from(crate::live::explain(&failure)))?;
        // The diff response carries no SHA. Check the reference after reading each slice.
        if let Some(head) = head {
            let reference = serde_json::from_value(reference).map_err(|error| SharedString::from(error.to_string()))?;
            let detail = remote.environment.call::<rs3_wire::methods::PullRequestsDetail>(&reference).await.map_err(|error| SharedString::from(describe(&error)))?;
            if detail.head_sha.as_ref() != Some(&head) {
                return Err("The head changed while loading the diff. Refresh and load the new commits.".into());
            }
        }
        Ok(result)
    }, cx)
}

/// Sends a command, such as linking a thread.
pub fn command(live: &Entity<Live>, environment: &str, command: Value, cx: &App) -> Task<Answer<()>> {
    use crate::live::Outcome;
    let Some(remote) = live.read(cx).remote(&format!("{environment}/")) else { return Task::ready(Err(OFFLINE.into())) };
    run(
        live,
        async move {
            match remote.dispatch(command).await {
                Outcome::Done => Ok(()),
                Outcome::NotConnected => Err(OFFLINE.into()),
                Outcome::Unknown => Err("The connection dropped before this finished.".into()),
                Outcome::Refused(reason) => Err(reason.into()),
            }
        },
        cx,
    )
}

pub const UNCONFIRMED: &str = "The action may have succeeded. Refresh and check before trying again.";

/// Keep an unanswered write visible even if the user closed the page or restarted.
pub fn write<M>(live: &Entity<Live>, environment: &str, key: String, input: Value, window: &mut gpui_kit::Window, cx: &mut App) -> Option<Task<Answer<String>>>
where
    M: Rpc + 'static,
    M::Input: DeserializeOwned + Send + Sync,
    M::Output: Send,
    M::Error: Send + serde::Serialize,
{
    use super::widgets::{keep, kept};
    use gpui_kit::component::WindowExt as _;
    use rs3_core::net::CallError;

    #[derive(Default)]
    struct Pending(std::collections::HashSet<String>);
    impl gpui_kit::Global for Pending {}

    if cx.default_global::<Pending>().0.contains(&key) {
        super::widgets::told("Still waiting for the previous action", "", false, window, cx);
        return None;
    }
    let review = M::TAG == rs3_wire::methods::PullRequestsSubmitReview::TAG;
    if !kept(live, "unconfirmed", &key, cx).is_null() {
        let warning = if review {
            "Part of this review may already be posted. Check the activity and remove any comments or summary already posted before submitting again. This will not repeat the action."
        } else {
            "It may already have succeeded. Refresh and check before trying again. This will not repeat the action."
        };
        let live = live.clone();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (live, key) = (live.clone(), key.clone());
            dialog.title("Check the previous action").description(warning)
                .ok_text("I checked").show_cancel(true).on_ok(move |_, _, cx| {
                    keep(&live, "unconfirmed", key.clone(), Value::Null, cx);
                    true
                })
        });
        return None;
    }
    let Some(remote) = live.read(cx).remote(&format!("{environment}/")) else { return Some(Task::ready(Err(OFFLINE.into()))) };
    // GitLab posts each discussion, the summary and approval separately.
    let multipart = review && input["comments"].as_array().map_or(0, Vec::len)
        + usize::from(input["body"].as_str().is_some_and(|body| !body.trim().is_empty()))
        + usize::from(input["verdict"] == "approve") > 1;
    let input = match serde_json::from_value::<M::Input>(input) {
        Ok(input) => input,
        Err(error) => return Some(Task::ready(Err(error.to_string().into()))),
    };
    cx.default_global::<Pending>().0.insert(key.clone());
    keep(live, "unconfirmed", key.clone(), json!(true), cx);
    let work = live.read(cx).runtime().spawn(async move { remote.environment.call::<M>(&input).await });
    let live = live.clone();
    Some(cx.spawn(async move |cx| {
        let result = work.await;
        cx.update(|cx| cx.default_global::<Pending>().0.remove(&key));
        let answer = match result {
            Err(_) | Ok(Err(CallError::Lost | CallError::Unreadable(_) | CallError::Defect(_))) =>
                return Err(UNCONFIRMED.into()),
            Ok(Err(error @ CallError::Failed(_))) if multipart =>
                return Err(format!("{} Some comments may already be posted. Check the activity before trying again.", describe(&error)).into()),
            Ok(answer) => answer,
        };
        // Only the page that applied the success and updated its draft can clear the marker.
        if answer.is_err() {
            cx.update(|cx| keep(&live, "unconfirmed", key.clone(), Value::Null, cx));
        }
        answer.map(|_| key).map_err(|error| describe(&error).into())
    }))
}
