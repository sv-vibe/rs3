//! Tells the connections when this machine's addresses change.
use futures::StreamExt as _;
use if_watch::tokio::IfWatcher;
use std::time::Duration;
use tokio::time::timeout;

/// A changing network reports many addresses one by one.
const SETTLED: Duration = Duration::from_millis(500);

/// Calls `changed` with whether the machine now has no address but its own.
pub async fn watch(changed: impl Fn(bool)) {
    let Ok(mut watcher) = IfWatcher::new() else { return };
    // The first reports list what is already there.
    while let Ok(Some(_)) = timeout(SETTLED, watcher.next()).await {}
    while watcher.next().await.is_some() {
        while let Ok(Some(_)) = timeout(SETTLED, watcher.next()).await {}
        changed(!watcher.iter().any(|network| !network.addr().is_loopback()));
    }
}
