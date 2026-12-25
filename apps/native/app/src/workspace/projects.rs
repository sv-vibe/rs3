//! Adding projects: from a name, a folder, an address or a forge, with the clones that run.
use super::{Event, GIT, THREADS, Workspace, browse::{Browse, Chosen}, call, open_form, publish::{Forge, forges}};
use crate::{
    live::{Remote, commands::new_id, iso},
    model::{Change, Link, now},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
        progress::Progress,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::workspace::paths;
use rs3_wire::{
    generated::{ProjectCloneSnapshot as Cloned, ProjectCloneSnapshotPhase as Phase, ProjectCloneStage as Stage, SourceControlRepositoryInfo as Repository},
    methods::{ProjectCloneCancel, ProjectCloneRetry, ProjectCloneStart, ProjectsCreateNew, ProjectsMutate, SourceControlLookupRepository, SubscribeProjectClones},
};
use serde_json::{Value, json};
use std::{collections::{HashMap, HashSet}, sync::Arc};

struct Followed {
    clones: Vec<Cloned>,
    /// Clones seen running here: only their end is news.
    seen: HashSet<String>,
    _follow: Task<()>,
}

pub struct Projects {
    space: Entity<Workspace>,
    environments: HashMap<SharedString, Followed>,
    hidden: HashSet<(String, i64)>,
    /// A project just added, opened once the list has it.
    awaited: Option<SharedString>,
}

impl Projects {
    pub fn new(space: Entity<Workspace>, cx: &mut Context<Self>) -> Self {
        let model = space.read(cx).model.clone();
        cx.subscribe(&model, |this, _, change, cx| {
            if matches!(change, Change::Environments | Change::Threads) {
                this.follow(cx);
                this.open_awaited(cx);
            }
        })
        .detach();
        let mut this = Self { space, environments: HashMap::new(), hidden: HashSet::new(), awaited: None };
        this.follow(cx);
        this
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let known: Vec<_> = self.space.read(cx).model.read(cx).environments.iter().map(|known| known.id.clone()).collect();
        self.environments.retain(|id, _| known.contains(id));
        for id in known {
            if self.environments.contains_key(&id) {
                continue;
            }
            let Some(remote) = self.space.read(cx).remote(&format!("{id}/"), cx) else { continue };
            let mut updates = remote.environment.subscribe::<SubscribeProjectClones>(Default::default);
            let key = id.clone();
            let follow = cx.spawn(async move |this, cx| {
                while let Some(update) = updates.next().await {
                    let Ok(clones) = update else { continue };
                    let done = this.update(cx, |this, cx| {
                        let Some(followed) = this.environments.get_mut(&key) else { return };
                        followed.seen.extend(clones.iter().filter(|clone| clone.phase == Phase::Running).map(|clone| clone.project_id.clone()));
                        if followed.clones != clones {
                            followed.clones = clones;
                            cx.notify();
                        }
                    });
                    if done.is_err() {
                        break;
                    }
                }
            });
            self.environments.insert(id, Followed { clones: vec![], seen: HashSet::new(), _follow: follow });
        }
    }

    fn open_awaited(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.awaited.clone() else { return };
        if self.space.read(cx).model.read(cx).projects.iter().any(|known| known.id == project) {
            self.awaited = None;
            self.space.update(cx, |_, cx| cx.emit(Event::New(project)));
        }
    }

    fn await_project(&mut self, project: SharedString, cx: &mut Context<Self>) {
        self.awaited = Some(project);
        self.open_awaited(cx);
    }

    /// The machines a project can be added on: connected ones this sign-in may change.
    fn machines(&self, cx: &App) -> Vec<(SharedString, Arc<Remote>)> {
        let space = self.space.read(cx);
        let model = space.model.read(cx);
        let ready = model.environments.iter().filter(|known| known.link == Link::Connected);
        ready.filter_map(|known| Some((model.name(known), space.remote(&format!("{}/", known.id), cx)?))).filter(|(_, remote)| remote.may(THREADS)).collect()
    }

    pub fn open_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let machines = self.machines(cx);
        let Some((_, remote)) = machines.first().cloned() else {
            return self.space.update(cx, |space, cx| space.fail("Not connected", "Connect to an environment first.", cx));
        };
        self.show(machines, remote, None, window, cx);
    }

    /// Clones a project's repository onto a machine that does not have it.
    pub fn open_copy(&mut self, project: &SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, project)) = self.space.read(cx).project(project, cx) else { return };
        let identity = project.repository_identity.clone().flatten();
        let has_it = |remote: &Arc<Remote>| {
            let shell = remote.shell.lock().unwrap();
            shell.shell().is_some_and(|shell| shell.projects.iter().any(|other| other.repository_identity.as_ref().and_then(Option::as_ref).map(|other| &other.canonical_key) == identity.as_ref().map(|identity| &identity.canonical_key)))
        };
        let Some(identity) = identity.clone() else {
            return self.space.update(cx, |space, cx| space.fail("This project cannot be copied", "It has no remote repository to clone.", cx));
        };
        let machines: Vec<_> = self.machines(cx).into_iter().filter(|(_, remote)| !has_it(remote)).collect();
        let Some((_, remote)) = machines.first().cloned() else {
            return self.space.update(cx, |space, cx| space.tell("Every connected machine has this project", "Add an environment to put it on another one.", cx));
        };
        self.show(machines, remote, Some(identity.locator.remote_url), window, cx);
    }

    fn show(&mut self, machines: Vec<(SharedString, Arc<Remote>)>, remote: Arc<Remote>, url: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let title = if url.is_some() { "Add to another machine" } else { "Add project" };
        let projects = cx.entity();
        let form = cx.new(|cx| Form::new(projects, machines, remote, url, window, cx));
        let start = form.read(cx).start(cx);
        // Its inputs report Enter themselves.
        open_form(title, 520., form, start, |_, _, _| {}, window, cx);
    }

    fn change<M>(&self, environment: &SharedString, input: Value, failure: &'static str, cx: &mut Context<Self>)
    where
        M: rs3_wire::Rpc + 'static,
        M::Input: serde::de::DeserializeOwned + Send,
        M::Output: Send,
        M::Error: Send + serde::Serialize,
    {
        let Some(remote) = self.space.read(cx).remote(&format!("{environment}/"), cx) else { return };
        let space = self.space.clone();
        cx.spawn(async move |_, cx| {
            if let Err(error) = call::<M>(&remote, input).await {
                space.update(cx, |space, cx| space.fail(failure, error, cx));
            }
        })
        .detach();
    }

    fn render_clone(&self, environment: &SharedString, clone: &Cloned, cx: &mut Context<Self>) -> Option<AnyElement> {
        let colors = cx.theme().colors;
        let name = clone.repository.as_ref().map(|repository| repository.name_with_owner.clone()).filter(|name| !name.is_empty()).unwrap_or_else(|| paths::clone_name(&clone.remote_url));
        let runs = clone.phase == Phase::Running;
        let title = match clone.phase {
            Phase::Running => format!("Cloning {name}"),
            Phase::Done => format!("Cloned {name}"),
            Phase::Cancelled => format!("Cancelled cloning {name}"),
            _ => format!("Failed to clone {name}"),
        };
        let stage = match clone.stage {
            Stage::Connecting => "Connecting",
            Stage::Counting => "Counting objects",
            Stage::Receiving => "Receiving objects",
            Stage::Resolving => "Resolving deltas",
            Stage::Checkout => "Checking out files",
            _ => "Working",
        };
        let detail = if runs {
            let percent = clone.percent.map(|percent| format!(" {percent}%")).unwrap_or_default();
            let slow = if clone.stalled == Some(true) { ". No progress for a while" } else { "" };
            format!("{stage}{percent}{slow}")
        } else {
            clone.error.clone().unwrap_or_else(|| clone.destination_path.clone())
        };
        let project: SharedString = format!("{environment}/{}", clone.project_id).into();
        let input = json!({ "projectId": clone.project_id });
        let hide = (format!("{environment}/{}", clone.project_id), clone.sequence);
        let act = |id: &'static str, label: &'static str| Button::new(id).outline().xsmall().label(label);
        let buttons: Vec<AnyElement> = match clone.phase {
            Phase::Running => {
                let environment = environment.clone();
                vec![act("cancel-clone", "Cancel").on_click(cx.listener(move |this, _, _, cx| this.change::<ProjectCloneCancel>(&environment, input.clone(), "Could not cancel the clone", cx))).into_any_element()]
            }
            Phase::Done => vec![act("open-clone", "Open project").on_click(cx.listener(move |this, _, _, cx| {
                this.hidden.insert(hide.clone());
                this.await_project(project.clone(), cx);
                cx.notify();
            })).into_any_element()],
            _ => {
                let (retried, removed, id) = (environment.clone(), environment.clone(), clone.project_id.clone());
                vec![
                    act("retry-clone", "Retry").on_click(cx.listener(move |this, _, _, cx| this.change::<ProjectCloneRetry>(&retried, input.clone(), "Could not retry the clone", cx))).into_any_element(),
                    act("remove-clone", "Remove project").on_click(cx.listener(move |this, _, _, cx| {
                        let input = json!({ "type": "project.delete", "commandId": new_id(), "projectId": id });
                        this.change::<ProjectsMutate>(&removed, input, "Failed to remove project", cx);
                    })).into_any_element(),
                ]
            }
        };
        let hide = (format!("{environment}/{}", clone.project_id), clone.sequence);
        let (icon, tone) = match clone.phase {
            Phase::Running => (IconName::CloudDownload, colors.muted_foreground),
            Phase::Done => (IconName::CircleCheck, colors.success),
            Phase::Cancelled => (IconName::Ban, colors.muted_foreground),
            _ => (IconName::CircleX, colors.danger),
        };
        Some(
            v_flex()
                .id(ElementId::Name(format!("clone-{environment}/{}", clone.project_id).into()))
                .role(Role::Status)
                .aria_label(format!("{title}. {detail}"))
                .w(px(340.))
                .gap_2()
                .p_3()
                .rounded(px(12.))
                .border_1()
                .border_color(colors.border)
                .bg(colors.popover)
                .shadow_lg()
                .occlude()
                .text_sm()
                .child(
                    h_flex().items_start().gap_2().child(Icon::new(icon).size_4().flex_none().text_color(tone)).child(
                        v_flex().flex_1().min_w_0().child(div().font_weight(FontWeight::MEDIUM).truncate().child(title)).child(div().text_xs().text_color(colors.muted_foreground).child(detail)),
                    ).child(Button::new("hide-clone").ghost().xsmall().icon(IconName::Close).accessibility_label("Hide").tooltip("Hide").on_click(cx.listener(move |this, _, _, cx| {
                        this.hidden.insert(if runs { (hide.0.clone(), 0) } else { hide.clone() });
                        cx.notify();
                    }))),
                )
                .when(runs, |card| card.child(Progress::new("clone-progress").value(clone.percent.unwrap_or(0) as f32).accessibility_label(format!("Cloning {name}"))))
                .child(h_flex().gap_2().children(buttons))
                .into_any_element(),
        )
    }
}

impl Render for Projects {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = |environment: &SharedString, followed: &Followed, clone: &Cloned| {
            let runs = clone.phase == Phase::Running;
            let key = format!("{environment}/{}", clone.project_id);
            let is_hidden = self.hidden.contains(&(key.clone(), clone.sequence)) || runs && self.hidden.contains(&(key, 0));
            !is_hidden && (runs || clone.phase == Phase::Failed || followed.seen.contains(&clone.project_id))
        };
        let clones: Vec<_> = self.environments.iter().flat_map(|(id, followed)| followed.clones.iter().filter(move |clone| shown(id, followed, clone)).map(move |clone| (id.clone(), clone.clone()))).collect();
        v_flex().gap_2().children(clones.iter().filter_map(|(id, clone)| self.render_clone(id, clone, cx)).collect::<Vec<_>>())
    }
}

enum Step {
    Source,
    Name(Entity<InputState>),
    Folder(Entity<Browse>, #[allow(dead_code)] Subscription),
    /// The repository to clone, by address or on a forge.
    Repository(Option<Forge>, Entity<InputState>),
    Destination { remote_url: Option<String>, found: Option<(Forge, Repository)>, folder: Entity<InputState> },
    Archived,
}

struct Form {
    projects: Entity<Projects>,
    machines: Vec<(SharedString, Arc<Remote>)>,
    remote: Arc<Remote>,
    forges: Vec<Forge>,
    step: Step,
    /// Set when the dialog only copies one repository to another machine.
    only: Option<String>,
    busy: bool,
    error: Option<String>,
}

impl Form {
    fn new(projects: Entity<Projects>, machines: Vec<(SharedString, Arc<Remote>)>, remote: Arc<Remote>, only: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self { projects, machines, remote, forges: vec![], step: Step::Source, only, busy: false, error: None };
        this.reset(window, cx);
        this
    }

    fn start(&self, cx: &App) -> Option<FocusHandle> {
        let Step::Destination { folder, .. } = &self.step else { return None };
        Some(folder.focus_handle(cx))
    }

    /// Starts over, as when another machine is chosen.
    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.step, self.error, self.busy) = (Step::Source, None, false);
        if let Some(url) = self.only.clone() {
            self.to_destination(Some(url), None, window, cx);
        }
        self.forges.clear();
        let remote = self.remote.clone();
        cx.spawn(async move |this, cx| {
            let found = forges(remote.clone()).await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                if Arc::ptr_eq(&this.remote, &remote) {
                    this.forges = found;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn input(&self, placeholder: &'static str, value: String, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(value));
        cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => this.go_on(window, cx),
            InputEvent::Change => {
                this.error = None;
                cx.notify();
            }
            _ => {}
        })
        .detach();
        input.focus_handle(cx).focus(window, cx);
        input
    }

    fn to_destination(&mut self, remote_url: Option<String>, found: Option<(Forge, Repository)>, window: &mut Window, cx: &mut Context<Self>) {
        let base = self.remote.facts.lock().unwrap().settings["addProjectBaseDirectory"].as_str().unwrap_or_default().to_owned();
        let name = match &found {
            Some((_, repository)) => paths::clone_name(&repository.name_with_owner),
            None => paths::clone_name(remote_url.as_deref().unwrap_or_default()),
        };
        let folder = self.input("~/projects/name", paths::clone_destination(&paths::initial_query(&base), &name), window, cx);
        self.step = Step::Destination { remote_url, found, folder };
        cx.notify();
    }

    fn work<T: 'static>(&mut self, work: impl Future<Output = Result<T, String>> + 'static, window: &mut Window, cx: &mut Context<Self>, then: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static) {
        (self.busy, self.error) = (true, None);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(result) => then(this, result, window, cx),
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Closes the dialog and goes to the project once it is there.
    fn finish(&mut self, project: &str, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.remote.key(project);
        self.projects.update(cx, |projects, cx| projects.await_project(key, cx));
        window.close_dialog(cx);
    }

    fn go_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || !self.is_complete(cx) {
            return;
        }
        let remote = self.remote.clone();
        match &self.step {
            Step::Source | Step::Archived => {}
            Step::Name(name) => {
                let input = json!({ "name": name.read(cx).value().trim() });
                self.work(async move { call::<ProjectsCreateNew>(&remote, input).await }, window, cx, |this, made, window, cx| {
                    if let Some(error) = made.commit_error {
                        let space = this.projects.read(cx).space.clone();
                        space.update(cx, |space, cx| space.fail("The first commit was not made", error, cx));
                    }
                    this.finish(&made.project_id, window, cx);
                });
            }
            Step::Folder(browse, _) => {
                let path = paths::dispatchable(&browse.read(cx).path, None, paths::is_drive(&browse.read(cx).path));
                let known = remote.shell.lock().unwrap().shell().and_then(|shell| shell.projects.iter().find(|project| paths::comparable(&project.workspace_root) == paths::comparable(&path)).map(|project| project.id.clone()));
                if let Some(known) = known {
                    return self.finish(&known, window, cx);
                }
                let id = new_id();
                let input = json!({ "type": "project.create", "commandId": new_id(), "projectId": id, "title": paths::title(&path), "workspaceRoot": path, "createWorkspaceRootIfMissing": true, "defaultModelSelection": null });
                self.work(async move { call::<ProjectsMutate>(&remote, input).await }, window, cx, |this, made, window, cx| this.finish(&made.id, window, cx));
            }
            Step::Repository(None, address) => {
                let address = address.read(cx).value().trim().to_owned();
                self.to_destination(Some(address), None, window, cx);
            }
            Step::Repository(Some(forge), path) => {
                let forge = forge.clone();
                let input = json!({ "provider": forge.kind, "repository": path.read(cx).value().trim() });
                self.work(async move { call::<SourceControlLookupRepository>(&remote, input).await }, window, cx, |this, found, window, cx| this.to_destination(None, Some((forge, found)), window, cx));
            }
            Step::Destination { remote_url, found, folder } => {
                let path = folder.read(cx).value().trim().to_owned();
                let id = new_id();
                let mut input = json!({ "projectId": id, "title": paths::title(&path), "createdAt": iso(now()), "destinationPath": path });
                match (found, remote_url) {
                    (Some((forge, repository)), _) => (input["provider"], input["repository"]) = (json!(forge.kind), json!(repository.name_with_owner)),
                    (None, url) => input["remoteUrl"] = json!(url),
                }
                self.work(async move { call::<ProjectCloneStart>(&remote, input).await }, window, cx, |this, made, window, cx| this.finish(&made.project_id, window, cx));
            }
        }
    }

    fn is_complete(&self, cx: &App) -> bool {
        let has_text = |input: &Entity<InputState>| !input.read(cx).value().trim().is_empty();
        match &self.step {
            Step::Source | Step::Archived => false,
            Step::Name(input) | Step::Repository(_, input) => has_text(input),
            Step::Destination { folder, .. } => has_text(folder),
            Step::Folder(browse, _) => !browse.read(cx).path.trim().is_empty(),
        }
    }

    fn archived(&self) -> Vec<(String, SharedString)> {
        let shell = self.remote.shell.lock().unwrap();
        let projects = shell.shell().map(|shell| shell.projects.iter().filter(|project| project.archived_at.as_ref().is_some_and(Option::is_some)).map(|project| (project.id.clone(), project.title.clone().into())).collect());
        projects.unwrap_or_default()
    }

    fn render_sources(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let row = |id: SharedString, icon: IconName, title: SharedString, text: SharedString, disabled: bool| {
            Button::new(id).ghost().w_full().h(px(52.)).justify_start().accessibility_label(format!("{title}. {text}")).disabled(disabled).child(
                h_flex().w_full().gap_3().child(Icon::new(icon).size_4().flex_none().text_color(colors.muted_foreground)).child(
                    v_flex().items_start().min_w_0().child(div().text_sm().child(title)).child(div().text_xs().text_color(colors.muted_foreground).child(text)),
                ),
            )
        };
        let may_clone = self.remote.may(GIT);
        let mut rows = vec![
            row("name".into(), IconName::Plus, "New project".into(), "Start a new Git repository from a name".into(), false).on_click(cx.listener(|this, _, window, cx| {
                this.step = Step::Name(this.input("My project", String::new(), window, cx));
                cx.notify();
            })),
            row("folder".into(), IconName::Folder, "Local folder".into(), "Browse a folder on disk".into(), !self.remote.may("filesystem:read")).on_click(cx.listener(|this, _, window, cx| {
                let browse = cx.new(|cx| Browse::new(this.remote.clone(), window, cx));
                cx.observe(&browse, |_, _, cx| cx.notify()).detach();
                let chosen = cx.subscribe_in(&browse, window, |this, _, _: &Chosen, window, cx| this.go_on(window, cx));
                this.step = Step::Folder(browse, chosen);
                cx.notify();
            })),
            row("address".into(), IconName::Link2, "Git URL".into(), "Clone from a remote URL".into(), !may_clone).on_click(cx.listener(|this, _, window, cx| {
                this.step = Step::Repository(None, this.input("URL", String::new(), window, cx));
                cx.notify();
            })),
        ];
        for forge in self.forges.clone() {
            let text = forge.refusal.clone().map_or_else(|| "Clone by its path, such as group/project".into(), |reason| format!("Setup Required. {reason}").into());
            let title = format!("{} repository", forge.label);
            rows.push(row(forge.kind.clone().into(), IconName::FolderGit2, title.into(), text, forge.refusal.is_some() || !may_clone).on_click(cx.listener(move |this, _, window, cx| {
                this.step = Step::Repository(Some(forge.clone()), this.input("group/project", String::new(), window, cx));
                cx.notify();
            })));
        }
        if !self.archived().is_empty() {
            rows.push(row("archived".into(), IconName::Archive, "Archived projects".into(), "Bring one back to the project list".into(), false).on_click(cx.listener(|this, _, _, cx| {
                this.step = Step::Archived;
                cx.notify();
            })));
        }
        v_flex().gap_1().children(rows).into_any_element()
    }

    fn render_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let note = |text: String| div().text_xs().text_color(colors.muted_foreground).child(text);
        let field = |label: &'static str, input: &Entity<InputState>| v_flex().gap_1().child(div().font_weight(FontWeight::MEDIUM).child(label)).child(Input::new(input).aria_label(label).disabled(self.busy));
        match &self.step {
            Step::Source => self.render_sources(cx),
            Step::Name(name) => {
                let root = self.remote.facts.lock().unwrap().settings["addProjectBaseDirectory"].as_str().map(str::to_owned);
                field("Project name", name).child(note(format!("Makes a folder with an empty Git repository{}.", root.filter(|root| !root.is_empty()).map(|root| format!(" in {root}")).unwrap_or_default()))).into_any_element()
            }
            Step::Folder(browse, _) => v_flex().gap_2().child(browse.clone()).child(note("Enter opens the marked folder. A folder that does not exist yet is made.".into())).into_any_element(),
            Step::Repository(None, address) => field("Repository URL", address).child(note("Any address that git clone accepts on that machine.".into())).into_any_element(),
            Step::Repository(Some(forge), path) => field("Repository", path).child(note(format!("The path of the repository on {}.", forge.host.clone().unwrap_or_else(|| forge.label.to_string())))).into_any_element(),
            Step::Destination { remote_url, found, folder } => {
                let source = found.as_ref().map(|(_, repository)| repository.name_with_owner.clone()).or(remote_url.clone()).unwrap_or_default();
                v_flex().gap_3().child(v_flex().gap_1().child(div().font_weight(FontWeight::MEDIUM).child("Repository")).child(div().font_family(cx.theme().mono_font_family.clone()).text_xs().child(source))).child(field("Clone into", folder)).into_any_element()
            }
            Step::Archived => {
                let rows = self.archived().into_iter().enumerate().map(|(index, (id, title))| {
                    h_flex().gap_2().child(div().flex_1().min_w_0().truncate().child(title)).child(Button::new(("unarchive", index)).outline().xsmall().label("Unarchive").on_click(cx.listener(move |this, _, window, cx| {
                        let (remote, input) = (this.remote.clone(), json!({ "type": "project.update", "commandId": new_id(), "projectId": id, "archived": false }));
                        this.work(async move { call::<ProjectsMutate>(&remote, input).await }, window, cx, |this, project, window, cx| this.finish(&project.id, window, cx));
                    })))
                });
                v_flex().gap_2().children(rows).into_any_element()
            }
        }
    }
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let several = self.machines.len() > 1;
        let current = self.machines.iter().find(|(_, remote)| Arc::ptr_eq(remote, &self.remote)).map(|(name, _)| name.clone()).unwrap_or_default();
        let machines = several.then(|| {
            let (view, machines, chosen) = (cx.entity(), self.machines.clone(), current.clone());
            h_flex().gap_2().child(div().text_color(colors.muted_foreground).child("On")).child(Button::new("on-machine").outline().small().icon(IconName::Laptop).label(current).dropdown_caret(true).dropdown_menu(move |menu, _, _| {
                machines.iter().fold(menu, |menu, (name, remote)| {
                    let (view, remote) = (view.clone(), remote.clone());
                    menu.item(PopupMenuItem::new(name.clone()).checked(*name == chosen).on_click(move |_, window, cx| view.update(cx, |this, cx| {
                        this.remote = remote.clone();
                        this.reset(window, cx);
                    })))
                })
            }))
        });
        let label = match &self.step {
            Step::Source | Step::Archived => None,
            Step::Name(_) => Some("Create"),
            Step::Folder(browse, _) => Some(if browse.read(cx).exists() { "Add" } else { "Create & Add" }),
            Step::Repository(None, _) => Some("Continue"),
            Step::Repository(Some(_), _) => Some("Lookup"),
            Step::Destination { .. } => Some("Clone"),
        };
        let has_back = self.only.is_none() && !matches!(self.step, Step::Source);
        v_flex()
            .gap_4()
            .text_sm()
            .children(machines)
            .child(self.render_body(cx))
            .children(self.error.clone().map(|error| div().id("add-error").role(Role::Alert).aria_label(error.clone()).text_color(colors.danger).child(error)))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .when(has_back, |line| line.child(Button::new("back").outline().label("Back").on_click(cx.listener(|this, _, _, cx| {
                        (this.step, this.error) = (Step::Source, None);
                        cx.notify();
                    }))))
                    .child(Button::new("cancel").outline().label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
                    .children(label.map(|label| Button::new("go-on").primary().label(label).loading(self.busy).disabled(self.busy || !self.is_complete(cx)).on_click(cx.listener(|this, _, window, cx| this.go_on(window, cx))))),
            )
    }
}
