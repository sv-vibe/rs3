//! One step of an agent's work and the words, icon and state its row shows. Port of the entries in
//! `session-logic.ts`, of `work-log/presentation.ts` and of `work-log/entryIcon.ts`.
use super::{
    activity::{self, Activity, FileAction},
    command, thought,
    tools::{self, Outcome},
};
use crate::state::item::Item as _;
use rs3_wire::generated::{
    OrchestrationV2ProviderFailureClass as FailureClass, OrchestrationV2NotificationOutcome as NoticeOutcome, OrchestrationV2NotificationSource as Source,
    OrchestrationV2PlanStepStatus as StepStatus, OrchestrationV2TurnItem as TurnItem, OrchestrationV2TurnItemCompaction as Compaction,
    OrchestrationV2TurnItemError as ProviderError, OrchestrationV2TurnItemStatus as ItemStatus, ToolActivitySurface as Surface,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    sync::{Arc, OnceLock},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Status {
    Running,
    Completed,
    Failed,
    Declined,
    Stopped,
    Idle,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tone {
    Thinking,
    Tool,
    Info,
}

/// What a row did, to describe several of them in one sentence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    LinkPr,
    UnlinkPr,
    ListPrs,
    WatchPr,
    UnwatchPr,
    Read,
    Edit,
    Command,
    ThreadCreate,
    FileSearch,
    CodeSearch,
    Search,
    Other,
    Update,
}

#[derive(Debug)]
pub struct Entry {
    pub item: Arc<TurnItem>,
    /// Names the item to the server, also when it comes from the thread this one was forked from.
    pub source_item: String,
    pub source_thread: String,
    pub label: String,
    pub detail: Option<String>,
    pub tone: Tone,
    /// None for a notice, which has no state of its own.
    pub status: Option<Status>,
    pub changed_files: Vec<String>,
    tool_title: Option<String>,
    action: OnceLock<Action>,
    failed: OnceLock<bool>,
}

/// `1.53K`, `12.4K` or `3M`, as `formatTokens` writes them.
fn tokens(count: i64) -> String {
    let count = count.max(0) as f64;
    if count < 1000. {
        return format!("{count}");
    }
    let unit = (1..=3).find(|unit| *unit == 3 || count / 1000f64.powi(*unit) < 999.5).unwrap_or(3);
    let scaled = count / 1000f64.powi(unit);
    let digits = if scaled >= 100. { 0 } else if scaled >= 10. { 1 } else { 2 };
    let text = format!("{:.*}", digits, (scaled * 10f64.powi(digits as i32)).round() / 10f64.powi(digits as i32));
    let text = if digits > 0 { text.trim_end_matches('0').trim_end_matches('.') } else { &text };
    format!("{text}{}", ["K", "M", "B"][unit as usize - 1])
}

pub fn is_active(status: Option<&ItemStatus>) -> bool {
    matches!(status, Some(ItemStatus::Pending | ItemStatus::Running | ItemStatus::Waiting))
}

pub fn compaction_tokens(item: &Compaction) -> Option<(String, String)> {
    let counts = item.before_token_count.zip(item.after_token_count).filter(|_| item.status != ItemStatus::Running);
    counts.map(|(before, after)| (tokens(before), tokens(after)))
}

fn compaction_label(item: &Compaction) -> String {
    match item.status {
        ItemStatus::Failed => "Context compaction failed".into(),
        ItemStatus::Cancelled | ItemStatus::Interrupted => "Context compaction stopped".into(),
        _ if is_active(Some(&item.status)) => "Compacting context".into(),
        _ => compaction_tokens(item).map_or_else(|| "Context compacted".into(), |(before, after)| format!("Context compacted {before} → {after} tokens")),
    }
}

/// The label and detail of a provider's error, with its retries.
fn error_words(item: &ProviderError) -> (String, String) {
    let limited = item.failure.class == FailureClass::UsageLimit;
    let title = item.title.as_deref().map(str::trim).filter(|title| !title.is_empty());
    let Some(retry) = &item.retry else {
        let label = if limited { "Usage limit reached" } else { title.unwrap_or("Provider error") };
        return (label.to_owned(), item.failure.message.clone());
    };
    let progress = retry.max_attempts.map_or(retry.attempt.to_string(), |max| format!("{}/{max}", retry.attempt));
    let retries = if retry.attempt == 1 { "retry" } else { "retries" };
    let label = match item.status {
        ItemStatus::Running => format!("Retrying provider ({progress})"),
        ItemStatus::Completed => format!("Provider recovered ({progress} {retries})"),
        ItemStatus::Failed if limited => format!("Usage limit reached after {progress} {retries}"),
        ItemStatus::Failed => format!("Provider error after {progress} {retries}"),
        _ => format!("Provider retry stopped ({progress})"),
    };
    let delay = retry.retry_delay_ms.filter(|delay| *delay > 0 && item.status == ItemStatus::Running).map_or(String::new(), |delay| match delay {
        ..1000 => format!(" Retrying in {delay}ms."),
        _ => {
            let seconds = format!("{:.1}", delay as f64 / 1000.);
            format!(" Retrying in {}s.", seconds.strip_suffix(".0").unwrap_or(&seconds))
        }
    });
    (label, item.failure.message.clone() + &delay)
}

fn lifecycle(item: &TurnItem) -> Status {
    match item.status() {
        Some(ItemStatus::Failed) => Status::Failed,
        Some(ItemStatus::Idle) => Status::Idle,
        Some(ItemStatus::Cancelled | ItemStatus::Interrupted) => if item.non_execution_kind() == Some("declined") { Status::Declined } else { Status::Stopped },
        status if is_active(status) => Status::Running,
        _ => Status::Completed,
    }
}

fn is_blank(text: &str) -> bool {
    text.trim().is_empty()
}

pub fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Entry {
    pub fn new(item: Arc<TurnItem>, source_item: &str, source_thread: &str) -> Self {
        let title = item.title().map(str::trim).filter(|title| !title.is_empty()).map(str::to_owned);
        let mut entry = Self {
            source_item: source_item.to_owned(),
            source_thread: source_thread.to_owned(),
            label: String::new(),
            detail: None,
            tone: Tone::Info,
            status: Some(lifecycle(&item)),
            changed_files: vec![],
            tool_title: None,
            action: OnceLock::new(),
            failed: OnceLock::new(),
            item: item.clone(),
        };
        let or = |other: &str| title.clone().unwrap_or_else(|| other.to_owned());
        let some = |text: &str| (!text.is_empty()).then(|| text.to_owned());
        match &*item {
            TurnItem::Notification(notice) => (entry.label, entry.status) = (notice.summary.clone(), None),
            TurnItem::ThreadCreated(_) => (entry.label, entry.tone) = ("Created thread".into(), Tone::Tool),
            TurnItem::Compaction(item) => (entry.label, entry.detail) = (compaction_label(item), item.summary.as_deref().and_then(some)),
            TurnItem::Reasoning(item) => (entry.label, entry.detail, entry.tone) = (or("Thinking"), some(&item.text), Tone::Thinking),
            TurnItem::CommandExecution(_) => (entry.label, entry.tool_title, entry.tone) = (or("Ran command"), Some(or("Command")), Tone::Tool),
            TurnItem::FileChange(item) => {
                let changes = item.changes.as_deref().unwrap_or_default();
                entry.label = or(&if changes.len() > 1 { format!("Changed {} files", changes.len()) } else { format!("Changed {}", item.file_name) });
                entry.changed_files = if changes.is_empty() { vec![item.file_name.clone()] } else { changes.iter().map(|change| change.path.clone()).collect() };
                (entry.tool_title, entry.tone) = (Some(or("File change")), Tone::Tool);
            }
            TurnItem::FileSearch(item) => {
                let searched = item.pattern.as_deref().map(str::trim).filter(|pattern| !pattern.is_empty()).map(|pattern| format!("Searched {pattern}"));
                entry.label = or(searched.as_deref().unwrap_or("Searched files"));
                (entry.detail, entry.tool_title, entry.tone) = (item.pattern.as_deref().and_then(some), Some(or("File search")), Tone::Tool);
            }
            TurnItem::WebSearch(item) => {
                entry.label = or("Searched the web");
                (entry.detail, entry.tool_title, entry.tone) = (item.patterns.as_ref().filter(|patterns| !patterns.is_empty()).map(|patterns| patterns.join(", ")), Some(or("Web search")), Tone::Tool);
            }
            TurnItem::SystemNotice(item) => entry.label = item.message.clone(),
            TurnItem::Error(item) => {
                let (label, detail) = error_words(item);
                (entry.label, entry.detail) = (label, Some(detail));
            }
            TurnItem::DynamicTool(item) => {
                let name = item.tool_name.as_deref();
                let label = match activity::classify(name) {
                    Activity::Read => activity::read_label(activity::file_paths(&item.input).first().map_or("", String::as_str), 0),
                    Activity::Search => activity::search_label(&json!({ "input": item.input })).unwrap_or_else(|| name.unwrap_or("Tool call").to_owned()),
                    _ => name.unwrap_or("Tool call").to_owned(),
                };
                (entry.label, entry.tool_title, entry.tone) = (or(&label), Some(or(name.unwrap_or("Tool"))), Tone::Tool);
            }
            TurnItem::TodoList(item) => {
                let done = item.steps.iter().filter(|step| step.status == StepStatus::Completed).count();
                let current = item.steps.iter().find(|step| step.status == StepStatus::Running).or_else(|| item.steps.iter().find(|step| step.status == StepStatus::Pending));
                entry.label = format!("Tasks {done}/{}", item.steps.len()) + &current.map_or(String::new(), |step| format!(" · {}", step.text));
            }
            TurnItem::ApprovalRequest(item) => {
                (entry.label, entry.tone) = (or("Approval requested"), Tone::Tool);
                entry.detail = Some(item.prompt.clone().unwrap_or_else(|| item.request_kind.as_str().to_owned()));
            }
            TurnItem::UserInputRequest(item) => (entry.label, entry.tone) = (or(if item.question_answer.is_some() { "Answered questions" } else { "Input requested" }), Tone::Tool),
            TurnItem::Subagent(_) => (entry.label, entry.tone) = (or("subagent"), Tone::Tool),
            _ => entry.label = or("step"),
        }
        entry
    }

    pub fn id(&self) -> &str {
        self.item.id()
    }

    pub fn run(&self) -> Option<&str> {
        self.item.run_id()
    }

    pub fn is_tool(&self) -> bool {
        self.tone != Tone::Info
    }

    pub fn is_reasoning(&self) -> bool {
        matches!(*self.item, TurnItem::Reasoning(_))
    }

    pub fn is_running(&self) -> bool {
        self.status == Some(Status::Running)
    }

    pub fn is_compaction(&self) -> bool {
        matches!(*self.item, TurnItem::Compaction(_))
    }

    pub fn is_notice(&self) -> bool {
        matches!(*self.item, TurnItem::Notification(_))
    }

    pub fn is_answered_question(&self) -> bool {
        matches!(&*self.item, TurnItem::UserInputRequest(item) if item.question_answer.is_some())
    }

    /// An error the provider reported itself, other than a limit or a retry.
    pub fn is_runtime_error(&self) -> bool {
        matches!(&*self.item, TurnItem::Error(item) if item.retry.is_none() && (item.failure.class != FailureClass::UsageLimit || item.status == ItemStatus::Completed))
    }

    /// Drawn with a warning sign.
    pub fn is_warning(&self) -> bool {
        match &*self.item {
            TurnItem::SystemNotice(item) => item.level.as_ref().is_none_or(|level| level.as_str() != "info"),
            TurnItem::Error(item) => item.failure.class == FailureClass::UsageLimit && item.status != ItemStatus::Completed,
            _ => false,
        }
    }

    fn dynamic(&self) -> Option<(Option<&str>, &Value, Option<&Value>)> {
        match &*self.item {
            TurnItem::DynamicTool(item) => Some((item.tool_name.as_deref(), &item.input, item.output.as_ref())),
            _ => None,
        }
    }

    /// The tool's name, input and output, for the table of rs3's own tools.
    fn tool(&self) -> (Option<&str>, Option<&Value>, Option<&Value>) {
        match self.dynamic() {
            Some((Some(name), input, output)) => (Some(name), Some(input), output),
            Some((None, input, output)) => (self.tool_title.as_deref().filter(|title| tools::tool_id(Some(title)).is_some()).or(Some(&self.label)), Some(input), output),
            None => (self.tool_title.as_deref().filter(|title| tools::tool_id(Some(title)).is_some()).or(Some(&self.label)), None, None),
        }
    }

    pub fn has_failed(&self) -> bool {
        *self.failed.get_or_init(|| {
            if matches!(self.status, Some(Status::Failed | Status::Declined)) {
                return true;
            }
            // A thought is prose, which may well mention an exit code.
            if !self.is_tool() || self.is_reasoning() {
                return false;
            }
            let (name, _, output) = self.tool();
            if tools::tool_id(name).is_some() && output.is_some_and(|output| activity::read_result(output).failed) {
                return true;
            }
            if let TurnItem::CommandExecution(item) = &*self.item {
                if let Some(code) = item.exit_code {
                    return code != 0;
                }
                let output = item.output.as_deref().unwrap_or("");
                return item.output_indicates_failure == Some(true) || activity::indicates_failure(&output[..output.floor_char_boundary(32_768)]);
            }
            self.detail.as_deref().is_some_and(activity::indicates_failure)
        })
    }

    /// The browser or desktop a step drove.
    fn surface(&self) -> Option<&'static str> {
        let kind = self.item.surface().map(Surface::as_str).or_else(|| self.item.source().map(|source| source.kind.as_str()));
        match kind {
            Some("browser") => Some("browser"),
            Some("computer") => Some("computer"),
            _ => self.dynamic().filter(|(name, input, _)| activity::drives_desktop(*name, input)).map(|_| "computer"),
        }
    }

    pub fn image_path(&self) -> Option<&str> {
        let TurnItem::DynamicTool(item) = &*self.item else { return None };
        activity::image_path(item.viewed_image_path.as_deref())
    }

    pub fn action(&self) -> Action {
        *self.action.get_or_init(|| {
            let (name, input, _) = self.tool();
            match tools::definition(name, input).map(|definition| definition.action.as_str()) {
                Some("link-pr") => return Action::LinkPr,
                Some("unlink-pr") => return Action::UnlinkPr,
                Some("list-prs") => return Action::ListPrs,
                Some("watch-pr") => return Action::WatchPr,
                Some("unwatch-pr") => return Action::UnwatchPr,
                _ => {}
            }
            match &*self.item {
                TurnItem::ThreadCreated(_) => Action::ThreadCreate,
                TurnItem::CommandExecution(_) => Action::Command,
                TurnItem::FileChange(_) => Action::Edit,
                TurnItem::FileSearch(item) => {
                    let files = item.pattern.as_deref().map(|pattern| format!("Searched files {pattern}"));
                    let title = item.title.as_deref().unwrap_or("");
                    if files.is_some_and(|files| title == files || title.starts_with(&(files + " in "))) { Action::FileSearch } else { Action::CodeSearch }
                }
                TurnItem::WebSearch(_) => {
                    let title = self.tool_title.as_deref().unwrap_or(&self.label).to_lowercase();
                    if title.split(|c: char| !c.is_alphanumeric() && c != '_').any(|word| word == "grep") { Action::CodeSearch } else { Action::Search }
                }
                TurnItem::DynamicTool(item) => match activity::classify(item.tool_name.as_deref()) {
                    _ if self.image_path().is_some() => Action::Read,
                    Activity::Read => Action::Read,
                    Activity::Command => Action::Command,
                    Activity::Search => Action::CodeSearch,
                    Activity::Other => Action::Other,
                },
                _ if self.is_tool() => Action::Other,
                _ => Action::Update,
            }
        })
    }

    /// The sentence for one of rs3's own tools.
    fn own_sentence(&self, status: Option<Status>) -> Option<String> {
        let (name, input, output) = self.tool();
        let definition = tools::definition(name, input)?;
        let failed = output.is_some_and(|output| activity::read_result(output).failed);
        let index = match status {
            _ if failed => 2,
            Some(Status::Completed) => 1,
            Some(Status::Failed) => 2,
            Some(Status::Declined) => 3,
            Some(Status::Stopped) => 4,
            _ => 0,
        };
        let outcome = (index == 1).then(|| tools::outcome_label(&definition.action, input, output)).flatten();
        Some(outcome.unwrap_or_else(|| tools::sentence(definition, index, input.map(|input| json!({ "input": input })).as_ref())))
    }

    fn command_description(&self) -> Option<String> {
        let TurnItem::CommandExecution(item) = &*self.item else { return None };
        let label = item.description.as_deref().map(str::trim).filter(|label| !label.is_empty())?;
        Some(match self.status {
            Some(Status::Declined) => format!("Declined · {label}"),
            Some(Status::Stopped) => format!("Stopped · {label}"),
            Some(Status::Running) => format!("Running · {label}"),
            _ if self.has_failed() => format!("Failed · {label}"),
            _ => label.to_owned(),
        })
    }

    fn commandless(&self, status: Status) -> Option<&'static str> {
        let TurnItem::CommandExecution(item) = &*self.item else { return None };
        let title = item.title.as_deref().map(activity::compact_label).unwrap_or("");
        (is_blank(&item.input) && matches!(title, "" | "Ran command" | "Run command" | "Command")).then(|| generic_command(status))
    }

    pub fn read_paths(&self) -> Vec<String> {
        match self.dynamic() {
            _ if !self.changed_files.is_empty() => self.changed_files.clone(),
            Some((_, input, _)) => activity::file_paths(input),
            None => vec![],
        }
    }

    pub fn file_action(&self) -> Option<FileAction> {
        match &*self.item {
            TurnItem::FileChange(item) => activity::file_action(item),
            _ => None,
        }
    }

    /// What the row says.
    pub fn display_label(&self, root: Option<&str>) -> String {
        if matches!(*self.item, TurnItem::SystemNotice(_)) {
            return self.label.clone();
        }
        if self.is_reasoning() {
            return self.detail.as_deref().map(one_line).filter(|thought| !thought.is_empty()).unwrap_or_else(|| self.label.clone());
        }
        if let Some(label) = self.own_sentence(self.status).or_else(|| self.command_description()) {
            return label;
        }
        if let TurnItem::CommandExecution(item) = &*self.item
            && !is_blank(&item.input)
        {
            return command::display_text(&item.input);
        }
        if let Some(label) = self.commandless(self.live_status(false)) {
            return label.to_owned();
        }
        let action = self.action();
        let is_search = matches!(action, Action::FileSearch | Action::CodeSearch | Action::Search);
        if is_search {
            let label = match (&*self.item, self.dynamic()) {
                (TurnItem::FileSearch(_), _) => Some(self.label.clone()),
                (_, Some((_, input, _))) => activity::search_label(&json!({ "input": input })),
                _ => None,
            };
            if let Some(label) = label {
                return label;
            }
        }
        let read = if action == Action::Read { self.read_paths() } else { vec![] };
        if let Some(path) = read.first() {
            return activity::read_label(&workspace_path(path, root), read.len() - 1);
        }
        if let Some((name, input, _)) = self.dynamic()
            && let Some(title) = activity::dynamic_title(name, input, self.item.title())
        {
            return title;
        }
        let is_retry = matches!(&*self.item, TurnItem::Error(item) if item.retry.is_some());
        let detail = self.detail.as_deref().map(str::trim).filter(|detail| !detail.is_empty() && !is_retry && action != Action::Read && !(is_search && detail.contains(['\r', '\n'])));
        if let Some(detail) = detail {
            return detail.to_owned();
        }
        if let Some(first) = self.changed_files.first() {
            let path = workspace_path(first, root);
            return if self.changed_files.len() == 1 { self.file_label(&path).unwrap_or(path) } else { format!("{path} +{} more", self.changed_files.len() - 1) };
        }
        if action == Action::Read && self.image_path().is_none() {
            return "Read file".into();
        }
        let heading = activity::compact_label(self.tool_title.as_deref().filter(|title| !title.is_empty()).unwrap_or(&self.label));
        let mut chars = heading.chars();
        chars.next().map_or(String::new(), |first| first.to_uppercase().chain(chars).collect())
    }

    fn file_label(&self, path: &str) -> Option<String> {
        let (failed, running, done) = match self.file_action()? {
            FileAction::Create => ("Failed to create", "Creating", "Created"),
            FileAction::Edit => ("Failed to edit", "Editing", "Edited"),
        };
        Some(match self.status? {
            Status::Declined => format!("Declined · {path}"),
            Status::Stopped => format!("Stopped · {path}"),
            Status::Failed => format!("{failed} {path}"),
            Status::Running => format!("{running} {path}"),
            Status::Completed => format!("{done} {path}"),
            Status::Idle => return None,
        })
    }

    /// The label of a row that stands alone, or None to use the usual one.
    pub fn single_label(&self) -> Option<String> {
        if self.action() == Action::Edit && self.file_action().is_none() {
            return Some(summarize([self].into_iter()));
        }
        if self.is_reasoning() {
            return Some(self.detail.as_deref().map(one_line).filter(|thought| !thought.is_empty()).unwrap_or_else(|| "Thought".into()));
        }
        if let Some(sentence) = self.own_sentence(self.status.or(Some(Status::Completed))) {
            return Some(sentence);
        }
        if let Some((name, input, _)) = self.dynamic() {
            return activity::dynamic_title(name, input, self.item.title());
        }
        matches!(*self.item, TurnItem::WebSearch(_)).then(|| self.tool_title.clone().unwrap_or_else(|| "Web search".into()))
    }

    fn live_status(&self, active: bool) -> Status {
        match self.status {
            Some(status @ (Status::Completed | Status::Failed | Status::Declined | Status::Stopped | Status::Idle)) => status,
            status if active || status == Some(Status::Running) => Status::Running,
            _ => Status::Completed,
        }
    }

    /// The label while the turn that made this step is running.
    pub fn live_label(&self, root: Option<&str>, active: bool) -> String {
        let status = self.live_status(active);
        if self.is_reasoning() {
            return self.detail.as_deref().map(one_line).filter(|thought| !thought.is_empty()).unwrap_or_else(|| if status == Status::Running { "Thinking" } else { "Thought" }.into());
        }
        if let Some(label) = self.own_sentence(Some(status)).or_else(|| self.command_description()) {
            return label;
        }
        if let TurnItem::CommandExecution(item) = &*self.item
            && !is_blank(&item.input)
        {
            let Some(program) = command::program_name(&item.input) else { return generic_command(status).into() };
            let verb = match status {
                Status::Running => "Running",
                Status::Failed => "Failed",
                Status::Declined => "Declined",
                Status::Stopped => "Stopped",
                Status::Completed | Status::Idle => "Ran",
            };
            return format!("{verb} {program}");
        }
        self.commandless(status).map_or_else(|| self.display_label(root), str::to_owned)
    }

    /// The first line of a thought, for the row of a running turn.
    pub fn thought_line(&self) -> String {
        self.detail.as_deref().map(thought::live_line).unwrap_or_default()
    }

    /// The name of the icon, as the web app calls it.
    pub fn icon(&self) -> &'static str {
        match &*self.item {
            TurnItem::Notification(item) => {
                return match &item.source {
                    _ if item.outcome == NoticeOutcome::Failed => "circle-alert",
                    Source::Subagent(_) | Source::DelegatedTask(_) => "bot",
                    Source::Command(_) => "terminal",
                    Source::Monitor(_) => "eye",
                    Source::System(_) => "rs3-code",
                    _ => "zap",
                };
            }
            TurnItem::SystemNotice(_) => return if self.is_warning() { "circle-alert" } else { "zap" },
            TurnItem::UserInputRequest(_) | TurnItem::ApprovalRequest(_) => return "message-circle",
            TurnItem::TodoList(_) => return "list-todo",
            _ => {}
        }
        if let Some(surface) = self.surface() {
            return surface;
        }
        if self.dynamic().is_some_and(|(name, ..)| activity::is_script_tool(name)) {
            return "code";
        }
        let (name, input, _) = self.tool();
        if let Some(definition) = tools::definition(name, input) {
            return if definition.icon == "pull-request" { "pull-request" } else { "rs3-code" };
        }
        match (self.action(), &*self.item, self.tone) {
            (Action::Other, TurnItem::DynamicTool(_), _) => "wrench",
            (Action::Other, TurnItem::Subagent(_), _) => "bot",
            (Action::Other, _, Tone::Thinking) => "brain",
            (Action::Other, _, Tone::Info) => "check",
            (Action::Other, ..) => "zap",
            (action, ..) => action.icon(),
        }
    }
}

fn generic_command(status: Status) -> &'static str {
    match status {
        Status::Running => "Running command",
        Status::Failed => "Failed command",
        Status::Declined => "Declined command",
        Status::Stopped => "Stopped command",
        Status::Completed | Status::Idle => "Ran command",
    }
}

impl Action {
    fn icon(self) -> &'static str {
        match self {
            Action::LinkPr | Action::UnlinkPr | Action::ListPrs | Action::WatchPr | Action::UnwatchPr => "pull-request",
            Action::Read => "eye",
            Action::Edit => "square-pen",
            Action::Command => "terminal",
            Action::ThreadCreate => "rs3-code",
            Action::Search => "globe",
            Action::FileSearch | Action::CodeSearch => "search",
            Action::Other => "wrench",
            Action::Update => "hammer",
        }
    }

    /// Lower comes first in a summary, which has room for two.
    fn priority(self) -> usize {
        match self {
            Action::Command | Action::Edit | Action::ThreadCreate => 0,
            Action::Other | Action::Update => 2,
            _ => 1,
        }
    }

    fn summary(self, count: usize) -> String {
        let of = |verb: &str, one: &str, other: &str| format!("{verb} {count} {}", if count == 1 { one } else { other });
        match self {
            Action::LinkPr => of("Linked", "pull request", "pull requests"),
            Action::UnlinkPr => of("Unlinked", "pull request", "pull requests"),
            Action::WatchPr => of("Watching", "pull request", "pull requests"),
            Action::UnwatchPr => of("Stopped watching", "pull request", "pull requests"),
            Action::ListPrs if count == 1 => "Checked linked pull requests".into(),
            Action::ListPrs => format!("Checked linked pull requests {count} times"),
            Action::Read => of("Read", "file", "files"),
            Action::Edit => of("Changed", "file", "files"),
            Action::Command => of("Ran", "command", "commands"),
            Action::ThreadCreate => of("Created", "thread", "threads"),
            Action::Search => of("Searched the web", "time", "times"),
            Action::FileSearch => "Searched files".into(),
            Action::CodeSearch => of("Searched code", "time", "times"),
            Action::Other => of("Used", "tool", "tools"),
            Action::Update => of("Received", "update", "updates"),
        }
    }
}

/// `summaryActionPriority` for rs3's own tools: what changes something comes first.
fn own_priority(action: &str) -> usize {
    const CHANGES: [&str; 32] = [
        "delegate", "task-cancel", "thread-create", "thread-send", "thread-interrupt", "background-wait", "schedule-create", "schedule-update", "schedule-delete",
        "schedule-run", "thread-configure", "thread-fork", "thread-merge", "thread-organize", "thread-update", "queue-edit", "queue-cancel", "queue-reorder", "queue-steer",
        "question-respond", "worktree-handoff", "project-create", "project-update", "project-delete", "project-clone", "environment-update", "theme-set",
        "mcp-server-update", "mcp-server-remove", "attachment-prepare", "attachment-discard", "attachment-send",
    ];
    if CHANGES.contains(&action) { 0 } else if action == "tool-search" { 2 } else { 1 }
}

/// Approvals and notices report on other steps, so counting them would inflate the total.
fn counted<'a>(entries: impl Iterator<Item = &'a Entry>) -> Vec<&'a Entry> {
    let steps: Vec<_> = entries.filter(|entry| !entry.is_reasoning()).collect();
    let own: Vec<_> = steps.iter().copied().filter(|entry| !matches!(*entry.item, TurnItem::ApprovalRequest(_) | TurnItem::Notification(_))).collect();
    if own.is_empty() { steps } else { own }
}

fn join(clauses: &[String]) -> String {
    match clauses {
        [] => String::new(),
        [only] => only.clone(),
        [first, second] => format!("{first} and {second}"),
        [first @ .., last] => format!("{}, and {last}", first.join(", ")),
    }
}

/// One sentence for a group of steps, such as "Ran 2 commands and read 3 files".
pub fn summarize<'a>(entries: impl Iterator<Item = &'a Entry> + Clone) -> String {
    let total = entries.clone().count();
    let steps = counted(entries);
    if total > 0 && steps.is_empty() {
        return if total == 1 { "Thought".into() } else { format!("Thought (×{total})") };
    }
    #[derive(PartialEq)]
    enum Key {
        Own(&'static str),
        Common(Action),
    }
    let mut groups: Vec<(Key, Vec<&Entry>)> = Vec::new();
    let mut sources: BTreeMap<usize, (&str, &str, bool)> = BTreeMap::new();
    let mut sourced = 0;
    for entry in &steps {
        let (name, input, _) = entry.tool();
        let own = tools::summary_action(name, input);
        if let Some(source) = entry.item.source().filter(|_| own.is_none()) {
            sourced += 1;
            if !sources.values().any(|(key, ..)| *key == source.key) {
                sources.insert(sources.len(), (&source.key, &source.name, source.kind.as_str() == "integration"));
            }
            continue;
        }
        let key = own.map_or_else(|| Key::Common(entry.action()), Key::Own);
        match groups.iter_mut().find(|(known, _)| *known == key) {
            Some(group) => group.1.push(entry),
            None => groups.push((key, vec![entry])),
        }
    }
    let mut order: Vec<usize> = (0..groups.len()).collect();
    order.sort_by_key(|index| match &groups[*index].0 {
        Key::Own(action) => own_priority(action),
        Key::Common(action) => action.priority(),
    });
    order.truncate(2);
    order.sort_unstable();
    let shown: usize = order.iter().map(|index| groups[*index].1.len()).sum();
    let mut labels: Vec<String> = order
        .iter()
        .map(|index| match &groups[*index] {
            (Key::Own(action), entries) => {
                let calls: Vec<_> = entries
                    .iter()
                    .map(|entry| {
                        let (_, input, output) = entry.tool();
                        let outcome = match entry.status {
                            Some(Status::Failed | Status::Declined) => Outcome::Failed,
                            Some(Status::Completed) => Outcome::Completed,
                            _ => Outcome::Unfinished,
                        };
                        tools::Call { input, output, outcome }
                    })
                    .collect();
                tools::summarize(action, &calls).0
            }
            (Key::Common(action), entries) => {
                let mut files = HashSet::new();
                let mut unnamed = 0;
                for entry in entries.iter().filter(|_| matches!(action, Action::Edit | Action::Read)) {
                    let paths = if *action == Action::Edit { entry.changed_files.clone() } else { entry.dynamic().map(|(_, input, _)| activity::file_paths(input)).unwrap_or_default() };
                    unnamed += paths.is_empty() as usize;
                    files.extend(paths);
                }
                action.summary(if matches!(action, Action::Edit | Action::Read) { files.len() + unnamed } else { entries.len() })
            }
        })
        .collect();
    if !sources.is_empty() {
        let mut names: Vec<String> = Vec::new();
        for (_, name, _) in sources.values() {
            if !names.iter().any(|known| known == name) {
                names.push((*name).to_owned());
            }
        }
        let kind = if !sources.values().all(|(.., integration)| *integration) { "" } else if names.len() == 1 { " integration" } else { " integrations" };
        labels.insert(0, format!("Used {}{kind}", join(&names)));
    }
    let rest = steps.len() - sourced - shown;
    if rest > 0 {
        labels.push(format!("Performed {rest} other {}", if rest == 1 { "action" } else { "actions" }));
    }
    for label in labels.iter_mut().skip(1) {
        let mut chars = label.chars();
        *label = chars.next().map_or(String::new(), |first| first.to_lowercase().chain(chars).collect());
    }
    join(&labels)
}

/// The icon for a group, from what its steps have in common.
pub fn group_icon<'a>(entries: impl Iterator<Item = &'a Entry> + Clone) -> &'static str {
    let total = entries.clone().count();
    let steps = counted(entries.clone());
    if total > 0 && steps.is_empty() {
        return "brain";
    }
    if let Some(surface) = entries.clone().filter_map(Entry::surface).last() {
        return surface;
    }
    let is_request = |entry: &&Entry| {
        let (name, input, _) = entry.tool();
        tools::definition(name, input).is_some_and(|definition| definition.icon == "pull-request")
    };
    if !steps.is_empty() && steps.iter().all(is_request) {
        return "pull-request";
    }
    let Some(action) = steps.first().map(|entry| entry.action()).filter(|action| steps.iter().all(|entry| entry.action() == *action)) else { return "hammer" };
    if action != Action::Other {
        return action.icon();
    }
    let kind = |entry: &Entry| match &*entry.item {
        TurnItem::DynamicTool(_) => "hammer",
        TurnItem::Subagent(_) => "bot",
        _ if entry.tone == Tone::Thinking => "bot",
        _ => "zap",
    };
    let first = kind(steps[0]);
    if steps.iter().all(|entry| kind(entry) == first) { first } else { "hammer" }
}

fn is_drive_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && matches!(bytes.get(2), None | Some(b'/' | b'\\'))
}

/// A path as it reads beside its project: from the project's folder on, if it is inside.
pub fn workspace_path(path: &str, root: Option<&str>) -> String {
    let strip = |path: &str| path.strip_prefix('/').filter(|rest| is_drive_path(rest)).unwrap_or(path).to_owned();
    let windows = root.is_none_or(|root| is_drive_path(&strip(root)) || root.starts_with("\\\\") || root.starts_with("//"));
    let normal = |path: &str| if windows { strip(&path.replace('\\', "/")) } else { path.to_owned() };
    let path = normal(path);
    let Some(root) = root else { return path };
    let root = normal(root).trim_end_matches('/').to_owned();
    let label = root.rsplit('/').next().unwrap_or("").to_owned();
    let same = |a: &str, b: &str| if windows { a.eq_ignore_ascii_case(b) } else { a == b };
    let starts = |prefix: &str| path.get(..prefix.len()).is_some_and(|head| same(head, prefix));
    let is_absolute = path.starts_with('/') || path.starts_with('~') || is_drive_path(&path);
    match () {
        _ if same(&path, &root) => label,
        _ if starts(&format!("{root}/")) => format!("{label}/{}", &path[root.len() + 1..]),
        _ if is_absolute || starts(&format!("{label}/")) => path,
        _ => format!("{label}/{}", path.trim_start_matches("./").trim_start_matches('/')),
    }
}
