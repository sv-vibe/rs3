//! Links that a server, a forge or an agent gave.
use gpui_kit::{AnyView, App, SharedString, Window, component::tooltip::Tooltip};

/// A longer address fills the screen. Its host is at the start.
const SHOWN: usize = 300;

/// The address as a browser reads it, if a browser is what opens it. The system would also start
/// programs, open files and sign in to other computers for an address of another kind.
pub fn web(url: &str) -> Option<url::Url> {
    url::Url::parse(url).ok().filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
}

pub fn open(address: &str, cx: &App) {
    if let Some(url) = web(address) {
        cx.open_url(url.as_str());
    }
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
    fn a_look_alike_host_is_told_apart() {
        assert!(told("https://gіtlab.com/x").starts_with("https://xn--"));
        assert_eq!(told("mailto:a@b.c"), "mailto:a@b.c");
        assert_eq!(told(&format!("https://a.b/{}", "é".repeat(500))).chars().count(), SHOWN + 1);
    }
}
