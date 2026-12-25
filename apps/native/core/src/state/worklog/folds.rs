//! Which replies a folded turn keeps on screen. Port of `turnFoldReplies.ts`.
use super::activity::pattern;
use regex::Regex;
use rs3_wire::generated::{OrchestrationV2TurnItem as TurnItem, OrchestrationV2TurnItemAssistantMessageDelivery as Delivery, OrchestrationV2TurnItemAssistantMessagePhase as Phase};
use std::collections::HashSet;

/// One settled turn in order, reduced to what decides.
pub enum Reply<'a> {
    Assistant { id: &'a str, text: &'a str, phase: Option<&'a Phase>, delivery: Option<&'a Delivery> },
    Steer,
    /// A run a subagent's result started begins here.
    Wake,
    Answer,
    /// The agent asked for something and waited.
    Pause,
    Reasoning,
    Work(Option<&'a str>),
}

pattern!(RICH, r"(?m)(?:^#{1,6}\s+\S|^```|^\|.+\|\s*$)");
pattern!(LIST_ITEM, r"(?m)^\s*(?:[-*+]|\d+\.)\s+\S");
pattern!(QUESTION_TOOL, r"(?i)(?:^|[\s._:/-])(?:askuserquestion|ask_question)$");
pattern!(PAUSE_TOOL, r"(?i)(?:^|[\s._:/-])(?:askuserquestion|ask_question|request_secret)$");
pattern!(HOUSEKEEPING_TOOL, r"(?i)(?:^|[._:/-])(?:watch_pull_request|unwatch_pull_request|link_pull_requests?|link_issue|rs3_background_wait|taskstop|manage_task|rs3_preview_close|preview_close|device_close|rs3_thread_organize)$");
pattern!(NARRATION, r"(?i)^(?:now )?(?:let me|i(?:['’]ll| will| am|['’]m) (?:now |going to )?(?:check|read|look|inspect|run|search|edit|update|fix|test|verify|start|open|create|write|build|investigate|fetch|pull|push|commit|wait|watch|review|compare|trace|find|grep|scan|query|continue|proceed|try|clean|kill|stop)|i(?:['’]m| am) (?:now |still |currently )?(?:checking|reading|looking|inspecting|running|searching|editing|updating|fixing|testing|verifying|starting|opening|creating|writing|building|investigating|fetching|pulling|pushing|committing|waiting|watching|reviewing|comparing|tracing|finding|grepping|scanning|querying|continuing|proceeding|trying|cleaning|killing|stopping))\b");
pattern!(ANSWER_OPENER, r"(?i)^(?:now )?let me\s+(?:just |briefly )?(?:take a (?:moment|second) to )?(?:know|be (?:clear|honest|direct|upfront|explicit)|summari[sz]e|explain|clarify|recap|answer|restate|reiterate)\b");

const MAX_HOUSEKEEPING: usize = 4;
const MAX_WORK_AFTER_LONG_ANSWER: usize = 1;
const MIN_ANSWER: usize = 180;
const LONG_ANSWER: usize = 400;

/// JavaScript counts UTF-16 units.
fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

fn is_narration(text: &str) -> bool {
    length(text) < 320 && !text.contains("\n\n") && !RICH.is_match(text) && !LIST_ITEM.is_match(text) && NARRATION.is_match(text.trim()) && !ANSWER_OPENER.is_match(text.trim())
}

/// A short sign-off with no headings, code, tables or real list.
fn is_thin(text: &str) -> bool {
    length(text) <= 260 && !RICH.is_match(text) && LIST_ITEM.find_iter(text).count() < 2
}

fn is_substantive(text: &str) -> bool {
    length(text.trim()) >= 120 && !is_narration(text.trim())
}

/// How an item other than a reply counts between two replies.
pub fn other(item: &TurnItem) -> Reply<'_> {
    match item {
        TurnItem::Reasoning(_) => Reply::Reasoning,
        TurnItem::UserInputRequest(_) | TurnItem::ApprovalRequest(_) | TurnItem::SecretRequest(_) | TurnItem::LinkRequest(_) | TurnItem::FeedbackRequest(_) | TurnItem::HandoffRequest(_) => Reply::Pause,
        TurnItem::DynamicTool(item) => Reply::Work(item.tool_name.as_deref()),
        _ => Reply::Work(None),
    }
}

fn is_async(reply: &Reply) -> bool {
    matches!(reply, Reply::Assistant { delivery: Some(Delivery::Async), .. })
}

fn is_tool(reply: &Reply, pattern: &Regex) -> bool {
    matches!(reply, Reply::Work(Some(name)) if pattern.is_match(name))
}

/// The reply reached by walking back past reasoning and whatever `skip` accepts.
fn before<'a>(replies: &[Reply<'a>], index: usize, mut skip: impl FnMut(&Reply<'a>) -> bool) -> Option<(&'a str, &'a str, Option<&'a Phase>)> {
    for reply in replies[..index].iter().rev() {
        if matches!(reply, Reply::Reasoning) || skip(reply) {
            continue;
        }
        return if let Reply::Assistant { id, text, phase, .. } = reply { Some((id, text, *phase)) } else { None };
    }
    None
}

/// The replies a folded turn shows besides its last one.
pub fn retained<'a>(replies: &[Reply<'a>]) -> HashSet<&'a str> {
    let mut kept = HashSet::new();
    let is_comment = |phase: Option<&Phase>| phase == Some(&Phase::Commentary);
    for (index, reply) in replies.iter().enumerate() {
        match reply {
            Reply::Assistant { id, delivery: Some(Delivery::Async), .. } => drop(kept.insert(*id)),
            Reply::Answer => {
                let asked = before(replies, index, |skipped| is_async(skipped) || is_tool(skipped, &QUESTION_TOOL));
                kept.extend(asked.filter(|(.., phase)| !is_comment(*phase)).map(|(id, ..)| id));
            }
            Reply::Steer => {
                let mut paused = false;
                let steered = before(replies, index, |skipped| {
                    let pause = matches!(skipped, Reply::Pause | Reply::Answer) || is_tool(skipped, &PAUSE_TOOL);
                    paused |= pause;
                    pause || is_async(skipped)
                });
                kept.extend(steered.filter(|(_, text, phase)| !is_comment(*phase) && (paused || is_substantive(text))).map(|(id, ..)| id));
            }
            Reply::Wake => kept.extend(before(replies, index, is_async).filter(|(_, text, phase)| !is_comment(*phase) && is_substantive(text)).map(|(id, ..)| id)),
            _ => {}
        }
    }
    let Some(last) = replies.iter().rposition(|reply| matches!(reply, Reply::Assistant { .. }) && !is_async(reply)) else { return kept };
    let Reply::Assistant { text: ending, .. } = &replies[last] else { return kept };
    let ending = ending.trim();
    if !is_thin(ending) {
        return kept;
    }
    let (mut chores, mut work) = (0, 0);
    let answer = before(replies, last, |skipped| match skipped {
        Reply::Wake => true,
        Reply::Assistant { text, .. } => is_async(skipped) || length(text.trim()) < MIN_ANSWER,
        _ if is_tool(skipped, &HOUSEKEEPING_TOOL) => {
            chores += 1;
            chores <= MAX_HOUSEKEEPING
        }
        Reply::Work(_) => {
            work += 1;
            work <= MAX_WORK_AFTER_LONG_ANSWER
        }
        _ => false,
    });
    if let Some((id, text, None)) = answer {
        let text = text.trim();
        let is_long = work == 0 || length(text) >= LONG_ANSWER;
        if is_long && length(text) as f64 >= length(ending) as f64 * 1.5 && !is_narration(text) {
            kept.insert(id);
        }
    }
    kept
}
