//! Find in the open thread. The server searches, so turns that are not loaded are found too; the
//! places of the matches on screen are worked out here, from the text as it is drawn.
use super::{Of, Timeline, item::Fold};
use crate::markdown::Row;
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_wire::generated::OrchestrationV2SearchThreadResult as Found;
use std::{ops::Range, time::Duration};

/// So a word typed quickly is one search.
const PAUSE: Duration = Duration::from_millis(150);
/// Pages of history to go through for a match before giving up.
const MAX_LOADS: usize = 400;

actions!(thread_find, [Close]);

pub fn init(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", Close, Some("ThreadFind"))]);
}

pub struct Search {
    input: Entity<InputState>,
    query: String,
    found: Option<Found>,
    error: Option<SharedString>,
    is_searching: bool,
    /// Tells the newest search from those before it.
    asked: usize,
    /// The match to show: its entry, its run and which one in the entry.
    wanted: Option<(SharedString, Option<SharedString>, usize)>,
    /// How often history was loaded for it.
    loads: usize,
    current: Option<(usize, Range<usize>)>,
}

impl Search {
    /// What to mark in a row, and whether it is the current match.
    pub fn marks(&self, index: usize, row: &Row) -> Vec<(Range<usize>, bool)> {
        let is_current = |span: &Range<usize>| self.current.as_ref().is_some_and(|(row, current)| *row == index && current == span);
        matches(&row.text, &self.query).into_iter().map(|span| (span.clone(), is_current(&span))).collect()
    }
}

/// Where a text has the words of a query, whatever their case and the space between them.
fn matches(text: &str, query: &str) -> Vec<Range<usize>> {
    let fold = |letter: char| match letter {
        '‘' | '’' => '\'',
        '“' | '”' => '"',
        'ς' => 'σ',
        letter => letter.to_lowercase().next().unwrap_or(letter),
    };
    let query: Vec<char> = query.trim().chars().map(fold).collect();
    let mut found = Vec::new();
    if query.is_empty() {
        return found;
    }
    let letters: Vec<(usize, char)> = text.char_indices().map(|(at, letter)| (at, fold(letter))).collect();
    let mut from = 0;
    while from < letters.len() {
        let (mut at, mut wanted) = (from, 0);
        while wanted < query.len() && at < letters.len() {
            if query[wanted].is_whitespace() && letters[at].1.is_whitespace() {
                while wanted < query.len() && query[wanted].is_whitespace() {
                    wanted += 1;
                }
                while at < letters.len() && letters[at].1.is_whitespace() {
                    at += 1;
                }
            } else if query[wanted] == letters[at].1 {
                (at, wanted) = (at + 1, wanted + 1);
            } else {
                break;
            }
        }
        if wanted == query.len() {
            found.push(letters[from].0..letters.get(at).map_or(text.len(), |(at, _)| *at));
            from = at;
        } else {
            from += 1;
        }
    }
    found
}

impl Timeline {
    pub(super) fn apply_visibility(&self, cx: &App) {
        use rs3_core::state::worklog::ToolCallVisibility;
        let mut visibility = crate::preferences::get(cx).tool_call_visibility;
        if self.find.is_some() && visibility == ToolCallVisibility::Zen {
            visibility = ToolCallVisibility::HideAll;
        }
        self.live.read(cx).show_tools(&self.thread, visibility);
    }

    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sections.is_empty() {
            return;
        }
        if self.find.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find in thread"));
            cx.subscribe_in(&input, window, |this, input, event, window, cx| match event {
                InputEvent::Change => {
                    let query = input.read(cx).value().to_string();
                    this.type_query(query, window, cx);
                }
                InputEvent::PressEnter { .. } => this.step_match(if window.modifiers().shift { -1 } else { 1 }, window, cx),
                _ => {}
            })
            .detach();
            self.find = Some(Search { input, query: String::new(), found: None, error: None, is_searching: false, asked: 0, wanted: None, loads: 0, current: None });
        }
        self.apply_visibility(cx);
        let selected = self.selected_text();
        if let Some(find) = &self.find {
            let input = find.input.clone();
            if !selected.is_empty() && !selected.contains('\n') && selected.len() < 200 {
                input.update(cx, |input, cx| input.set_value(selected.clone(), window, cx));
                self.type_query(selected, window, cx);
            }
            input.update(cx, |input, cx| {
                input.focus(window, cx);
                input.select_all(window, cx);
            });
        }
        cx.notify();
    }

    pub(super) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.take().is_some() {
            self.apply_visibility(cx);
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    fn type_query(&mut self, query: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(find) = &mut self.find else { return };
        let query = query.trim().chars().take(200).collect::<String>();
        if query == find.query {
            return;
        }
        find.query = query;
        find.asked += 1;
        (find.found, find.wanted, find.current, find.error, find.is_searching) = (None, None, None, None, !find.query.is_empty());
        cx.notify();
        if !find.is_searching {
            return;
        }
        let asked = find.asked;
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            this.update_in(cx, |this, window, cx| {
                if this.find.as_ref().is_some_and(|find| find.asked == asked) {
                    let start = this.first_visible().and_then(|(row, _)| this.entry(this.owners[row], cx));
                    this.search(start.map(|entry| (entry, 0)), 0, window, cx);
                }
            })
        })
        .detach();
    }

    /// The name the server knows an item by.
    fn entry(&self, owner: usize, cx: &App) -> Option<SharedString> {
        self.model.read(cx).items(&self.thread)[owner..].iter().find(|item| matches!(item.kind, Of::User(_) | Of::Reply { .. } | Of::Plan { .. })).map(|item| item.id.clone())
    }

    fn step_match(&mut self, by: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(find) = &self.find else { return };
        let start = find.found.as_ref().and_then(|found| found.match_.as_ref()).map(|found| (SharedString::from(found.entry_id.clone()), found.occurrence));
        if find.is_searching || start.is_none() {
            return;
        }
        self.search(start, by, window, cx);
    }

    fn search(&mut self, start: Option<(SharedString, i64)>, offset: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(find) = &mut self.find else { return };
        find.asked += 1;
        (find.is_searching, find.error) = (true, None);
        let asked = find.asked;
        let work = self.live.read(cx).find(&self.thread, &find.query, cx.theme().is_dark(), start, offset);
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                let Some(find) = this.find.as_mut().filter(|find| find.asked == asked) else { return };
                find.is_searching = false;
                match result {
                    Ok(found) => {
                        find.wanted = found.match_.as_ref().map(|found| (found.entry_id.clone().into(), found.run_id.clone().map(Into::into), found.occurrence as usize));
                        find.found = Some(found);
                        (find.loads, find.current) = (0, None);
                        this.keep_finding(window, cx);
                    }
                    Err(reason) => find.error = Some(reason),
                }
                cx.notify();
            })
        })
        .detach();
        cx.notify();
    }

    /// Shows the wanted match, or loads and opens what still hides it. Called again when items change.
    pub(super) fn keep_finding(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some(find) = &mut self.find else { return };
        let (query, current) = (find.query.clone(), find.current.take());
        let Some((entry, run, occurrence)) = find.wanted.clone() else { return };
        let items = self.model.read(cx).items(&self.thread);
        if let Some(owner) = items.iter().position(|item| item.id == entry && !matches!(item.kind, Of::Meta { .. })) {
            if self.sections[owner].rows.iter().any(|row| matches!(row.kind, crate::markdown::Kind::Line(crate::markdown::Part::Author))) && !self.sections[owner].open {
                self.unfold(owner, cx);
            }
            let start = self.start(owner);
            let all = self.sections[owner].rows.iter().enumerate().flat_map(|(at, row)| matches(&row.text, &query).into_iter().map(move |span| (start + at, span)));
            // The server counts in the web's rendering, which can differ a little from this one.
            let place = all.take(occurrence + 1).last();
            let row = place.as_ref().map_or((start, 0), |(row, span)| (*row, span.start));
            let is_new = place != current || current.is_none();
            if let Some(find) = &mut self.find {
                find.current = place;
            }
            if is_new && self.find.as_ref().is_some_and(|find| find.loads != usize::MAX) {
                self.aim_at(row, cx);
            }
            if let Some(find) = &mut self.find {
                // Reached: later changes keep the mark but leave the scroll position alone.
                find.loads = usize::MAX;
            }
            return cx.notify();
        }
        if find.loads >= MAX_LOADS {
            return;
        }
        let live = self.live.clone();
        if live.read(cx).reveal(&self.thread, &entry) {
            return;
        }
        let hiding = items.iter().find_map(|item| match &item.kind {
            Of::Turn { fold: fold @ Fold::Run(key), open: false, .. } if run.as_ref().is_some_and(|run| key.contains(run.as_ref())) => Some(fold.clone()),
            _ => None,
        });
        if let Some(fold) = hiding {
            find.loads += 1;
            return live.read(cx).toggle(&self.thread, &fold);
        }
        let details = self.model.read(cx).details(&self.thread);
        if details.is_none_or(|details| details.loading_earlier || details.history_error.is_some()) {
            return;
        }
        find.loads += 1;
        if details.is_some_and(|details| details.has_earlier) {
            live.read(cx).load_earlier(&self.thread);
        } else if let Some(seam) = items.iter().find_map(|item| if let Of::Gap(seam) = &item.kind { Some(seam) } else { None }) {
            live.read(cx).load_gap(&self.thread, seam);
        }
    }

    pub(super) fn render_find(&self, _: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let find = self.find.as_ref()?;
        let colors = cx.theme().colors;
        let total = find.found.as_ref().map_or(0, |found| found.total_matches);
        let is_empty = find.query.is_empty();
        let label = match &find.found {
            _ if is_empty => String::new(),
            _ if find.error.is_some() => "Search failed".into(),
            None => "Searching…".into(),
            Some(found) if !found.complete.unwrap_or(true) => "1/…".into(),
            Some(_) if total == 0 => "0/0".into(),
            Some(found) => format!("{}/{total}", found.active_index + 1),
        };
        let has_none = !is_empty && total == 0 && find.found.is_some();
        let button = |id: &'static str, icon: IconName, label: &'static str| Button::new(id).ghost().xsmall().icon(icon).accessibility_label(label).tooltip(label);
        let is_idle = total == 0 || find.is_searching;
        Some(
            h_flex()
                .id("thread-find")
                .key_context("ThreadFind")
                .role(Role::Search)
                .aria_label("Find in thread")
                .on_action(cx.listener(|this, _: &Close, window, cx| this.close_find(window, cx)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .occlude()
                .absolute()
                .top_3()
                .right_3()
                .w(px(340.))
                .max_w(relative(0.94))
                .h(px(36.))
                .gap_1()
                .pr_1()
                .rounded(px(10.))
                .border_1()
                .border_color(colors.border)
                .bg(colors.popover)
                .shadow_md()
                .child(div().flex_1().min_w_0().child(Input::new(&find.input).appearance(false).small().aria_label("Find in thread")))
                .child(div().id("find-count").role(Role::Status).aria_label(label.clone()).flex_none().text_xs().text_color(if has_none { colors.danger } else { colors.muted_foreground }).child(label))
                .when(find.error.is_some(), |bar| {
                    bar.child(Button::new("find-retry").ghost().xsmall().label("Retry").on_click(cx.listener(|this, _, window, cx| this.search(None, 0, window, cx))))
                })
                .child(button("find-previous", IconName::ChevronUp, "Previous match").disabled(is_idle).on_click(cx.listener(|this, _, window, cx| this.step_match(-1, window, cx))))
                .child(button("find-next", IconName::ChevronDown, "Next match").disabled(is_idle).on_click(cx.listener(|this, _, window, cx| this.step_match(1, window, cx))))
                .child(button("find-close", IconName::Close, "Close find").on_click(cx.listener(|this, _, window, cx| this.close_find(window, cx)))),
        )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_query_matches_any_case_and_spacing() {
        assert_eq!(super::matches("One TWO\n two one  two", "one two"), [0..7, 13..21]);
        assert_eq!(super::matches("aaa É’s é's", "É's"), [4..10, 11..15]);
    }
}
