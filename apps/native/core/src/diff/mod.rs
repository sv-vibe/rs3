//! Diffs as plain data: parsing, order, excerpts for review comments, and what a turn can be
//! rewound to. Nothing here draws or talks to a server.
mod excerpt;
mod order;
mod patch;
mod tool;
mod turns;
mod words;

pub use excerpt::{Excerpt, ReviewComment, find_excerpt, format_excerpt, range_label, review_lines};
pub use order::{Tier, compare_paths, for_review, is_test, tier};
pub use patch::{Change, Contents, FileDiff, Hunk, Kind, Line, parse};
pub use tool::{Recorded, ToolChange, tool_diff, without_whitespace};
pub use turns::{Restore, Turn, can_restore, revert_checkpoint, reverts, turns};
pub use words::changed_words;
#[cfg(test)]
mod tests;
