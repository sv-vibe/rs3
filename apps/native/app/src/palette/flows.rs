//! Adding a project: from a folder, a repository, or a name.
use super::{Kind, Palette, environment_of, paths::{self, HOSTS, Host}, rows::{Group, Item}};
use crate::{keys, live::{Notice, desk::Origin}, model::Link};
use gpui_kit::{assets::IconName, *};

/// A repository on its way into a folder.
#[derive(Clone)]
pub struct Clone_ {
    pub origin: Origin,
    /// The folder of its own that it gets below the chosen one.
    pub leaf: SharedString,
    pub title: SharedString,
    pub url: SharedString,
}

/// The folders below the one typed.
#[derive(Default)]
pub struct Folders {
    pub typed: String,
    /// The environment and folder that `entries` are of, or will be.
    pub listed: Option<(SharedString, String)>,
    /// The folder's real path, and the names and paths in it.
    pub found: Option<(String, Vec<(String, String)>)>,
    pub problem: Option<SharedString>,
}

/// The button beside the field, and what Enter does.
pub struct Submit {
    pub label: &'static str,
    pub is_ready: bool,
    /// Another row is chosen, so it takes Ctrl+Enter.
    pub needs_modifier: bool,
}

/// What is about to be made, above the list.
pub struct Summary {
    pub heading: Option<&'static str>,
    pub icon: IconName,
    pub title: SharedString,
    pub text: SharedString,
}

impl Palette {
    fn connected_environments(&self, cx: &App) -> Vec<SharedString> {
        let model = self.model.read(cx);
        let mut known: Vec<_> = model.environments.iter().filter(|known| known.link == Link::Connected).collect();
        known.sort_by_key(|known| model.name(known).to_lowercase());
        known.into_iter().map(|known| known.id.clone()).collect()
    }

    /// The environments that can make a project from a name alone.
    pub(super) fn makers(&self, cx: &App) -> Vec<SharedString> {
        self.connected_environments(cx).into_iter().filter(|environment| self.configured(environment, cx).new_projects.is_some()).collect()
    }

    pub(super) fn add_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.connected_environments(cx)[..] {
            [] => {
                self.close(window, cx);
                window.defer(cx, |window, cx| keys::run("environment.add", window, cx));
            }
            [environment] => self.open_sources(environment.clone(), window, cx),
            _ => self.push(Kind::Environments, "", window, cx),
        }
    }

    fn open_sources(&mut self, environment: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.providers = None;
        let providers = self.live.read(cx).providers(&environment, cx);
        self.asking = Some(cx.spawn_in(window, async move |this, cx| {
            let found = providers.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.providers = Some(found.unwrap_or_default());
                this.show(this.chosen_value(), window, cx);
            });
        }));
        self.push(Kind::Sources(environment), "", window, cx);
    }

    /// The choices of a step that can be searched like a menu.
    pub(super) fn menu_groups(&self, cx: &App) -> Option<Vec<Group>> {
        match self.kind()? {
            Kind::Environments => {
                let items = self.connected_environments(cx).into_iter().map(|environment| self.environment_row(environment, "add-project", |this, environment, window, cx| this.open_sources(environment, window, cx), cx));
                Some(vec![Group::new("environments", "Environments", items.collect())])
            }
            Kind::Sources(environment) => Some(vec![Group::new("sources", "Sources", self.sources(environment, cx))]),
            _ => Some(vec![]),
        }
    }

    fn environment_row(&self, environment: SharedString, prefix: &str, choose: impl Fn(&mut Self, SharedString, &mut Window, &mut Context<Self>) + 'static, cx: &App) -> Item {
        let model = self.model.read(cx);
        let known = model.environments.iter().find(|known| known.id == environment);
        let (title, address) = known.map(|known| (known.label.clone(), known.address.clone())).unwrap_or_default();
        Item::step(format!("{prefix}:{environment}"), title, IconName::Laptop, &[&address], move |this, window, cx| choose(this, environment.clone(), window, cx)).described(address, false)
    }

    fn sources(&self, environment: &SharedString, cx: &App) -> Vec<Item> {
        let configured = self.configured(environment, cx);
        let mut items = Vec::new();
        if configured.new_projects.is_some() {
            let environment = environment.clone();
            items.push(Item::step("source:new", "New project", IconName::FolderGit2, &["create", "empty", "repository", "git init"], move |this, window, cx| this.push(Kind::NewProject { environment: environment.clone() }, "", window, cx)).described("Start a new Git repository from a name", true));
        }
        let place = environment.clone();
        items.push(Item::step("source:folder", "Local folder", IconName::FolderPlus, &["directory", "browse"], move |this, window, cx| this.open_folder(place.clone(), None, window, cx)).described("Browse a folder on disk", true));
        let words = ["clone", "remote", "repository", "repo", "git"];
        let place = environment.clone();
        items.push(Item::step("source:url", "Git URL", IconName::Link, &words, move |this, window, cx| this.push(Kind::Repository { environment: place.clone(), host: None }, "", window, cx)).described("Clone from a remote URL", true));
        let offered = self.live.read(cx).setting(environment, "offeredSourceControlProviders");
        for host in HOSTS.iter().filter(|host| offered[&host.kind].as_bool().unwrap_or(host.is_default)) {
            let title = format!("{} repository", host.label);
            let problem = match self.providers.as_ref().map(|known| known.iter().find(|provider| provider.kind == host.kind)) {
                None => Some("Checking…".into()),
                Some(None) => Some("Provider status unavailable. Open Source Control settings and rescan.".into()),
                Some(Some(provider)) => provider.problem.clone(),
            };
            let place = environment.clone();
            let item = Item::step(format!("source:{}", host.kind), title, IconName::FolderGit2, &words, move |this, window, cx| this.push(Kind::Repository { environment: place.clone(), host: Some(host) }, "", window, cx));
            items.push(match problem {
                None => item.described(format!("Clone {} {}", host.label, host.hint), true),
                Some(problem) => Item { is_disabled: true, ..item.described(if self.providers.is_some() { format!("Setup required. {problem}") } else { problem }, true) },
            });
        }
        items
    }

    fn open_folder(&mut self, environment: SharedString, clone: Option<Clone_>, window: &mut Window, cx: &mut Context<Self>) {
        let start = self.first_folder(&environment, cx);
        let typed = clone.as_ref().map_or(start.clone(), |clone| paths::clone_folder(&start, &clone.leaf));
        self.push(Kind::Folder { environment, clone }, &typed, window, cx);
    }

    fn first_folder(&self, environment: &str, cx: &App) -> String {
        paths::start(self.live.read(cx).setting(environment, "addProjectBaseDirectory").as_str().unwrap_or(""))
    }

    /// The environment and clone of the folder being typed, if it is one.
    pub(super) fn folder_view(&self, typed: &str, cx: &App) -> Option<(SharedString, Option<Clone_>)> {
        let (environment, clone) = match self.kind() {
            Some(Kind::Folder { environment, clone }) => (environment.clone(), clone.clone()),
            // Typing a path right away adds a project, too.
            None => (self.connected_environments(cx).into_iter().next()?, None),
            _ => return None,
        };
        paths::is_path(typed, self.configured(&environment, cx).is_windows).then_some((environment, clone))
    }

    /// The open project's folder, where `./` starts.
    fn current_folder(&self, environment: &str, cx: &App) -> Option<String> {
        let live = self.live.read(cx);
        let open = self.shell.read_with(cx, |shell, _| shell.thread.clone()).ok()?;
        let project = live.project_of(&open).filter(|_| environment_of(&open) == environment)?;
        live.folder_of(&project)
    }

    /// Asks for the folders below the one typed, unless they are known.
    pub(super) fn list_folders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.folders.typed.clone();
        let Some((environment, _)) = self.folder_view(&typed, cx) else { return };
        let (folder, _) = paths::browsed(&typed, self.configured(&environment, cx).is_windows);
        let cwd = self.current_folder(&environment, cx);
        let wanted = (environment.clone(), folder.clone());
        if self.folders.listed.as_ref() == Some(&wanted) || paths::is_relative(&typed) && cwd.is_none() {
            return;
        }
        (self.folders.listed, self.folders.problem) = (Some(wanted.clone()), None);
        let found = self.live.read(cx).browse(&environment, &folder, cwd.as_deref(), cx);
        self.asking = Some(cx.spawn_in(window, async move |this, cx| {
            let found = found.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.folders.listed.as_ref() != Some(&wanted) {
                    return;
                }
                // A folder that is not there yet can still be made.
                this.folders.found = found.ok();
                this.show(this.chosen_value(), window, cx);
            });
        }));
        self.folders.found = None;
    }

    fn matching(&self, typed: &str, clone: &Option<Clone_>, windows: bool) -> (Vec<(String, String)>, Option<(String, String)>) {
        let Some((_, entries)) = &self.folders.found else { return (vec![], None) };
        let (_, name) = paths::browsed(typed, windows);
        let (found, exact) = match clone {
            Some(clone) => paths::matching_destination(entries, &name, &clone.leaf, windows),
            None => paths::matching(entries, &name),
        };
        (found.into_iter().cloned().collect(), exact.cloned())
    }

    /// The rows of a step that lists something of its own.
    pub(super) fn flow_groups(&self, typed: &str, cx: &App) -> Option<Vec<Group>> {
        if let Some((environment, clone)) = self.folder_view(typed, cx) {
            let windows = self.configured(&environment, cx).is_windows;
            let mut items = Vec::new();
            let (at, _) = paths::browsed(typed, windows);
            if let Some(parent) = paths::parent(&at) {
                let up = clone.as_ref().map_or(parent.clone(), |clone| paths::clone_folder(&parent, &clone.leaf));
                items.push(Item::step("browse:up", "..", IconName::CornerLeftUp, &[], move |this, window, cx| this.write(&up, window, cx)));
            }
            items.extend(self.matching(typed, &clone, windows).0.into_iter().map(|(name, path)| {
                let next = match &clone {
                    Some(clone) => paths::destination_in(&at, &name, &clone.leaf, windows),
                    None => paths::below(&at, &name),
                };
                Item::step(format!("browse:{path}"), name, IconName::Folder, &[], move |this, window, cx| this.write(&next, window, cx))
            }));
            let heading = if clone.is_some() { "Select where to clone" } else { "Directories" };
            return Some(if items.is_empty() { vec![] } else { vec![Group::new("directories", heading, items)] });
        }
        match self.kind()? {
            Kind::Repository { .. } => Some(vec![]),
            Kind::NewProject { environment } => {
                let makers = self.makers(cx);
                let mut groups = Vec::new();
                if makers.len() > 1 {
                    let items = makers.into_iter().map(|maker| {
                        let is_current = maker == *environment;
                        Item { is_current, ..self.environment_row(maker, "new-project", |this, environment, window, cx| {
                            if let Some(view) = this.views.last_mut() {
                                view.kind = Kind::NewProject { environment };
                            }
                            this.show(None, window, cx);
                        }, cx) }
                    });
                    groups.push(Group::new("new-project-machines", "Environments", items.collect()));
                }
                let environment = environment.clone();
                let existing = Item::step("new-project:existing", "Add existing project", IconName::FolderPlus, &[], move |this, window, cx| {
                    let came_from_sources = matches!(this.views.iter().rev().nth(1).map(|view| &view.kind), Some(Kind::Sources(held)) if *held == environment);
                    this.pop(window, cx);
                    if !came_from_sources {
                        this.open_sources(environment.clone(), window, cx);
                    }
                });
                groups.push(Group::new("new-project-existing", "", vec![existing.described("Open a folder or clone a repository", true)]));
                Some(groups)
            }
            _ => None,
        }
    }

    /// Whether Enter runs the first row before any was chosen.
    pub(super) fn chooses_first(&self, typed: &str, cx: &App) -> bool {
        self.folder_view(typed, cx).is_none() && !matches!(self.kind(), Some(Kind::Repository { .. } | Kind::NewProject { .. } | Kind::Folder { clone: Some(_), .. }))
    }

    pub(super) fn placeholder(&self) -> SharedString {
        match self.kind() {
            None => "Search commands, projects, and threads...".into(),
            Some(Kind::Folder { .. }) => "Enter path (e.g. ~/projects/my-app)".into(),
            Some(Kind::Repository { host: None, .. }) => "Enter Git clone URL".into(),
            Some(Kind::Repository { host: Some(host), .. }) => format!("Enter {} repository ({})", host.label, host.hint).into(),
            Some(Kind::NewProject { .. }) => "Project name".into(),
            Some(_) => "Search...".into(),
        }
    }

    pub(super) fn empty_text(&self, typed: &str, cx: &App) -> SharedString {
        let relative = || paths::is_relative(typed.trim());
        match self.kind() {
            Some(Kind::Repository { host: None, .. }) => "Enter a Git clone URL and press Enter to continue.".into(),
            Some(Kind::Repository { .. }) => "Enter a repository path and press Enter to look it up.".into(),
            Some(Kind::Folder { clone: Some(_), .. }) => "Choose a destination path and press Enter to clone.".into(),
            _ if self.folder_view(typed, cx).is_some_and(|(environment, _)| relative() && self.current_folder(&environment, cx).is_none()) => "Relative paths require an active project.".into(),
            _ if self.folder_view(typed, cx).is_some() && self.folders.found.is_none() && self.asking.as_ref().is_some_and(|asking| !asking.is_ready()) => "Loading folders...".into(),
            _ if self.folder_view(typed, cx).is_some() => "Press Enter to create this folder and add it as a project.".into(),
            _ if self.searching.is_some() => "Searching thread messages…".into(),
            _ if self.search_failed => "Couldn't search thread messages.".into(),
            _ if typed.starts_with('>') => "No matching actions.".into(),
            _ => "No matching commands, projects, or threads.".into(),
        }
    }

    pub(super) fn submit_button(&self, typed: &str, cx: &App) -> Option<Submit> {
        let is_working = self.is_working;
        let is_written = !typed.trim().is_empty();
        if let Some((environment, clone)) = self.folder_view(typed, cx) {
            let exists = if paths::ends_in_separator(typed) { self.folders.found.is_some() } else { self.matching(typed, &clone, self.configured(&environment, cx).is_windows).1.is_some() };
            let is_loading = self.folders.found.is_none() && self.asking.as_ref().is_some_and(|asking| !asking.is_ready());
            let creates = !exists && !is_loading && self.chosen.is_none();
            let label = match (&clone, creates) {
                (Some(_), _) if is_working => "Cloning",
                (Some(_), true) => "Create & Clone",
                (Some(_), false) => "Clone",
                (None, true) => "Create & Add",
                (None, false) => "Add",
            };
            let is_ready = !is_working && self.connected(&environment, cx) && !(paths::is_relative(typed.trim()) && self.current_folder(&environment, cx).is_none());
            return Some(Submit { label, is_ready, needs_modifier: self.chosen.is_some() });
        }
        match self.kind()? {
            Kind::Repository { environment, host } => {
                let label = if is_working { "Working" } else if host.is_some() { "Lookup" } else { "Continue" };
                Some(Submit { label, is_ready: is_written && !is_working && self.connected(environment, cx), needs_modifier: false })
            }
            Kind::NewProject { environment } => Some(Submit { label: if is_working { "Creating" } else { "Create" }, is_ready: is_written && !is_working && self.connected(environment, cx), needs_modifier: self.chosen.is_some() }),
            _ => None,
        }
    }

    pub(super) fn summary(&self, typed: &str, cx: &App) -> Option<Summary> {
        match self.kind()? {
            Kind::Folder { clone: Some(clone), .. } => Some(Summary { heading: Some("Repository"), icon: IconName::FolderGit2, title: clone.title.clone(), text: clone.url.clone() }),
            Kind::NewProject { environment } => {
                let root = self.configured(environment, cx).new_projects?;
                let name = typed.trim();
                let place = if self.makers(cx).len() > 1 { self.model.read(cx).environments.iter().find(|known| known.id == *environment).map(|known| format!(" on {}", known.label)).unwrap_or_default() } else { String::new() };
                let (title, text) = match name {
                    "" => ("New project".into(), format!("Goes in {root}{place}")),
                    name => (name.to_owned(), format!("Creates {}{place}", paths::clone_folder(&root, &paths::slug(name)))),
                };
                Some(Summary { heading: None, icon: IconName::FolderGit2, title: title.into(), text: text.into() })
            }
            _ => None,
        }
    }

    /// Does what the button beside the field says. False where there is none.
    pub(super) fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let typed = self.text(cx);
        let Some(submit) = self.submit_button(&typed, cx) else { return false };
        if !submit.is_ready {
            return true;
        }
        if let Some((environment, clone)) = self.folder_view(&typed, cx) {
            self.submit_folder(&typed, environment, clone, window, cx);
            return true;
        }
        match self.kind().cloned() {
            Some(Kind::Repository { environment, host }) => self.submit_repository(typed.trim(), environment, host, window, cx),
            Some(Kind::NewProject { environment }) => self.submit_name(typed.trim(), environment, window, cx),
            _ => {}
        }
        true
    }

    fn fail(&self, title: &'static str, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        let notice = Notice { title: title.into(), text: text.into(), is_error: true, copy: None, open: None };
        self.live.update(cx, |live, cx| live.tell(notice, cx));
    }

    /// Waits for an answer while the palette stays on this step.
    fn wait<T: 'static>(&mut self, answer: Task<Result<T, String>>, what: &'static str, then: impl FnOnce(&mut Self, T, bool, &mut Window, &mut Context<Self>) + 'static, window: &mut Window, cx: &mut Context<Self>) {
        let (session, views) = (self.session, self.views.len());
        // The server goes on whether or not the palette is still open.
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let is_here = this.is_open && this.session == session && this.views.len() == views;
                if is_here {
                    this.is_working = false;
                }
                match answer {
                    Ok(answer) => then(this, answer, is_here, window, cx),
                    Err(error) => this.fail(what, error, cx),
                }
                cx.notify();
            });
        })
        .detach();
        self.is_working = true;
        cx.notify();
    }

    fn submit_folder(&mut self, typed: &str, environment: SharedString, clone: Option<Clone_>, window: &mut Window, cx: &mut Context<Self>) {
        let windows = self.configured(&environment, cx).is_windows;
        let what = if clone.is_some() { "Clone failed" } else { "Failed to add project" };
        if paths::is_windows_path(typed.trim()) && !windows {
            return self.fail(what, "Windows-style paths are only supported on Windows.", cx);
        }
        let real = match &self.folders.found {
            Some((folder, _)) if paths::ends_in_separator(typed) => Some(folder.clone()),
            _ => self.matching(typed, &clone, windows).1.map(|(_, path)| path),
        };
        let folder = paths::resolve(&real.unwrap_or_else(|| typed.trim().to_owned()), self.current_folder(&environment, cx).as_deref(), windows);
        if folder.is_empty() {
            return;
        }
        let title = paths::title(&folder);
        let live = self.live.read(cx);
        if let Some(clone) = clone {
            let started = live.clone_project(&environment, clone.origin, &folder, &title, cx);
            return self.wait(started, what, move |this, project, is_here, window, cx| this.finish(format!("{environment}/{project}").into(), is_here, window, cx), window, cx);
        }
        let known = self.model.read(cx).projects.iter().find(|project| environment_of(&project.id) == environment && live.folder_of(&project.id).is_some_and(|held| paths::same_folder(&held, &folder)));
        if let Some(project) = known.map(|project| project.id.clone()) {
            let shell = self.shell.clone();
            self.close(window, cx);
            return window.defer(cx, move |window, cx| drop(shell.update(cx, |shell, cx| shell.open_project(&project, window, cx))));
        }
        let made = live.add_project(&environment, &folder, &title, cx);
        self.wait(made, what, move |this, project, is_here, window, cx| this.finish(format!("{environment}/{project}").into(), is_here, window, cx), window, cx);
    }

    fn submit_repository(&mut self, typed: &str, environment: SharedString, host: Option<&'static Host>, window: &mut Window, cx: &mut Context<Self>) {
        let uses_tree = self.live.read(cx).setting(&environment, "ghqCloneLayout") == true;
        let start = self.first_folder(&environment, cx);
        let open = move |this: &mut Self, origin: Origin, title: String, url: String, name: String, window: &mut Window, cx: &mut Context<Self>| {
            let path = paths::clone_tree(&url).filter(|_| uses_tree).unwrap_or(name);
            let leaf = path.rsplit('/').next().unwrap_or("").to_owned();
            let clone = Clone_ { origin, leaf: leaf.into(), title: title.into(), url: url.into() };
            this.push(Kind::Folder { environment: environment.clone(), clone: Some(clone) }, &paths::clone_folder(&start, &path), window, cx);
        };
        let typed = typed.to_owned();
        let Some(host) = host else {
            let url = paths::clone_url(&typed);
            let name = paths::clone_name(&url);
            return open(self, Origin::Url(url.clone()), typed, url, name, window, cx);
        };
        let Some(Kind::Repository { environment, .. }) = self.kind() else { return };
        let found = self.live.read(cx).look_up(environment, &host.kind, &typed, cx);
        let then = move |this: &mut Self, found: crate::live::desk::Repository, is_here: bool, window: &mut Window, cx: &mut Context<Self>| {
            if is_here && this.text(cx).trim() == typed {
                let url = if host.clones_over_https { found.url } else { found.ssh_url };
                let name = paths::clone_name(&found.name);
                open(this, Origin::Provider { provider: host.kind.clone(), repository: typed }, found.name, url, name, window, cx);
            }
        };
        self.wait(found, "Repository lookup failed", then, window, cx);
    }

    fn submit_name(&mut self, name: &str, environment: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let made = self.live.read(cx).new_project(&environment, name, cx);
        let name = name.to_owned();
        let then = move |this: &mut Self, (project, folder, problem): (String, String, Option<String>), is_here: bool, window: &mut Window, cx: &mut Context<Self>| {
            let notice = match problem {
                None => Notice { title: format!("Created {name}").into(), text: folder.into(), is_error: false, copy: None, open: None },
                Some(problem) => Notice { title: format!("Created {name} without a first commit").into(), text: format!("{problem} The project is in {folder}.").into(), is_error: false, copy: None, open: None },
            };
            this.live.update(cx, |live, cx| live.tell(notice, cx));
            this.finish(format!("{environment}/{project}").into(), is_here, window, cx);
        };
        self.wait(made, "Could not create the project", then, window, cx);
    }

    /// The project is on its way: its first thread opens once it is listed, unless the user went on
    /// to something else.
    fn finish(&mut self, project: SharedString, is_here: bool, window: &mut Window, cx: &mut Context<Self>) {
        if is_here {
            self.close(window, cx);
            self.start_once_listed(project, window, cx);
        }
    }

    /// Tab writes a folder's name out.
    pub(super) fn complete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.text(cx);
        let Some((environment, clone)) = self.folder_view(&typed, cx) else { return };
        if let Some(item) = self.chosen_item() {
            return self.run(&item, window, cx);
        }
        let windows = self.configured(&environment, cx).is_windows;
        let (at, name) = paths::browsed(&typed, windows);
        let (found, _) = self.matching(&typed, &clone, windows);
        match paths::complete(&found.iter().collect::<Vec<_>>(), &name) {
            Some((name, true)) => {
                let next = clone.as_ref().map_or_else(|| paths::below(&at, &name), |clone| paths::destination_in(&at, &name, &clone.leaf, windows));
                self.write(&next, window, cx);
            }
            Some((name, false)) if clone.is_none() => self.write(&format!("{at}{name}"), window, cx),
            _ => {}
        }
    }
}
