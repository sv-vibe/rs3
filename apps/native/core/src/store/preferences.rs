use std::{io, path::PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{files::JsonFile, sidebar::SidebarPreferences};

/// Settings of this machine, not of a server, with the names and defaults of the web's `ClientSettings`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Preferences {
    pub theme: Theme,
    pub tool_call_visibility: crate::state::worklog::ToolCallVisibility,
    pub font_size_interface: u8,
    pub font_size_prompt: u8,
    pub font_size_code: u8,
    pub reduced_motion: ReducedMotion,
    pub send_shortcut: SendShortcut,
    pub follow_up_behavior: FollowUp,
    pub thread_popout_windows_enabled: bool,
    pub notification_mode: NotificationMode,
    pub in_app_notifications_enabled: bool,
    pub notifications_only_when_needed: bool,
    /// Hosts whose pages open in the browser without a question.
    pub trusted_sites: Vec<String>,
    /// Where the window was, not counting while it was maximized.
    pub window: Option<WindowBounds>,
    pub window_maximized: bool,
    pub sidebar: SidebarPreferences,
    pub forge: Value,
    /// The web app's own device settings, by the names it uses. Only what differs from its defaults.
    pub client: Map<String, Value>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            sidebar: Default::default(),
            forge: Value::Null,
            client: Default::default(),
            theme: Theme::default(),
            tool_call_visibility: Default::default(),
            font_size_interface: 16,
            font_size_prompt: 14,
            font_size_code: 13,
            reduced_motion: ReducedMotion::default(),
            send_shortcut: SendShortcut::default(),
            follow_up_behavior: FollowUp::default(),
            thread_popout_windows_enabled: false,
            notification_mode: NotificationMode::default(),
            in_app_notifications_enabled: false,
            notifications_only_when_needed: false,
            trusted_sites: vec![],
            window: None,
            window_maximized: false,
        }
    }
}

/// The web has no such setting and follows the system.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReducedMotion {
    #[default]
    System,
    Reduce,
    Allow,
}

/// What sends a message. `ModEnterMultiline` asks for the modifier only once there are several lines.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SendShortcut {
    #[default]
    Enter,
    ModEnterMultiline,
    ModEnter,
}

/// What a message does while a turn runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FollowUp {
    Queue,
    #[default]
    Steer,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NotificationMode {
    #[default]
    Off,
    Notifications,
    Sound,
    NotificationsAndSound,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowBounds {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

type Document = Map<String, Value>;

pub struct PreferencesFile {
    file: JsonFile,
}

impl PreferencesFile {
    pub(super) fn new(path: PathBuf) -> Self {
        Self { file: JsonFile::new(path) }
    }

    pub fn load(&self) -> io::Result<Preferences> {
        Ok(decode(&self.file.read()?.value))
    }

    /// Adds settings of the web app that nobody has set here. They share their names.
    pub fn take_over(&self, settings: &Document) -> io::Result<Preferences> {
        self.file.update(|document: &mut Document| {
            for (key, value) in settings {
                document.entry(key.clone()).or_insert_with(|| value.clone());
            }
            decode(document)
        })
    }

    /// Writes only the settings `change` changes. Settings this version does not know, or cannot
    /// read, stay in the file as they are.
    pub fn update(&self, change: impl FnOnce(&mut Preferences)) -> io::Result<Preferences> {
        self.file.update(|document| {
            let mut preferences = decode(document);
            let before = encode(&preferences);
            change(&mut preferences);
            for (key, value) in encode(&preferences) {
                if before.get(&key) != Some(&value) {
                    document.insert(key, value);
                }
            }
            preferences
        })
    }
}

/// One unreadable setting falls back to its default without taking the others with it.
fn decode(document: &Document) -> Preferences {
    let mut preferences = Preferences::default();
    for key in encode(&preferences).keys() {
        let mut candidate = encode(&preferences);
        if let Some(value) = document.get(key) {
            candidate.insert(key.clone(), value.clone());
            preferences = serde_json::from_value(candidate.into()).unwrap_or(preferences);
        }
    }
    preferences
}

fn encode(preferences: &Preferences) -> Document {
    match serde_json::to_value(preferences) {
        Ok(Value::Object(document)) => document,
        _ => Document::new(),
    }
}
