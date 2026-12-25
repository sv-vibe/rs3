//! Search in the contents of the project's files. Follows `ProjectContentSearchDialog.tsx`.
use super::{Files, file_icon, tree::parent};
use crate::live::Workspace;
use gpui_kit::{
    assets::IconName,
    base::input::{InputEvent, InputState},
    component::{ActiveTheme as _, Icon, Selectable as _, Sizable as _, WindowExt as _, button::{Button, ButtonVariants as _}, h_flex, input::Input, v_flex},
    prelude::FluentBuilder as _,
    *,
};
use rs3_wire::{generated::ProjectContentMatch, methods::ProjectsSearchContents};
use serde_json::json;
use std::{ops::Range, time::Duration};

actions!(content_search, [SearchContents, Next, Previous]);

const LIMIT: usize = 500;
const ROW: Pixels = px(28.);

pub fn init(cx: &mut App) {
    crate::keys::local("files.search.Next.arrowdown", "arrowdown", "ContentSearch", Next, cx);
    crate::keys::local("files.search.Previous.arrowup", "arrowup", "ContentSearch", Previous, cx);
}

enum Row {
    File { path: String, count: usize },
    Line(usize),
}

pub struct Search {
    files: Entity<Files>,
    workspace: Workspace,
    query: Entity<InputState>,
    matches_case: bool,
    matches_word: bool,
    is_regex: bool,
    found: Vec<ProjectContentMatch>,
    is_cut: bool,
    rows: Vec<Row>,
    chosen: usize,
    is_searching: bool,
    error: Option<SharedString>,
    work: Task<()>,
    scroll: UniformListScrollHandle,
    _query: Subscription,
}

pub fn open(files: &Entity<Files>, workspace: Option<Workspace>, window: &mut Window, cx: &mut App) {
    let Some(workspace) = workspace else { return };
    if window.has_active_dialog(cx) {
        return;
    }
    let label = format!("Search file contents in {}", workspace.project);
    let search = cx.new(|cx| Search::new(files.clone(), workspace, window, cx));
    window.open_dialog(cx, move |dialog, window, _| {
        let height = (crate::titlebar::room(window).height * 0.75).min(px(640.));
        dialog.title(label.clone()).w(px(720.)).child(div().h(height).child(search.clone()))
    });
}

impl Search {
    fn new(files: Entity<Files>, workspace: Workspace, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(format!("Search in {}", workspace.project)));
        let changes = cx.subscribe_in(&query, window, |this, _, event, window, cx| match event {
            InputEvent::Change => this.search(cx),
            InputEvent::PressEnter { .. } => this.open_line(this.chosen, window, cx),
            _ => {}
        });
        let focused = query.clone();
        window.defer(cx, move |window, cx| focused.update(cx, |query, cx| query.focus(window, cx)));
        Self {
            files,
            workspace,
            query,
            matches_case: false,
            matches_word: false,
            is_regex: false,
            found: vec![],
            is_cut: false,
            rows: vec![],
            chosen: 0,
            is_searching: false,
            error: None,
            work: Task::ready(()),
            scroll: UniformListScrollHandle::new(),
            _query: changes,
        }
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let query: String = self.query.read(cx).value().chars().take(256).collect();
        self.error = None;
        if query.trim().is_empty() {
            (self.is_searching, self.work) = (false, Task::ready(()));
            self.show(vec![], false, cx);
            return;
        }
        self.is_searching = true;
        cx.notify();
        let input = json!({ "cwd": self.workspace.folder, "query": query, "limit": LIMIT, "caseSensitive": self.matches_case, "wholeWord": self.matches_word, "useRegex": self.is_regex });
        let workspace = self.workspace.clone();
        self.work = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(150)).await;
            let answer = workspace.call::<ProjectsSearchContents>(input).await;
            let _ = this.update(cx, |this, cx| {
                this.is_searching = false;
                match answer {
                    Ok(found) => {
                        this.error = found.regex_fallback_error.is_some().then(|| "Invalid regular expression".into());
                        let matches = if this.error.is_some() { vec![] } else { found.matches };
                        this.show(matches, found.truncated, cx);
                    }
                    Err(problem) => {
                        this.error = Some(problem.text());
                        this.show(vec![], false, cx);
                    }
                }
            });
        });
    }

    fn show(&mut self, found: Vec<ProjectContentMatch>, is_cut: bool, cx: &mut Context<Self>) {
        self.rows.clear();
        for (at, line) in found.iter().enumerate() {
            if at == 0 || found[at - 1].path != line.path {
                let count = found[at..].iter().take_while(|other| other.path == line.path).count();
                self.rows.push(Row::File { path: line.path.clone(), count });
            }
            self.rows.push(Row::Line(at));
        }
        (self.found, self.is_cut, self.chosen) = (found, is_cut, 0);
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        if self.found.is_empty() {
            return;
        }
        self.chosen = (self.chosen as isize + by).rem_euclid(self.found.len() as isize) as usize;
        if let Some(row) = self.rows.iter().position(|row| matches!(row, Row::Line(at) if *at == self.chosen)) {
            self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    fn open_line(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(found) = self.found.get(at).filter(|_| !self.is_searching) else { return };
        let (files, path, line) = (self.files.clone(), found.path.clone(), found.line_number as u64);
        window.close_dialog(cx);
        window.defer(cx, move |window, cx| files.update(cx, |files, cx| files.open(&path, Some(line), true, window, cx)));
    }

    fn row(&self, row: usize, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        match &self.rows[row] {
            Row::File { path, count } => h_flex()
                .w_full()
                .h(ROW)
                .px_2()
                .gap_2()
                .text_xs()
                .child(Icon::new(file_icon(path)).size_3p5())
                .child(div().flex_none().font_weight(FontWeight::MEDIUM).child(path.rsplit('/').next().unwrap_or(path).to_owned()))
                .child(div().flex_1().min_w_0().truncate().text_color(colors.muted_foreground).child(parent(path).to_owned()))
                .child(div().px_1p5().rounded_full().bg(colors.muted).text_color(colors.muted_foreground).child(count.to_string()))
                .into_any_element(),
            Row::Line(at) => {
                let at = *at;
                let found = &self.found[at];
                let (text, marks) = shown(found);
                let mark = HighlightStyle { background_color: Some(colors.warning.opacity(0.35)), ..Default::default() };
                let label = format!("Line {}: {text}", found.line_number);
                h_flex()
                    .id(("line", at))
                    .role(Role::ListItem)
                    .aria_label(label)
                    .w_full()
                .h(ROW)
                    .px_2()
                    .gap_3()
                    .rounded_md()
                    .cursor_pointer()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_xs()
                    .when(at == self.chosen, |line| line.bg(colors.accent))
                    .hover(|line| line.bg(colors.accent.opacity(0.6)))
                    .child(div().w(px(44.)).flex_none().text_right().text_color(colors.muted_foreground).child(found.line_number.to_string()))
                    .child(div().flex_1().min_w_0().truncate().child(StyledText::new(text).with_highlights(marks.into_iter().map(|range| (range, mark)).collect::<Vec<_>>())))
                    .on_click(cx.listener(move |this, _, window, cx| this.open_line(at, window, cx)))
                    .into_any_element()
            }
        }
    }
}

/// The line without its indent, cut around the first find, and the finds in it. The server counts UTF-16.
fn shown(found: &ProjectContentMatch) -> (String, Vec<Range<usize>>) {
    let line = &found.line_content;
    let byte = |wanted: i64| {
        let mut units = 0;
        line.char_indices().find(|(_, c)| { units += c.len_utf16() as i64; units > wanted }).map_or(line.len(), |(at, _)| at)
    };
    let marks: Vec<Range<usize>> = found.match_ranges.iter().map(|range| byte(range.start)..byte(range.end)).filter(|range| range.start < range.end).collect();
    let first = marks.first().map_or(0, |range| range.start);
    let indent = line.len() - line.trim_start().len();
    let from = line.floor_char_boundary(if first > 120 { first - 60 } else { indent.min(first) });
    let to = line.floor_char_boundary(line.len().min(from + 400));
    let lead = if from > indent { "…" } else { "" };
    let marks = marks.into_iter().filter(|range| range.start >= from && range.end <= to).map(|range| range.start - from + lead.len()..range.end - from + lead.len());
    (format!("{lead}{}", line[from..to].replace(['\t', '\r'], " ")), marks.collect())
}

impl Render for Search {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let option = |id: &'static str, text: &'static str, label: &'static str, is_on: bool| Button::new(id).ghost().xsmall().label(text).accessibility_label(label).tooltip(label).selected(is_on);
        let count = self.found.len();
        let files = self.rows.len() - count;
        let may_read = self.workspace.may("filesystem:read") != Some(false);
        let status = if !may_read {
            "This connection cannot read host files.".into()
        } else if let Some(error) = &self.error {
            error.to_string()
        } else if self.is_searching {
            "Searching…".into()
        } else if self.query.read(cx).value().trim().is_empty() {
            "Type to search across your project.".into()
        } else if count == 0 {
            "No results found.".into()
        } else {
            format!("{count}{} {} in {files} {}", if self.is_cut { "+" } else { "" }, if count == 1 { "result" } else { "results" }, if files == 1 { "file" } else { "files" })
        };
        let is_error = self.error.is_some();
        v_flex()
            .key_context("ContentSearch")
            .size_full()
            .gap_2()
            .on_action(cx.listener(|this, _: &Next, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &Previous, _, cx| this.step(-1, cx)))
            .child(
                h_flex()
                    .gap_1()
                    .child(div().flex_1().child(Input::new(&self.query).prefix(Icon::new(IconName::Search).size_4()).aria_label("Search project contents")))
                    .child(option("case", "Aa", "Match case", self.matches_case).on_click(cx.listener(|this, _, _, cx| {
                        this.matches_case = !this.matches_case;
                        this.search(cx);
                    })))
                    .child(option("word", "ab", "Match whole word", self.matches_word).on_click(cx.listener(|this, _, _, cx| {
                        this.matches_word = !this.matches_word;
                        this.search(cx);
                    })))
                    .child(option("regex", ".*", "Use regular expression", self.is_regex).on_click(cx.listener(|this, _, _, cx| {
                        this.is_regex = !this.is_regex;
                        this.search(cx);
                    }))),
            )
            .child(div().id("status").role(Role::Status).aria_label(status.clone()).text_xs().text_color(if is_error { colors.danger } else { colors.muted_foreground }).child(status))
            .child(
                div().id("results").role(Role::List).aria_label("Results").flex_1().min_h_0().child(
                    uniform_list("lines", self.rows.len(), cx.processor(|this, range: Range<usize>, _, cx| range.map(|row| this.row(row, cx)).collect::<Vec<_>>())).size_full().track_scroll(&self.scroll),
                ),
            )
    }
}
