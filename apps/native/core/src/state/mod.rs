//! What the UI shows, built from server events: the shell (projects and threads) and one open
//! thread. Pure and synchronous. A port of `packages/client-runtime/src/state`;
//! `conformance/` replays recordings through both and compares every step.
//!
//! Both states work the same way:
//! 1. `subscribe()` starts an attempt and returns the input to send, with the resume cursor in it.
//! 2. `receive()` applies one batch of stream items. When it returns true, subscribe again.
//! 3. `take_changes()` says which rows to redraw.
//! 4. `disconnected()` keeps everything on screen and marks it as not live.
mod changes;
mod history;
mod item;
pub mod list;
mod messages;
mod projection;
mod shell;
mod thread;
pub mod worklog;

pub use changes::RowChange;
pub use history::{Gap, History, Seam};
pub use item::Item;
pub use projection::{Projection, Row};
pub use shell::{Shell, ShellChanges, ShellState, ShellStatus};
pub use thread::{HistoryLoad, HistoryRequest, LoadEnd, LoadTarget, ThreadChanges, ThreadState, ThreadStatus};
