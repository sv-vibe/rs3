//! The system's notifications and task bar.
#[cfg(windows)]
mod badge;
#[cfg(target_os = "linux")]
mod linux;
pub mod sound;
#[cfg(windows)]
mod windows;

use futures::channel::mpsc::UnboundedSender;
use gpui_kit::SharedString;
#[cfg(target_os = "linux")]
pub use linux::{System, raise};
#[cfg(windows)]
pub use windows::System;

/// Names the app to the system, and its settings of what may notify.
pub const APP_ID: &str = "rs3-native-dev";

pub struct Banner {
    /// Names the banner. A later one for the same thread replaces it.
    pub thread: SharedString,
    pub title: SharedString,
    #[cfg_attr(not(windows), allow(dead_code))]
    pub finished: bool,
    pub body: SharedString,
}

/// The user chose a banner.
pub struct Click {
    pub thread: SharedString,
    /// Lets the window come to the front where the system asks for proof of a click.
    pub token: Option<String>,
}

pub type Clicks = UnboundedSender<Click>;

#[cfg(not(target_os = "linux"))]
pub fn raise(window: &mut gpui_kit::Window, _: Option<&str>, cx: &mut gpui_kit::App) {
    cx.activate(true);
    window.activate_window();
}
