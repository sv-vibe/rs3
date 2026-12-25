//! A selection owned as data: it names rows and offsets, so it survives rows the list has dropped.
use crate::markdown::{Container, Kind, Row};
use std::{ops::Range, rc::Rc};
use unicode_segmentation::UnicodeSegmentation as _;

/// A row, and a byte offset in its text.
pub type Place = (usize, usize);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Unit {
    Char,
    Word,
    Paragraph,
}

/// What was first pressed and what the pointer reached, each a whole unit, so dragging back past the
/// start keeps the first word or paragraph selected.
#[derive(Clone, Copy, Debug)]
pub struct Selection {
    pub origin: (Place, Place),
    pub head: (Place, Place),
}

impl Selection {
    pub fn range(&self) -> Option<(Place, Place)> {
        let range = (self.origin.0.min(self.head.0), self.origin.1.max(self.head.1));
        (range.0 != range.1).then_some(range)
    }

    pub fn within(&self, row: usize, text: &str) -> Option<Range<usize>> {
        let (start, end) = self.range()?;
        if row < start.0 || row > end.0 {
            return None;
        }
        let from = if row == start.0 { start.1 } else { 0 };
        let to = if row == end.0 { end.1.min(text.len()) } else { text.len() };
        (from < to).then_some(from..to)
    }

    /// Follows rows `old`, replaced by `rows` new ones, keeping offsets inside the new text.
    pub fn moved(&mut self, old: Range<usize>, rows: &[Rc<Row>]) {
        for place in [&mut self.origin.0, &mut self.origin.1, &mut self.head.0, &mut self.head.1] {
            if place.0 >= old.end {
                place.0 = place.0 - old.len() + rows.len();
            } else if place.0 >= old.start {
                match rows.get(place.0 - old.start) {
                    Some(row) => place.1 = row.text.floor_char_boundary(place.1),
                    None if rows.is_empty() => *place = (old.start.saturating_sub(1), 0),
                    None => *place = (old.start + rows.len() - 1, rows[rows.len() - 1].text.len()),
                }
            }
        }
    }
}

impl Row {
    /// The word or paragraph around an offset.
    pub fn unit(&self, offset: usize, unit: Unit) -> Range<usize> {
        let cell = self.cells.iter().find(|cell| offset <= cell.end).cloned().unwrap_or(0..self.text.len());
        match unit {
            Unit::Char => offset..offset,
            Unit::Word => {
                if let Some((span, _)) = self.spans.iter().find(|(span, style)| style.code && span.contains(&offset)) {
                    return span.clone();
                }
                let words = self.text[cell.clone()].split_word_bound_indices();
                let word = words.map(|(at, word)| cell.start + at..cell.start + at + word.len()).find(|word| offset < word.end);
                word.unwrap_or(offset..cell.end)
            }
            Unit::Paragraph if matches!(self.kind, Kind::Code { .. }) => {
                let start = self.text[..offset].rfind('\n').map_or(0, |at| at + 1);
                start..self.text[offset..].find('\n').map_or(self.text.len(), |at| at + offset)
            }
            Unit::Paragraph => cell,
        }
    }

    /// Part of the text as it was written, so formulas read as their source.
    fn written(&self, range: Range<usize>) -> String {
        let mut out = String::new();
        let mut at = range.start;
        let copy = |text: &mut String, range: Range<usize>| {
            let mut start = range.start;
            for (link, _) in &self.links {
                if range.contains(&link.start) && self.text[link.clone()].starts_with(crate::markdown::CHIP_SPACE) {
                    text.push_str(&self.text[start..link.start]);
                    start = link.start + crate::markdown::CHIP_SPACE.len();
                }
            }
            text.push_str(&self.text[start..range.end]);
        };
        for (place, formula) in self.formulas.iter().filter(|(place, _)| place.start < range.end && range.start < place.end) {
            copy(&mut out, at..place.start.max(at));
            out.push_str(&formula.source);
            at = place.end.min(range.end);
        }
        copy(&mut out, at..range.end);
        out
    }

    /// Quote marks, list markers and indentation, as they read in plain text.
    fn prefix(&self) -> String {
        let mark = |container: &Container| match container {
            Container::Quote => "> ".to_owned(),
            Container::Item { checked: Some(done), .. } => format!("- [{}] ", if *done { "x" } else { " " }),
            Container::Item { marker: Some(marker), .. } if marker.ends_with('.') => format!("{marker} "),
            Container::Item { marker: Some(_), .. } => "- ".to_owned(),
            Container::Item { marker: None, .. } => "  ".to_owned(),
        };
        self.containers.iter().map(mark).collect()
    }
}

/// The selection as plain text: tables as tab-separated lines, lists with their markers, code untouched.
pub fn text(selection: &Selection, rows: &[Rc<Row>]) -> String {
    let Some((start, end)) = selection.range() else { return String::new() };
    let mut out = String::new();
    // A selection that stops right before a row does not reach into it.
    let last = if end.1 == 0 && end.0 > start.0 && !rows[end.0].text.is_empty() { end.0 - 1 } else { end.0 };
    for index in start.0..=last {
        let row = &rows[index];
        // Buttons and labels of the app are no part of the conversation.
        if matches!(row.kind, Kind::Line(_)) {
            continue;
        }
        if !out.is_empty() {
            out.push_str(if row.tight { "\n" } else { "\n\n" });
        }
        let Some(range) = selection.within(index, &row.text) else {
            match &row.kind {
                Kind::Rule => out.push_str("---"),
                Kind::Formula(formula) => out.push_str(&formula.source),
                Kind::Image(picture) => out.push_str(&picture.name),
                _ => {}
            }
            continue;
        };
        if start.0 != end.0 && range.start == 0 && matches!(row.kind, Kind::Text | Kind::Heading(_)) {
            out.push_str(&row.prefix());
        }
        out.push_str(&row.written(range));
    }
    out
}
