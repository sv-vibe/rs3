//! Banners over the desktop's D-Bus service. gpui's own cannot take one back and keeps a thread for
//! each, so this one task does it all.
use super::{Banner, Click, Clicks};
use futures::{FutureExt as _, StreamExt as _, channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded}, pin_mut, select};
use gpui_kit::{App, BackgroundExecutor, SharedString, Task, Window};
use raw_window_handle::{HasDisplayHandle as _, RawDisplayHandle, RawWindowHandle};
use std::{collections::HashMap, time::{Duration, Instant}};
use wayland_client::{Connection as Wayland, Proxy as _, QueueHandle, backend::{Backend, ObjectId}, globals::{GlobalListContents, registry_queue_init}, protocol::{wl_registry, wl_surface::WlSurface}};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;
use zbus::{Connection, Proxy, proxy::SignalStream, Variant};

/// The name of the desktop file, and of the window.
const DESKTOP_ENTRY: &str = "rs3";
const ANSWER: Duration = Duration::from_secs(5);
/// How long a service that hung is left alone.
const REST: Duration = Duration::from_secs(60);

enum Command {
    Show(Banner),
    Close(SharedString),
    Badge(usize),
}

pub struct System {
    commands: UnboundedSender<Command>,
    _task: Task<()>,
}

impl System {
    pub fn new(clicks: Clicks, cx: &mut App) -> Self {
        let (commands, incoming) = unbounded();
        let executor = cx.background_executor().clone();
        let desk = Desk { clicks, executor: executor.clone(), service: None, shown: HashMap::new(), rests_until: None, has_complained: false };
        Self { commands, _task: executor.spawn(desk.run(incoming)) }
    }

    fn tell(&self, command: Command) {
        let _ = self.commands.unbounded_send(command);
    }

    pub fn show(&self, banner: Banner, _: &App) {
        self.tell(Command::Show(banner));
    }

    pub fn close(&self, thread: &SharedString, _: &App) {
        self.tell(Command::Close(thread.clone()));
    }

    pub fn badge(&self, count: usize, _: &Window) {
        self.tell(Command::Badge(count));
    }
}

/// A connection to the session's bus.
struct Service {
    bus: Connection,
    notifications: Proxy<'static>,
    signals: SignalStream<'static>,
    reads_markup: bool,
}

struct Desk {
    clicks: Clicks,
    executor: BackgroundExecutor,
    /// Kept from the first banner on.
    service: Option<Service>,
    shown: HashMap<SharedString, (u32, Option<String>)>,
    rests_until: Option<Instant>,
    /// One line in the log is enough for a desktop without the service.
    has_complained: bool,
}

impl Desk {
    async fn run(mut self, mut commands: UnboundedReceiver<Command>) {
        loop {
            let signal = async {
                match &mut self.service {
                    Some(service) => service.signals.next().await,
                    None => std::future::pending().await,
                }
            }
            .fuse();
            pin_mut!(signal);
            let command = select! {
                signal = signal => match signal {
                    Some(signal) => { self.hear(&signal); continue; }
                    // The bus went away.
                    None => { self.service = None; self.shown.clear(); continue; }
                },
                command = commands.next() => command,
            };
            let Some(command) = command else { return };
            let is_banner = matches!(command, Command::Show(_));
            // Without a service there is nothing to close, and no reason to look for one.
            if self.service.is_none() && !is_banner || self.rests_until.is_some_and(|until| Instant::now() < until) {
                continue;
            }
            let limit = self.executor.timer(ANSWER).fuse();
            let work = self.carry_out(command).fuse();
            let result = {
                pin_mut!(limit, work);
                select! { result = work => Some(result), _ = limit => None }
            };
            let error = match result {
                Some(Ok(())) => { self.has_complained &= !is_banner; continue; }
                Some(Err(error)) => error.to_string(),
                None => {
                    self.rests_until = Some(Instant::now() + REST);
                    "no answer".into()
                }
            };
            if !std::mem::replace(&mut self.has_complained, true) {
                eprintln!("the desktop shows no notifications: {error}");
            }
        }
    }

    async fn carry_out(&mut self, command: Command) -> zbus::Result<()> {
        if self.service.is_none() {
            self.service = Some(Service::connect().await?);
        }
        let Some(service) = &self.service else { return Ok(()) };
        match command {
            Command::Show(banner) => {
                let body = if service.reads_markup { banner.body.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") } else { banner.body.to_string() };
                let replaces = self.shown.get(&banner.thread).map_or(0, |(id, _)| *id);
                let hints = HashMap::from([("desktop-entry", Variant::from(DESKTOP_ENTRY)), ("suppress-sound", Variant::from(true))]);
                let id: u32 = service.notifications.call("Notify", &("rs3", replaces, "", banner.title.as_ref(), body.as_str(), ["default", "Open thread"].as_slice(), hints, -1i32)).await?;
                self.shown.insert(banner.thread, (id, None));
            }
            Command::Close(thread) => {
                if let Some((id, _)) = self.shown.remove(&thread) {
                    // It may have closed by itself.
                    let _ = service.notifications.call_method("CloseNotification", &(id,)).await;
                }
            }
            // What docks and task bars that count unread things listen to.
            Command::Badge(count) => {
                let state = HashMap::from([("count", Variant::from(count as i64)), ("count-visible", Variant::from(count > 0))]);
                let entry = format!("application://{DESKTOP_ENTRY}.desktop");
                service.bus.emit_signal(None::<&str>, "/com/canonical/unity/launcherentry/1", "com.canonical.Unity.LauncherEntry", "Update", &(entry, state)).await?;
            }
        }
        Ok(())
    }

    fn hear(&mut self, signal: &zbus::Message) {
        let header = signal.header();
        let body = signal.body();
        match header.member().map(|member| member.as_str()) {
            Some("ActivationToken") => {
                if let Ok((id, token)) = body.deserialize::<(u32, String)>()
                    && let Some((_, shown)) = self.shown.iter_mut().find(|(_, shown)| shown.0 == id)
                {
                    shown.1 = Some(token);
                }
            }
            Some("ActionInvoked") => {
                if let Ok((id, _)) = body.deserialize::<(u32, String)>()
                    && let Some((thread, shown)) = self.shown.iter_mut().find(|(_, shown)| shown.0 == id)
                {
                    let _ = self.clicks.unbounded_send(Click { thread: thread.clone(), token: shown.1.take() });
                }
            }
            Some("NotificationClosed") => {
                if let Ok((id, _)) = body.deserialize::<(u32, u32)>() {
                    self.shown.retain(|_, shown| shown.0 != id);
                }
            }
            _ => {}
        }
    }
}

impl Service {
    async fn connect() -> zbus::Result<Self> {
        let bus = Connection::session().await?;
        let name = "org.freedesktop.Notifications";
        let notifications = Proxy::new(&bus, name, "/org/freedesktop/Notifications", name).await?;
        let signals = notifications.receive_all_signals().await?;
        let abilities: Vec<String> = notifications.call("GetCapabilities", &()).await?;
        Ok(Self { reads_markup: abilities.iter().any(|ability| ability == "body-markup"), bus, notifications, signals })
    }
}

/// Brings the window to the front because the user asked for it. Wayland takes that only from a
/// token of the click.
pub fn raise(window: &mut Window, token: Option<&str>, _: &mut App) {
    if let Some(token) = token {
        pass_on(window, token);
    }
    // Harmless after a token, and all there is without one.
    if raise_x11(window).is_none() {
        window.activate_window();
    }
}

/// gpui asks as an application does, which window managers may refuse as focus stealing. This asks
/// as a task bar does.
fn raise_x11(window: &Window) -> Option<()> {
    use x11rb::{connection::Connection as _, protocol::xproto::{ClientMessageEvent, ConnectionExt as _, EventMask}, wrapper::ConnectionExt as _};
    let id = match raw_window_handle::HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Xcb(handle) => handle.window.get(),
        RawWindowHandle::Xlib(handle) => handle.window as u32,
        _ => return None,
    };
    let (x11, screen) = x11rb::connect(None).ok()?;
    let name = x11.intern_atom(false, b"_NET_ACTIVE_WINDOW").ok()?.reply().ok()?.atom;
    let from_task_bar = 2;
    let message = ClientMessageEvent::new(32, id, name, [from_task_bar, 0, 0, 0, 0]);
    x11.send_event(false, x11.setup().roots[screen].root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, message).ok()?;
    x11.sync().ok()
}

struct Activation;
wayland_client::delegate_noop!(Activation: ignore XdgActivationV1);
impl wayland_client::Dispatch<wl_registry::WlRegistry, GlobalListContents> for Activation {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Wayland, _: &QueueHandle<Self>) {}
}

/// gpui takes a token only at start, so this speaks to the compositor beside it.
fn pass_on(window: &Window, token: &str) -> Option<()> {
    let RawWindowHandle::Wayland(surface) = raw_window_handle::HasWindowHandle::window_handle(window).ok()?.as_raw() else { return None };
    let RawDisplayHandle::Wayland(display) = window.display_handle().ok()?.as_raw() else { return None };
    // SAFETY: both pointers are gpui's own live objects, and nothing made here outlives this call.
    let (wayland, surface) = unsafe {
        let wayland = Wayland::from_backend(Backend::from_foreign_display(display.display.as_ptr().cast()));
        (wayland, ObjectId::from_ptr(WlSurface::interface(), surface.surface.as_ptr().cast()).ok()?)
    };
    let surface = WlSurface::from_id(&wayland, surface).ok()?;
    let (globals, queue) = registry_queue_init::<Activation>(&wayland).ok()?;
    let activation: XdgActivationV1 = globals.bind(&queue.handle(), 1..=1, ()).ok()?;
    activation.activate(token.to_owned(), &surface);
    activation.destroy();
    wayland.flush().ok()
}

