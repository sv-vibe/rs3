//! Text as the views and the server count it.
use std::{fmt::Write as _, ops::Range};

/// The bytes that tell text from anything else.
pub const BINARY_SAMPLE: usize = 512;

/// Names a file's text, so a save can say which text it may replace. Follows `fileContentRevision.ts`.
pub fn revision(contents: &str) -> String {
    let hash = ring::digest::digest(&ring::digest::SHA256, contents.as_bytes());
    let mut name = format!("{}:", contents.encode_utf16().count());
    for byte in hash.as_ref() {
        let _ = write!(name, "{byte:02x}");
    }
    name
}

/// The lines of a text without their ends: `\n`, `\r\n` or a lone `\r`.
pub fn line_ranges(text: &str) -> impl Iterator<Item = Range<usize>> {
    let bytes = text.as_bytes();
    let mut start = Some(0);
    std::iter::from_fn(move || {
        let from = start?;
        let end = bytes[from..].iter().position(|byte| matches!(byte, b'\n' | b'\r')).map(|at| from + at);
        start = end.map(|end| end + if bytes[end..].starts_with(b"\r\n") { 2 } else { 1 });
        Some(from..end.unwrap_or(bytes.len()))
    })
}

/// Finds any line of a large text at once. It keeps every 64th line's start.
#[derive(Debug, Default)]
pub struct LineIndex {
    starts: Vec<usize>,
    pub count: usize,
    /// The longest line, for the width of the view.
    pub longest: usize,
}

const STRIDE: usize = 64;

impl LineIndex {
    pub fn new(text: &str) -> Self {
        let mut index = Self::default();
        let mut length = 0;
        for range in line_ranges(text) {
            if index.count % STRIDE == 0 {
                index.starts.push(range.start);
            }
            if range.len() > length {
                (index.longest, length) = (index.count, range.len());
            }
            index.count += 1;
        }
        index
    }

    pub fn line(&self, text: &str, line: usize) -> Range<usize> {
        let Some(&from) = self.starts.get(line / STRIDE) else { return text.len()..text.len() };
        line_ranges(&text[from..]).nth(line % STRIDE).map_or(text.len()..text.len(), |range| from + range.start..from + range.end)
    }

    /// The line that holds a byte of the text.
    pub fn line_at(&self, text: &str, at: usize) -> usize {
        let block = self.starts.partition_point(|start| *start <= at).saturating_sub(1);
        let from = self.starts.get(block).copied().unwrap_or(0);
        block * STRIDE + line_ranges(&text[from..]).position(|range| from + range.end >= at).unwrap_or(0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Decoded {
    Text(String),
    Binary,
    /// Text in an encoding this app does not read.
    Unknown,
}

fn is_control(byte: u8) -> bool {
    byte < 32 && !matches!(byte, 9 | 10 | 12 | 13) || byte == 127
}

/// Reads a whole file as text. Follows `filePreviewEncoding`.
pub fn decode(bytes: &[u8]) -> Decoded {
    let wide = |bytes: &[u8], big: bool| {
        let units: Vec<u16> = bytes.chunks_exact(2).map(|pair| if big { u16::from_be_bytes([pair[0], pair[1]]) } else { u16::from_le_bytes([pair[0], pair[1]]) }).collect();
        Decoded::Text(String::from_utf16_lossy(&units))
    };
    match bytes {
        [0xff, 0xfe, rest @ ..] => return wide(rest, false),
        [0xfe, 0xff, rest @ ..] => return wide(rest, true),
        _ => {}
    }
    let sample = &bytes[..bytes.len().min(BINARY_SAMPLE)];
    if sample.contains(&0) {
        let high = usize::from(sample[0] != 0);
        let alternates = sample.len() >= 4 && sample.len() % 2 == 0 && sample.iter().enumerate().all(|(at, byte)| if at % 2 == high { *byte == 0 } else { !is_control(*byte) });
        return if alternates { wide(bytes, high == 0) } else { Decoded::Binary };
    }
    let escapes = |at: usize| sample[at] == 0x1b && matches!(sample.get(at + 1), Some(b'[' | b']'));
    let controls = (0..sample.len()).filter(|at| is_control(sample[*at]) && !escapes(*at)).count();
    if controls * 10 > sample.len() || bytes.contains(&0) {
        return Decoded::Binary;
    }
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    std::str::from_utf8(bytes).map_or(Decoded::Unknown, |text| Decoded::Text(text.into()))
}

/// A size for people. Follows `formatAttachmentSize`.
pub fn size_label(bytes: u64) -> String {
    match bytes.div_ceil(1024) {
        0 => "0 bytes".into(),
        kilobytes @ 1..1024 => format!("{kilobytes} KB"),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.),
    }
}
