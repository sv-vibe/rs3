//! What the window does as a part of the desktop: where it opens, how it closes, and unsent text.
use crate::{app::Shell, composer::Composer, live::Live};
use gpui_kit::{
    component::{WindowExt as _, notification::Notification},
    *,
};
use rs3_core::store::{DraftMap, Preferences, Unconfirmed, WindowBounds as Saved};
use std::time::{Duration, Instant};

const SAVE_BOUNDS_AFTER: Duration = Duration::from_millis(500);
const SAVE_DRAFTS_AFTER: Duration = Duration::from_millis(300);
const HOLD: Duration = Duration::from_millis(1200);
const DOUBLE_PRESS: Duration = Duration::from_millis(500);

/// Where the window was last time, moved and cut to fit a screen that shows part of it. None if no
/// screen does any more.
fn place(saved: Bounds<Pixels>, screens: &[Bounds<Pixels>]) -> Option<Bounds<Pixels>> {
    let area = |screen: &&Bounds<Pixels>| {
        let shared = screen.intersect(&saved).size;
        f32::from(shared.width).max(0.) * f32::from(shared.height).max(0.)
    };
    let screen = screens.iter().filter(|screen| area(screen) > 0.).max_by(|a, b| area(a).total_cmp(&area(b)))?;
    let size = saved.size.min(&screen.size);
    let last = screen.bottom_right() - point(size.width, size.height);
    Some(Bounds::new(point(saved.origin.x.clamp(screen.origin.x, last.x), saved.origin.y.clamp(screen.origin.y, last.y)), size))
}

pub fn bounds(preferences: &Preferences, cx: &App) -> WindowBounds {
    let is_sane = |saved: &Saved| [saved.x, saved.y, saved.width, saved.height].iter().all(|value| value.is_finite()) && saved.width >= 200. && saved.height >= 200.;
    let saved = preferences.window.filter(is_sane).map(|saved| Bounds::new(point(px(saved.x), px(saved.y)), size(px(saved.width), px(saved.height))));
    let screens: Vec<_> = cx.displays().iter().map(|display| display.visible_bounds()).collect();
    match saved.and_then(|saved| place(saved, &screens)) {
        Some(bounds) if preferences.window_maximized => WindowBounds::Maximized(bounds),
        Some(bounds) => WindowBounds::Windowed(bounds),
        None => {
            // Leaves room for a title bar and a taskbar on a small screen.
            let screen = cx.primary_display().map_or(size(px(1280.), px(900.)), |display| display.bounds().size);
            WindowBounds::centered(None, size(px(1100.).min(screen.width - px(80.)), px(780.).min(screen.height - px(140.))), cx)
        }
    }
}

impl Shell {
    /// Saves everything and quits, unless something unsaved holds the window open.
    fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.keeper.note_bounds(window, cx);
        self.keeper.save_bounds(&self.live, cx);
        self.save_drafts(cx);
        self.live.read(cx).flush_drafts();
        let close = !crate::files::hold_window(&self.files, window, cx);
        if close {
            cx.defer(crate::desktop::quit);
        }
        close
    }

    /// The window's own close button.
    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_popped {
            crate::desktop::bring_back(&self.live, &self.thread, cx);
        } else if self.may_close(window, cx) {
            window.remove_window();
        }
    }
}

/// Saves what a later start needs, a moment after it changes and once more at the end.
#[derive(Default)]
pub struct Keeper {
    bounds: Option<(Saved, bool)>,
    saving_bounds: Option<Task<()>>,
    saving_drafts: Option<Task<()>>,
    saved_drafts: DraftMap,
    quit_pressed: Option<Instant>,
}

impl Keeper {
    pub fn new(live: &Entity<Live>, window: &mut Window, cx: &mut Context<Shell>) -> (Self, [Subscription; 2]) {
        let subscriptions = [
            cx.observe_window_bounds(window, |shell, window, cx| shell.keeper.note_bounds(window, cx)),
            cx.on_app_quit(|shell, cx| {
                shell.save_drafts(cx);
                shell.live.read(cx).flush_drafts();
                shell.keeper.save_bounds(&shell.live, cx);
                async {}
            }),
        ];
        window.on_window_should_close(cx, {
            let shell = cx.weak_entity();
            move |window, cx| shell.update(cx, |shell, cx| shell.may_close(window, cx)).unwrap_or(true)
        });
        let saved_drafts = live.read(cx).saved_drafts();
        (Self { saved_drafts, ..Default::default() }, subscriptions)
    }

    pub fn drafts(&self) -> DraftMap {
        self.saved_drafts.clone()
    }

    /// Puts back what was written before the app closed.
    pub fn restore(drafts: DraftMap, composer: &Entity<Composer>, live: &Entity<Live>, cx: &mut App) {
        let attachments = composer.read(cx).attachments.clone();
        for (thread, draft) in drafts {
            let thread = SharedString::from(thread);
            let (env, id) = crate::model::split(&thread);
            if let Some(project) = id.strip_prefix("new:") {
                live.update(cx, |live, cx| live.draft(&format!("{env}/{project}"), cx));
            }
            live.update(cx, |live, _| {
                live.restore_records(draft.records);
                draft.edit.into_iter().for_each(|edit| live.restore_edit(&thread, edit));
            });
            if let Some(reply) = draft.reply {
                composer.update(cx, |composer, cx| composer.set_reply(thread.clone(), reply, cx));
            }
            if !draft.text.is_empty() {
                composer.update(cx, |composer, cx| composer.restore(&thread, &draft.text, cx));
            }
            attachments.update(cx, |attachments, cx| attachments.restore(&thread, &draft.files, cx));
            for sent in draft.sent {
                let files = attachments.update(cx, |attachments, _| attachments.restore_sent(&thread, &sent.files));
                live.update(cx, |live, cx| live.restore_sent(thread.clone(), sent.message, sent.text.into(), files, cx));
            }
        }
    }

    fn note_bounds(&mut self, window: &mut Window, cx: &mut Context<Shell>) {
        let (bounds, is_maximized) = match window.window_bounds() {
            WindowBounds::Windowed(bounds) => (bounds, false),
            WindowBounds::Maximized(bounds) | WindowBounds::Fullscreen(bounds) => (bounds, true),
        };
        // A minimized window reports a place off every screen.
        if !window.visibility().is_visible() || bounds.size.width < px(200.) || bounds.size.height < px(200.) {
            return;
        }
        let next = (Saved { x: bounds.origin.x.into(), y: bounds.origin.y.into(), width: bounds.size.width.into(), height: bounds.size.height.into() }, is_maximized);
        if self.bounds.replace(next) == Some(next) {
            return;
        }
        self.saving_bounds = Some(cx.spawn(async move |shell, cx| {
            cx.background_executor().timer(SAVE_BOUNDS_AFTER).await;
            let _ = shell.update(cx, |shell, cx| shell.keeper.save_bounds(&shell.live, cx));
        }));
    }

    fn save_bounds(&mut self, live: &Entity<Live>, cx: &App) {
        if self.saving_bounds.take().is_some()
            && let Some((bounds, is_maximized)) = self.bounds
        {
            live.read(cx).remember(move |preferences| (preferences.window, preferences.window_maximized) = (Some(bounds), is_maximized));
        }
    }

    pub fn note_draft(&mut self, cx: &mut Context<Shell>) {
        if self.saving_drafts.is_none() {
            self.saving_drafts = Some(cx.spawn(async move |shell, cx| {
                cx.background_executor().timer(SAVE_DRAFTS_AFTER).await;
                let _ = shell.update(cx, |shell, cx| shell.save_drafts(cx));
            }));
        }
    }

    /// Quits once the keys were held, or pressed twice, as the desktop app does. One press is too
    /// near to closing a tab elsewhere.
    pub fn press_quit(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut App) {
        let keys = &event.keystroke;
        if keys.key != "q" || !keys.modifiers.secondary(cx) || keys.modifiers.number_of_modifiers() != 1 {
            return;
        }
        struct QuitHint;
        let since = self.quit_pressed.map(|pressed| pressed.elapsed());
        let quits = if event.is_held { since.is_some_and(|since| since >= HOLD) } else { since.is_some_and(|since| since < DOUBLE_PRESS) };
        if quits {
            return cx.defer(crate::desktop::quit);
        }
        if !event.is_held {
            self.quit_pressed = Some(Instant::now());
            let keys = "Ctrl+Q";
            window.push_notification(Notification::new().id::<QuitHint>().message(format!("Hold {keys} or press twice to quit")), cx);
        }
    }
}

impl Shell {
    /// Writes what is not sent, with its files, where the next start finds it.
    pub(crate) fn save_drafts(&mut self, cx: &mut Context<Self>) {
        self.keeper.saving_drafts = None;
        if self.is_popped {
            cx.defer(crate::desktop::save_main);
            return;
        }
        let mut drafts = DraftMap::new();
        let popped = crate::desktop::composers(cx);
        for composer in std::iter::once(&self.composer).chain(popped.values()) {
            let composer = composer.read(cx);
            for (thread, text) in composer.unsent(cx) {
                drafts.entry(thread.to_string()).or_default().text = text;
            }
            for (thread, reply) in composer.replies() {
                drafts.entry(thread.to_string()).or_default().reply = Some(reply.clone());
            }
            for (thread, files) in composer.attachments.read(cx).saved().filter(|(_, files)| !files.is_empty()) {
                drafts.entry(thread.to_string()).or_default().files = files;
            }
        }
        for (thread, content) in self.model.read(cx).contents.iter().filter(|(_, content)| !content.sending.is_empty()) {
            let attachments = popped.get(thread).unwrap_or(&self.composer).read(cx).attachments.read(cx);
            let sent = content.sending.iter().map(|sending| Unconfirmed { message: sending.message.clone(), text: sending.text.to_string(), files: attachments.saved_sent(&sending.files) });
            drafts.entry(thread.to_string()).or_default().sent = sent.collect();
        }
        let live = self.live.read(cx);
        for (slot, edit) in live.saved_edits() {
            drafts.entry(slot.to_string()).or_default().edit = Some(edit);
        }
        for draft in drafts.values_mut() {
            draft.records = live.records_in(&draft.text);
            for sent in &draft.sent {
                draft.records.extend(live.records_in(&sent.text));
            }
        }
        if drafts != self.keeper.saved_drafts {
            self.live.read(cx).save_drafts(drafts.clone());
            self.keeper.saved_drafts = drafts;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // The glob above also brings in a macro named `test`.
    use core::prelude::v1::test;

    #[test]
    fn a_window_opens_where_a_screen_still_shows_it() {
        let rect = |x, y, width, height| Bounds::new(point(px(x), px(y)), size(px(width), px(height)));
        let (left, right) = (rect(0., 0., 1920., 1080.), rect(1920., 0., 1280., 720.));
        let on_right = rect(2000., 50., 1100., 600.);
        assert_eq!(place(on_right, &[left, right]), Some(on_right));
        assert_eq!(place(on_right, &[left]), None, "its screen is gone");
        assert_eq!(place(rect(1000., 400., 1100., 700.), &[left]), Some(rect(820., 380., 1100., 700.)), "partly off");
        assert_eq!(place(rect(0., 0., 1920., 1080.), &[rect(0., 0., 1280., 720.)]), Some(rect(0., 0., 1280., 720.)), "a larger scale leaves less room");
    }
}
