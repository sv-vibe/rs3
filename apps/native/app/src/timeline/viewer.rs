//! An image at the size of the window.
use super::{
    images::{self, Images, Loaded, FULL},
    item::Picture,
};
use crate::live::Live;
use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme as _, Sizable as _, WindowExt as _, button::{Button, ButtonVariants as _}, h_flex, v_flex},
    prelude::FluentBuilder as _,
    *,
};

actions!(image_viewer, [Previous, Next]);

pub fn init(cx: &mut App) {
    crate::keys::local("ImageViewer.arrowleft", "arrowleft", "ImageViewer", Previous, cx);
    crate::keys::local("ImageViewer.arrowright", "arrowright", "ImageViewer", Next, cx);
}

struct Viewer {
    pictures: Vec<Picture>,
    at: usize,
    thread: SharedString,
    live: Entity<Live>,
    images: Images,
    focus: FocusHandle,
}

pub fn open(pictures: Vec<Picture>, at: usize, thread: SharedString, live: Entity<Live>, window: &mut Window, cx: &mut App) {
    let viewer = cx.new(|cx| Viewer { pictures, at, thread, live, images: Images::with_side(FULL), focus: cx.focus_handle() });
    let starts = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if starts.replace(false) {
            viewer.read(cx).focus.clone().focus(window, cx);
        }
        let closing = viewer.clone();
        dialog.title(viewer.read(cx).pictures[viewer.read(cx).at].name.clone()).w(crate::titlebar::room(window).width - px(64.)).margin_top(px(24.)).child(viewer.clone()).on_close(move |_, window, cx| closing.update(cx, |viewer, cx| viewer.images.clear(window, cx)))
    });
}

impl Viewer {
    fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.pictures.len() as isize;
        self.at = (self.at as isize + by).rem_euclid(count) as usize;
        cx.notify();
        // The title is the dialog's, which the window draws.
        window.refresh();
    }
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.images.next_frame();
        let picture = self.pictures[self.at].clone();
        images::load(&picture.source, &self.thread.clone(), &self.live.clone(), |this: &mut Self| &mut this.images, self, cx);
        let muted = cx.theme().muted_foreground;
        let room = crate::titlebar::room(window).height - px(200.);
        let words = |text: SharedString| div().id("image-state").role(Role::Status).aria_label(text.clone()).text_sm().text_color(muted).child(text).into_any_element();
        let shown = match self.images.get(&picture.source) {
            Some(Loaded::Ready(image)) => img(ImageSource::Render(image.clone())).id("full-image").role(Role::Image).aria_label(picture.name.clone()).max_w_full().max_h(room).object_fit(ObjectFit::ScaleDown).into_any_element(),
            Some(Loaded::Failed(reason)) => words(format!("Image unavailable. {reason}").into()),
            _ => words("Loading image".into()),
        };
        let count = self.pictures.len();
        v_flex()
            .key_context("ImageViewer")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Previous, window, cx| this.step(-1, window, cx)))
            .on_action(cx.listener(|this, _: &Next, window, cx| this.step(1, window, cx)))
            .w_full()
            .gap_3()
            .child(div().w_full().h(room).flex().items_center().justify_center().child(shown))
            .when(count > 1, |view| {
                view.child(
                    h_flex()
                        .justify_center()
                        .gap_3()
                        .child(Button::new("previous-image").ghost().small().icon(IconName::ChevronLeft).accessibility_label("Previous image").tooltip("Previous image").on_click(cx.listener(|this, _, window, cx| this.step(-1, window, cx))))
                        .child(div().text_xs().text_color(muted).child(format!("{}/{count}", self.at + 1)))
                        .child(Button::new("next-image").ghost().small().icon(IconName::ChevronRight).accessibility_label("Next image").tooltip("Next image").on_click(cx.listener(|this, _, window, cx| this.step(1, window, cx)))),
                )
            })
    }
}
