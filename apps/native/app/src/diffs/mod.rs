//! Changes, file by file: the view that draws any diff, and the panel that shows a thread's.
mod colors;
mod mount;
mod paint;
mod panel;
mod picker;
pub mod revert;
mod rows;
mod tree;
mod view;

pub use mount::{Side, ToggleDiff};
pub use panel::defaults;
pub use panel::{DiffPanel, Event, Scope};
/// For a page that has a diff of its own, such as a merge request's.
#[allow(unused_imports)]
pub use view::{DiffView, Note, Review, Event as ViewEvent, File, Load, Options};

pub fn init(cx: &mut gpui_kit::App) {

    view::init(cx);
    picker::init(cx);
    tree::init(cx);
}
