//! Moving a thread to another node of its group: the agent's request, the dialog behind the menus,
//! and the notice on a thread that moves or has moved.
mod ask;
mod dialog;
mod nodes;
mod notice;

pub use ask::Ask;
pub use dialog::open;
pub use notice::{closed, notice};

use gpui_kit::{
    component::{Disableable as _, Sizable as _, button::{Button, ButtonVariants as _}, h_flex},
    *,
};

const MOVES: &str = "The whole conversation moves, and this copy closes.";
const MOVES_WORKTREE: &str = "The whole conversation moves, and this copy closes. If that node does not see this worktree, it makes its own with your commits and uncommitted changes. Files that Git ignores stay here.";

/// What stands in the way of a move, and a way to look again.
fn obstacle(reason: SharedString, nodes: &Entity<nodes::Nodes>, warning: Hsla, cx: &App) -> Stateful<Div> {
    let (is_asking, nodes) = (nodes.read(cx).is_asking(), nodes.clone());
    h_flex()
        .id("obstacle")
        .role(Role::Status)
        .aria_label(reason.clone())
        .w_full()
        .items_start()
        .gap_2()
        .child(div().flex_1().min_w_0().text_color(warning).child(reason))
        .child(Button::new("check-again").ghost().xsmall().label(if is_asking { "Checking…" } else { "Check again" }).disabled(is_asking).on_click(move |_, _, cx| nodes.update(cx, |nodes, cx| nodes.ask(cx))))
}
