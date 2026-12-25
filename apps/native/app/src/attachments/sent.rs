//! The attachments of a sent message, and opening and saving them.
use super::{
    Attachments, Origin,
    kinds::{self, may_open, safe_name, sent_size_label},
    pictures, preview,
    transfer::{self, Source},
};
use crate::{model::Attachment, theme::look};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

/// Enough for a sharp picture on a dense screen.
const EDGE: u32 = 640;
const LONE_HEIGHT: f32 = 192.;
const PAIR_HEIGHT: f32 = 120.;
pub const WIDTH: f32 = 320.;
/// Pictures kept after they scroll away.
const KEPT: usize = 40;

enum Picture {
    Loading,
    Ready(Arc<RenderImage>),
    Failed,
}

/// Pictures of sent images, by thread and attachment.
#[derive(Default)]
pub struct Pictures(HashMap<(SharedString, SharedString), (Picture, Instant)>);

impl Pictures {
    /// Forgets what could not be loaded, so it is tried again. True if there was any.
    pub(super) fn retry_failed(&mut self) -> bool {
        let before = self.0.len();
        self.0.retain(|_, (picture, _)| !matches!(picture, Picture::Failed));
        self.0.len() != before
    }
}

impl Attachment {
    /// Whether it can be shown as a picture: older messages hold some photos as plain files.
    pub fn is_picture(&self) -> bool {
        self.is_image || matches!(&*self.mime, "image/png" | "image/jpeg" | "image/gif" | "image/webp")
    }

    fn label(&self) -> SharedString {
        if self.is_paste { "Pasted text".into() } else { self.name.clone() }
    }
}

/// The attachments of a message in `thread`. Its height does not change when pictures arrive.
/// Redraw it when `owner` notifies.
pub fn view(files: &[Attachment], thread: &SharedString, owner: &Entity<Attachments>, cx: &mut App) -> AnyElement {
    let (images, others): (Vec<_>, Vec<_>) = files.iter().cloned().partition(Attachment::is_picture);
    let is_lone = images.len() == 1;
    let tiles: Vec<_> = (0..images.len()).map(|at| tile(&images, at, is_lone, thread, owner, cx)).collect();
    let cards: Vec<_> = others.iter().map(|file| card(file, thread, owner, cx)).collect();
    v_flex()
        .id("sent-attachments")
        .role(Role::List)
        .aria_label("Attachments")
        .w_full()
        .items_end()
        .gap_1()
        .when(!tiles.is_empty(), |view| view.child(h_flex().flex_wrap().justify_end().w(px(WIDTH)).max_w_full().gap_1().children(tiles)))
        .children(cards)
        .into_any_element()
}

fn tile(images: &[Attachment], at: usize, is_lone: bool, thread: &SharedString, owner: &Entity<Attachments>, cx: &mut App) -> impl IntoElement + use<> {
    let file = &images[at];
    let picture = owner.update(cx, |this, cx| this.picture(thread, file, cx));
    let colors = cx.theme().colors;
    let items: Vec<_> = images.iter().map(|file| (file.name.clone(), Origin::Sent { thread: thread.clone(), file: file.clone() })).collect();
    let origin = items[at].1.clone();
    let opener = owner.clone();
    let frame = div()
        .id(ElementId::Name(format!("sent-{}", file.id).into()))
        .role(Role::Button)
        .aria_label(format!("Preview {}", file.name))
        .tab_index(0)
        .flex_none()
        .max_w_full()
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .rounded(px(if is_lone { 16. } else { 8. }))
        .border_1()
        .border_color(colors.border)
        .focus_visible(|frame| frame.border_color(colors.ring))
        .cursor_pointer()
        .h(px(if is_lone { LONE_HEIGHT } else { PAIR_HEIGHT }))
        .when(!is_lone, |frame| frame.w(px((WIDTH - 4.) / 2.)))
        .on_click(move |_, window, cx| preview::open(opener.clone(), items.clone(), at, window, cx));
    let frame = match picture {
        Some(Ok(image)) => {
            let size = image.size(0);
            let ratio = size.width.0 as f32 / size.height.0.max(1) as f32;
            let shown = img(image).size_full().rounded(px(if is_lone { 15. } else { 7. })).object_fit(if is_lone { ObjectFit::Contain } else { ObjectFit::Cover });
            frame.when(is_lone, |frame| frame.w(px((LONE_HEIGHT * ratio).clamp(24., WIDTH)))).child(shown)
        }
        other => {
            let icon = if other.is_some() { IconName::TriangleAlert } else { IconName::Image };
            frame.when(is_lone, |frame| frame.w(px(256.))).bg(colors.muted).child(Icon::new(icon).size_5().text_color(colors.muted_foreground))
        }
    };
    preview::image_menu(frame, owner, file.name.clone(), origin)
}

fn card(file: &Attachment, thread: &SharedString, owner: &Entity<Attachments>, cx: &mut App) -> impl IntoElement + use<> {
    let (colors, label) = (cx.theme().colors, file.label());
    let office = crate::office::is_office(&file.name).then(|| crate::office::label(&file.name, cx));
    let extension = match kinds::extension(&file.name) {
        extension if extension.is_empty() || extension.len() > 8 || !extension.chars().all(|c| c.is_ascii_alphanumeric()) => "File".into(),
        extension => extension.to_uppercase(),
    };
    let size = sent_size_label(file.size);
    let note = if file.is_paste { size } else { format!("{extension} · {size}") };
    let opens = may_open(&file.name);
    let action = |owner: Entity<Attachments>, opens: bool| {
        let (thread, file) = (thread.clone(), file.clone());
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            owner.update(cx, |this, cx| {
                let origin = Origin::Sent { thread: thread.clone(), file: file.clone() };
                if opens { this.open_file(&file.name, origin, cx) } else { this.save_file(&file.name, origin, cx) }
            })
        }
    };
    let mut card = h_flex()
        .id(ElementId::Name(format!("sent-{}", file.id).into()))
        .role(Role::ListItem)
        .aria_label(format!("{label}, {note}"))
        .w(px(256.))
        .max_w_full()
        .gap_1()
        .py_2()
        .pl_2()
        .pr_1()
        .rounded(px(16.))
        .bg(look(cx).message)
        .child(
            h_flex()
                .id("open")
                .role(Role::Button)
                .aria_label(if opens { format!("Open {label}") } else { format!("Download {label}") })
                .tab_index(0)
                .flex_1()
                .min_w_0()
                .gap_3()
                .rounded(px(12.))
                .border_1()
                .border_color(transparent_black())
                .focus_visible(|button| button.border_color(colors.ring))
                .cursor_pointer()
                .on_click(action(owner.clone(), opens))
                .child(div().flex_none().size(px(36.)).flex().items_center().justify_center().rounded(px(8.)).bg(colors.background.opacity(0.6)).child(Icon::new(if file.is_paste { IconName::FileText } else { IconName::File }).size_4()))
                .child(v_flex().flex_1().min_w_0().child(div().truncate().text_sm().font_weight(FontWeight::MEDIUM).child(label.clone())).child(div().text_xs().text_color(colors.muted_foreground).child(note))),
        );
    if let Some(label) = office {
        let (owner, thread, file) = (owner.clone(), thread.clone(), file.clone());
        let name = file.name.clone();
        card = card.child(
            Button::new("open-office")
                .ghost()
                .xsmall()
                .icon(IconName::ExternalLink)
                .accessibility_label(label.clone())
                .tooltip(label)
                .on_click(move |_, window, cx| {
                    let (owner, thread, file, name) = (owner.clone(), thread.clone(), file.clone(), name.clone());
                    let title = name.clone();
                    crate::office::confirm(&title, window, cx, move |_, cx| {
                        owner.update(cx, |this, cx| this.open_file(&name, Origin::Sent { thread, file }, cx));
                    });
                }),
        );
    }
    card.child(Button::new("download").ghost().xsmall().icon(IconName::Download).accessibility_label(format!("Download {label}")).tooltip(format!("Download {label}")).on_click(action(owner.clone(), false)))
}

impl Attachments {
    /// A sent image, which loads on the first call.
    fn picture(&mut self, thread: &SharedString, file: &Attachment, cx: &mut Context<Self>) -> Option<Result<Arc<RenderImage>, ()>> {
        let key = (thread.clone(), file.id.clone());
        if let Some((picture, used)) = self.pictures.0.get_mut(&key) {
            *used = Instant::now();
            return match picture {
                Picture::Loading => None,
                Picture::Ready(image) => Some(Ok(image.clone())),
                Picture::Failed => Some(Err(())),
            };
        }
        self.evict(cx);
        self.pictures.0.insert(key.clone(), (Picture::Loading, Instant::now()));
        let bytes = self.read(Origin::Sent { thread: thread.clone(), file: file.clone() }, cx);
        cx.spawn(async move |this, cx| {
            let image = match bytes.await {
                Ok(bytes) => cx.background_spawn(async move { pictures::shown(&bytes, EDGE).ok() }).await,
                Err(_) => None,
            };
            let _ = this.update(cx, |this, cx| {
                this.pictures.0.insert(key, (image.map_or(Picture::Failed, Picture::Ready), Instant::now()));
                cx.notify();
            });
        })
        .detach();
        None
    }

    /// Drops the pictures that were not drawn for the longest time.
    fn evict(&mut self, cx: &mut Context<Self>) {
        let mut old: Vec<_> = self.pictures.0.iter().filter(|(_, (_, used))| used.elapsed() > Duration::from_secs(20)).map(|(key, (_, used))| (*used, key.clone())).collect();
        old.sort();
        let surplus = (self.pictures.0.len() + 1).saturating_sub(KEPT);
        for (_, key) in old.into_iter().take(surplus) {
            if let Some((Picture::Ready(image), _)) = self.pictures.0.remove(&key) {
                cx.drop_image(image, None);
            }
        }
    }

    /// Asks where to put a file and writes it there.
    pub(super) fn save_file(&mut self, name: &str, origin: Origin, cx: &mut Context<Self>) {
        let name = safe_name(name);
        let folder = downloads();
        let chosen = cx.prompt_for_new_path(&folder, Some(&name));
        cx.spawn(async move |this, cx| {
            let target = match chosen.await {
                Ok(Ok(Some(target))) => target,
                // No dialog on this system; a new file beside the user's other downloads is the next best.
                Ok(Err(_)) => unused(&folder, &name),
                _ => return,
            };
            let _ = this.update(cx, |this, cx| {
                this.write(origin, target, false, |this, result, cx| match result {
                    Ok(path) => this.notify("File saved", path.display().to_string(), false, cx),
                    Err(reason) => this.notify("Could not save file", reason, true, cx),
                }, cx);
            });
        })
        .detach();
    }

    /// Opens a file in the system's app for it, from a copy of its own.
    fn open_file(&mut self, name: &str, origin: Origin, cx: &mut Context<Self>) {
        let name = safe_name(name);
        let ext = crate::office::extension(&name);
        let store = self.store.clone();
        let (readonly, environment) = match &origin {
            Origin::Sent { thread, .. } => {
                let environment = crate::model::split(thread).0;
                let readonly = !self.live.read(cx).environment_is_local(environment);
                let label = self.model.read(cx).environment(thread).map(|known| known.label.to_string()).unwrap_or_else(|| environment.to_owned());
                (readonly, label)
            }
            Origin::Draft { .. } => (false, String::new()),
        };
        // Only Office types are looked up; the system decides about the rest.
        let is_office = crate::office::is_office(&name);
        self.off_thread(move || !is_office || crate::office::lookup_once(&ext).is_some(), move |this, has_app, cx| {
            if has_app != Some(true) {
                return this.notify("Could not open file", "No app is set to open this type of file.", true, cx);
            }
            let prepare_name = name.clone();
            let prepare = move || {
                let target = store?.drafts.opened(&prepare_name).ok()?;
                Some(target)
            };
            let environment = environment.clone();
            this.off_thread(prepare, move |this, target, cx| {
                let Some(target) = target.flatten() else { return this.notify("Could not open file", "The disk could not be written.", true, cx) };
                let then = move |this: &mut Self, result: Result<PathBuf, String>, cx: &mut Context<Self>| match result {
                    Ok(path) => {
                        if readonly {
                            this.notify("Opened a read-only copy", format!("Changes are not saved back to {environment}."), false, cx);
                        }
                        cx.open_with_system(&path);
                    }
                    Err(reason) => this.notify("Could not open file", reason, true, cx),
                };
                this.write(origin, target, readonly, then, cx);
            }, cx);
        }, cx);
    }

    /// Opens the user's own file, or shows where it is if opening it could run something.
    pub(super) fn open_draft_file(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, entry)) = self.entry(id) else { return };
        let (name, source, size) = (entry.name.clone(), entry.source.clone(), entry.size);
        if crate::office::is_office(&name) {
            match source {
                Source::Original { path, .. } | Source::Copy { path, .. } => {
                    let title = name.clone();
                    crate::office::confirm(&title, window, cx, move |window, cx| crate::office::open_local(name.to_string(), path, window, cx));
                }
                source => {
                    let owner = cx.entity();
                    let office_name = name.clone();
                    crate::office::confirm(&name, window, cx, move |_, cx| {
                        let (owner, name, source) = (owner.clone(), office_name.clone(), source.clone());
                        owner.update(cx, |this, cx| this.open_file(&name, Origin::Draft { source, size }, cx));
                    });
                }
            }
            return;
        }
        match source {
            Source::Original { path, .. } if may_open(&name) => cx.open_with_system(&path),
            Source::Original { path, .. } => cx.reveal_path(&path),
            source => self.open_file(&name, Origin::Draft { source, size }, cx),
        }
    }

    fn write(&mut self, origin: Origin, target: PathBuf, readonly: bool, then: impl FnOnce(&mut Self, Result<PathBuf, String>, &mut Context<Self>) + 'static, cx: &mut Context<Self>) {
        let then = move |this: &mut Self, result: Option<Result<PathBuf, String>>, cx: &mut Context<Self>| then(this, result.unwrap_or(Err("The file could not be written.".into())), cx);
        match origin {
            Origin::Draft { source, size } => {
                let work = move || {
                    let bytes = source.read(size, u64::MAX).ok_or("Original file is no longer available")?;
                    std::fs::write(&target, bytes).map_err(|error| error.to_string())?;
                    Ok(target)
                };
                self.off_thread(work, then, cx);
            }
            Origin::Sent { thread, file } => {
                let Some(server) = self.server(&thread, cx).filter(|_| self.is_connected(&thread, cx)) else { return then(self, Some(Err("Reconnect to this environment and try again.".into())), cx) };
                let work = async move {
                    transfer::download(server, file.id.to_string(), file.name.to_string(), file.mime.to_string(), target.clone()).await?;
                    crate::office::mark_foreign(&target);
                    if readonly {
                        crate::office::make_read_only(&target);
                    }
                    Ok(target)
                };
                self.ask(work, then, cx);
            }
        }
    }
}

fn downloads() -> PathBuf {
    let home = std::env::home_dir().unwrap_or_default();
    let folder = home.join("Downloads");
    if folder.is_dir() { folder } else { home }
}

fn unused(folder: &Path, name: &str) -> PathBuf {
    let (stem, extension) = name.rsplit_once('.').map_or((name, String::new()), |(stem, extension)| (stem, format!(".{extension}")));
    let names = std::iter::once(name.to_owned()).chain((1..).map(|count| format!("{stem} ({count}){extension}")));
    names.map(|name| folder.join(name)).find(|path| !path.exists()).unwrap_or_default()
}
