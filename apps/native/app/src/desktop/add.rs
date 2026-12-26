//! Adds an environment, by its pairing link or over SSH.
use crate::{
    live::{Event, Live},
    pairing::Pairing,
};
use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        tab::{Tab, TabBar},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::{
    host::ssh::{self, Host, SshTarget},
    store::Via,
};

const SHOWN: usize = 8;

pub struct AddEnvironment {
    live: Entity<Live>,
    pairing: Entity<Pairing>,
    over_ssh: bool,
    host: Entity<InputState>,
    username: Entity<InputState>,
    port: Entity<InputState>,
    /// `None` while they are read.
    hosts: Option<Result<Vec<Host>, String>>,
    is_adding: bool,
    error: Option<SharedString>,
}

impl AddEnvironment {
    pub fn new(live: Entity<Live>, pairing: Entity<Pairing>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut input = |placeholder: &'static str| cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let (host, username, port) = (input("Search hosts or type devbox"), input("root"), input("22"));
        for field in [&host, &username, &port] {
            cx.subscribe_in(field, window, |this, _, event, _, cx| match event {
                InputEvent::PressEnter { .. } => this.submit(cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            })
            .detach();
        }
        cx.subscribe_in(&live, window, |this, _, event, window, cx| match event {
            Event::Paired if this.is_adding => {
                this.is_adding = false;
                window.close_all_dialogs(cx);
                cx.notify();
            }
            Event::PairingFailed(reason) if this.is_adding => {
                (this.is_adding, this.error) = (false, Some(reason.clone()));
                cx.notify();
            }
            _ => {}
        })
        .detach();
        Self { live, pairing, over_ssh: false, host, username, port, hosts: None, is_adding: false, error: None }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        let field = if self.over_ssh { self.host.clone() } else { self.pairing.read(cx).link.clone() };
        field.focus_handle(cx).focus(window, cx);
    }

    fn choose(&mut self, over_ssh: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.over_ssh = over_ssh;
        self.error = None;
        if over_ssh {
            // Reads the files each time: they may have changed.
            let read = cx.background_spawn(async { ssh::hosts(&dirs::home_dir().unwrap_or_default()).map_err(|error| format!("Your SSH hosts could not be read: {error}")) });
            cx.spawn(async move |this, cx| {
                let hosts = read.await;
                let _ = this.update(cx, |this, cx| {
                    this.hosts = Some(hosts);
                    cx.notify();
                });
            })
            .detach();
        }
        self.focus(window, cx);
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let [host, username, port] = [&self.host, &self.username, &self.port].map(|field| field.read(cx).value());
        match SshTarget::parse(&host, &username, &port) {
            Ok(target) => self.connect(target, cx),
            Err(error) => {
                self.error = Some(error.into());
                cx.notify();
            }
        }
    }

    fn connect(&mut self, target: SshTarget, cx: &mut Context<Self>) {
        if self.is_adding {
            return;
        }
        (self.is_adding, self.error) = (true, None);
        self.live.update(cx, |live, cx| live.add_ssh(target, cx));
        cx.notify();
    }

    /// Hosts that are not saved yet.
    fn unsaved(&self, cx: &App) -> Vec<Host> {
        let live = self.live.read(cx);
        let saved: Vec<SshTarget> = live.model.read(cx).environments.iter().filter_map(|known| if let Some(Via::Ssh(target)) = live.via(&known.id) { Some(target) } else { None }).collect();
        let hosts = self.hosts.iter().flatten().flatten();
        hosts.filter(|host| !saved.iter().any(|target| target.alias == host.alias && (!host.is_visited || target.port == host.port))).cloned().collect()
    }

    fn suggestions(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let note = |text: String| Some(div().text_xs().text_color(muted).child(text).into_any_element());
        if self.hosts.is_none() {
            return note("Loading hosts…".into());
        }
        let hosts = self.unsaved(cx);
        if hosts.is_empty() {
            return None;
        }
        let typed = self.host.read(cx).value();
        let found = ssh::matching(&hosts, &typed);
        // Everything typed out is no search any more.
        if found.is_empty() || matches!(&found[..], [only] if only.alias == typed.trim()) {
            return (found.is_empty() && !typed.contains(['@', ':', '.'])).then(|| note(format!("No hosts match “{}”.", typed.trim())))?;
        }
        let rest = found.len().saturating_sub(SHOWN);
        let rows = found.into_iter().take(SHOWN).enumerate().map(|(index, host)| {
            let (host, address) = (host.clone(), host.to_string());
            let name = if address == host.alias { host.alias.clone() } else { format!("{}, {address}", host.alias) };
            Button::new(("ssh-host", index)).ghost().small().w_full().justify_start().disabled(self.is_adding).accessibility_label(name).child(
                h_flex().w_full().gap_2().child(div().font_weight(FontWeight::MEDIUM).child(host.alias.clone())).when(address != host.alias, |row| row.child(div().text_xs().text_color(muted).child(address))),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.host.update(cx, |field, cx| field.set_value(host.alias.clone(), window, cx));
                this.port.update(cx, |field, cx| field.set_value(host.port.map(|port| port.to_string()).unwrap_or_default(), window, cx));
                let username = this.username.read(cx).value();
                match SshTarget::parse(&host.alias, &username, &host.port.map(|port| port.to_string()).unwrap_or_default()) {
                    Ok(target) => this.connect(target, cx),
                    Err(error) => this.error = Some(error.into()),
                }
            }))
        });
        let rows: Vec<_> = rows.collect();
        Some(v_flex().id("ssh-hosts").role(Role::Group).aria_label("SSH hosts").w_full().children(rows).when(rest > 0, |list| list.child(div().px_2().text_xs().text_color(muted).child(format!("{rest} more. Type to search.")))).into_any_element())
    }

    fn render_ssh(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let label = |text: &'static str| div().text_xs().font_weight(FontWeight::MEDIUM).child(text);
        let suggestions = self.suggestions(cx);
        v_flex()
            .w_full()
            .gap_3()
            .child(div().text_sm().text_color(colors.muted_foreground).child("Use local SSH config, agent, and tunnels for the backend."))
            .child(v_flex().gap_1().child(label("SSH host or alias")).child(Input::new(&self.host).aria_label("SSH host or alias").disabled(self.is_adding)))
            .children(suggestions)
            .child(
                h_flex()
                    .gap_3()
                    .child(v_flex().flex_1().gap_1().child(label("Username")).child(Input::new(&self.username).aria_label("Username").disabled(self.is_adding)))
                    .child(v_flex().w(px(110.)).gap_1().child(label("Port")).child(Input::new(&self.port).aria_label("Port").disabled(self.is_adding))),
            )
            .children(self.error.clone().map(|error| div().id("ssh-error").role(Role::Alert).aria_label(error.clone()).max_h(px(200.)).overflow_y_scroll().text_sm().text_color(colors.danger).child(error)))
            .when(self.is_adding, |form| form.child(div().id("ssh-note").role(Role::Status).aria_label("Connecting").text_xs().text_color(colors.muted_foreground).child("Starting rs3 on that computer. The first time, this also installs it there, which can take a few minutes.")))
            .child(Button::new("add-ssh").primary().label(if self.is_adding { "Adding…" } else { "Add environment" }).disabled(self.is_adding).on_click(cx.listener(|this, _, _, cx| this.submit(cx))))
    }
}

impl Render for AddEnvironment {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w_full()
            .gap_4()
            .child(div().text_sm().text_color(cx.theme().muted_foreground).child("Pair another environment to this client."))
            .child(
                TabBar::new("add-mode")
                    .segmented()
                    .selected_index(self.over_ssh as usize)
                    .child(Tab::new().label("Remote link"))
                    .child(Tab::new().label("SSH"))
                    .on_click(cx.listener(|this, index: &usize, window, cx| this.choose(*index == 1, window, cx))),
            )
            .map(|form| if self.over_ssh { form.child(self.render_ssh(cx)) } else { form.child(self.pairing.clone()) })
    }
}
