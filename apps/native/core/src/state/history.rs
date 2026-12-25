//! Older rows of a thread that opened as a window: where they are missing, and how a page of them
//! joins the timeline.
use super::{
    item::{Item, Visibility, last_index},
    projection::{Projection, Row},
    thread::ThreadChanges,
};
use rs3_wire::generated::{DeferredWork, OrchestrationV2RunStatus as RunStatus, OrchestrationV2TurnItem as TurnItem, Visibility as Origin};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

/// The first row below a stretch of rows that is not loaded.
#[derive(Clone, Debug, PartialEq)]
pub struct Seam {
    pub item_id: String,
    pub ordinal: i64,
}

/// Rows missing between `after_ordinal` and the seam. They load from the newest back.
#[derive(Clone, Debug, PartialEq)]
pub struct Gap {
    pub seam: Seam,
    /// Both ends lie in this run, so its collapsed fold stands for the gap.
    pub run_id: Option<String>,
    pub after_ordinal: i64,
    pub cursor: String,
}

/// What a windowed thread has not loaded. Missing old rows are normal, not an error.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct History {
    pub cursor: Option<String>,
    pub has_more: bool,
    pub top_seam: Option<Seam>,
    /// In timeline order.
    pub gaps: Vec<Gap>,
    pub loading: bool,
    pub error: Option<String>,
    /// Older pages were loaded, so the thread is no longer the snapshot's own window.
    pub expanded: bool,
    pub latest_ordinal: Option<i64>,
}

/// A page of rows after decoding.
pub(super) struct Page {
    pub rows: Vec<Row>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
    pub detached: bool,
}

/// A stop request can sit outside the range of its page, so it says nothing of where rows start.
fn is_range_row(row: &&Row) -> bool {
    !matches!(*row.item, TurnItem::RunInterruptRequest(_))
}

fn seam_at(row: &Row) -> Seam {
    Seam { item_id: row.source_item_id.clone(), ordinal: row.item.ordinal() }
}

fn oldest_seam(rows: &[Row]) -> Option<Seam> {
    rows.iter().find(is_range_row).map(seam_at)
}

impl History {
    /// `gap_cursor` comes with a window that leads with its newest turn's prompt and then skips to
    /// that turn's latest rows.
    pub(super) fn of_snapshot(rows: &[Row], cursor: Option<String>, has_more: bool, latest_ordinal: Option<i64>, gap_cursor: Option<String>) -> Self {
        let gap = || {
            let (prompt, rest) = rows.split_first()?;
            let seam = oldest_seam(rest)?;
            let seam_run = rows.iter().find(|row| row.source_item_id == seam.item_id).and_then(|row| row.item.run_id());
            let run_id = prompt.item.run_id().filter(|run| seam_run == Some(run)).map(str::to_owned);
            Some(Gap { seam, run_id, after_ordinal: prompt.item.ordinal(), cursor: gap_cursor? })
        };
        Self {
            gaps: gap().into_iter().collect(),
            top_seam: cursor.is_some().then(|| oldest_seam(rows)).flatten(),
            cursor,
            has_more,
            latest_ordinal,
            ..Self::default()
        }
    }

    pub(super) fn is_partial(&self) -> bool {
        self.has_more || self.cursor.is_some() || !self.gaps.is_empty()
    }

    /// Whether `cursor` still loads rows the timeline lacks.
    pub(super) fn holds(&self, cursor: &str) -> bool {
        self.cursor.as_deref() == Some(cursor) || self.gaps.iter().any(|gap| gap.cursor == cursor)
    }

    pub(super) fn add_page(&mut self, page: &Page) {
        self.top_seam = page.next_cursor.is_some().then(|| oldest_seam(&page.rows).or(self.top_seam.take())).flatten();
        self.cursor.clone_from(&page.next_cursor);
        self.has_more = page.has_more;
        self.expanded = true;
        self.error = None;
    }

    /// For a page that can land between rows already held; `rows` is the timeline before it. The
    /// top of the history and each gap are unloaded stretches. One the page lands in keeps what the
    /// page left of it: rows above behind the page's cursor, rows below behind its own.
    pub(super) fn add_range(&mut self, rows: &[Row], page: &Page, request_cursor: &str) {
        let range: Vec<&Row> = page.rows.iter().filter(is_range_row).collect();
        let reaches_start = !page.has_more || page.next_cursor.is_none();
        let top = self.top_seam.clone().or_else(|| oldest_seam(rows));
        let top = top.zip(self.cursor.clone()).filter(|_| self.has_more);
        let top = top.map(|(seam, cursor)| (true, Gap { seam, run_id: None, after_ordinal: -1, cursor }));
        let stretches: Vec<_> = top.into_iter().chain(self.gaps.drain(..).map(|gap| (false, gap))).collect();
        for (is_top, gap) in stretches {
            let inside = |row: &&&Row| row.item.ordinal() > gap.after_ordinal && row.item.ordinal() < gap.seam.ordinal;
            let first = range.iter().find(inside);
            let last = range.iter().rfind(inside);
            let requested = gap.cursor == request_cursor && !page.detached;
            let covers_start = reaches_start || range.iter().any(|row| row.item.ordinal() <= gap.after_ordinal);
            let covers_end = requested || range.iter().any(|row| row.item.ordinal() >= gap.seam.ordinal);
            if is_top {
                if reaches_start || requested || first.is_some() {
                    self.cursor = page.next_cursor.clone().filter(|_| !reaches_start);
                    self.has_more = !reaches_start;
                    if reaches_start {
                        self.top_seam = None;
                    } else if let Some(first) = first {
                        self.top_seam = Some(seam_at(first));
                    }
                }
            } else if let Some(first) = first {
                if let Some(cursor) = page.next_cursor.clone().filter(|_| !covers_start) {
                    self.gaps.push(Gap { seam: seam_at(first), cursor, ..gap.clone() });
                }
            } else if !covers_start || !covers_end {
                // An older positional cursor can land above its seam after new activity.
                let cursor = page.next_cursor.clone().filter(|_| requested).unwrap_or_else(|| gap.cursor.clone());
                self.gaps.push(Gap { cursor, ..gap.clone() });
            }
            if let Some(last) = last.filter(|_| !covers_end) {
                self.gaps.push(Gap { after_ordinal: last.item.ordinal(), ..gap });
            }
        }
        self.expanded = true;
        self.error = None;
    }
}

/// The fold a page belongs to: a row that stands for work the snapshot left out.
pub(super) struct Fold<'a> {
    pub anchor_id: &'a str,
    pub next_cursor: Option<String>,
    pub deferred_turn: bool,
}

/// Whether only a page that supports folded turns can expand this work. Folds of checkpoints say
/// so in the cursor alone.
pub(super) fn needs_turn_page(work: &DeferredWork) -> bool {
    work.deferred_turn == Some(true)
        || decode_base64url(&work.cursor)
            .and_then(|json| serde_json::from_slice::<serde_json::Value>(&json).ok())
            .is_some_and(|cursor| cursor.get("dt") == Some(&true.into()))
}

fn decode_base64url(text: &str) -> Option<Vec<u8>> {
    let (mut bits, mut held, mut bytes) = (0u32, 0, Vec::with_capacity(text.len() * 3 / 4));
    for byte in text.trim_end_matches('=').bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return None,
        };
        bits = bits << 6 | u32::from(value);
        held += 6;
        if held >= 8 {
            held -= 8;
            bytes.push((bits >> held) as u8);
        }
    }
    Some(bytes)
}

/// Joins older rows to the timeline. `detached` is for a page that may sit between held rows.
pub(super) fn merge(projection: &mut Projection, older: &[Row], fold: Option<Fold>, detached: bool, changes: &mut ThreadChanges) {
    let held_rows = &projection.rows;
    let thread_id = &projection.thread.id;
    let anchor = fold.as_ref().and_then(|fold| held_rows.iter().position(|row| row.source_item_id == fold.anchor_id));
    let work = anchor.and_then(|at| held_rows[at].item.deferred_work());
    let fold = match (fold, anchor, work) {
        (None, ..) => None,
        (Some(fold), Some(at), Some(work)) if fold.deferred_turn || !needs_turn_page(work) => Some((fold, at, work)),
        _ => return,
    };
    let requested: HashSet<(&str, &str)> = older.iter().map(Row::key).collect();
    let shared: Vec<usize> = (0..held_rows.len()).filter(|&at| requested.contains(&held_rows[at].key())).collect();
    let held: HashMap<(&str, &str), usize> = shared.iter().map(|&at| (held_rows[at].key(), at)).collect();
    let items = last_index(projection.turn_items.iter().map(|item| item.id()));
    let visibility = Visibility::new(&projection.runs, &projection.attempts, &projection.turn_items);
    let rolled_back = |run: Option<&str>| run.is_some_and(|run| projection.runs.iter().any(|held| held.id == run && held.status == RunStatus::RolledBack));

    // Rows of a turn that is still going stay marked as earlier work after their fold is gone.
    let earlier_work = fold.as_ref().and_then(|(fold, at, _)| {
        let run = held_rows[*at].item.run_id();
        let is_over = projection.runs.iter().any(|held| Some(held.id.as_str()) == run && held.completed_at.is_some());
        (!fold.deferred_turn && !is_over).then(|| fold.anchor_id.to_owned())
    });
    let mut page: Vec<Row> = Vec::with_capacity(older.len());
    let owned = |row: &Row| (row.source_thread_id.clone(), row.source_item_id.clone());
    let mut page_keys = HashSet::new();
    let mut new_items: Vec<Arc<TurnItem>> = Vec::new();
    let mut new_ids = HashSet::new();
    for row in older {
        if let Some((_, at, work)) = &fold {
            let anchor = &held_rows[*at];
            let ordinal = row.item.ordinal();
            if row.source_thread_id != anchor.source_thread_id || ordinal < anchor.item.ordinal() || ordinal > work.last_ordinal {
                continue;
            }
        }
        if page_keys.contains(&owned(row)) {
            continue;
        }
        let in_thread = row.is_local(thread_id);
        let mut row = match held.get(&row.key()) {
            Some(&at) => held_rows[at].clone(),
            None => row.clone(),
        };
        if in_thread && !held.contains_key(&row.key()) {
            // A held item without a row is hidden, except for requests, which a snapshot also
            // retains when they are outside its window.
            if let Some(&index) = items.get(row.source_item_id.as_str()) {
                let item = &projection.turn_items[index];
                let is_request = matches!(**item, TurnItem::RunInterruptRequest(_) | TurnItem::ApprovalRequest(_) | TurnItem::UserInputRequest(_));
                if !is_request || !visibility.shows(item) {
                    continue;
                }
                row.item = item.clone();
            } else if new_ids.contains(row.source_item_id.as_str()) {
                continue;
            }
            // The rewind can arrive before the page with the rows it removed.
            if rolled_back(row.item.run_id()) {
                continue;
            }
        }
        if in_thread && !items.contains_key(row.source_item_id.as_str()) && new_ids.insert(row.source_item_id.clone()) {
            new_items.push(row.item.clone());
        }
        if earlier_work.is_some() {
            row.work_anchor_id.clone_from(&earlier_work);
        }
        page_keys.insert(owned(&row));
        page.push(row);
    }
    if page.is_empty() && fold.is_none() {
        return;
    }

    let mut updated_anchor = None;
    let rows = if let Some((fold, at, work)) = fold {
        let anchor = &held_rows[at];
        let is_inside = |row: &&Row| {
            row.source_thread_id == anchor.source_thread_id && row.visibility != Origin::Synthetic && row.item.ordinal() <= work.last_ordinal
        };
        let end = at + 1 + held_rows[at + 1..].iter().take_while(is_inside).count();
        let mut item = TurnItem::clone(&anchor.item);
        item.set_deferred_work(fold.next_cursor.map(|cursor| DeferredWork { cursor, ..work.clone() }));
        let updated = Row { item: Arc::new(item), work_anchor_id: earlier_work.or_else(|| anchor.work_anchor_id.clone()), ..anchor.clone() };
        if anchor.visibility == Origin::Local {
            updated_anchor = Some((items.get(anchor.item.id()).copied(), updated.item.clone()));
        }
        let mut section = page;
        section.extend(held_rows[at..end].iter().filter(|row| !page_keys.contains(&owned(row))).cloned());
        for row in section.iter_mut().filter(|row| row.source_item_id == anchor.source_item_id) {
            *row = updated.clone();
        }
        section.sort_by_key(|row| row.item.ordinal());
        [&held_rows[..at], &section, &held_rows[end..]].concat()
    } else if detached {
        place_by_ordinal(held_rows, page, &held)
    } else {
        interleave(held_rows, page, &held, &shared)
    };
    if updated_anchor.is_none() && rows.len() == held_rows.len() && rows.iter().zip(held_rows).all(|(a, b)| a.same(b)) {
        return;
    }
    projection.turn_items.extend(new_items);
    if let Some((index, item)) = updated_anchor {
        match index {
            Some(index) => projection.turn_items[index] = item,
            None => projection.turn_items.push(item),
        }
    }
    projection.set_rows(rows, changes);
}

fn place_by_ordinal(held_rows: &[Row], page: Vec<Row>, held: &HashMap<(&str, &str), usize>) -> Vec<Row> {
    let mut fresh = page.into_iter().filter(|row| !held.contains_key(&row.key())).peekable();
    let mut merged = Vec::with_capacity(held_rows.len());
    for row in held_rows {
        while let Some(older) = fresh.next_if(|older| older.item.ordinal() < row.item.ordinal()) {
            merged.push(older);
        }
        merged.push(row.clone());
    }
    merged.extend(fresh);
    merged
}

/// A page is one unbroken range, so its new rows sit just before the next row both lists share.
/// Held rows before the page's first shared row are older than the page.
fn interleave(held_rows: &[Row], page: Vec<Row>, held: &HashMap<(&str, &str), usize>, shared: &[usize]) -> Vec<Row> {
    let mut merged = Vec::with_capacity(held_rows.len() + page.len());
    let mut pending = Vec::new();
    let mut next = 0;
    let mut skip = shared.iter().copied().peekable();
    if shared.is_empty() {
        merged.extend(page);
        merged.extend_from_slice(held_rows);
        return merged;
    }
    let mut hold_until = |end: usize, merged: &mut Vec<Row>| {
        while next < end {
            if skip.next_if_eq(&next).is_none() {
                merged.push(held_rows[next].clone());
            }
            next += 1;
        }
    };
    for row in page {
        match held.get(&row.key()) {
            None => pending.push(row),
            Some(&at) => {
                hold_until(at + 1, &mut merged);
                merged.append(&mut pending);
                merged.push(row);
            }
        }
    }
    merged.append(&mut pending);
    hold_until(held_rows.len(), &mut merged);
    merged
}
