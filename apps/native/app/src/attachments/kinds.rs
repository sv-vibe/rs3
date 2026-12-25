//! What a file is, whether it may be attached, and how the app words it. The limits are those of
//! `packages/contracts/src/chatAttachment.ts`.
use crate::{live::Uploads, model::Attachment};
use rs3_wire::generated::ChatAttachment;
use serde_json::{Value, json};
use std::path::Path;

const KB: u64 = 1024;
const MB: u64 = 1024 * KB;
pub const MAX_ATTACHMENTS: usize = 100;
pub const MAX_IMAGE: u64 = 10 * MB;
/// An image over the limit may still fit once it is made smaller.
pub const MAX_IMAGE_SOURCE: u64 = 50 * MB;
const MAX_IMAGES_TOTAL: u64 = 80 * MB;
pub const MAX_FILE: u64 = 50 * MB;
const MAX_DIRECT_FILE: u64 = 2 * 1024 * MB;
const MAX_INPUT_CHARS: usize = 120_000;
const LONG_PASTE: usize = 32 * 1024;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Image,
    File,
    UnsupportedImage,
}

pub fn extension(name: &str) -> String {
    name.rsplit_once('.').map(|(_, extension)| extension.trim().to_lowercase()).unwrap_or_default()
}

/// Files on disk have no type of their own, so the name decides.
pub fn classify(name: &str) -> (Kind, String) {
    let extension = extension(name);
    let known = |kind, mime: &str| (kind, mime.to_owned());
    match &*extension {
        "png" => known(Kind::Image, "image/png"),
        "jpg" | "jpeg" | "jfif" => known(Kind::Image, "image/jpeg"),
        "gif" => known(Kind::Image, "image/gif"),
        "webp" => known(Kind::Image, "image/webp"),
        "svg" => known(Kind::File, "image/svg+xml"),
        "dng" => known(Kind::File, "image/x-adobe-dng"),
        // No decoder for these is bundled, and models cannot read them.
        "heic" | "heif" => known(Kind::UnsupportedImage, "image/heic"),
        // Elsewhere these names mean a video stream.
        "ts" | "mts" | "cts" => known(Kind::File, "application/octet-stream"),
        _ => {
            let mime = mime_guess::from_ext(&extension).first_raw().unwrap_or("application/octet-stream");
            let is_previewable = matches!(&*extension, "apng" | "avif" | "bmp" | "ico" | "tif" | "tiff");
            known(if mime.starts_with("image/") && !is_previewable { Kind::UnsupportedImage } else { Kind::File }, mime)
        }
    }
}

/// `formatAttachmentSize` of the web app.
pub fn size_label(bytes: u64) -> String {
    match bytes.div_ceil(KB) {
        0 => "0 bytes".into(),
        kilobytes if kilobytes < 1024 => format!("{kilobytes} KB"),
        _ => format!("{:.1} MB", bytes as f64 / MB as f64),
    }
}

/// `formatBytes` of the web app, used on sent messages.
pub fn sent_size_label(bytes: u64) -> String {
    if bytes < KB {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.;
    for unit in ["KB", "MB", "GB", "TB"] {
        // The unit is picked after rounding, so 1023.6 KB reads "1.00 MB".
        let digits = if value < 9.995 { 2 } else if value < 99.95 { 1 } else { 0 };
        if value.round() < 1024. || unit == "TB" {
            return format!("{value:.digits$} {unit}");
        }
        value /= 1024.;
    }
    unreachable!()
}

/// The largest file this device may upload now. None if the server takes none.
pub fn file_limit(uploads: Option<Uploads>) -> Option<u64> {
    let Some(uploads) = uploads else { return Some(MAX_FILE) };
    Some(uploads.max_bytes?.min(if uploads.is_direct { MAX_DIRECT_FILE } else { MAX_FILE }))
}

pub fn too_large(name: &str, size: u64, limit: u64, is_direct: bool) -> String {
    if !is_direct && limit == MAX_FILE && size <= MAX_DIRECT_FILE {
        return format!("'{name}' exceeds the 50 MB attachment limit on this connection. Connect over LAN to attach files up to 2 GB.");
    }
    let limit = match limit {
        limit if limit >= MB && limit % MB == 0 => format!("{} MB", limit / MB),
        limit if limit >= KB && limit % KB == 0 => format!("{} KB", limit / KB),
        limit => format!("{limit} bytes"),
    };
    format!("'{name}' exceeds the {limit} attachment limit.")
}

pub fn unsupported_image(name: &str) -> String {
    format!("'{name}' is not a supported image type. Attach GIF, JPEG, PNG, or WebP images.")
}

/// Why these cannot go out together, if they cannot.
pub fn refuse_total(files: &[Attachment]) -> Option<&'static str> {
    let bytes: u64 = files.iter().filter(|file| file.is_picture()).map(|file| file.size).sum();
    (bytes > MAX_IMAGES_TOTAL).then_some("Images can total up to 80 MiB per message or question response. Use smaller images or send fewer at once.")
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Paste {
    Inline,
    /// So long that a file serves better.
    Fold,
    /// The message could not hold it.
    MustFold,
}

/// `stays` is the length of the message without the selected text, in UTF-16 units.
pub fn measure_paste(text: &str, stays: usize, as_text: bool) -> Paste {
    let exceeds = text.len() > MAX_INPUT_CHARS.saturating_sub(stays) && stays + text.encode_utf16().count() > MAX_INPUT_CHARS;
    match () {
        // The web app leaves a paste made as text inline whatever its length.
        _ if as_text => Paste::Inline,
        _ if exceeds => Paste::MustFold,
        _ if text.len() >= LONG_PASTE => Paste::Fold,
        _ => Paste::Inline,
    }
}

pub fn next_paste_name<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let names: Vec<String> = names.map(str::to_lowercase).collect();
    let candidates = std::iter::once("pasted-text.txt".to_owned()).chain((2..).map(|count| format!("pasted-text-{count}.txt")));
    candidates.into_iter().find(|name| !names.contains(name)).unwrap_or_default()
}

/// A name another computer chose, made safe to create here.
pub fn safe_name(name: &str) -> String {
    let is_bad = |c: char| c.is_control() || "/\\:*?\"<>|".contains(c) || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let name: String = name.chars().map(|c| if is_bad(c) { '_' } else { c }).collect();
    let name = name.trim().trim_end_matches(['.', ' ']);
    let stem = name.split('.').next().unwrap_or("").trim_end().to_uppercase();
    let is_device = matches!(&*stem, "CON" | "PRN" | "AUX" | "NUL") || stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT"));
    match name {
        "" => "file".into(),
        _ if is_device || name.starts_with('.') => format!("_{name}"),
        _ => name.into(),
    }
}

/// Types that show something and run nothing when the system opens them. Web pages are not among
/// them: they can run scripts and reach the internet.
pub fn may_open(name: &str) -> bool {
    const SAFE: &[&str] = &[
        "txt", "md", "log", "csv", "tsv", "json", "pdf", "png", "jpg", "jpeg", "jfif", "gif", "webp", "bmp", "tif", "tiff", "avif", "heic", "heif", "mp3", "wav", "ogg", "flac", "m4a", "mp4", "m4v", "mov", "mkv", "webm", "avi", "docx", "xlsx", "pptx",
        "odt", "ods", "odp", "rtf",
    ];
    SAFE.contains(&&*extension(&safe_name(name)))
}

pub fn file_name(path: &Path) -> String {
    let name = path.file_name().map(|name| name.to_string_lossy().trim().to_owned()).unwrap_or_default();
    if name.is_empty() { "file".into() } else { name }
}

pub fn from_wire(file: &ChatAttachment) -> Option<Attachment> {
    let value = serde_json::to_value(file).ok()?;
    let text = |key: &str| value[key].as_str().map(|text| text.to_owned().into());
    Some(Attachment {
        id: text("id")?,
        name: text("name")?,
        mime: text("mimeType")?,
        size: value["fullSizeBytes"].as_u64().or(value["sizeBytes"].as_u64()).unwrap_or(0),
        is_image: value["type"] == "image",
        is_paste: value["source"]["_tag"] == "pasted-text",
    })
}

pub fn to_wire(file: &Attachment) -> Value {
    let mut value = json!({
        "type": if file.is_image { "image" } else { "file" }, "id": file.id.as_ref(), "name": file.name.as_ref(),
        "mimeType": file.mime.as_ref(), "sizeBytes": file.size,
    });
    if file.is_paste {
        value["source"] = json!({ "_tag": "pasted-text" });
    }
    // Older clients and servers refuse a larger number here.
    if file.size > MAX_FILE {
        value["sizeBytes"] = MAX_FILE.into();
        value["fullSizeBytes"] = file.size.into();
    }
    value
}

/// `deriveThreadTitleSeed` of the web app, for a first message without words.
pub fn title(files: &[Attachment]) -> String {
    match files.iter().filter(|file| file.is_image).count() {
        0 => files.first().map_or("New thread".into(), |file| format!("File: {}", file.name)),
        1 => "Attached image".into(),
        _ => "Attached images".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_as_in_the_web_app() {
        assert_eq!([0, 1, 1024 * 1023 + 512, 1536 * 1024].map(size_label), ["0 bytes", "1 KB", "1.0 MB", "1.5 MB"]);
        assert_eq!([12, 1536, 1024 * 1023 + 614, 50 * MB].map(sent_size_label), ["12 B", "1.50 KB", "1.00 MB", "50.0 MB"]);
    }

    #[test]
    fn a_name_from_a_server_stays_in_its_folder_and_shows_its_type() {
        assert_eq!(safe_name("../../.bashrc"), "_.._.._.bashrc");
        assert_eq!(safe_name("..\\evil.txt"), "_.._evil.txt");
        assert_eq!(safe_name("nul.txt"), "_nul.txt");
        assert_eq!(safe_name(" . "), "file");
        assert!(!may_open("report.pdf.exe") && !may_open("a\u{202e}fdp.exe") && !may_open("x.exe. ") && !may_open("page.html"));
        assert!(may_open("Report.PDF"));
    }

    #[test]
    fn a_paste_folds_by_bytes_and_by_what_the_message_can_hold() {
        assert_eq!(measure_paste(&"é".repeat(16 * 1024), 0, false), Paste::Fold);
        assert_eq!(measure_paste(&"e".repeat(16 * 1024), 0, false), Paste::Inline);
        assert_eq!(measure_paste("words", 119_998, false), Paste::MustFold);
        assert_eq!(measure_paste(&"e".repeat(64 * 1024), 0, true), Paste::Inline);
    }
}
