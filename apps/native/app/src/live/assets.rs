//! What attachments need of an environment beside its threads.
use super::{Live, Remote};
use rs3_core::{
    net::{Environment, Http, Route, State},
    store::{Store, Via},
};
use std::sync::Arc;
use tokio::runtime::Handle;

#[derive(Clone)]
pub struct Server {
    remote: Arc<Remote>,
    via: Option<Via>,
}

/// What the server and the way to it take.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Uploads {
    /// None if the server takes no files.
    pub max_bytes: Option<u64>,
    /// Whether nothing stands between this device and the server.
    pub is_direct: bool,
}

impl Live {
    pub fn server(&self, key: &str) -> Option<Server> {
        let remote = self.remote(key)?;
        let via = self.via(&remote.id);
        Some(Server { remote, via })
    }

    pub fn runtime(&self) -> Handle {
        self.runtime.handle().clone()
    }

    pub fn store(&self) -> Option<Arc<Store>> {
        self.store.clone()
    }
}

impl Server {
    pub async fn address(&self, resource: &serde_json::Value) -> Result<String, rs3_core::net::CallError<rs3_wire::generated::AssetsCreateUrlError>> {
        use rs3_core::net::CallError;
        let input = serde_json::from_value(serde_json::json!({ "resource": resource })).map_err(|error| CallError::Unreadable(error.to_string()))?;
        let call = tokio::time::timeout(std::time::Duration::from_secs(60), self.environment().call::<rs3_wire::methods::AssetsCreateUrl>(&input)).await;
        call.unwrap_or(Err(CallError::Lost)).map(|asset| asset.relative_url)
    }

    pub fn environment(&self) -> &Environment {
        &self.remote.environment
    }

    pub fn http(&self) -> &Http {
        &self.remote.http
    }

    fn route(&self) -> Option<Route> {
        match &*self.remote.environment.state().borrow() {
            State::Ready { address } => Route::new(address, "").ok(),
            _ => None,
        }
    }

    /// None until the server has described itself.
    pub fn uploads(&self) -> Option<Uploads> {
        let facts = self.remote.facts.lock().unwrap();
        let capabilities = facts.capabilities.as_object()?;
        let takes_uploads = capabilities.get("attachmentUploads").is_some_and(|value| value == true);
        let max_bytes = capabilities.get("fileAttachments").and_then(|files| files["maxUploadBytes"].as_u64()).filter(|_| takes_uploads);
        Some(Uploads { max_bytes, is_direct: self.route().is_some_and(|route| route.is_direct()) })
    }

    /// Whether the server shares this computer's disk.
    pub fn is_here(&self) -> bool {
        match &self.via {
            Some(via) => super::files::local_via(via),
            None => self.remote.is_loopback() && self.remote.is_this_machine(),
        }
    }
}
