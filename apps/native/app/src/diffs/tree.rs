//! The changed files as a tree beside the diff.
use super::{colors::Palette, paint::status};
use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme as _, Icon, h_flex},
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::diff::Change;
use std::{collections::HashSet, ops::Range};

actions!(diff_tree, [Up, Down, Fold, Unfold, Open, BackToDiff]);

pub(super) fn init(cx: &mut App) {
    crate::keys::local("DiffTree.Up.up", "arrowup", "DiffTree", Up, cx);
    crate::keys::local("DiffTree.Down.down", "arrowdown", "DiffTree", Down, cx);
    crate::keys::local("DiffTree.Fold.left", "arrowleft", "DiffTree", Fold, cx);
    crate::keys::local("DiffTree.Unfold.right", "arrowright", "DiffTree", Unfold, cx);
    crate::keys::local("DiffTree.Open.enter", "enter", "DiffTree", Open, cx);
    crate::keys::local("DiffTree.Open.space", "space", "DiffTree", Open, cx);
    crate::keys::local("DiffTree.BackToDiff.escape", "escape", "DiffTree", BackToDiff, cx);
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    /// The whole path, for a folder without a trailing slash.
    pub path: SharedString,
    pub name: SharedString,
    pub depth: usize,
    /// None for a folder.
    pub change: Option<Change>,
}

/// Rows of a tree in the order the files come, each folder where its first file is. Folders that
/// only hold another folder share a row with it.
pub fn nodes(files: &[(SharedString, Change)], folded: &HashSet<SharedString>) -> Vec<Node> {
    let mut nodes = Vec::new();
    let all: Vec<(Vec<&str>, Change)> = files.iter().map(|(path, change)| (path.split('/').collect(), *change)).collect();
    fill(&all, 0, 0, folded, &mut nodes);
    nodes
}

fn fill(files: &[(Vec<&str>, Change)], from: usize, depth: usize, folded: &HashSet<SharedString>, nodes: &mut Vec<Node>) {
    let mut done: HashSet<&str> = HashSet::new();
    for (parts, change) in files {
        if parts.len() == from + 1 {
            nodes.push(Node { path: parts.join("/").into(), name: parts[from].to_owned().into(), depth, change: Some(*change) });
            continue;
        }
        if !done.insert(parts[from]) {
            continue;
        }
        let inside: Vec<(Vec<&str>, Change)> = files.iter().filter(|(other, _)| other.len() > from + 1 && other[from] == parts[from]).cloned().collect();
        let mut to = from + 1;
        while inside.iter().all(|(other, _)| other.len() > to + 1 && other[to] == inside[0].0[to]) {
            to += 1;
        }
        let path = SharedString::from(parts[..to].join("/"));
        nodes.push(Node { path: path.clone(), name: parts[from..to].join("/").into(), depth, change: None });
        if !folded.contains(&path) {
            fill(&inside, to, depth + 1, folded, nodes);
        }
    }
}

pub struct FileTree {
    files: Vec<(SharedString, Change)>,
    folded: HashSet<SharedString>,
    nodes: Vec<Node>,
    at: usize,
    pub focus: FocusHandle,
    scroll: UniformListScrollHandle,
    pub is_colorblind: bool,
}

/// The path of a file to show.
pub struct Picked(pub SharedString);
impl EventEmitter<Picked> for FileTree {}

impl FileTree {
    pub fn new(cx: &mut Context<Self>) -> Self {
        FileTree { files: vec![], folded: HashSet::new(), nodes: vec![], at: 0, focus: cx.focus_handle(), scroll: UniformListScrollHandle::new(), is_colorblind: false }
    }

    pub fn set(&mut self, files: Vec<(SharedString, Change)>, cx: &mut Context<Self>) {
        if files != self.files {
            self.files = files;
            self.nodes = nodes(&self.files, &self.folded);
            self.at = self.at.min(self.nodes.len().saturating_sub(1));
            cx.notify();
        }
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        self.at = (self.at as isize + by).clamp(0, self.nodes.len().max(1) as isize - 1) as usize;
        self.scroll.scroll_to_item(self.at, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn act(&mut self, index: usize, cx: &mut Context<Self>) {
        self.at = index;
        match self.nodes.get(index).cloned() {
            Some(Node { path, change: Some(_), .. }) => cx.emit(Picked(path)),
            Some(node) => self.fold(index, !self.folded.contains(&node.path), cx),
            None => {}
        }
        cx.notify();
    }

    fn fold(&mut self, index: usize, folds: bool, cx: &mut Context<Self>) {
        if let Some(node) = self.nodes.get(index).filter(|node| node.change.is_none()) {
            if folds { self.folded.insert(node.path.clone()) } else { self.folded.remove(&node.path) };
            self.nodes = nodes(&self.files, &self.folded);
            cx.notify();
        }
    }

    fn rows(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let colors = cx.theme().colors;
        let palette = Palette::new(self.is_colorblind, cx);
        let is_focused = self.focus.is_focused(window);
        range
            .filter_map(|index| Some((index, self.nodes.get(index)?.clone())))
            .map(|(index, node)| {
                let is_open = !self.folded.contains(&node.path);
                let mark = node.change.map(|change| status(change, &palette, cx));
                let icon = match node.change {
                    Some(_) => IconName::File,
                    None if is_open => IconName::ChevronDown,
                    None => IconName::ChevronRight,
                };
                let label = mark.map_or(node.name.to_string(), |(_, word, _)| format!("{}, {word}", node.name));
                h_flex()
                    .id(("node", index))
                    .test_support()
                    .role(Role::TreeItem)
                    .aria_label(label)
                    .aria_level(node.depth + 1)
                    .when(node.change.is_none(), |row| row.aria_expanded(is_open))
                    .w_full()
                    .h(px(26.))
                    .gap(px(6.))
                    .pl(px(8. + 12. * node.depth as f32))
                    .pr_2()
                    .text_xs()
                    .cursor_pointer()
                    .when(index == self.at && is_focused, |row| row.bg(colors.accent))
                    .hover(|row| row.bg(colors.accent))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.focus.focus(window, cx);
                        this.act(index, cx);
                    }))
                    .child(Icon::new(icon).size(px(13.)).flex_none().text_color(colors.muted_foreground))
                    .child(div().flex_1().min_w_0().truncate().when_some(mark, |name, (_, _, color)| name.text_color(color)).child(node.name))
                    .children(mark.map(|(letter, _, color)| div().flex_none().text_color(color).child(letter)))
                    .into_any_element()
            })
            .collect()
    }
}

impl Render for FileTree {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("diff-tree")
            .test_support()
            .key_context("DiffTree")
            .role(Role::Tree)
            .aria_label("Changed files")
            .size_full()
            .track_focus(&self.focus)
            .tab_index(0)
            .on_action(cx.listener(|this, _: &Up, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &Down, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &Fold, _, cx| this.fold(this.at, true, cx)))
            .on_action(cx.listener(|this, _: &Unfold, _, cx| this.fold(this.at, false, cx)))
            .on_action(cx.listener(|this, _: &Open, _, cx| this.act(this.at, cx)))
            .child(uniform_list("nodes", self.nodes.len(), cx.processor(Self::rows)).track_scroll(&self.scroll).size_full())
    }
}

#[cfg(test)]
mod tests {
    use super::{Change, nodes};
    use gpui_kit::SharedString;

    #[test]
    fn folders_come_where_their_first_file_is_and_lone_ones_share_a_row() {
        let files: Vec<(SharedString, Change)> = ["apps/web/src/a.ts", "apps/web/src/lib/b.ts", "zoo.md", "apps/web/src/c.ts"].map(|path| (path.into(), Change::Modified)).to_vec();
        let names = |folded: &[&'static str]| nodes(&files, &folded.iter().map(|path| SharedString::from(*path)).collect()).into_iter().map(|node| format!("{}{}", " ".repeat(node.depth), node.name)).collect::<Vec<_>>();
        assert_eq!(names(&[]), ["apps/web/src", " a.ts", " lib", "  b.ts", " c.ts", "zoo.md"]);
        assert_eq!(names(&["apps/web/src"]), ["apps/web/src", "zoo.md"]);
    }
}
