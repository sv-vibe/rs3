//! The settings, as data: a new one is one entry here. Its place in the list is its place on the
//! page, and search, saving, resetting and inheritance follow from the entry.
use super::{pages, Settings};
use gpui_kit::{AnyElement, Context, Window, assets::IconName};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    General,
    Appearance,
    Chat,
    Diffs,
    Keybindings,
    Providers,
    Tools,
    Threads,
    ScheduledTasks,
    Projects,
    SourceControl,
    Worktrees,
    Environments,
    Access,
    Maintenance,
    Labs,
    Diagnostics,
    About,
    Licenses,
    Archive,
}

/// Whom a page's scope sentence lets the user choose.
#[derive(Clone, Copy, PartialEq)]
pub enum Reach {
    /// Kept on this device, or the page has its own choice.
    Device,
    One,
    Any,
}

impl Page {
    /// Whether its scope sentence offers projects. The others are about whole environments.
    pub fn has_projects(self) -> bool {
        !matches!(self, Page::Keybindings | Page::Providers | Page::ScheduledTasks | Page::Diagnostics)
    }
}

pub struct PageInfo {
    pub page: Page,
    pub title: &'static str,
    pub icon: IconName,
    pub reach: Reach,
    /// What the web app calls it in an address.
    pub path: &'static str,
    pub terms: &'static str,
}

/// The navigation, group by group. Two groups stand without their heading.
pub const NAVIGATION: [(&str, &[PageInfo]); 5] = [
    ("Preferences", &[
        PageInfo { page: Page::General, title: "General", icon: IconName::Settings2, reach: Reach::Device, path: "general", terms: "notifications alerts sound" },
        PageInfo { page: Page::Appearance, title: "Appearance", icon: IconName::Palette, reach: Reach::Device, path: "appearance", terms: "theme colors light dark system font" },
        PageInfo { page: Page::Chat, title: "Chat", icon: IconName::MessageSquareText, reach: Reach::Device, path: "chat", terms: "composer" },
        PageInfo { page: Page::Diffs, title: "Diffs & pull requests", icon: IconName::FileDiff, reach: Reach::Device, path: "diffs", terms: "" },
        PageInfo { page: Page::Keybindings, title: "Keybindings", icon: IconName::Keyboard, reach: Reach::One, path: "keybindings", terms: "keyboard shortcuts hotkeys commands bindings json" },
    ]),
    ("Agents", &[
        PageInfo { page: Page::Providers, title: "Providers", icon: IconName::Bot, reach: Reach::One, path: "providers", terms: "agents cli opencode sign in sign out install subscription instances authentication api key models configuration binary path server url environment variables display name custom favorite hidden" },
        PageInfo { page: Page::Tools, title: "Tools", icon: IconName::Plug, reach: Reach::One, path: "tools", terms: "mcp servers skills oauth gateway connector" },
        PageInfo { page: Page::Threads, title: "Threads", icon: IconName::MessagesSquare, reach: Reach::Any, path: "threads", terms: "" },
        PageInfo { page: Page::ScheduledTasks, title: "Scheduled tasks", icon: IconName::CalendarClock, reach: Reach::One, path: "scheduled-tasks", terms: "webhook cron schedule runs automation" },
    ]),
    ("Code", &[
        PageInfo { page: Page::Projects, title: "Projects", icon: IconName::PanelsTopLeft, reach: Reach::Any, path: "projects", terms: "name checkout remove delete actions commands scripts setup run" },
        PageInfo { page: Page::SourceControl, title: "Source control & issues", icon: IconName::GitBranch, reach: Reach::Any, path: "source-control", terms: "version control git GitLab hosting integrations credentials" },
        PageInfo { page: Page::Worktrees, title: "Worktrees", icon: IconName::FolderTree, reach: Reach::Any, path: "worktrees", terms: "" },
    ]),
    ("Connections", &[
        PageInfo { page: Page::Environments, title: "Environments", icon: IconName::Server, reach: Reach::Device, path: "connections", terms: "add pair backend host code routes saved remove linked environments node group nodes cluster gpu link machines ssh shared nfs join leave" },
        PageInfo { page: Page::Access, title: "Sharing & access", icon: IconName::ShieldCheck, reach: Reach::Device, path: "access", terms: "permissions scope pairing links qr code authorized clients sessions revoke" },
    ]),
    ("More", &[
        PageInfo { page: Page::Maintenance, title: "Maintenance", icon: IconName::Wrench, reach: Reach::Any, path: "maintenance", terms: "storage cleanup updates" },
        PageInfo { page: Page::Labs, title: "Labs", icon: IconName::FlaskConical, reach: Reach::Any, path: "labs", terms: "beta experimental" },
        PageInfo { page: Page::About, title: "About", icon: IconName::Info, reach: Reach::Device, path: "about", terms: "version organization policy" },
        PageInfo { page: Page::Archive, title: "Archive", icon: IconName::Archive, reach: Reach::Device, path: "archived", terms: "archived threads restore reopen deleted history" },
    ]),
];

/// Pages reached from another page, with the one the navigation shows for them.
pub const DETAILS: [(Page, PageInfo); 2] = [
    (Page::Maintenance, PageInfo { page: Page::Diagnostics, title: "Diagnostics", icon: IconName::Wrench, reach: Reach::One, path: "diagnostics", terms: "logs traces processes resource failures spans cpu memory opentelemetry otlp" }),
    (Page::About, PageInfo { page: Page::Licenses, title: "Open source licenses", icon: IconName::Info, reach: Reach::Device, path: "open-source-licenses", terms: "legal third-party notices crates fonts" }),
];

pub fn pages() -> impl Iterator<Item = &'static PageInfo> {
    NAVIGATION.iter().flat_map(|(_, pages)| *pages).chain(DETAILS.iter().map(|(_, info)| info))
}

impl Page {
    /// The page with this web address.
    pub fn at(path: &str) -> Option<Self> {
        let path = match path { "notifications" => "general", "beta" => "labs", _ => path };
        pages().find(|info| info.path == path).map(|info| info.page)
    }

    /// The page whose entry in the navigation is lit.
    pub fn entry(self) -> Self {
        DETAILS.iter().find(|(_, info)| info.page == self).map_or(self, |(entry, _)| *entry)
    }
}

pub fn info(page: Page) -> &'static PageInfo {
    pages().find(|info| info.page == page).expect("every page has its entry")
}

/// What a value looks like in a list of choices. `None` stands for null.
pub type Option_ = (Option<&'static str>, &'static str);

#[derive(Clone, Copy)]
pub enum Control {
    Switch,
    Choice(&'static [Option_]),
    /// A switch between two of a setting's names.
    Toggle { on: &'static str, off: &'static str },
    /// A choice whose settings are off and on, by the names of both.
    Either(&'static str, &'static str),
    Text { placeholder: &'static str },
    LongText { placeholder: &'static str },
    /// A number of days, or null for off. `default` is what switching it on sets.
    Days { min: i64, max: i64, default: i64 },
    /// A model of the scope's environments. The text names null, if that may be chosen.
    Model { none: Option<&'static str>, writes_text: bool },
    Custom(fn(&mut Settings, &Setting, &mut Window, &mut Context<Settings>) -> AnyElement),
    /// Its section is drawn by the page.
    Whole(fn(&mut Settings, &mut Window, &mut Context<Settings>) -> AnyElement),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Where {
    /// Kept on this device.
    Device,
    /// One value for a whole environment.
    Environment,
    /// A project may override it.
    Project,
}

#[derive(Clone, Copy)]
pub struct Setting {
    pub page: Page,
    pub section: &'static str,
    pub title: &'static str,
    pub text: &'static str,
    /// Said instead of `text` for a project.
    pub project_text: &'static str,
    pub terms: &'static str,
    pub place: Where,
    pub key: &'static str,
    /// The fields of an object setting that this entry is about.
    pub fields: &'static [&'static str],
    pub control: Control,
    pub is_advanced: bool,
    /// The server has to say it can do this.
    pub needs: Option<&'static str>,
    /// Whether to show it, given the settings in force.
    pub shown: Option<fn(&Value) -> bool>,
}

const PLAIN: Setting = Setting {
    page: Page::General, section: "", title: "", text: "", project_text: "", terms: "", place: Where::Device, key: "", fields: &[],
    control: Control::Switch, is_advanced: false, needs: None, shown: None,
};
const ENVIRONMENT: Setting = Setting { place: Where::Environment, ..PLAIN };
const PROJECT: Setting = Setting { place: Where::Project, ..PLAIN };

const ON_OFF_WORKSPACE: &[Option_] = &[(Some("local"), "Current checkout"), (Some("worktree"), "New worktree")];
pub const RUNTIME_MODES: &[Option_] = &[(Some("approval-required"), "Supervised"), (Some("auto-accept-edits"), "Auto-accept edits"), (Some("auto"), "Auto"), (Some("full-access"), "Full access")];
const MIXED_INSTRUCTIONS: &str = "Mixed. Enter instructions to apply to all selected targets.";

pub fn mixed_instructions() -> &'static str {
    MIXED_INSTRUCTIONS
}

fn has_own(settings: &Value, key: &str) -> bool {
    !settings[key].is_null()
}

/// Entries of one section stand together.
pub static SETTINGS: &[Setting] = &[
    // General
    Setting { section: "Notifications", title: "Thread notifications", key: "notificationMode", text: "System alerts when a thread finishes, fails, or needs input or approval. Applies to this device while rs3 is open.", terms: "alerts sound desktop system finished needs input approval", control: Control::Choice(&[(Some("off"), "Off"), (Some("notifications"), "Notifications only"), (Some("sound"), "Sound only"), (Some("notifications-and-sound"), "Notifications with sound")]), ..PLAIN },
    Setting { section: "Notifications", title: "Only when a thread needs you", key: "notificationsOnlyWhenNeeded", text: "Approvals, questions and failures. Finished turns stay quiet.", terms: "notifications alerts quiet approval question failure", ..PLAIN },
    Setting { section: "Notifications", title: "In-app notifications", key: "inAppNotificationsEnabled", text: "Show a toast when another thread finishes, fails, or needs input or approval while this app has focus.", terms: "toast alerts focus", ..PLAIN },
    Setting { section: "Sidebar", title: "Project grouping", key: "sidebarProjectGroupingMode", text: "Combine matching repositories across environments.", terms: "combine matching repositories environments sidebar", control: Control::Toggle { on: "repository", off: "separate" }, ..PLAIN },
    Setting { section: "Sidebar", title: "Project order", key: "sidebarProjectSortOrder", text: "Order of projects in the sidebar project picker and command palette.", terms: "sort projects sidebar manual created recent", control: Control::Choice(&[(Some("updated_at"), "Last user message"), (Some("created_at"), "Created at"), (Some("manual"), "Manual")]), ..PLAIN },
    Setting { section: "Sidebar", title: "Working section", key: "sidebarWorkingShelfEnabled", text: "Fold working and monitoring threads into a Working section. They return to the top of the inbox when they need you.", terms: "hide fold running monitoring threads inbox sidebar shelf", ..PLAIN },
    Setting { section: "Confirmations", title: "Unpin confirmation", key: "confirmThreadUnpin", text: "Ask before unpinning a thread from the pinned section.", terms: "ask before thread pinned section", ..PLAIN },
    Setting { section: "Confirmations", title: "Archive confirmation", key: "confirmThreadArchive", text: "Require a second click on the inline archive action before a thread is archived.", terms: "ask before thread second click inline action", ..PLAIN },
    Setting { section: "Confirmations", title: "Delete confirmation", key: "confirmThreadDelete", text: "Ask before deleting a thread and its chat history.", terms: "ask before thread chat history", ..PLAIN },
    Setting { section: "Confirmations", title: "Terminal close confirmation", key: "confirmTerminalClose", text: "Ask before closing terminals and stopping their running processes.", terms: "ask before delete stop process shell console history", ..PLAIN },
    Setting { section: "Confirmations", title: "Quit shortcut", key: "confirmQuit", text: "Hold mode also quits on two quick presses.", terms: "exit close", control: Control::Choice(&[(Some("direct"), "Direct"), (Some("hold"), "Hold"), (Some("double-click"), "Double press")]), ..PLAIN },
    Setting { section: "External sites", title: "Trusted sites", key: "trustedSites", text: "Links to these sites open in your browser right away. For any other site rs3 asks first. Each name counts by itself, without its subdomains.", terms: "domain host link url browser external security allow", control: Control::Custom(super::pages::sites::trusted), ..PLAIN },
    Setting { section: "Environments", title: "Auto balance", key: "loadBalancingEnabled", text: "Choose an available machine for new threads using CPU, memory and the weights in Environments.", terms: "load balancing machine automatic", ..PLAIN },
    Setting { section: "Display", title: "Show usage consumed", key: "usageLimitsShowUsed", text: "Fill usage limit bars from 0% to 100% used instead of draining the remaining allowance.", terms: "usage limits bars direction used remaining quota percent", ..PLAIN },
    Setting { section: "Display", title: "Time format", key: "timestampFormat", text: "System default follows your browser or OS clock preference.", terms: "timestamp clock locale system 12 hour 24 hour", control: Control::Choice(&[(Some("locale"), "System default"), (Some("12-hour"), "12-hour"), (Some("24-hour"), "24-hour")]), ..PLAIN },
    // Chat
    Setting { page: Page::Chat, section: "Composer", title: "Rich text composer", key: "composerRichTextEnabled", text: "Show formatted Markdown as you type.", terms: "bold italic markdown styled wysiwyg", ..PLAIN },
    Setting { page: Page::Chat, section: "Composer", title: "Send shortcut", key: "sendShortcut", text: "Choose when Enter sends a prompt or inserts a new line", terms: "enter return command ctrl multiline prompt new line composer", control: Control::Choice(&[(Some("enter"), "Enter"), (Some("mod-enter-multiline"), "Ctrl + Enter for multiline prompts"), (Some("mod-enter"), "Ctrl + Enter always")]), ..PLAIN },
    Setting { page: Page::Chat, section: "Composer", is_advanced: true, title: "Show skills in slash menu", key: "showSkillsInSlashMenu", text: "Also include skills in the / command menu. Skills always appear when you type $.", terms: "command menu dollar slash", ..PLAIN },
    Setting { page: Page::Chat, section: "Follow-ups", title: "Follow-up behavior", key: "followUpBehavior", text: "Queue follow-ups while the agent runs or steer the current run. Press Ctrl + Enter to do the opposite for one message.", terms: "queue steer running turn send default behavior composer", control: Control::Choice(&[(Some("queue"), "Queue"), (Some("steer"), "Steer")]), ..PLAIN },
    Setting { page: Page::Chat, section: "Subagents and side chats", title: "Open subagents and side chats in", key: "sideThreadOpenTarget", text: "Where a click opens a subagent or a side chat.", terms: "click right panel side panel main view", control: Control::Choice(&[(Some("panel"), "Side panel"), (Some("main"), "Main view")]), ..PLAIN },
    Setting { page: Page::Chat, section: "File links", title: "Open file links in", key: "fileLinkOpenTarget", text: "Where a click on a file in the chat opens it. The dialog leaves the side panel as it is.", terms: "click file path preview dialog popup modal side panel", control: Control::Choice(&[(Some("dialog"), "Dialog"), (Some("panel"), "Side panel")]), ..PLAIN },
    Setting { page: Page::Chat, section: "Opening threads", title: "Open threads at your last message", key: "openThreadsAtLastUserMessage", text: "Show your last message at the top with the reply below it, instead of jumping to the end.", terms: "scroll position anchor jump bottom end last message reply start reading", ..PLAIN },
    Setting { page: Page::Chat, section: "Activity", title: "Tool calls in chat", key: "toolCallVisibility", text: "Hide the commands, edits, and searches agents run. Hide successful keeps failures. Zen shows only final answers. Approvals, questions, and errors always show.", terms: "hide tool calls commands edits searches work log activity quiet chat zen final answers only", control: Control::Choice(&[(Some("showAll"), "Show all"), (Some("hideSuccessful"), "Hide successful"), (Some("hideAll"), "Hide all"), (Some("zen"), "Zen")]), ..PLAIN },
    Setting { page: Page::Chat, section: "Screen reader", title: "Screen reader announcements", key: "screenReaderAnnouncements", text: "What a screen reader hears from the open thread: a turn starting, needing you, and ending. Status and messages adds what the agent writes before its last message. Everything adds each step.", terms: "accessibility a11y nvda jaws voiceover orca narrator speech", control: Control::Choice(&[(Some("status"), "Status only"), (Some("messages"), "Status and messages"), (Some("everything"), "Everything")]), ..PLAIN },
    Setting { page: Page::Chat, section: "Screen reader", title: "Screen reader window title", key: "screenReaderWindowTitle", text: "Start the window title with the thread's status, like Needs approval, and its name, so screen readers read them first when you switch apps. Taskbars, shared screens, and time trackers see it too.", terms: "accessibility a11y alt tab taskbar", ..PLAIN },
    // Diffs & pull requests
    Setting { page: Page::Diffs, section: "Diffs", title: "Diff layout", key: "diffLayout", text: "Show diffs stacked or side by side. The toggle in the diff toolbar changes this too.", terms: "stacked split side by side unified inline view", control: Control::Choice(&[(Some("stacked"), "Stacked"), (Some("split"), "Split")]), ..PLAIN },
    Setting { page: Page::Diffs, section: "Diffs", title: "Hide whitespace changes", key: "diffIgnoreWhitespace", text: "Set whether the diff panel ignores whitespace-only edits by default.", terms: "diff ignore spaces edits default", ..PLAIN },
    Setting { page: Page::Diffs, section: "Diffs", title: "Default diff file state", key: "diffFilesCollapsed", text: "Start with files expanded or collapsed when opening diffs or a pull request's Code tab.", terms: "collapsed expanded files", control: Control::Either("Expanded", "Collapsed"), ..PLAIN },
    Setting { page: Page::Diffs, section: "Diffs", title: "Diff colors", key: "diffColorScheme", text: "Choose colors for additions and deletions, including change counts.", terms: "red green blue orange additions deletions palette colorblind", control: Control::Choice(&[(Some("red-green"), "Red & green"), (Some("blue-orange"), "Blue & orange")]), ..PLAIN },
    Setting { page: Page::Diffs, section: "Pull requests", title: "Open subagents, pull requests, and changes panels proactively", key: "proactivePanelsEnabled", text: "Open active subagents and linked pull requests first. Otherwise, open Changes for edits to at least 3 files or 50 lines.", terms: "proactive automatically open right panel", ..PLAIN },
    Setting { page: Page::Diffs, section: "Pull requests", title: "Open pull requests in rs3", key: "pullRequestLinksOpenInApp", text: "Clicking a pull request link opens it in rs3. Turn off to open pull request links like any other link, on your git host.", terms: "pr commit links GitLab browser external click default", ..PLAIN },
    // Appearance
    Setting { page: Page::Appearance, section: "Color scheme", title: "Color scheme", key: "theme", text: "Follow the system, or keep one look.", terms: "appearance light dark system mode", control: Control::Whole(pages::appearance::scheme), ..PLAIN },
    Setting { page: Page::Appearance, section: "Themes", title: "Themes", key: "themes", text: "Colors for light and dark. Import a theme file, or change a copy.", terms: "colors palette custom import edit", control: Control::Whole(pages::appearance::themes), ..PLAIN },
    Setting { page: Page::Appearance, section: "Typography", title: "Interface font size", key: "fontSizeInterface", text: "Everything outside code follows it.", terms: "typography size", control: Control::Custom(pages::appearance::font_size), ..PLAIN },
    Setting { page: Page::Appearance, section: "Typography", title: "Code font size", key: "fontSizeCode", text: "Code blocks, diffs, and file previews.", terms: "typography size monospace", control: Control::Custom(pages::appearance::font_size), ..PLAIN },
    Setting { page: Page::Appearance, section: "Typography", title: "Wrap long lines", key: "wordWrap", text: "Wrap long lines in code blocks, diffs, and file previews by default.", terms: "word wrap overflow", ..PLAIN },
    Setting { page: Page::Appearance, section: "Typography", title: "Prompt font size", key: "fontSizePrompt", text: "Only the box you write prompts in.", terms: "typography size composer", control: Control::Custom(pages::appearance::font_size), ..PLAIN },
    Setting { page: Page::Appearance, section: "Motion", title: "Reduce motion", key: "reducedMotion", text: "Show changes without animation. System follows your computer's setting.", terms: "animation accessibility", control: Control::Choice(&[(Some("system"), "System"), (Some("reduce"), "On"), (Some("allow"), "Off")]), ..PLAIN },
    Setting { page: Page::Appearance, section: "Sidebar", title: "Sidebar thread rows", key: "sidebarRowLayout", text: "Choose what sidebar thread cards show, and where.", terms: "customize layout sidebar thread row card line branch worktree environment machine project pull request issues terminals agents hide move", control: Control::Custom(pages::card::customize), ..PLAIN },
    // Threads
    Setting { page: Page::Threads, section: "New projects", title: "Add project starts in", key: "addProjectBaseDirectory", text: "Leave empty to use \"~/\" when the Add Project browser opens.", terms: "base directory folder browser path home", control: Control::Text { placeholder: "~/" }, ..ENVIRONMENT },
    Setting { page: Page::Threads, section: "New projects", title: "Clone into host folders", key: "ghqCloneLayout", text: "Clones go to gitlab.com/group/repo under the folder above, like ghq.", terms: "ghq clone destination host owner repository root layout", ..ENVIRONMENT },
    Setting { page: Page::Threads, section: "New threads", title: "Model", key: "defaultModelSelection", text: "Default model for new threads. Projects can override it.", project_text: "Model for new threads in this project.", terms: "new thread project provider reasoning effort", control: Control::Model { none: Some("Automatic"), writes_text: false }, ..PROJECT },
    Setting { page: Page::Threads, section: "New threads", title: "Fallback model", key: "fallbackModelSelection", text: "Used for new threads when the default model's provider is out of usage.", terms: "fallback agent provider out of usage new threads", control: Control::Model { none: Some("Not set"), writes_text: false }, ..ENVIRONMENT },
    Setting { page: Page::Threads, section: "New threads", title: "Permissions", key: "defaultRuntimeMode", text: "Default permissions for new threads. Projects can override them.", project_text: "Permissions for new threads in this project.", terms: "new thread default runtime mode supervised approvals auto accept edits full access", control: Control::Choice(RUNTIME_MODES), ..PROJECT },
    Setting { page: Page::Threads, section: "New threads", title: "Workspace", key: "defaultThreadEnvMode", text: "Where new threads start. Projects and their rs3.json can override it.", project_text: "Where new threads in this project start.", terms: "default workspace mode draft local worktree", control: Control::Choice(ON_OFF_WORKSPACE), ..PROJECT },
    Setting { page: Page::Threads, section: "Snooze", title: "Snooze options", key: "snoozePresets", text: "Choices in every snooze menu, listed soonest first. Weekdays mean the next one after today.", terms: "snooze presets times later tonight tomorrow next week remind", control: Control::Custom(pages::threads::snooze), ..ENVIRONMENT },
    Setting { page: Page::Threads, section: "Usage limits", title: "Resume after usage limits", key: "autoResumeLimitedThreads", text: "Automatically resume threads when their usage limits reset. You can cancel auto-resume in each thread.", terms: "usage quota rate limit reset recover continue", ..ENVIRONMENT },
    Setting { page: Page::Threads, section: "Usage limits", title: "Snooze until limits reset", key: "snoozeLimitedThreads", text: "Snooze threads until their usage limits reset. Enable auto-resume to continue the agent after the reset.", terms: "usage quota rate limit reset wake recover continue", ..ENVIRONMENT },
    Setting { page: Page::Threads, section: "Auto-settle", title: "Auto-settle merged threads", key: "sidebarAutoSettleOnMerge", text: "Settle a thread when its pull request merges. Closed pull requests still settle automatically.", terms: "pull request merge closed automatically sidebar", ..PROJECT },
    Setting { page: Page::Threads, section: "Auto-settle", title: "Auto-settle inactive threads", key: "sidebarAutoSettleAfterDays", text: "Sidebar threads with no activity for this long settle automatically. Any new activity un-settles a thread.", terms: "sidebar inactivity days timeout activity", control: Control::Days { min: 1, max: 90, default: 7 }, ..PROJECT },
    Setting { page: Page::Threads, section: "Auto-settle", title: "Keep threads with a PR", key: "sidebarAutoSettleKeepPullRequests", text: "Inactivity does not settle threads with a pull request. Merge and close still do.", terms: "pull request inactivity auto-settle merge close sidebar", needs: Some("threadAutoSettlementScope"), shown: Some(|settings| has_own(settings, "sidebarAutoSettleAfterDays")), ..PROJECT },
    Setting { page: Page::Threads, section: "Text generation", title: "Text generation model", key: "textGenerationModelSelection", text: "For thread titles and other generated text. Source control has its own setting. Text generators from Providers also appear here.", terms: "generated thread titles source control content default provider", control: Control::Model { none: None, writes_text: true }, ..PROJECT },
    Setting { page: Page::Threads, section: "Text generation", is_advanced: true, title: "Thread title instructions", key: "threadTitleInstructions", text: "Appended to the prompt for new and regenerated thread titles.", terms: "generated thread titles prompt custom style naming rename regenerate", control: Control::LongText { placeholder: "Keep titles to a few words. Lead with the main subject." }, ..PROJECT },
    Setting { page: Page::Threads, section: "Text generation", is_advanced: true, title: "Response streaming", key: "responseStreamingMode", text: "Wait for the whole answer, or show each paragraph or code block as soon as it is complete.", terms: "output token paragraph buffered wait turn legacy", control: Control::Choice(&[(Some("turn"), "Wait for the full response"), (Some("paragraph"), "Show finished paragraphs")]), ..PROJECT },
    // Source control
    Setting { page: Page::SourceControl, section: "Repositories", title: "Automatically pull", key: "defaultAutoPull", text: "Keeps the default branch current when the checkout has no local changes or commits. Projects can override it.", project_text: "Keeps this project's default branch current when the checkout has no local changes or commits.", terms: "auto pull default branch current checkout fast forward upstream", ..PROJECT },
    Setting { page: Page::SourceControl, section: "Repositories", title: "Remove agent credits when merging", key: "removeAgentCreditsOnMerge", text: "Remove recognized agent credit lines from merge and squash messages on hosts that support it, keeping human co-authors. Includes auto-merge. Excludes merge queues, stack merges, and existing commits.", terms: "pull request GitLab squash co-authored-by attribution opencode generated", ..PROJECT },
    Setting { page: Page::SourceControl, section: "Repositories", title: "Default merge method", key: "pullRequestMergeMethod", text: "Pull requests start with this method. Last selected reuses whatever you chose most recently on this device.", project_text: "Pull requests in this project start with this method.", terms: "pull request merge squash rebase last selected", control: Control::Choice(&[(None, "Last selected"), (Some("merge"), "Merge"), (Some("squash"), "Squash and merge"), (Some("rebase"), "Rebase and merge")]), ..PROJECT },
    Setting { page: Page::SourceControl, section: "Commits & pull requests", title: "Commit and pull request writing", key: "sourceControlWritingStyle", fields: &["mode"], text: "Match each project's history, use Conventional Commits with short descriptions, or follow your own instructions.", terms: "repository conventions conventional commits custom instructions commit messages change pr titles descriptions body style", control: Control::Choice(&[(Some("repo_conventions"), "Repository conventions"), (Some("conventional_commits"), "Conventional Commits"), (Some("custom"), "Custom instructions")]), ..PROJECT },
    Setting { page: Page::SourceControl, section: "Commits & pull requests", title: "Custom instructions", key: "sourceControlWritingStyle", fields: &["customInstructions"], text: "Your instructions shape commit messages and pull request titles and descriptions.", control: Control::LongText { placeholder: "Keep commit subjects under 60 characters. Keep pull request descriptions short and plain." }, shown: Some(|settings| settings["sourceControlWritingStyle"]["mode"] == "custom"), ..PROJECT },
    Setting { page: Page::SourceControl, section: "Commits & pull requests", title: "Review guides (beta)", key: "reviewGuidesEnabled", text: "Add a Guide tab to pull requests. An agent explains the changes and points out decisions that need review.", terms: "pull request pr guided review guide tour beta experimental", ..ENVIRONMENT },
    Setting { page: Page::SourceControl, section: "Commits & pull requests", title: "Review guide model", key: "reviewGuideModelSelection", text: "Review guides need access to the checkout. If the writer model cannot read it, rs3 uses an available OpenCode instance.", terms: "pull request pr guided review guide brief maintainer", control: Control::Model { none: Some("Source control writer model"), writes_text: false }, shown: Some(|settings| settings["reviewGuidesEnabled"] == true), ..PROJECT },
    Setting { page: Page::SourceControl, section: "Commits & pull requests", title: "Review guide instructions", key: "reviewGuideInstructions", text: "Your preferences for review guides: what to show first, dwell on, or skip. The guide's format and coverage stay the same.", terms: "pull request pr guided review guide preferences taste prompt custom", control: Control::LongText { placeholder: "Show service interfaces before implementations. Skip test files unless they change behavior. Keep summaries to two sentences." }, shown: Some(|settings| settings["reviewGuidesEnabled"] == true), ..PROJECT },
    Setting { page: Page::SourceControl, section: "Commits & pull requests", is_advanced: true, title: "Follow pull request templates", key: "sourceControlWritingStyle", fields: &["followChangeRequestTemplates"], text: "Use the repository's pull request template when it has one.", terms: "repository pr merge request change request description structure", ..PROJECT },
    Setting { page: Page::SourceControl, section: "Commits & pull requests", is_advanced: true, title: "Source control writer model", key: "sourceControlWriterModelSelection", text: "Model for commit messages, pull request text, and branch or bookmark names. When disabled, use the text generation model configured for this environment.", terms: "override generated commit change request pr titles descriptions branch bookmark", control: Control::Model { none: Some("Text generation model"), writes_text: true }, ..PROJECT },
    // Worktrees
    Setting { page: Page::Worktrees, section: "Creation", title: "Worktree location", key: "worktreesDirectory", text: "Folder where new worktrees are created, on any drive, such as D:\\worktrees or ~/worktrees. Existing worktrees stay where they are. Leave empty to use the rs3 home folder.", terms: "folder directory path drive external disk", control: Control::Text { placeholder: "Default" }, ..ENVIRONMENT },
    Setting { page: Page::Worktrees, section: "Creation", title: "Start from remote", key: "newWorktreesStartFromOrigin", text: "Uses the latest commit of the base branch’s tracked remote branch, even if its name differs. Otherwise uses the same-named branch on origin. Uses your local branch if that remote branch is missing.", terms: "new worktrees start remote origin latest fetched branch local", ..PROJECT },
    Setting { page: Page::Worktrees, section: "Creation", is_advanced: true, title: "Submodules", key: "worktreeSubmodules", text: "How new worktrees populate git submodules. Projects and their rs3.json can override it.", project_text: "How new worktrees in this project populate git submodules.", terms: "git submodule init recursive top-level none worktree rs3.json", control: Control::Choice(&[(Some("recursive"), "Recursive"), (Some("top-level"), "Top level only"), (Some("none"), "Skip")]), ..PROJECT },
    Setting { page: Page::Worktrees, section: "Branches", title: "Worktree branch naming", key: "branchNamingMode", text: "Choose how new worktree branches are named from your first message.", terms: "static semantic prefix custom prompt instructions feat fix refactor chore", control: Control::Choice(&[(Some("static"), "Static prefix"), (Some("semantic"), "Semantic prefix"), (Some("custom"), "Custom instructions")]), ..PROJECT },
    Setting { page: Page::Worktrees, section: "Branches", title: "Branch prefix", key: "branchNamePrefix", text: "For example, rs3 or rs3/ produces rs3/add-search. Leave empty for no prefix.", control: Control::Text { placeholder: "No prefix" }, shown: Some(|settings| settings["branchNamingMode"] == "static"), ..PROJECT },
    Setting { page: Page::Worktrees, section: "Branches", title: "Branch naming instructions", key: "branchNameInstructions", text: "Appended to the naming prompt. The model returns the complete branch name; no prefix or suffix is added.", control: Control::LongText { placeholder: "Use julius/ followed by the issue ID and a short description." }, shown: Some(|settings| settings["branchNamingMode"] == "custom"), ..PROJECT },
    Setting { page: Page::Worktrees, section: "Cleanup", title: "Automatic worktree cleanup", key: "worktreeCleanup", fields: &["mode"], text: "Use each machine's worktree cleanup settings.", terms: "disk storage automatic", control: Control::Custom(pages::storage::cleanup_mode), ..PROJECT },
    Setting { page: Page::Worktrees, section: "Cleanup", title: "Delete worktrees with deleted threads", key: "worktreeCleanup", fields: &["worktreeOnDelete"], text: "Remove unused worktrees when active or archived threads are deleted. Worktrees with local changes are kept.", ..PROJECT },
    Setting { page: Page::Worktrees, section: "Cleanup", title: "Delete merged worktrees", key: "worktreeCleanup", fields: &["worktreeOnMerge"], text: "Remove worktrees whose pull request is merged and whose commits are included in the default branch.", ..PROJECT },
    Setting { page: Page::Worktrees, section: "Cleanup", title: "Delete inactive worktrees", key: "worktreeCleanup", fields: &["worktreeAfterDays"], text: "Remove worktrees after their threads have been inactive for this many days. Branches and thread history are kept.", control: Control::Days { min: 1, max: 3650, default: 30 }, ..PROJECT },
    Setting { page: Page::Worktrees, section: "Cleanup", title: "Delete settled worktrees", key: "worktreeCleanup", fields: &["worktreeSettledAfterDays"], text: "Remove worktrees this many days after their thread settles. Set 0 days to remove them at the next cleanup. Branches and thread history are kept.", control: Control::Days { min: 0, max: 3650, default: 7 }, ..PROJECT },
    Setting { page: Page::Worktrees, section: "Cleanup", title: "Delete unchanged worktrees", key: "worktreeCleanup", fields: &["worktreeUnchanged"], text: "Remove worktrees with no commits beyond the default branch.", ..PROJECT },
    Setting { page: Page::Worktrees, section: "Cleanup", title: "Keep worktrees with local changes", key: "worktreeCleanup", fields: &["worktreeKeepWhen"], text: "Any local files includes ignored ones, except node_modules. The other choices delete ignored files, including .env.", terms: "any local files uncommitted changes edited tracked files ignored env build output cleanup", control: Control::Choice(&[(Some("any-local-files"), "Any local files"), (Some("uncommitted-changes"), "Uncommitted changes"), (Some("tracked-changes"), "Edited tracked files")]), ..PROJECT },
    // Providers
    Setting { page: Page::Providers, section: "Checks", title: "Compact idle threads", key: "idleCompaction", text: "Offer to compact an OpenCode thread after 70 minutes of inactivity when it has at least 200,000 tokens.", terms: "opencode context compaction idle tokens usage summary resume", control: Control::Choice(&[(Some("onReturn"), "When you return"), (Some("off"), "Never")]), ..ENVIRONMENT },
    Setting { page: Page::Providers, section: "Checks", title: "Automatically update provider CLIs", key: "autoUpdateProviders", text: "Install newer provider CLIs when no agent is working. Needs provider update checks; pinned or manually installed CLIs are left alone.", ..ENVIRONMENT },
    // Maintenance
    Setting { page: Page::Maintenance, section: "Updates", title: "Provider update checks", key: "enableProviderUpdateChecks", text: "Ask the npm registry whether a newer OpenCode is available. Uses the registry in your npm configuration.", terms: "installed cli versions newer available opencode", ..ENVIRONMENT },
    Setting { page: Page::Maintenance, section: "Updates", title: "Continue threads after restarts", key: "continueThreadsAfterServerUpdate", text: "Automatically resume interrupted threads after an update, crash, or machine restart on the selected environments.", terms: "resume running active interrupted work restart reboot machine crash automatically", ..PROJECT },
    Setting { page: Page::Maintenance, section: "Background activity", title: "Background activity", key: "backgroundActivity", text: "Choose how much rs3 does while nobody looks: Git refreshes, provider health probes, and power checks.", terms: "balanced performance battery saver advanced git fetch provider health refresh host power monitor idle policy interval", control: Control::Custom(pages::storage::background), ..ENVIRONMENT },
    Setting { page: Page::Maintenance, section: "Background activity", title: "Keep awake while agents work", key: "keepAwakeWhileAgentsWork", text: "Stop the computer from going to sleep while agents are working, and let it sleep once they finish. Closing a laptop lid still puts it to sleep.", terms: "caffeinate sleep prevent stay awake power laptop lid inhibit", ..ENVIRONMENT },
    Setting { page: Page::Maintenance, section: "Logs", title: "Delete old rotated logs", key: "storageCleanup", fields: &["logsAfterDays"], text: "Delete inactive rotated log files after this many days. Current logs are kept.", terms: "disk storage delete old rotated logs cleanup retention", control: Control::Days { min: 1, max: 3650, default: 30 }, ..ENVIRONMENT },
    Setting { page: Page::Labs, section: "Beta", title: "Boring sidebar (group by project)", key: "boringSidebarEnabled", text: "Group sidebar threads into project folders. Pinned threads stay on top, and Snoozed and Settled stay below the folders.", terms: "beta folders project tree classic sidebar", ..PLAIN },
    Setting { page: Page::Labs, section: "Beta", title: "Two-line folder rows", key: "boringSidebarMultilineRows", text: "Show folder threads on two lines: the title, then the items you place on the sidebar thread card in Appearance.", terms: "beta boring sidebar folder rows multiline branch pull request details", ..PLAIN },
    Setting { page: Page::Labs, section: "Beta", title: "Thread groups", key: "threadGroupsEnabled", text: "In the sidebar, choose Add to group… or Move to group… (under Organize if shown). Forks and agent-started threads join automatically. Subagents stay separate.", terms: "beta group related threads sidebar machines add to group move to group organize by topic projects forks subagents", ..ENVIRONMENT },
    Setting { page: Page::Labs, section: "Beta", title: "Group color background", key: "sidebarThreadGroupTint", text: "Tint a thread group and its threads with the group's icon color.", terms: "beta thread group tint colour background highlight sidebar", ..PLAIN },
    Setting { page: Page::Labs, section: "Beta", title: "Thread pop-out windows", key: "threadPopoutWindowsEnabled", text: "Open a thread in its own window, from its title or right-click menu.", terms: "beta popout pop out detach floating standalone thread window separate window", ..PLAIN },
    Setting { page: Page::Labs, section: "Beta", title: "Background compaction", key: "backgroundCompactionEnabled", text: "Prepare context while OpenCode works. For OpenCode 2.3.1 and later, changes apply the next time rs3 starts the server.", terms: "beta compact compaction context window summarize pause opencode", ..ENVIRONMENT },
    Setting { page: Page::Labs, section: "Beta", title: "MCP gateway", key: "mcpGatewayEnabled", text: "rs3 handles HTTP MCP sign-in. Sign in again here if you signed in elsewhere. Changes apply when the agent restarts.", terms: "beta mcp server gateway sign in oauth token opencode connector proxy", ..ENVIRONMENT },
    Setting { page: Page::Labs, section: "Beta", title: "Delete old tool calls", key: "deleteOldToolCalls", text: "Permanently delete tool calls and reasoning after a subagent is idle for 2 days or another thread for 30 days, and long tool input and output from before a compaction after 2 days. Messages and answers stay. Runs only when the database is over 1 GiB.", terms: "beta database size disk storage cleanup retention tool output reasoning", needs: Some("deleteOldToolCalls"), ..ENVIRONMENT },
];

/// Settings of this device that no part of this app reads yet. They are kept and searched for
/// nowhere, so nothing on screen promises what does not happen. Whoever reads one takes it out.
pub const UNREAD: &[&str] = &[
    "sidebarProjectSortOrder", "sidebarWorkingShelfEnabled", "confirmThreadUnpin", "confirmThreadArchive", "confirmThreadDelete", "confirmQuit",
    "composerRichTextEnabled", "fileLinkOpenTarget",
    "openThreadsAtLastUserMessage", "screenReaderAnnouncements", "screenReaderWindowTitle",
    "proactivePanelsEnabled", "pullRequestLinksOpenInApp",
];

impl Setting {
    pub fn is_read(&self) -> bool {
        self.place != Where::Device || !UNREAD.contains(&self.key)
    }

    pub fn id(&self) -> String {
        format!("{}{}", self.key, self.fields.concat())
    }
}
