//! One image at a time, large, over the window.
use super::{Attachments, Origin, clipboard, pictures};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::ContextMenuExt as _,
        v_flex,
    },
    *,
};
use std::{cell::Cell, sync::Arc};

/// No screen shows more, and a huge texture is slow to draw.
const MAX_EDGE: u32 = 4096;

struct Preview {
    owner: Entity<Attachments>,
    items: Vec<(SharedString, Origin)>,
    at: usize,
    image: Option<Result<Arc<RenderImage>, SharedString>>,
    loading: Task<()>,
    focus: FocusHandle,
}

pub(super) fn open(owner: Entity<Attachments>, items: Vec<(SharedString, Origin)>, at: usize, window: &mut Window, cx: &mut App) {
    if items.is_empty() {
        return;
    }
    let preview = cx.new(|cx: &mut Context<Preview>| {
        cx.on_release(|this: &mut Preview, cx| this.drop_image(cx)).detach();
        Preview { owner, items, at, image: None, loading: Task::ready(()), focus: cx.focus_handle() }
    });
    // Not while the owner is being updated, which is where the click came from.
    let first = preview.clone();
    window.defer(cx, move |_, cx| first.update(cx, |this, cx| this.go_to(at, cx)));
    let starts = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if starts.replace(false) {
            preview.read(cx).focus.clone().focus(window, cx);
        }
        let width = crate::titlebar::room(window).width * 0.92;
        dialog.title(preview.read(cx).title()).w(width).max_w(width).margin_top(crate::titlebar::room(window).height * 0.04).child(preview.clone())
    });
}

impl Preview {
    fn title(&self) -> String {
        let name = &self.items[self.at].0;
        if self.items.len() > 1 { format!("{name} ({}/{})", self.at + 1, self.items.len()) } else { name.to_string() }
    }

    fn drop_image(&mut self, cx: &mut App) {
        if let Some(Ok(image)) = self.image.take() {
            cx.drop_image(image, None);
        }
    }

    fn go_to(&mut self, at: usize, cx: &mut Context<Self>) {
        self.drop_image(cx);
        self.at = at % self.items.len();
        let bytes = self.owner.read(cx).read(self.items[self.at].1.clone(), cx);
        self.loading = cx.spawn(async move |this, cx| {
            let image = match bytes.await {
                Ok(bytes) => cx.background_spawn(async move { pictures::shown(&bytes, MAX_EDGE) }).await.map_err(|_| "This image could not be loaded.".into()),
                Err(reason) => Err(reason.into()),
            };
            let _ = this.update(cx, |this, cx| {
                this.image = Some(image);
                cx.notify();
            });
        });
        cx.notify();
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        if self.items.len() > 1 {
            self.go_to((self.at as isize + by).rem_euclid(self.items.len() as isize) as usize, cx);
        }
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        match &*event.keystroke.key {
            "left" => self.step(-1, cx),
            "right" => self.step(1, cx),
            _ => return,
        }
        cx.stop_propagation();
    }
}

/// Copy and save, for the image that `item` names when one is chosen.
pub(super) fn image_menu<E: InteractiveElement + ParentElement + Styled + IntoElement + 'static>(element: E, owner: &Entity<Attachments>, name: SharedString, origin: Origin) -> impl IntoElement + use<E> {
    let owner = owner.clone();
    element.context_menu(move |menu, _, _| {
        use gpui_kit::component::menu::PopupMenuItem;
        let (saver, copier) = (owner.clone(), owner.clone());
        let (saved, copied, name) = (origin.clone(), origin.clone(), name.clone());
        menu.item(PopupMenuItem::new("Save image").on_click(move |_, _, cx| saver.update(cx, |this, cx| this.save_file(&name, saved.clone(), cx))))
            .item(PopupMenuItem::new("Copy image").on_click(move |_, _, cx| copier.update(cx, |this, cx| this.copy_image(copied.clone(), cx))))
    })
}

impl Attachments {
    /// Puts an image on the clipboard for other apps.
    pub(super) fn copy_image(&mut self, origin: Origin, cx: &mut Context<Self>) {
        let bytes = self.read(origin, cx);
        cx.spawn(async move |this, cx| {
            let copied = match bytes.await {
                Ok(bytes) => cx.update(|cx| clipboard::copy_image(bytes, cx)).await,
                Err(reason) => Err(reason),
            };
            let _ = this.update(cx, |this, cx| match copied {
                Ok(()) => this.notify("Image copied", "", false, cx),
                Err(reason) => this.notify("Could not copy image", reason, true, cx),
            });
        })
        .detach();
    }
}

impl Render for Preview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let (name, origin) = self.items[self.at].clone();
        let height = crate::titlebar::room(window).height * 0.92 - px(120.);
        let has_image = matches!(self.image, Some(Ok(_)));
        let has_more = self.items.len() > 1;
        let step = |id: &'static str, icon: IconName, label: &'static str, by: isize, cx: &mut Context<Self>| {
            has_more.then(|| Button::new(id).ghost().icon(icon).accessibility_label(label).tooltip(label).on_click(cx.listener(move |this, _, _, cx| this.step(by, cx))))
        };
        let picture = div().id("picture").role(Role::Image).aria_label(name.clone()).flex_1().min_w_0().h_full().flex().items_center().justify_center();
        let picture = match &self.image {
            Some(Ok(image)) => picture.child(img(image.clone()).max_w_full().max_h_full().object_fit(ObjectFit::ScaleDown)),
            Some(Err(reason)) => picture.child(div().id("failure").role(Role::Alert).aria_label(reason.clone()).text_sm().text_color(colors.muted_foreground).child(reason.clone())),
            None => picture.child(div().text_sm().text_color(colors.muted_foreground).child("Loading…")),
        };
        let (saved, copied, file) = (origin.clone(), origin.clone(), name.clone());
        v_flex()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .gap_3()
            .child(
                h_flex()
                    .h(height)
                    .gap_2()
                    .children(step("previous", IconName::ChevronLeft, "Previous media", -1, cx))
                    .child(if has_image { image_menu(picture, &self.owner, name, origin).into_any_element() } else { picture.into_any_element() })
                    .children(step("next", IconName::ChevronRight, "Next media", 1, cx)),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(Button::new("copy-image").outline().small().icon(IconName::Copy).label("Copy image").disabled(!has_image).on_click(cx.listener(move |this, _, _, cx| this.owner.update(cx, |owner, cx| owner.copy_image(copied.clone(), cx)))))
                    .child(Button::new("save-image").outline().small().icon(IconName::Download).label("Save image").disabled(!has_image).on_click(cx.listener(move |this, _, _, cx| this.owner.update(cx, |owner, cx| owner.save_file(&file, saved.clone(), cx))))),
            )

    }
}
