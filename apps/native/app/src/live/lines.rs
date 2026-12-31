//! Turns the lines of a thread's work into what the timeline draws.
use crate::timeline::item::{Agent, AgentState, Body, Fold, Item, Kind, Meta, Picture, Source, State, Step, Text, Tone, User};
use gpui_kit::SharedString;
use rs3_core::{moves::{self, Answer, Shown}, state::{
    Item as _, Projection,
    worklog::{self, Attribution, Delivery, Entry, Line, Status, millis},
}, workspace::relations};
use rs3_wire::generated::{
    OrchestrationV2ProviderFailureClass as FailureClass, OrchestrationV2ThreadReference as Reference, OrchestrationV2TurnItem as TurnItem,
    OrchestrationV2TurnItemForkSource as ForkSource, OrchestrationV2TurnItemStatus as ItemStatus, OrchestrationV2TurnItemSubagent as Subagent, Visibility as Origin,
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

/// What the words of a line depend on besides the records.
pub struct Context<'a> {
    pub environment: &'a str,
    /// The folder the thread works in, which paths are shown relative to.
    pub root: Option<&'a str>,
    /// Whether a turn's reply can start another thread.
    pub forks: bool,
    pub projection: &'a Projection,
    pub opened: &'a HashSet<String>,
    /// Bodies the server had left out, by item. None: asked for.
    pub bodies: &'a HashMap<String, Result<Option<Arc<TurnItem>>, SharedString>>,
    /// Anchors of folded work, and whether loading them failed.
    pub loads: &'a HashMap<String, bool>,
}

fn shared(text: impl Into<String>) -> SharedString {
    SharedString::from(text.into())
}

/// The item a line starts with, which a gap in the history can stand before.
pub fn first_item<'a>(line: &'a Line, projection: &'a Projection) -> Option<&'a str> {
    let at = match &line.kind {
        worklog::Kind::User { at, .. } | worklog::Kind::Reply { at, .. } | worklog::Kind::Plan { at } | worklog::Kind::Event { at, .. } => *at,
        worklog::Kind::Subagents { rows, .. } => rows[0],
        worklog::Kind::Work { entries, .. } => return entries.first().map(|entry| entry.source_item.as_str()),
        _ => return None,
    };
    Some(&projection.rows[at].source_item_id)
}

pub fn items(line: &Line, context: &Context, items: &mut Vec<Item>) {
    let item = |id: &str, kind: Kind| Item { id: shared(id), kind, continues: line.continues };
    let row = |at: usize| &context.projection.rows[at];
    let kind = match &line.kind {
        worklog::Kind::User { at, after_own, before_own, continues_steer } => {
            let TurnItem::UserMessage(message) = &*row(*at).item else { return };
            if message.fresh_context == Some(true) {
                items.push(Item { id: format!("fresh:{}", line.id).into(), kind: divider("eraser", "New session"), continues: false });
            }
            if moves::is_arrival(&message.message_id, message.linked_sender.is_some()) {
                let from = message.linked_sender.as_ref().and_then(|from| from.environment_label.as_deref()).unwrap_or("another node");
                items.push(item(&line.id, Kind::Divider { icon: "monitor-up", label: "Thread moved".into(), detail: format!("from {from}").into(), failed: false, thread: None }));
                return;
            }
            user(message, *after_own, *before_own, *continues_steer, line.created_at, context)
        }
        worklog::Kind::Reply { at, is_final, may_be_empty, .. } => {
            let held = row(*at);
            let TurnItem::AssistantMessage(message) = &*held.item else { return };
            let is_blank = message.text.trim().is_empty() && !message.streaming;
            if is_blank && *may_be_empty {
                return;
            }
            let was_cut = message.status == ItemStatus::Interrupted;
            let meta = (*is_final || was_cut).then(|| meta(held, context)).map(|meta| if *is_final { meta } else { Meta { at: 0, fork: None, ..meta } });
            let text = match () {
                _ if message.streaming => Text::Own(message.text.clone()),
                _ if is_blank => Text::Own("(empty response)".into()),
                _ => Text::Shared(held.item.clone()),
            };
            Kind::Reply { text, streaming: message.streaming, meta }
        }
        worklog::Kind::ReplyMeta { at } => Kind::Meta { text: Text::Shared(row(*at).item.clone()), meta: meta(row(*at), context) },
        worklog::Kind::Plan { at } => {
            let streaming = matches!(&*row(*at).item, TurnItem::ProposedPlan(plan) if plan.streaming);
            Kind::Plan { text: Text::Shared(row(*at).item.clone()), streaming }
        }
        worklog::Kind::McpApp { at, server, tool } => Kind::App { item: shared(&row(*at).source_item_id), label: format!("Open MCP app · {server} · {tool}").into() },
        worklog::Kind::Html { at, title } => Kind::App { item: shared(&row(*at).source_item_id), label: format!("Open HTML page · {title}").into() },
        worklog::Kind::Sent { text, .. } => Kind::Reply { text: Text::Own(text.clone()), streaming: false, meta: None },
        worklog::Kind::Work { entries, expanded, label } => {
            for (index, entry) in entries.iter().enumerate() {
                let label = label.clone().unwrap_or_else(|| entry.display_label(context.root));
                items.push(Item { id: shared(entry.id()), kind: step(entry, label, *expanded, context), continues: line.continues || index + 1 < entries.len() });
            }
            return;
        }
        worklog::Kind::Live { entry, group, expanded, active, thought, .. } => {
            let thought = thought.as_ref().map(|thought| (Arc::ptr_eq(thought, entry), thought.thought_line())).filter(|(_, line)| !line.is_empty() && !expanded);
            let fold = Fold::Group(shared(group));
            let is_status = matches!(thought, Some((true, _)));
            if let Some((_, text)) = thought {
                let kind = Kind::Group { fold: fold.clone(), label: shared(text), icon: "brain", failed: false, open: *expanded, at: line.created_at };
                items.push(Item { id: format!("thought:{}", line.id).into(), kind, continues: true });
            }
            let label = if is_status { if *active { "Thinking".into() } else { "Thought".into() } } else { entry.live_label(context.root, *active) };
            let failed = entry.has_failed();
            match *active && !failed {
                true => Kind::Thinking { label: shared(label), icon: entry.icon(), fold: Some((fold, *expanded)) },
                false => Kind::Group { fold, label: shared(label), icon: entry.icon(), failed, open: *expanded, at: line.created_at },
            }
        }
        worklog::Kind::Working { compacting, agents } => Kind::Working {
            since: line.created_at,
            compacting: *compacting,
            fold: agents.as_ref().map(|agents| (Fold::Group(shared(&agents.group)), agents.expanded)),
            running: agents.as_ref().map_or(0, |agents| agents.running),
        },
        worklog::Kind::Thinking { waiting, group } => Kind::Thinking {
            label: match waiting {
                0 => "Thinking".into(),
                1 => "Waiting on a subagent".into(),
                count => format!("Waiting on {count} subagents").into(),
            },
            icon: if *waiting > 0 { "bot" } else { "brain" },
            fold: group.as_ref().map(|(group, open)| (Fold::Group(shared(group)), *open)),
        },
        worklog::Kind::Toggle { group, expanded, summary, icon, failed, .. } => {
            Kind::Group { fold: Fold::Group(shared(group)), label: shared(summary), icon, failed: *failed, open: *expanded, at: line.created_at }
        }
        worklog::Kind::Images(images) => Kind::Pictures(images.iter().map(|image| picture(image, context)).collect()),
        worklog::Kind::TurnFold { key, label, expanded, running, deferred } => {
            let state = |failed: bool| deferred.iter().any(|anchor| context.loads.get(anchor) == Some(&failed));
            Kind::Turn { fold: Fold::Run(shared(key)), label: shared(label), open: *expanded, running: *running, loading: state(false), failed: state(true) }
        }
        worklog::Kind::AttemptFold { attempt, expanded, deferred } => {
            let state = |failed: bool| deferred.iter().any(|anchor| context.loads.get(anchor) == Some(&failed));
            Kind::Turn { fold: Fold::Attempt(shared(attempt)), label: "Superseded attempt".into(), open: *expanded, running: 0, loading: state(false), failed: state(true) }
        }
        worklog::Kind::Compaction { label, title, tokens, active, failure, .. } => {
            let words = title.map_or(label.as_str(), |title| if *active || failure.is_some() { label } else { title });
            let counts = tokens.as_ref().filter(|_| title.is_some()).map(|(before, after)| format!("{before} → {after} tokens"));
            let detail = failure.clone().flatten().or(counts).unwrap_or_default();
            Kind::Divider { icon: "minimize", label: shared(words), detail: shared(detail), failed: failure.is_some(), thread: None }
        }
        worklog::Kind::Event { at, summary, stopped_by } => match event(row(*at), *summary, stopped_by.as_deref(), context) {
            Some(kind) => kind,
            None => return,
        },
        worklog::Kind::Subagents { rows, more } => {
            let is_shown = |at: &&usize| matches!(*row(**at).item, TurnItem::Subagent(_));
            let last = rows.len() - 1;
            for (index, at) in rows.iter().filter(is_shown).enumerate() {
                let TurnItem::Subagent(subagent) = &*row(*at).item else { continue };
                items.push(Item { id: shared(&subagent.id), kind: Kind::Agent(agent(subagent, context)), continues: line.continues || index < last || more.is_some() });
            }
            let Some(more) = more else { return };
            items.push(item(&more.group, Kind::MoreAgents { fold: Fold::Group(shared(&more.group)), count: more.count, open: more.expanded }));
            return;
        }
    };
    items.push(item(&line.id, kind));
}

fn divider(icon: &'static str, label: &str) -> Kind {
    Kind::Divider { icon, label: shared(label), detail: "".into(), failed: false, thread: None }
}

fn meta(row: &rs3_core::state::Row, context: &Context) -> Meta {
    let TurnItem::AssistantMessage(message) = &*row.item else { return Meta { at: 0, status: None, fork: None } };
    let is_whole = message.status == ItemStatus::Completed;
    Meta {
        at: millis(&message.updated_at),
        status: (!is_whole).then(|| shared(message.status.as_str())),
        fork: message.run_id.as_ref().filter(|_| is_whole && context.forks).map(|run| (shared(&row.source_thread_id), shared(run))),
    }
}

fn user(message: &rs3_wire::generated::OrchestrationV2TurnItemUserMessage, after_own: bool, before_own: bool, continues_steer: bool, at: i64, context: &Context) -> Kind {
    let (text, author) = worklog::attribution(message);
    let delivery = worklog::delivery(message, continues_steer).map(|(is_steer, delivery)| match delivery {
        Delivery::Failed if is_steer => ("Steer · Not sent", true),
        Delivery::Failed => ("Not sent", true),
        Delivery::Cancelled => ("Steer · Cancelled", true),
        Delivery::Unread => ("Steer · waiting to be read", false),
        Delivery::Delivered => ("Steer", false),
    });
    let from = message.sender_thread_id.as_ref().filter(|_| author == Some(Attribution::Agent));
    Kind::User(User {
        message: shared(&message.message_id),
        text: shared(text),
        author: author.map(|author| match author {
            Attribution::Automation => "Automation".into(),
            Attribution::Agent => "Agent".into(),
            Attribution::Rs3 => "rs3".into(),
        }),
        from: from.map(|thread| format!("{}/{thread}", context.environment).into()),
        delivery,
        attachments: message.attachments.iter().filter_map(crate::attachments::from_wire).collect(),
        at,
        after_own,
        before_own,
        replies: message.context.iter().flat_map(|context| &context.records).filter_map(rs3_core::cite::Replied::read).collect(),
    })
}

fn picture(image: &worklog::Image, context: &Context) -> Picture {
    let name = image.path.rsplit(['/', '\\']).next().unwrap_or(&image.path);
    let thread = shared(&context.projection.thread.id);
    Picture { source: Source::File { thread, path: shared(&image.path) }, name: shared(name), size: image.size, pending: image.pending }
}

fn local_thread(reference: &Reference, context: &Context) -> SharedString {
    format!("{}/{}", reference.environment_id.as_deref().unwrap_or(context.environment), reference.thread_id).into()
}

fn step(entry: &Entry, label: String, nested: bool, context: &Context) -> Kind {
    if let TurnItem::Error(error) = &*entry.item
        && error.status == ItemStatus::Failed
    {
        let limited = error.failure.class == FailureClass::UsageLimit;
        let reset = error.failure.reset_at.as_ref().and_then(Option::as_deref).filter(|_| limited).map(millis);
        let label = match reset {
            _ if !limited => entry.label.clone(),
            Some(at) => format!("Usage limit reached. Retry after {}.", crate::timeline::time::upcoming(at)),
            None => "Usage limit reached.".into(),
        };
        let text = if limited { SharedString::default() } else { shared(&error.failure.message) };
        return Kind::Problem { label: shared(label), text, warning: limited, at: millis(&error.updated_at) };
    }
    let failed = entry.has_failed();
    let is_open = context.opened.contains(entry.id());
    let missing = worklog::needs_fetch(&entry.item);
    let full = context.bodies.get(&entry.source_item);
    let body = match full {
        _ if !is_open => Body::Closed,
        Some(Err(reason)) => Body::Failed(reason.clone()),
        Some(Ok(Some(item))) => Body::Open(worklog::blocks(item, context.root)),
        Some(Ok(None)) => Body::Loading,
        None if missing => Body::Loading,
        None => Body::Open(worklog::blocks(&entry.item, context.root)),
    };
    let mut detail = String::new();
    let mut label = label;
    let mut thread = None;
    match &*entry.item {
        TurnItem::UserInputRequest(request) => {
            if let Some(first) = request.questions.first() {
                label = first.question.clone();
            }
            if let Some(answer) = &request.question_answer {
                let asked: Vec<_> = answer.question_text_by_id.iter().flatten().map(|(_, text)| text.trim()).filter(|text| !text.is_empty()).collect();
                if !asked.is_empty() {
                    label = asked.join(" · ");
                }
                detail = answers(&answer.answers);
            }
            thread = request.answered_by.as_ref().map(|by| local_thread(by, context));
        }
        TurnItem::ThreadCreated(created) => {
            label = created.title.as_ref().map_or(label, |title| format!("Created thread · {title}"));
            thread = Some(format!("{}/{}", context.environment, created.target_thread_id).into());
        }
        TurnItem::Notification(notice) => thread = notice.threads.iter().flatten().next().map(|thread| local_thread(thread, context)),
        _ if entry.is_reasoning() => label = if is_open { if entry.is_running() { "Thinking".into() } else { "Thought".into() } } else { worklog::plain(&label) },
        _ => {}
    }
    let tone = match () {
        _ if entry.is_warning() => Tone::Warning,
        _ if failed && (!entry.is_tool() || matches!(*entry.item, TurnItem::Error(_))) => Tone::Danger,
        _ => Tone::Plain,
    };
    Kind::Step(Step {
        diff: matches!(&*entry.item, TurnItem::FileChange(_)).then(|| shared(&entry.source_item)),
        fold: Fold::Step(shared(entry.id())),
        question: matches!(&*entry.item, TurnItem::UserInputRequest(_)),
        label: shared(label),
        detail: shared(detail),
        icon: if tone == Tone::Plain { entry.icon() } else { "circle-alert" },
        state: match entry.status {
            _ if failed => State::Failed,
            Some(Status::Running) => State::Running,
            _ => State::Done,
        },
        tone,
        at: if matches!(*entry.item, TurnItem::SystemNotice(_)) { 0 } else { millis(entry.item.started_at().unwrap_or(entry.item.updated_at())) },
        opens: worklog::has_detail(&entry.item),
        body,
        nested,
        thread,
        origin: (shared(&entry.source_thread), shared(&entry.source_item)),
    })
}

/// The chosen options and typed words of an answer on one line.
fn answers(answers: &serde_json::Value) -> String {
    fn collect(value: &serde_json::Value, texts: &mut Vec<String>) {
        match value {
            serde_json::Value::String(text) if !text.trim().is_empty() => texts.push(worklog::plain(text)),
            serde_json::Value::Array(values) => values.iter().for_each(|value| collect(value, texts)),
            serde_json::Value::Object(values) => values.values().for_each(|value| collect(value, texts)),
            _ => {}
        }
    }
    let mut texts = vec![];
    collect(answers, &mut texts);
    if texts.is_empty() { "None selected".into() } else { texts.join(" · ") }
}

fn agent(item: &Subagent, context: &Context) -> Agent {
    // The record is newer than the step that launched it.
    let record = context.projection.subagents.iter().rfind(|subagent| subagent.id == item.subagent_id);
    let status = record.map_or(&item.status, |record| &record.status);
    let state = match status {
        ItemStatus::Pending | ItemStatus::Waiting => AgentState::Waiting,
        ItemStatus::Running => AgentState::Running,
        ItemStatus::Idle => AgentState::Idle,
        ItemStatus::Completed => AgentState::Done,
        ItemStatus::Failed => AgentState::Failed,
        _ => AgentState::Stopped,
    };
    let filled = |text: Option<&String>| text.map(|text| text.trim()).filter(|text| !text.is_empty()).map(str::to_owned);
    let result = filled(record.and_then(|record| record.result.as_ref()).or(item.result.as_ref()));
    let progress = filled(record.and_then(|record| record.progress.as_ref()).or(item.progress.as_ref()));
    let is_over = matches!(state, AgentState::Done | AgentState::Failed | AgentState::Stopped);
    let detail = if is_over { result.or(progress) } else { progress.or(result) };
    let remote = record.and_then(|record| record.remote_child.as_ref()).or(item.remote_child.as_ref());
    let child = item.child_thread_id.as_ref().or(record.and_then(|record| record.child_thread_id.as_ref()));
    let title = item.title.as_deref().filter(|title| !title.is_empty()).unwrap_or("Subagent");
    let time = |text: Option<&String>| text.map(|text| millis(text));
    Agent {
        title: shared(title.strip_prefix("Subagent:").map_or(title, str::trim_start)),
        elsewhere: remote.map(|remote| (shared(&remote.label), relations::standing(status.as_str(), remote))),
        detail: shared(detail.map(|detail| worklog::preview(&detail)).unwrap_or_default()),
        state,
        started: time(record.map_or(item.started_at.as_ref(), |record| record.started_at.as_ref())),
        ended: time(record.map_or(item.completed_at.as_ref(), |record| record.completed_at.as_ref())),
        thread: match remote {
            Some(remote) => Some(format!("{}/{}", remote.environment_id, remote.thread_id).into()),
            None => child.map(|child| format!("{}/{child}", context.environment).into()),
        },
    }
}

fn event(row: &rs3_core::state::Row, summary: bool, stopped_by: Option<&str>, context: &Context) -> Option<Kind> {
    let to = |thread: &str| SharedString::from(format!("{}/{thread}", context.environment));
    let waits = |label: &str, reason: &str, is_open: bool| {
        let detail = if is_open { format!("{reason} · answer it in the web app") } else { reason.to_owned() };
        Some(Kind::Divider { icon: "message-circle", label: shared(label), detail: shared(worklog::one_line(&detail)), failed: false, thread: None })
    };
    match &*row.item {
        TurnItem::RunInterruptResult(item) => {
            let thread = stopped_by.map(|thread| (to(thread), "Open the thread that stopped it"));
            Some(Kind::Divider { icon: "circle-stop", label: "Run interrupted".into(), detail: shared(&item.message), failed: false, thread })
        }
        TurnItem::Fork(item) => {
            let (label, thread, action) = match &item.source {
                ForkSource::Run(source) => ("Forked from conversation", &source.thread_id, "Open source conversation"),
                _ => ("Conversation fork", &item.target_thread_id, "Open fork"),
            };
            Some(Kind::Divider { icon: "git-fork", label: label.into(), detail: "".into(), failed: false, thread: Some((to(thread), action)) })
        }
        TurnItem::Handoff(item) => {
            let model = |model: &str| model.rsplit('/').next().unwrap_or(model).to_owned();
            let from: Vec<String> = item.from_model_selections.iter().flatten().map(|selection| model(&selection.model)).collect();
            let to = item.to_model.as_deref().map_or(item.to_provider_instance_id.clone(), model);
            let detail = if from.is_empty() { to } else { format!("{} → {to}", from.join(", ")) };
            Some(Kind::Divider { icon: "arrow-right-left", label: "Context handoff".into(), detail: shared(detail), failed: item.status == ItemStatus::Failed, thread: None })
        }
        TurnItem::ThreadCreated(item) if summary => {
            Some(Kind::Created { title: shared(item.title.as_deref().unwrap_or("Created thread")), thread: to(&item.target_thread_id) })
        }
        TurnItem::SecretRequest(item) => waits(&item.label, &item.reason, false),
        TurnItem::LinkRequest(item) => waits(item.label.as_deref().unwrap_or("Link request"), &item.reason, item.link_status.as_str() == "pending"),
        TurnItem::FeedbackRequest(_) => waits(row.item.title().unwrap_or("Feedback request"), "", false),
        TurnItem::HandoffRequest(item) => {
            let (icon, detail, failed) = match moves::shown(item, row.visibility == Origin::Local) {
                Shown::Pending => ("monitor-up", "Waiting for your answer".into(), false),
                Shown::Elsewhere(label) => ("lock", label.into(), false),
                Shown::Answered { answer: Answer::Failed, label, detail } => ("triangle-alert", detail.map_or(label.clone(), |detail| format!("{label}: {detail}")), true),
                Shown::Answered { answer, label, .. } => (if answer == Answer::Accepted { "check" } else { "minus" }, label, false),
            };
            Some(Kind::Divider { icon, label: "Move to another node".into(), detail: shared(worklog::one_line(&detail)), failed, thread: None })
        }
        _ => None,
    }
}

pub fn setup(snapshot: &rs3_wire::generated::WorktreeSetupSnapshot, opened: &HashSet<String>) -> Item {
    use rs3_wire::generated::{ProjectCloneSnapshotPhase as Phase, WorktreeSetupStageId as Stage, WorktreeSetupStageStatus as Status};
    let (label, state, tone) = match snapshot.phase {
        Phase::Done if snapshot.stages.iter().any(|stage| stage.status == Status::Failed) => ("Worktree ready, setup script failed", State::Failed, Tone::Warning),
        Phase::Done => ("Worktree ready", State::Done, Tone::Plain),
        Phase::Failed => ("Worktree setup failed", State::Failed, Tone::Danger),
        Phase::Cancelled => ("Worktree setup cancelled", State::Done, Tone::Plain),
        _ => ("Setting up worktree…", State::Running, Tone::Plain),
    };
    let id = format!("worktree-setup:{}", snapshot.thread_id);
    let body = if opened.contains(&id) {
        let mut blocks = vec![];
        for stage in &snapshot.stages {
            let name = match stage.id {
                Stage::CheckProject => "Check project",
                Stage::Fetch => "Fetch",
                Stage::Checkout => "Checkout",
                Stage::Submodules => "Submodules",
                Stage::SetupScript => "Setup script",
                Stage::Agent => "Agent",
                _ => continue,
            };
            let percent = stage.percent.map(|percent| format!(" · {percent}%")).unwrap_or_default();
            let name = format!("{name} · {}{percent}", stage.status.as_str());
            let text = stage.detail.iter().chain(&stage.tail).cloned().collect::<Vec<_>>().join("\n");
            blocks.push(worklog::Block::Input { name, text, language: None });
        }
        Body::Open(blocks)
    } else {
        Body::Closed
    };
    let step = Step {
        diff: None,
        fold: Fold::Step(shared(&id)), question: false, label: label.into(), detail: shared(snapshot.error.as_deref().or(snapshot.branch.as_deref()).unwrap_or("")),
        icon: "git-fork", state, tone, at: millis(&snapshot.started_at), opens: !snapshot.stages.is_empty(), body, nested: false, thread: None,
        origin: (shared(&snapshot.thread_id), shared(&id)),
    };
    Item { id: shared(id), kind: Kind::Step(step), continues: false }
}
