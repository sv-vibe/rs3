use super::*;
use rs3_core::{composer::requests::{self, linked, requests}, forge::link::Repository};
use rs3_wire::{generated::{ServerProviderSkill, ServerProviderSlashCommand}, methods::{PullRequestsList, PullRequestsDetail, ServerRefreshProviders, ProjectsReadFile}};

const FRESH: Duration = Duration::from_secs(300);

#[derive(Default)]
pub(super) struct Catalog {
    pub driver: String,
    pub skills: Vec<ServerProviderSkill>,
    pub commands: Vec<ServerProviderSlashCommand>,
    cwd: String,
    instance: String,
    pub refresh: Option<Task<()>>,
    /// Until when it is good enough.
    fresh_until: Option<Instant>,
}

impl Composer {
    pub(super) fn mentions(&mut self, menu: &mut Menu, query: &str, cx: &mut Context<Self>) {
        let model = self.model.clone();
        let model = model.read(cx);
        let live = self.live().clone();
        let live = live.read(cx);
        let (env, _) = split(&self.thread);
        if !query.is_empty() && let Some(remote) = live.remote(&self.thread) {
            let mut found = {
                let held = remote.shell.lock().unwrap();
                held.shell().into_iter().flat_map(|shell| &shell.threads).filter_map(|t| thread_subject(t,split(&self.thread).1)).collect::<Vec<_>>()
            };
            menu.rows = thread_rows(&found, env, query);
            let (typed, key, server) = (query.to_owned(), self.thread.clone(), self.live().clone());
            self.suggestions.lookup = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(180)).await;
                let (env, current) = split(&key);
                let query = typed;
                let input = json!({"query":query,"titlesOnly":true});
                let result = cx.update(|cx| ask::<rs3_wire::methods::OrchestrationSearchThreads>(&server,env,input,cx)).await;
                let Some(extra) = result.ok().and_then(|r| r.threads) else { return };
                let known: HashSet<_> = found.iter().map(|(t,_)| t.id.clone()).collect();
                let before = found.len();
                found.extend(extra.iter().filter(|t| !known.contains(&t.id)).filter_map(|t| thread_subject(t,current)));
                if found.len() == before { return; }
                let rows = thread_rows(&found, env, &query);
                let _ = this.update(cx, |this,cx| {
                    let Some(menu) = &mut this.menu else { return };
                    let old = menu.rows.iter().take_while(|r| matches!(r.action,Action::Record(_))).count();
                    let selected = menu.rows.get(menu.chosen).map(|r| r.label.clone());
                    menu.rows.splice(..old,rows);
                    menu.chosen = menu.rows.iter().position(|r| Some(&r.label) == selected.as_ref()).unwrap_or_default();
                    menu.scroll.scroll_to_item(menu.chosen, ScrollStrategy::Nearest);
                    cx.notify();
                });
            }));
            let choices = &self.pickers.read(cx).choices;
            {
                let facts = remote.facts.lock().unwrap();
                let mut models = vec![];
                let mut ids = vec![];
                for instance in &choices.instances {
                    let Some(provider) = facts.providers.iter().find(|p| p.instance_id == instance.id.as_ref() && p.enabled && p.installed) else { continue };
                    for m in &instance.models {
                        models.push((m, provider.driver.as_str(), instance.name.as_ref()));
                        ids.push(&instance.id);
                    }
                }
                for index in logic::models(&models, query) {
                    let (m, _, provider) = models[index];
                    menu.rows.push(Row::new(m.short_name.clone().unwrap_or_else(|| m.name.clone()), m.sub_provider.clone().unwrap_or_else(|| provider.to_owned()), IconName::Bot, Action::Insert(format!("model:{}/{}",ids[index],m.slug))));
                }
            }
            let scratch = live.configured(env).and_then(|c| c.scratch);
            let held = remote.shell.lock().unwrap();
            if let Some(shell) = held.shell() {
                let projects: Vec<_> = shell.projects.iter().filter(|p| p.archived_at.as_ref().is_none_or(Option::is_none) && Some(&p.workspace_root) != scratch.as_ref()).map(|p| (p.title.as_str(), p.workspace_root.as_str())).collect();
                for index in logic::projects(&projects, query) {
                    let (title, root) = projects[index];
                    menu.rows.push(Row::new(title.to_owned(), root.to_owned(), IconName::Folder, Action::Insert(file_link(root))));
                }
            }
        }
        let query = query.to_lowercase();
        if model.files_of == self.thread {
            for file in model.files.iter().filter(|f| f.to_lowercase().contains(&query)).take(MENU_ROWS) {
                let (folder, name) = file.rsplit_once('/').unwrap_or(("", file));
                menu.rows.push(Row::new(name.to_owned(), folder.to_owned(), IconName::File, Action::Insert(file_link(file))));
            }
        }
        menu.waiting_for_files = model.files_of == self.thread && model.loading_files;
        menu.empty = if menu.waiting_for_files { "Searching workspace files..." } else { "No matching files or folders." }.into();
    }

    pub(super) fn catalog(&mut self, cx: &mut Context<Self>) -> &Catalog {
        let live = self.live().clone();
        let env = split(&self.thread).0.to_owned();
        let cwd = live.read(cx).work_folder(&self.thread).unwrap_or_default();
        let instance = self.pickers.read(cx).choices.selection.instance.to_string();
        let catalog = &mut self.suggestions.catalog;
        if catalog.cwd != cwd || catalog.instance != instance {
            *catalog = Catalog { cwd: cwd.clone(), instance: instance.clone(), ..Default::default() };
        }
        if catalog.refresh.is_some() || catalog.fresh_until.is_some_and(|until| Instant::now() < until) { return catalog; }
        let Some(remote) = live.read(cx).remote(&self.thread) else { return catalog };
        {
            let facts = remote.facts.lock().unwrap();
            let Some(provider) = facts.providers.iter().find(|p| p.instance_id == instance) else { return catalog };
            catalog.driver = provider.driver.clone();
            catalog.skills = provider.skills.clone().unwrap_or_default();
            catalog.commands = provider.slash_commands.clone().unwrap_or_default();
            if let Some(snapshot) = provider.workspace_snapshots.iter().flatten().find(|s| s.cwd == cwd) {
                catalog.skills = snapshot.skills.clone();
                catalog.commands = snapshot.slash_commands.clone();
                if snapshot.slash_commands_pending != Some(true) && snapshot.fallback_cwd.is_none() && rs3_core::forge::list::time(&snapshot.checked_at).is_some_and(|t| crate::model::now() - t < 300_000) {
                    catalog.fresh_until = Some(Instant::now() + FRESH);
                    return catalog;
                }
            }
        }
        if cwd.is_empty() || !remote.may("orchestration:read") {
            catalog.fresh_until = Some(Instant::now() + FRESH);
            return catalog;
        }
        catalog.refresh = Some(cx.spawn(async move |this, cx| {
            for attempt in 0..3 {
                if attempt != 0 { cx.background_executor().timer(Duration::from_secs(10)).await; }
                let answer = cx.update(|cx| ask::<ServerRefreshProviders>(&live, &env, json!({"instanceId":instance,"cwd":cwd}), cx));
                let snapshot = answer.await.ok().and_then(|reply| reply.providers.0.into_iter().find(|p| p.instance_id == instance)?.workspace_snapshots?.into_iter().find(|s| s.cwd == cwd));
                let done = attempt == 2 || snapshot.as_ref().is_some_and(|s| s.slash_commands_pending != Some(true) && s.fallback_cwd.is_none());
                let _ = this.update(cx, |this, cx| {
                    let catalog = &mut this.suggestions.catalog;
                    let found = snapshot.is_some();
                    if let Some(s) = snapshot {
                        catalog.skills = s.skills.clone();
                        catalog.commands = s.slash_commands.clone();
                        remote.configured(|facts| facts.keep_catalog(&instance, s));
                    }
                    if done {
                        catalog.fresh_until = Some(Instant::now() + if found { FRESH } else { Duration::from_secs(30) });
                        catalog.refresh = None;
                    }
                    if this.menu.as_ref().is_some_and(|m| matches!(m.kind, Kind::Slash | Kind::Skill)) { this.update_menu(cx); }
                });
                if done { return; }
            }
        }));
        catalog
    }

    pub(super) fn expand(&mut self, path: String, at: Pos, window: &mut Window, cx: &mut Context<Self>) {
        let thread = self.thread.clone();
        let answer = ask::<ProjectsReadFile>(self.live(), split(&thread).0, json!({"cwd":self.suggestions.catalog.cwd,"relativePath":path}), cx);
        let draft = &self.input.read(cx).draft;
        let (revision, selection) = (draft.revision, draft.selection);
        self.suggestions.lookup = Some(cx.spawn_in(window, async move |this, cx| {
            let file = answer.await.ok().filter(|f| !f.truncated && f.exists != Some(false));
            let _ = this.update_in(cx, |this, window, cx| {
                let draft = &this.input.read(cx).draft;
                if this.thread != thread || draft.revision != revision || draft.selection != selection { return; }
                let text = file.as_ref().map(|f| logic::instructions(&f.contents)).unwrap_or_default();
                if text.is_empty() { return cx.emit(Request::Refused("Couldn't insert skill instructions. Choose a complete, readable local skill file.".into())); }
                this.replace(at, &format!("{text}\n"), window, cx);
            });
        }));
    }

    pub(super) fn merge_requests(&mut self, menu: &mut Menu, query: String, cx: &mut Context<Self>) {
        menu.empty = "Merge requests are not available for this project.".into();
        let live = self.live().clone();
        let Some(remote) = live.read(cx).remote(&self.thread) else { return };
        let Some(project) = live.read(cx).project_of(&self.thread) else { return };
        let (env, project) = (remote.id.clone(), split(&project).1.to_owned());
        let (repo, links) = {
            let state = remote.shell.lock().unwrap();
            let Some(shell) = state.shell() else { return };
            let identity = shell.projects.iter().find(|p| p.id == project).and_then(|p| p.repository_identity.as_ref()?.as_ref());
            let Some(repo) = identity.and_then(|id| Repository::from_identity(project.clone(), id)) else { return };
            let thread = shell.threads.iter().find(|t| t.id == split(&self.thread).1);
            (repo, linked(thread.and_then(|t| t.pull_requests.as_deref()).unwrap_or_default()))
        };
        menu.empty = "Finding merge request...".into();
        menu.rows = request_rows(requests(&project, &repo.path, &query, &links, None, None), &repo.path);
        self.suggestions.lookup = Some(cx.spawn(async move |this, cx| {
            if !query.is_empty() { cx.background_executor().timer(Duration::from_millis(180)).await; }
            let mut input = json!({"projectId":project,"state":"all","limit":99});
            if !query.bytes().all(|c| c.is_ascii_digit()) { input["query"] = json!(query); }
            let answer = cx.update(|cx| ask::<PullRequestsList>(&live,&env,input,cx));
            let list = answer.await.ok();
            let mut exact = None;
            if let Ok(number @ 1..=9_007_199_254_740_991) = query.parse::<i64>()
                && !list.iter().flat_map(|l| &l.entries).any(|e| e.number == number && e.project_id == project && e.repository.eq_ignore_ascii_case(&repo.path)) {
                let input = json!({"projectId":project,"repository":repo.path,"number":number});
                exact = cx.update(|cx| ask::<PullRequestsDetail>(&live,&env,input,cx)).await.ok();
            }
            let items = requests(&project,&repo.path,&query,&links,list.as_ref(),exact);
            let _ = this.update(cx, |this,cx| {
                let Some(menu) = &mut this.menu else { return };
                menu.rows = request_rows(items, &repo.path);
                menu.chosen = menu.chosen.min(menu.rows.len().saturating_sub(1));
                menu.empty = if list.is_none_or(|l| l.errors.iter().any(|e| e.project_id == project)) { "Merge requests could not be read for this project.".into() }
                    else if query.is_empty() { "No merge requests found in this repository.".into() }
                    else { format!("No merge request matches {query}.").into() };
                cx.notify();
            });
        }));
    }
}

fn request_rows(items: Vec<requests::Request>, repo: &str) -> Vec<Row> {
    items.into_iter().map(|r| {
        let detail = if r.repository.eq_ignore_ascii_case(repo) { r.title.clone() } else { format!("{} · {}",r.repository,r.title) };
        Row::new(format!("#{}",r.number), detail, IconName::GitPullRequest, Action::Record(r.record()))
    }).collect()
}


type Candidate = (rs3_core::search::Subject, bool);

fn thread_subject(t: &rs3_wire::generated::OrchestrationV2ThreadShell, current: &str) -> Option<Candidate> {
    use crate::live::desk::{is_listed, subject};
    let own = t.lineage.side_chat == Some(true) && t.lineage.parent_thread_id.as_deref() == Some(current) && t.latest_user_message_at.is_some()
        && t.archived_at.is_none() && t.deleted_at.is_none() && t.delegated_from.is_none() && !matches!(t.handoff, Some(rs3_wire::generated::OrchestrationV2ThreadHandoff::Departed(_)));
    (t.id != current && (own || is_listed(t))).then(|| (subject(t, None, None), own))
}

fn thread_rows(found: &[Candidate], env: &str, query: &str) -> Vec<Row> {
    let subjects = found.iter().map(|(t,_)| t).collect::<Vec<_>>();
    logic::threads(&subjects, query, crate::model::now() as f64).into_iter().map(|index| {
        let (t, side) = &found[index];
        let record = json!({"version":1,"kind":"thread","environmentId":env,"threadId":t.id,"title":t.title});
        Row::new(t.title.clone(), if *side { "Side chat" } else { "Thread" }, IconName::MessagesSquare, Action::Record(record))
    }).collect()
}
