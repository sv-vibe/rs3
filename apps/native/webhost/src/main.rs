#![cfg_attr(windows, windows_subsystem = "windows")]
//! One web page in one window, for rs3. Everything goes over the two pipes as lines of JSON: the first
//! line on stdin is a [`Setup`], later ones are for the page, and what the page says goes to stdout.
//! The page is hostile. It gets a frame without an origin of its own in a profile without cookies, so
//! there is no session it could use; it reaches only what its signed address and the server's policy
//! for it allow; and it cannot leave, open windows or save files.
use serde::Deserialize;
use serde_json::{Value, json};
use std::{io::{BufRead, Write}, sync::{Arc, Mutex}};
use tao::{dpi::LogicalSize, event::{Event, WindowEvent}, event_loop::{ControlFlow, EventLoopBuilder}, window::WindowBuilder};
use wry::{NewWindowResponse, WebContext, WebViewBuilder};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    /// An MCP app, with its bridge.
    App,
    /// An HTML file or render.
    Page,
    Media,
    /// `viewer.html` of the server, which shows one file.
    Viewer,
}

#[derive(Debug, Deserialize)]
struct Setup {
    kind: Kind,
    title: String,
    /// Where the page is. Its origin is the only one it may load from.
    url: String,
    /// Origins the app may load from.
    #[serde(default)]
    resources: Vec<String>,
    /// Origins the app may put into frames of its own.
    #[serde(default)]
    frames: Vec<String>,
    #[serde(default)]
    proof: String,
    #[serde(default)]
    allow: String,
    background: String,
    dark: bool,
    width: f64,
    height: f64,
}

fn say(message: Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{message}").and_then(|()| out.flush());
}

/// `http://host:port` of an address.
fn origin(url: &str) -> &str {
    let from = url.find("://").map_or(0, |at| at + 3);
    &url[..url[from..].find(['/', '?', '#']).map_or(url.len(), |at| from + at)]
}

/// Whether an address belongs to one of the origins, which may be `https://*.name`.
fn is_within(url: &str, origins: &[String]) -> bool {
    let url = origin(url).to_ascii_lowercase();
    origins.iter().any(|allowed| match allowed.to_ascii_lowercase().split_once("*.") {
        Some((scheme, rest)) => url.strip_prefix(scheme).and_then(|host| host.strip_suffix(rest)).is_some_and(|sub| sub.len() > 1 && sub.ends_with('.')),
        None => url == allowed.to_ascii_lowercase(),
    })
}

/// What a frame or the window may go to. `current` is the page itself.
fn may_go(setup: &Setup, current: &str, url: &str) -> bool {
    let plain = |url: &str| url.split('#').next().unwrap_or_default().to_owned();
    // WebView2 reports only top-level navigation here. Child documents must never
    // replace the host. WebKit also reports the sandboxed frames themselves.
    if cfg!(windows) {
        return match setup.kind {
            Kind::Viewer => plain(url) == plain(current),
            Kind::Media | Kind::Page | Kind::App => url == "about:blank",
        };
    }
    let is_empty = url == "about:blank" || url == "about:srcdoc";
    match setup.kind {
        Kind::Media => is_empty,
        Kind::App => is_empty || url.starts_with("blob:") || plain(url) == plain(current) || is_within(url, &setup.frames),
        // Pages beside a file belong to it: they carry the same signature.
        Kind::Page => is_empty || origin(url) == origin(current) && url[origin(url).len()..].starts_with("/api/assets/"),
        Kind::Viewer => is_empty || url.starts_with("blob:") || plain(url) == plain(current),
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;")
}

fn shell(setup: &Setup, token: &str) -> String {
    if setup.kind == Kind::Media {
        return format!(r#"<!doctype html>
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; media-src {}/api/assets/; style-src 'unsafe-inline'; script-src 'nonce-{token}'">
<meta name="referrer" content="no-referrer">
<style>body {{ margin: 0; background: black; overflow: hidden }} video {{ display: block; width: 100vw; height: 100vh }}</style>
<video controls playsinline src="{}"></video>
<script nonce="{token}">window.fromHost = text => {{
  const url = JSON.parse(text).load;
  if (url) document.querySelector("video").src = url;
}}</script>"#, escape(origin(&setup.url)), escape(&setup.url));
    }
    let sandbox = if setup.kind == Kind::App { "allow-scripts allow-forms" } else { "allow-scripts allow-forms allow-popups allow-downloads" };
    let script = json!({ "kind": if setup.kind == Kind::App { "app" } else { "page" }, "url": setup.url, "proof": setup.proof }).to_string();
    // JSON in a JavaScript string in HTML.
    let script: String = script.chars().map(|c| if c.is_ascii_alphanumeric() || " .:/{},_-".contains(c) { c.to_string() } else { c.encode_utf16(&mut [0; 2]).iter().map(|unit| format!("\\u{unit:04x}")).collect() }).collect();
    let background: String = setup.background.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '#').collect();
    include_str!("../shell.html")
        .replace("%TOKEN%", token)
        .replace("%FRAMES%", &escape(&format!("{}/api/assets/", origin(&setup.url))))
        .replace("%BACKGROUND%", &background)
        .replace("%SCHEME%", if setup.dark { "dark" } else { "light" })
        .replace("%SANDBOX%", sandbox)
        .replace("%ALLOW%", &escape(&setup.allow))
        .replace("%SETUP%", &script)
        .replace("%TITLE%", &escape(&setup.title))
}

/// Everything the page may not reach is sent to a proxy that is not there: the discard port, which only
/// an administrator can listen on.
const NOWHERE: &str = "http://127.0.0.1:9";

/// The host and port of each server the page may reach: its own, and the origins an MCP app declared.
/// Ports count: a page that came through a tunnel must not reach what else this computer serves to itself.
fn reachable(setup: &Setup) -> Vec<(String, u16)> {
    std::iter::once(&setup.url).chain(&setup.frames).chain(&setup.resources).filter_map(|address| {
        let url = url::Url::parse(address).ok()?;
        let host = url.host_str()?;
        let is_plain = host.trim_start_matches("*.").bytes().all(|c| c.is_ascii_alphanumeric() || b".-_:[]".contains(&c));
        Some((host.to_owned(), url.port_or_known_default()?)).filter(|_| is_plain)
    }).collect()
}

#[cfg(windows)]
fn browser_args(setup: &Setup) -> String {
    // WebView2 background services run outside the document's CSP. Keep Wry's defaults
    // and limit DNS to the chosen server and the MCP app's declared origins.
    let mut rules = String::from("MAP * ~NOTFOUND");
    // Without the first entry the browser goes to this computer itself without asking the proxy.
    let mut direct = String::from("<-loopback>");
    for (host, port) in reachable(setup) {
        rules.push_str(&format!(", EXCLUDE {host}"));
        direct.push_str(&format!(";{host}:{port}"));
    }
    format!(r#"--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --disable-background-networking --disable-component-update --webrtc-ip-handling-policy=disable_non_proxied_udp --host-resolver-rules="{rules}" --proxy-server="{NOWHERE}" --proxy-bypass-list="{direct}""#)
}

/// WebView2 refuses to open a profile folder that a browser with other arguments still uses, so pages
/// of two servers cannot share one.
#[cfg(windows)]
fn profile_folder(args: &str) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    args.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// Whether WebKit can start its processes in a sandbox here. It ends the program when it cannot, and
/// some systems let nobody but an administrator make the namespaces it takes.
#[cfg(target_os = "linux")]
fn can_sandbox() -> bool {
    use std::process::{Command, Stdio};
    let runs = |program: &str, args: &[&str]| Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|status| status.success());
    runs("bwrap", &["--unshare-user", "--unshare-pid", "--unshare-net", "--unshare-uts", "--ro-bind", "/", "/", "--proc", "/proc", "--dev", "/dev", "true"]) && runs("xdg-dbus-proxy", &["--version"])
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(target_os = "linux")]
    if can_sandbox() {
        // Wry makes the context of a private page itself, so only this reaches it.
        // SAFETY: no other thread runs yet.
        unsafe { std::env::set_var("WEBKIT_FORCE_SANDBOX", "1") };
    }
    let mut first = String::new();
    std::io::stdin().lock().read_line(&mut first)?;
    let setup: Setup = serde_json::from_str(&first)?;
    if !setup.url.starts_with("http://") && !setup.url.starts_with("https://") {
        return Err("not a web address".into());
    }
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|error| error.to_string())?;
    let token: String = random.iter().map(|byte| format!("{byte:02x}")).collect();

    let events = EventLoopBuilder::<Option<String>>::with_user_event().build();
    let size = LogicalSize::new(setup.width, setup.height);
    #[cfg(windows)]
    let size = events.primary_monitor().map_or(size, |monitor| {
        let screen = monitor.size().to_logical::<f64>(monitor.scale_factor());
        // The requested size excludes the title bar and taskbar.
        LogicalSize::new(size.width.min(screen.width * 0.94), size.height.min((screen.height - 110.).max(240.)))
    });
    // The viewer shows itself once it is there: an older server answers with its whole app instead.
    let window = WindowBuilder::new().with_title(&setup.title).with_inner_size(size).with_visible(setup.kind != Kind::Viewer).build(&events)?;
    // WebView2 puts its profile next to the program by default, which is read-only once installed.
    #[cfg(windows)]
    let profile = Some(std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("no LOCALAPPDATA")?).join("rs3").join("webview").join(profile_folder(&browser_args(&setup))));
    #[cfg(not(windows))]
    let profile = None;
    let mut context = WebContext::new(profile);
    let kind = setup.kind;
    let document = shell(&setup, &token);
    // WebView2 reports NavigateToString as a data URL. Only our own sandbox shell may load this way.
    #[cfg(windows)]
    let shell_url = (kind != Kind::Viewer).then(|| {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        format!("data:text/html;charset=utf-8;base64,{}", STANDARD.encode(&document))
    });
    let current = Arc::new(Mutex::new(setup.url.clone()));
    let (setup, going) = (Arc::new(setup), current.clone());
    let started = setup.clone();
    let proxy = events.create_proxy();
    let shows = proxy.clone();
    let builder = WebViewBuilder::new_with_web_context(&mut context);
    #[cfg(windows)]
    let builder = {
        use wry::WebViewBuilderExtWindows;
        // InPrivate windows in the same profile share browsing state.
        builder.with_profile_name(format!("rs3-{}", std::process::id()))
            .with_additional_browser_args(browser_args(&started))
            .with_browser_accelerator_keys(false)
            .with_default_context_menus(false)
            .with_browser_extensions_enabled(false)
    };
    let builder = builder
        .with_permission_handler(|_| wry::PermissionResponse::Deny)
        .with_autoplay(false)
        .with_drag_drop_handler(|_| true)
        .with_incognito(true)
        .with_devtools(false)
        .with_navigation_handler(move |url| {
            #[cfg(windows)]
            if shell_url.as_ref() == Some(&url) {
                return true;
            }
            let allowed = may_go(&setup, &going.lock().unwrap(), &url);
            if !allowed { say(json!({ "refused": url })) }
            allowed
        })
        .with_new_window_req_handler(|url, _| {
            say(json!({ "open": url }));
            NewWindowResponse::Deny
        })
        .with_download_started_handler(|_, _| false)
        .with_ipc_handler(move |message| {
            if kind == Kind::Viewer {
                if message.body() == "rs3-viewer" { let _ = shows.send_event(Some("{\"ready\":true}".into())); }
                return;
            }
            let Ok(Value::Object(mut message)) = serde_json::from_str::<Value>(message.body()) else { return };
            if message.remove("token").as_ref().and_then(Value::as_str) == Some(&token) { say(Value::Object(message)) }
        });
    // On Linux the page loads once its network is limited.
    #[cfg(not(target_os = "linux"))]
    let builder = if kind == Kind::Viewer { builder.with_url(&started.url) } else { builder.with_html(document) };
    #[cfg(target_os = "linux")]
    let view = {
        use tao::platform::unix::WindowExtUnix;
        use webkit2gtk::{NetworkProxyMode, NetworkProxySettings, WebContextExt as _, WebViewExt as _, WebsiteDataManagerExt as _};
        use wry::{WebViewBuilderExtUnix, WebViewExtUnix as _};
        let view = builder.build_gtk(window.default_vbox().ok_or("no container")?)?;
        if !view.webview().context().is_some_and(|context| context.is_sandbox_enabled()) {
            say(json!({ "unprotected": true }));
        }
        let direct: Vec<String> = reachable(&started).into_iter().map(|(host, port)| format!("{host}:{port}")).collect();
        let direct: Vec<&str> = direct.iter().map(String::as_str).collect();
        let network = view.webview().website_data_manager().ok_or("no network settings")?;
        network.set_network_proxy_settings(NetworkProxyMode::Custom, Some(&mut NetworkProxySettings::new(Some(NOWHERE), &direct)));
        if kind == Kind::Viewer { view.load_url(&started.url)? } else { view.load_html(&document)? }
        view
    };
    #[cfg(not(target_os = "linux"))]
    let view = builder.build(&window)?;
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if proxy.send_event(Some(line)).is_err() { return }
        }
        // rs3 closed the pipe, so nothing is left to talk to.
        let _ = proxy.send_event(None);
    });
    events.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(Some(line)) => {
                let Ok(command) = serde_json::from_str::<Value>(&line) else { return };
                if command["ready"] == true {
                    window.set_visible(true);
                    say(json!({ "ready": true }));
                }
                if command["focus"] == true { window.set_focus() }
                if let Some(url) = command["load"].as_str() {
                    *current.lock().unwrap() = url.to_owned();
                    if kind == Kind::Viewer { let _ = view.load_url(url); }
                }
                if let (Kind::Viewer, Some(dark)) = (kind, command["dark"].as_bool()) {
                    let _ = view.evaluate_script(&format!("document.documentElement.classList.toggle('dark', {dark})"));
                }
                if kind != Kind::Viewer && (command.get("load").is_some() || command.get("post").is_some()) {
                    let _ = view.evaluate_script(&format!("fromHost({})", Value::String(line)));
                }
            }
            Event::UserEvent(None) => *flow = ControlFlow::Exit,
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                // An app may want to finish first: rs3 closes the pipe once it has.
                if kind == Kind::App { say(json!({ "closing": true })) } else { *flow = ControlFlow::Exit }
            }
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(kind: &str) -> Setup {
        serde_json::from_value(json!({ "kind": kind, "title": "\"><script>", "url": "http://host:1/api/assets/tok/a.html", "frames": ["https://*.ok.com", "https://one.com"], "background": "#fff\"}", "dark": true, "width": 1, "height": 1 })).unwrap()
    }

    #[test]
    fn untrusted_pages_cannot_navigate_to_a_local_file_or_inline_document() {
        for kind in ["viewer", "app", "page", "media"] {
            let setup = setup(kind);
            for url in ["file:///tmp/test", "data:text/html,hello", "javascript:1", "http://host:1/api/auth/session"] {
                assert!(!may_go(&setup, &setup.url, url));
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_page_stays_within_its_own_signed_files() {
        let (app, page, viewer) = (setup("app"), setup("page"), setup("viewer"));
        let go = |setup: &Setup, url: &str| may_go(setup, &setup.url, url);
        assert!(go(&app, "http://host:1/api/assets/tok/a.html#x") && go(&app, "https://a.ok.com/x") && go(&app, "https://one.com"));
        for url in ["http://host:1/", "http://host:1/api/assets/tok/b.html", "https://ok.com", "https://evilok.com", "https://one.com.evil.com", "http://one.com", "file:///etc/passwd", "javascript:1"] {
            assert!(!go(&app, url), "{url}");
        }
        assert!(go(&page, "http://host:1/api/assets/tok/b.html"));
        for url in ["http://host:1/", "http://host:10/api/assets/x", "http://host:1@evil.com/api/assets/", "https://host:1/api/assets/x", "file:///a"] {
            assert!(!go(&page, url), "{url}");
        }
        assert!(!go(&viewer, "http://host:1/") && !go(&viewer, "https://one.com"));
    }

    #[test]
    fn a_page_reaches_only_its_server_and_the_declared_origins() {
        let of = |url: &str| reachable(&Setup { url: url.into(), ..setup("app") }).into_iter().map(|(host, port)| format!("{host}:{port}")).collect::<Vec<_>>();
        assert_eq!(of("http://127.0.0.1:3773/api/assets/tok/a.html"), ["127.0.0.1:3773", "*.ok.com:443", "one.com:443"]);
        assert_eq!(of("http://[::1]/a")[0], "[::1]:80");
        assert!(!of("http://a;b,c/x").iter().any(|host| host.contains([';', ','])));
    }

    #[test]
    fn what_rs3_passes_on_cannot_break_out_of_the_shell() {
        let html = shell(&setup("page"), "00ff");
        assert_eq!(html.matches("<script").count(), 1);
        assert_eq!(html.matches("</script>").count(), 1);
        assert!(html.contains("background: #fff;"));
    }
}
