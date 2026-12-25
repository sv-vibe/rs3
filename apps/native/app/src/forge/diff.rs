//! The review page supplies discussions and viewed markers to the shared diff.
use super::widgets::green;
use crate::diffs::{self, DiffView, ViewEvent};
use gpui_kit::{assets::IconName, component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, button::{Button, ButtonVariants as _}, h_flex, v_flex}, *};
pub use rs3_core::diff::{Change as Kind, Excerpt as Line, Kind as Change};
use std::{collections::HashSet, rc::Rc};
pub use diffs::Note;

/// A file the server left out of the diff.
#[derive(Clone, Debug, PartialEq)]
pub struct Withheld {
    pub path: String,
    pub additions: i64,
    pub deletions: i64,
    /// It can be asked for on its own.
    pub readable: bool,
}

/// What is shown. A new value keeps what is folded and scrolled, by path.
#[derive(Default)]
pub struct Changes {
    pub scope: SharedString,
    pub files: Rc<Vec<diffs::File>>,
    pub withheld: Vec<Withheld>,
    pub notes: Vec<Note>,
    /// Paths ticked as viewed. None offers no ticks.
    pub viewed: Option<HashSet<String>>,
    pub can_comment: bool,
    /// More files follow, and `Event::More` asks for them.
    pub has_more: bool,
}

/// The lines a comment is about, first to last, in one file.
#[derive(Clone, Debug)]
pub struct Selection {
    pub path: String,
    pub old_path: String,
    pub start: Line,
    pub end: Line,
}

pub enum Event {
    Comment(Selection),
    Viewed { path: String, viewed: bool },
    /// Read a withheld file.
    Read(String),
    More,
}

type DrawNote = Rc<dyn Fn(&SharedString, &mut Window, &mut App) -> AnyElement>;


pub struct Diff {
    view: Entity<DiffView>,
    changes: Changes,
    draw: DrawNote,
}

impl EventEmitter<Event> for Diff {}
impl Focusable for Diff {
    fn focus_handle(&self, cx: &App) -> FocusHandle { self.view.focus_handle(cx) }
}

impl Diff {
    pub fn new(window: &mut Window, draw: impl Fn(&SharedString, &mut Window, &mut App) -> AnyElement + 'static, cx: &mut Context<Self>) -> Self {
        let view = cx.new(|cx| DiffView::new(window, cx));
        cx.subscribe(&view, |this, _, event, cx| match event {
            ViewEvent::Comment(comment) if this.changes.can_comment && this.changes.scope == comment.section_id => {
                let Some(file) = this.changes.files.iter().find(|f| f.diff.path == comment.file_path) else { return };
                let lines = rs3_core::diff::review_lines(&file.diff, None);
                let (Some(start), Some(end)) = (lines.get(comment.start_index), lines.get(comment.end_index)) else { return };
                cx.emit(Event::Comment(Selection {
                    path: file.diff.path.clone(),
                    old_path: file.diff.previous_path.clone().unwrap_or_else(|| file.diff.path.clone()),
                    start: start.clone(), end: end.clone(),
                }));
            }
            ViewEvent::Open(path) => this.reveal(path, cx),
            _ => {}
        }).detach();
        Self { view, changes: Changes::default(), draw: Rc::new(draw) }
    }

    pub fn set(&mut self, mut changes: Changes, cx: &mut Context<Self>) {
        let owner = cx.weak_entity();
        let review = diffs::Review {
            notes: std::mem::take(&mut changes.notes),
            can_comment: changes.can_comment,
            viewed: changes.viewed.take(),
            draw: self.draw.clone(),
            toggle: Rc::new(move |path, viewed, cx| {
                let _ = owner.update(cx, |_, cx| cx.emit(Event::Viewed { path, viewed }));
            }),
        };
        let (options, folds, _) = diffs::defaults(cx);
        self.view.update(cx, |view, cx| {
            view.set_review(review, cx);
            view.set_options(options, cx);
            view.show(changes.scope.clone(), (changes.scope.clone(), "Pull request".into()), folds, changes.files.to_vec(), cx);
        });
        self.changes = changes;
        cx.notify();
    }

    pub fn remeasure(&mut self, _: &str, cx: &mut Context<Self>) {
        self.view.update(cx, DiffView::remeasure_notes);
    }

    pub fn reveal(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.changes.withheld.iter().any(|f| f.path == path && f.readable) {
            cx.emit(Event::Read(path.to_owned()));
        }
        self.view.update(cx, |view, cx| view.reveal(path.to_owned().into(), cx));
    }
}

impl Render for Diff {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let more = self.changes.has_more.then(|| Button::new("more-files").small().outline().label("Load more files").on_click(cx.listener(|_, _, _, cx| cx.emit(Event::More))));
        let omitted = self.changes.withheld.iter().enumerate().map(|(i, file)| {
            let path = file.path.clone();
            Button::new(("read-file", i)).small().ghost().label(format!("{} +{} −{}", path, file.additions, file.deletions)).disabled(!file.readable).on_click(cx.listener(move |_, _, _, cx| cx.emit(Event::Read(path.clone()))))
        });
        v_flex().size_full().child(div().flex_1().min_h_0().child(self.view.clone())).child(h_flex().id("remaining").max_h(px(100.)).overflow_y_scroll().flex_wrap().children(omitted).children(more))
    }
}

pub fn icon(kind: Kind, cx: &App) -> Icon {
    let (icon, tone) = match kind {
        Kind::Added => (IconName::FilePlus, green(cx)),
        Kind::Deleted => (IconName::FileMinus, cx.theme().danger),
        _ => (IconName::File, cx.theme().muted_foreground),
    };
    Icon::new(icon).size(px(14.)).text_color(tone)
}
