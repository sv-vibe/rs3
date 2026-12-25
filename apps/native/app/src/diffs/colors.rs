//! A diff's colours: its rows, its code and the words that changed.
use super::rows::{Lines, shown, to_shown};
use crate::highlight;
use gpui_kit::{App, HighlightStyle, Hsla, Rgba, SharedString, component::{ActiveTheme as _, highlighter::HighlightTheme}, rgb};
use rs3_core::diff::{Kind, changed_words};
use std::{ops::Range, sync::Arc};

/// Past this much code, colouring it would take longer than reading it.
const MOST_CODE: usize = 1_000_000;
const LONGEST_LINE: usize = 1_000;

#[derive(Clone, Copy)]
pub struct Palette {
    pub added: Hsla,
    pub removed: Hsla,
    pub added_text: Hsla,
    pub removed_text: Hsla,
    pub added_row: Hsla,
    pub removed_row: Hsla,
    pub added_number: Hsla,
    pub removed_number: Hsla,
    pub added_word: Hsla,
    pub removed_word: Hsla,
    pub gap: Hsla,
    pub blank: Hsla,
    pub number: Hsla,
    pub picked: Hsla,
    pub hit: Hsla,
    pub active_hit: Hsla,
}

/// `keep` of `under`, the rest of `over`.
fn mix(under: Hsla, over: Hsla, keep: f32) -> Hsla {
    let (a, b): (Rgba, Rgba) = (under.into(), over.into());
    let part = |a: f32, b: f32| a * keep + b * (1. - keep);
    Rgba { r: part(a.r, b.r), g: part(a.g, b.g), b: part(a.b, b.b), a: 1. }.into()
}

impl Palette {
    /// The web's `diffTheme.css`; the other pair of colours is for colour-blind readers.
    pub fn new(is_colorblind: bool, cx: &App) -> Self {
        let (colors, dark) = (cx.theme().colors, cx.theme().is_dark());
        let pick = |light: u32, night: u32| -> Hsla { rgb(if dark { night } else { light }).into() };
        let (added, removed) = if is_colorblind { (pick(0x155dfc, 0x51a2ff), pick(0xf54900, 0xff8904)) } else { (colors.success, colors.danger) };
        let (added_text, removed_text) = if is_colorblind { (added, removed) } else { (pick(0x007a55, 0x00d492), pick(0xc10007, 0xff6467)) };
        let (row, number, word) = if dark { (0.7, 0.6, 0.32) } else { (0.5, 0.35, 0.38) };
        let base = colors.background;
        Palette {
            added,
            removed,
            added_text,
            removed_text,
            added_row: mix(base, added, row),
            removed_row: mix(base, removed, row),
            added_number: mix(base, added, number),
            removed_number: mix(base, removed, number),
            added_word: added.opacity(word),
            removed_word: removed.opacity(word),
            gap: mix(base, colors.foreground, 0.97),
            blank: mix(base, colors.foreground, 0.95),
            number: mix(colors.foreground, base, 0.65),
            picked: colors.primary.opacity(if dark { 0.3 } else { 0.18 }),
            hit: pick(0xffdf20, 0xa65f00).opacity(0.55),
            active_hit: pick(0xff8904, 0xf54900).opacity(0.8),
        }
    }
}

pub type Spans = Vec<(Range<usize>, HighlightStyle)>;

/// Per line, in the drawn text.
#[derive(Default)]
pub struct Colors {
    pub code: Vec<Spans>,
    pub words: Vec<Vec<Range<usize>>>,
}

/// Slow; for the background.
pub fn color(path: &str, lines: &Lines, theme: &Arc<HighlightTheme>) -> Colors {
    let mut colors = Colors { code: vec![vec![]; lines.all.len()], words: vec![vec![]; lines.all.len()] };
    for hunk in lines.hunks() {
        let mut at = hunk.start;
        while at < hunk.end {
            let run = |from: usize, kind: Kind| from + lines.all[from..hunk.end].iter().take_while(|line| line.kind == kind).count();
            let removed = run(at, Kind::Removed);
            let added = run(removed, Kind::Added);
            for step in 0..(removed - at).min(added - removed) {
                let (old, new) = (at + step, removed + step);
                let found = changed_words(&lines.all[old].text, &lines.all[new].text);
                for (line, words) in [(old, found.0), (new, found.1)] {
                    let text = &lines.all[line].text;
                    colors.words[line] = words.into_iter().map(|word| to_shown(text, word.start)..to_shown(text, word.end)).collect();
                }
            }
            at = added.max(at + 1);
        }
    }
    if lines.all.iter().map(|line| line.text.len()).sum::<usize>() > MOST_CODE {
        return colors;
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    let language = SharedString::from(match name.rsplit_once('.') {
        Some((_, extension)) => extension.to_lowercase(),
        None => name.to_lowercase(),
    });
    for stretch in lines.stretches() {
        // Each side reads as code by itself; both together would not.
        for other in [Kind::Added, Kind::Removed] {
            let is_new = other == Kind::Removed;
            if !is_new && lines.all[stretch.clone()].iter().all(|line| line.kind == Kind::Context) {
                continue;
            }
            let (mut text, mut starts) = (String::new(), Vec::new());
            for line in stretch.clone().filter(|line| lines.all[*line].kind != other) {
                starts.push((text.len(), line));
                if lines.all[line].text.len() <= LONGEST_LINE {
                    text.push_str(&shown(&lines.all[line].text).0);
                }
                text.push('\n');
            }
            let mut spans = highlight::highlight(&language, &text.as_str().into(), theme).into_iter().peekable();
            for (index, (start, line)) in starts.iter().enumerate() {
                let end = starts.get(index + 1).map_or(text.len(), |(next, _)| *next) - 1;
                let own = &mut colors.code[*line];
                // The old side's context was coloured with the old code; the new side's wins.
                own.clear();
                while let Some((range, style)) = spans.peek() {
                    if range.start >= end {
                        break;
                    }
                    if range.end > *start {
                        own.push((range.start.max(*start) - start..range.end.min(end) - start, *style));
                    }
                    if range.end > end {
                        break;
                    }
                    spans.next();
                }
            }
        }
    }
    colors
}

/// Lays backgrounds over coloured code; later ones cover earlier ones.
pub fn overlay(code: &Spans, backgrounds: &[(Range<usize>, Hsla)], length: usize) -> Spans {
    let edges = code.iter().map(|(range, _)| range).chain(backgrounds.iter().map(|(range, _)| range)).flat_map(|range| [range.start.min(length), range.end.min(length)]);
    let mut edges: Vec<usize> = edges.chain([0, length]).collect();
    edges.sort_unstable();
    edges.dedup();
    let mut spans = Spans::new();
    for pair in edges.windows(2) {
        let own = code.partition_point(|(range, _)| range.end <= pair[0]);
        let mut style = code.get(own).filter(|(range, _)| range.start <= pair[0]).map(|(_, style)| *style).unwrap_or_default();
        if let Some((_, color)) = backgrounds.iter().rfind(|(range, _)| range.start <= pair[0] && pair[1] <= range.end) {
            style.background_color = Some(*color);
        }
        if style != HighlightStyle::default() {
            spans.push((pair[0]..pair[1], style));
        }
    }
    spans
}
