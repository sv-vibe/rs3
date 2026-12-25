//! Links that a server, a forge or an agent gave.
use gpui_kit::App;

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

#[test]
fn only_web_pages_are_opened() {
    for url in ["file:///etc/passwd", r"\\host\share\run.exe", "//host/share", "ms-msdt:/id", "C:/run.exe", "javascript:alert(1)", "smb://host/share", "", "https://"] {
        assert_eq!(web(url), None, "{url}");
    }
    assert_eq!(web("https://gitlab.example/a/b/-/merge_requests/1").unwrap().as_str(), "https://gitlab.example/a/b/-/merge_requests/1");
}
