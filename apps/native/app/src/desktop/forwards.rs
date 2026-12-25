//! Ports of other environments that programs on this computer can reach.
use crate::{live::Live, model::Link};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
        v_flex,
    },
    *,
};
use rs3_core::host::forward::Forward;
use std::cell::Cell;

struct Forwards {
    live: Entity<Live>,
    environment: Option<SharedString>,
    port: Entity<InputState>,
    is_starting: bool,
    /// What happened last, and whether it went wrong.
    said: Option<(SharedString, bool)>,
}

/// `environment` is the one to forward from, if the user has chosen it already.
pub fn open(live: &Entity<Live>, environment: Option<SharedString>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| {
        let port = cx.new(|cx| InputState::new(window, cx).placeholder("3000"));
        cx.subscribe(&port, |this: &mut Forwards, _, event, cx| if matches!(event, InputEvent::PressEnter { .. }) {
            this.start(cx);
        })
        .detach();
        cx.observe(live, |_, _, cx| cx.notify()).detach();
        Forwards { live: live.clone(), environment, port, is_starting: false, said: None }
    });
    let starts = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if starts.replace(false) {
            view.read(cx).port.focus_handle(cx).focus(window, cx);
        }
        dialog.title("Forwarded ports").w(px(520.)).on_ok(|_, _, _| false).child(view.clone())
    });
}

/// Connected environments on other machines that allow it.
fn sources(live: &Live, cx: &App) -> Vec<(SharedString, SharedString)> {
    let model = live.model.read(cx);
    model.environments.iter().filter(|known| known.link == Link::Connected && live.forward_refusal(&known.id).is_none()).map(|known| (known.id.clone(), model.name(known))).collect()
}

impl Forwards {
    /// The first one until the user picks another.
    fn chosen(&self, cx: &App) -> Option<SharedString> {
        self.environment.clone().or_else(|| sources(self.live.read(cx), cx).first().map(|(id, _)| id.clone()))
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let Some(environment) = self.chosen(cx).filter(|_| !self.is_starting) else { return };
        let port = self.port.read(cx).value().trim().parse::<u16>().ok().filter(|&port| port > 0);
        let Some(port) = port else {
            self.said = Some(("Type a port number between 1 and 65535.".into(), true));
            return cx.notify();
        };
        let refusal = self.live.read(cx).forward_refusal(&environment);
        if let Some(refusal) = refusal {
            self.said = Some((refusal.into(), true));
            return cx.notify();
        }
        (self.is_starting, self.said) = (true, None);
        let view = cx.entity().downgrade();
        self.live.update(cx, |live, cx| {
            live.forward(&environment, port, move |result, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.is_starting = false;
                    this.said = Some(match result {
                        Ok(forward) => (format!("Forwarded port {port}. Apps on this machine reach it at localhost:{}.", forward.local_port).into(), false),
                        Err(reason) => (reason.into(), true),
                    });
                    cx.notify();
                });
            }, cx)
        });
        cx.notify();
    }

    fn render_forward(&self, index: usize, forward: &Forward, cx: &mut Context<Self>) -> AnyElement {
        let model = self.live.read(cx).model.read(cx);
        let environment = model.environments.iter().find(|known| known.id == forward.environment).map(|known| model.name(known)).unwrap_or_else(|| forward.environment.clone().into());
        let address = format!("localhost:{}", forward.local_port);
        let url = format!("http://{address}");
        let text = format!("Port {} on {environment}", forward.remote_port);
        let (forward, opened) = (forward.clone(), url.clone());
        h_flex()
            .id(("forward", index))
            .role(Role::ListItem)
            .aria_label(format!("{address}, {text}"))
            .gap_2()
            .py_2()
            .child(v_flex().flex_1().min_w_0().child(div().text_sm().font_weight(FontWeight::MEDIUM).child(address)).child(div().truncate().text_xs().text_color(cx.theme().muted_foreground).child(text)))
            .child(Button::new(("open", index)).ghost().small().icon(IconName::ExternalLink).accessibility_label("Open in browser").tooltip("Open in browser").on_click(move |_, _, cx| cx.open_url(&opened)))
            .child(Button::new(("copy", index)).ghost().small().icon(IconName::Copy).accessibility_label("Copy address").tooltip("Copy address").on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(url.clone()))))
            .child(Button::new(("stop", index)).outline().small().label("Stop forwarding").on_click(cx.listener(move |this, _, _, cx| {
                this.said = None;
                this.live.read(cx).stop_forward(&forward);
            })))
            .into_any_element()
    }
}

impl Render for Forwards {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let sources = sources(self.live.read(cx), cx);
        let forwards = self.live.read(cx).forwards.clone();
        let rows: Vec<_> = forwards.iter().enumerate().map(|(index, forward)| self.render_forward(index, forward, cx)).collect();
        let picked = self.chosen(cx);
        let chosen = picked.as_ref().and_then(|id| sources.iter().find(|(known, _)| known == id)).map(|(_, name)| name.clone());
        let chosen_none = chosen.is_none();
        let view = cx.entity();
        let has_none = sources.is_empty();
        let picker = Button::new("forward-from").outline().label(chosen.unwrap_or_else(|| "Choose an environment".into())).accessibility_label("Environment").disabled(has_none).dropdown_menu(move |menu, _, _| {
            sources.iter().fold(menu, |menu, (id, name)| {
                let (view, id) = (view.clone(), id.clone());
                menu.item(PopupMenuItem::new(name.clone()).on_click(move |_, _, cx| view.update(cx, |this, cx| {
                    (this.environment, this.said) = (Some(id.clone()), None);
                    cx.notify();
                })))
            })
        });
        let help = if has_none { "No connected environment on another computer allows port forwarding." } else { "Programs on this computer then reach the port as if it were here." };
        v_flex()
            .w_full()
            .gap_4()
            .child(v_flex().id("forwards").role(Role::List).aria_label("Forwarded").children(rows))
            .child(
                v_flex()
                    .gap_2()
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).child("Forward a port"))
                    .child(h_flex().gap_2().child(div().w(px(100.)).child(Input::new(&self.port).aria_label("Port").disabled(has_none))).child(div().text_sm().child("from")).child(div().flex_1().min_w_0().child(picker)).child(Button::new("forward").primary().label(if self.is_starting { "Forwarding…" } else { "Forward" }).disabled(self.is_starting || chosen_none || has_none).on_click(cx.listener(|this, _, _, cx| this.start(cx)))))
                    .child(div().text_xs().text_color(colors.muted_foreground).child(help))
                    .children(self.said.clone().map(|(text, is_error)| div().id("forward-said").role(if is_error { Role::Alert } else { Role::Status }).aria_label(text.clone()).text_sm().text_color(if is_error { colors.danger } else { colors.foreground }).child(text))),
            )
    }
}
