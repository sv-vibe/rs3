//! The user's choices for this machine: the values in use. Settings changes them.
use crate::{live::Live, theme};
use gpui_kit::{base::{ReduceMotionPreference, set_reduce_motion_preference}, *};
use rs3_core::store::{Preferences, ReducedMotion, SendShortcut};
use std::sync::LazyLock;

pub struct Current(Preferences);
impl Global for Current {}

pub fn get(cx: &App) -> &Preferences {
    static DEFAULTS: LazyLock<Preferences> = LazyLock::new(Preferences::default);
    cx.try_global::<Current>().map_or(&DEFAULTS, |current| &current.0)
}

/// Puts choices into effect in every window.
pub fn apply(preferences: Preferences, cx: &mut App) {
    let before = get(cx).clone();
    let is_first = !cx.has_global::<Current>();
    cx.set_global(Current(preferences.clone()));
    if before.thread_popout_windows_enabled != preferences.thread_popout_windows_enabled {
        crate::desktop::refresh(cx);
    }
    if is_first || before.reduced_motion != preferences.reduced_motion {
        let motion = match preferences.reduced_motion {
            ReducedMotion::System => ReduceMotionPreference::System,
            ReducedMotion::Reduce => ReduceMotionPreference::Reduce,
            ReducedMotion::Allow => ReduceMotionPreference::Allow,
        };
        set_reduce_motion_preference(motion, cx);
    }
    let look = |preferences: &Preferences| (preferences.theme, preferences.font_size_interface, preferences.font_size_code, preferences.font_size_prompt);
    if is_first || before.client != preferences.client {
        crate::settings::themes::apply_client(&preferences.client, cx);
    }
    if is_first || look(&before) != look(&preferences) {
        theme::prefer(preferences.theme, cx);
    }
}

/// Changes a choice, and saves it.
pub fn change(live: &Entity<Live>, cx: &mut App, change: impl Fn(&mut Preferences)) {
    let mut next = get(cx).clone();
    change(&mut next);
    apply(next, cx);
    live.read(cx).remember(change);
}

/// Whether Enter alone makes a new line, and sending takes Ctrl.
pub fn needs_modifier(text: &str, cx: &App) -> bool {
    match get(cx).send_shortcut {
        SendShortcut::Enter => false,
        SendShortcut::ModEnterMultiline => text.contains('\n'),
        SendShortcut::ModEnter => true,
    }
}

/// How much larger the message box is than at its default size.
pub fn prompt_scale(cx: &App) -> f32 {
    f32::from(get(cx).font_size_prompt.clamp(12, 20)) / 14.
}

use serde_json::{Value, json};
use rs3_core::settings::Object;

/// A settings page sees the same choices as the composer and timeline.
pub fn device(cx: &App) -> Object {
    let p = get(cx);
    let mut device = p.client.clone();
    device.insert("boringSidebarEnabled".into(), json!(p.sidebar.by_project));
    device.insert("sidebarProjectGroupingMode".into(), json!(p.sidebar.grouping));
    device.insert("fontSizeInterface".into(), json!(p.font_size_interface));
    device.insert("fontSizeCode".into(), json!(p.font_size_code));
    device.insert("fontSizePrompt".into(), json!(p.font_size_prompt));
    device.insert("reducedMotion".into(), json!(p.reduced_motion));
    device.insert("threadPopoutWindowsEnabled".into(), json!(p.thread_popout_windows_enabled));
    device.insert("notificationMode".into(), json!(p.notification_mode));
    device.insert("notificationsOnlyWhenNeeded".into(), json!(p.notifications_only_when_needed));
    device.insert("inAppNotificationsEnabled".into(), json!(p.in_app_notifications_enabled));
    device.insert("sendShortcut".into(), json!(p.send_shortcut));
    device.insert("followUpBehavior".into(), json!(p.follow_up_behavior));
    device.insert("toolCallVisibility".into(), json!(p.tool_call_visibility));
    device
}

pub fn save_device(live: &Entity<Live>, changes: &Object, cx: &mut App) {
    change(live, cx, |p| {
        for (key, value) in changes {
            match key.as_str() {
                "boringSidebarEnabled" => p.sidebar.by_project = value == true,
                "sidebarProjectGroupingMode" => p.sidebar.grouping = serde_json::from_value(value.clone()).unwrap_or(p.sidebar.grouping),
                "fontSizeInterface" => p.font_size_interface = serde_json::from_value(value.clone()).unwrap_or(p.font_size_interface),
                "fontSizeCode" => p.font_size_code = serde_json::from_value(value.clone()).unwrap_or(p.font_size_code),
                "fontSizePrompt" => p.font_size_prompt = serde_json::from_value(value.clone()).unwrap_or(p.font_size_prompt),
                "reducedMotion" => p.reduced_motion = serde_json::from_value(value.clone()).unwrap_or(p.reduced_motion),
                "threadPopoutWindowsEnabled" => p.thread_popout_windows_enabled = value == true,
                "notificationMode" => p.notification_mode = serde_json::from_value(value.clone()).unwrap_or(p.notification_mode),
                "notificationsOnlyWhenNeeded" => p.notifications_only_when_needed = value == true,
                "inAppNotificationsEnabled" => p.in_app_notifications_enabled = value == true,
                "sendShortcut" => p.send_shortcut = serde_json::from_value(value.clone()).unwrap_or(p.send_shortcut),
                "followUpBehavior" => p.follow_up_behavior = serde_json::from_value(value.clone()).unwrap_or(p.follow_up_behavior),
                "toolCallVisibility" => p.tool_call_visibility = serde_json::from_value(value.clone()).unwrap_or(p.tool_call_visibility),
                _ => { p.client.insert(key.clone(), value.clone()); }
            }
        }
    });
}

pub fn remember_diff(live: &Entity<Live>, key: &str, value: Option<Value>, cx: &mut App) {
    change(live, cx, |p| match &value {
        Some(value) => { p.client.insert(key.into(), value.clone()); }
        None => { p.client.remove(key); }
    });
}

pub fn word_wrap(cx: &App) -> bool {
    get(cx).client.get("wordWrap").and_then(Value::as_bool).unwrap_or(true)
}
