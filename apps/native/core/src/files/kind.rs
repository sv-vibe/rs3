//! Which view a file opens in, from its name. Follows `packages/shared/src/filePreview.ts`.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Image,
    Video,
    Audio,
    Pdf,
    Html,
    Markdown,
    Mermaid,
    Font,
    Archive,
    Sqlite,
    Docx,
    Xlsx,
    Pptx,
    Odt,
    Ods,
    Odp,
    Rtf,
    Ipynb,
    Text,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Image => "image",
            Kind::Video => "video",
            Kind::Audio => "audio",
            Kind::Pdf => "pdf",
            Kind::Html => "html",
            Kind::Markdown => "markdown",
            Kind::Mermaid => "mermaid",
            Kind::Font => "font",
            Kind::Archive => "archive",
            Kind::Sqlite => "sqlite",
            Kind::Docx => "docx",
            Kind::Xlsx => "xlsx",
            Kind::Pptx => "pptx",
            Kind::Odt => "odt",
            Kind::Ods => "ods",
            Kind::Odp => "odp",
            Kind::Rtf => "rtf",
            Kind::Ipynb => "ipynb",
            Kind::Text => "text",
        }
    }
}

/// The part of a name after its last dot, in lower case.
pub fn extension(name: &str) -> String {
    name.rsplit_once('.').map(|(_, extension)| extension.to_lowercase()).unwrap_or_default()
}

pub fn kind(name: &str) -> Kind {
    match extension(name).as_str() {
        "docx" => Kind::Docx,
        "xlsx" => Kind::Xlsx,
        "pptx" => Kind::Pptx,
        "odt" => Kind::Odt,
        "ods" => Kind::Ods,
        "odp" => Kind::Odp,
        "rtf" => Kind::Rtf,
        "ipynb" => Kind::Ipynb,
        "sqlite" | "sqlite3" | "db" => Kind::Sqlite,
        "zip" | "jar" | "tar" | "gz" | "tgz" => Kind::Archive,
        "pdf" => Kind::Pdf,
        "htm" | "html" => Kind::Html,
        "md" | "markdown" | "mdown" | "mkd" | "mdx" => Kind::Markdown,
        "mmd" | "mermaid" => Kind::Mermaid,
        "otf" | "ttf" | "woff" | "woff2" => Kind::Font,
        _ => match media_type(name).and_then(|media| media.split_once('/')) {
            Some(("image", _)) => Kind::Image,
            Some(("video", _)) => Kind::Video,
            Some(("audio", _)) => Kind::Audio,
            _ => Kind::Text,
        },
    }
}

pub fn media_type(name: &str) -> Option<&'static str> {
    Some(match extension(name).as_str() {
        "apng" => "image/apng",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "gif" => "image/gif",
        "ico" => "image/x-icon",
        "jfif" | "jpeg" | "jpg" => "image/jpeg",
        "png" => "image/png",
        "svg" => "image/svg+xml",
        "tif" | "tiff" => "image/tiff",
        "webp" => "image/webp",
        "avi" => "video/x-msvideo",
        "m2t" | "m2ts" => "video/mp2t",
        "m4v" | "mp4" => "video/mp4",
        "mkv" => "video/x-matroska",
        "mov" => "video/quicktime",
        "ogv" => "video/ogg",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "aac" => "audio/aac",
        "m4a" => "audio/mp4",
        "aiff" => "audio/aiff",
        "weba" | "webm-audio" => "audio/webm",
        _ => return None,
    })
}

/// What separates the cells of a file that can be shown as a table.
pub fn delimiter(name: &str) -> Option<char> {
    match extension(name).as_str() {
        "csv" => Some(','),
        "tsv" => Some('\t'),
        _ => None,
    }
}
