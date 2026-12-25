//! What a paste holds, and copying an image out.
use super::{kinds::file_name, pictures};
use gpui_kit::{App, ClipboardEntry, ClipboardItem, ImageFormat, Task};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub enum Clip {
    Files(Vec<PathBuf>),
    /// Its bytes and the name it gets.
    Image(Vec<u8>, &'static str),
    Text(String),
    Empty,
}

/// Decides between the forms in which one copy can be offered, as
/// `shouldHandleComposerAttachmentPaste` of the web app does.
pub fn sort(item: ClipboardItem, as_text: bool) -> Clip {
    let (mut paths, mut image, mut text) = (Vec::new(), None, String::new());
    for entry in item.entries {
        match entry {
            ClipboardEntry::ExternalPaths(found) => paths.extend(found.paths().iter().cloned()),
            ClipboardEntry::Image(found) => image = image.or(name_for(found.format()).map(|name| (found.bytes, name))),
            ClipboardEntry::String(found) => text.push_str(found.text()),
        }
    }
    let lines = || text.lines().filter(|line| !line.trim().is_empty());
    if as_text && !text.is_empty() {
        return Clip::Text(text);
    }
    // A file manager may add the names of the files it copied.
    if !paths.is_empty() && lines().all(|line| paths.iter().any(|path| file_name(path) == line.trim() || path.as_os_str() == line.trim())) {
        return Clip::Files(paths);
    }
    match image {
        // A browser may add an image's address; a word processor adds a picture of the text it copied.
        Some((bytes, name)) if lines().count() == 0 || lines().count() == 1 && is_address(text.trim()) => Clip::Image(bytes, name),
        _ if text.is_empty() => Clip::Empty,
        _ => Clip::Text(text),
    }
}

fn is_address(text: &str) -> bool {
    ["http://", "https://", "file://", "data:image/", "blob:"].iter().any(|scheme| text.starts_with(scheme)) && !text.contains(char::is_whitespace)
}

fn name_for(format: ImageFormat) -> Option<&'static str> {
    Some(match format {
        ImageFormat::Png | ImageFormat::Bmp | ImageFormat::Tiff => "image.png",
        ImageFormat::Jpeg => "image.jpg",
        ImageFormat::Gif => "image.gif",
        ImageFormat::Webp => "image.webp",
        ImageFormat::Svg => "image.svg",
        _ => return None,
    })
}

/// Puts an image on the clipboard for any app to paste.
#[cfg(not(target_os = "linux"))]
pub fn copy_image(bytes: Vec<u8>, cx: &mut App) -> Task<Result<(), String>> {
    let png = cx.background_executor().spawn(async move { pictures::png(&bytes) });
    cx.spawn(async move |cx| {
        let png = png.await.map_err(|refusal| refusal.text("image"))?;
        cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_image(&gpui_kit::Image::from_bytes(ImageFormat::Png, png))));
        Ok(())
    })
}

#[cfg(target_os = "linux")]
pub use linux::*;

#[cfg(target_os = "linux")]
mod linux {
    //! gpui offers only text to other apps here, and does not read the lists of files they offer.
    use super::*;
    use arboard::{Clipboard, ImageData};
    use std::sync::Mutex;

    /// X11 serves what was copied only while this lives.
    static CLIPBOARD: Mutex<Option<Clipboard>> = Mutex::new(None);

    fn with<T>(act: impl FnOnce(&mut Clipboard) -> Result<T, arboard::Error>) -> Result<T, String> {
        let mut held = CLIPBOARD.lock().unwrap_or_else(|broken| broken.into_inner());
        if held.is_none() {
            *held = Some(Clipboard::new().map_err(|error| error.to_string())?);
        }
        act(held.as_mut().expect("just set")).map_err(|error| error.to_string())
    }

    pub fn copy_image(bytes: Vec<u8>, cx: &mut App) -> Task<Result<(), String>> {
        cx.background_executor().spawn(async move {
            let pixels = pictures::pixels(&bytes).map_err(|refusal| refusal.text("image"))?;
            let (width, height) = (pixels.width() as usize, pixels.height() as usize);
            with(|clipboard| clipboard.set_image(ImageData { width, height, bytes: pixels.into_raw().into() }))
        })
    }

    /// Whether text may be a file manager's list of copied files.
    pub fn may_be_files(text: &str) -> bool {
        let mut lines = text.lines().filter(|line| !line.trim().is_empty()).peekable();
        lines.peek().is_some() && lines.all(|line| line.starts_with('/') || line.starts_with("file://"))
    }

    /// The files another app copied. Waits for that app, so never call it on the UI thread.
    pub fn copied_files() -> Vec<PathBuf> {
        with(|clipboard| clipboard.get().file_list()).unwrap_or_default()
    }

    /// The text beside a copied image, which gpui leaves out on X11.
    pub fn copied_text() -> Option<String> {
        with(|clipboard| clipboard.get_text()).ok().filter(|text| !text.trim().is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{ClipboardString, ExternalPaths, Image};

    #[test]
    fn a_paste_is_what_was_copied_and_not_its_byproduct() {
        let image = || ClipboardEntry::Image(Image::from_bytes(ImageFormat::Png, vec![1]));
        let text = |text: &str| ClipboardEntry::String(ClipboardString::new(text.into()));
        let files = || ClipboardEntry::ExternalPaths(ExternalPaths(vec![PathBuf::from("/a/one.txt")].into()));
        let sorted = |entries, as_text| sort(ClipboardItem { entries }, as_text);
        let picture = Clip::Image(vec![1], "image.png");
        assert_eq!(sorted(vec![image()], true), picture);
        assert_eq!(sorted(vec![text("https://example.org/a.png"), image()], false), picture);
        assert_eq!(sorted(vec![text("two words"), image()], false), Clip::Text("two words".into()));
        assert_eq!(sorted(vec![text("one.txt"), files(), image()], false), Clip::Files(vec!["/a/one.txt".into()]));
        assert_eq!(sorted(vec![text("one.txt"), files()], true), Clip::Text("one.txt".into()));
    }
}
