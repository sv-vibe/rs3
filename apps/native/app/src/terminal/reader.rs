//! Gives screen readers the rows in view and the cursor's place in them.
use super::surface::Surface;
use gpui_kit::*;

/// Most characters a run may hold.
const RUN: usize = 255;

struct Run {
    text: String,
    lengths: Vec<u8>,
    words: Vec<u8>,
    xs: Vec<f32>,
    widths: Vec<f32>,
    bounds: accesskit::Rect,
    /// The row goes on in the next run.
    continues: bool,
}

pub struct Rows {
    runs: Vec<Run>,
    cursor: Option<(usize, usize)>,
}

impl Surface {
    pub(super) fn reader_rows(&self, scale: f32) -> Rows {
        let mut out = Rows { runs: vec![], cursor: None };
        let width = f32::from(self.metrics.width) * scale;
        for (y, line) in self.frame.lines.iter().enumerate() {
            // Its text, where it starts, and how many cells it covers.
            let mut characters: Vec<(String, usize, usize)> = vec![];
            let cursor = self.frame.cursor.filter(|cursor| cursor.at.y == y).map(|cursor| cursor.at.x);
            for (x, cell) in line.cells.iter().enumerate() {
                let mut text = String::new();
                cell.push_text(&mut text);
                match characters.last_mut() {
                    Some((_, _, cells)) if text.is_empty() => *cells += 1,
                    _ if text.len() <= RUN => characters.push((text, x, 1)),
                    _ => characters.push((" ".into(), x, 1)),
                }
            }
            let used = characters.iter().rposition(|(text, ..)| text != " ").map_or(0, |last| last + 1);
            let used = used.max(cursor.map_or(0, |x| characters.iter().take_while(|(_, start, _)| *start < x).count()));
            characters.truncate(used);
            let end = characters.last().map_or(0, |(_, x, cells)| x + cells);
            if !line.wraps {
                characters.push(("\n".into(), end, 0));
            }
            let top = self.cell_bounds(rs3_ghostty::Point { x: 0, y }, 1);
            let count = characters.len().div_ceil(RUN).max(1);
            for number in 0..count {
                let part = &characters[(number * RUN).min(characters.len())..((number + 1) * RUN).min(characters.len())];
                let from = part.first().map_or(0, |(_, x, _)| *x);
                let to = part.last().map_or(from, |(_, x, cells)| x + cells);
                if let Some(x) = cursor.filter(|x| *x >= from && (*x <= to || number + 1 == count)) {
                    out.cursor = Some((out.runs.len(), part.iter().take_while(|(_, start, _)| *start < x).count()));
                }
                let is_blank = |index: usize| part[index].0.trim().is_empty();
                out.runs.push(Run {
                    text: part.iter().map(|(text, ..)| text.as_str()).collect(),
                    lengths: part.iter().map(|(text, ..)| text.len() as u8).collect(),
                    words: (0..part.len()).filter(|index| !is_blank(*index) && (*index == 0 || is_blank(index - 1))).map(|index| index as u8).collect(),
                    xs: part.iter().map(|(_, x, _)| (x - from) as f32 * width).collect(),
                    widths: part.iter().map(|(_, _, cells)| *cells as f32 * width).collect(),
                    bounds: accesskit::Rect {
                        x0: f64::from(f32::from(top.left()) * scale + from as f32 * width),
                        y0: f64::from(f32::from(top.top()) * scale),
                        x1: f64::from(f32::from(top.left()) * scale + to as f32 * width),
                        y1: f64::from(f32::from(top.bottom()) * scale),
                    },
                    continues: number + 1 < count,
                });
            }
        }
        out
    }
}

impl Rows {
    pub fn push(self, builder: &mut A11ySubtreeBuilder) {
        let ids: Vec<_> = (0..self.runs.len()).map(|index| builder.synthetic_node_id(("row", index))).collect();
        let mut continued = false;
        for (index, run) in self.runs.into_iter().enumerate() {
            let mut node = accesskit::Node::new(accesskit::Role::TextRun);
            node.set_text_direction(accesskit::TextDirection::LeftToRight);
            if run.continues {
                node.set_next_on_line(ids[index + 1]);
            }
            if continued {
                node.set_previous_on_line(ids[index - 1]);
            }
            continued = run.continues;
            node.set_value(run.text);
            node.set_character_lengths(run.lengths);
            node.set_word_starts(run.words);
            node.set_character_positions(run.xs);
            node.set_character_widths(run.widths);
            node.set_bounds(run.bounds);
            builder.push_child(ids[index], node);
        }
        if let Some((run, character)) = self.cursor {
            let place = accesskit::TextPosition { node: ids[run], character_index: character };
            builder.parent_node().set_text_selection(accesskit::TextSelection { anchor: place, focus: place });
        }
    }
}
