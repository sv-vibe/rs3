//! Links that a server, a forge or an agent gave.
use crate::{live::Live, preferences};
use gpui_kit::{
    component::{
        ActiveTheme as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::{DialogAction, DialogClose, DialogFooter},
        tooltip::Tooltip,
        v_flex,
    },
    *,
};

/// A longer address fills the screen. Its host is at the start.
const SHOWN: usize = 300;

/// The address as a browser reads it, if a browser is what opens it. The system would also start
/// programs, open files and sign in to other computers for an address of another kind.
pub fn web(url: &str) -> Option<url::Url> {
    url::Url::parse(url).ok().filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
}

/// Knows the user's own servers, and keeps the sites they trust.
struct Keeper(WeakEntity<Live>);
impl Global for Keeper {}

pub fn keep(live: &Entity<Live>, cx: &mut App) {
    cx.set_global(Keeper(live.downgrade()));
}

fn keeper(cx: &App) -> Option<Entity<Live>> {
    cx.try_global::<Keeper>()?.0.upgrade()
}

/// Opens a page in the browser. For a site the user does not trust yet, they are asked first.
pub fn open(address: &str, cx: &mut App) {
    let Some(url) = web(address) else { return };
    // The caller may hold what tells whose servers are the user's own.
    cx.defer(move |cx| {
        if is_trusted(&url, cx) {
            return cx.open_url(url.as_str());
        }
        // An MCP app's click comes from its own process, so no window here is active then.
        let Some(window) = cx.active_window().or_else(|| cx.windows().first().copied()) else { return };
        let _ = window.update(cx, |_, window, cx| {
            if !window.is_window_active() {
                crate::desktop::raise(window, cx);
            }
            ask(url, window, cx);
        });
    });
}

fn is_trusted(url: &url::Url, cx: &App) -> bool {
    let is_listed = url.host_str().is_some_and(|host| preferences::get(cx).trusted_sites.iter().any(|site| site == host));
    is_listed || local_port(url).is_some() || keeper(cx).is_some_and(|live| live.read(cx).is_own_server(url))
}

/// The site of an address, or of a name typed without `https://`.
pub fn site(text: &str) -> Option<String> {
    let text = text.trim();
    let url = if text.contains("://") { web(text) } else { web(&format!("https://{text}")) }?;
    let is_name = url.username().is_empty() && url.password().is_none();
    url.host_str().filter(|host| is_name && !host.contains('*')).map(str::to_owned)
}

pub fn trust(site: &str, is_trusted: bool, cx: &mut App) {
    if let Some(live) = keeper(cx) {
        preferences::change(&live, cx, |preferences| {
            preferences.trusted_sites.retain(|known| known != site);
            if is_trusted {
                preferences.trusted_sites.push(site.to_owned());
            }
        });
    }
}

fn ask(url: url::Url, window: &mut Window, cx: &mut App) {
    let site: SharedString = url.host_str().unwrap_or_default().to_owned().into();
    let address = told(url.as_str());
    window.open_dialog(cx, move |dialog, _, cx| {
        let colors = cx.theme().colors;
        let (once, always, trusted) = (url.clone(), url.clone(), site.clone());
        let trusts = Button::new("trust").outline().label("Always trust this site").on_click(move |_, window, cx| {
            window.close_dialog(cx);
            trust(&trusted, true, cx);
            cx.open_url(always.as_str());
        });
        dialog
            .title("Open this site in your browser?")
            .w(px(480.))
            .child(
                v_flex()
                    .gap_2()
                    .child(div().id("site").text_sm().font_weight(FontWeight::MEDIUM).child(site.clone()))
                    .child(div().id("address").max_h(px(160.)).overflow_y_scroll().p_2().rounded_md().bg(colors.muted).font_family(cx.theme().mono_font_family.clone()).text_xs().child(address.clone())),
            )
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().child(Button::new("cancel").outline().label("Cancel")))
                    .child(trusts)
                    .child(DialogAction::new().child(Button::new("open").primary().label("Open"))),
            )
            .on_ok(move |_, _, cx| {
                cx.open_url(once.as_str());
                true
            })
    });
}

/// The port of a page that a computer serves to itself. From another computer's output it is not
/// this one's.
pub fn local_port(url: &url::Url) -> Option<u16> {
    let is_local = match url.host()? {
        url::Host::Domain(name) => name == "localhost" || name.ends_with(".localhost"),
        url::Host::Ipv4(ip) => ip.is_loopback() || ip.is_unspecified(),
        url::Host::Ipv6(ip) => ip.is_loopback() || ip.is_unspecified() || ip.to_ipv4_mapped().is_some_and(|ip| ip.is_loopback() || ip.is_unspecified()),
    };
    url.port_or_known_default().filter(|_| is_local)
}

/// The same page through a port forwarded to this computer.
pub fn at_port(mut url: url::Url, port: u16) -> String {
    let _ = url.set_host(Some("localhost"));
    let _ = url.set_port(Some(port));
    url.into()
}

/// Where a link really leads, whatever its text says.
pub fn told(address: &str) -> SharedString {
    let address = web(address).map_or_else(|| address.to_owned(), String::from);
    match address.char_indices().nth(SHOWN) {
        Some((end, _)) => format!("{}…", &address[..end]).into(),
        None => address.into(),
    }
}

pub fn tooltip(address: &str, window: &mut Window, cx: &mut App) -> AnyView {
    Tooltip::new(told(address)).build(window, cx)
}

#[cfg(test)]
mod tests {
    use super::*;
    // The glob above also brings in a macro named `test`.
    use core::prelude::v1::test;

    #[test]
    fn only_web_pages_are_opened() {
        for url in ["file:///etc/passwd", r"\\host\share\run.exe", "//host/share", "ms-msdt:/id", "C:/run.exe", "javascript:alert(1)", "smb://host/share", "", "https://"] {
            assert_eq!(web(url), None, "{url}");
        }
        assert_eq!(web("https://gitlab.example/a/b/-/merge_requests/1").unwrap().as_str(), "https://gitlab.example/a/b/-/merge_requests/1");
    }

    #[test]
    fn a_page_of_the_computer_itself_is_known_in_every_spelling() {
        let port = |url: &str| local_port(&web(url).unwrap());
        for url in ["http://localhost:3000/a", "http://app.localhost:3000", "http://127.0.0.1:3000", "http://127.1:3000", "http://0.0.0.0:3000", "http://[::1]:3000", "http://[::]:3000", "http://2130706433:3000", "http://[::ffff:127.0.0.1]:3000", "http://LOCALHOST:3000"] {
            assert_eq!(port(url), Some(3000), "{url}");
        }
        assert_eq!(port("https://localhost/x"), Some(443));
        assert_eq!(at_port(web("http://0.0.0.0:3000/a?b#c").unwrap(), 41000), "http://localhost:41000/a?b#c");
        for url in ["http://localhost.example.com:3000", "http://10.0.0.1:3000", "http://notlocalhost:3000"] {
            assert_eq!(port(url), None, "{url}");
        }
    }

    #[test]
    fn a_site_is_the_host_that_is_really_reached() {
        assert_eq!(site(" GitHub.com ").as_deref(), Some("github.com"));
        assert_eq!(site("https://git.example.com:8443/a?b").as_deref(), Some("git.example.com"));
        assert_eq!(site("gіtlab.com").as_deref(), Some("xn--gtlab-n2e.com"));
        for other in ["", "github.com@evil.com", "https://github.com:x@evil.com", "*.com", "file:///a", "a b"] {
            assert_eq!(site(other), None, "{other}");
        }
    }

    #[test]
    fn a_look_alike_host_is_told_apart() {
        assert!(told("https://gіtlab.com/x").starts_with("https://xn--"));
        assert_eq!(told("mailto:a@b.c"), "mailto:a@b.c");
        assert_eq!(told(&format!("https://a.b/{}", "é".repeat(500))).chars().count(), SHOWN + 1);
    }
}
