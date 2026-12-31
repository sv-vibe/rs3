//! Threads that move to another node of the group. Ports `state/threadHandoff.ts` and
//! `handoffRequest.ts` of `packages/client-runtime`.
use rs3_wire::generated::{
    HandoffStatus, OrchestrationV2ThreadHandoff as Handoff, OrchestrationV2ThreadHandoffDeparted as Departed, OrchestrationV2ThreadHandoffProgress as Progress,
    OrchestrationV2TurnItemHandoffRequest as Request, ThreadHandoffOption as Choice,
};

/// Why the copy left behind takes no messages once the move is under way.
pub fn closed(handoff: Option<&Handoff>) -> Option<String> {
    match handoff? {
        Handoff::Departing(handoff) => Some(format!("Moving to {}", handoff.label)),
        Handoff::Departed(handoff) if handoff.returning == Some(true) => Some(format!("Coming back from {}", handoff.label)),
        Handoff::Departed(handoff) => Some(format!("Continues on {}", handoff.label)),
        _ => None,
    }
}

/// The node a move starts on before the user picks: the one preferred, also when it cannot take
/// the thread, so its reason shows; else the only one that can. Otherwise the choice stays blank.
pub fn target<'a>(choices: &'a [Choice], preferred: Option<&str>) -> Option<&'a Choice> {
    let mut able = choices.iter().filter(|choice| choice.reason.is_none());
    let only = able.next().filter(|_| able.next().is_none());
    choices.iter().find(|choice| Some(choice.environment_id.as_str()) == preferred).or(only)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tone {
    Info,
    Warning,
    Error,
}

/// What a thread says about its own move.
#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub tone: Tone,
    pub title: String,
    pub text: Option<String>,
}

/// None for a state this build does not know.
pub fn notice(handoff: &Handoff) -> Option<Notice> {
    let notice = |tone, title, text: Option<String>| Some(Notice { tone, title, text });
    match handoff {
        Handoff::Pending(handoff) => {
            notice(Tone::Info, format!("Moves to {} after this turn", handoff.label), Some("Sending a message keeps it here instead.".into()))
        }
        Handoff::Departing(handoff) => {
            let confirms = handoff.confirming_import == Some(true);
            let text = handoff.problem.clone().or_else(|| confirms.then(|| format!("Waiting for {} to confirm that the thread arrived.", handoff.label)));
            notice(if handoff.problem.is_some() { Tone::Warning } else { Tone::Info }, format!("Moving to {}…", handoff.label), text)
        }
        Handoff::Departed(handoff) => Some(departed(handoff)),
        Handoff::Failed(handoff) => notice(Tone::Error, format!("Could not move to {}", handoff.label), Some(handoff.last_error.clone())),
        _ => None,
    }
}

fn departed(Departed { label, progress, returning, .. }: &Departed) -> Notice {
    let is_away = *progress == Some(Progress::Unreachable);
    if *returning == Some(true) {
        let text = if is_away { format!("{label} does not answer. The thread returns once it does.") } else { "It returns when its turn there ends.".into() };
        return Notice { tone: if is_away { Tone::Warning } else { Tone::Info }, title: format!("Coming back from {label}"), text: Some(text) };
    }
    let moved = "The thread moved there.";
    let (tone, title, text) = match progress {
        Some(Progress::Running) => (Tone::Info, format!("Running on {label}"), moved),
        Some(Progress::WaitingForUser) => (Tone::Warning, format!("Waiting for you on {label}"), moved),
        Some(Progress::Finished) => (Tone::Info, format!("Finished on {label}"), moved),
        Some(Progress::Unreachable) => (Tone::Warning, format!("{label} does not answer"), "The thread moved there, so how it is doing is not known."),
        _ => (Tone::Info, format!("Continues on {label}"), moved),
    };
    Notice { tone, title, text: Some(text.into()) }
}

/// Whether only giving up on the other node brings the thread back here: it does not answer, also not
/// to say whether the thread arrived. A move that goes well waits for that answer too.
pub fn needs_abandon(handoff: &Handoff) -> bool {
    match handoff {
        Handoff::Departing(handoff) => handoff.confirming_import == Some(true) && handoff.problem.is_some(),
        Handoff::Departed(handoff) => handoff.progress == Some(Progress::Unreachable),
        _ => false,
    }
}

/// Whether the server wrote this message where a thread that moved picks up. It is for the agent.
pub fn is_arrival(message_id: &str, is_linked: bool) -> bool {
    let is_key = |key: &str| !key.is_empty() && key.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    is_linked && message_id.strip_prefix("thread:import:").and_then(|rest| rest.strip_suffix(":continue")).is_some_and(is_key)
}

/// Where the copy `from` continues, as `<environment>/<thread>`. While a thread is taken back both
/// copies can briefly say that they moved to each other: then neither one leads anywhere.
pub fn continuation(from: &str, handoff: Option<&Handoff>, back: impl FnOnce(&str) -> Option<Handoff>) -> Option<String> {
    let Some(Handoff::Departed(gone)) = handoff else { return None };
    let there = format!("{}/{}", gone.environment_id, gone.thread_id);
    let returns = matches!(back(&there), Some(Handoff::Departed(back)) if format!("{}/{}", back.environment_id, back.thread_id) == from);
    (!returns).then_some(there)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Answer {
    Accepted,
    Failed,
    Declined,
}

/// How an agent's request to move its thread shows in the conversation.
#[derive(Clone, Debug, PartialEq)]
pub enum Shown {
    Pending,
    /// Inherited by a fork: only the thread that asked can move.
    Elsewhere(&'static str),
    Answered { answer: Answer, label: String, detail: Option<String> },
}

pub fn shown(request: &Request, is_own: bool) -> Shown {
    let node = request.accepted_label.as_deref().unwrap_or("another node");
    let declined = |label: &str| Shown::Answered { answer: Answer::Declined, label: label.into(), detail: None };
    match &request.handoff_status {
        HandoffStatus::Pending if is_own => Shown::Pending,
        HandoffStatus::Pending => Shown::Elsewhere("Waiting in the original thread"),
        HandoffStatus::Accepted => match &request.failure {
            None => Shown::Answered { answer: Answer::Accepted, label: format!("Accepted for {node}"), detail: None },
            Some(failure) => Shown::Answered { answer: Answer::Failed, label: format!("Could not move to {node}"), detail: Some(failure.clone()) },
        },
        HandoffStatus::Declined => declined("Declined"),
        _ => declined("Closed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn read<T: serde::de::DeserializeOwned>(value: &Value) -> T {
        serde_json::from_value(value.clone()).unwrap()
    }

    #[test]
    #[ignore = "generate RS3_NODES_CASES with conformance/nodes.mjs"]
    fn moves_match_web() {
        let cases: Value = serde_json::from_slice(&std::fs::read(std::env::var("RS3_NODES_CASES").unwrap()).unwrap()).unwrap();
        let all = |name: &str| cases[name].as_array().unwrap().iter();
        for case in all("moves") {
            let handoff: Option<Handoff> = read(&case["handoff"]);
            assert_eq!(json!(closed(handoff.as_ref())), case["closed"], "{case}");
            let told = handoff.as_ref().map(|handoff| {
                let notice = notice(handoff).unwrap();
                json!({ "tone": format!("{:?}", notice.tone).to_lowercase(), "title": notice.title, "description": notice.text })
            });
            assert_eq!(json!(told), case["notice"], "{case}");
            assert_eq!(handoff.as_ref().is_some_and(needs_abandon), case["abandon"] == true, "{case}");
            let from = format!("{}/{}", case["from"]["environmentId"].as_str().unwrap(), case["from"]["threadId"].as_str().unwrap());
            assert_eq!(json!(continuation(&from, handoff.as_ref(), |_| read(&case["back"]))), case["there"], "{case}");
        }
        for case in all("arrivals") {
            assert_eq!(is_arrival(case["id"].as_str().unwrap(), case["linked"] == true), case["arrival"] == true, "{case}");
        }
        for case in all("targets") {
            let target = target(&read::<Vec<Choice>>(&case["options"]), case["preferred"].as_str()).map(|choice| choice.environment_id.clone());
            assert_eq!(json!(target), case["target"], "{case}");
        }
        for case in all("requests") {
            let mut request = json!({ "id": "i", "threadId": "t", "ordinal": 1, "status": "completed", "type": "handoff_request" });
            for key in ["completedAt", "nativeItemRef", "nodeId", "parentItemId", "providerThreadId", "providerTurnId", "runId", "startedAt", "title"] {
                request[key] = Value::Null;
            }
            request["updatedAt"] = json!("2026-12-31T10:00:00.000Z");
            request.as_object_mut().unwrap().extend(case["request"].as_object().unwrap().clone());
            let display = match shown(&read(&request), case["visibility"] == "local") {
                Shown::Pending => json!({ "kind": "pending" }),
                Shown::Elsewhere(label) => json!({ "kind": "pending-elsewhere", "label": label }),
                Shown::Answered { answer, label, detail } => json!({ "kind": "answered", "outcome": format!("{answer:?}").to_lowercase(), "label": label, "detail": detail }),
            };
            assert_eq!(display, case["display"], "{case}");
        }
    }
}
