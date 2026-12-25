//! Quoting an agent's response and replying to it: the bar beside selected text, the way back to a quoted place, and the
//! cards a sent message shows.
use super::{draw::{icon, icon_button, pressable}, item::{Text, User}, *};
use crate::live::SideStart;
use gpui_kit::component::{h_flex, v_flex};
use rs3_core::cite::{self, Citation, Replied};
use rs3_wire::generated::OrchestrationV2TurnItem as TurnItem;
use std::ops::Range;

/// The pause after which the bar comes back to text that has moved.
const SETTLE: Duration = Duration::from_millis(150);
const GAP: Pixels = px(6.);
const MARGIN: Pixels = px(8.);
/// Where the pointer rests on the bar: on its first button.
const REST: Point<Pixels> = Point { x: px(16.), y: px(14.) };
/// How often to load more of the thread in search of a response.
const MAX_LOADS: usize = 40;

/// The bar beside selected text.
#[derive(Default)]
pub(super) struct Bar {
    shown: Option<(Citation, Point<Pixels>)>,
    /// Where the selection was drawn last.
    seen: Option<Point<Pixels>>,
    /// Put away until something else is selected.
    is_closed: bool,
    settling: Option<Task<()>>,
    pub(super) focus: Option<FocusHandle>,
}

/// A response's text as the web reads it off the page, and where each part of it is drawn: a row, and a range in it.
#[derive(Default)]
struct Reading {
    text: String,
    parts: Vec<(Range<usize>, usize, Range<usize>)>,
}

impl Reading {
    fn new(rows: &[Rc<Row>]) -> Self {
        let mut reading = Self::default();
        for (index, row) in rows.iter().enumerate() {
            match &row.kind {
                Kind::Line(_) | Kind::Rule | Kind::Image(_) | Kind::Card(_) => {}
                Kind::Formula(formula) => {
                    reading.begin();
                    reading.push(formula.source.trim(), index, 0..0);
                }
                _ => row.cells.iter().filter(|cell| !cell.is_empty()).for_each(|cell| {
                    reading.begin();
                    reading.cell(row, index, cell.clone());
                }),
            }
        }
        reading
    }

    fn begin(&mut self) {
        if !self.text.is_empty() {
            self.text.push('\n');
        }
    }

    fn push(&mut self, text: &str, row: usize, drawn: Range<usize>) {
        let start = self.text.len();
        self.text.push_str(text);
        self.parts.push((start..self.text.len(), row, drawn));
    }

    /// Formulas read as their source, and the room for a chip's icon as nothing.
    fn cell(&mut self, row: &Row, index: usize, cell: Range<usize>) {
        let chips = row.links.iter().filter(|(link, _)| row.text[link.clone()].starts_with(markdown::CHIP_SPACE)).map(|(link, _)| (link.start..link.start + markdown::CHIP_SPACE.len(), ""));
        let mut others: Vec<(Range<usize>, &str)> = row.formulas.iter().map(|(place, formula)| (place.clone(), formula.source.trim())).chain(chips).filter(|(place, _)| cell.start <= place.start && place.end <= cell.end).collect();
        others.sort_by_key(|(place, _)| place.start);
        let mut at = cell.start;
        for (place, text) in others {
            self.push(&row.text[at..place.start], index, at..place.start);
            at = place.end;
            self.push(text, index, place);
        }
        self.push(&row.text[at..cell.end], index, at..cell.end);
    }

    /// The part of the text between two places in the rows. What is not drawn as it reads is taken whole.
    fn range(&self, from: Place, to: Place) -> Option<Range<usize>> {
        let mut range: Option<Range<usize>> = None;
        for (text, row, drawn) in self.parts.iter().filter(|(text, ..)| !text.is_empty()) {
            let start = if *row == from.0 { from.1.max(drawn.start) } else { drawn.start };
            let end = if *row == to.0 { to.1.min(drawn.end) } else { drawn.end };
            let is_inside = *row >= from.0 && *row <= to.0 && (start < end || drawn.is_empty());
            if !is_inside {
                continue;
            }
            let own = if text.len() == drawn.len() { text.start + start - drawn.start..text.start + end - drawn.start } else { text.clone() };
            range = Some(range.map_or(own.start, |range| range.start)..own.end);
        }
        range
    }

    /// Where a part of the text is drawn.
    fn places(&self, range: Range<usize>) -> Option<(Place, Place)> {
        let place = |(text, row, drawn): &(Range<usize>, usize, Range<usize>), at: usize, edge: usize| (*row, if text.len() == drawn.len() { drawn.start + at.clamp(text.start, text.end) - text.start } else { edge });
        let first = self.parts.iter().find(|(text, ..)| text.end > range.start)?;
        let last = self.parts.iter().rfind(|(text, ..)| text.start < range.end)?;
        Some((place(first, range.start, first.2.start), place(last, range.end, last.2.end)))
    }
}

/// A card in a message: the response it replies to, or a passage quoted from one.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    label: SharedString,
    title: Option<SharedString>,
    /// Before the quote, the quote, and after it.
    words: [String; 3],
    citation: Citation,
}

impl Card {
    fn quote(citation: Citation) -> Self {
        let bare = Citation { comment: None, ..citation.clone() };
        let around = |text: &str, before: bool| if text.is_empty() { String::new() } else if before { format!("…{}", cite::fold(text)) } else { format!("{}…", cite::fold(text)) };
        Self { label: format!("Go to quoted response: {}", bare.label()).into(), title: None, words: [around(&citation.prefix, true), cite::fold(&citation.text), around(&citation.suffix, false)], citation }
    }

    fn reply(replied: &Replied) -> Self {
        let words = [String::new(), cite::fold(&replied.citation.text), String::new()];
        Self { label: format!("Go to the response this replies to: {}", replied.label).into(), title: replied.titles.clone().map(Into::into), words, citation: replied.citation.clone() }
    }

    /// The text that decides how wide the card wants to be.
    pub(super) fn widest(&self) -> SharedString {
        let words = self.words.concat();
        self.title.clone().filter(|title| title.len() > words.len()).unwrap_or(words.into())
    }
}

/// The rows of a message's words, with a card in place of each reference to a response.
pub(super) fn rows(user: &User, skills: &HashSet<String>) -> Vec<Row> {
    let text = &user.text;
    let parse = |text: &str| markdown::parse(&crate::composer::sent_skills(text, skills), true).rows;
    let mut cards: Vec<(Range<usize>, Card)> = cite::quotes(text).into_iter().map(|(range, citation)| (range, Card::quote(citation))).collect();
    for replied in &user.replies {
        let end = format!("](rs3-context://v1/response/{})", replied.id);
        let found = text.find(&end).and_then(|at| Some((text[..at].rfind('[')?..at + end.len(), Card::reply(replied))));
        cards.extend(found);
    }
    if cards.is_empty() {
        return parse(text);
    }
    cards.sort_by_key(|(range, _)| range.start);
    let (mut rows, mut from) = (vec![], 0);
    let add = |rows: &mut Vec<Row>, text: &str| {
        let mut more = parse(text);
        if let Some(first) = more.first_mut().filter(|_| !rows.is_empty()) {
            first.gap = 10.4;
        }
        rows.append(&mut more);
    };
    for (range, card) in cards.into_iter() {
        if range.start < from {
            continue;
        }
        add(&mut rows, text[from..range.start].trim());
        let comment = card.citation.comment.clone();
        rows.push(Row { gap: if rows.is_empty() { 0. } else { 10.4 }, cells: vec![], ..Row::plain(Kind::Card(Rc::new(card)), "") });
        rows.extend(comment.map(|comment| Row { gap: 6., ..Row::plain(Kind::Text, comment) }));
        from = range.end;
    }
    add(&mut rows, text[from..].trim());
    rows
}

impl Timeline {
    /// The message and the item behind a response.
    fn response(&self, owner: usize, cx: &App) -> Option<(String, String)> {
        let item = self.item(owner, cx)?;
        match &item.kind {
            Of::Reply { text: Text::Shared(held), .. } | Of::Meta { text: Text::Shared(held), .. } => match &**held {
                TurnItem::AssistantMessage(message) => Some((message.message_id.clone(), message.id.clone())),
                _ => None,
            },
            // One still being written holds no record.
            Of::Reply { .. } => self.live.read(cx).projection(&self.thread, |projection| {
                projection.rows.iter().find_map(|row| match &*row.item {
                    TurnItem::AssistantMessage(message) if message.id == *item.id || message.message_id == *item.id => Some((message.message_id.clone(), message.id.clone())),
                    _ => None,
                })
            })?,
            _ => None,
        }
    }

    /// The response a message belongs to, by its place among the items.
    fn owner_of(&self, message: &str, cx: &App) -> Option<usize> {
        (0..self.sections.len()).find(|owner| !matches!(self.item(*owner, cx), Some(Item { kind: Of::Meta { .. }, .. })) && self.response(*owner, cx).is_some_and(|(id, _)| id == message))
    }

    // Replies.

    pub(super) fn reply_button(&self, index: usize, owner: usize, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let text = match &self.item(owner, cx)?.kind {
            Of::Reply { text, streaming: false, .. } | Of::Meta { text, .. } => text,
            _ => return None,
        };
        (!text.trim().is_empty() && self.response(owner, cx).is_some())
            .then(|| icon_button(("reply-to", index), "reply", "Reply to this response", 12., cx).on_click(cx.listener(move |this, _, _, cx| this.reply_to(owner, cx))))
    }

    fn reply_to(&mut self, owner: usize, cx: &mut Context<Self>) {
        let Some((message, item)) = self.response(owner, cx) else { return };
        let (environment, thread) = split(&self.thread);
        // The buttons can stand below work that followed the words.
        let read = self.owner_of(&message, cx).map(|owner| Reading::new(&self.sections[owner].rows).text).filter(|text| !text.trim().is_empty());
        let text = read.unwrap_or_else(|| match self.item(owner, cx) {
            Some(Item { kind: Of::Reply { text, .. } | Of::Meta { text, .. }, .. }) => text.to_string(),
            _ => String::new(),
        });
        let Some(opening) = Citation::opening(&text, environment, thread, &message) else { return };
        let subagents = self.live.read(cx).reported(&self.thread, &item);
        cx.emit(Event::Reply(cite::reply(&opening, &item, &subagents)));
    }

    // The bar.

    /// What the selection quotes, if it lies within one response.
    fn selected_quote(&self, cx: &App) -> Option<Citation> {
        let (from, mut to) = self.selection?.range()?;
        // Selecting a paragraph can end right before the next one.
        while to.1 == 0 && to.0 > from.0 {
            to = (to.0 - 1, self.rows[to.0 - 1].text.len());
        }
        let owner = *self.owners.get(from.0)?;
        let start = self.start(owner);
        let (message, _) = self.response(owner, cx)?;
        if self.owners.get(to.0) != Some(&owner) {
            return None;
        }
        let reading = Reading::new(&self.sections[owner].rows);
        let range = reading.range((from.0 - start, from.1), (to.0 - start, to.1))?;
        let (environment, thread) = split(&self.thread);
        Citation::new(&reading.text, range, environment, thread, &message)
    }

    /// The first Tab from the conversation goes to the bar, not to the first control.
    pub(super) fn to_bar(&mut self, _: &ToBar, window: &mut Window, cx: &mut Context<Self>) {
        match self.bar.focus.clone().filter(|_| self.bar.shown.is_some() && self.focus.is_focused(window)) {
            Some(bar) => window.focus(&bar, cx),
            None => cx.propagate(),
        }
    }

    /// Puts the bar away. It stays away until the selection changes.
    pub(super) fn close_bar(&mut self) -> bool {
        (self.bar.is_closed, self.bar.settling) = (true, None);
        self.bar.shown.take().is_some()
    }

    /// A new selection may have the bar beside it.
    pub(super) fn open_bar(&mut self, released: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        self.bar = Bar { focus: self.bar.focus.take(), ..Default::default() };
        self.place_bar(released, cx);
    }

    fn place_bar(&mut self, released: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let ends = self.selection.as_ref().and_then(|selection| selection.range().map(|range| (range, selection.origin.0)));
        let Some((((from, to), origin), citation)) = ends.zip(self.selected_quote(cx)) else { return };
        let view = self.list.viewport_bounds();
        let line = self.line_height(from.0).unwrap_or(px(22.));
        self.bar.seen = self.point_of(from).or_else(|| self.point_of(to));
        let drawn = |place: Place| self.point_of(place);
        let is_seen = |at: &Point<Pixels>| at.y + line > view.top() && at.y < view.bottom();
        let (first, last) = (drawn(from), drawn(to));
        // Text taller than the window has neither end on screen.
        let is_through = first.is_none_or(|at| at.y < view.top()) && last.is_none_or(|at| at.y > view.bottom()) && self.first_visible().is_some_and(|(row, _)| from.0 <= row && row <= to.0);
        if !first.iter().chain(&last).any(is_seen) && !is_through {
            return;
        }
        let refused = self.live.read(cx).side_chat_refused(&self.thread).is_some();
        let bar = size(px(if refused { 80. } else { 220. }), px(38.));
        let (least, most) = (view.origin + point(MARGIN, MARGIN), view.bottom_right() - point(MARGIN + bar.width, MARGIN + bar.height));
        let covers = |at: Point<Pixels>| drawn(origin).is_some_and(|start| Bounds::new(at, bar).intersects(&Bounds::new(start - point(px(4.), px(0.)), size(px(8.), line))));
        let (top, bottom) = (first.map_or(view.top(), |at| at.y).max(view.top()), last.map_or(view.bottom(), |at| at.y + line).min(view.bottom()));
        let (above, below) = (top - GAP - bar.height, bottom + GAP);
        let beside = |x: Pixels| point(x.min(most.x).max(least.x), if above >= least.y { above } else if below <= most.y { below } else { least.y });
        let at = match released {
            None => beside(self.drawn.borrow().get(&from.0).and_then(|row| row.cells.first().map(|(_, cell)| cell.bounds().left())).unwrap_or(least.x)),
            Some(release) => {
                let on = release - REST;
                let x = on.x.min(most.x).max(least.x);
                let under = point(x, release.y + GAP + px(8.));
                let over = point(x, release.y - GAP - px(8.) - bar.height);
                if on.x <= most.x && on.y >= least.y && on.y <= most.y && !covers(on) { on } else { [under, over].into_iter().find(|at| at.y >= least.y && at.y <= most.y && !covers(*at)).unwrap_or(beside(x)) }
            }
        };
        self.bar.shown = Some((citation, at));
        cx.notify();
    }

    fn line_height(&self, row: usize) -> Option<Pixels> {
        self.drawn.borrow().get(&row)?.cells.first().map(|(_, layout)| layout.line_height())
    }

    /// Hides the bar while the text it belongs to moves, and brings it back once that rests. Called after each frame.
    pub(super) fn follow_bar(&mut self, cx: &mut Context<Self>) {
        if self.bar.is_closed || self.drag.is_some() {
            return;
        }
        let Some((from, to)) = self.selection.as_ref().and_then(Selection::range) else {
            if self.bar.shown.take().is_some() {
                cx.notify();
            }
            return;
        };
        let now = self.point_of(from).or_else(|| self.point_of(to));
        if now == self.bar.seen {
            return;
        }
        self.bar.seen = now;
        if self.bar.shown.take().is_some() {
            cx.notify();
        }
        self.bar.settling = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let _ = this.update(cx, |this, cx| this.place_bar(None, cx));
        }));
    }

    fn take_quote(&mut self, cx: &mut Context<Self>) -> Option<(Citation, Point<Pixels>)> {
        let shown = self.bar.shown.take().filter(|(quote, _)| quote.is_valid())?;
        self.close_bar();
        self.selection = None;
        cx.notify();
        Some(shown)
    }

    pub fn can_cite(&self) -> bool {
        self.bar.shown.as_ref().is_some_and(|(quote, _)| quote.is_valid())
    }

    /// Quotes the selection in the message box.
    pub fn cite(&mut self, cx: &mut Context<Self>) {
        if let Some((quote, _)) = self.take_quote(cx) {
            cx.emit(Event::Cite(quote));
        }
    }

    fn ask_aside(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((quote, _)) = self.take_quote(cx) {
            let (thread, draft) = (self.thread.clone(), SideStart::Draft(format!("{} ", quote.markdown()).into()));
            self.live.update(cx, |live, cx| live.start_side_chat(window.window_handle(), &thread, draft, cx));
        }
    }

    pub(super) fn render_bar(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (quote, at) = self.bar.shown.clone()?;
        let focus = self.bar.focus.get_or_insert_with(|| cx.focus_handle()).clone();
        let colors = cx.theme().colors;
        let fits = quote.is_valid();
        let button = |id: &'static str, name: &str, label: &'static str, words: &'static str| {
            pressable(id, label, cx).h(px(28.)).px_2().flex().items_center().gap_1p5().text_sm().font_weight(FontWeight::MEDIUM).when(!fits, |button| button.opacity(0.64)).child(icon(name).size(px(16.))).child(words)
        };
        let (label, words) = if fits { ("Cite selection in composer", "Cite") } else { ("Selection is too long to cite", "Shorten selection") };
        let has_aside = self.live.read(cx).side_chat_refused(&self.thread).is_none();
        let place = self.list.viewport_bounds();
        let bar = h_flex()
            .id("selection-actions")
            .role(Role::Toolbar)
            .aria_label("Selection actions")
            .occlude()
            .max_w((place.size.width - MARGIN * 2.).max(px(0.)))
            .gap_0p5()
            .p_1()
            .rounded(px(8.))
            .border_1()
            .border_color(colors.border)
            .bg(colors.popover)
            .text_color(colors.popover_foreground)
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(button("cite", "quote", label, words).track_focus(&focus).on_click(cx.listener(|this, _, _, cx| this.cite(cx))))
            .when(has_aside, |bar| bar.child(button("ask-aside", "messages-square", "Ask in side chat", "Ask in side chat").on_click(cx.listener(|this, _, window, cx| this.ask_aside(window, cx)))));
        Some(deferred(anchored().position(at).snap_to_window_with_margin(MARGIN).child(bar)))
    }

    // The way back.

    /// Goes to a quoted place, once its thread and turn are loaded, and selects it.
    pub fn show_quote(&mut self, quote: Citation, cx: &mut Context<Self>) {
        self.sought = Some((quote, 0));
        self.seek(cx);
    }

    pub(super) fn seek(&mut self, cx: &mut Context<Self>) {
        let Some((quote, loads)) = self.sought.take() else { return };
        if format!("{}/{}", quote.environment_id, quote.thread_id) != *self.thread {
            return;
        }
        if let Some(owner) = self.owner_of(&quote.message_id, cx) {
            let start = self.start(owner);
            let reading = Reading::new(&self.sections[owner].rows);
            let place = quote.find(&reading.text).and_then(|range| reading.places(range));
            let (from, to) = place.map_or(((start, 0), (start, 0)), |(from, to)| ((start + from.0, from.1), (start + to.0, to.1)));
            self.selection = Some(Selection { origin: (from, from), head: (to, to) });
            self.close_bar();
            return self.aim_at(from, cx);
        }
        let entry = self.live.read(cx).projection(&self.thread, |projection| {
            projection.rows.iter().find_map(|row| match &*row.item {
                TurnItem::AssistantMessage(message) if message.message_id == quote.message_id => Some(message.id.clone()),
                _ => None,
            })
        });
        let details = self.model.read(cx).details(&self.thread);
        if details.is_some_and(|details| details.history_error.is_some() || details.sync == Sync::Deleted) || loads >= MAX_LOADS {
            return;
        }
        let (waits, has_earlier) = details.map_or((true, false), |details| (details.loading_earlier || self.sections.is_empty(), details.has_earlier));
        if waits {
            self.sought = Some((quote, loads));
        } else if let Some(entry) = entry.flatten() {
            // Folded away with the rest of its turn.
            self.sought = Some((quote, loads + 1));
            self.live.read(cx).reveal(&self.thread, &entry);
        } else if has_earlier {
            self.sought = Some((quote, loads + 1));
            self.live.read(cx).load_earlier(&self.thread);
        }
    }

    pub(super) fn render_card(&self, index: usize, card: &Rc<Card>, cx: &Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let dark = cx.theme().is_dark();
        let shade = |light: f32, deep: f32| black().opacity(if dark { deep } else { light });
        let [before, quote, after] = &card.words;
        let text = format!("{before}{quote}{after}");
        let mark = (before.len()..before.len() + quote.len(), HighlightStyle { color: Some(colors.foreground), background_color: Some(colors.foreground.opacity(0.12)), ..Default::default() });
        let words = StyledText::new(text).with_highlights((!before.is_empty() || !after.is_empty()).then_some(mark));
        let citation = card.citation.clone();
        v_flex()
            .id(("card", index))
            .test_support()
            .role(Role::Link)
            .aria_label(card.label.clone())
            .tab_index(0)
            .w_full()
            .min_w_0()
            .px(px(10.))
            .py(px(6.))
            .rounded(px(8.))
            .border_1()
            .border_color(transparent_black())
            .focus_visible(|card| card.border_color(colors.ring))
            .bg(shade(0.1, 0.35))
            .hover(|card| card.bg(shade(0.14, 0.5)))
            .cursor_pointer()
            .text_sm()
            .text_color(colors.muted_foreground)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(Event::Show(citation.clone()))))
            .children(card.title.clone().map(|title| div().truncate().text_xs().font_weight(FontWeight::MEDIUM).text_color(colors.foreground.opacity(0.8)).child(title)))
            .child(div().w_full().line_clamp(2).line_height(rems(1.25)).child(words))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // The glob above also brings in a macro named `test`.
    use core::prelude::v1::test;

    /// `conformance/cite.mjs` made `cite.json` with the web app's own Markdown pipeline and reader.
    #[test]
    fn a_response_reads_as_on_the_web() {
        let cases: Vec<(String, String)> = serde_json::from_str(include_str!("cite.json")).unwrap();
        for (source, web) in cases {
            let rows: Vec<Rc<Row>> = markdown::parse(&source, false).rows.into_iter().map(Rc::new).collect();
            let reading = Reading::new(&rows);
            assert_eq!(cite::fold(&reading.text).trim(), web.trim(), "{source:?}");
            // Every word selected on its own leads back to where it is drawn.
            for (text, row, drawn) in reading.parts.iter().filter(|(text, ..)| !text.is_empty()) {
                let places = ((*row, drawn.start), (*row, drawn.end));
                assert_eq!((reading.range(places.0, places.1), reading.places(text.clone())), (Some(text.clone()), Some(places)));
            }
        }
    }
}
