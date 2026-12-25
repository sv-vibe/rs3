//! Settings of this computer: its server, who may reach it, WSL, and taking over connections.
use super::row;
use crate::live::Live;
use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
        button::Button,
        h_flex,
        menu::{DropdownMenu as _, PopupMenuItem},
        switch::Switch,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::{
    host::{Status, electron::Electron, exposure, wsl::{self, Distro, Wsl}},
    store::{HostSettings, Via},
};

pub struct Computer {
    live: Entity<Live>,
    settings: HostSettings,
    distros: Option<Result<Vec<Distro>, String>>,
    has_electron: bool,
    is_importing: bool,
    imported: Option<Result<SharedString, SharedString>>,
}

/// Shows it in a dialog, for as long as the settings page does not.
pub fn open(live: &Entity<Live>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| Computer::new(live.clone(), window, cx));
    window.open_dialog(cx, move |dialog, _, _| dialog.title("This computer").w(px(560.)).on_ok(|_, _, _| false).child(view.clone()));
}

impl Computer {
    pub fn new(live: Entity<Live>, _: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&live, |this, _, cx| this.reload(cx)).detach();
        if wsl::is_available() {
            let work = live.read(cx).on_runtime(Box::pin(async { Wsl::new(None, None).distros().await }));
            cx.spawn(async move |this, cx| {
                let distros = work.await;
                let _ = this.update(cx, |this: &mut Self, cx| {
                    this.distros = distros;
                    cx.notify();
                });
            })
            .detach();
        }
        let mut this = Self { live, settings: HostSettings::default(), distros: None, has_electron: Electron::find().is_some(), is_importing: false, imported: None };
        this.reload(cx);
        this
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.settings = self.live.read(cx).desk.as_ref().map(|desk| desk.settings()).unwrap_or_default();
        cx.notify();
    }

    fn change(&mut self, change: impl FnOnce(&mut HostSettings) + Send + Clone + 'static, cx: &mut Context<Self>) {
        // Shows the choice at once; the file is written in the background.
        change.clone()(&mut self.settings);
        self.live.update(cx, |live, cx| live.change_host(change, cx));
        cx.notify();
    }

    fn confirm(&self, title: &'static str, text: &'static str, action: &'static str, change: impl FnOnce(&mut HostSettings) + Send + Clone + 'static, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (view, change) = (view.clone(), change.clone());
            dialog.title(title).description(text).ok_text(action).show_cancel(true).on_ok(move |_, _, cx| {
                let change = change.clone();
                view.update(cx, |this, cx| this.change(change, cx));
                true
            })
        });
    }

    fn set_network(&self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if on {
            self.confirm("Enable network access?", "Let your other devices connect to rs3 over the network. Pair devices to give them access. The server on this computer will restart.", "Restart and enable", |settings| settings.network_access = true, window, cx);
        } else {
            self.confirm("Disable network access?", "Devices connected over your local network will disconnect. The server on this computer will restart.", "Restart and disable", |settings| settings.network_access = false, window, cx);
        }
    }

    fn status(&self, cx: &App) -> String {
        let live = self.live.read(cx);
        let Some(desk) = &live.desk else { return "Your connections could not be read.".into() };
        if !desk.has_server() {
            return "This build of rs3 comes without a server.".into();
        }
        match live.local_status() {
            _ if !self.settings.local_environment => "Off. Threads on this computer stay saved.".into(),
            Some(Status::Failing(trouble)) => trouble.reason.clone(),
            Some(Status::Upgrading(progress)) => crate::live::upgrading(progress),
            Some(_) => "Starting…".into(),
            None => "Runs while rs3 is open.".into(),
        }
    }

    fn import(&mut self, cx: &mut Context<Self>) {
        (self.is_importing, self.imported) = (true, None);
        let view = cx.entity().downgrade();
        self.live.update(cx, |live, cx| {
            live.import(move |result, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.is_importing = false;
                    this.imported = Some(match result {
                        Ok(0) => Ok("Your settings came over. There were no new connections.".into()),
                        Ok(1) => Ok("Added 1 connection. If it asks you to, pair it again.".into()),
                        Ok(count) => Ok(format!("Added {count} connections. Pair those again that ask you to.").into()),
                        Err(reason) => Err(reason.into()),
                    });
                    cx.notify();
                });
            }, cx)
        });
        cx.notify();
    }

    fn render_wsl(&self, cx: &mut Context<Self>) -> Option<Div> {
        let is_available = wsl::is_available();
        let wsl = &self.settings.wsl;
        if !is_available && !wsl.enabled {
            return None;
        }
        if !is_available {
            let off = Button::new("wsl-off").outline().small().label("Switch to Windows").on_click(cx.listener(|this, _, _, cx| this.change(|settings| settings.wsl.enabled = false, cx)));
            return Some(row("WSL backend", "WSL is unavailable, so Windows is running instead. Turn WSL off to clear this preference.", off, cx));
        }
        let distros: Vec<Distro> = self.distros.iter().flatten().flatten().cloned().collect();
        let text = match &self.distros {
            Some(Err(error)) => format!("Couldn't load the WSL distributions: {error}"),
            _ => "Run the selected WSL distro alongside Windows. Projects remain on their current filesystem.".into(),
        };
        let chosen = wsl.distro.clone().unwrap_or_else(|| "Default distro".into());
        let view = cx.entity();
        let current = wsl.distro.clone();
        let picker = Button::new("wsl-distro").outline().small().label(chosen).disabled(distros.is_empty()).accessibility_label("WSL distro").dropdown_menu(move |menu, _, _| {
            let choice = |label: String, distro: Option<String>| {
                let (view, is_current) = (view.clone(), distro == current);
                PopupMenuItem::new(label).checked(is_current).on_click(move |_, window, cx| {
                    let distro = distro.clone();
                    view.update(cx, |this, cx| {
                        if !this.settings.wsl.enabled {
                            return this.change(move |settings| settings.wsl.distro = distro, cx);
                        }
                        this.confirm("Switch WSL distro?", "rs3 will restart the WSL backend on the new distro. Sessions still running on the current distro will be interrupted.", "Switch distro", move |settings| settings.wsl.distro = distro, window, cx);
                    });
                })
            };
            let menu = menu.item(choice("Default distro".into(), None));
            distros.iter().fold(menu, |menu, distro| menu.item(choice(format!("{}{}", distro.name, if distro.is_default { " (default)" } else { "" }), Some(distro.name.clone()))))
        });
        let switch = Switch::new("wsl").checked(wsl.enabled).accessibility_label("WSL backend").on_click(cx.listener(|this, on: &bool, window, cx| {
            if *on {
                return this.change(|settings| settings.wsl.enabled = true, cx);
            }
            this.confirm("Disable WSL backend?", "The WSL backend will stop. Threads and projects opened against WSL stay safe inside the distro, but they'll be unavailable until you turn it on again.", "Disable WSL", |settings| (settings.wsl.enabled, settings.wsl.only) = (false, false), window, cx);
        }));
        let only = Switch::new("wsl-only").checked(wsl.only).accessibility_label("Run WSL only").on_click(cx.listener(|this, on: &bool, _, cx| {
            let on = *on;
            this.change(move |settings| settings.wsl.only = on, cx);
        }));
        Some(v_flex().child(row("WSL backend", text, h_flex().gap_3().child(picker).child(switch), cx)).when(wsl.enabled, |rows| rows.child(row("WSL only", "Run only the WSL backend.", only, cx))))
    }
}

impl Render for Computer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let desk = self.live.read(cx).desk.clone();
        let has_server = desk.as_ref().is_some_and(|desk| desk.has_server());
        let on = self.settings.local_environment;
        let local = Switch::new("local").checked(on && has_server).disabled(!has_server).accessibility_label("Local environment").on_click(cx.listener(|this, on: &bool, window, cx| {
            if *on {
                return this.change(|settings| settings.local_environment = true, cx);
            }
            this.confirm("Turn off the local environment?", "The server on this computer stops, and so do its running agents. Your threads stay saved here.", "Turn off", |settings| settings.local_environment = false, window, cx);
        }));
        let address = desk.as_ref().and_then(|desk| desk.network_address());
        let network = Switch::new("network").checked(self.settings.network_access).disabled(!has_server || !on || (!self.settings.network_access && exposure::network_host().is_none())).accessibility_label("Enable network access").on_click(cx.listener(|this, on: &bool, window, cx| this.set_network(*on, window, cx)));
        let network_text = match &address {
            Some(address) => format!("Reachable at {address}"),
            None if self.settings.network_access => "Exposed on all interfaces.".into(),
            None if exposure::network_host().is_none() => "Only this machine can connect. It is on no network now.".into(),
            None => "Only this machine can connect.".into(),
        };
        let is_failing = matches!(self.live.read(cx).local_status(), Some(Status::Failing(_)));
        let live = self.live.clone();
        let log = desk.map(|desk| desk.log()).filter(|log| log.exists());
        v_flex()
            .w_full()
            .child(row("Local environment", self.status(cx), local, cx))
            .when(is_failing && on, |rows| rows.child(h_flex().pb_3().child(Button::new("local-details").outline().small().label("Show details").on_click(move |_, window, cx| super::details(&live, window, cx)))))
            .child(row("Network access", network_text, h_flex().gap_3().children(address.map(|address| super::copy_button("copy-address", "Copy address", address).small())).child(network), cx))
            .children(self.render_wsl(cx))
            .when(self.has_electron, |rows| {
                let import = Button::new("import").outline().small().label(if self.is_importing { "Importing…" } else { "Import" }).disabled(self.is_importing).on_click(cx.listener(|this, _, _, cx| this.import(cx)));
                let text = "Copy the connections and settings of the other rs3 app on this computer. Nothing changes there.";
                rows.child(row("Import from the rs3 desktop app", text, import, cx)).children(self.imported.clone().map(|result| {
                    let (text, color) = match result {
                        Ok(text) => (text, colors.muted_foreground),
                        Err(text) => (text, colors.danger),
                    };
                    div().id("imported").role(Role::Status).aria_label(text.clone()).pb_3().text_xs().text_color(color).child(text)
                }))
            })
            .when_some(log, |rows, log| rows.child(row("Server log", log.display().to_string(), Button::new("open-log").outline().small().label("Open").on_click(move |_, _, cx| super::open_path(log.clone(), cx)), cx)))
    }
}

/// Whether an environment is this computer's own.
pub fn is_local(via: Option<&Via>) -> bool {
    matches!(via, Some(Via::Local | Via::Wsl { .. }))
}
