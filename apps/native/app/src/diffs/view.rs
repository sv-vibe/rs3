//! A diff of several files in one scrolling list. It is given files and tells what the user asks
//! for; where the files come from, a checkout or a merge request, is its owner's business.
use super::{
    colors::{Colors, color},
    rows::{Lines, Open, Row, STEP, columns, notices},
};
use crate::selection::{Selection, Unit};
use gpui_kit::{
    component::{
        ActiveTheme as _,
        input::{InputEvent, InputState, TextareaState},
    },
    *,
};
use rs3_core::diff::{Change, Contents, Excerpt, FileDiff, ReviewComment, find_excerpt, format_excerpt};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet},
    ops::Range,
    rc::Rc,
    sync::Arc,
};
use unicode_segmentation::UnicodeSegmentation as _;

actions!(diff_view, [Copy, SelectAll, Clear, LineUp, LineDown, PageUp, PageDown, ToStart, ToEnd, ExtendUp, ExtendDown, CommentOnLines, Find, FindNext, FindPrevious, ShiftLeft, ShiftRight]);

pub(super) const LINE: f32 = 20.;
pub(super) const HEADER: f32 = 32.;
pub(super) const GAP: f32 = 24.;
/// Files this close to the viewport are asked for.
const AHEAD: f32 = 600.;

pub(super) fn init(cx: &mut App) {
    crate::keys::local("Diff.Copy.mod+c", "mod+c", "Diff", Copy, cx);
    crate::keys::local("Diff.SelectAll.mod+a", "mod+a", "Diff", SelectAll, cx);
    crate::keys::local("Diff.Clear.escape", "escape", "Diff", Clear, cx);
    crate::keys::local("Diff.LineUp.up", "arrowup", "Diff", LineUp, cx);
    crate::keys::local("Diff.LineDown.down", "arrowdown", "Diff", LineDown, cx);
    crate::keys::local("Diff.ShiftLeft.left", "arrowleft", "Diff", ShiftLeft, cx);
    crate::keys::local("Diff.ShiftRight.right", "arrowright", "Diff", ShiftRight, cx);
    crate::keys::local("Diff.PageUp.pageup", "pageup", "Diff", PageUp, cx);
    crate::keys::local("Diff.PageDown.pagedown", "pagedown", "Diff", PageDown, cx);
    crate::keys::local("Diff.PageUp.shift-space", "shift+space", "Diff", PageUp, cx);
    crate::keys::local("Diff.PageDown.space", "space", "Diff", PageDown, cx);
    crate::keys::local("Diff.ToStart.home", "home", "Diff", ToStart, cx);
    crate::keys::local("Diff.ToEnd.end", "end", "Diff", ToEnd, cx);
    crate::keys::local("Diff.ExtendUp.shift-up", "shift+arrowup", "Diff", ExtendUp, cx);
    crate::keys::local("Diff.ExtendDown.shift-down", "shift+arrowdown", "Diff", ExtendDown, cx);
    crate::keys::local("Diff.CommentOnLines.enter", "enter", "Diff", CommentOnLines, cx);
    crate::keys::local("DiffSurface.Find.mod+f", "mod+f", "DiffSurface", Find, cx);
    crate::keys::local("DiffSurface.Clear.escape", "escape", "DiffSurface", Clear, cx);
    crate::keys::local("DiffSurface.FindNext.f3", "f3", "DiffSurface", FindNext, cx);
    crate::keys::local("DiffSurface.FindPrevious.shift-f3", "shift+f3", "DiffSurface", FindPrevious, cx);
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Load {
    #[default]
    Ready,
    /// Only its name and counts are known so far.
    Waiting,
    Failed,
    /// Too large to show in full.
    Cut,
}

/// One changed file, as the view's owner gives it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct File {
    /// Keeps the file's folds, selection and place when a newer version of it comes.
    pub key: SharedString,
    pub diff: Arc<FileDiff>,
    pub load: Load,
    /// Added and removed lines, which a cut or waiting diff does not hold.
    pub counts: (usize, usize),
    /// The owner can answer `Event::Contents`.
    pub can_expand: bool,
    /// The owner can answer `Event::Image`.
    pub has_image: bool,
}

impl File {
    pub fn new(key: impl Into<SharedString>, diff: FileDiff) -> Self {
        Self { key: key.into(), counts: diff.counts(), diff: Arc::new(diff), ..Default::default() }
    }
}

/// What the user asks of the view's owner. Files are named by key.
pub enum Event {
    /// Waiting files near the viewport, first to last. Asked again until they come.
    Load(Vec<SharedString>),
    Retry(SharedString),
    /// The whole file is needed to show lines the patch leaves out.
    Contents(SharedString),
    Image(SharedString),
    Open(SharedString),
    Comment(ReviewComment),
    RemoveComment(SharedString),
    /// Something the header around the view shows changed: folds or the number of files.
    Changed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Options {
    pub split: bool,
    pub wrap: bool,
    pub is_colorblind: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Side {
    /// The one column of the unified layout.
    Both,
    Old,
    New,
}

pub(super) struct Shown {
    pub file: File,
    pub contents: Option<Arc<Contents>>,
    /// Why the hidden lines cannot be shown.
    pub trouble: Option<SharedString>,
    /// The gap to open, and how, once the contents are here.
    waiting_gap: Option<(usize, Reveal)>,
    pub lines: Rc<Lines>,
    pub open: Open,
    pub folded: bool,
    pub rows: Vec<Row>,
    pub colors: Option<Rc<Colors>>,
    asked: Option<bool>,
    pub image: Option<Option<Arc<Image>>>,
    pub asked_image: bool,
    columns: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Reveal {
    Top,
    Bottom,
    All,
}

impl Shown {
    fn new(file: File) -> Self {
        let mut shown = Shown { file, contents: None, trouble: None, waiting_gap: None, lines: Rc::default(), open: Open::new(), folded: false, rows: vec![], colors: None, asked: None, image: None, asked_image: false, columns: 0 };
        shown.read();
        shown
    }

    fn read(&mut self) {
        self.lines = Rc::new(Lines::new(&self.file.diff, self.contents.as_ref(), self.file.can_expand));
        self.columns = self.lines.all.iter().map(|line| columns(&line.text)).max().unwrap_or(0);
        (self.colors, self.asked) = (None, None);
    }

    pub fn path(&self) -> &str {
        &self.file.diff.path
    }

    /// Whether its lines are on show, so that it takes more than its header.
    pub fn is_open(&self) -> bool {
        !self.folded && self.file.load != Load::Waiting
    }

    fn build(&self, split: bool, after: &HashMap<usize, Vec<Row>>) -> Vec<Row> {
        let mut rows = vec![Row::Header];
        if !self.is_open() {
            return rows;
        }
        let shows_image = self.file.has_image && self.file.diff.hunks.is_empty() && self.file.diff.change != Change::Deleted;
        if shows_image {
            rows.push(Row::Image);
        } else {
            rows.extend(notices(&self.file.diff).into_iter().map(Row::Notice));
        }
        rows.extend(self.trouble.clone().map(Row::Notice));
        rows.extend(self.lines.rows(split, &self.open, after));
        rows.push(Row::End);
        rows
    }
}

/// Whole lines chosen in the gutter, by their place in the file's lines.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Picked {
    pub file: usize,
    pub anchor: usize,
    pub head: usize,
}

impl Picked {
    pub fn lines(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head) + 1
    }
}

pub(super) struct Draft {
    pub key: SharedString,
    pub lines: Range<usize>,
    pub input: Entity<TextareaState>,
    _subscription: Subscription,
}

#[derive(Clone, Copy)]
enum Drag {
    Text(Unit),
    Lines,
    /// The horizontal scrollbar, from where on its thumb.
    Bar(Pixels),
}

pub(super) struct Drawn {
    pub layout: Option<TextLayout>,
    pub bounds: Bounds<Pixels>,
}

/// Where the user was in one scope, kept for coming back to it.
#[derive(Clone, Default)]
struct Kept {
    folded: HashSet<SharedString>,
    opened: HashSet<SharedString>,
    top: Option<(SharedString, usize, Pixels)>,
}

pub(super) struct Finder {
    pub input: Entity<InputState>,
    pub is_open: bool,
    query: String,
    /// In reading order: file, line and the range in it.
    pub hits: Vec<(usize, usize, Range<usize>)>,
    pub at: usize,
    _subscription: Subscription,
}

pub struct DiffView {
    pub(super) review: Option<Review>,
    pub(super) files: Vec<Shown>,
    /// The first row of each file, then the number of rows.
    starts: Vec<usize>,
    pub(super) list: ListState,
    pub focus: FocusHandle,
    pub(super) options: Options,
    folds_by_default: bool,
    scope: SharedString,
    /// Names the scope in comments.
    section: (SharedString, SharedString),
    kept: HashMap<SharedString, Kept>,
    pub(super) shift: Pixels,
    pub(super) columns: usize,
    pub(super) digits: usize,
    pub(super) selection: Option<(Side, Selection)>,
    pub(super) picked: Option<Picked>,
    pub(super) draft: Option<Draft>,
    pub(super) comments: Vec<ReviewComment>,
    drag: Option<(Point<Pixels>, Drag)>,
    /// The reader went to the end; files that arrive there must not push it away.
    pub(super) seeks_end: bool,
    autoscrolling: bool,
    pub(super) drawn: Rc<RefCell<BTreeMap<(usize, Side), Drawn>>>,
    pub(super) code_width: Pixels,
    pub(super) advance: Pixels,
    pub(super) finder: Finder,
    /// A path to show as soon as the diff has it.
    reveal: Option<SharedString>,
}

impl EventEmitter<Event> for DiffView {}

impl Focusable for DiffView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl DiffView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find in diff"));
        let subscription = cx.subscribe_in(&input, window, |this, _, event, _, cx| match event {
            InputEvent::Change => {
                this.search(cx);
                this.go_to_hit(cx);
            }
            InputEvent::PressEnter { shift, .. } => this.next_hit(if *shift { -1 } else { 1 }, cx),
            _ => {}
        });
        DiffView {
            files: vec![],
            starts: vec![0],
            list: ListState::new(0, ListAlignment::Top, px(400.)),
            focus: cx.focus_handle(),
            options: Options::default(),
            folds_by_default: false,
            scope: "".into(),
            section: Default::default(),
            kept: HashMap::new(),
            shift: px(0.),
            columns: 0,
            digits: 1,
            selection: None,
            picked: None,
            draft: None,
            review: None,
            comments: vec![],
            drag: None,
            seeks_end: false,
            autoscrolling: false,
            drawn: Rc::default(),
            code_width: px(0.),
            advance: px(8.),
            finder: Finder { input, is_open: false, query: String::new(), hits: vec![], at: 0, _subscription: subscription },
            reveal: None,
        }
    }

    pub fn options(&self) -> Options {
        self.options
    }

    pub fn set_options(&mut self, options: Options, cx: &mut Context<Self>) {
        if options.split != self.options.split || options.wrap != self.options.wrap {
            let top = self.top_line();
            self.options = options;
            (self.selection, self.shift) = (None, px(0.));
            for index in 0..self.files.len() {
                self.files[index].rows = self.rows_of(index);
            }
            self.count_rows();
            self.list.reset(*self.starts.last().unwrap_or(&0));
            self.hint_heights();
            if let Some((file, line)) = top {
                self.scroll_to_line(file, line, px(0.));
            }
        }
        self.options = options;
        cx.notify();
    }

    /// Shows another diff, or a newer version of the same one. `section` names it in comments.
    pub fn show(&mut self, scope: SharedString, section: (SharedString, SharedString), folds: bool, files: Vec<File>, cx: &mut Context<Self>) {
        self.section = section;
        let is_other = scope != self.scope;
        if is_other {
            if !self.scope.is_empty() {
                let kept = self.keep();
                self.kept.insert(self.scope.clone(), kept);
            }
            (self.selection, self.picked, self.draft, self.drag, self.shift) = (None, None, None, None, px(0.));
            self.seeks_end = false;
            self.files.clear();
            self.scope = scope;
        }
        self.folds_by_default = folds;
        let quote = self.quote();
        let same_files = !is_other && self.files.len() == files.len() && self.files.iter().zip(&files).all(|(shown, file)| shown.file.key == file.key);
        if same_files {
            let mut changed = false;
            for (index, file) in files.into_iter().enumerate() {
                changed |= self.replace(index, file);
            }
            if changed {
                self.follow_quote(quote);
                self.changed(cx);
            }
            return;
        }
        let kept = if is_other { self.kept.get(&self.scope).cloned().unwrap_or_default() } else { self.keep() };
        let mut old: HashMap<SharedString, Shown> = self.files.drain(..).map(|shown| (shown.file.key.clone(), shown)).collect();
        for file in files {
            let folded = if self.folds_by_default { !kept.opened.contains(&file.key) } else { kept.folded.contains(&file.key) };
            let mut shown = match old.remove(&file.key) {
                Some(shown) if shown.file == file => shown,
                Some(mut shown) => {
                    shown.accept(file);
                    shown
                }
                None => Shown::new(file),
            };
            shown.folded = folded;
            self.files.push(shown);
        }
        // Rows are numbered through all files, so nothing that points at one can be kept.
        (self.selection, self.picked) = (None, None);
        self.follow_quote(quote);
        for index in 0..self.files.len() {
            self.files[index].rows = self.rows_of(index);
        }
        self.count_rows();
        self.list.reset(*self.starts.last().unwrap_or(&0));
        self.hint_heights();
        if let Some((key, row, offset)) = kept.top
            && let Some(index) = self.index(&key)
        {
            self.list.scroll_to(ListOffset { item_ix: self.starts[index] + row.min(self.files[index].rows.len() - 1), offset_in_item: offset });
        }
        self.changed(cx);
    }

    /// Gives one file its lines, or a newer version of them.
    pub fn set_file(&mut self, file: File, cx: &mut Context<Self>) {
        let quote = self.quote();
        if let Some(index) = self.index(&file.key)
            && self.replace(index, file)
        {
            self.follow_quote(quote);
            if self.seeks_end {
                self.list.scroll_to_end();
            }
            self.changed(cx);
        }
    }

    fn replace(&mut self, index: usize, file: File) -> bool {
        let shown = &mut self.files[index];
        if shown.file == file {
            return false;
        }
        shown.accept(file);
        if self.picked.is_some_and(|picked| picked.file == index) {
            self.picked = None;
        }
        self.refresh(index);
        true
    }

    /// The lines a comment is being written on, as text that can be found again in a newer diff.
    fn quote(&self) -> Option<String> {
        let draft = self.draft.as_ref()?;
        Some(format_excerpt(&self.files[self.index(&draft.key)?].lines.all[draft.lines.clone()]))
    }

    /// Moves the comment being written to its lines, or gives it up when its file is gone.
    fn follow_quote(&mut self, quote: Option<String>) {
        let Some((quote, draft)) = quote.zip(self.draft.as_ref()) else { return };
        let Some(index) = self.index(&draft.key) else {
            self.draft = None;
            return;
        };
        let (lines, was) = (self.files[index].lines.clone(), draft.lines.clone());
        let Some(last) = lines.all.len().checked_sub(1) else {
            self.draft = None;
            self.picked = None;
            return;
        };
        let found = find_excerpt(&lines.all, &quote, was.start, was.len()).unwrap_or((was.start.min(last), (was.end - 1).min(last)));
        if let Some(draft) = &mut self.draft {
            draft.lines = found.0..found.1 + 1;
        }
        self.picked = Some(Picked { file: index, anchor: found.0, head: found.1 });
        if self.files[index].rows.len() == self.starts.get(index + 1).map_or(0, |end| end - self.starts[index]) {
            self.refresh(index);
        }
    }

    pub(super) fn showing(&self, scope: &SharedString) -> bool {
        self.scope == *scope
    }

    /// Answers `Event::Contents` with the file before and after, or with what went wrong.
    pub fn set_contents(&mut self, key: &str, contents: Result<(String, String), SharedString>, cx: &mut Context<Self>) {
        let Some(index) = self.index(key) else { return };
        let shown = &mut self.files[index];
        let known = contents.and_then(|(old, new)| shown.file.diff.contents(&old, &new).ok_or("This file changed since the diff was loaded. Refresh the diff to expand it.".into()));
        match known {
            Err(trouble) => (shown.trouble, shown.waiting_gap) = (Some(trouble), None),
            Ok(contents) => {
                let old = shown.lines.clone();
                (shown.contents, shown.trouble) = (Some(Arc::new(contents)), None);
                shown.read();
                let waiting = shown.waiting_gap.take();
                let new = shown.lines.clone();
                let place = |line: usize| {
                    let sought = &old.all[line];
                    new.all.iter().position(|line| line.at == sought.at && line.kind == sought.kind).unwrap_or(0)
                };
                if let Some(picked) = self.picked.as_mut().filter(|picked| picked.file == index) {
                    (picked.anchor, picked.head) = (place(picked.anchor), place(picked.head));
                }
                if let Some(draft) = self.draft.as_mut().filter(|draft| draft.key == key) {
                    draft.lines = place(draft.lines.start)..place(draft.lines.end - 1) + 1;
                }
                if let Some((gap, reveal)) = waiting {
                    self.open_gap(index, gap, reveal);
                }
            }
        }
        self.refresh(index);
        self.changed(cx);
    }

    pub fn set_image(&mut self, key: &str, image: Option<Arc<Image>>, cx: &mut Context<Self>) {
        if let Some(index) = self.index(key) {
            self.files[index].image = Some(image);
            self.list.remeasure_items(self.starts[index]..self.starts[index + 1]);
            cx.notify();
        }
    }

    pub fn set_review(&mut self, review: Review, cx: &mut Context<Self>) {
        let paths: HashSet<_> = self.review.iter().chain([&review]).flat_map(|review| review.notes.iter().map(|note| note.path.clone())).collect();
        self.review = Some(review);
        for index in 0..self.files.len() {
            if paths.contains(self.files[index].path()) { self.refresh(index); }
        }
        cx.notify();
    }

    pub fn remeasure_notes(&mut self, cx: &mut Context<Self>) {
        self.list.remeasure();
        cx.notify();
    }

    /// The comments that wait in the composer, to show under their lines.
    pub fn set_comments(&mut self, comments: Vec<ReviewComment>, cx: &mut Context<Self>) {
        if comments == self.comments {
            return;
        }
        let paths: HashSet<String> = self.comments.iter().chain(&comments).map(|comment| comment.file_path.clone()).collect();
        self.comments = comments;
        for index in 0..self.files.len() {
            if paths.contains(self.files[index].path()) {
                self.refresh(index);
            }
        }
        cx.notify();
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.search(cx);
        if let Some(path) = self.reveal.clone()
            && self.go_to_file(&path, cx)
        {
            self.reveal = None;
        }
        cx.emit(Event::Changed);
        cx.notify();
    }

    fn index(&self, key: &str) -> Option<usize> {
        self.files.iter().position(|shown| shown.file.key == key)
    }

    fn keep(&self) -> Kept {
        let keys = |folded: bool| self.files.iter().filter(|shown| shown.folded == folded).map(|shown| shown.file.key.clone()).collect();
        let top = self.list.logical_scroll_top();
        let place = (!self.files.is_empty()).then(|| self.at(top.item_ix)).flatten();
        Kept { folded: keys(true), opened: keys(false), top: place.map(|(file, row)| (self.files[file].file.key.clone(), row, top.offset_in_item)) }
    }

    // Rows

    /// The file and the row in it of a row of the list.
    pub(super) fn at(&self, row: usize) -> Option<(usize, usize)> {
        let file = self.starts.partition_point(|start| *start <= row).checked_sub(1).filter(|file| *file < self.files.len())?;
        Some((file, row - self.starts[file]))
    }

    pub(super) fn start_of(&self, file: usize) -> usize {
        self.starts[file]
    }

    fn row_count(&self) -> usize {
        *self.starts.last().unwrap_or(&0)
    }

    /// The line a row shows on a side.
    pub(super) fn line_at(&self, row: usize, side: Side) -> Option<(usize, usize)> {
        let (file, row) = self.at(row)?;
        let line = match (&self.files[file].rows[row], side) {
            (Row::Line(line), _) => Some(*line),
            (Row::Pair(old, _), Side::Old) => *old,
            (Row::Pair(_, new), Side::New) => *new,
            (Row::Pair(old, new), Side::Both) => new.or(*old),
            _ => None,
        };
        line.map(|line| (file, line))
    }

    pub(super) fn excerpt(&self, file: usize, line: usize) -> &Excerpt {
        &self.files[file].lines.all[line]
    }

    fn rows_of(&self, index: usize) -> Vec<Row> {
        let shown = &self.files[index];
        let mut after: HashMap<usize, Vec<Row>> = HashMap::new();
        if shown.is_open() {
            if let Some(review) = &self.review {
                for (at, note) in review.notes.iter().enumerate().filter(|(_, note)| note.path == shown.path()) {
                    if let Some(line) = shown.lines.all.iter().position(|line| (if note.old { line.old } else { line.new }) == Some(note.line)) {
                        after.entry(line).or_default().push(Row::Comment(at));
                    }
                }
            }
            for (at, comment) in self.comments.iter().enumerate().filter(|(_, comment)| comment.file_path == shown.path() && !comment.text.is_empty()) {
                if let Some((_, end)) = find_excerpt(&shown.lines.all, &comment.diff, comment.start_index, comment.end_index + 1 - comment.start_index) {
                    after.entry(end).or_default().push(Row::Comment(at));
                }
            }
            if let Some(draft) = self.draft.as_ref().filter(|draft| draft.key == shown.file.key) {
                after.entry(draft.lines.end - 1).or_default().push(Row::Draft);
            }
        }
        shown.build(self.options.split, &after)
    }

    fn count_rows(&mut self) {
        let mut total = 0;
        self.starts.clear();
        self.starts.push(0);
        self.starts.extend(self.files.iter().map(|shown| {
            total += shown.rows.len();
            total
        }));
        self.columns = self.files.iter().filter(|shown| shown.is_open()).map(|shown| shown.columns).max().unwrap_or(0);
        let last = |shown: &Shown| shown.lines.all.last().map_or(0, |line| line.at.0.max(line.at.1));
        self.digits = self.files.iter().map(last).max().unwrap_or(0).max(10).ilog10() as usize + 1;
    }

    fn hint_heights(&self) {
        let _ = self.list.clone().with_uniform_item_height(px(LINE));
    }

    /// Brings the rows of one file up to date and keeps everything else in its place.
    pub(super) fn refresh(&mut self, index: usize) {
        let (new, old) = (self.rows_of(index), std::mem::take(&mut self.files[index].rows));
        let before = old.iter().zip(&new).take_while(|(old, new)| old == new).count();
        let after = old[before..].iter().rev().zip(new[before..].iter().rev()).take_while(|(old, new)| old == new).count();
        let start = self.starts[index] + before;
        let (removed, added) = (old.len() - before - after, new.len() - before - after);
        self.files[index].rows = new;
        self.count_rows();
        if removed + added == 0 {
            return;
        }
        self.list.splice(start..start + removed, added);
        self.hint_heights();
        if let Some((_, selection)) = &mut self.selection {
            for place in [&mut selection.origin.0, &mut selection.origin.1, &mut selection.head.0, &mut selection.head.1] {
                if place.0 >= start + removed {
                    place.0 = place.0 - removed + added;
                } else if place.0 >= start {
                    *place = (start + added.saturating_sub(1).min(place.0 - start), 0);
                }
            }
        }
    }

    // Folds and hidden lines

    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    pub fn all_folded(&self) -> bool {
        !self.files.is_empty() && self.files.iter().all(|shown| shown.folded)
    }

    pub fn fold_all(&mut self, folded: bool, cx: &mut Context<Self>) {
        let top = self.at(self.list.logical_scroll_top().item_ix).map(|(file, _)| file);
        self.files.iter_mut().for_each(|shown| shown.folded = folded);
        (self.selection, self.picked) = (None, None);
        for index in 0..self.files.len() {
            self.files[index].rows = self.rows_of(index);
        }
        self.count_rows();
        self.list.reset(self.row_count());
        self.hint_heights();
        if let Some(file) = top {
            self.list.scroll_to(ListOffset { item_ix: self.starts[file], offset_in_item: px(0.) });
        }
        self.changed(cx);
    }

    pub(super) fn toggle_fold(&mut self, index: usize, cx: &mut Context<Self>) {
        let top = self.list.logical_scroll_top();
        let start = self.starts[index];
        let shown = &mut self.files[index];
        shown.folded = !shown.folded;
        let folded = shown.folded;
        self.refresh(index);
        // Folded from its pinned header, the file's own header is above what is shown.
        if folded && top.item_ix > start {
            self.list.scroll_to(ListOffset { item_ix: start, offset_in_item: px(0.) });
        }
        self.changed(cx);
    }

    pub(super) fn reveal_gap(&mut self, index: usize, gap: usize, reveal: Reveal, cx: &mut Context<Self>) {
        if self.files[index].contents.is_some() {
            self.open_gap(index, gap, reveal);
            self.refresh(index);
            self.changed(cx);
        } else if self.files[index].file.can_expand {
            self.files[index].waiting_gap = Some((gap, reveal));
            cx.emit(Event::Contents(self.files[index].file.key.clone()));
        }
    }

    fn open_gap(&mut self, index: usize, gap: usize, reveal: Reveal) {
        let (top, bottom) = self.files[index].open.entry(gap).or_default();
        match reveal {
            Reveal::Top => *top += STEP,
            Reveal::Bottom => *bottom += STEP,
            Reveal::All => *top = usize::MAX / 4,
        }
    }

    // Moving about

    pub(super) fn scroll(&mut self, by: Pixels, cx: &mut Context<Self>) {
        self.seeks_end = false;
        self.list.scroll_by(by);
        cx.notify();
    }

    pub(super) fn furthest_shift(&self) -> Pixels {
        if self.options.wrap { px(0.) } else { (self.advance * self.columns as f32 + px(24.) - self.code_width).max(px(0.)) }
    }

    pub(super) fn shift_by(&mut self, by: Pixels, cx: &mut Context<Self>) {
        let shift = (self.shift + by).clamp(px(0.), self.furthest_shift());
        if shift != self.shift {
            self.shift = shift;
            cx.notify();
        }
    }

    /// The first line at the top of the viewport, by file and place in its lines.
    fn top_line(&self) -> Option<(usize, Option<usize>)> {
        let top = self.list.logical_scroll_top().item_ix;
        let (file, _) = self.at(top)?;
        let line = (top..self.starts[file + 1]).find_map(|row| self.line_at(row, Side::Both)).map(|(_, line)| line);
        Some((file, line.filter(|_| top != self.starts[file])))
    }

    fn row_of(&self, file: usize, line: usize) -> Option<usize> {
        let row = self.files[file].rows.iter().position(|row| matches!(row, Row::Line(at) if *at == line) || matches!(row, Row::Pair(old, new) if *old == Some(line) || *new == Some(line)))?;
        Some(self.starts[file] + row)
    }

    fn scroll_to_line(&mut self, file: usize, line: Option<usize>, above: Pixels) {
        self.seeks_end = false;
        let row = line.and_then(|line| self.row_of(file, line)).unwrap_or(self.starts[file]);
        self.list.scroll_to(ListOffset { item_ix: row, offset_in_item: px(0.) });
        self.list.scroll_by(-above);
    }

    /// Scrolls to a file and unfolds it, now or once it is here.
    pub fn reveal(&mut self, path: SharedString, cx: &mut Context<Self>) {
        self.reveal = (!self.go_to_file(&path, cx)).then_some(path);
    }

    fn go_to_file(&mut self, path: &str, cx: &mut Context<Self>) -> bool {
        let Some(index) = self.files.iter().position(|shown| shown.path() == path) else { return false };
        if self.files[index].folded {
            self.files[index].folded = false;
            self.refresh(index);
        }
        self.list.scroll_to(ListOffset { item_ix: self.starts[index], offset_in_item: px(0.) });
        cx.notify();
        true
    }

    /// Waiting files in or near the viewport. Rows further down are not measured yet, so this goes
    /// by how high they are without comments and wrapped lines.
    pub(super) fn wanted(&self) -> Vec<SharedString> {
        let top = self.list.logical_scroll_top().item_ix;
        let Some((first, row)) = self.at(top) else { return vec![] };
        let mut left = self.list.viewport_bounds().size.height + px(AHEAD);
        let mut wanted = Vec::new();
        for (index, shown) in self.files.iter().enumerate().skip(first) {
            if left <= px(0.) {
                break;
            }
            if shown.file.load == Load::Waiting && !shown.folded {
                wanted.push(shown.file.key.clone());
            }
            left -= px(HEADER) + px(LINE) * (shown.rows.len() - if index == first { row.min(shown.rows.len()) } else { 0 }) as f32;
        }
        wanted
    }

    pub(super) fn ask_colors(&mut self, index: usize, cx: &mut Context<Self>) {
        let dark = cx.theme().is_dark();
        let shown = &mut self.files[index];
        if shown.asked == Some(dark) || shown.lines.all.is_empty() {
            return;
        }
        shown.asked = Some(dark);
        let (key, lines, path, theme) = (shown.file.key.clone(), shown.file.diff.clone(), shown.path().to_owned(), cx.theme().highlight_theme.clone());
        let (contents, can_expand) = (shown.contents.clone(), shown.file.can_expand);
        let work = cx.background_executor().spawn(async move { color(&path, &Lines::new(&lines, contents.as_ref(), can_expand), &theme) });
        let read = Rc::downgrade(&shown.lines);
        cx.spawn(async move |this, cx| {
            let colors = work.await;
            let _ = this.update(cx, |this, cx| {
                // The file may have changed meanwhile.
                if let Some(index) = this.index(&key).filter(|index| std::rc::Weak::ptr_eq(&Rc::downgrade(&this.files[*index].lines), &read)) {
                    this.files[index].colors = Some(Rc::new(colors));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // Selecting

    fn text(&self, row: usize, side: Side) -> &str {
        self.line_at(row, side).map_or("", |(file, line)| &self.excerpt(file, line).text)
    }

    /// The nearest place in the text to a point.
    fn place(&self, at: Point<Pixels>, side: Option<Side>) -> Option<(Side, (usize, usize))> {
        let drawn = self.drawn.borrow();
        let on_side = |(key, _): &(&(usize, Side), &Drawn)| side.is_none_or(|side| key.1 == side);
        let side = side.or_else(|| drawn.iter().find(|(_, drawn)| drawn.bounds.contains(&at)).map(|(key, _)| key.1)).or_else(|| drawn.keys().next().map(|key| key.1))?;
        let mut rows = drawn.iter().filter(on_side).filter(|(key, _)| key.1 == side);
        let first = rows.clone().next()?;
        let ((row, _), found) = rows.by_ref().take_while(|(_, drawn)| drawn.bounds.top() <= at.y).last().unwrap_or(first);
        let text = self.text(*row, side);
        let inside = match &found.layout {
            Some(layout) if at.y < found.bounds.bottom() => super::rows::from_shown(text, layout.index_for_position(at).unwrap_or_else(|near| near)),
            Some(_) => text.len(),
            None => 0,
        };
        Some((side, (*row, inside.min(text.len()))))
    }

    /// The line whose number or code is at a height.
    fn line_near(&self, at: Point<Pixels>) -> Option<(usize, usize)> {
        let drawn = self.drawn.borrow();
        let ((row, side), _) = drawn.iter().filter(|(_, drawn)| drawn.bounds.top() <= at.y).filter(|(key, _)| self.line_at(key.0, key.1).is_some()).max_by_key(|((row, _), drawn)| (*row, drawn.bounds.contains(&point(at.x.max(drawn.bounds.left()), drawn.bounds.center().y))))?;
        self.line_at(*row, *side)
    }

    fn unit(&self, side: Side, (row, at): (usize, usize), unit: Unit) -> ((usize, usize), (usize, usize)) {
        let text = self.text(row, side);
        let range = match unit {
            Unit::Char => at..at,
            Unit::Word => text.split_word_bound_indices().map(|(start, word)| start..start + word.len()).find(|word| at < word.end).unwrap_or(at..text.len()),
            Unit::Paragraph => 0..text.len(),
        };
        ((row, range.start), (row, range.end))
    }

    pub(super) fn press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let extends = event.modifiers.shift;
        let side = self.selection.filter(|_| extends).map(|(side, _)| side);
        let Some((side, place)) = self.place(event.position, side) else { return };
        let unit = [Unit::Char, Unit::Word, Unit::Paragraph][event.click_count.clamp(1, 3) - 1];
        let head = self.unit(side, place, unit);
        match &mut self.selection {
            Some((_, selection)) if extends => selection.head = head,
            selection => *selection = Some((side, Selection { origin: head, head })),
        }
        if self.draft.is_none() {
            self.picked = None;
        }
        self.seeks_end = false;
        self.drag = Some((event.position, Drag::Text(unit)));
        cx.notify();
    }

    pub(super) fn press_number(&mut self, file: usize, line: usize, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        cx.stop_propagation();
        // While a comment is written its lines stay as they are.
        if self.draft.is_some() {
            return;
        }
        self.selection = None;
        match &mut self.picked {
            Some(picked) if event.modifiers.shift && picked.file == file => picked.head = line,
            picked => *picked = Some(Picked { file, anchor: line, head: line }),
        }
        self.drag = Some((event.position, Drag::Lines));
        cx.notify();
    }

    pub(super) fn press_bar(&mut self, at: Point<Pixels>, thumb: Pixels, cx: &mut Context<Self>) {
        self.drag = Some((at, Drag::Bar(at.x - thumb)));
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub(super) fn drag_to(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, drag)) = self.drag else { return };
        self.drag = Some((at, drag));
        match drag {
            Drag::Text(unit) => {
                if let Some((side, selection)) = self.selection
                    && let Some((_, place)) = self.place(at, Some(side))
                {
                    let head = self.unit(side, place, unit);
                    if head != selection.head {
                        self.selection = Some((side, Selection { head, ..selection }));
                        cx.notify();
                    }
                }
            }
            Drag::Lines => {
                let near = self.line_near(at);
                if let (Some(picked), Some((file, line))) = (&mut self.picked, near)
                    && picked.file == file
                    && picked.head != line
                {
                    picked.head = line;
                    cx.notify();
                }
            }
            Drag::Bar(grip) => {
                let (track, furthest) = (self.list.viewport_bounds(), self.furthest_shift());
                let room = track.size.width - self.thumb();
                if room > px(0.) {
                    self.shift = ((at.x - grip - track.left()) / room).clamp(0., 1.) * furthest;
                    cx.notify();
                }
            }
        }
        if !matches!(drag, Drag::Bar(_)) && !self.autoscrolling && self.edge_speed() != px(0.) {
            self.autoscrolling = true;
            cx.on_next_frame(window, |this, window, cx| {
                this.autoscrolling = false;
                let speed = this.edge_speed();
                if let Some((at, _)) = this.drag.filter(|_| speed != px(0.)) {
                    this.scroll(speed, cx);
                    this.drag_to(at, window, cx);
                }
            });
        }
    }

    /// How wide the horizontal scrollbar's thumb is.
    pub(super) fn thumb(&self) -> Pixels {
        let track = self.list.viewport_bounds().size.width;
        (track * (self.code_width / (self.code_width + self.furthest_shift()).max(px(1.)))).max(px(32.))
    }

    fn edge_speed(&self) -> Pixels {
        let (Some((at, _)), view) = (self.drag, self.list.viewport_bounds()) else { return px(0.) };
        if at.y < view.top() + px(HEADER) {
            (at.y - view.top() - px(HEADER)).max(px(-60.))
        } else if at.y > view.bottom() - px(24.) {
            (at.y - view.bottom() + px(24.)).min(px(60.))
        } else {
            px(0.)
        }
    }

    pub(super) fn release(&mut self, cx: &mut Context<Self>) {
        self.drag = None;
        cx.notify();
    }

    /// The selected code, without numbers and markers.
    pub fn selected_text(&self) -> String {
        if let Some((side, selection)) = &self.selection
            && let Some((start, end)) = selection.range()
        {
            let parts = (start.0..=end.0).filter_map(|row| {
                let text = self.line_at(row, *side).map(|_| self.text(row, *side))?;
                Some(selection.within(row, text).map_or("", |range| &text[range]))
            });
            return parts.collect::<Vec<_>>().join("\n");
        }
        let Some(picked) = &self.picked else { return String::new() };
        self.files[picked.file].lines.all[picked.lines()].iter().map(|line| line.text.as_str()).collect::<Vec<_>>().join("\n")
    }

    pub(super) fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let text = self.selected_text();
        if text.is_empty() {
            return cx.propagate();
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    /// Selects the file the selection is in, or the one at the top.
    pub(super) fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        let row = self.selection.map_or(self.list.logical_scroll_top().item_ix, |(_, selection)| selection.head.0.0);
        let side = self.selection.map_or(if self.options.split { Side::New } else { Side::Both }, |(side, _)| side);
        let Some((file, _)) = self.at(row) else { return };
        let end = self.starts[file + 1] - 1;
        let last = (self.starts[file]..end).rev().find(|row| self.line_at(*row, side).is_some());
        if let Some(last) = last {
            let ends = ((self.starts[file], 0), (last, self.text(last, side).len()));
            self.selection = Some((side, Selection { origin: ends, head: ends }));
            cx.notify();
        }
    }

    pub(super) fn clear(&mut self, _: &Clear, window: &mut Window, cx: &mut Context<Self>) {
        if self.finder.is_open {
            self.finder.is_open = false;
            self.finder.hits.clear();
            self.focus.focus(window, cx);
        } else if self.selection.take().is_none() && self.picked.take().is_none() {
            return cx.propagate();
        }
        cx.notify();
    }

    /// Chooses lines from the keyboard, starting at the top of the viewport.
    pub(super) fn extend(&mut self, by: isize, cx: &mut Context<Self>) {
        if self.draft.is_some() {
            return;
        }
        let next = match self.picked {
            Some(picked) => {
                let last = self.files[picked.file].lines.all.len() as isize - 1;
                let mut head = picked.head as isize + by;
                // Hidden lines are stepped over.
                while (0..=last).contains(&head) && self.row_of(picked.file, head as usize).is_none() {
                    head += by;
                }
                if (0..=last).contains(&head) { Picked { head: head as usize, ..picked } } else { picked }
            }
            None => {
                let top = self.list.logical_scroll_top().item_ix;
                let Some((file, line)) = (top..self.row_count()).find_map(|row| self.line_at(row, Side::Both)) else { return };
                Picked { file, anchor: line, head: line }
            }
        };
        (self.picked, self.selection) = (Some(next), None);
        if let Some(row) = self.row_of(next.file, next.head) {
            self.list.scroll_to_reveal_item(row);
            // A line right under the pinned header would be hidden by it.
            if self.list.logical_scroll_top().item_ix + 1 >= row {
                self.list.scroll_by(px(-HEADER));
            }
        }
        cx.notify();
    }

    // Comments

    /// Starts a comment on a line, or on the chosen lines around it.
    pub(super) fn start_comment(&mut self, file: usize, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        let lines = self.picked.filter(|picked| picked.file == file && picked.lines().contains(&line)).map_or(line..line + 1, |picked| picked.lines());
        if let Some(review) = &self.review {
            if review.can_comment {
                let shown = &self.files[file];
                cx.emit(Event::Comment(ReviewComment::new("", (&self.section.0, &self.section.1), shown.path(), lines.start, &shown.lines.all[lines], "")));
            }
            return;
        }
        self.picked = Some(Picked { file, anchor: lines.start, head: lines.end - 1 });
        self.selection = None;
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 10).placeholder("Add a comment…"));
        let subscription = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if let InputEvent::PressEnter { secondary: true, .. } = event {
                this.submit(false, window, cx);
            }
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        let old = self.draft.replace(Draft { key: self.files[file].file.key.clone(), lines, input, _subscription: subscription });
        if let Some(index) = old.and_then(|draft| self.index(&draft.key)).filter(|index| *index != file) {
            self.refresh(index);
        }
        self.refresh(file);
        cx.notify();
    }

    /// Hands the comment over. A quote is one without words.
    pub(super) fn submit(&mut self, quotes: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = &self.draft else { return };
        let text = draft.input.read(cx).value().trim().to_owned();
        if text.is_empty() && !quotes {
            return;
        }
        if let Some(index) = self.index(&draft.key) {
            let shown = &self.files[index];
            let id = uuid::Uuid::new_v4().to_string();
            let comment = ReviewComment::new(&id, (&self.section.0, &self.section.1), shown.path(), draft.lines.start, &shown.lines.all[draft.lines.clone()], &text);
            cx.emit(Event::Comment(comment));
        }
        self.cancel_comment(window, cx);
    }

    pub(super) fn cancel_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picked = None;
        if let Some(index) = self.draft.take().and_then(|draft| self.index(&draft.key)) {
            self.refresh(index);
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    // Finding

    pub(super) fn open_finder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finder.is_open = true;
        let selected = self.selected_text();
        self.finder.input.update(cx, |input, cx| {
            if !selected.is_empty() && !selected.contains('\n') {
                input.set_value(selected, window, cx);
            }
            input.focus(window, cx);
        });
        self.search(cx);
        cx.notify();
    }

    /// Finds the words in every loaded file, also in folded ones.
    fn search(&mut self, cx: &App) {
        let query = if self.finder.is_open { self.finder.input.read(cx).value().to_lowercase() } else { String::new() };
        let mut hits = Vec::new();
        if !query.is_empty() {
            for (file, shown) in self.files.iter().enumerate() {
                for (at, line) in shown.lines.all.iter().enumerate() {
                    let folded = line.text.to_lowercase();
                    // Lower case can be longer than the text it came from; such lines keep their case.
                    let text = if folded.len() == line.text.len() { &folded } else { &line.text };
                    hits.extend(text.match_indices(&query).map(|(start, found)| (file, at, start..start + found.len())));
                }
            }
        }
        if query != self.finder.query {
            let top = self.top_line().map(|(file, line)| (file, line.unwrap_or(0))).unwrap_or_default();
            self.finder.at = hits.iter().position(|hit| (hit.0, hit.1) >= top).unwrap_or(0);
        }
        self.finder.at = self.finder.at.min(hits.len().saturating_sub(1));
        (self.finder.query, self.finder.hits) = (query, hits);
    }

    pub(super) fn next_hit(&mut self, by: isize, cx: &mut Context<Self>) {
        let count = self.finder.hits.len();
        if count > 0 {
            self.finder.at = (self.finder.at as isize + by).rem_euclid(count as isize) as usize;
            self.go_to_hit(cx);
        }
    }

    fn go_to_hit(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some((file, line, range)) = self.finder.hits.get(self.finder.at).cloned() else { return };
        if self.files[file].folded {
            self.files[file].folded = false;
            self.refresh(file);
        }
        let shown = &mut self.files[file];
        if let Some((gap, hidden)) = shown.lines.hiding(line, &shown.open) {
            let open = shown.open.entry(gap).or_default();
            if line - hidden.start < hidden.end - line { open.0 = line - hidden.start + 4 } else { open.1 = hidden.end - line + 3 }
            self.refresh(file);
        }
        let view = self.list.viewport_bounds();
        let row = self.row_of(file, line);
        let on_screen = row.and_then(|row| self.list.bounds_for_item(row)).is_some_and(|row| row.top() >= view.top() + px(HEADER) && row.bottom() <= view.bottom());
        if !on_screen {
            self.scroll_to_line(file, Some(line), view.size.height / 3.);
        }
        let text = &self.excerpt(file, line).text;
        let left = self.advance * columns(&text[..range.start]) as f32;
        if left < self.shift || left > self.shift + self.code_width - px(80.) {
            self.shift = (left - self.code_width / 3.).clamp(px(0.), self.furthest_shift());
        }
    }

    /// The hits in a line, and which of them is the current one.
    pub(super) fn hits_in(&self, file: usize, line: usize) -> impl Iterator<Item = (Range<usize>, bool)> + '_ {
        let first = self.finder.hits.partition_point(|hit| (hit.0, hit.1) < (file, line));
        self.finder.hits[first..].iter().enumerate().take_while(move |(_, hit)| (hit.0, hit.1) == (file, line)).map(move |(index, hit)| (hit.2.clone(), first + index == self.finder.at))
    }
}

impl Shown {
    /// Takes a newer version. What the user opened stays open only while the lines are the same.
    fn accept(&mut self, file: File) {
        let is_same = self.file.diff == file.diff;
        self.file = file;
        self.asked_image = false;
        if !is_same {
            (self.contents, self.trouble, self.waiting_gap) = (None, None, None);
            self.open.clear();
            self.read();
        }
    }
}

pub struct Note {
    pub key: SharedString,
    pub path: String,
    pub old: bool,
    pub line: usize,
}

pub struct Review {
    pub notes: Vec<Note>,
    pub can_comment: bool,
    pub viewed: Option<HashSet<String>>,
    pub draw: Rc<dyn Fn(&SharedString, &mut Window, &mut App) -> AnyElement>,
    pub toggle: Rc<dyn Fn(String, bool, &mut App)>,
}
