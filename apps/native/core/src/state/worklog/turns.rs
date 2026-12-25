//! Groups a thread's output by turn and decides what a finished turn folds away.
use super::{
    entry::Entry,
    folds::{self, Reply},
    is_steer,
    timeline::{Latest, Moment, elapsed, is_live, millis},
};
use crate::state::item::Item as _;
use rs3_wire::generated::{
    OrchestrationV2NotificationOutcome as Outcome, OrchestrationV2NotificationSource as Source, OrchestrationV2RunAttemptStatus as AttemptStatus,
    OrchestrationV2RunStatus as RunStatus, OrchestrationV2TurnItem as TurnItem, OrchestrationV2TurnItemAssistantMessageDelivery as Sent,
    OrchestrationV2TurnItemAssistantMessagePhase as Phase, OrchestrationV2TurnItemStatus as ItemStatus,
};
use std::collections::{BTreeMap, HashMap, HashSet};

pub const INLINE_AGENTS: usize = 3;

fn is_superseded(moment: &Moment) -> bool {
    moment.attempt.is_some_and(|attempt| attempt.status == AttemptStatus::Superseded)
}

fn is_async(item: &TurnItem) -> bool {
    matches!(item, TurnItem::AssistantMessage(item) if item.delivery == Some(Sent::Async))
}

/// The last reply of each turn, by message id.
pub fn final_replies<'a>(moments: &[Moment<'a>]) -> HashSet<&'a str> {
    let (mut last, mut prompt) = (HashMap::new(), 0);
    for moment in moments.iter().filter(|moment| moment.is_message()) {
        if moment.is_user() {
            prompt += 1;
        } else if !is_async(moment.item) {
            last.insert(moment.run().map_or(Err(prompt), Ok), moment.id);
        }
    }
    last.into_values().collect()
}

/// Replies of an attempt a steer cut short that still answer something.
pub fn superseded_replies(moments: &[Moment]) -> HashSet<usize> {
    let mut kept = HashSet::new();
    let mut last: HashMap<&str, usize> = HashMap::new();
    for (at, moment) in moments.iter().enumerate() {
        if matches!(&**moment.item, TurnItem::AssistantMessage(item) if item.phase == Some(Phase::FinalAnswer)) {
            kept.insert(at);
        }
        let is_output = moment.is_reply() || moment.work().is_some() && !moment.is_system_notice() && !moment.is_notification();
        let Some(attempt) = moment.attempt.filter(|_| is_superseded(moment) && is_output) else { continue };
        let hidden_end = last.get(attempt.id.as_str()).and_then(|at| moments[*at].work()).and_then(|entry| entry.item.deferred_work()).map(|work| work.last_ordinal);
        if hidden_end.is_none_or(|end| end <= moment.item.ordinal()) {
            last.insert(&attempt.id, at);
        }
    }
    for at in last.into_values() {
        let ended = moments[at].attempt.and_then(|attempt| attempt.completed_at.as_deref());
        if let TurnItem::AssistantMessage(item) = &**moments[at].item
            && !item.streaming
            && item.phase.is_none()
            && item.status == ItemStatus::Completed
            && item.completed_at.as_deref().zip(ended).is_some_and(|(done, ended)| millis(done) < millis(ended))
        {
            kept.insert(at);
        }
    }
    kept
}

/// Small batches of subagents that still work stay visible when their turn settles.
pub fn live_agents(moments: &[Moment]) -> HashSet<usize> {
    let mut visible = HashSet::new();
    let mut start = 0;
    let same = |a: &Moment, b: &Moment| b.is_subagent() && a.run() == b.run() && a.item.provider_turn() == b.item.provider_turn();
    while start < moments.len() {
        let mut end = start + 1;
        if moments[start].is_subagent() {
            while end < moments.len() && same(&moments[end - 1], &moments[end]) {
                end += 1;
            }
            if end - start <= INLINE_AGENTS && moments[start..end].iter().any(|moment| is_live(moment.item)) {
                visible.extend(start..end);
            }
        }
        start = end;
    }
    visible
}

/// Where the current response starts: after the last prompt.
pub fn last_prompt(moments: &[Moment]) -> Option<usize> {
    moments.iter().enumerate().rposition(|(at, moment)| {
        // A report delivered during a turn starts no new response. A wake after the answer does.
        moment.starts_response() && (!is_command_report(moment.item) || at == 0 || {
            let before = &moments[at - 1];
            (!before.is_event() && (before.is_message() || before.work().is_some())).then(|| before.run()).flatten() != moment.run()
        })
    })
}

/// A background command that ended well.
pub fn is_command_report(item: &TurnItem) -> bool {
    matches!(item, TurnItem::Notification(notice) if matches!(notice.source, Source::Command(_)) && notice.outcome == Outcome::Completed)
}

/// The runs whose work is drawn step by step because they still answer.
pub fn active_runs<'a>(moments: &[Moment<'a>], latest: &Latest<'a>) -> HashSet<&'a str> {
    let Some(unsettled) = latest.unsettled() else { return HashSet::new() };
    let mut runs = HashSet::from([unsettled]);
    if latest.working {
        runs.extend(moments[last_prompt(moments).map_or(0, |at| at + 1)..].iter().filter_map(Moment::output_run));
    }
    runs
}

pub struct Group<'a> {
    pub members: Vec<usize>,
    /// When the prompt was sent, as the first entry comes later.
    start: Option<i64>,
    anchor: usize,
    /// Where work goes on after a message sent during the turn, and that message.
    steers: Vec<(usize, usize)>,
    /// Where a run began that a subagent's result started.
    wakes: Vec<(usize, &'a str)>,
}

#[derive(Default)]
pub struct Groups<'a> {
    /// In order of appearance. The key is a run, or `runless:<prompt>` for an imported turn.
    pub list: Vec<(String, Group<'a>)>,
    pub runless: Option<String>,
    /// Reports the launching turn already shows.
    pub shown_reports: HashSet<usize>,
}

/// Whether a wake reports on work that `run` launched. A child can finish after another prompt.
fn wakes(item: &TurnItem, run: &str, tasks: &HashMap<&str, String>, threads: &HashMap<&str, String>) -> bool {
    let TurnItem::Notification(notice) = item else { return false };
    if matches!(notice.outcome, Outcome::Updated | Outcome::Unknown) {
        return false;
    }
    let is_run = |found: Option<&String>| found.is_some_and(|found| found == run);
    match &notice.source {
        Source::DelegatedTask(source) => !source.task_ids.is_empty() && source.task_ids.iter().all(|id| is_run(tasks.get(id.as_str()))),
        Source::Subagent(source) => match &notice.source_run_id {
            Some(source) => source == run,
            None => source.child_thread_id.as_deref().is_some_and(|thread| is_run(threads.get(thread))),
        },
        _ => false,
    }
}

/// `with_cards` also counts what never folds, which is still work of the turn it sits in.
pub fn group<'a>(moments: &[Moment<'a>], separate: &HashSet<&str>, with_cards: bool) -> Groups<'a> {
    let mut prompts: HashMap<&str, usize> = HashMap::new();
    for (at, moment) in moments.iter().enumerate().filter(|(_, moment)| moment.starts_response()) {
        if let Some(run) = moment.run() {
            prompts.entry(run).or_insert(at);
        }
    }
    let mut groups = Groups::default();
    let mut index: HashMap<String, usize> = HashMap::new();
    let (mut response, mut previous): (Option<String>, Option<String>) = (None, None);
    let mut boundary: Option<(i64, usize)> = None;
    let mut targets: HashMap<&str, String> = HashMap::new();
    let (mut tasks, mut threads) = (HashMap::new(), HashMap::new());
    for (at, moment) in moments.iter().enumerate() {
        let woken = moment.run().filter(|run| moment.is_notification() && !separate.contains(run)).zip(previous.as_ref()).filter(|(run, previous)| *run != previous.as_str());
        if let Some((run, previous)) = woken.filter(|(_, previous)| wakes(moment.item, previous, &tasks, &threads)) {
            targets.insert(run, previous.clone());
            if matches!(&**moment.item, TurnItem::Notification(notice) if notice.outcome == Outcome::Completed && matches!(notice.source, Source::DelegatedTask(_))) {
                groups.shown_reports.insert(at);
            }
        } else if moment.starts_response() {
            boundary = (at + 1 < moments.len()).then_some((moment.created_at, at + 1));
            groups.runless = moment.run().is_none().then(|| format!("runless:{}", moment.id));
            response = moment.run().map(str::to_owned).or(groups.runless.clone());
            previous = response.clone();
            continue;
        }
        if moment.is_steer() {
            let own = moment.run().map(|run| targets.get(run).cloned().unwrap_or(run.to_owned())).or(response.clone());
            if let Some(group) = own.and_then(|own| index.get(&own)).map(|at| &mut groups.list[*at].1) {
                // Steers right after each other split once, after the last of them.
                group.steers.pop_if(|(start, _)| *start == group.members.len());
                group.steers.push((group.members.len(), at));
            }
            continue;
        }
        let folds = match &moment.content {
            _ if moment.is_system_notice() || moment.is_user() => false,
            super::timeline::Content::Message | super::timeline::Content::Work(_) => true,
            super::timeline::Content::Event => moment.is_card() || moment.is_subagent(),
            _ => false,
        };
        let is_work = moment.is_message() || moment.work().is_some();
        let own = if folds {
            moment.run().map(str::to_owned).or(groups.runless.clone())
        } else if with_cards && !is_work {
            response.clone()
        } else {
            None
        };
        let Some(own) = own else { continue };
        // A resumed subagent keeps its place and folds with the turn it is in.
        let resolved = response.clone().filter(|_| prompts.get(own.as_str()).is_some_and(|prompt| *prompt > at)).unwrap_or(own);
        let key = targets.get(resolved.as_str()).cloned().unwrap_or(resolved.clone());
        if let TurnItem::Subagent(item) = &**moment.item {
            tasks.insert(item.subagent_id.as_str(), key.clone());
            if let Some(thread) = item.child_thread_id.as_deref() {
                threads.insert(thread, key.clone());
            }
        }
        previous = Some(key.clone());
        let slot = *index.entry(key.clone()).or_insert_with(|| {
            let (start, anchor) = boundary.take().map_or((None, at), |(start, anchor)| (Some(start), anchor));
            groups.list.push((key.clone(), Group { members: vec![], start, anchor, steers: vec![], wakes: vec![] }));
            groups.list.len() - 1
        });
        let group = &mut groups.list[slot].1;
        if resolved != key
            && let Some(run) = moment.run()
            && group.wakes.last().is_none_or(|(_, last)| *last != run)
        {
            group.wakes.push((group.members.len(), run));
        }
        group.members.push(at);
    }
    groups
}

fn is_streaming(moments: &[Moment], group: &Group) -> bool {
    group.members.iter().any(|at| moments[*at].is_streaming())
}

/// The replies that stay visible in finished turns besides each turn's last.
pub fn kept_replies(moments: &[Moment], separate: &HashSet<&str>) -> HashSet<usize> {
    let mut kept: HashSet<&str> = HashSet::new();
    for (_, group) in &group(moments, separate, true).list {
        if is_streaming(moments, group) {
            continue;
        }
        let mut replies = Vec::new();
        for (index, at) in group.members.iter().map(Some).chain([None]).enumerate() {
            if group.steers.iter().any(|(start, _)| *start == index) {
                replies.push(Reply::Steer);
            }
            if group.wakes.iter().any(|(start, _)| *start == index) {
                replies.push(Reply::Wake);
            }
            let Some(moment) = at.map(|at| &moments[*at]) else { continue };
            match &**moment.item {
                TurnItem::AssistantMessage(_) if moment.is_blank_reply() => {}
                TurnItem::AssistantMessage(item) => replies.push(Reply::Assistant { id: moment.id, text: &item.text, phase: item.phase.as_ref(), delivery: item.delivery.as_ref() }),
                _ if moment.work().is_some_and(|entry| entry.is_answered_question()) => replies.push(Reply::Answer),
                item => replies.push(folds::other(item)),
            }
        }
        kept.extend(folds::retained(&replies));
    }
    moments.iter().enumerate().filter(|(_, moment)| kept.contains(moment.id)).map(|(at, _)| at).collect()
}

/// Work a finished turn left after its answer that must not join a group.
pub fn trailing_work(moments: &[Moment], groups: &Groups, finals: &HashSet<&str>, open: &HashSet<&str>, runless_active: bool) -> HashSet<usize> {
    let mut alone = HashSet::new();
    for (key, group) in &groups.list {
        if open.contains(key.as_str()) || (runless_active && groups.runless.as_ref() == Some(key)) || is_streaming(moments, group) {
            continue;
        }
        let Some(last) = group.members.iter().rposition(|at| moments[*at].is_message() && finals.contains(moments[*at].id)) else { continue };
        alone.extend(group.members[last + 1..].iter().filter(|at| moments[**at].work().is_some_and(|entry| !entry.is_compaction() && !folds_after_answer(entry))));
    }
    alone
}

fn folds_after_answer(entry: &Entry) -> bool {
    !entry.is_running() && !entry.has_failed()
}

pub struct TurnFold {
    /// Names the fold: a run, or `<run>:steer:<message>` for the work after a steer.
    pub key: String,
    pub created_at: i64,
    pub hidden: Vec<usize>,
    pub members: Vec<usize>,
    pub label: String,
}

fn end_of(moment: &Moment) -> i64 {
    if moment.is_message() {
        return millis(moment.item.updated_at()).max(0);
    }
    // Work cut short by a stop ends when it stopped, not when it started.
    let is_cut = moment.work().is_some() && matches!(moment.item.status(), Some(ItemStatus::Interrupted | ItemStatus::Cancelled));
    moment.item.completed_at().filter(|_| is_cut).map_or(moment.created_at, |at| millis(at).max(moment.created_at))
}

/// Folds by the entry they are drawn above.
pub fn turn_folds<'a>(
    moments: &[Moment<'a>],
    groups: &Groups<'a>,
    finals: &HashSet<&str>,
    latest: &Latest<'a>,
    open: &HashSet<&str>,
    live_agents: &HashSet<usize>,
    kept: &HashSet<usize>,
) -> BTreeMap<usize, TurnFold> {
    let mut stops: HashMap<&str, Option<i64>> = HashMap::new();
    for moment in moments {
        let Some(run) = moment.run() else { continue };
        match &**moment.item {
            TurnItem::RunInterruptRequest(_) => drop(stops.entry(run).or_default()),
            TurnItem::RunInterruptResult(_) => {
                let stop = stops.entry(run).or_default();
                *stop = Some(stop.unwrap_or(i64::MIN).max(moment.created_at));
            }
            _ => {}
        }
    }
    let mut result = BTreeMap::new();
    for (key, group) in &groups.list {
        let is_latest = latest.run.is_some_and(|run| run.id == *key);
        let stopped = stops.get(key.as_str());
        // A stopped turn stays itemized until a newer one starts.
        if open.contains(key.as_str()) || (stopped.is_some() && (latest.run.is_none() || is_latest)) || (latest.runless && groups.runless.as_ref() == Some(key)) || is_streaming(moments, group) {
            continue;
        }
        let members = &group.members;
        let last = members.iter().rposition(|at| moments[*at].is_message() && finals.contains(moments[*at].id));
        let last_index = last.unwrap_or(members.len());
        // Folded dividers lose their place in the turn, so only the latest stays.
        let divider = members.iter().rfind(|at| moments[**at].is_compaction());
        let hides = |index: usize, at: usize| {
            let moment = &moments[at];
            let entry = moment.work();
            !(Some(index) == last
                || (!moment.is_compaction() && index > last_index && !entry.is_some_and(|entry| folds_after_answer(entry)))
                || divider == Some(&at)
                || moment.is_card()
                || live_agents.contains(&at)
                || kept.contains(&at)
                || moment.failed_run().is_some()
                || (moment.is_notification() && moment.run() == Some(key))
                || entry.is_some_and(|entry| entry.is_answered_question()))
        };
        let hidden: HashSet<usize> = members.iter().enumerate().filter(|(index, at)| hides(*index, **at)).map(|(_, at)| *at).collect();
        let hides_work = |members: &[usize]| members.iter().any(|at| hidden.contains(at) && !moments[*at].is_compaction());
        if !hides_work(members) {
            continue;
        }
        // Subagents that started after the answer add no time to the turn.
        let late: HashSet<usize> = members.iter().enumerate().filter(|(index, at)| *index > last_index && moments[**at].is_subagent()).map(|(_, at)| *at).collect();
        let last_member = members.iter().rfind(|at| !late.contains(at)).or(members.last()).unwrap();
        let stopped_at = stopped.copied().flatten();
        let mut end = end_of(&moments[*last_member]).max(stopped_at.unwrap_or(i64::MIN));
        if let Some(last) = last {
            end = end.max(millis(moments[members[last]].item.updated_at()));
        }
        let ends = |members: &[usize]| members.iter().filter(|at| !late.contains(at)).map(|at| end_of(&moments[*at])).max();
        // Runs a subagent's result started count their own time, not the wait before them.
        let mut spans = vec![(key.as_str(), 0, group.start.unwrap_or(moments[members[0]].created_at))];
        spans.extend(group.wakes.iter().map(|(start, run)| (*run, *start, members.get(*start).map_or(moments[members[0]].created_at, |at| moments[*at].created_at))));
        let mut total = 0;
        for (index, (run, first, start)) in spans.iter().enumerate() {
            let recorded = latest.run.filter(|latest| latest.id == *run).and_then(|run| run.started_at.as_deref().zip(run.completed_at.as_deref()));
            let (start, end) = match (recorded, spans.get(index + 1)) {
                (Some((start, end)), _) => (millis(start), millis(end)),
                (None, None) => (*start, end),
                (None, Some((_, next, _))) => (*start, ends(&members[*first..*next]).unwrap_or(*start)),
            };
            total += (end - start).max(0);
        }
        let was_stopped = stopped.is_some() || (is_latest && latest.run.is_some_and(|run| run.status == RunStatus::Interrupted));
        let label = format!("{} {}", if was_stopped { "You stopped after" } else { "Worked for" }, elapsed(total));
        let segment = |members: &[usize]| (members.iter().copied().filter(|at| hidden.contains(at)).collect(), members.to_vec());
        let (hidden_first, first) = segment(&members[..group.steers.first().map_or(members.len(), |(start, _)| *start)]);
        result.insert(group.anchor, TurnFold { key: key.clone(), created_at: spans[0].2, hidden: hidden_first, members: first, label });
        for (index, (start, steer)) in group.steers.iter().enumerate() {
            let is_last = index + 1 == group.steers.len();
            let part = &members[*start..group.steers.get(index + 1).map_or(members.len(), |(start, _)| *start)];
            if part.is_empty() || !hides_work(part) {
                continue;
            }
            let steer = &moments[*steer];
            let end = ends(part).max(stopped_at.filter(|_| is_last)).unwrap_or(steer.created_at);
            let (hidden, members) = segment(part);
            let label = format!("Continued for {}", elapsed(end - steer.created_at));
            result.insert(part[0], TurnFold { key: format!("{key}:steer:{}", steer.id), created_at: steer.created_at, hidden, members, label });
        }
    }
    result
}

pub struct AttemptFold<'a> {
    pub attempt: &'a str,
    pub members: Vec<usize>,
}

/// The work of attempts a steer or a retry replaced, by the first entry of each.
pub fn attempt_folds<'a>(moments: &[Moment<'a>], failed: &HashSet<&str>, live_agents: &HashSet<usize>, kept: &HashSet<usize>) -> BTreeMap<usize, AttemptFold<'a>> {
    let answered: HashSet<&str> = kept.iter().filter_map(|at| moments[*at].attempt).map(|attempt| attempt.id.as_str()).collect();
    let mut folds: Vec<AttemptFold> = Vec::new();
    for (at, moment) in moments.iter().enumerate() {
        let Some(attempt) = moment.attempt.filter(|_| is_superseded(moment)) else { continue };
        let stays = answered.contains(attempt.id.as_str())
            || failed.contains(attempt.run_id.as_str())
            || moment.is_user()
            || matches!(moment.content, super::timeline::Content::Html(_) | super::timeline::Content::McpApp { .. } | super::timeline::Content::Sent(_))
            || matches!(**moment.item, TurnItem::Handoff(_))
            || moment.is_card()
            || live_agents.contains(&at)
            || moment.is_system_notice();
        if stays {
            continue;
        }
        match folds.iter_mut().find(|fold| fold.attempt == attempt.id) {
            Some(fold) => fold.members.push(at),
            None => folds.push(AttemptFold { attempt: &attempt.id, members: vec![at] }),
        }
    }
    folds.into_iter().map(|fold| (fold.members[0], fold)).collect()
}

pub fn is_pending_steer(item: &TurnItem, unsettled: Option<&str>) -> bool {
    is_steer(item) && matches!(item.status(), Some(ItemStatus::Pending)) && item.run_id() == unsettled
}
