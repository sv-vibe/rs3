//! The form that pairs this device with an environment.
use crate::live::{Event, Live};
use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    *,
};

pub struct Pairing {
    live: Entity<Live>,
    pub link: Entity<InputState>,
    is_pairing: bool,
    error: Option<SharedString>,
}

impl Pairing {
    pub fn new(live: Entity<Live>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let link = cx.new(|cx| InputState::new(window, cx).placeholder("http://host:3773/pair#token=…"));
        cx.subscribe_in(&link, window, |this, _, event, _, cx| if matches!(event, InputEvent::PressEnter { .. }) {
            this.submit(cx);
        })
        .detach();
        cx.subscribe_in(&live, window, |this, _, event, window, cx| match event {
            Event::Paired if this.is_pairing => {
                this.is_pairing = false;
                this.link.update(cx, |link, cx| link.set_value("", window, cx));
                window.close_all_dialogs(cx);
                cx.notify();
            }
            Event::PairingFailed(reason) => {
                (this.is_pairing, this.error) = (false, Some(reason.clone()));
                cx.notify();
            }
            _ => {}
        })
        .detach();
        Pairing { live, link, is_pairing: false, error: None }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let link = self.link.read(cx).value().trim().to_owned();
        if link.is_empty() || self.is_pairing {
            return;
        }
        (self.is_pairing, self.error) = (true, None);
        self.live.update(cx, |live, cx| live.pair(link, cx));
        cx.notify();
    }
}

impl Render for Pairing {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        v_flex()
            .w_full()
            .gap_2()
            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child("Pairing URL"))
            .child(Input::new(&self.link).aria_label("Pairing URL").disabled(self.is_pairing))
            .child(div().text_xs().text_color(colors.muted_foreground).child("Run “rs3 pair” on that computer to get one."))
            .children(self.error.clone().map(|error| div().id("pairing-error").role(Role::Alert).aria_label(error.clone()).text_sm().text_color(colors.danger).child(error)))
            .child(
                Button::new("pair").primary().mt_2().label(if self.is_pairing { "Adding…" } else { "Add environment" }).disabled(self.is_pairing).on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
            )
    }
}
