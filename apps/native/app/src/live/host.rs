//! The environments this app starts or tunnels to, as [`rs3_core::host::Desk`] reports them.
use super::*;
use crate::links;
use rs3_core::{
    host::{Desk, News, Progress, Status, electron::Electron, forward::{Forward, ForwardError}, ssh::SshTarget},
    net::{SignIn, State},
    store::Via,
};
use std::cell::RefCell;

impl Live {
    /// Starts looking after them. Returns the saved environments it will not start.
    pub(super) fn start_desk(&mut self, store: &Arc<Store>, known: &[SavedEnvironment], cx: &mut Context<Self>) -> Vec<String> {
        let (news, mut incoming) = mpsc::unbounded_channel();
        let desk = match Desk::new(self.net.clone(), store.clone(), device_name(), news) {
            Ok(desk) => Arc::new(desk),
            Err(error) => {
                self.notify(Notice::error("The local server cannot start", error.to_string()), cx);
                return vec![];
            }
        };
        self.desk = Some(desk.clone());
        cx.spawn(async move |this, cx| {
            while let Some(news) = incoming.recv().await {
                if this.update(cx, |this, cx| this.hear_desk(news, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let mut forwards = desk.forwards.list();
        cx.spawn(async move |this, cx| {
            while forwards.changed().await.is_ok() {
                let now = forwards.borrow_and_update().clone();
                if this.update(cx, |this, cx| {
                    this.forwards = now;
                    cx.notify();
                }).is_err() {
                    break;
                }
            }
        })
        .detach();
        let runs = desk.has_server() && desk.settings().local_environment;
        self.runtime.spawn_blocking(move || desk.start());
        known.iter().filter(|known| known.via == Some(Via::Local) && !runs).map(|known| known.id.clone()).collect()
    }

    /// Whether a saved environment has no usable address yet.
    pub(super) fn servers_wait_for(&self, saved: &SavedEnvironment) -> bool {
        self.desk.is_some() && !self.reached.contains(&saved.id)
    }

    fn hear_desk(&mut self, news: News, cx: &mut Context<Self>) {
        match news {
            News::Reached(saved) => {
                if saved.is_off || self.model.read(cx).environments.iter().any(|known| known.id == saved.id && known.link == Link::Off) {
                    return;
                }
                self.servers.retain(|(via, _)| Some(via) != saved.via.as_ref());
                self.held.remove(saved.id.as_str());
                self.reached.insert(saved.id.clone());
                self.reconnect(*saved, cx);
                cx.notify();
            }
            News::Waiting { via, environment, status } => {
                if environment.as_ref().is_some_and(|id| self.suspended.contains_key(id)) { return; }
                if let Some(id) = &environment {
                    self.reached.remove(id);
                }
                if let Some(id) = environment
                    && let Some(remote) = self.remote(&format!("{id}/"))
                {
                    let id = SharedString::from(id);
                    // Anybody may listen on the old tunnel port now.
                    let direct = self.joined.iter().find(|joined| joined.remote.id == id).map(|joined| joined.direct.clone()).unwrap_or_default();
                    remote.http.set_routes(direct.clone());
                    remote.environment.set_routes(direct.clone());
                    if let Some(route) = direct.first() {
                        self.model.update(cx, |model, _| {
                            if let Some(known) = model.environments.iter_mut().find(|known| known.id == id) {
                                known.address = route.address().to_owned().into();
                            }
                        });
                    } else {
                        self.held.insert(id.clone());
                        self.set_link(&id, describe(&via, &status), cx);
                    }
                }
                self.servers.retain(|(known, _)| *known != via);
                self.servers.push((via, status));
                self.model.update(cx, |_, cx| cx.emit(Change::Environments));
                cx.notify();
            }
            News::Left { environment } => {
                self.servers.retain(|(via, _)| matches!(via, Via::Ssh(_)));
                self.leave(&environment, false, cx);
                cx.notify();
            }
            News::Ask(question) => cx.emit(Event::Ask(RefCell::new(Some(question)))),
        }
    }

    /// Uses the routes an environment has now.
    pub(super) fn reconnect(&mut self, saved: SavedEnvironment, cx: &mut Context<Self>) {
        let Some(remote) = self.remote(&format!("{}/", saved.id)) else {
            self.model.update(cx, |model, _| model.environments.retain(|known| known.id != saved.id));
            return self.join(saved, cx);
        };
        let routes = saved.routes().unwrap_or_default();
        if let Some(joined) = self.joined.iter_mut().find(|joined| joined.remote.id == saved.id) {
            joined.via = saved.via.clone();
            joined.direct = routes.iter().skip(usize::from(saved.via.is_some())).cloned().collect();
            joined.remote.environment.set_in_use(in_use(self.active, joined.via.as_ref()));
        }
        let routes = if saved.via.is_some() && self.servers_wait_for(&saved) {
            routes.into_iter().skip(1).collect()
        } else {
            routes
        };
        if !routes.is_empty() {
            self.held.remove(saved.id.as_str());
        }
        let address = place(&saved);
        self.model.update(cx, |model, _| model.environments.iter_mut().filter(|known| known.id == saved.id).for_each(|known| known.address = address.clone().into()));
        self.set_link(&saved.id, Link::Connecting, cx);
        remote.http.set_routes(routes.clone());
        remote.environment.set_routes(routes);
        remote.environment.wake(Wake::CredentialsChanged);
    }

    fn set_link(&mut self, environment: &str, link: Link, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| {
            if let Some(known) = model.environments.iter_mut().find(|known| known.id == environment)
                && known.link != link
            {
                known.link = link;
                cx.emit(Change::Environments);
            }
        });
    }

    pub fn via(&self, environment: &str) -> Option<Via> {
        self.joined.iter().find(|joined| joined.remote.id == environment)?.via.clone()
    }

    pub fn ssh_disconnected(&self, via: &Via) -> bool {
        matches!(via, Via::Ssh(_)) && self.servers.iter().any(|(known, status)| known == via && matches!(status, Status::Off))
    }

    /// What keeps the local server from running, if anything does.
    pub fn local_status(&self) -> Option<&Status> {
        self.servers.iter().find(|(via, _)| *via == Via::Local).map(|(_, status)| status)
    }

    /// Starts this machine's server again after a failure.
    pub fn retry_local(&self) {
        if let Some(desk) = &self.desk {
            desk.retry(&Via::Local, false);
        }
    }

    /// The server behind a tunnel may have ended while the tunnel is fine.
    pub(super) fn check_tunnel(&self, environment: &str) {
        if let (Some(desk), Some(via @ Via::Ssh(_))) = (&self.desk, self.via(environment)) {
            desk.poke(&via, false);
        }
    }

    pub(super) fn retry_desk(&self, remote: &Remote) {
        if let (Some(desk), Some(via)) = (&self.desk, &self.via(&remote.id)) {
            let is_refused = matches!(&*remote.environment.state().borrow(), State::Blocked(Failure::SignIn(why)) if *why != SignIn::ClockSkew);
            desk.retry(via, is_refused);
        }
    }

    pub fn add_ssh(&mut self, target: SshTarget, cx: &mut Context<Self>) {
        let Some(desk) = self.desk.clone() else { return cx.emit(Event::PairingFailed("Your connections could not be read".into())) };
        let work = desk.add_ssh(target.clone());
        let then = move |this: &mut Self, result: Result<SavedEnvironment, String>, cx: &mut Context<Self>| match result {
            Ok(saved) => {
                this.reached.insert(saved.id.clone());
                this.reconnect(saved, cx);
                desk.keep_ssh(target);
                cx.emit(Event::Paired);
            }
            Err(reason) => cx.emit(Event::PairingFailed(reason.into())),
        };
        self.ask(work, then, cx);
    }

    /// Closes the connection to an SSH environment and stops the server this app started there.
    pub fn disconnect(&mut self, environment: &str, cx: &mut Context<Self>) {
        let (Some(desk), Some(Via::Ssh(target))) = (&self.desk, self.via(environment)) else { return };
        let then = |this: &mut Self, result: Result<(), String>, cx: &mut Context<Self>| {
            if let Err(reason) = result {
                this.notify(Notice::error("The server on the other machine may still run", reason), cx);
            }
        };
        self.ask(desk.disconnect(environment.to_owned(), target), then, cx);
    }

    /// Changes which servers run here.
    pub fn change_host(&mut self, change: impl FnOnce(&mut rs3_core::store::HostSettings) + Send + 'static, cx: &mut Context<Self>) {
        let Some(desk) = self.desk.clone() else { return };
        let work = async move { blocking(move || desk.change(change)).await };
        let then = |this: &mut Self, result: Option<io::Result<()>>, cx: &mut Context<Self>| {
            if let Some(Err(error)) = result {
                this.notify(Notice::error("The setting was not saved", error.to_string()), cx);
            }
            cx.notify();
        };
        self.ask(work, then, cx);
    }

    /// Why ports of an environment cannot be forwarded, or nothing if they can.
    pub fn forward_refusal(&self, environment: &str) -> Option<String> {
        let remote = self.remote(&format!("{environment}/"))?;
        if matches!(self.via(environment), Some(Via::Local | Via::Wsl { .. })) {
            return Some("This environment runs on this computer, so localhost already reaches its ports.".into());
        }
        let facts = remote.facts.lock().unwrap();
        if !facts.permissions.as_ref().is_some_and(|held| held.iter().any(|permission| permission == "terminal:operate")) {
            return Some("You don’t have permission to forward ports on this server.".into());
        }
        let is_off = facts.settings["enablePreviewTunnel"] == false;
        if let Some(policy) = &facts.policy && policy.limits.as_ref().and_then(|limits| limits.preview_tunnel) == Some(false) {
            let organization = &policy.organization;
            return Some(format!("{organization}'s policy does not allow opening this machine's local servers on other devices."));
        }
        is_off.then(|| "Port forwarding is turned off on this rs3 server.".into())
    }

    pub fn forward(&mut self, environment: &str, port: u16, then: impl FnOnce(Result<Forward, String>, &mut Context<Self>) + 'static, cx: &mut Context<Self>) {
        if let Some(reason) = self.forward_refusal(environment) {
            return then(Err(reason), cx);
        }
        let (Some(desk), Some(remote)) = (self.desk.clone(), self.remote(&format!("{environment}/"))) else { return };
        let work = async move { desk.forwards.start(&remote.id, remote.http.clone(), port).await.map_err(|error| error.to_string()) };
        self.ask(work, move |_, result, cx| then(result, cx), cx);
    }

    pub fn is_own_server(&self, url: &url::Url) -> bool {
        self.joined.iter().any(|joined| matches!(&*joined.remote.environment.state().borrow(), rs3_core::net::State::Ready { address } if links::web(address).is_some_and(|own| own.origin() == url.origin())))
    }

    /// Opens a page that an environment's output names. `localhost` there is that computer, so such a
    /// page is opened through a forwarded port, or not at all.
    pub fn open_link(&mut self, environment: &str, address: &str, cx: &mut Context<Self>) {
        let Some(url) = links::web(address) else { return };
        let is_here = matches!(self.via(environment), Some(Via::Local | Via::Wsl { .. })) || self.environment_is_local(environment);
        let Some(port) = links::local_port(&url).filter(|_| !is_here) else { return links::open(url.as_str(), cx) };
        let refuse = move |this: &mut Self, reason: String, cx: &mut Context<Self>| this.notify(Notice::error("The page was not opened", format!("localhost:{port} is on another computer. {reason}")), cx);
        if let Some(reason) = self.forward_refusal(environment) {
            return refuse(self, reason, cx);
        }
        let (Some(desk), Some(remote)) = (self.desk.clone(), self.remote(&format!("{environment}/"))) else {
            return refuse(self, "It can't be reached right now.".into(), cx);
        };
        let work = async move {
            match desk.forwards.start(&remote.id, remote.http.clone(), port).await {
                Ok(forward) => Ok(Some(forward.local_port)),
                Err(ForwardError::SameMachine { .. }) => Ok(None),
                Err(error) => Err(error.to_string()),
            }
        };
        let then = move |this: &mut Self, result: Result<Option<u16>, String>, cx: &mut Context<Self>| match result {
            Ok(None) => cx.open_url(url.as_str()),
            Ok(Some(port)) => cx.open_url(&links::at_port(url, port)),
            Err(reason) => refuse(this, reason, cx),
        };
        self.ask(work, then, cx);
    }

    pub fn stop_forward(&self, forward: &Forward) {
        if let Some(desk) = &self.desk {
            desk.forwards.stop(&forward.environment, forward.remote_port);
        }
    }

    /// Takes over what the Electron app saved, and says how many environments are new.
    pub fn import(&mut self, then: impl FnOnce(Result<usize, String>, &mut Context<Self>) + 'static, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else { return };
        let work = async move {
            let read = blocking(move || {
                let found = Electron::find().ok_or("The other rs3 app has saved nothing here.")?.read();
                let failed = |error: io::Error| error.to_string();
                let new = store.take_over(&found).map_err(failed)?;
                let preferences = store.preferences.take_over(&found.settings).map_err(failed)?;
                Ok::<_, String>((new, preferences))
            });
            read.await.unwrap_or_else(|| Err("The settings could not be read.".into()))
        };
        self.ask(work, |this, result, cx| {
            let result = result.map(|(new, preferences)| {
                crate::preferences::apply(preferences, cx);
                let count = new.len();
                for saved in new {
                    if let (Some(desk), Some(Via::Ssh(target))) = (&this.desk, &saved.via) {
                        desk.keep_ssh(target.clone());
                    }
                    this.join(saved, cx);
                }
                count
            });
            then(result, cx);
        }, cx);
    }

    /// Adds a folder of this machine as a project of the local environment.
    pub fn add_local_project(&mut self, folder: std::path::PathBuf, cx: &mut Context<Self>) {
        let local = self.joined.iter().find(|joined| joined.via == Some(Via::Local)).map(|joined| joined.remote.clone());
        let Some(remote) = local else { return self.notify(Notice::error("Could not add project", "The server on this computer does not run."), cx) };
        let title = folder.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| folder.display().to_string());
        let input = json!({ "type": "project.create", "commandId": new_id(), "projectId": new_id(), "title": title, "workspaceRoot": folder.to_string_lossy() });
        let work = async move {
            let Ok(input) = serde_json::from_value(input) else { return Outcome::Refused("This client cannot build that command.".into()) };
            match remote.environment.call::<rs3_wire::methods::ProjectsMutate>(&input).await {
                Ok(_) => Outcome::Done,
                Err(rs3_core::net::CallError::NotConnected) => Outcome::NotConnected,
                Err(rs3_core::net::CallError::Lost) => Outcome::Unknown,
                Err(error) => Outcome::Refused(commands::describe(&error)),
            }
        };
        self.ask(work, |this, outcome, cx| this.report("add project", outcome, cx), cx);
    }

    /// Runs something that needs the runtime's timers and processes.
    pub fn on_runtime<T: Send + 'static>(&self, work: futures::future::BoxFuture<'static, T>) -> impl Future<Output = Option<T>> + use<T> {
        let work = self.runtime.spawn(work);
        async move { work.await.ok() }
    }

    /// Stops the servers and tunnels this app started.
    pub fn shut_down(&self) -> Option<impl Future<Output = ()> + use<>> {
        let stopping = self.desk.as_ref()?.shutdown();
        let stopping = self.runtime.spawn(stopping);
        Some(async move { drop(stopping.await) })
    }
}

/// Tells people where an environment is.
pub fn place(saved: &SavedEnvironment) -> String {
    match &saved.via {
        Some(Via::Local) => "this computer".into(),
        Some(Via::Wsl { distro }) => distro.as_ref().map_or("WSL".into(), |distro| format!("WSL {distro}")),
        Some(Via::Ssh(target)) => format!("SSH {target}"),
        None => saved.routes.first().map(|route| route.address.clone()).unwrap_or_default(),
    }
}

fn describe(via: &Via, status: &Status) -> Link {
    match status {
        Status::Off => Link::Offline,
        Status::Starting | Status::Ready { .. } => Link::Reconnecting(if matches!(via, Via::Ssh(_)) { "Starting the server over SSH" } else { "Starting the server" }.into()),
        Status::Upgrading(progress) => Link::Reconnecting(upgrading(progress).into()),
        Status::Failing(trouble) => Link::Failed(trouble.reason.clone().into()),
    }
}

pub fn upgrading(progress: &Progress) -> String {
    format!("Upgrading database ({} of {})", progress.current, progress.total)
}
