//! Opening Office files in the system's own app: a real file here, or a read-only copy from elsewhere.
use crate::live::Workspace;
use gpui_kit::{
    component::{
        WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::{DialogAction, DialogClose, DialogFooter},
        notification::{Notification, NotificationType},
        v_flex,
    },
    *,
};
use rs3_core::store::Store;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, LazyLock, Mutex, OnceLock},
};

const OPEN: &[&str] = &["docx", "xlsx", "pptx", "odt", "ods", "odp", "rtf"];
const MACROS: &[&str] = &["doc", "xls", "ppt", "docm", "xlsm", "pptm", "dotm", "xltm", "potm", "xlsb"];

pub fn extension(name: &str) -> String {
    name.rsplit_once('.').map(|(_, extension)| extension.to_lowercase()).unwrap_or_default()
}

pub fn is_office(name: &str) -> bool {
    let extension = extension(name);
    OPEN.contains(&extension.as_str()) || MACROS.contains(&extension.as_str())
}

pub fn needs_confirm(name: &str) -> bool {
    MACROS.contains(&extension(name).as_str())
}

fn mimes(extension: &str) -> &'static [&'static str] {
    match extension {
        "docx" => &["application/vnd.openxmlformats-officedocument.wordprocessingml.document"],
        "xlsx" => &["application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"],
        "pptx" => &["application/vnd.openxmlformats-officedocument.presentationml.presentation"],
        "odt" => &["application/vnd.oasis.opendocument.text"],
        "ods" => &["application/vnd.oasis.opendocument.spreadsheet"],
        "odp" => &["application/vnd.oasis.opendocument.presentation"],
        "rtf" => &["application/rtf", "text/rtf"],
        "doc" => &["application/msword"],
        "xls" => &["application/vnd.ms-excel"],
        "ppt" => &["application/vnd.ms-powerpoint"],
        "docm" => &["application/vnd.ms-word.document.macroEnabled.12"],
        "xlsm" => &["application/vnd.ms-excel.sheet.macroEnabled.12"],
        "pptm" => &["application/vnd.ms-powerpoint.presentation.macroEnabled.12"],
        "dotm" => &["application/vnd.ms-word.template.macroEnabled.12"],
        "xltm" => &["application/vnd.ms-excel.template.macroEnabled.12"],
        "potm" => &["application/vnd.ms-powerpoint.template.macroEnabled.12"],
        "xlsb" => &["application/vnd.ms-excel.sheet.binary.macroEnabled.12"],
        _ => &[],
    }
}

#[derive(Default)]
struct Cache {
    cells: HashMap<String, Arc<OnceLock<Option<String>>>>,
    started: HashSet<String>,
}

static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(|| Mutex::new(Cache::default()));

fn cell_for(extension: &str) -> Arc<OnceLock<Option<String>>> {
    let mut cache = CACHE.lock().unwrap();
    cache.cells.entry(extension.to_owned()).or_insert_with(|| Arc::new(OnceLock::new())).clone()
}

/// The app the system uses for this extension, looked up once per type. Blocks while it reads files or asks the system.
pub fn lookup_once(extension: &str) -> Option<String> {
    let cell = {
        let mut cache = CACHE.lock().unwrap();
        cache.started.insert(extension.to_owned());
        cache.cells.entry(extension.to_owned()).or_insert_with(|| Arc::new(OnceLock::new())).clone()
    };
    cell.get_or_init(|| app_name(extension)).clone()
}

fn app_name(extension: &str) -> Option<String> {
    let mimes = mimes(extension);
    if mimes.is_empty() {
        return None;
    }
    #[cfg(target_os = "linux")]
    {
        linux::lookup(mimes)
    }
    #[cfg(target_os = "windows")]
    {
        let _ = mimes;
        windows_app(extension)
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = mimes;
        None
    }
}

/// "Open in <app>", or "Open in default app" until the system answers or when it names none.
pub fn label(name: &str, cx: &mut App) -> SharedString {
    let extension = extension(name);
    if !is_office(name) {
        return "Open in default app".into();
    }
    let cell = cell_for(&extension);
    if let Some(found) = cell.get() {
        return match found {
            Some(app) => format!("Open in {app}").into(),
            None => "Open in default app".into(),
        };
    }
    let start = {
        let mut cache = CACHE.lock().unwrap();
        cache.started.insert(extension.clone())
    };
    if start {
        cx.defer(move |cx| {
            let lookup = cx.background_spawn(async move { lookup_once(&extension) });
            cx.spawn(async move |cx| {
                let _ = lookup.await;
                cx.refresh();
            })
            .detach();
        });
    }
    "Open in default app".into()
}

fn footer() -> DialogFooter {
    DialogFooter::new()
        .child(DialogClose::new().child(Button::new("cancel").outline().label("Cancel")))
        .child(DialogAction::new().child(Button::new("accept").primary().label("Open")))
}

/// Asks before opening a type that can run code, then runs `action`.
pub fn confirm(name: &str, window: &mut Window, cx: &mut App, action: impl FnOnce(&mut Window, &mut App) + 'static) {
    if !needs_confirm(name) {
        return action(window, cx);
    }
    let action = Rc::new(RefCell::new(Some(action)));
    let title = format!("Open {name}?");
    window.open_dialog(cx, move |dialog, _, _| {
        let action = action.clone();
        dialog
            .title(title.clone())
            .w(px(460.))
            .child(v_flex().child("This file can contain macros. Open it only if you trust where it comes from."))
            .footer(footer())
            .on_ok(move |_, window, cx| {
                if let Some(action) = action.borrow_mut().take() {
                    action(window, cx);
                }
                true
            })
    });
}

pub fn mark_foreign(path: &Path) {
    if cfg!(windows) {
        let mut stream = path.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        let _ = std::fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n");
    }
}

pub fn make_read_only(path: &Path) {
    if let Ok(metadata) = std::fs::metadata(path) {
        let mut permissions = metadata.permissions();
        permissions.set_readonly(true);
        let _ = std::fs::set_permissions(path, permissions);
    }
}

fn no_app(window: &mut Window, cx: &mut App) {
    struct Failed;
    window.push_notification(Notification::error("No app is set to open this type of file.").id1::<Failed>("open-file").title("Could not open file"), cx);
}

fn failed(title: &'static str, text: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    struct Failed;
    window.push_notification(Notification::error(text).id1::<Failed>(title).title(title), cx);
}

fn copy_notice(environment: &str, window: &mut Window, cx: &mut App) {
    window.push_notification(
        Notification::new()
            .title("Opened a read-only copy")
            .message(format!("Changes are not saved back to {environment}."))
            .with_type(NotificationType::Info)
            .autohide(true),
        cx,
    );
}

/// Opens a file on this computer, or says why it could not.
pub fn open_local(name: String, path: PathBuf, window: &mut Window, cx: &mut App) {
    let extension = extension(&name);
    let lookup = cx.background_spawn(async move { lookup_once(&extension) });
    window
        .spawn(cx, async move |cx| {
            let app = lookup.await;
            let _ = cx.update(|window, cx| match app {
                Some(_) => cx.open_with_system(&path),
                None => no_app(window, cx),
            });
        })
        .detach();
}

/// Opens a workspace file in its Office app, downloading a read-only copy when the workspace is elsewhere.
pub fn open_workspace(workspace: Workspace, store: Option<Arc<Store>>, path: String, window: &mut Window, cx: &mut App) {
    let title = path.clone();
    confirm(&title, window, cx, move |window, cx| {
        let extension = extension(&path);
        let lookup = cx.background_spawn(async move { lookup_once(&extension) });
        let environment = workspace.label();
        window
            .spawn(cx, async move |cx| {
                let app = lookup.await;
                if app.is_none() {
                    let _ = cx.update(|window, cx| no_app(window, cx));
                    return;
                }
                if workspace.is_local() {
                    let path = PathBuf::from(workspace.absolute(&path));
                    let _ = cx.update(|_, cx| cx.open_with_system(&path));
                    return;
                }
                let target = async {
                    let asset = workspace.asset(workspace.resource(&path, true)).await?;
                    let store = store.ok_or_else(|| crate::live::Problem::Refused { code: String::new(), text: "The disk could not be written.".into(), details: serde_json::Value::Null })?;
                    let name = path.rsplit(['/', '\\']).next().unwrap_or(&path).to_owned();
                    let target = cx.background_spawn(async move { store.drafts.opened(&crate::attachments::kinds::safe_name(&name)) }).await.map_err(|_| crate::live::Problem::Refused { code: String::new(), text: "The disk could not be written.".into(), details: serde_json::Value::Null })?;
                    workspace.download(&asset.url, &target, Default::default()).await?;
                    let copy = target.clone();
                    cx.background_spawn(async move {
                        mark_foreign(&copy);
                        make_read_only(&copy);
                    })
                    .await;
                    Ok::<_, crate::live::Problem>(target)
                }
                .await;
                let _ = cx.update(|window, cx| match target {
                    Ok(target) => {
                        cx.open_with_system(&target);
                        copy_notice(&environment, window, cx);
                    }
                    Err(problem) => failed("Could not open file", problem.text(), window, cx),
                });
            })
            .detach();
    });
}

#[cfg(target_os = "windows")]
fn windows_app(extension: &str) -> Option<String> {
    use windows::{
        core::{PCWSTR, PWSTR},
        Win32::UI::Shell::{ASSOCF_NONE, ASSOCSTR_FRIENDLYAPPNAME, AssocQueryStringW},
    };
    let associated = format!(".{extension}");
    let wide: Vec<u16> = associated.encode_utf16().chain(std::iter::once(0)).collect();
    let mut length = 0u32;
    let _ = unsafe { AssocQueryStringW(ASSOCF_NONE, ASSOCSTR_FRIENDLYAPPNAME, PCWSTR(wide.as_ptr()), PCWSTR::null(), None, &mut length) };
    if length == 0 {
        return None;
    }
    let mut buffer = vec![0u16; length as usize];
    let mut size = length;
    let result = unsafe { AssocQueryStringW(ASSOCF_NONE, ASSOCSTR_FRIENDLYAPPNAME, PCWSTR(wide.as_ptr()), PCWSTR::null(), Some(PWSTR(buffer.as_mut_ptr())), &mut size) };
    if result.is_err() {
        return None;
    }
    let name = String::from_utf16_lossy(&buffer[..size.saturating_sub(1) as usize]).trim().to_owned();
    (!name.is_empty()).then_some(name)
}

#[cfg(target_os = "linux")]
mod linux {
    use std::{env, fs, path::{Path, PathBuf}, process::Command};

    pub(super) fn lookup(mimes: &[&str]) -> Option<String> {
        let dirs = Dirs::read();
        let wanted: Vec<String> = mimes.iter().map(|mime| mime.to_lowercase()).collect();
        let mut added = None;
        for path in dirs.lists() {
            let Ok(text) = fs::read_to_string(&path) else { continue };
            let (default, more) = associations(&text, &wanted);
            if let Some(name) = default.and_then(|id| dirs.name(&id)) {
                return Some(name);
            }
            if added.is_none() {
                added = more;
            }
        }
        if let Some(name) = added.and_then(|id| dirs.name(&id)) {
            return Some(name);
        }
        for path in dirs.caches() {
            if let Ok(text) = fs::read_to_string(&path)
                && let Some(name) = cache_entry(&text, &wanted).and_then(|id| dirs.name(&id))
            {
                return Some(name);
            }
        }
        if let Some(name) = xdg_mime(&mimes[0]).and_then(|id| dirs.name(&id)) {
            return Some(name);
        }
        dirs.scan_name(&wanted)
    }

    struct Dirs {
        home: PathBuf,
        config_home: PathBuf,
        config_dirs: Vec<PathBuf>,
        data_home: PathBuf,
        data_dirs: Vec<PathBuf>,
    }

    impl Dirs {
        fn read() -> Self {
            let home = dirs::home_dir().unwrap_or_default();
            let one = |name: &str, fallback: PathBuf| env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from).unwrap_or(fallback);
            let many = |name: &str, fallback: &str| {
                env::var_os(name)
                    .filter(|value| !value.is_empty())
                    .map(|value| env::split_paths(&value).collect())
                    .unwrap_or_else(|| env::split_paths(fallback).collect())
            };
            Self {
                home: home.clone(),
                config_home: one("XDG_CONFIG_HOME", home.join(".config")),
                config_dirs: many("XDG_CONFIG_DIRS", "/etc/xdg"),
                data_home: one("XDG_DATA_HOME", home.join(".local/share")),
                data_dirs: many("XDG_DATA_DIRS", "/usr/local/share:/usr/share"),
            }
        }

        fn lists(&self) -> Vec<PathBuf> {
            let mut lists = vec![self.config_home.join("mimeapps.list")];
            lists.extend(self.config_dirs.iter().map(|dir| dir.join("mimeapps.list")));
            lists.push(self.data_home.join("applications/mimeapps.list"));
            lists.push(self.data_home.join("applications/defaults.list"));
            for dir in &self.data_dirs {
                lists.push(dir.join("applications/mimeapps.list"));
                lists.push(dir.join("applications/defaults.list"));
            }
            lists
        }

        fn caches(&self) -> Vec<PathBuf> {
            let mut caches = vec![self.data_home.join("applications/mimeinfo.cache")];
            caches.extend(self.data_dirs.iter().map(|dir| dir.join("applications/mimeinfo.cache")));
            caches
        }

        fn app_dirs(&self) -> Vec<PathBuf> {
            let mut dirs = vec![self.data_home.join("applications"), self.home.join(".local/share/applications")];
            dirs.extend(self.data_dirs.iter().map(|dir| dir.join("applications")));
            dirs.dedup();
            dirs
        }

        fn name(&self, id: &str) -> Option<String> {
            let id = id.trim();
            if id.is_empty() || id.contains(['/', '\\']) {
                return None;
            }
            self.app_dirs().into_iter().find_map(|dir| desktop_name(&dir.join(id)))
        }

        fn scan_name(&self, mimes: &[String]) -> Option<String> {
            for dir in self.app_dirs() {
                let Ok(entries) = fs::read_dir(dir) else { continue };
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.extension().and_then(|extension| extension.to_str()) != Some("desktop") {
                        continue;
                    }
                    if desktop_mimes(&path).iter().any(|mime| mimes.contains(mime))
                        && let Some(name) = desktop_name(&path)
                    {
                        return Some(name);
                    }
                }
            }
            None
        }
    }

    fn associations(text: &str, mimes: &[String]) -> (Option<String>, Option<String>) {
        let (mut default, mut added) = (None, None);
        let mut section = String::new();
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') && line.ends_with(']') {
                section = line[1..line.len() - 1].trim().to_lowercase();
                continue;
            }
            if line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else { continue };
            if !mimes.contains(&key.trim().to_lowercase()) {
                continue;
            }
            let first = value.split(';').map(str::trim).find(|id| !id.is_empty()).map(str::to_owned);
            if section == "default applications" {
                if default.is_none() {
                    default = first;
                }
            } else if section == "added associations" && added.is_none() {
                added = first;
            }
        }
        (default, added)
    }

    fn cache_entry(text: &str, mimes: &[String]) -> Option<String> {
        let mut section = String::new();
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') && line.ends_with(']') {
                section = line[1..line.len() - 1].trim().to_lowercase();
                continue;
            }
            if section != "mime cache" {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else { continue };
            if !mimes.contains(&key.trim().to_lowercase()) {
                continue;
            }
            if let Some(id) = value.split(';').map(str::trim).find(|id| !id.is_empty()) {
                return Some(id.to_owned());
            }
        }
        None
    }

    fn desktop_entry(path: &Path) -> Option<String> {
        let text = fs::read_to_string(path).ok()?;
        let mut inside = false;
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') && line.ends_with(']') {
                inside = line == "[Desktop Entry]";
                continue;
            }
            if inside && !line.starts_with("Name[") && let Some(name) = line.strip_prefix("Name=") {
                let name = name.trim();
                if !name.is_empty() {
                    return Some(name.to_owned());
                }
            }
        }
        None
    }

    fn desktop_mimes(path: &Path) -> Vec<String> {
        let Ok(text) = fs::read_to_string(path) else { return vec![] };
        let mut inside = false;
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') && line.ends_with(']') {
                inside = line == "[Desktop Entry]";
                continue;
            }
            if inside && let Some(mimes) = line.strip_prefix("MimeType=") {
                return mimes.split(';').map(|mime| mime.trim().to_lowercase()).filter(|mime| !mime.is_empty()).collect();
            }
        }
        vec![]
    }

    fn desktop_name(path: &Path) -> Option<String> {
        desktop_entry(path)
    }

    fn xdg_mime(mime: &str) -> Option<String> {
        let output = Command::new("xdg-mime").args(["query", "default", mime]).output().ok()?;
        if !output.status.success() {
            return None;
        }
        let id = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        (!id.is_empty()).then_some(id)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn mimeapps_picks_the_default_and_falls_back_to_added() {
            let mimes = ["application/msword".to_owned()];
            let text = "[Default Applications]\napplication/msword=writer.desktop;\n[Added Associations]\napplication/msword=other.desktop;\n";
            assert_eq!(associations(text, &mimes), (Some("writer.desktop".into()), Some("other.desktop".into())));
            assert_eq!(associations("[Added Associations]\nApplication/MSWORD=only.desktop;\n", &mimes), (None, Some("only.desktop".into())));
        }

        #[test]
        fn a_desktop_name_is_read_from_the_desktop_entry() {
            let folder = std::env::temp_dir().join(format!("rs3-office-test-{}", std::process::id()));
            let _ = fs::create_dir_all(&folder);
            let path = folder.join("writer.desktop");
            fs::write(&path, "[Desktop Entry]\nName[de]=Schreiber\nComment=x\nName=Office Writer\n").unwrap();
            assert_eq!(desktop_name(&path), Some("Office Writer".into()));
            let _ = fs::remove_dir_all(folder);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{extension, is_office, mimes, needs_confirm};

    #[test]
    fn office_types_open_or_confirm() {
        for name in ["a.docx", "a.xlsx", "a.pptx", "a.odt", "a.ods", "a.odp", "a.rtf", "A.DOCX"] {
            assert!(is_office(name) && !needs_confirm(name), "{name}");
            assert!(!mimes(&extension(name)).is_empty(), "{name}");
        }
        for name in ["a.doc", "a.xls", "a.ppt", "a.docm", "a.xlsm", "a.pptm", "a.dotm", "a.xltm", "a.potm", "a.xlsb"] {
            assert!(is_office(name) && needs_confirm(name), "{name}");
            assert!(!mimes(&extension(name)).is_empty(), "{name}");
        }
        assert!(!is_office("a.txt") && !needs_confirm("a.txt"));
    }
}
