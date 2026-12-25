//! The links the system hands to the app, such as `rs3-native://threads/<environment>/<thread>`.
use url::Url;

/// Of its own, so that the released app keeps `rs3://`.
pub const SCHEME: &str = "rs3-native";

#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    /// Holds a one-time code, so ask before spending it.
    Pair { address: String, origin: String },
    New { prompt: Option<String> },
    Thread { environment: String, thread: String, prompt: Option<String> },
}

/// Accepts the scheme of any rs3 app, because people copy links from one to the other.
pub fn parse(text: &str) -> Option<Link> {
    let url = Url::parse(text.trim()).ok()?;
    let channel = url.scheme().strip_prefix("rs3")?;
    if !channel.is_empty() && !channel.strip_prefix('-').is_some_and(|name| !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_lowercase())) {
        return None;
    }
    let parameter = |name: &str| url.query_pairs().find(|(key, _)| key == name).map(|(_, value)| value.into_owned());
    let is_bare = matches!(url.path(), "" | "/");
    match url.host_str()? {
        "pair" if is_bare => {
            let address = parameter("pairingUrl").map(|address| address.trim().to_owned()).filter(|address| !address.is_empty())?;
            // Keeps the scheme visible, so that nobody takes HTTP for HTTPS.
            let origin = Url::parse(&address).ok().filter(|url| matches!(url.scheme(), "http" | "https"))?.origin().ascii_serialization();
            Some(Link::Pair { address, origin })
        }
        "new" if is_bare => Some(Link::New { prompt: parameter("prompt") }),
        "threads" => {
            let (environment, thread) = url.path().strip_prefix('/')?.trim_end_matches('/').split_once('/')?;
            let decoded = |part: &str| (!part.is_empty() && !part.contains('/')).then(|| decode(part));
            Some(Link::Thread { environment: decoded(environment)?, thread: decoded(thread)?, prompt: parameter("prompt") })
        }
        _ => None,
    }
}

/// An AppImage is installed nowhere, so it has to tell the system itself that it opens the links.
/// Packages and installers do this for the others.
pub fn register() {
    #[cfg(target_os = "linux")]
    if let (Some(image), Some(data)) = (std::env::var_os("APPIMAGE"), dirs::data_dir()) {
        std::thread::spawn(move || {
            let entry = app_image_entry(&image.to_string_lossy());
            let (folder, name) = (data.join("applications"), format!("{SCHEME}-url.desktop"));
            let path = folder.join(&name);
            if std::fs::read_to_string(&path).is_ok_and(|known| known == entry) {
                return;
            }
            let written = std::fs::create_dir_all(&folder).and_then(|()| std::fs::write(&path, entry));
            if written.is_ok() {
                let _ = std::process::Command::new("xdg-mime").args(["default", &name, &format!("x-scheme-handler/{SCHEME}")]).status();
                let _ = std::process::Command::new("update-desktop-database").arg(&folder).stderr(std::process::Stdio::null()).status();
            }
        });
    }
}

/// Hidden, so that it does not compete with an entry the user made for the app.
#[cfg(target_os = "linux")]
fn app_image_entry(image: &str) -> String {
    // The value is unescaped first and unquoted then.
    let quoted: String = image.chars().flat_map(|char| match char {
        '\\' => "\\\\\\\\".chars().collect::<Vec<_>>(),
        '"' | '`' | '$' => vec!['\\', '\\', char],
        '%' => vec!['%', '%'],
        _ => vec![char],
    }).collect();
    format!("[Desktop Entry]\nType=Application\nName=rs3 native\nExec=\"{quoted}\" %u\nTerminal=false\nNoDisplay=true\nStartupNotify=false\nMimeType=x-scheme-handler/{SCHEME};\n")
}

fn decode(part: &str) -> String {
    // A plus sign means a space only in a query.
    url::form_urlencoded::parse(part.replace('+', "%2B").replace('&', "%26").replace('=', "%3D").as_bytes()).next().map(|(name, _)| name.into_owned()).unwrap_or_default()
}

#[test]
fn links_read_as_in_the_original() {
    let encode = |part: &str| url::form_urlencoded::byte_serialize(part.as_bytes()).collect::<String>();
    for case in super::expected("links").as_array().unwrap() {
        let path = match parse(case[0].as_str().unwrap()) {
            Some(Link::New { .. }) => Some("/new".to_owned()),
            Some(Link::Thread { environment, thread, .. }) => Some(format!("/{}/{}", encode(&environment), encode(&thread))),
            _ => None,
        };
        let expected = case[1].as_str().map(|path| path.split('?').next().unwrap().to_owned());
        assert_eq!(path, expected, "{}", case[0]);
    }
    assert_eq!(parse("rs3-native://new?prompt=hi%20there"), Some(Link::New { prompt: Some("hi there".into()) }));
    assert!(matches!(parse("rs3://pair?pairingUrl=http%3A%2F%2Fh%3A1%2Fpair%23token%3DX"), Some(Link::Pair { address, origin }) if address == "http://h:1/pair#token=X" && origin == "http://h:1"));
    assert_eq!(parse("rs3://pair?pairingUrl=file%3A%2F%2F%2Fetc"), None);
}
