//! Dragging a thread or a group to another place in the list.
use super::{Sidebar, row::{Row, Shape}};
use crate::{live::Act, model::now};
use gpui_kit::{component::{ActiveTheme as _, h_flex}, *};
use rs3_core::state::list::{self, Drop, Item, Marker, Plan, Section, Target};
use rs3_wire::generated::ThreadGroup;
use std::{collections::{HashMap, HashSet}, sync::Arc, time::Duration};

/// How near the end of the list a drag scrolls it.
const EDGE: Pixels = px(28.);

/// What follows the pointer.
#[derive(Clone)]
pub struct Dragged {
    pub(super) sidebar: WeakEntity<Sidebar>,
    pub key: SharedString,
    pub title: SharedString,
}

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        h_flex().max_w(px(220.)).h(px(32.)).px_3().rounded(px(8.)).border_1().border_color(colors.border).bg(colors.popover).text_color(colors.popover_foreground).text_sm().shadow_md().child(div().min_w_0().truncate().child(self.title.clone()))
    }
}

pub struct Dragging {
    pub key: SharedString,
    /// Where it would land, and the line that shows it, from the top of the list.
    pub target: Option<(Drops, Pixels)>,
    pointer: Point<Pixels>,
    scrolls: Option<Task<()>>,
}

/// What letting go would do.
#[derive(Clone)]
pub struct Drops {
    pub work: Vec<(Arc<str>, Vec<Act>)>,
    pub verb: Option<SharedString>,
}

impl Sidebar {
    pub fn start_drag(&mut self, dragged: &Dragged, cx: &mut Context<Self>) {
        self.dragging = Some(Dragging { key: dragged.key.clone(), target: None, pointer: Point::default(), scrolls: None });
        self.rebuild(cx);
    }

    pub fn end_drag(&mut self, cx: &mut Context<Self>) {
        if self.dragging.take().is_some() {
            self.rebuild(cx);
        }
    }

    pub fn drop_dragged(&mut self, cx: &mut Context<Self>) {
        let target = self.dragging.as_mut().and_then(|dragging| dragging.target.take());
        if let Some((drops, _)) = target {
            self.act(drops.work, "move thread", cx);
        }
        self.end_drag(cx);
    }

    pub fn move_drag(&mut self, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        if self.dragging.is_none() {
            return;
        }
        let bounds = self.scroll.base_handle().bounds();
        let at = pointer.y - bounds.top() - self.scroll.base_handle().offset().y;
        let target = if self.prefs.by_project { None } else { self.land(at) };
        let Some(dragging) = &mut self.dragging else { return };
        dragging.pointer = pointer;
        let is_same = match (&dragging.target, &target) {
            (Some((_, old)), Some((_, new))) => old == new,
            (None, None) => true,
            _ => false,
        };
        dragging.target = target;
        let speed = if pointer.y < bounds.top() + EDGE { px(10.) } else if pointer.y > bounds.bottom() - EDGE { px(-10.) } else { px(0.) };
        if speed == px(0.) {
            dragging.scrolls = None;
        } else if dragging.scrolls.is_none() {
            dragging.scrolls = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(16)).await;
                    let scroll = |this: &mut Self, cx: &mut Context<Self>| {
                        let Some(pointer) = this.dragging.as_ref().map(|dragging| dragging.pointer) else { return };
                        let (handle, offset) = (this.scroll.base_handle().clone(), this.scroll.base_handle().offset());
                        let next = (offset.y + speed).clamp(-handle.max_offset().y, px(0.));
                        if next != offset.y {
                            handle.set_offset(point(offset.x, next));
                            this.move_drag(pointer, cx);
                            cx.notify();
                        }
                    };
                    if this.update(cx, scroll).is_err() {
                        break;
                    }
                }
            }));
        }
        if !is_same {
            cx.notify();
        }
    }

    /// The list as the planner sees it, with the place in it of each row.
    fn items(&self) -> (Vec<Item>, Vec<Option<usize>>) {
        let (mut items, mut places) = (Vec::new(), Vec::new());
        let has = |section| self.rows.iter().any(|row| matches!(&**row, Row::Thread(row) if row.section == section) || matches!(&**row, Row::Group(row) if row.section == section));
        let shown: HashSet<&str> = self.rows.iter().filter_map(|row| if let Row::Thread(row) = &**row { Some(&*row.key) } else { None }).collect();
        for row in &self.rows {
            let at = items.len();
            match &**row {
                Row::Boundary(Section::Pinned) => items.push(Item::Marker(Marker::PinnedHeader)),
                Row::Boundary(_) => {
                    items.push(Item::Marker(Marker::PinnedDivider));
                    if !has(Section::Active) {
                        items.push(Item::Marker(Marker::ActivePlaceholder));
                    }
                }
                Row::Thread(row) => {
                    let group = if row.shape == Shape::Grouped { self.thread(&row.key).and_then(|thread| thread.group_id().map(str::to_owned)) } else { None };
                    items.push(Item::Thread { key: row.key.to_string(), section: row.section, group, hidden: false });
                }
                Row::Group(row) => {
                    items.push(Item::Group { key: row.key().to_string(), section: row.section, group: row.id.to_string(), collapsed: row.collapsed });
                    let hidden = row.members.iter().filter(|member| !shown.contains(&***member));
                    items.extend(hidden.map(|member| Item::Thread { key: member.to_string(), section: row.section, group: Some(row.id.to_string()), hidden: true }));
                }
                Row::Shelf { section, .. } => items.push(Item::Marker(match section {
                    Section::Working => Marker::WorkingHeader,
                    Section::Snoozed => Marker::SnoozedHeader,
                    _ => Marker::SettledHeader,
                })),
                _ => {}
            }
            places.push((items.len() > at).then_some(at));
        }
        if !items.contains(&Item::Marker(Marker::SettledHeader)) {
            items.push(Item::Marker(Marker::SettledHeader));
        }
        if !has(Section::Settled) {
            items.push(Item::Marker(Marker::SettledPlaceholder));
        }
        (items, places)
    }

    /// What dropping at a height in the list does. None where nothing changes.
    fn land(&self, at: Pixels) -> Option<(Drops, Pixels)> {
        let key = self.dragging.as_ref()?.key.clone();
        let (items, places) = self.items();
        let (mut top, mut over) = (px(0.), None);
        for (row, place) in self.rows.iter().zip(&places) {
            let bottom = top + row.height();
            if place.is_some() {
                over = Some((*place, top, bottom));
            }
            if at < bottom {
                break;
            }
            top = bottom;
        }
        let end: Pixels = self.rows.iter().fold(px(0.), |sum, row| sum + row.height());
        let (place, top, bottom) = over?;
        // Below the last row is Settled.
        let (place, top, bottom) = if at > end { (items.len() - 1, end, end) } else { (place?, top, bottom) };
        let from = items.iter().position(|item| matches!(item, Item::Thread { key: held, .. } | Item::Group { key: held, .. } if *held == *key))?;
        let target = list::target(&items, from, place)?;
        let line = if place > from { bottom } else { top };
        Some((self.plan(&items, from, &target)?, line))
    }

    fn plan(&self, items: &[Item], from: usize, target: &Target) -> Option<Drops> {
        let threads = self.listed();
        let [pins, active] = self.with_options(now(), |options| list::order_keys(&threads, options));
        let writable: HashSet<String> = threads.iter().filter(|thread| self.may_change(thread)).map(|thread| thread.key.to_string()).collect();
        let order = |section: Section| {
            let mut current = Section::Pinned;
            let mut keys = Vec::new();
            for item in items {
                match item {
                    Item::Marker(Marker::PinnedDivider) => current = Section::Active,
                    Item::Marker(Marker::WorkingHeader | Marker::SnoozedHeader | Marker::SettledHeader) => break,
                    Item::Thread { key, .. } if current == section => keys.push(key.clone()),
                    _ => {}
                }
            }
            keys
        };
        let (pinned_order, active_order) = (order(Section::Pinned), order(Section::Active));
        let to_pinned = target.section == Section::Pinned;
        let (new_order, old_order) = if to_pinned { (&target.pinned_order, &pinned_order) } else { (&target.active_order, &active_order) };
        let moves = |writes: Vec<(String, String)>, pinned: bool| -> Vec<(Arc<str>, Vec<Act>)> {
            let write = |(id, key): (String, String)| {
                let thread = self.thread(&id)?;
                // A key pins a thread of a pinned group that has no pin of its own.
                let act = if !pinned { Act::MoveActive(key) } else if thread.is_pinned() { Act::MovePin(key) } else { Act::Pin(Some(key)) };
                Some((thread.key.clone(), vec![act]))
            };
            writes.into_iter().filter_map(write).collect()
        };
        let (key, listed) = match &items[from] {
            Item::Group { group, .. } => {
                if new_order == old_order {
                    return None;
                }
                let is_member = |item: &&Item| matches!(item, Item::Thread { group: Some(of), .. } if of == group);
                let members = items.iter().filter(is_member).filter_map(|item| if let Item::Thread { key, .. } = item { Some(key.clone()) } else { None });
                let members: Vec<String> = members.filter(|key| !to_pinned || self.thread(key).is_some_and(|thread| thread.is_pinned())).collect();
                let writes = list::plan_group_move(&members, target, if to_pinned { &pins } else { &active }, &writable, now())?;
                return Some(Drops { work: moves(writes, to_pinned), verb: None });
            }
            Item::Thread { key, section, .. } => (key, *section),
            Item::Marker(_) => return None,
        };
        let thread = self.thread(key)?;
        let source = if listed == Section::Pinned && !thread.is_pinned() { Section::Active } else { listed };
        let dropped = Drop { key, section: source, pinned: thread.is_pinned(), settled: thread.settled, pinned_order: &pinned_order, active_order: &active_order, pin_keys: &pins, active_keys: &active, writable: &writable, now: now() };
        let plan = list::plan_drop(&dropped, target);
        // A pin without a key goes to the top, and would take the thread's group along.
        if (listed == Section::Pinned || target.group.is_some()) && matches!(plan, Some(Plan::Pin { key: None, .. })) {
            return None;
        }
        // One that comes back from Snoozed or Settled keeps its group wherever it lands.
        let keeps_group = target.group.as_deref() == thread.group_id() || !matches!(listed, Section::Pinned | Section::Active) || !writable.contains(key) || !self.has_groups(&thread);
        let group = (!keeps_group).then(|| target.group.as_deref().and_then(|id| self.group(id)));
        let mut verb = match target.section {
            _ if target.section == listed => None,
            Section::Pinned => Some("Pin"),
            Section::Settled => Some("Settle"),
            _ if listed == Section::Pinned => Some("Unpin"),
            _ if listed == Section::Settled => Some("Un-settle"),
            _ => Some("Wake"),
        }
        .map(SharedString::from);
        let mut own = Vec::new();
        let mut others = Vec::new();
        match plan {
            // The order could not be written, unless only the group changes.
            None if group.is_none() || new_order != old_order || target.stays => return None,
            None => {}
            Some(Plan::Settle) => own.push(Act::Settle),
            Some(Plan::Reorder(writes)) => others = moves(writes, true),
            Some(Plan::Pin { key, others: writes }) => {
                own.push(Act::Pin(key));
                others = moves(writes, true);
            }
            Some(Plan::Activate { writes, unpin, unsettle, wake }) => {
                own.extend(unpin.then_some(Act::Unpin));
                own.extend(unsettle.then_some(Act::Unsettle(None)));
                own.extend(wake.then_some(Act::Wake));
                others = moves(writes, false);
            }
        }
        let mut work: HashMap<Arc<str>, Vec<Act>> = HashMap::from([(thread.key.clone(), own)]);
        for (key, acts) in others {
            work.entry(key).or_default().extend(acts);
        }
        if let Some(to) = group {
            verb = verb.or_else(|| Some(match &to {
                Some(ThreadGroup { name, .. }) => format!("Add to {name}").into(),
                None => "Remove from group".into(),
            }));
            work.entry(thread.key.clone()).or_default().push(Act::Group(to, thread.group.clone()));
        }
        Some(Drops { work: work.into_iter().filter(|(_, acts)| !acts.is_empty()).collect(), verb })
    }
}

#[derive(Clone)]
pub struct Sweep {
    pub key: Arc<str>,
    pub section: Section,
}

impl Render for Sweep {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl Sidebar {
    pub fn sweep_to(&mut self, drag: &Sweep, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(start) = self.place(&drag.key) else { return };
        let list = self.scroll.base_handle();
        let mut y = list.bounds().top() + list.offset().y;
        let end = self.rows.iter().position(|row| {
            y += row.height();
            position.y < y
        }).unwrap_or(self.rows.len() - 1);
        let keys: Vec<_> = self.rows[start.min(end)..=start.max(end)].iter().filter_map(|row| match &**row {
            Row::Thread(row) if row.section == drag.section && row.may_change => Some(row.key.clone()),
            _ => None,
        }).collect();
        if self.sweep.as_ref() != Some(&keys) {
            self.sweep = Some(keys);
            self.rebuild(cx);
        }
    }

    pub fn finish_sweep(&mut self, drag: Option<&Sweep>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(keys) = self.sweep.take() else { return };
        let valid = drag.filter(|drag| keys.contains(&drag.key) && keys.iter().all(|key| {
            self.place(key).is_some_and(|at| matches!(&*self.rows[at], Row::Thread(row) if row.section == drag.section && row.may_change))
        }));
        match valid.map(|drag| drag.section) {
            Some(Section::Snoozed) => self.wake(keys, cx),
            Some(Section::Settled) => self.unsettle(keys, cx),
            Some(_) => self.settle(keys, window, cx),
            None => self.rebuild(cx),
        }
    }
}
