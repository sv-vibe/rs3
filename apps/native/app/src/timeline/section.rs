//! The rows an item takes in the list, and how much of them is shown.
use super::item::{Block, Body, Item, Kind as Of, Picture, Source, Step};
use crate::markdown::{self, Container, Kind, Part, Row, Style};
use gpui_kit::{Pixels, SharedString};
use std::{collections::HashSet, rc::Rc};

pub const EVERYTHING: usize = usize::MAX;

#[derive(Default)]
pub struct Section {
    pub rows: Vec<Rc<Row>>,
    /// Where reparsing starts when text is appended: a source offset and a row.
    pub tail: (usize, usize),
    /// Bytes of row text revealed so far.
    pub revealed: usize,
    /// Rows of this section in the list.
    pub shown: usize,
    /// Whether a message another agent sent shows in full.
    pub open: bool,
    /// The space the item keeps above itself, and what is left below it.
    pub before: f32,
    pub after: f32,
    /// The buttons stand beside the message, because another of the user's follows closely.
    pub floats: bool,
    /// Shows more while the pointer is on it.
    pub reacts: bool,
    pub bubble: Option<Pixels>,
    pub body_fold: super::folds::BodyFold,
    /// The skills a message can name. Any other `$name` is text.
    pub skills: Rc<HashSet<String>>,
}

pub fn cost(row: &Row) -> usize {
    row.text.len().max(1)
}

/// A row's height at full width, near enough for the scrollbar.
pub fn estimate(row: &Row) -> f32 {
    let lines = row.text.lines().map(|line| line.len() / 100 + 1).sum::<usize>().max(1) as f32;
    row.gap
        + match row.kind {
            Kind::Code { first, last, .. } => lines * 18. + if first { 45. } else { 0. } + if last { 14. } else { 0. },
            Kind::Line(_) => 30.,
            Kind::Image(_) => 240.,
            Kind::Table { .. } => lines * 23. + 16.,
            _ => lines * 23.,
        }
}

fn line(part: Part, text: impl Into<SharedString>) -> Row {
    Row { cells: vec![], ..Row::plain(Kind::Line(part), text) }
}

fn image(picture: &Picture) -> Row {
    Row { gap: 8., ..Row::plain(Kind::Image(Rc::new(picture.clone())), "") }
}

impl Section {
    /// A section as it first enters the list: whole, unless its text is still being written.
    pub fn new(item: &Item, reveals: bool, skills: &Rc<HashSet<String>>) -> Self {
        let is_streaming = matches!(item.kind, Of::Reply { streaming: true, .. });
        let mut section = Self { revealed: if reveals && is_streaming { 0 } else { EVERYTHING }, skills: skills.clone(), ..Default::default() };
        section.rebuild(item);
        section
    }

    pub fn total(&self) -> usize {
        self.rows.iter().map(|row| cost(row)).sum()
    }

    /// The rows to show from `first` on.
    pub fn visible(&self, first: usize) -> Vec<Rc<Row>> {
        if self.revealed == EVERYTHING {
            return self.rows[first..].to_vec();
        }
        let mut left = self.revealed.saturating_sub(self.rows[..first].iter().map(|row| cost(row)).sum());
        let mut rows = Vec::new();
        for row in &self.rows[first..] {
            if left == 0 {
                break;
            }
            rows.push(if left >= cost(row) { row.clone() } else { Rc::new(row.truncated(left)) });
            left = left.saturating_sub(cost(row));
        }
        rows
    }

    /// Rebuilds the rows after the item changed, returning the first row that may differ.
    pub fn rebuild(&mut self, item: &Item) -> usize {
        self.bubble = None;
        let old_body = std::mem::take(&mut self.body_fold.rows);
        (self.before, self.after) = spaces(item);
        self.reacts = matches!(item.kind, Of::Step(_) | Of::Group { .. });
        if let Of::Reply { text, streaming: true, .. } = &item.kind
            && self.tail.0 <= text.len()
        {
            let (at, row) = self.tail;
            let parsed = markdown::parse(&markdown::settled(&text[at..]), false);
            for (old, new) in self.rows[row..].iter().zip(&parsed.rows) {
                if let (Kind::Code { code: old, .. }, Kind::Code { code: new, first: true, .. }) = (&old.kind, &new.kind) {
                    new.grow_from(old);
                }
            }
            self.rows.truncate(row);
            self.rows.extend(parsed.rows.into_iter().map(Rc::new));
            self.tail = (at + parsed.tail.0, row + parsed.tail.1);
            return row;
        }
        self.tail = (0, 0);
        let rows = match &item.kind {
            Of::User(user) => {
                let mut rows = vec![];
                let folded = user.author.clone().filter(|_| user.folds());
                let shows = folded.is_none() || self.open;
                self.floats = user.before_own && shows;
                rows.extend(folded.map(|author| line(Part::Author, author)));
                if shows {
                    rows.extend((!user.attachments.is_empty()).then(|| line(Part::Attachments, "")));
                    let start = rows.len();
                    rows.extend(super::cite::rows(user, &self.skills));
                    self.body_fold.rows = if user.folds() { 0..0 } else { start..rows.len() };
                }
                rows.extend((shows && !self.floats).then(|| line(Part::Meta, "")));
                rows
            }
            Of::Reply { text, meta, .. } => {
                let mut rows = markdown::parse(text, false).rows;
                rows.extend(meta.is_some().then(|| line(Part::Meta, "")));
                rows
            }
            Of::Plan { text, .. } => [vec![line(Part::Main, "Proposed plan")], markdown::parse(text, false).rows].concat(),
            Of::Step(step) => {
                let mut rows = vec![if step.question {
                    Row::summary(Kind::Line(Part::Main), "", &step.label)
                } else {
                    line(Part::Main, step.label.clone())
                }];
                rows.extend(body(step).into_iter().map(|mut row| {
                    row.containers.insert(0, Container::Item { marker: None, checked: None, wide: false });
                    row.shared += 1;
                    row
                }));
                rows
            }
            Of::Problem { label, text, .. } => {
                let mut rows = vec![line(Part::Main, label.clone())];
                rows.extend((!text.is_empty()).then(|| Row { gap: 4., containers: vec![Container::Item { marker: None, checked: None, wide: false }], ..Row::plain(Kind::Text, text.clone()) }));
                rows
            }
            Of::Pictures(pictures) => pictures.iter().map(image).collect(),
            Of::Meta { .. } => vec![line(Part::Meta, "")],
            _ => vec![line(Part::Main, "")],
        };
        let same = self.replace(rows);
        if old_body != self.body_fold.rows || same < self.body_fold.rows.end {
            self.body_fold.measured = None;
        }
        same
    }

    /// Keeps unchanged rows, so their measured heights stay.
    fn replace(&mut self, rows: Vec<Row>) -> usize {
        let same = self.rows.iter().zip(&rows).take_while(|(old, new)| ***old == **new).count();
        self.rows.truncate(same);
        self.rows.extend(rows.into_iter().skip(same).map(Rc::new));
        same
    }
}

/// As much as the rows of `MessagesTimeline.tsx` and `WorkLog.tsx` keep.
fn spaces(item: &Item) -> (f32, f32) {
    let end = |space: f32| if item.continues { 0. } else { space };
    match &item.kind {
        Of::User(user) => (0., if user.before_own { 4. } else { 16. }),
        Of::Reply { meta, .. } => (2., if meta.as_ref().is_some_and(|meta| meta.at > 0) { 18. } else { 10. }),
        Of::Plan { .. } => (2., 18.),
        Of::Meta { .. } | Of::Gap(_) => (0., 16.),
        Of::Turn { .. } | Of::Working { .. } => (0., 6.),
        Of::Group { open: true, .. } | Of::Thinking { fold: Some((_, true)), .. } => (0., 0.),
        Of::Step(step) if step.nested => (0., end(4.)),
        // The stop of a turn is one of its steps; the others stand a little apart.
        Of::Divider { icon, .. } if *icon != "circle-stop" => (4., 12.),
        _ => (0., end(8.)),
    }
}

/// What an opened step shows under its line.
fn body(step: &Step) -> Vec<Row> {
    let text = |text: &str| Row { gap: 6., ..Row::plain(Kind::Text, text.to_owned()) };
    let name = |text: String| Row { gap: 8., ..Row::plain(Kind::Name, text) };
    let code = |language: &str, text: &str, rows: &mut Vec<Row>| {
        let mut added = markdown::code(language, text);
        added[0].gap = 6.;
        rows.append(&mut added);
    };
    let blocks = match &step.body {
        Body::Closed => return vec![],
        Body::Loading => return vec![text("Loading output…")],
        Body::Failed(reason) => return vec![text(reason)],
        Body::Open(blocks) => blocks,
    };
    let mut rows = vec![];
    for block in blocks {
        match block {
            Block::Command { text: command, exit } => {
                code("bash", command, &mut rows);
                rows.extend(exit.map(|exit| name(format!("Exit code {exit}"))));
            }
            Block::Prose(source) => {
                let mut parsed = markdown::parse(source, false).rows;
                if let Some(first) = parsed.first_mut() {
                    first.gap = 6.;
                }
                rows.append(&mut parsed);
            }
            Block::Code { text, language, .. } => code(language.unwrap_or("output"), text, &mut rows),
            Block::Input { name: input, text, language } => {
                rows.push(name(input.clone()));
                if !text.is_empty() {
                    code(language.unwrap_or("text"), text, &mut rows);
                }
            }
            Block::File { path, start, text: part, note } => {
                rows.push(name(start.map_or(path.clone(), |start| format!("{path}:{start}"))));
                code(path.rsplit(['/', '.']).next().unwrap_or("text"), part, &mut rows);
                rows.extend(note.as_ref().map(|note| text(note)));
            }
            Block::Diff(diff) => code("diff", diff, &mut rows),
            Block::Counts { added, removed } => rows.push(name(format!("+{added} −{removed}"))),
            Block::Results(results) => {
                for result in results {
                    let mut row = text(&result.title);
                    if let Some(url) = &result.url {
                        row.spans = vec![(0..row.text.len(), Style { link: true, ..Default::default() })];
                        row.links = vec![(0..row.text.len(), url.clone().into())];
                    }
                    rows.push(row);
                    rows.extend(result.snippet.as_ref().map(|snippet| Row { gap: 0., tight: true, ..text(snippet) }));
                }
            }
            Block::Tasks(tasks) => {
                for (done, task) in tasks {
                    let marker = done.is_none().then(|| "◐".into());
                    rows.push(Row { gap: 3., tight: true, containers: vec![Container::Item { marker, checked: *done, wide: false }], ..text(task) });
                }
            }
            Block::Note(note) => rows.push(text(note)),
            Block::Images(count) => {
                let (thread, item) = &step.origin;
                rows.extend((0..*count).map(|index| {
                    let source = Source::Output { thread: thread.clone(), item: item.clone(), index };
                    image(&Picture { source, name: format!("Image {} of {}", index + 1, step.label).into(), size: None, pending: false })
                }));
            }
        }
    }
    rows
}
