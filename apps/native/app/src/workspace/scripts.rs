//! The project's actions: the button that runs them, their output and the form that edits them.
use super::{Place, SETTINGS, TERMINAL, Workspace, call, card, open_form};
use crate::{live::commands::describe, model::split};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        h_flex,
        input::{Input, InputState, Textarea, TextareaState},
        menu::{DropdownMenu as _, PopupMenuItem},
        switch::Switch,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::workspace::scripts;
use rs3_wire::{
    generated::{ProjectScript as Script, ProjectScriptIcon as ScriptIcon, TerminalAttachStreamEvent as Output, TerminalObserveInput, TerminalObserveInputRequired, TerminalSessionStatus},
    methods::{ProjectsReadFile, ServerRemoveKeybinding, ServerUpsertKeybinding, ServerUpdateSettings, TerminalClose, TerminalObserve, TerminalOpen, TerminalWrite},
};
use serde_json::json;
use std::collections::HashMap;

/// How much of an action's output is kept, in bytes.
const KEPT: usize = 64 * 1024;
const ICONS: [(ScriptIcon, &str, IconName); 6] = [
    (ScriptIcon::Play, "Play", IconName::Play),
    (ScriptIcon::Test, "Test", IconName::FlaskConical),
    (ScriptIcon::Lint, "Lint", IconName::ListChecks),
    (ScriptIcon::Configure, "Configure", IconName::Wrench),
    (ScriptIcon::Build, "Build", IconName::Hammer),
    (ScriptIcon::Debug, "Debug", IconName::Bug),
];

fn icon(icon: &ScriptIcon) -> IconName {
    ICONS.iter().find(|(known, ..)| known == icon).map_or(IconName::Play, |(.., name)| *name)
}

/// An action started from this window, with what it printed.
pub struct Run {
    name: SharedString,
    terminal: String,
    thread: SharedString,
    raw: String,
    text: SharedString,
    ended: Option<SharedString>,
    /// The command is over and its shell waits, as in a terminal.
    is_idle: bool,
    stopping: bool,
    command: String,
    scroll: ScrollHandle,
    _follow: Task<()>,
}

pub struct Scripts {
    terminals: Entity<crate::terminal::Terminals>,
    space: Entity<Workspace>,
    key: SharedString,
    /// The action last started in each project.
    last: HashMap<SharedString, String>,
    runs: Vec<Entity<Run>>,
    saving: std::collections::HashSet<String>,
}

/// Text as a screen would show it, without cursor movement: colour codes and overwritten lines go.
fn plain(raw: &str) -> String {
    let mut text = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                Some('[') => while chars.next().is_some_and(|c| !('@'..='~').contains(&c)) {},
                Some(']' | 'P' | '_' | '^') => {
                    while let Some(c) = chars.next() {
                        if c == '\x07' || c == '\x1b' && chars.next_if_eq(&'\\').is_some() {
                            break;
                        }
                    }
                }
                Some('(' | ')' | '#' | '%') => drop(chars.next()),
                _ => {}
            },
            '\r' if chars.peek() == Some(&'\n') => {}
            '\r' => {
                // What follows overwrites the line, as progress bars do.
                let line = text.rfind('\n').map_or(0, |at| at + 1);
                if chars.peek().is_some() {
                    text.truncate(line);
                }
            }
            '\x08' => drop(text.pop()),
            '\n' | '\t' => text.push(c),
            c if c.is_control() => {}
            c => text.push(c),
        }
    }
    text
}

// Short commands can finish between two server process samples. Readline brackets the
// prompt with paste-mode changes. Require the exact prompt that echoed our command.
fn prompt_returned(raw: &str, command: &str) -> bool {
    let Some((before, prompt)) = raw.rsplit_once("\x1b[?2004h") else { return false };
    if prompt.is_empty() || prompt.contains(['\r', '\n']) { return false; }
    let Some((echo, _)) = before.rsplit_once("\x1b[?2004l") else { return false };
    echo.rsplit_once("\x1b[?2004h").is_some_and(|(_, line)| {
        line.strip_prefix(prompt).is_some_and(|typed| typed.trim_end_matches(['\r', '\n']) == command.trim_end_matches('\r'))
    })
}

impl Run {
    fn receive(&mut self, output: Output, cx: &mut Context<Self>) {
        match output {
            Output::Snapshot(event) => {
                self.raw = event.snapshot.history;
                if matches!(event.snapshot.status, TerminalSessionStatus::Exited) {
                    self.end(event.snapshot.exit_code);
                }
            }
            Output::Output(event) => self.raw.push_str(&event.data),
            Output::Cleared(_) => self.raw.clear(),
            Output::Exited(event) => self.end(event.exit_code),
            Output::Closed(_) => self.end(None),
            Output::Activity(event) => self.is_idle = !event.has_running_subprocess,
            Output::Error(event) => self.raw.push_str(&event.message),
            _ => return,
        }
        if self.raw.len() > KEPT * 2 {
            let from = self.raw.ceil_char_boundary(self.raw.len() - KEPT);
            self.raw.drain(..from);
        }
        if matches!(self.raw.as_bytes().last(), Some(b' ')) && prompt_returned(&self.raw, &self.command) {
            self.is_idle = true;
        }
        self.text = plain(&self.raw).trim_end().to_owned().into();
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    fn state(&self) -> SharedString {
        self.ended.clone().unwrap_or_else(|| if self.is_idle { "Finished" } else { "Running" }.into())
    }

    fn end(&mut self, code: Option<i64>) {
        self.ended = Some(code.map_or("Ended".into(), |code| format!("Exited with code {code}")).into());
    }
}

impl Render for Run {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let lines: Vec<SharedString> = self.text.lines().rev().take(400).map(|line| line.to_owned().into()).collect::<Vec<_>>().into_iter().rev().collect();
        v_flex()
            .gap_2()
            .child(div().id("run-state").role(Role::Status).text_xs().text_color(colors.muted_foreground).child(self.state()))
            .child(
                v_flex()
                    .id("run-output")
                    .role(Role::Log)
                    .aria_label(format!("Output of {}", self.name))
                    .h(px(360.))
                    .p_3()
                    .track_scroll(&self.scroll)
                    .overflow_y_scroll()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.muted)
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_xs()
                    .line_height(px(18.))
                    .children(lines.into_iter().map(|line| div().min_h(px(18.)).flex_none().child(line))),
            )
    }
}

fn command(id: &str) -> String {
    format!("script.{id}.run")
}

fn shortcuts(place: &Place, id: &str) -> Vec<String> {
    let command = command(id);
    place.remote.facts.lock().unwrap().shortcuts.iter().filter(|rule| rule.command == command).map(|rule| scripts::shortcut(&rule.shortcut)).collect()
}

fn pressed(key: &Keystroke) -> String {
    let m = key.modifiers;
    scripts::shortcut(&rs3_wire::generated::KeybindingShortcut {
        mod_key: m.control, ctrl_key: false, alt_key: m.alt, meta_key: m.platform, shift_key: m.shift, key: key.key.to_lowercase(),
    })
}

fn can_bind(event: &KeystrokeEvent) -> bool {
    let stroke = &event.keystroke;
    let modifiers = stroke.modifiers;
    let function_key = stroke.key.strip_prefix('f').is_some_and(|n| n.parse::<u8>().is_ok_and(|n| (1..=24).contains(&n)));
    !matches!(event.input_preference, InputPreference::CharacterInput) && (modifiers.control || modifiers.alt || modifiers.platform || function_key)
}

impl Scripts {
    pub(crate) fn run_shortcut(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(place) = self.place(cx).filter(|place| place.thread.is_some() && place.remote.may(TERMINAL)) else { return false };
        if self.saving.contains(&place.remote.id) { return false; }
        let Some(script) = Self::list(&place).into_iter().find(|script| script.id == id) else { return false };
        self.run(&script, window, cx);
        true
    }

    fn import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(place) = self.place(cx) else { return };
        let project = place.project_key();
        cx.spawn_in(window, async move |this, cx| {
            let result = call::<ProjectsReadFile>(&place.remote, json!({ "cwd": place.project.workspace_root, "relativePath": "rs3.json", "allowMissing": true })).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.place(cx).is_none_or(|now| now.project_key() != project) { return; }
                let file = match result {
                    Ok(file) => file,
                    Err(error) => return this.fail("Could not read rs3.json".into(), error, cx),
                };
                let Some(entries) = (!file.truncated).then(|| scripts::imports(&file.contents, &Self::list(&place))).flatten().filter(|list| !list.is_empty()) else {
                    return this.space.update(cx, |space, cx| space.tell("No actions to import", "Check the scripts in rs3.json.", cx));
                };
                let view = cx.entity();
                window.open_dialog(cx, move |dialog, _, _| {
                    let rows = entries.iter().enumerate().map(|(index, script)| {
                        let (script, view, project) = (script.clone(), view.clone(), project.clone());
                        Button::new(("import", index)).ghost().icon(icon(&script.icon)).label(script.name.clone()).tooltip(script.command.clone()).on_click(move |_, window, cx| {
                            window.close_dialog(cx);
                            view.update(cx, |this, cx| {
                                if this.place(cx).is_some_and(|now| now.project_key() == project) {
                                    this.edit(Some(script.clone()), window, cx);
                                }
                            });
                        })
                    });
                    dialog.title("Import from rs3.json").child(v_flex().id("file-actions").max_h(px(320.)).overflow_y_scroll().children(rows))
                });
            });
        }).detach();
    }

    pub fn new(space: Entity<Workspace>, terminals: Entity<crate::terminal::Terminals>, cx: &mut Context<Self>) -> Self {
        cx.observe(&space, |_, _, cx| cx.notify()).detach();
        Self { terminals, space, key: "".into(), last: HashMap::new(), runs: vec![], saving: Default::default() }
    }

    pub fn open(&mut self, key: SharedString, cx: &mut Context<Self>) {
        self.key = key;
        cx.notify();
    }

    fn place(&self, cx: &App) -> Option<Place> {
        self.space.read(cx).place(&self.key, cx)
    }

    fn list(place: &Place) -> Vec<Script> {
        scripts::resolve(&place.remote.facts.lock().unwrap().settings, &place.project.id, &place.project.scripts)
    }

    fn fail(&self, title: String, error: String, cx: &mut Context<Self>) {
        self.space.update(cx, |space, cx| space.fail(title, error, cx));
    }

    fn run(&mut self, script: &Script, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(place) = self.place(cx).filter(|place| place.thread.is_some()) else { return };
        if !place.remote.may(TERMINAL) || !Self::list(&place).contains(script) {
            return self.fail("Could not run the action".into(), "The project or action changed. Reopen the actions menu.".into(), cx);
        }
        self.last.insert(place.project_key(), script.id.clone());
        let (thread, key, terminals) = (split(&self.key).1.to_owned(), self.key.clone(), self.terminals.clone());
        let Some(terminal) = terminals.update(cx, |store, cx| store.launch_action(&key, &script.name, cx)) else {
            return self.fail("Could not run the action".into(), "Terminal unavailable.".into(), cx);
        };
        let mut env = json!({ "RS3_PROJECT_ROOT": place.project.workspace_root });
        if let Some(path) = &place.worktree {
            env["RS3_WORKTREE_PATH"] = path.clone().into();
        }
        let open = json!({
            "threadId": thread, "terminalId": terminal, "cwd": place.cwd(), "worktreePath": place.worktree, "cols": 120, "rows": 30, "env": env,
            "stopOnSettle": script.stop_on_settle == Some(true),
        });
        let write = json!({ "threadId": thread, "terminalId": terminal, "data": scripts::typed(&script.command) });
        let run = cx.new(|cx| {
            let remote = place.remote.clone();
            let input = TerminalObserveInput { max_history_bytes: Some(KEPT as i64), ..TerminalObserveInputRequired { terminal_id: terminal.clone(), thread_id: thread.clone() }.into() };
            let id = terminal.clone();
            let follow = cx.spawn(async move |this: WeakEntity<Run>, cx| {
                let started = async {
                    call::<TerminalOpen>(&remote, open).await?;
                    call::<TerminalWrite>(&remote, write).await
                };
                let result = started.await;
                terminals.update(cx, |store, cx| store.action_opened(key, id, result.is_ok(), cx));
                if let Err(error) = result {
                    let _ = this.update(cx, |this, cx| {
                        (this.ended, this.text) = (Some("Did not start".into()), error.into());
                        cx.notify();
                    });
                    return;
                }
                let mut output = remote.environment.subscribe::<TerminalObserve>(move || input.clone());
                while let Some(event) = output.next().await {
                    let done = this.update(cx, |this, cx| match event {
                        Ok(event) => {
                            this.receive(event, cx);
                            this.ended.is_some()
                        }
                        Err(error) => {
                            this.ended = Some(describe(&error).into());
                            cx.notify();
                            true
                        }
                    });
                    if done.unwrap_or(true) {
                        break;
                    }
                }
            });
            Run { name: script.name.clone().into(), terminal, thread: self.key.clone(), raw: String::new(), text: "".into(), ended: None, is_idle: false, stopping: false, command: scripts::typed(&script.command), scroll: ScrollHandle::new(), _follow: follow }
        });
        cx.observe(&run, |_, _, cx| cx.notify()).detach();
        self.runs.push(run);
        cx.notify();

    }

    fn show(run: Entity<Run>, window: &mut Window, cx: &mut App) {
        window.open_dialog(cx, move |dialog, _, cx| dialog.title(run.read(cx).name.clone()).w(px(720.)).child(run.clone()));
    }

    /// Closes the terminal of an action, which ends it.
    fn stop(&mut self, run: &Entity<Run>, cx: &mut Context<Self>) {
        let (thread, terminal) = (run.read(cx).thread.clone(), run.read(cx).terminal.clone());
        let Some(remote) = self.space.read(cx).remote(&thread, cx) else { return };
        if run.read(cx).stopping { return; }
        run.update(cx, |run, _| run.stopping = true);
        let run = run.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = call::<TerminalClose>(&remote, json!({ "threadId": split(&thread).1, "terminalId": terminal })).await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(_) => {
                        this.terminals.update(cx, |store, cx| store.change(&thread, |layout| layout.close(&terminal), cx));
                        this.runs.retain(|other| *other != run);
                    }
                    Err(error) => {
                        run.update(cx, |run, _| run.stopping = false);
                        this.fail("Could not stop the action".into(), error, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save(&mut self, place: &Place, list: Vec<Script>, id: String, key: String, cx: &mut Context<Self>) {
        let by_project = place.remote.can("projectSettingsOverrides");
        let patch = scripts::patch(&place.remote.facts.lock().unwrap().settings, &place.project.id, &list, by_project);
        let remote = place.remote.clone();
        let mut previous = shortcuts(place, &id);
        let deleting = list.iter().all(|script| script.id != id);
        let shared = deleting && {
            let settings = remote.facts.lock().unwrap().settings.clone();
            let contains = |items: &serde_json::Value| items.as_array().is_some_and(|items| items.iter().any(|item| item["id"] == id));
            contains(&settings["defaultProjectScripts"]) ||
                settings["projectSettingsOverrides"].as_object().is_some_and(|all| all.iter().any(|(other, entry)| other != &place.project.id && contains(&entry["defaultProjectScripts"]))) ||
                remote.shell.lock().unwrap().shell().is_some_and(|shell| shell.projects.iter().any(|other| other.id != place.project.id && scripts::resolve(&settings, &other.id, &other.scripts).iter().any(|script| script.id == id)))
        };
        if !self.saving.insert(remote.id.clone()) {
            return self.fail("Could not save the action".into(), "Wait for the previous action to finish saving.".into(), cx);
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let save = async {
                call::<ServerUpdateSettings>(&remote, json!({ "patch": patch })).await?;
                if shared || previous.last().map(String::as_str).unwrap_or_default() == key { return Ok::<_, String>(()); }
                let command = command(&id);
                let replace = (!key.is_empty()).then(|| previous.pop()).flatten();
                let mut rules = None;
                for old in previous {
                    rules = Some(call::<ServerRemoveKeybinding>(&remote, json!({ "command": command, "key": old })).await.map_err(|error| format!("The action was saved, but its shortcut could not be removed. {error}"))?);
                }
                if !key.is_empty() {
                    let mut input = json!({ "command": command, "key": key });
                    if let Some(old) = replace { input["replace"] = json!({ "command": command, "key": old }); }
                    rules = Some(call::<ServerUpsertKeybinding>(&remote, input).await.map_err(|error| format!("The action was saved, but its shortcut could not be updated. {error}"))?);
                }
                if let Some(rules) = rules {
                    remote.facts.lock().unwrap().shortcuts = rules.keybindings.0.into_iter().filter(|rule| rule.command.starts_with("script.") && rule.when_ast.is_none()).collect();
                }
                Ok(())
            };
            let result = save.await;
            let _ = this.update(cx, |this, cx| {
                this.saving.remove(&remote.id);
                if let Err(error) = result { this.fail("Action settings".into(), error, cx); }
                cx.notify();
            });
        })
        .detach();
    }

    fn edit(&mut self, script: Option<Script>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(place) = self.place(cx) else { return };
        let title = if script.as_ref().is_some_and(|script| !script.id.is_empty()) { "Edit Action" } else { "Add Action" };
        let scripts = cx.entity();
        let form = cx.new(|cx| Form::new(scripts, &place, script, window, cx));
        let start = form.read(cx).name.focus_handle(cx);
        open_form(title, 520., form, Some(start), Form::save, window, cx);
    }

    /// The actions started here in the open thread, while they run and until put away.
    pub fn render_runs(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let runs: Vec<_> = self.runs.iter().filter(|run| run.read(cx).thread == self.key).cloned().collect();
        if runs.is_empty() {
            return None;
        }
        let colors = cx.theme().colors;
        let rows: Vec<_> = runs
            .into_iter()
            .enumerate()
            .map(|(index, run)| {
                let held = run.read(cx);
                let state = held.state();
                let last: SharedString = held.text.lines().rfind(|line| !line.trim().is_empty()).unwrap_or("").to_owned().into();
                let (runs, name) = (held.ended.is_none() && !held.is_idle, held.name.clone());
                let (shown, stopped) = (run.clone(), run.clone());
                h_flex()
                    .id(("run", index))
                    .role(Role::ListItem)
                    .aria_label(format!("{name}, {state}"))
                    .gap_2()
                    .px_3()
                    .min_h(px(30.))
                    .text_sm()
                    .child(Icon::new(IconName::SquareTerminal).size_4().flex_none().text_color(colors.muted_foreground))
                    .child(div().flex_none().child(name))
                    .child(div().flex_none().text_xs().text_color(colors.muted_foreground).child(state))
                    .child(div().flex_1().min_w_0().truncate().text_xs().font_family(cx.theme().mono_font_family.clone()).text_color(colors.muted_foreground).child(last))
                    .child(Button::new("output").ghost().xsmall().label("Output").on_click(move |_, window, cx| Self::show(shown.clone(), window, cx)))
                    .child(Button::new("stop").ghost().xsmall().disabled(held.stopping).label(if runs { "Stop" } else { "Dismiss" }).on_click(cx.listener(move |this, _, _, cx| this.stop(&stopped, cx))))
            })
            .collect();
        Some(v_flex().id("runs").role(Role::List).aria_label("Running actions").w_full().py_1().rounded(px(12.)).border_1().border_color(colors.border).bg(colors.popover).children(rows).into_any_element())
    }
}

impl Render for Scripts {
    /// A row of the details card.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(place) = self.place(cx) else { return div().into_any_element() };
        let ready = !self.saving.contains(&place.remote.id);
        // They run in a terminal of the thread, so it has to exist.
        let ready_to_run = ready && place.thread.is_some();
        let (may_run, may_edit) = (ready_to_run && place.remote.may(TERMINAL), ready && place.remote.may(SETTINGS));
        let list = Self::list(&place);
        let last = self.last.get(&place.project_key()).and_then(|id| list.iter().find(|script| script.id == *id));
        let Some(first) = last.or_else(|| scripts::primary(&list)).or(list.first()).cloned() else {
            let view = cx.entity();
            let more = card::more("import-action", "More script actions", cx).disabled(!may_edit).dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let view = view.clone();
                menu.item(PopupMenuItem::new("Import from rs3.json").icon(IconName::Download).on_click(move |_, window, cx| view.update(cx, |this, cx| this.import(window, cx))))
            });
            let add = card::button("add-action", IconName::Plus, "Add project script", false, cx).flex_1().min_w_0().disabled(!may_edit).on_click(cx.listener(|this, _, window, cx| this.edit(None, window, cx)));
            return h_flex().w_full().child(add).child(more).into_any_element();
        };
        let view = cx.entity();
        let name = first.name.clone();
        let project = place.project_key();
        h_flex()
            .w_full()
            .id("project-actions")
            .role(Role::Group)
            .aria_label("Project actions")
            .child(card::button("run-action", icon(&first.icon), name.clone(), false, cx).flex_1().min_w_0().accessibility_label(format!("Run {name}")).tooltip(first.command.clone()).disabled(!may_run).on_click(cx.listener(move |this, _, window, cx| this.run(&first, window, cx))))
            .child(card::more("action-menu", "Script actions", cx).tooltip("Script actions").dropdown_menu_with_anchor(Anchor::TopRight, move |menu, window, cx| {
                let act = |script: Option<Script>, act: fn(&mut Self, Option<Script>, &mut Window, &mut Context<Self>)| {
                    let (view, project) = (view.clone(), project.clone());
                    move |_: &ClickEvent, window: &mut Window, cx: &mut App| view.update(cx, |this, cx| {
                        if this.place(cx).is_some_and(|place| place.project_key() == project) {
                            act(this, script.clone(), window, cx);
                        }
                    })
                };
                let menu = list.iter().fold(menu.min_w(px(220.)), |menu, script| {
                    let label = if script.run_on_worktree_create { format!("{} (setup)", script.name) } else { script.name.clone() };
                    menu.item(PopupMenuItem::new(label).icon(icon(&script.icon)).disabled(!may_run).on_click(act(Some(script.clone()), |this, script, window, cx| if let Some(script) = script { this.run(&script, window, cx) })))
                });
                let menu = menu.separator().item(PopupMenuItem::new("Add project script").icon(IconName::Plus).disabled(!may_edit).on_click(act(None, Self::edit)));
                if !may_edit {
                    return menu;
                }
                let menu = menu.item(PopupMenuItem::new("Import from rs3.json").icon(IconName::Download).on_click(act(None, |this, _, window, cx| this.import(window, cx))));
                let (list, view, project) = (list.clone(), view.clone(), project.clone());
                menu.submenu("Edit action", window, cx, move |menu, _, _| {
                    list.iter().fold(menu, |menu, script| {
                        let (view, script, project) = (view.clone(), script.clone(), project.clone());
                        menu.item(PopupMenuItem::new(script.name.clone()).icon(icon(&script.icon)).on_click(move |_, window, cx| view.update(cx, |this, cx| {
                            if this.place(cx).is_some_and(|place| place.project_key() == project) { this.edit(Some(script.clone()), window, cx); }
                        })))
                    })
                })
            }))
            .into_any_element()
    }
}

struct Form {
    scripts: Entity<Scripts>,
    /// The action that is edited; none for a new one.
    held: Option<Script>,
    project: SharedString,
    shortcut: String,
    capture: FocusHandle,
    _record: Subscription,
    name: Entity<InputState>,
    command: Entity<TextareaState>,
    icon: ScriptIcon,
    on_create: bool,
    waits: bool,
    on_settle: bool,
    stops: bool,
    error: Option<&'static str>,
}

impl Form {
    fn new(scripts: Entity<Scripts>, place: &Place, held: Option<Script>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (name, command) = held.as_ref().map(|script| (script.name.clone(), script.command.clone())).unwrap_or_default();
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Test").default_value(name));
        let view = cx.weak_entity();
        let capture = cx.focus_handle();
        let focus = capture.clone();
        let record = cx.intercept_keystrokes(move |event, window, cx| {
            if !focus.is_focused(window) { return; }
            let key = pressed(&event.keystroke);
            if matches!(key.as_str(), "tab" | "shift+tab" | "esc") { return; }
            cx.stop_propagation();
            window.prevent_default();
            let _ = view.update(cx, |this, cx| {
                this.error = None;
                if matches!(key.as_str(), "backspace" | "delete") {
                    this.shortcut.clear();
                } else if can_bind(event) {
                    this.shortcut = key;
                } else {
                    this.error = Some("Use a modifier or a function key.");
                }
                cx.notify();
            });
        });
        Self {
            project: place.project_key(),
            shortcut: held.as_ref().and_then(|script| shortcuts(place, &script.id).pop()).unwrap_or_default(),
            capture,
            _record: record,
            scripts,
            name,
            command: cx.new(|cx| TextareaState::new(window, cx).placeholder("npm test").default_value(command)),
            icon: held.as_ref().map_or(ScriptIcon::Play, |script| script.icon.clone()),
            on_create: held.as_ref().is_some_and(|script| script.run_on_worktree_create),
            waits: held.as_ref().is_some_and(|script| script.async_ == Some(false)),
            on_settle: held.as_ref().is_some_and(|script| script.run_on_settle == Some(true)),
            stops: held.as_ref().is_some_and(|script| script.stop_on_settle == Some(true)),
            held: held.filter(|script| !script.id.is_empty()),
            error: None,
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (name, command) = (self.name.read(cx).value().trim().to_owned(), self.command.read(cx).value().trim().to_owned());
        self.error = if name.is_empty() { Some("Name is required.") } else { command.is_empty().then_some("Command is required.") };
        cx.notify();
        let Some(place) = self.scripts.read(cx).place(cx).filter(|_| self.error.is_none()) else { return };
        if place.project_key() != self.project {
            self.error = Some("The project changed. Reopen the action.");
            return;
        }
        let mut list = Scripts::list(&place);
        if self.held.as_ref().is_some_and(|held| !list.contains(held)) {
            self.error = Some("The action changed. Reopen it before saving.");
            return;
        }
        let taken: Vec<String> = {
            let facts = place.remote.facts.lock().unwrap();
            let overrides = facts.settings["projectSettingsOverrides"].as_object().into_iter().flat_map(|all| all.values());
            let shared = std::iter::once(&facts.settings["defaultProjectScripts"]).chain(overrides.map(|own| &own["defaultProjectScripts"]));
            let ids = shared.flat_map(|list| list.as_array().into_iter().flatten()).filter_map(|script| script["id"].as_str());
            ids.map(str::to_owned).chain(list.iter().map(|script| script.id.clone())).collect()
        };
        let saved = Script {
            async_: (self.on_create && self.waits).then_some(false),
            command,
            icon: self.icon.clone(),
            id: self.held.as_ref().map_or_else(|| scripts::next_id(&name, &taken), |script| script.id.clone()),
            name,
            run_on_settle: self.on_settle.then_some(true),
            run_on_worktree_create: self.on_create,
            stop_on_settle: self.stops.then_some(true),
        };
        let id = saved.id.clone();
        for other in list.iter_mut().filter(|script| script.id != saved.id) {
            scripts::release(other, &saved);
        }
        match list.iter_mut().find(|script| script.id == saved.id) {
            Some(held) => *held = saved,
            None => list.push(saved),
        }
        self.scripts.update(cx, |scripts, cx| scripts.save(&place, list, id, self.shortcut.clone(), cx));
        window.close_dialog(cx);
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(held) = self.held.clone() else { return };
        let scripts = self.scripts.clone();
        let project = self.project.clone();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (scripts, held, project) = (scripts.clone(), held.clone(), project.clone());
            dialog.title(format!("Delete action \"{}\"?", held.name)).description("This action cannot be undone.").ok_text("Delete").ok_variant(ButtonVariant::Danger).show_cancel(true).on_ok(move |_, window, cx| {
                scripts.update(cx, |scripts, cx| {
                    if let Some(place) = scripts.place(cx).filter(|place| place.project_key() == project) {
                        let mut list = Scripts::list(&place);
                        if !list.contains(&held) {
                            return scripts.fail("Could not delete the action".into(), "The action changed. Reopen it before deleting.".into(), cx);
                        }
                        list.retain(|script| script.id != held.id);
                        scripts.save(&place, list, held.id.clone(), String::new(), cx);
                    }
                });
                window.close_all_dialogs(cx);
                false
            })
        });
    }
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let label = |text: &'static str| div().font_weight(FontWeight::MEDIUM).child(text);
        let switch = |id: &'static str, text: &'static str, on: bool, set: fn(&mut Self, bool)| {
            h_flex().justify_between().gap_3().child(text).child(Switch::new(id).accessibility_label(text).checked(on).on_change(cx.listener(move |this, on: &bool, _, cx| {
                set(this, *on);
                cx.notify();
            })))
        };
        let icons = ICONS.map(|(kind, name, icon)| {
            let chosen = kind == self.icon;
            Button::new(name).small().icon(icon).label(name).toggled(chosen).when(!chosen, |button| button.ghost()).on_click(cx.listener(move |this, _, _, cx| {
                this.icon = kind.clone();
                cx.notify();
            }))
        });
        v_flex()
            .gap_4()
            .text_sm()
            .child(div().text_color(muted).child("Actions are project-scoped commands you can run from the top bar."))
            .child(v_flex().gap_1().child(label("Name")).child(Input::new(&self.name).aria_label("Name")))
            .child(v_flex().gap_1().child(label("Icon")).child(h_flex().flex_wrap().gap_1().children(icons)))
            .child(v_flex().gap_1().child(label("Command")).child(Textarea::new(&self.command).aria_label("Command").h(px(76.))))
            .child(v_flex().gap_1().child(label("Shortcut")).child(
                div().id("shortcut").role(Role::Button).aria_label(format!("Shortcut, {}", self.shortcut)).track_focus(&self.capture).tab_index(0)
                    .border_1().border_color(cx.theme().border).rounded_md().px_3().py_1().cursor_pointer()
                    .focus(|line| line.border_color(cx.theme().primary))
                    .child(if self.shortcut.is_empty() { "Press shortcut".to_owned() } else { self.shortcut.clone() })
                    .on_click(cx.listener(|this, _, window, cx| this.capture.focus(window, cx)))
            ).child(div().text_xs().text_color(muted).child("Press a shortcut. Use Backspace to clear. Projects using the same action share its shortcut.")))
            .child(switch("on-create", "Run automatically on worktree creation", self.on_create, |this, on| this.on_create = on))
            .when(self.on_create, |lines| lines.child(switch("waits", "Wait for it to finish before the agent starts", self.waits, |this, on| this.waits = on)))
            .child(switch("on-settle", "Run in the thread's worktree when the thread settles", self.on_settle, |this, on| this.on_settle = on))
            .child(switch("stops", "Stop this action when the thread settles", self.stops, |this, on| this.stops = on))
            .children(self.error.map(|error| div().id("form-error").role(Role::Alert).aria_label(error).text_color(cx.theme().danger).child(error)))
            .child(
                h_flex()
                    .gap_2()
                    .when(self.held.is_some(), |line| line.child(Button::new("delete").danger().label("Delete").on_click(cx.listener(|this, _, window, cx| this.delete(window, cx)))))
                    .child(div().flex_1())
                    .child(Button::new("cancel").outline().label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(Button::new("save").primary().label(if self.held.is_some() { "Save changes" } else { "Save action" }).on_click(cx.listener(|this, _, window, cx| this.save(window, cx)))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{plain, prompt_returned};

    #[test]
    fn short_action_finishes_only_when_its_own_prompt_returns() {
        let start = "\x1b[?2004huser$  echo ok\r\n\x1b[?2004l\rok\r\n";
        assert!(!prompt_returned(start, " echo ok\r"));
        assert!(!prompt_returned(&format!("{start}\x1b[?2004hchild$ "), " echo ok\r"));
        assert!(prompt_returned(&format!("{start}\x1b[?2004huser$ "), " echo ok\r"));
    }

    #[test]
    fn output_reads_as_the_screen_shows_it() {
        for (raw, shown) in [("\x1b[1;32mok\x1b[0m\r\nnext", "ok\nnext"), ("10%\r20%\r\n", "20%\n"), ("\x1b]0;title\x07$ ls\x1b]8;;x\x1b\\y", "$ lsy"), ("ab\x08c", "ac"), ("\x1b(Btext\r", "text")] {
            assert_eq!(plain(raw), shown, "{raw:?}");
        }
    }
}
