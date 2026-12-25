//! The lines of the timeline: which step joins which group, and what is folded away.
use super::{
    Entries, ToolCallVisibility,
    entry::{Action, Entry, compaction_tokens, group_icon, is_active, summarize},
    timeline::{Content, Folds, Latest, Moment, attribution, is_live, moments},
    turns::{self, INLINE_AGENTS},
};
use crate::state::{item::Item as _, projection::Projection};
use rs3_wire::generated::{
    OrchestrationV2Actor as Actor, OrchestrationV2CreationSource as Origin, OrchestrationV2IdleCompaction as Idle, OrchestrationV2RunStatus as RunStatus,
    OrchestrationV2TurnItem as TurnItem, OrchestrationV2TurnItemStatus as ItemStatus, OrchestrationV2TurnItemSubagentOrigin as SubagentOrigin, SecretStatus,
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

/// Subagents of the running turn, on its header.
#[derive(Clone, Debug, PartialEq)]
pub struct Agents {
    pub running: usize,
    pub group: String,
    pub expanded: bool,
}

/// Offers to show the subagents beyond the first few.
#[derive(Clone, Debug, PartialEq)]
pub struct Disclosure {
    pub group: String,
    pub count: usize,
    pub expanded: bool,
}

/// An image file the agent opened.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub path: String,
    /// Still being opened, so the file may not exist yet.
    pub pending: bool,
    pub size: Option<(u32, u32)>,
}

/// `at` is the row of the projection a line shows.
#[derive(Clone, Debug)]
pub enum Kind {
    User {
        at: usize,
        /// Another message of the user directly above or below.
        after_own: bool,
        before_own: bool,
        /// The message above is a steer too, so the label shows once.
        continues_steer: bool,
    },
    Reply {
        at: usize,
        /// The time and the buttons belong under this one.
        is_final: bool,
        in_progress: bool,
        /// Something else in the turn answers in its place, so an empty reply shows nothing.
        may_be_empty: bool,
    },
    /// The time and buttons of a reply, below work that followed it.
    ReplyMeta { at: usize },
    Plan { at: usize },
    Html { at: usize, title: String },
    McpApp { at: usize, server: String, tool: String },
    Sent { at: usize, text: String },
    /// One step, or the opened steps of a group.
    Work { entries: Vec<Arc<Entry>>, expanded: bool, label: Option<String> },
    /// The step that runs now, standing for its group.
    Live { entry: Arc<Entry>, entries: Vec<Arc<Entry>>, group: String, expanded: bool, active: bool, thought: Option<Arc<Entry>> },
    /// The header of the running turn.
    Working { compacting: bool, agents: Option<Agents> },
    /// `waiting` counts the subagents the turn waits for.
    Thinking { waiting: usize, group: Option<(String, bool)> },
    /// A closed or opened group of steps.
    Toggle { group: String, count: usize, expanded: bool, summary: String, icon: &'static str, failed: bool, run: Option<String> },
    Images(Vec<Image>),
    /// `deferred` are the anchors whose work is not loaded.
    TurnFold { key: String, label: String, expanded: bool, running: usize, deferred: Vec<String> },
    AttemptFold { attempt: String, expanded: bool, deferred: Vec<String> },
    Compaction { label: String, title: Option<&'static str>, tokens: Option<(String, String)>, active: bool, failure: Option<Option<String>>, done: bool },
    Event { at: usize, summary: bool, stopped_by: Option<String> },
    Subagents { rows: Vec<usize>, more: Option<Disclosure> },
}

#[derive(Clone, Debug)]
pub struct Line {
    pub id: String,
    /// The turn or work started then; 0 when unknown.
    pub created_at: i64,
    pub kind: Kind,
    /// More steps follow directly, so the two sit closer.
    pub continues: bool,
}

const ACTIVITY: &str = "live-activity-row";

fn compaction_reason(item: &TurnItem) -> Option<Option<Idle>> {
    let TurnItem::UserMessage(message) = item else { return None };
    let is_command = message.text.trim().eq_ignore_ascii_case("/compact") && message.attachments.is_empty();
    // Servers before `idle_compaction` marked their own as made by an agent.
    let older = (message.created_by == Actor::Agent && message.creation_source == Origin::Server).then_some(Idle::BeforeCacheExpires);
    is_command.then(|| message.idle_compaction.clone().or(older))
}

fn compacting_label(reason: &Idle) -> &'static str {
    if *reason == Idle::OnReturn { "Compacting…" } else { "Compacting before the cache expires…" }
}

/// Follow-ups to one thread of another environment are separate items but one subagent.
fn count_live<'a>(items: impl Iterator<Item = &'a TurnItem>) -> usize {
    let mut remote = HashSet::new();
    let is_new = |item: &&TurnItem| match item {
        TurnItem::Subagent(item) => item.remote_child.as_ref().is_none_or(|child| remote.insert((child.environment_id.clone(), child.thread_id.clone()))),
        _ => false,
    };
    items.filter(|item| is_live(item)).filter(is_new).count()
}

/// A delegation is shown by the card of the subagent it made.
fn without_delegations<'a>(moments: Vec<Moment<'a>>) -> Vec<Moment<'a>> {
    let mut children: HashMap<&str, HashSet<&str>> = HashMap::new();
    for moment in &moments {
        if let TurnItem::Subagent(item) = &**moment.item
            && item.origin == SubagentOrigin::AppOwned
            && let Some(run) = moment.run()
        {
            children.entry(run).or_default().insert(&item.subagent_id);
        }
    }
    if children.is_empty() {
        return moments;
    }
    let is_shown = |moment: &Moment| {
        let (Some(entry), TurnItem::DynamicTool(tool), Some(children)) = (moment.work(), &**moment.item, moment.run().and_then(|run| children.get(run))) else { return false };
        matches!(tool.status, ItemStatus::Running | ItemStatus::Completed) && !entry.has_failed() && entry.delegated_task().is_some_and(|task| children.contains(task.as_str()))
    };
    moments.into_iter().filter(|moment| !is_shown(moment)).collect()
}

/// The step a live row names: the latest running one. A provider can mark a whole batch as running
/// at once, and a read or search ends almost as soon as it starts, so one that still looks running
/// beside another running tool is waiting for it and gives way.
fn latest_running(entries: &[Arc<Entry>], is_running: impl Fn(&Entry) -> bool) -> Option<&Arc<Entry>> {
    let mut latest = None;
    for entry in entries.iter().rev().filter(|entry| is_running(entry)) {
        let is_lookup = matches!(entry.action(), Action::Read | Action::FileSearch | Action::CodeSearch);
        match latest {
            None if !is_lookup => return Some(entry),
            None => latest = Some(entry),
            Some(_) if !is_lookup && entry.action() != Action::Update => return Some(entry),
            Some(_) => {}
        }
    }
    latest
}

fn images(entries: &[Arc<Entry>]) -> Vec<Image> {
    let mut images: Vec<Image> = Vec::new();
    for entry in entries {
        let Some((path, size)) = entry.viewed_image() else { continue };
        let pending = entry.is_running();
        match images.iter_mut().find(|image| image.path == path) {
            Some(image) => (image.pending, image.size) = (image.pending && pending, size.or(image.size)),
            None => images.push(Image { path: path.to_owned(), pending, size }),
        }
    }
    images
}

struct Builder<'a> {
    latest: Latest<'a>,
    folds: &'a Folds,
    unsettled: Option<&'a str>,
    open: HashSet<&'a str>,
    lines: Vec<Line>,
}

impl Builder<'_> {
    fn push(&mut self, id: String, created_at: i64, kind: Kind) {
        self.lines.push(Line { id, created_at, kind, continues: false });
    }

    fn opened(&mut self, group: &str, created_at: i64, entries: &[Arc<Entry>]) {
        self.push(format!("{group}:details"), created_at, Kind::Work { entries: entries.to_vec(), expanded: true, label: None });
    }

    fn images(&mut self, group: &str, created_at: i64, entries: &[Arc<Entry>]) {
        let images = images(entries);
        if !images.is_empty() {
            self.push(format!("{group}:viewed-images"), created_at, Kind::Images(images));
        }
    }

    fn is_pending_approval(&self, item: &TurnItem) -> bool {
        matches!(item, TurnItem::ApprovalRequest(item) if self.latest.approvals.contains(item.request_id.as_str()))
    }

    fn is_active_run(&self, run: Option<&str>) -> bool {
        run.map_or(self.latest.runless, |run| self.open.contains(run))
    }

    /// Runs in the turn that is not over.
    fn runs_now(&self, entry: &Entry) -> bool {
        self.latest.working && entry.is_running() && entry.run().map_or(self.latest.runless, |run| Some(run) == self.unsettled)
    }

    /// Always a line of its own.
    fn stands_alone(&self, entry: &Entry) -> bool {
        self.is_pending_approval(&entry.item)
            || matches!(&*entry.item, TurnItem::Error(item) if item.status == ItemStatus::Failed)
            || matches!(*entry.item, TurnItem::SystemNotice(_) | TurnItem::TodoList(_))
            || entry.is_runtime_error()
            || entry.is_answered_question()
            || (entry.is_notice() && !(self.latest.working && self.is_active_run(entry.run()) && turns::is_command_report(&entry.item)))
    }
}

/// Everything the timeline shows, in order.
pub fn rows(projection: &Projection, entries: &mut Entries, folds: &Folds) -> Vec<Line> {
    let latest = Latest::of(projection);
    let unsettled = latest.unsettled();
    // A message sent into the turn has no reply yet. The current steps stay together until it is read.
    let (pending, mut moments): (Vec<Moment>, Vec<Moment>) = moments(projection, entries).into_iter().partition(|moment| turns::is_pending_steer(moment.item, unsettled));
    let waiting = unsettled.map_or(0, |run| waited_agents(&moments, run));
    match folds.visibility {
        ToolCallVisibility::ShowAll => {}
        ToolCallVisibility::Zen => {
            let finals = turns::final_replies(&moments);
            let answering = latest.working && !latest.turn_ended;
            let boundary = if answering { turns::last_prompt(&moments).map_or(0, |at| at + 1) } else { moments.len() };
            let retained = turns::superseded_replies(&moments);
            let kept = turns::kept_replies(&moments, &HashSet::new());
            moments = moments.into_iter().enumerate().filter_map(|(index, moment)| {
                let show = match &moment.content {
                    Content::Message => moment.is_user() || retained.contains(&index)
                        || (finals.contains(moment.id) || kept.contains(&index)) && index < boundary && !(answering && unsettled.is_some() && moment.run() == unsettled),
                    Content::Event => !moment.is_subagent(),
                    Content::Work(entry) => entry.is_answered_question() || entry.is_compaction() || moment.starts_response()
                        || matches!(&**moment.item, TurnItem::Error(_))
                        || matches!(&**moment.item, TurnItem::ApprovalRequest(request) if latest.approvals.contains(request.request_id.as_str())),
                    _ => true,
                };
                show.then_some(moment)
            }).collect();
        }
        visibility => moments.retain(|moment| {
            !hidden_tool(moment, visibility) || moment.item.deferred_work().is_some_and(|work| work.deferred_turn == Some(true))
        }),
    }
    let mut moments = without_delegations(moments);
    // A thought that something followed is over.
    let count = moments.len();
    for moment in &mut moments[..count.saturating_sub(1)] {
        if let Content::Work(entry) = &mut moment.content
            && entry.is_reasoning()
            && entry.is_running()
        {
            *entry = entries.settled(entry);
        }
    }
    let moments = moments;
    let mut lines = Lines::new(&moments, latest, folds).build(projection, waiting);
    lines.extend(pending.iter().map(|moment| Line { id: moment.id.into(), created_at: moment.created_at, kind: Kind::User { at: moment.at, after_own: false, before_own: false, continues_steer: false }, continues: false }));
    finish(lines, projection)
}

struct Lines<'a, 'm> {
    moments: &'m [Moment<'a>],
    build: Builder<'a>,
    finals: HashSet<&'a str>,
    turn_folds: std::collections::BTreeMap<usize, turns::TurnFold>,
    attempt_folds: std::collections::BTreeMap<usize, turns::AttemptFold<'a>>,
    trailing: HashSet<usize>,
    hidden: HashSet<usize>,
    /// Hidden by the fold of a replaced attempt.
    replaced: HashSet<usize>,
    disclosures: HashMap<usize, Disclosure>,
    running_by_turn: HashMap<String, usize>,
    working_agents: Option<Agents>,
    failed_runs: HashSet<&'a str>,
}

impl<'a, 'm> Lines<'a, 'm> {
    fn new(moments: &'m [Moment<'a>], latest: Latest<'a>, folds: &'a Folds) -> Self {
        let finals = turns::final_replies(moments);
        let mut failed: HashSet<&str> = latest.run.filter(|run| run.status == RunStatus::Failed).map(|run| run.id.as_str()).into_iter().collect();
        failed.extend(moments.iter().filter_map(|moment| moment.failed_run().flatten()));
        let live_agents = turns::live_agents(moments);
        let superseded = turns::superseded_replies(moments);
        let attempt_folds = turns::attempt_folds(moments, &failed, &live_agents, &superseded);
        let open = turns::active_runs(moments, &latest);
        // Wakes that keep their own response: one still answering, and a latest run that did not complete.
        let mut separate = open.clone();
        separate.extend(latest.run.filter(|run| run.status != RunStatus::Completed).map(|run| run.id.as_str()));
        let groups = turns::group(moments, &separate, false);
        let kept: HashSet<usize> = superseded.iter().copied().chain(turns::kept_replies(moments, &separate)).collect();
        let turn_folds = if folds.visibility == ToolCallVisibility::Zen { Default::default() } else { turns::turn_folds(moments, &groups, &finals, &latest, &open, &live_agents, &kept) };
        let trailing = turns::trailing_work(moments, &groups, &finals, &open, latest.runless);
        let mut hidden = groups.shown_reports.clone();
        let mut replaced = HashSet::new();
        for fold in turn_folds.values().filter(|fold| !folds.runs.contains(&fold.key)) {
            hidden.extend(&fold.hidden);
        }
        for fold in attempt_folds.values().filter(|fold| !folds.attempts.contains(fold.attempt)) {
            replaced.extend(&fold.members);
        }
        let build = Builder { unsettled: latest.unsettled(), latest, folds, open, lines: vec![] };
        for (at, _) in moments.iter().enumerate().filter(|(_, moment)| build.is_pending_approval(moment.item)) {
            hidden.remove(&at);
            replaced.remove(&at);
        }
        let mut this = Self {
            moments,
            build,
            finals,
            turn_folds,
            attempt_folds,
            trailing,
            hidden,
            replaced,
            disclosures: HashMap::new(),
            running_by_turn: HashMap::new(),
            working_agents: None,
            failed_runs: failed,
        };
        this.agents(&groups);
        this
    }

    fn is_hidden(&self, at: usize) -> bool {
        self.hidden.contains(&at) || self.replaced.contains(&at)
    }

    /// Keeps the first few subagents of each turn and hides the rest behind a button.
    fn agents(&mut self, groups: &turns::Groups<'a>) {
        let (moments, folds) = (self.moments, self.build.folds);
        for (key, group) in &groups.list {
            let is_active = self.build.latest.working && (Some(key.as_str()) == self.build.unsettled || (self.build.latest.runless && groups.runless.as_ref() == Some(key)));
            let agents: Vec<usize> = group.members.iter().copied().filter(|at| moments[*at].is_subagent()).collect();
            if agents.is_empty() {
                continue;
            }
            let (mut running, mut settled) = (vec![], vec![]);
            for &at in &agents {
                if matches!(moments[at].item.status(), Some(ItemStatus::Failed | ItemStatus::Waiting)) {
                    self.hidden.remove(&at);
                    self.replaced.remove(&at);
                } else if !self.is_hidden(at) {
                    if is_live(moments[at].item) { &mut running } else { &mut settled }.push(at);
                }
            }
            let group_id = format!("collapsed-work:{key}");
            let collapsed = is_active && folds.groups.contains(&group_id);
            let count = count_live(agents.iter().map(|at| &**moments[*at].item));
            if is_active {
                self.working_agents = Some(Agents { running: count, group: group_id, expanded: !collapsed });
            } else {
                self.running_by_turn.insert(key.clone(), count);
            }
            let list = format!("agents:{key}");
            let more = (running.len() + settled.len()).saturating_sub(INLINE_AGENTS);
            let expanded = folds.groups.contains(&list);
            if collapsed || (more > 0 && !expanded) {
                self.hidden.extend(running.iter().chain(&settled).skip(if collapsed { 0 } else { INLINE_AGENTS }));
            }
            if !collapsed && more > 0 && let Some(last) = agents.iter().rfind(|at| !self.is_hidden(**at)) {
                self.disclosures.insert(*last, Disclosure { group: list, count: more, expanded });
            }
            if collapsed {
                let keeps = |entry: &Entry| {
                    self.build.is_pending_approval(&entry.item)
                        || entry.is_answered_question()
                        || entry.is_compaction()
                        || entry.is_notice()
                        || entry.is_runtime_error()
                        || matches!(&*entry.item, TurnItem::Error(item) if item.status != ItemStatus::Completed)
                        || entry.has_failed()
                };
                let hidden: Vec<usize> = group.members.iter().copied().filter(|at| moments[*at].work().is_some_and(|entry| !keeps(entry))).collect();
                self.hidden.extend(hidden);
            }
        }
    }

    /// The steps at the end of the running turn, which one live row stands for.
    fn tail(&self, header: usize) -> Vec<usize> {
        let build = &self.build;
        if !build.latest.working || self.working_agents.as_ref().is_some_and(|agents| !agents.expanded) || (build.unsettled.is_none() && !build.latest.runless) {
            return vec![];
        }
        let mut tail = vec![];
        let mut attempt = None;
        for at in (header..self.moments.len()).rev() {
            let moment = &self.moments[at];
            let Some(entry) = moment.work() else { break };
            let own = moment.attempt.map(|attempt| attempt.id.as_str());
            let ends = build.stands_alone(entry)
                || entry.is_compaction()
                || !build.is_active_run(entry.run())
                || self.is_hidden(at)
                || self.turn_folds.contains_key(&at)
                || self.attempt_folds.contains_key(&at)
                || *attempt.get_or_insert(own) != own;
            if ends {
                break;
            }
            tail.push(at);
        }
        tail.reverse();
        tail
    }

    fn build(mut self, projection: &Projection, waiting: usize) -> Vec<Line> {
        let moments = self.moments;
        let entry_of = |at: usize| moments[at].work();
        let working = self.build.latest.working;
        let header = if working { turns::last_prompt(moments).map_or(0, |at| at + 1) } else { moments.len() };

        let tail = self.tail(header);
        let visible_at: Vec<usize> = tail.iter().copied().filter(|at| entry_of(*at).is_some_and(|entry| entry.is_visible(true))).collect();
        let visible: Vec<Arc<Entry>> = visible_at.iter().filter_map(|at| entry_of(*at).cloned()).collect();
        let latest_tool_at = visible_at.iter().rfind(|at| !moments[**at].is_notification()).copied();
        let latest_tool = latest_tool_at.and_then(entry_of);
        let running = latest_running(&visible, |entry| entry.is_running());
        let stays_live = running.is_some() || latest_tool.is_some_and(|entry| entry.has_succeeded() && self.build.latest.approvals.is_empty());
        let has_failed = running.is_none() && latest_tool.is_some_and(|entry| entry.status != Some(super::Status::Declined) && entry.has_failed());
        let live = latest_tool.filter(|_| !has_failed).zip(tail.first().copied());
        let in_tail: HashSet<usize> = if live.is_some() || has_failed { tail.iter().copied().collect() } else { HashSet::new() };

        // A bare `/compact` turn is the compaction itself: one row stands for its prompt and its header.
        let compactions: HashMap<&str, Option<Idle>> = moments.iter().filter_map(|moment| Some((moment.run()?, compaction_reason(moment.item)?))).collect();
        let compacted: HashSet<&str> = moments.iter().filter(|moment| moment.is_compaction()).filter_map(Moment::run).collect();
        let stopped_by: HashMap<&str, String> = moments
            .iter()
            .filter_map(|moment| match &**moment.item {
                TurnItem::RunInterruptRequest(item) => Some((moment.run()?, item.stopped_by.as_ref()?.thread_id.clone())),
                _ => None,
            })
            .collect();
        let is_compacting = moments.iter().any(|moment| moment.is_compaction() && moment.work().is_some_and(|entry| self.build.runs_now(entry)));
        let unsettled = self.build.unsettled;
        let is_compaction_run = working && unsettled.is_some_and(|run| compactions.contains_key(run));
        // The item can finish before its run settles; only other work keeps activity visible.
        let compaction_over = is_compaction_run && unsettled.is_some_and(|run| compacted.contains(run)) && !is_compacting;
        let nothing_else = compaction_over && !moments.iter().any(|moment| moment.output_run() == unsettled && !moment.is_compaction());
        let compacting_run = unsettled.filter(|_| is_compaction_run && !compaction_over);
        // Compacting on return holds back a message, so the header says why. Any other has only its divider.
        let on_header = compacting_run.filter(|run| compactions[run] == Some(Idle::OnReturn));
        let landed = self.build.folds.visibility == ToolCallVisibility::Zen && self.build.latest.turn_ended
            && moments[header..].iter().any(|moment| moment.run() == unsettled);
        let has_header = !landed && !nothing_else && (compacting_run.is_none() || on_header.is_some());
        let started_at = self.build.latest.started_at.unwrap_or(0);
        let agents = self.working_agents.take();
        let steps_shown = agents.as_ref().is_none_or(|agents| agents.expanded);
        let header_kind = Kind::Working { compacting: on_header.is_some(), agents };
        let embedded: HashSet<&str> = moments.iter().filter(|moment| matches!(moment.content, Content::Html(_))).filter_map(Moment::run).collect();
        let mut has_activity = false;
        let mut last_compaction: Option<Option<&str>> = None;
        let mut secrets = vec![];

        let mut at = 0;
        while at < moments.len() {
            let index = at;
            let moment = &moments[index];
            at += 1;
            if working && index == header && has_header {
                self.build.push("working-indicator-row".into(), started_at, header_kind.clone());
            }
            if let Some((tool, first)) = live.filter(|_| latest_tool_at == Some(index)) {
                let (anchor, created_at) = (moments[first].id, moments[first].created_at);
                let group = format!("work-group:{anchor}");
                let expanded = self.build.folds.groups.contains(&group);
                let id = if stays_live { ACTIVITY.into() } else { format!("work-live:{anchor}") };
                let thought = visible.iter().rfind(|entry| entry.is_reasoning() && entry.detail.as_deref().is_some_and(|detail| !detail.trim().is_empty())).cloned();
                self.build.push(id, created_at, Kind::Live { entry: running.unwrap_or(tool).clone(), entries: visible.clone(), group: group.clone(), expanded, active: stays_live, thought });
                has_activity |= stays_live;
                if expanded {
                    self.build.opened(&group, created_at, &visible);
                }
                self.build.images(&group, created_at, &visible);
            }
            if let Some(fold) = self.turn_folds.get(&index) {
                let expanded = self.build.folds.runs.contains(&fold.key);
                let in_attempts = |at: &usize| self.attempt_folds.values().any(|fold| fold.members.contains(at));
                let deferred = fold.members.iter().filter(|at| !in_attempts(at)).filter_map(|at| deferred(&moments[*at])).collect();
                let running = self.running_by_turn.get(&fold.key).copied().unwrap_or(0);
                let kind = Kind::TurnFold { key: fold.key.clone(), label: fold.label.clone(), expanded, running, deferred };
                self.build.push(format!("turn-fold:{}", fold.key), fold.created_at, kind);
            }
            match &**moment.item {
                TurnItem::RunInterruptRequest(_) => continue,
                // A stopped compaction's own divider already says it stopped.
                TurnItem::RunInterruptResult(_) if moment.run().is_some_and(|run| compactions.contains_key(run) && compacted.contains(run)) => continue,
                _ => {}
            }
            if self.hidden.contains(&index) {
                continue;
            }
            if let Some(fold) = self.attempt_folds.get(&index) {
                let expanded = self.build.folds.attempts.contains(fold.attempt);
                let deferred = fold.members.iter().filter_map(|at| deferred(&moments[*at])).collect();
                self.build.push(format!("attempt-fold:{}", fold.attempt), moment.created_at, Kind::AttemptFold { attempt: fold.attempt.into(), expanded, deferred });
            }
            if self.replaced.contains(&index) || in_tail.contains(&index) || hidden_tool(moment, self.build.folds.visibility) {
                continue;
            }
            let id = moment.id.to_owned();
            match &moment.content {
                Content::Work(entry) if entry.is_compaction() => {
                    let TurnItem::Compaction(item) = &*entry.item else { continue };
                    let run = entry.run();
                    let active = self.build.runs_now(entry);
                    if active && on_header.is_some() && run == on_header {
                        continue;
                    }
                    let reason = run.and_then(|run| compactions.get(run)).and_then(Option::as_ref);
                    let label = reason.filter(|_| active).map_or_else(|| entry.label.clone(), |reason| compacting_label(reason).into());
                    let title = reason.map(|reason| if *reason == Idle::OnReturn { "Context compacted before sending" } else { "Auto-compacted before cache expiry" });
                    let failure = (item.status == ItemStatus::Failed).then(|| item.summary.as_deref().map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned));
                    let done = !(active && reason.is_some()) && !is_active(Some(&item.status)) && !matches!(item.status, ItemStatus::Failed | ItemStatus::Cancelled | ItemStatus::Interrupted);
                    let kind = Kind::Compaction { label, title, tokens: compaction_tokens(item), active, failure, done };
                    // Repeated compactions of one turn show once.
                    if last_compaction == Some(run) {
                        self.build.lines.pop_if(|line| matches!(line.kind, Kind::Compaction { failure: None, .. }));
                    }
                    self.build.push(id, moment.created_at, kind);
                    last_compaction = Some(run);
                }
                Content::Work(entry) if self.build.stands_alone(entry) => self.build.push(id, moment.created_at, Kind::Work { entries: vec![entry.clone()], expanded: false, label: None }),
                Content::Work(entry) => {
                    let mut group = vec![entry.clone()];
                    if !self.trailing.contains(&index) {
                        while at < moments.len() && at != header {
                            let next = &moments[at];
                            let Some(other) = next.work() else { break };
                            let ends = self.trailing.contains(&at)
                                || other.is_compaction()
                                || self.build.stands_alone(other)
                                || in_tail.contains(&at)
                                || self.is_hidden(at)
                                || self.turn_folds.contains_key(&at)
                                || self.attempt_folds.contains_key(&at)
                                || other.run() != entry.run()
                                || next.attempt.map(|attempt| &attempt.id) != moment.attempt.map(|attempt| &attempt.id);
                            if ends {
                                break;
                            }
                            group.push(other.clone());
                            at += 1;
                        }
                    }
                    self.steps(&id, moment.created_at, group, &mut has_activity);
                }
                Content::Plan => self.build.push(id, moment.created_at, Kind::Plan { at: moment.at }),
                Content::McpApp { server, tool } => self.build.push(format!("mcp-app:{id}"), moment.created_at, Kind::McpApp { at: moment.at, server: server.clone(), tool: tool.clone() }),
                Content::Html(title) => self.build.push(id, moment.created_at, Kind::Html { at: moment.at, title: title.clone() }),
                Content::Sent(text) => self.build.push(id, moment.created_at, Kind::Sent { at: moment.at, text: text.clone() }),
                Content::Event if moment.is_subagent() => {
                    let more = self.disclosures.get(&index).cloned();
                    let turn = |item: &TurnItem| (item.run_id().map(str::to_owned), item.provider_turn().map(str::to_owned));
                    if let Some(Line { kind: Kind::Subagents { rows, more: shown }, .. }) = self.build.lines.last_mut()
                        && turn(&projection.rows[rows[0]].item) == turn(moment.item)
                    {
                        rows.push(moment.at);
                        *shown = more;
                    } else {
                        self.build.push(id, moment.created_at, Kind::Subagents { rows: vec![moment.at], more });
                    }
                }
                Content::Event => {
                    let stopped_by = moment.run().filter(|_| matches!(**moment.item, TurnItem::RunInterruptResult(_))).and_then(|run| stopped_by.get(run)).cloned();
                    let kind = Kind::Event { at: moment.at, summary: false, stopped_by };
                    // An open request for a secret waits below everything.
                    if !moment.inherited && matches!(&**moment.item, TurnItem::SecretRequest(item) if item.secret_status == SecretStatus::Pending) {
                        secrets.push(Line { id, created_at: moment.created_at, kind, continues: false });
                    } else {
                        self.build.push(id, moment.created_at, kind);
                    }
                }
                Content::Message if moment.run().is_some() && compaction_reason(moment.item).is_some() => {
                    let run = moment.run().unwrap_or("");
                    if !compacted.contains(run) && on_header != Some(run) {
                        let active = compacting_run == Some(run);
                        let label = match &compactions[run] {
                            Some(reason) if active => compacting_label(reason),
                            _ if active => "Compacting context",
                            _ => "Context compaction",
                        };
                        self.build.push(format!("compaction:{run}"), moment.created_at, Kind::Compaction { label: label.into(), title: None, tokens: None, active, failure: None, done: false });
                        last_compaction = Some(Some(run));
                    }
                }
                Content::Message if moment.is_user() => self.build.push(id, moment.created_at, Kind::User { at: moment.at, after_own: false, before_own: false, continues_steer: false }),
                Content::Message => {
                    let in_progress = self.build.is_active_run(moment.run());
                    let is_final = self.finals.contains(moment.id) && !in_progress;
                    let may_be_empty = moment.run().is_some_and(|run| embedded.contains(run));
                    self.build.push(id, moment.created_at, Kind::Reply { at: moment.at, is_final, in_progress: in_progress || moment.is_streaming(), may_be_empty });
                }
            }
        }

        if working && header == moments.len() && has_header {
            self.build.push("working-indicator-row".into(), started_at, header_kind);
        }
        let shows_activity = working
            && !self.build.latest.turn_ended
            && steps_shown
            && !moments.last().is_some_and(Moment::is_streaming)
            && !is_compacting
            && !(is_compaction_run && !compaction_over)
            && !nothing_else
            && (has_failed || (!has_activity && self.build.latest.approvals.is_empty()));
        if shows_activity {
            if let Some(first) = tail.first().filter(|_| has_failed) {
                let (group, created_at) = (format!("work-group:{}", moments[*first].id), moments[*first].created_at);
                let expanded = self.build.folds.groups.contains(&group);
                self.build.push(ACTIVITY.into(), started_at, Kind::Thinking { waiting: 0, group: Some((group.clone(), expanded)) });
                if expanded {
                    self.build.opened(&group, created_at, &visible);
                }
                self.build.images(&group, created_at, &visible);
            } else {
                self.build.push(ACTIVITY.into(), started_at, Kind::Thinking { waiting, group: None });
            }
        }
        self.build.lines.extend(secrets);
        let lines = std::mem::take(&mut self.build.lines);
        self.created_threads(lines)
    }

    /// The lines of steps that follow each other: one running, a single one, or a group.
    fn steps(&mut self, first: &str, created_at: i64, group: Vec<Arc<Entry>>, has_activity: &mut bool) {
        let build = &mut self.build;
        let failed = |run: &str| Some(run) != build.unsettled && self.failed_runs.contains(run);
        let shown: Vec<Arc<Entry>> = group.into_iter().filter(|entry| entry.is_visible(build.runs_now(entry) || (entry.is_running() && entry.run().is_some_and(failed)))).collect();
        if shown.is_empty() {
            return;
        }
        let id = format!("work-group:{first}");
        let expanded = build.folds.groups.contains(&id);
        if let Some(entry) = latest_running(&shown, |entry| build.runs_now(entry)) {
            build.push(format!("work-live:{first}"), created_at, Kind::Live { entry: entry.clone(), entries: shown.clone(), group: id.clone(), expanded, active: true, thought: None });
            *has_activity = true;
        } else if let [entry] = &shown[..]
            && (entry.is_tool() || entry.is_notice())
        {
            let label = entry.single_label();
            build.push(first.into(), created_at, Kind::Work { entries: shown.clone(), expanded: false, label });
            build.images(&id, created_at, &shown);
            return;
        } else {
            let summary = match &shown[..] {
                [entry] => entry.label.clone(),
                _ => summarize(shown.iter().map(|entry| &**entry)),
            };
            let failed = shown.iter().rfind(|entry| entry.is_tool()).is_some_and(|entry| entry.has_failed());
            let icon = group_icon(shown.iter().map(|entry| &**entry));
            let run = shown[0].run().map(str::to_owned);
            build.push(format!("work-toggle:{first}"), created_at, Kind::Toggle { group: id.clone(), count: shown.len(), expanded, summary, icon, failed, run });
        }
        if expanded {
            build.opened(&id, created_at, &shown);
        }
        build.images(&id, created_at, &shown);
    }

    /// Repeats the threads a turn created under its answer, where a closed turn would hide them.
    fn created_threads(&self, lines: Vec<Line>) -> Vec<Line> {
        let mut created: HashMap<&str, Vec<&Moment>> = HashMap::new();
        for moment in self.moments.iter().filter(|moment| matches!(**moment.item, TurnItem::ThreadCreated(_))) {
            if let Some(run) = moment.run() {
                created.entry(run).or_default().push(moment);
            }
        }
        if created.is_empty() {
            return lines;
        }
        let run_of: HashMap<usize, &str> = self.moments.iter().filter(|moment| moment.is_reply()).filter_map(|moment| Some((moment.at, moment.run()?))).collect();
        let mut result = Vec::with_capacity(lines.len());
        for line in lines {
            let run = if let Kind::Reply { at, is_final: true, .. } = &line.kind { run_of.get(at) } else { None };
            result.push(line);
            for moment in run.and_then(|run| created.get(run)).into_iter().flatten() {
                let kind = Kind::Event { at: moment.at, summary: true, stopped_by: None };
                result.push(Line { id: format!("summary:{}", moment.id), created_at: moment.created_at, kind, continues: false });
            }
        }
        result
    }
}

fn hidden_tool(moment: &Moment, visibility: ToolCallVisibility) -> bool {
    if !matches!(visibility, ToolCallVisibility::HideSuccessful | ToolCallVisibility::HideAll) {
        return false;
    }
    matches!(**moment.item, TurnItem::CommandExecution(_) | TurnItem::FileChange(_) | TurnItem::FileSearch(_) | TurnItem::WebSearch(_) | TurnItem::DynamicTool(_))
        && moment.work().is_some_and(|entry| visibility == ToolCallVisibility::HideAll || entry.status == Some(super::Status::Completed) && !entry.has_failed())
}

fn deferred(moment: &Moment) -> Option<String> {
    moment.work().filter(|entry| entry.item.deferred_work().is_some()).map(|entry| entry.source_item.clone())
}

/// Subagents still working at the end of a run that has done nothing since it launched them.
fn waited_agents(moments: &[Moment], run: &str) -> usize {
    let is_own_reply = |moment: &Moment| moment.is_reply() && !moment.is_streaming() && moment.run() == Some(run);
    count_live(moments.iter().rev().filter(|moment| !is_own_reply(moment)).take_while(|moment| moment.is_subagent() && moment.run() == Some(run)).map(|moment| &**moment.item))
}

/// Moves the buttons of a reply below the work that followed it, and marks lines that belong together.
fn finish(lines: Vec<Line>, projection: &Projection) -> Vec<Line> {
    let run_at = |at: usize| projection.rows[at].item.run_id();
    let mut meta_after: HashMap<usize, (usize, String)> = HashMap::new();
    let mut moved = HashSet::new();
    for (index, line) in lines.iter().enumerate() {
        let Kind::Reply { at, is_final: true, .. } = line.kind else { continue };
        let Some(run) = run_at(at) else { continue };
        let (mut last, mut has_steps) = (None, false);
        for (index, line) in lines.iter().enumerate().skip(index + 1) {
            let counts = match &line.kind {
                Kind::Reply { .. } | Kind::User { .. } => break,
                Kind::Toggle { run: own, .. } => own.as_deref() == Some(run),
                Kind::Event { at, summary, .. } => (*summary || matches!(*projection.rows[*at].item, TurnItem::RunInterruptResult(_))) && run_at(*at) == Some(run),
                Kind::Work { entries, expanded, .. } if entries.iter().any(|entry| entry.run() == Some(run)) => {
                    let is_step = |entry: &Arc<Entry>| entry.is_tool() || matches!(&*entry.item, TurnItem::Error(item) if item.status == ItemStatus::Failed);
                    has_steps || (!expanded && entries.iter().any(is_step))
                }
                _ => false,
            };
            if counts {
                (last, has_steps) = (Some(index), true);
            }
        }
        if let Some(last) = last {
            meta_after.insert(last, (at, line.id.clone()));
            moved.insert(index);
        }
    }
    let mut result: Vec<Line> = Vec::with_capacity(lines.len() + meta_after.len());
    for (index, mut line) in lines.into_iter().enumerate() {
        if moved.contains(&index)
            && let Kind::Reply { is_final, .. } = &mut line.kind
        {
            *is_final = false;
        }
        let created_at = line.created_at;
        result.push(line);
        if let Some((at, id)) = meta_after.remove(&index) {
            result.push(Line { id: format!("assistant-meta:{id}"), created_at, kind: Kind::ReplyMeta { at }, continues: false });
        }
    }
    let is_work = |line: &Line| match &line.kind {
        Kind::Work { .. } | Kind::Toggle { .. } | Kind::Live { .. } | Kind::Thinking { .. } | Kind::Subagents { .. } => true,
        Kind::Event { at, .. } => matches!(*projection.rows[*at].item, TurnItem::RunInterruptResult(_)),
        _ => false,
    };
    // Whether a line is a message the user typed, and whether it is a steer.
    let own = |line: &Line| match &line.kind {
        Kind::User { at, .. } => match &*projection.rows[*at].item {
            TurnItem::UserMessage(message) if attribution(message).1.is_none() => Some(super::is_steer(&projection.rows[*at].item)),
            _ => None,
        },
        _ => None,
    };
    let kinds: Vec<(bool, Option<bool>)> = result.iter().map(|line| (is_work(line), own(line))).collect();
    for (index, line) in result.iter_mut().enumerate() {
        let next = kinds.get(index + 1);
        line.continues = kinds[index].0 && next.is_some_and(|next| next.0);
        if let (Kind::User { after_own, before_own, continues_steer, .. }, Some(steer)) = (&mut line.kind, kinds[index].1) {
            let above = index.checked_sub(1).and_then(|index| kinds[index].1);
            *after_own = above.is_some();
            *before_own = next.is_some_and(|next| next.1.is_some());
            *continues_steer = steer && above == Some(true);
        }
    }
    result
}
