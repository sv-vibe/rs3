//! Windows toasts. Only through an activator does Windows let an app come to the front for a click, and
//! tell it of clicks in the Notification Center. gpui's own toasts have none.
use super::{APP_ID, Banner, Click, Clicks};
use gpui_kit::{App, SharedString, Window};
use raw_window_handle::RawWindowHandle;
use std::{cell::RefCell, collections::HashMap, sync::mpsc, thread};
use windows::{
    Data::Xml::Dom::XmlDocument,
    Foundation::TypedEventHandler,
    UI::Notifications::{ToastNotification, ToastNotificationManager, ToastNotifier},
    Win32::{
        Foundation::HWND,
        System::Com::{CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoRegisterClassObject, IClassFactory, IClassFactory_Impl, REGCLS_MULTIPLEUSE},
        UI::{Notifications::{INotificationActivationCallback, INotificationActivationCallback_Impl, NOTIFICATION_USER_INPUT_DATA}, Shell::{ITaskbarList3, TaskbarList}, WindowsAndMessaging::{CreateIcon, DestroyIcon, HICON}},
    },
    core::{BOOL, GUID, HSTRING, IInspectable, IUnknown, Interface as _, PCWSTR, Ref, implement},
};

/// Our own number for the activator, the same in every version.
const ACTIVATOR: GUID = GUID::from_u128(0xf24d9c5e_8ec2_49cb_8640_9cca0e6926d0);

#[implement(INotificationActivationCallback)]
struct Activator(Clicks);

impl INotificationActivationCallback_Impl for Activator_Impl {
    fn Activate(&self, _: &PCWSTR, thread: &PCWSTR, _: *const NOTIFICATION_USER_INPUT_DATA, _: u32) -> windows::core::Result<()> {
        // SAFETY: Windows passes text that ends with a zero.
        let thread = unsafe { thread.to_string() }?;
        let _ = self.0.unbounded_send(Click { thread: thread.into(), token: None });
        Ok(())
    }
}

#[implement(IClassFactory)]
struct Factory(INotificationActivationCallback);

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, _: Ref<IUnknown>, kind: *const GUID, object: *mut *mut std::ffi::c_void) -> windows::core::Result<()> {
        // SAFETY: COM passes where to put the object.
        unsafe { self.0.query(kind, object) }.ok()
    }

    fn LockServer(&self, _: BOOL) -> windows::core::Result<()> {
        Ok(())
    }
}

enum Command {
    Show(Banner),
    Close(SharedString),
}

pub struct System {
    commands: mpsc::Sender<Command>,
    task_bar: RefCell<Option<ITaskbarList3>>,
}

impl System {
    pub fn new(clicks: Clicks, _: &mut App) -> Self {
        let (commands, incoming) = mpsc::channel();
        // Toast calls wait for another process, and on the UI thread would run its window procedure meanwhile.
        let started = thread::Builder::new().name("notifications".into()).spawn(move || run(incoming, clicks));
        if let Err(error) = started {
            eprintln!("Windows shows no notifications: {error}");
        }
        Self { commands, task_bar: RefCell::default() }
    }

    pub fn show(&self, banner: Banner, _: &App) {
        let _ = self.commands.send(Command::Show(banner));
    }

    pub fn close(&self, thread: &SharedString, _: &App) {
        let _ = self.commands.send(Command::Close(thread.clone()));
    }

    /// Puts the number over the task bar button.
    pub fn badge(&self, count: usize, window: &Window) {
        let Ok(RawWindowHandle::Win32(handle)) = raw_window_handle::HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) else { return };
        let hwnd = HWND(handle.hwnd.get() as _);
        let mut task_bar = self.task_bar.borrow_mut();
        // SAFETY: gpui initialized COM on this thread, and the window lives through the call.
        unsafe {
            if task_bar.is_none() {
                *task_bar = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER).ok();
            }
            let Some(task_bar) = &*task_bar else { return };
            let pixels = super::badge::draw(count);
            let mask = [0u8; super::badge::SIDE * super::badge::SIDE / 8];
            let side = super::badge::SIDE as i32;
            let icon = if count > 0 { CreateIcon(None, side, side, 1, 32, mask.as_ptr(), pixels.as_ptr()).ok() } else { None };
            let text = HSTRING::from(if count > 0 { format!("{count} threads with new notifications") } else { String::new() });
            let _ = task_bar.SetOverlayIcon(hwnd, icon.unwrap_or(HICON::default()), &text);
            // The task bar keeps a copy.
            if let Some(icon) = icon {
                let _ = DestroyIcon(icon);
            }
        }
    }
}

fn run(commands: mpsc::Receiver<Command>, clicks: Clicks) {
    // SAFETY: this thread is ours alone.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let mut notifier: Option<ToastNotifier> = None;
    let mut is_activated = false;
    let mut shown: HashMap<SharedString, ToastNotification> = HashMap::new();
    let mut has_complained = false;
    for command in commands {
        let result = match command {
            Command::Close(thread) => match (shown.remove(&thread), &notifier) {
                (Some(toast), Some(notifier)) => notifier.Hide(&toast),
                _ => Ok(()),
            },
            Command::Show(banner) => (|| {
                if notifier.is_none() {
                    // Without this entry an app that was not installed shows nothing.
                    let entry = windows_registry::CURRENT_USER.create(format!(r"Software\Classes\AppUserModelId\{APP_ID}"))?;
                    entry.set_string("DisplayName", "rs3")?;
                    let factory: IClassFactory = Factory(Activator(clicks.clone()).into()).into();
                    // SAFETY: COM keeps the factory, and this thread keeps COM running.
                    let registered = unsafe { CoRegisterClassObject(&ACTIVATOR, &factory, CLSCTX_LOCAL_SERVER, REGCLS_MULTIPLEUSE) };
                    is_activated = registered.is_ok() && entry.set_string("CustomActivator", format!("{{{ACTIVATOR:?}}}")).is_ok();
                    notifier = Some(ToastNotificationManager::CreateToastNotifierWithId(&APP_ID.into())?);
                }
                let toast = toast(&banner, (!is_activated).then(|| clicks.clone()))?;
                if let (Some(old), Some(notifier)) = (shown.remove(&banner.thread), &notifier) {
                    let _ = notifier.Hide(&old);
                }
                if let Some(notifier) = &notifier {
                    notifier.Show(&toast)?;
                }
                shown.insert(banner.thread, toast);
                Ok(())
            })(),
        };
        if let Err(error) = result
            && !std::mem::replace(&mut has_complained, true)
        {
            eprintln!("Windows shows no notifications: {error}");
        }
    }
}

/// `clicks` is for when there is no activator.
fn toast(banner: &Banner, clicks: Option<Clicks>) -> windows::core::Result<ToastNotification> {
    let escape = |text: &str| {
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
    };
    let thread = escape(&banner.thread);
    // Windows keeps a reminder on screen only if it has a button.
    let (scenario, actions) = if banner.finished {
        (r#" scenario="reminder""#, format!(r#"<actions><action content="Open thread" arguments="{thread}"/><action content="" activationType="system" arguments="dismiss"/></actions>"#))
    } else {
        ("", String::new())
    };
    let document = XmlDocument::new()?;
    document.LoadXml(&HSTRING::from(format!(
        r#"<toast{scenario} launch="{thread}"><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual>{actions}<audio silent="true"/></toast>"#,
        escape(&banner.title),
        escape(&banner.body),
    )))?;
    let toast = ToastNotification::CreateToastNotification(&document)?;
    if let Some(clicks) = clicks {
        let thread = banner.thread.clone();
        toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(move |_, _| {
            let _ = clicks.unbounded_send(Click { thread: thread.clone(), token: None });
            Ok(())
        }))?;
    }
    Ok(toast)
}
