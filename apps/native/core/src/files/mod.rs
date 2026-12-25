//! What the file views know without a server: how a file is shown, its text, and its unsaved draft.
mod draft;
mod kind;
mod quote;
mod table;
mod text;
#[cfg(test)]
mod web_tests;

pub use draft::{Change, Draft, Refusal, Session};
pub use kind::{Kind, delimiter, extension, kind, media_type};
pub use quote::{Excerpt, fence_language};
pub use table::{Table, table};
pub use text::{BINARY_SAMPLE, Decoded, LineIndex, decode, line_ranges, revision, size_label};

/// How much of a text file the server sends at once.
pub const TEXT_LIMIT: u64 = 1024 * 1024;
