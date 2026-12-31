//! The conversation: one virtualized list of rows, with selection, following and gradual reveal.
mod cell;
mod cite;
pub use cite::Card;
mod draw;
pub use draw::summary_label;
mod find;
mod folds;
pub mod images;
pub mod item;
mod languages;
pub mod math;
mod queue;
mod rail;
mod section;
pub mod time;
mod viewer;

use crate::{
    live::Live,
    markdown::{self, Kind, Row, Target},
    model::{Change, Item, Model, Sync, split},
    selection::{self, Place, Selection, Unit},
};
use cell::Drawn;
use gpui_kit::{
    assets::icon_assets,
    component::{ActiveTheme as _, menu::{PopupMenu, PopupMenuItem}, scroll::Scrollbar},
    prelude::FluentBuilder as _,
    *,
};
use images::Images;
use item::{Fold, Kind as Of};
use section::{EVERYTHING, Section, estimate};
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    time::Duration,
};
use unicode_segmentation::UnicodeSegmentation as _;

actions!(timeline, [Copy, SelectAll, Deselect, LineUp, LineDown, PageUp, PageDown, ToStart, ToEnd, ToBar]);

/// Goes to the message of the user's before or after what is on screen.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = timeline, no_json)]
pub enum Jump {
    Previous,
    Next,
}

/// Moves the end of the selection.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = timeline, no_json)]
enum Extend {
    Left,
    Right,
    WordLeft,
    WordRight,
    Up,
    Down,
    LineStart,
    LineEnd,
    Start,
    End,
}

icon_assets!(pub Icons, [ArrowRightLeft, Brain, CalendarClock, CircleStop, Clock3, Code, Eraser, GitFork, GitPullRequest, Hammer, Image, ImageOff, ListTodo, MessageCircle, MessagesSquare, Minimize2, Paperclip, Pencil, Quote, Redo2, Reply, SquarePen, Terminal, TextWrap, Wrench, Zap]);

const REVEAL_EVERY: Duration = Duration::from_millis(33);

pub fn init(cx: &mut App) {
    math::init(cx);
    crate::keys::local("Timeline.ctrl+c", "ctrl+c", "Timeline", Copy, cx);
    crate::keys::local("Timeline.ctrl+a", "ctrl+a", "Timeline", SelectAll, cx);
    crate::keys::local("Timeline.escape", "escape", "Timeline", Deselect, cx);
    cx.bind_keys([KeyBinding::new("tab", ToBar, Some("Timeline"))]);
    crate::keys::local("Timeline.arrowup", "arrowup", "Timeline", LineUp, cx);
    crate::keys::local("Timeline.arrowdown", "arrowdown", "Timeline", LineDown, cx);
    crate::keys::local("Timeline.pageup", "pageup", "Timeline", PageUp, cx);
    crate::keys::local("Timeline.pagedown", "pagedown", "Timeline", PageDown, cx);
    crate::keys::local("Timeline.home", "home", "Timeline", ToStart, cx);
    crate::keys::local("Timeline.end", "end", "Timeline", ToEnd, cx);
    crate::keys::local("Timeline.shift+arrowleft", "shift+arrowleft", "Timeline", Extend::Left, cx);
    crate::keys::local("Timeline.shift+arrowright", "shift+arrowright", "Timeline", Extend::Right, cx);
    crate::keys::local("Timeline.ctrl+shift+arrowleft", "ctrl+shift+arrowleft", "Timeline", Extend::WordLeft, cx);
    crate::keys::local("Timeline.ctrl+shift+arrowright", "ctrl+shift+arrowright", "Timeline", Extend::WordRight, cx);
    crate::keys::local("Timeline.shift+arrowup", "shift+arrowup", "Timeline", Extend::Up, cx);
    crate::keys::local("Timeline.shift+arrowdown", "shift+arrowdown", "Timeline", Extend::Down, cx);
    crate::keys::local("Timeline.shift+home", "shift+home", "Timeline", Extend::LineStart, cx);
    crate::keys::local("Timeline.shift+end", "shift+end", "Timeline", Extend::LineEnd, cx);
    crate::keys::local("Timeline.ctrl+shift+home", "ctrl+shift+home", "Timeline", Extend::Start, cx);
    crate::keys::local("Timeline.ctrl+shift+end", "ctrl+shift+end", "Timeline", Extend::End, cx);
    find::init(cx);
    viewer::init(cx);
}

pub enum Event {
    /// A key typed while the timeline has focus, meant for the composer.
    Typed(String),
    /// Show another thread.
    Open(SharedString),
    OpenItem(SharedString),
    /// Show an HTML file as a page.
    OpenPage(String),
    OpenDiff(SharedString),
    EditFrom(SharedString),
    /// Opens a queued message in the message box, by its run, or puts it back.
    EditQueued(SharedString),
    CancelQueued,
    /// The record of a reply to a response.
    Reply(serde_json::Value),
    Cite(rs3_core::cite::Citation),
    /// Go to a quoted place, in whatever thread it is.
    Show(rs3_core::cite::Citation),
}

pub struct Timeline {
    pub rewinds: std::collections::HashSet<SharedString>,
    pub rewinding: bool,
    /// It stands in a narrow column, whatever the window's width.
    pub is_narrow: bool,
    model: Entity<Model>,
    attachments: Entity<crate::attachments::Attachments>,
    live: Entity<Live>,
    /// What the conversation leaves free on its right, for the details card.
    side: Pixels,
    /// What the terminal takes from the bottom of the window.
    below: Pixels,
    thread: SharedString,
    sections: Vec<Section>,
    skills: Rc<HashSet<String>>,
    /// Every row in the list, and the item each belongs to.
    rows: Vec<Rc<Row>>,
    owners: Vec<usize>,
    /// The items that are messages of the user's.
    marks: Vec<usize>,
    /// The mark under the pointer, or chosen with the keyboard.
    mark: Option<usize>,
    rail_focus: FocusHandle,
    /// The rows, and below them one item for the messages that wait.
    list: ListState,
    drawn: Drawn,
    fold_width: Rc<std::cell::Cell<Pixels>>,
    selection: Option<Selection>,
    drag: Option<(Point<Pixels>, Unit)>,
    autoscrolling: bool,
    /// The next change comes from something the reader opened, which must not scroll away.
    is_opening: bool,
    /// The link under the pointer: a row and an offset in it.
    hovered: Option<Place>,
    /// Where the hovered web link was drawn last, and where it leads.
    leads: Option<(Bounds<Pixels>, SharedString)>,
    pointer: Option<Point<Pixels>>,
    /// The item under the pointer, whose buttons show.
    over: Option<usize>,
    shows_queue: bool,
    revealing: Option<Task<()>>,
    /// Redraws once a second while a duration on screen grows.
    ticking: Option<Task<()>>,
    ticks: bool,
    /// Where each thread was scrolled to when it was left, unless it was at the end.
    left_at: HashMap<SharedString, ListOffset>,
    /// The newest message of the user's, to notice another one.
    asked: Option<SharedString>,
    /// How many messages are on their way, to notice another one.
    sent: usize,
    /// A place to bring into view once it has been laid out.
    aim: Option<Place>,
    bar: cite::Bar,
    /// A quoted place to go to once it is loaded, and how much was loaded for it.
    sought: Option<(rs3_core::cite::Citation, usize)>,
    images: Images,
    find: Option<find::Search>,
    menu: Option<(Point<Pixels>, Entity<PopupMenu>, Subscription)>,
    pub focus: FocusHandle,
}

impl EventEmitter<Event> for Timeline {}

#[cfg(feature = "bench")]
impl Timeline {
    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    pub fn has_drawn(&self) -> bool {
        !self.drawn.borrow().is_empty()
    }

    pub fn center(&self) -> Point<Pixels> {
        self.list.viewport_bounds().center()
    }

    /// The first row on screen and where its top is, to see whether anything moved.
    pub fn describe_top(&self) -> String {
        let Some((index, bounds)) = self.first_visible() else { return String::new() };
        let Some(row) = self.rows.get(index) else { return String::new() };
        let top = f32::from(bounds.top() - self.list.viewport_bounds().top());
        format!("{} @ {top:.1} of row {index}, following {}", row.text.chars().take(50).collect::<String>(), self.list.is_following_tail())
    }
}

impl Timeline {
    /// Leaves this much free on the right of the conversation, and notes the height of the terminal
    /// below it. Says whether that changed.
    pub fn set_side(&mut self, side: Pixels, below: Pixels) -> bool {
        let changed = self.side != side;
        if changed {
            self.side = side;
            self.list.remeasure();
        }
        std::mem::replace(&mut self.below, below) != below || changed
    }

    pub fn new(model: Entity<Model>, live: Entity<Live>, attachments: Entity<crate::attachments::Attachments>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.subscribe_in(&model, window, |this, _, change, window, cx| match change {
            Change::Items { thread, at, removed, added } if *thread == this.thread => this.update_items(*at, *removed, *added, window, cx),
            Change::Details(thread) if *thread == this.thread => {
                let sending = this.sending(cx);
                if sending > std::mem::replace(&mut this.sent, sending) {
                    this.list.set_follow_mode(FollowMode::Tail);
                }
                this.measure_end();
                cx.notify();
            }
            // Told while Live is being updated, so it can only be read afterwards.
            Change::Environments => cx.defer_in(window, |this, _, cx| this.learn_skills(cx)),
            _ => {}
        })
        .detach();
        // Another font size changes every height.
        cx.observe_global::<crate::preferences::Current>(|this, cx| {
            this.apply_visibility(cx);
            this.sections.iter_mut().for_each(|section| {
                section.bubble = None;
                section.body_fold.measured = None;
            });
            this.list.remeasure();
            cx.notify();
        })
        .detach();
        cx.observe(&attachments, |_, _, cx| cx.notify()).detach();
        let focus = cx.focus_handle();
        // A focused link or button can scroll out of the list; keys must still reach the conversation.
        cx.on_focus_out(&focus, window, |this, event, window, cx| {
            if window.focused(cx).is_none_or(|focused| event.blurred == focused) {
                window.focus(&this.focus, cx);
            }
        })
        .detach();
        let list = ListState::new(0, ListAlignment::Top, px(600.));
        list.set_follow_mode(FollowMode::Tail);
        Timeline {
            is_narrow: false,
            side: px(0.),
            below: px(0.),
            marks: vec![],
            mark: None,
            rail_focus: cx.focus_handle(),
            pointer: None,
            over: None,
            shows_queue: false,
            sent: 0,
            rewinds: Default::default(), rewinding: false,
            model,
            attachments,
            live,
            thread: SharedString::default(),
            sections: vec![],
            skills: Default::default(),
            rows: vec![],
            owners: vec![],
            list,
            drawn: Default::default(),
            fold_width: Default::default(),
            selection: None,
            drag: None,
            autoscrolling: false,
            is_opening: false,
            hovered: None,
            leads: None,
            revealing: None,
            ticking: None,
            ticks: false,
            left_at: HashMap::new(),
            asked: None,
            aim: None,
            bar: Default::default(),
            sought: None,
            images: Images::default(),
            find: None,
            menu: None,
            focus,
        }
    }

    pub fn open(&mut self, thread: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        if self.list.is_following_tail() {
            self.left_at.remove(&self.thread);
        } else {
            self.left_at.insert(self.thread.clone(), self.list.logical_scroll_top());
        }
        self.thread = thread;
        self.images.clear(window, cx);
        (self.find, self.menu, self.shows_queue, self.bar) = (None, None, false, Default::default());
        self.sent = self.sending(cx);
        self.skills = Rc::new(self.live.read(cx).skills(&self.thread));
        self.fill(cx);
    }

    /// Messages that name skills show them once the server has listed them.
    fn learn_skills(&mut self, cx: &mut Context<Self>) {
        let skills = self.live.read(cx).skills(&self.thread);
        if *self.skills == skills { return; }
        self.skills = Rc::new(skills);
        let model = self.model.clone();
        let named = |item: &Item| matches!(&item.kind, Of::User(user) if rs3_core::composer::skill_ranges(&user.text, false).next().is_some());
        let named: Vec<usize> = model.read(cx).items(&self.thread).iter().enumerate().filter(|(_, item)| named(item)).map(|(index, _)| index).collect();
        for index in named {
            if index >= self.sections.len() { return; }
            self.sections[index].skills = self.skills.clone();
            self.update_item(index, cx);
        }
    }

    /// Lays out the whole thread anew.
    fn fill(&mut self, cx: &mut Context<Self>) {
        self.sections.clear();
        self.rows.clear();
        self.owners.clear();
        (self.selection, self.drag, self.hovered, self.revealing, self.aim) = (None, None, None, None, None);
        (self.over, self.mark) = (None, None);
        let model = self.model.read(cx);
        self.asked = last_asked(model.items(&self.thread));
        for (index, item) in model.items(&self.thread).iter().enumerate() {
            let mut section = Section::new(item, false, &self.skills);
            section.shown = section.rows.len();
            self.rows.extend(section.rows.iter().cloned());
            self.owners.resize(self.rows.len(), index);
            self.sections.push(section);
        }
        // Measuring every row of a long thread costs memory and time, so the scrollbar starts from an average.
        let height: f32 = self.rows.iter().map(|row| estimate(row)).sum();
        self.find_marks(cx);
        self.list.reset_with_uniform_height(self.rows.len() + 1, px(height / self.rows.len().max(1) as f32));
        self.list.set_follow_mode(FollowMode::Tail);
        if let Some(offset) = self.left_at.get(&self.thread).filter(|offset| offset.item_ix < self.rows.len()) {
            self.list.scroll_to(*offset);
        }
        cx.notify();
    }

    fn update_items(&mut self, at: usize, removed: usize, added: usize, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.is_opening) {
            self.list.pause_following_tail();
        }
        if self.sections.is_empty() {
            self.fill(cx);
        } else if removed == added {
            (at..at + added).for_each(|index| self.update_item(index, cx));
        } else {
            self.splice(at, removed, added, cx);
        }
        self.find_marks(cx);
        let asked = last_asked(self.model.read(cx).items(&self.thread));
        if asked != self.asked {
            // Older turns can only bring a first one.
            if self.asked.is_some() && asked.is_some() {
                self.list.set_follow_mode(FollowMode::Tail);
            }
            self.asked = asked;
        }
        self.keep_finding(window, cx);
        self.seek(cx);
    }

    /// Puts items in place of others. What is on screen stays put.
    fn splice(&mut self, at: usize, removed: usize, added: usize, cx: &mut Context<Self>) {
        let shown = |sections: &[Section]| sections.iter().map(|section| section.shown).sum::<usize>();
        let start = shown(&self.sections[..at]);
        let old = start..start + shown(&self.sections[at..at + removed]);
        let sections: Vec<Section> = self.model.read(cx).items(&self.thread)[at..at + added]
            .iter()
            .map(|item| {
                let mut section = Section::new(item, true, &self.skills);
                section.shown = section.visible(0).len();
                section
            })
            .collect();
        let is_growing = sections.iter().any(|section| section.revealed != EVERYTHING);
        let rows: Vec<Rc<Row>> = sections.iter().flat_map(|section| section.visible(0)).collect();
        let owners: Vec<usize> = sections.iter().enumerate().flat_map(|(index, section)| std::iter::repeat_n(at + index, section.shown)).collect();
        if let Some(selection) = &mut self.selection {
            selection.moved(old.clone(), &rows);
        }
        (self.hovered, self.aim) = (None, None);
        let top = self.list.logical_scroll_top();
        // The space above a row depends on the row before it, which is now another one.
        let next = old.end;
        let above = (next < self.rows.len()).then(|| self.above(next));
        let next = old.start + rows.len();
        self.list.splice(old.clone(), rows.len());
        self.sections.splice(at..at + removed, sections);
        self.rows.splice(old.clone(), rows);
        self.owners.splice(old, owners);
        self.owners[next..].iter_mut().for_each(|owner| *owner = *owner + added - removed);
        if let Some(above) = above {
            self.list.remeasure_items(next..next + 1);
            let moved = self.list.logical_scroll_top();
            if !self.list.is_following_tail() && moved.item_ix == next {
                self.list.scroll_to(ListOffset { offset_in_item: (top.offset_in_item + px(self.above(next) - above)).max(px(0.)), ..moved });
            }
        }
        self.measure_end();
        if is_growing {
            self.reveal(cx);
        }
        cx.notify();
    }

    /// The space above a row that starts an item, or above the end of the list.
    fn above(&self, index: usize) -> f32 {
        let owner = self.owners.get(index);
        let own = owner.map_or(0., |owner| self.sections[*owner].before);
        match index.checked_sub(1).map(|before| self.owners[before]) {
            None => 24.,
            Some(before) if Some(&before) == owner => 0.,
            Some(before) => self.sections[before].after + own,
        }
    }

    fn sending(&self, cx: &App) -> usize {
        self.model.read(cx).contents.get(&self.thread).map_or(0, |content| content.sending.len())
    }

    /// Has the end of the list measured again: it changed, or what is above it did.
    fn measure_end(&self) {
        self.list.remeasure_items(self.rows.len()..self.rows.len() + 1);
    }

    fn find_marks(&mut self, cx: &App) {
        let items = self.model.read(cx).items(&self.thread).iter().enumerate();
        self.marks.clear();
        self.marks.extend(items.filter(|(_, item)| matches!(item.kind, Of::User(_))).map(|(index, _)| index));
    }

    /// Finds the item under the pointer. Only one that shows more there is worth another frame.
    fn look_under_pointer(&mut self, cx: &mut Context<Self>) {
        let over = self.pointer.and_then(|at| {
            let drawn = self.drawn.borrow();
            let (row, _) = drawn.iter().find(|(_, row)| row.bounds.contains(&at))?;
            self.owners.get(*row).copied()
        });
        if over == self.over {
            return;
        }
        let changes = [over, self.over];
        let shown = self.drawn.borrow().keys().any(|row| {
            let Some(owner) = self.owners.get(*row).filter(|owner| changes.contains(&Some(**owner))) else { return false };
            let section = &self.sections[*owner];
            section.floats || section.reacts || matches!(self.rows[*row].kind, Kind::Line(markdown::Part::Meta))
        });
        self.over = over;
        if shown {
            cx.notify();
        }
    }

    /// Loads what is missing once the reader is close to it.
    fn load_missing(&self, cx: &App) {
        let Some(details) = self.model.read(cx).details(&self.thread) else { return };
        if self.list.is_following_tail() || details.loading_earlier || details.history_error.is_some() || details.sync == Sync::Deleted {
            return;
        }
        let mut left = f32::from(self.list.viewport_bounds().size.height * 1.25).max(700.);
        let top = self.list.logical_scroll_top().item_ix.min(self.rows.len());
        for index in (0..(top + 1).min(self.rows.len())).rev() {
            if let Some(Item { kind: Of::Gap(seam), .. }) = self.item(self.owners[index], cx) {
                return self.live.read(cx).load_gap(&self.thread, seam);
            }
            left -= estimate(&self.rows[index]);
            if left < 0. {
                return;
            }
        }
        if details.has_earlier && !self.rows.is_empty() {
            self.live.read(cx).load_earlier(&self.thread);
        }
    }

    fn item<'a>(&self, index: usize, cx: &'a App) -> Option<&'a Item> {
        self.model.read(cx).items(&self.thread).get(index)
    }

    fn update_item(&mut self, index: usize, cx: &mut Context<Self>) {
        let model = self.model.clone();
        let Some(item) = model.read(cx).items(&self.thread).get(index) else { return };
        let section = &mut self.sections[index];
        if matches!(item.kind, Of::Reply { streaming: true, .. }) && section.revealed == EVERYTHING {
            section.revealed = section.total();
        }
        let after = section.after;
        let old_body = section.body_fold.rows.clone();
        let from = section.rebuild(item);
        let moved = section.after != after;
        let catching_up = section.revealed != EVERYTHING;
        self.show(index, from.min(self.sections[index].shown.saturating_sub(1)));
        let body = &self.sections[index].body_fold;
        if old_body != body.rows || from < body.rows.end {
            let start = self.start(index);
            self.list.remeasure_items(start..start + self.sections[index].shown);
        }
        if moved {
            let next = self.start(index + 1);
            self.list.remeasure_items(next..next + 1);
        }
        if catching_up {
            self.reveal(cx);
        }
        cx.notify();
    }

    /// The first row of a section.
    fn start(&self, section: usize) -> usize {
        self.sections[..section].iter().map(|section| section.shown).sum()
    }

    /// Puts a section's rows from `first` on into the list, touching only those that differ.
    fn show(&mut self, index: usize, first: usize) {
        let start = self.start(index);
        let old = start + self.sections[index].shown;
        let mut rows = self.sections[index].visible(first);
        let shown = first + rows.len();
        let same = rows.iter().zip(&self.rows[start + first..old]).take_while(|(new, old)| Rc::ptr_eq(new, old) || new == old).count();
        rows.drain(..same);
        self.sections[index].shown = shown;
        let changed = start + first + same..old;
        if changed.is_empty() && rows.is_empty() {
            return;
        }
        if let Some(selection) = &mut self.selection {
            selection.moved(changed.clone(), &rows);
        }
        // Remeasuring keeps the scroll position inside a row that changed; splicing would lose it.
        let kept = changed.len().min(rows.len());
        self.list.remeasure_items(changed.start..changed.start + kept);
        if changed.len() != rows.len() {
            self.list.splice(changed.start + kept..changed.end, rows.len() - kept);
        }
        self.owners.splice(changed.clone(), rows.iter().map(|_| index));
        self.rows.splice(changed, rows);
    }

    fn reveal(&mut self, cx: &mut Context<Self>) {
        if self.revealing.is_some() {
            return;
        }
        self.revealing = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(REVEAL_EVERY).await;
                if !this.update(cx, |this, cx| this.reveal_step(cx)).unwrap_or(false) {
                    break;
                }
            }
            let _ = this.update(cx, |this, _| this.revealing = None);
        }));
    }

    /// Shows a little more of each growing item, faster the further it is behind. False once all has caught up.
    fn reveal_step(&mut self, cx: &mut Context<Self>) -> bool {
        let mut busy = false;
        for index in 0..self.sections.len() {
            let section = &mut self.sections[index];
            if section.revealed == EVERYTHING {
                continue;
            }
            let behind = section.total().saturating_sub(section.revealed);
            if behind == 0 {
                let item = self.model.read(cx).items(&self.thread).get(index);
                if !matches!(item, Some(Item { kind: Of::Reply { streaming: true, .. }, .. })) {
                    section.revealed = EVERYTHING;
                }
                continue;
            }
            section.revealed += (behind / 6).max(4).min(behind);
            let first = section.shown.saturating_sub(1);
            self.show(index, first);
            busy = true;
        }
        if busy {
            cx.notify();
        }
        busy
    }

    fn toggle(&mut self, fold: &Fold, cx: &mut Context<Self>) {
        self.is_opening = true;
        self.live.read(cx).toggle(&self.thread, fold);
        cx.notify();
    }

    /// Shows or hides the text of a message another agent sent.
    fn unfold(&mut self, index: usize, cx: &mut Context<Self>) {
        self.sections[index].open ^= true;
        self.list.pause_following_tail();
        self.update_item(index, cx);
    }

    pub fn follow(&mut self, cx: &mut Context<Self>) {
        self.list.set_follow_mode(FollowMode::Tail);
        cx.notify();
    }

    pub fn scroll(&mut self, by: Pixels, cx: &mut Context<Self>) {
        // A list resting at its end measures from past the last row, so a small step up would snap back.
        let end = || Some((self.rows.len(), self.list.bounds_for_item(self.rows.len())?));
        if by < px(0.) && let Some((item_ix, bounds)) = self.first_visible().or_else(end) {
            self.list.scroll_to(ListOffset { item_ix, offset_in_item: (self.list.viewport_bounds().top() - bounds.top()).max(px(0.)) });
        }
        self.list.scroll_by(by);
        cx.notify();
    }

    fn first_visible(&self) -> Option<(usize, Bounds<Pixels>)> {
        let top = self.list.viewport_bounds().top();
        self.drawn.borrow().iter().find(|(_, row)| row.bounds.bottom() > top).map(|(index, row)| (*index, row.bounds))
    }

    pub fn jump(&mut self, step: &Jump, cx: &mut Context<Self>) {
        let Some((top, bounds)) = self.first_visible() else { return };
        // A message resting at the top counts as the current one.
        let inside = self.list.viewport_bounds().top() - bounds.top();
        let target = match step {
            Jump::Previous => self.marks.iter().map(|index| self.start(*index)).rfind(|row| *row < top || *row == top && inside > px(4.)),
            Jump::Next => self.marks.iter().map(|index| self.start(*index)).find(|row| *row > top),
        };
        match target {
            Some(row) => self.list.scroll_to(ListOffset { item_ix: row, offset_in_item: px(0.) }),
            None if *step == Jump::Next => return self.follow(cx),
            None => self.list.scroll_to(ListOffset::default()),
        }
        cx.notify();
    }

    /// Brings a place into view. Where it is inside a tall row shows only once that has been laid out.
    fn aim_at(&mut self, place: Place, cx: &mut Context<Self>) {
        let opened = self.reveal_body_at(place, cx);
        self.aim = Some(place);
        if !self.drawn.borrow().contains_key(&place.0) {
            self.list.pause_following_tail();
            self.list.scroll_to(ListOffset { item_ix: place.0, offset_in_item: px(0.) });
            if !opened {
                let third = self.list.viewport_bounds().size.height / 3.;
                self.list.scroll_by(-third);
            }
        }
        cx.notify();
    }

    fn take_aim(&mut self, cx: &mut Context<Self>) {
        let Some(place) = self.aim else { return };
        let Some(at) = self.point_of(place) else { return };
        self.aim = None;
        let (view, margin) = (self.list.viewport_bounds(), px(48.));
        if at.y < view.top() + margin {
            self.scroll(at.y - view.top() - margin, cx);
        } else if at.y > view.bottom() - margin {
            self.scroll(at.y - view.bottom() + margin, cx);
        }
    }

    /// Where a place is drawn: the top of its line.
    fn point_of(&self, (row, offset): Place) -> Option<Point<Pixels>> {
        let drawn = self.drawn.borrow();
        let row = drawn.get(&row)?;
        let (start, layout) = row.cells.iter().rfind(|(start, _)| *start <= offset)?;
        layout.position_for_index(offset - start).filter(|at| row.text_bottom.is_none_or(|bottom| at.y < bottom))
    }

    /// The nearest place to a point, among the rows on screen.
    fn place(&self, at: Point<Pixels>) -> Option<Place> {
        let drawn = self.drawn.borrow();
        let with_text = || drawn.iter().filter(|(index, row)| !row.cells.is_empty() && **index < self.rows.len());
        let (index, row) = with_text().take_while(|(_, row)| row.bounds.top() <= at.y).last().or(with_text().next())?;
        let cells = &row.cells;
        let cell = cells.iter().rposition(|(_, layout)| layout.bounds().left() <= at.x).unwrap_or(0);
        let (start, layout) = &cells[cell];
        let at = point(at.x, row.text_bottom.map_or(at.y, |bottom| at.y.min(bottom - px(0.1))));
        let inside = if at.y > layout.bounds().bottom() { layout.len() } else { layout.index_for_position(at).unwrap_or_else(|near| near) };
        let text = &self.rows[*index].text;
        Some((*index, text.floor_char_boundary(start + inside)))
    }

    /// The link drawn at a point, as a place inside it.
    fn link_at(&self, at: Point<Pixels>) -> Option<Place> {
        let drawn = self.drawn.borrow();
        let (index, row) = drawn.iter().find(|(_, row)| row.bounds.contains(&at) && row.text_bottom.is_none_or(|bottom| at.y < bottom))?;
        let (start, layout) = row.cells.iter().find(|(_, layout)| layout.bounds().contains(&at))?;
        let offset = start + layout.index_for_position(at).ok()?;
        let links = &self.rows.get(*index)?.links;
        links.iter().find(|(range, url)| range.contains(&offset) && !matches!(markdown::target(url), Target::Chip | Target::Unknown)).map(|(range, _)| (*index, range.start))
    }

    /// Where a web link is drawn, and where it leads.
    fn leads(&self, (row, offset): Place) -> Option<(Bounds<Pixels>, SharedString)> {
        let (range, url) = self.rows.get(row)?.links.iter().find(|(range, _)| range.contains(&offset))?;
        if !matches!(markdown::target(url), Target::Web) {
            return None;
        }
        let drawn = self.drawn.borrow();
        let (_, drawn) = drawn.iter().find(|(index, _)| **index == row)?;
        let (start, layout) = drawn.cells.iter().rev().find(|(start, _)| *start <= offset)?;
        let from = layout.position_for_index(range.start - start)?;
        let to = layout.position_for_index((range.end - start).min(layout.len()))?;
        let corner = to + point(px(0.), layout.line_height());
        // A link over several lines takes their whole width.
        let bounds = if from.y == to.y { Bounds::from_corners(from, corner) } else { Bounds::from_corners(point(layout.bounds().left(), from.y), point(layout.bounds().right(), corner.y)) };
        Some((bounds - self.list.viewport_bounds().origin, url.clone()))
    }

    fn unit(&self, place: Place, unit: Unit) -> (Place, Place) {
        let range = self.rows[place.0].unit(place.1, unit);
        ((place.0, range.start), (place.0, range.end))
    }

    fn press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.close_bar();
        let Some(place) = self.place(event.position) else { return };
        let unit = [Unit::Char, Unit::Word, Unit::Paragraph][event.click_count.clamp(1, 3) - 1];
        let head = self.unit(place, unit);
        match &mut self.selection {
            Some(selection) if event.modifiers.shift => selection.head = head,
            selection => *selection = Some(Selection { origin: head, head }),
        }
        self.drag = Some((event.position, unit));
        cx.notify();
    }

    fn drag_to(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, unit)) = self.drag else { return };
        self.drag = Some((at, unit));
        if let (Some(place), Some(selection)) = (self.place(at), self.selection) {
            let head = self.unit(place, unit);
            if head != selection.head {
                self.selection = Some(Selection { head, ..selection });
                cx.notify();
            }
        }
        if !self.autoscrolling && self.edge_speed() != px(0.) {
            self.autoscrolling = true;
            cx.on_next_frame(window, Self::autoscroll);
        }
    }

    /// How fast to scroll while the pointer is dragged to an edge or past it.
    fn edge_speed(&self) -> Pixels {
        let (Some((at, _)), view, edge) = (self.drag, self.list.viewport_bounds(), px(24.)) else { return px(0.) };
        if at.y < view.top() + edge {
            (at.y - view.top() - edge).max(px(-60.))
        } else if at.y > view.bottom() - edge {
            (at.y - view.bottom() + edge).min(px(60.))
        } else {
            px(0.)
        }
    }

    fn autoscroll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.autoscrolling = false;
        let speed = self.edge_speed();
        if let Some((at, _)) = self.drag.filter(|_| speed != px(0.)) {
            self.scroll(speed, cx);
            self.drag_to(at, window, cx);
        }
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        self.drag = None;
        self.open_bar(None, cx);
        cx.notify();
    }

    fn release(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.drag = None;
        let clicked = event.click_count == 1 && self.selection.is_none_or(|selection| selection.range().is_none());
        if clicked && let Some(place) = self.link_at(event.position) {
            self.follow_link(place, event.position, window, cx);
        }
        self.open_bar((event.click_count == 1).then_some(event.position), cx);
        cx.notify();
    }

    fn link(&self, (row, offset): Place) -> Option<SharedString> {
        self.rows.get(row)?.links.iter().find(|(range, _)| range.contains(&offset)).map(|(_, url)| url.clone())
    }

    fn follow_link(&mut self, place: Place, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(url) = self.link(place) else { return };
        match markdown::target(&url) {
            Target::Web if crate::links::web(&url).is_some() => {
                let environment = split(&self.thread).0.to_owned();
                self.live.update(cx, |live, cx| live.open_link(&environment, &url, cx));
            }
            // An address to write to.
            Target::Web => cx.open_url(&url),
            Target::Thread(thread) => {
                let own = split(&self.thread).0;
                cx.emit(Event::Open(if thread.starts_with('/') { format!("{own}{thread}").into() } else { thread.into() }));
            }
            Target::File(_) => match markdown::page(&url) {
                Some(path) => cx.emit(Event::OpenPage(path)),
                None => self.open_menu(at, Some(url), window, cx),
            },
            Target::Anchor(anchor) => {
                let owner = self.owners[place.0];
                let start = self.start(owner);
                if let Some(row) = self.sections[owner].rows.iter().position(|row| row.anchor.as_deref() == Some(&anchor)) {
                    self.selection = Some(Selection { origin: ((start + row, 0), (start + row, 0)), head: ((start + row, 0), (start + row, 0)) });
                    self.aim_at((start + row, 0), cx);
                }
            }
            Target::Chip | Target::Unknown => {}
        }
    }

    /// The menu of what is under the pointer: a link, and the selection.
    fn open_menu(&mut self, at: Point<Pixels>, url: Option<SharedString>, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.selected_text();
        let mut entries: Vec<(&str, String)> = vec![];
        match url.as_ref().map(|url| markdown::target(url)) {
            Some(Target::Web) => entries.push(("Copy link", url.unwrap_or_default().to_string())),
            Some(Target::File(path)) => {
                let root = self.live.read(cx).root(&self.thread);
                let is_whole = path.starts_with(['/', '~']) || path.as_bytes().get(1) == Some(&b':');
                match root {
                    Some(root) if is_whole => {
                        let inner = path.strip_prefix(root.as_str()).map(|rest| rest.trim_start_matches(['/', '\\'])).filter(|rest| !rest.is_empty());
                        entries.extend(inner.map(|inner| ("Copy relative path", inner.to_owned())));
                        entries.push(("Copy full path", path));
                    }
                    Some(root) => {
                        let separator = if root.contains('\\') { '\\' } else { '/' };
                        entries.push(("Copy relative path", path.clone()));
                        entries.push(("Copy full path", format!("{}{separator}{}", root.trim_end_matches(['/', '\\']), path.trim_start_matches("./"))));
                    }
                    None => entries.push((if is_whole { "Copy full path" } else { "Copy relative path" }, path)),
                }
            }
            _ => {}
        }
        if !selected.is_empty() {
            entries.push(("Copy", selected));
        }
        if entries.is_empty() {
            return;
        }
        let focus = self.focus.clone();
        let menu = PopupMenu::build(window, cx, |menu, _, _| {
            entries.into_iter().fold(menu.action_context(focus), |menu, (label, text)| menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())))))
        });
        window.focus(&menu.focus_handle(cx), cx);
        let closed = cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, window, cx| {
            this.menu = None;
            window.focus(&this.focus, cx);
            cx.notify();
        });
        self.menu = Some((at, menu, closed));
        cx.notify();
    }

    fn extend(&mut self, step: &Extend, _: &mut Window, cx: &mut Context<Self>) {
        let has_text = |row: &usize| !matches!(self.rows[*row].kind, Kind::Line(_) | Kind::Rule | Kind::Image(_) | Kind::Formula(_));
        let first = || self.drawn.borrow().iter().find(|(_, row)| !row.cells.is_empty()).map(|(row, _)| (*row, 0));
        let Some(selection) = self.selection.or_else(|| first().map(|place| Selection { origin: (place, place), head: (place, place) })) else { return };
        // The end that moves is the one away from where the selection began.
        let place = if selection.head.0 < selection.origin.0 { selection.head.0 } else { selection.head.1 };
        let (row, offset) = place;
        let before = |row: usize| (0..row).rev().find(has_text).map(|row| (row, self.rows[row].text.len()));
        let after = |row: usize| (row + 1..self.rows.len()).find(has_text).map(|row| (row, 0));
        let text = &self.rows[row].text;
        let line = |by: f32| {
            let lines = self.drawn.borrow().get(&row).and_then(|row| row.cells.first().map(|(_, layout)| layout.line_height()));
            let to = self.point_of(place).zip(lines).and_then(|(at, height)| self.place(at + point(px(0.), height * (by + 0.5))));
            to.filter(|to| if by < 0. { *to < place } else { *to > place })
        };
        let words = || text.split_word_bound_indices().filter(|(_, word)| !word.trim().is_empty());
        let target = match step {
            Extend::Left if offset == 0 => before(row),
            Extend::Left => text[..offset].grapheme_indices(true).next_back().map(|(at, _)| (row, at)),
            Extend::Right if offset >= text.len() => after(row),
            Extend::Right => text[offset..].graphemes(true).next().map(|next| (row, offset + next.len())),
            Extend::WordLeft => words().map(|(at, _)| at).take_while(|at| *at < offset).last().map(|at| (row, at)).or_else(|| if offset > 0 { Some((row, 0)) } else { before(row) }),
            Extend::WordRight => words().map(|(at, word)| at + word.len()).find(|end| *end > offset).map(|end| (row, end)).or_else(|| after(row)),
            Extend::Up => line(-1.).or_else(|| if offset > 0 && before(row).is_none() { Some((row, 0)) } else { before(row) }),
            Extend::Down => line(1.).or_else(|| after(row)).or(Some((row, text.len()))),
            Extend::LineStart => Some((row, text[..offset].rfind('\n').map_or(0, |at| at + 1))),
            Extend::LineEnd => Some((row, text[offset..].find('\n').map_or(text.len(), |at| at + offset))),
            Extend::Start => Some((0, 0)),
            Extend::End => self.rows.last().map(|last| (self.rows.len() - 1, last.text.len())),
        };
        if let Some(target) = target {
            self.selection = Some(Selection { head: (target, target), ..selection });
            self.open_bar(None, cx);
            self.aim_at(target, cx);
        }
    }

    pub fn handles_escape(&self, window: &Window) -> bool {
        self.menu.is_some() || self.find.is_some() || self.focus.is_focused(window) && self.selection.is_some()
    }

    pub fn selected_text(&self) -> String {
        self.selection.as_ref().map_or(String::new(), |selection| selection::text(selection, &self.rows))
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let text = self.selected_text();
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(last) = self.rows.last() {
            let all = ((0, 0), (self.rows.len() - 1, last.text.len()));
            self.selection = Some(Selection { origin: all, head: all });
            self.close_bar();
            cx.notify();
        }
    }

    /// Redraws at the next full second of a duration that is on screen.
    fn tick(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.ticks) {
            self.ticking = None;
        } else if self.ticking.is_none() {
            self.ticking = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let _ = this.update(cx, |this, cx| {
                    this.ticking = None;
                    cx.notify();
                });
            }));
        }
    }
}

fn last_asked(items: &[Item]) -> Option<SharedString> {
    items.iter().rfind(|item| matches!(item.kind, Of::User(_))).map(|item| item.id.clone())
}

impl Render for Timeline {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drawn.borrow_mut().clear();
        self.images.next_frame();
        let (following, laid) = (self.list.is_following_tail(), self.list.viewport_bounds());
        // Layout decides whether the list is back at its end, which is after this element is built.
        cx.defer_in(window, move |this, _, cx| {
            if this.list.is_following_tail() != following || this.list.viewport_bounds() != laid {
                cx.notify();
            }
            this.look_under_pointer(cx);
            this.load_missing(cx);
            this.take_aim(cx);
            this.follow_bar(cx);
            this.tick(cx);
        });
        let background = cx.theme().background;
        let rows = list(self.list.clone(), cx.processor(Self::render_row)).size_full();
        let width = self.fold_width.clone();
        let dragging = self.drag.is_some();
        let view = cx.entity();
        div()
            .id("timeline")
            .test_support()
            .relative()
            .size_full()
            .key_context("Timeline")
            .track_focus(&self.focus)
            .tab_index(0)
            .role(Role::Log)
            .aria_label("Conversation")
            .cursor(if self.hovered.is_some() { CursorStyle::PointingHand } else { CursorStyle::IBeam })
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::extend))
            .on_action(cx.listener(|this, _: &Deselect, window, cx| {
                if this.menu.take().is_some() {
                    window.focus(&this.focus, cx);
                } else if !this.close_bar() && this.selection.take().is_none() {
                    this.close_find(window, cx);
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &LineUp, _, cx| this.scroll(px(-40.), cx)))
            .on_action(cx.listener(|this, _: &LineDown, _, cx| this.scroll(px(40.), cx)))
            .on_action(cx.listener(|this, _: &PageUp, _, cx| this.scroll(this.list.viewport_bounds().size.height * -0.9, cx)))
            .on_action(cx.listener(|this, _: &PageDown, _, cx| this.scroll(this.list.viewport_bounds().size.height * 0.9, cx)))
            .on_action(cx.listener(|this, _: &ToStart, _, cx| {
                this.list.scroll_to(ListOffset::default());
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToEnd, _, cx| this.follow(cx)))
            .on_action(cx.listener(Self::to_bar))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let held = event.keystroke.modifiers;
                if let Some(text) = event.keystroke.key_char.clone().filter(|text| !text.chars().any(char::is_control))
                    && !(held.control || held.alt || held.platform)
                    && this.focus.is_focused(window)
                {
                    cx.emit(Event::Typed(text));
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::press))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, event: &MouseDownEvent, window, cx| {
                let url = this.link_at(event.position).and_then(|place| this.link(place));
                this.open_menu(event.position, url, window, cx);
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                this.pointer = Some(event.position);
                this.look_under_pointer(cx);
                let hovered = this.link_at(event.position).filter(|_| this.drag.is_none());
                // A render drops the drawn lines first, so this is looked up here.
                let leads = hovered.and_then(|place| this.leads(place));
                if hovered != this.hovered || leads != this.leads {
                    (this.hovered, this.leads) = (hovered, leads);
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, hovered, _, cx| {
                if !hovered {
                    this.pointer = None;
                    this.look_under_pointer(cx);
                }
            }))
            // The list measures its rows in prepaint, after this has the current width.
            .child(canvas(move |bounds, _, _| width.set(bounds.size.width), |_, _, _, _| ()).absolute().size_full())
            .child(rows)
            .children(self.leads.clone().filter(|_| self.hovered.is_some() && !dragging).map(|(bounds, url)| {
                div().id(ElementId::Name(format!("link-{:?}-{url}", self.hovered).into())).absolute().left(bounds.left()).top(bounds.top()).w(bounds.size.width).h(bounds.size.height).tooltip(move |window, cx| crate::links::tooltip(&url, window, cx))
            }))
            .child(Scrollbar::vertical(&self.list))
            // A mask over the first pixels, so rows fade out under the header as they do on the web.
            .child(div().absolute().top_0().left_0().right_2().h(px(16.)).bg(linear_gradient(180., linear_color_stop(background, 0.), linear_color_stop(background.opacity(0.), 1.))))
            .children(self.render_history(following, cx))
            .when(!following, |this| this.child(self.render_to_end(cx)))
            .children(self.render_rail(window, cx))
            .children(self.render_find(window, cx))
            .children(self.render_bar(cx))
            .children(self.menu.as_ref().map(|(at, menu, _)| deferred(anchored().position(*at).snap_to_window_with_margin(px(8.)).child(menu.clone())).with_priority(1)))
            // Follows the pointer outside the list, and outside the window, until release.
            .when(dragging, |root| {
                let (moved, released) = (view.clone(), view);
                root.child(
                    canvas(|_, _, _| (), move |_, _, window, _| {
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                            if phase != DispatchPhase::Capture {
                                return;
                            }
                            // A click can end before this frame listens for its release.
                            if event.pressed_button == Some(MouseButton::Left) {
                                moved.update(cx, |this, cx| this.drag_to(event.position, window, cx));
                            } else {
                                moved.update(cx, |this, cx| this.end_drag(cx));
                            }
                        });
                        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                            if phase == DispatchPhase::Capture {
                                released.update(cx, |this, cx| this.release(event, window, cx));
                            }
                        });
                    })
                    .absolute()
                    .size_0(),
                )
            })
    }
}

#[cfg(test)]
#[path = "../tests.rs"]
mod tests;
