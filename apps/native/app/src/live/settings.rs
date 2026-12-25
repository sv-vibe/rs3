//! What the settings pages need of the connections beyond what every view does.
use super::{Live, Notice, blocking, device_name, environment};
use crate::model::{Change, Link};
use gpui_kit::{Context, SharedString};
use rs3_core::{
    net::{Environment, Failure, Http, Route},
    store::SavedEnvironment,
};
use serde_json::Value;
use tokio::task::JoinHandle;

impl Live {
    /// The connection to one environment, unless it is off.
    pub fn reach(&self, environment: &str) -> Option<(Environment, Http)> {
        self.remote(&format!("{environment}/")).map(|remote| (remote.environment.clone(), remote.http.clone()))
    }

    /// An environment's projects as the server describes them.
    pub fn project_shells(&self, environment: &str) -> Vec<Value> {
        let Some(remote) = self.remote(&format!("{environment}/")) else { return vec![] };
        let shell = remote.shell.lock().unwrap();
        shell.shell().into_iter().flat_map(|shell| &shell.projects).filter_map(|project| serde_json::to_value(project).ok()).collect()
    }

    /// The threads this device holds of a project, how many of them lists show, and what they were
    /// read at. A server refuses to delete a project that has more.
    pub fn project_threads(&self, environment: &str, project: &str) -> Option<(Vec<String>, usize, i64)> {
        let remote = self.remote(&format!("{environment}/"))?;
        let shell = remote.shell.lock().unwrap();
        let shell = shell.shell()?;
        let threads: Vec<Value> = shell.threads.iter().filter(|thread| thread.project_id == project).filter_map(|thread| serde_json::to_value(thread).ok()).collect();
        let listed = threads.iter().filter(|thread| thread["lineage"]["parentThreadId"].is_null()).count();
        Some((threads.iter().filter_map(|thread| thread["id"].as_str().map(str::to_owned)).collect(), listed, shell.snapshot_sequence))
    }

    /// The environments this device knows, with their routes. Reads a small file.
    pub fn saved(&self) -> Vec<SavedEnvironment> {
        self.store.as_ref().and_then(|store| store.connections.list().ok()).map(|known| known.environments).unwrap_or_default()
    }

    /// Switches an environment off without forgetting it, and on again.
    pub fn switch(&mut self, environment: &str, is_on: bool, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else { return };
        if let Err(error) = store.connections.set_off(environment, !is_on) {
            return self.notify(Notice::error("Could not save the change", error.to_string()), cx);
        }
        if is_on {
            let Some(saved) = self.saved().into_iter().find(|saved| saved.id == environment) else { return };
            if self.joined.iter().any(|joined| joined.remote.id == environment) { return; }
            self.connect(&saved, cx);
            if let (Some(desk), Some(via)) = (&self.desk, saved.via) {
                desk.switch(environment, &via, true);
            }
        } else {
            if let (Some(desk), Some(via)) = (&self.desk, self.via(environment)) {
                desk.switch(environment, &via, false);
            }
            self.suspend(environment);
        }
        self.model.update(cx, |model, cx| {
            if let Some(known) = model.environments.iter_mut().find(|known| known.id == environment) {
                known.link = if is_on { Link::Connecting } else { Link::Off };
            }
            cx.emit(Change::Environments);
        });
    }

    /// Sets the order of an environment's routes, or drops some.
    pub fn set_routes(&mut self, environment: &str, routes: Vec<Route>, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else { return };
        let id = environment.to_owned();
        let work = self.runtime.spawn_blocking(move || store.set_routes(&id, &routes));
        let environment = environment.to_owned();
        cx.spawn(async move |this, cx| {
            let result = work.await.map_err(std::io::Error::other).and_then(|saved| saved);
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => this.reload_routes(&environment, cx),
                Err(error) => this.notify(Notice::error("Could not save the routes", error.to_string()), cx),
            });
        }).detach();
    }

    /// Pairs again over another address. `expected` keeps another machine from being added instead.
    pub fn add_route(&self, link: String, expected: String) -> JoinHandle<Result<(), String>> {
        let (net, store) = (self.net.clone(), self.store.clone());
        self.runtime.spawn(async move {
            let store = store.ok_or("Your connections could not be read")?;
            store.pair(&net, &link, &device_name(), Some(&expected)).await.map(|_| ()).map_err(|failure| match failure {
                Failure::SignIn(_) => "This pairing link has expired or was already used. Create a new one.".to_owned(),
                failure => environment::explain(&failure),
            })
        })
    }

    /// Takes up routes that were just saved.
    pub fn reload_routes(&mut self, environment: &str, cx: &mut Context<Self>) {
        let Some(saved) = self.saved().into_iter().find(|saved| saved.id == environment) else { return };
        if !saved.is_off {
            self.reconnect(saved, cx);
        }
        self.model.update(cx, |_, cx| cx.emit(Change::Environments));
    }

    pub fn move_environment(&mut self, environment: &str, index: usize, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else { return };
        let id = environment.to_owned();
        self.ask(async move { blocking(move || store.connections.move_to(&id, index)).await }, |_, _, _| {}, cx);
        self.model.update(cx, |model, cx| {
            if let Some(from) = model.environments.iter().position(|known| known.id == environment) {
                let known = model.environments.remove(from);
                model.environments.insert(index.min(model.environments.len()), known);
                cx.emit(Change::Environments);
            }
        });
    }
}

impl Notice {
    pub fn failed(title: impl Into<SharedString>, text: impl Into<SharedString>) -> Self {
        Self::error(title, text)
    }
}
