//! Which words of a changed line changed.
use similar::{Algorithm, DiffOp, capture_diff_slices_deadline};
use std::{ops::Range, time::{Duration, Instant}};

/// Longer lines are only marked as a whole.
const LONGEST: usize = 1_000;

/// Byte ranges that differ between a removed line and the added one in its place. Nothing for
/// lines with too little in common, where marking almost every word would say nothing.
pub fn changed_words(old: &str, new: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    if old.len() > LONGEST || new.len() > LONGEST || old == new {
        return Default::default();
    }
    let (a, b) = (words(old), words(new));
    let (left, right): (Vec<&str>, Vec<&str>) = (a.iter().map(|range| &old[range.clone()]).collect(), b.iter().map(|range| &new[range.clone()]).collect());
    let ops = capture_diff_slices_deadline(Algorithm::Myers, &left, &right, Some(Instant::now() + Duration::from_millis(20)));
    let length = |words: &[&str]| words.iter().map(|word| word.trim().len()).sum::<usize>();
    let shared: usize = ops.iter().map(|op| if let DiffOp::Equal { old_index, len, .. } = op { length(&left[*old_index..old_index + len]) } else { 0 }).sum();
    if shared * 10 < length(&left).max(length(&right)) * 3 {
        return Default::default();
    }
    let mut found = (Vec::new(), Vec::new());
    for op in ops.iter().filter(|op| !matches!(op, DiffOp::Equal { .. })) {
        push(&mut found.0, &a, op.old_range());
        push(&mut found.1, &b, op.new_range());
    }
    (join(found.0, old), join(found.1, new))
}

fn push(found: &mut Vec<Range<usize>>, words: &[Range<usize>], changed: Range<usize>) {
    if !changed.is_empty() {
        found.push(words[changed.start].start..words[changed.end - 1].end);
    }
}

/// Changes with only a space between them read as one.
fn join(ranges: Vec<Range<usize>>, line: &str) -> Vec<Range<usize>> {
    let mut joined: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        match joined.last_mut() {
            Some(last) if line[last.end..range.start].trim().is_empty() => last.end = range.end,
            _ => joined.push(range),
        }
    }
    joined
}

/// Runs of letters and digits, runs of white space, and every other character alone.
fn words(line: &str) -> Vec<Range<usize>> {
    let class = |c: char| if c.is_alphanumeric() || c == '_' { 1 } else if c.is_whitespace() { 2 } else { 0 };
    let mut words: Vec<Range<usize>> = Vec::new();
    let mut last = 0;
    for (at, c) in line.char_indices() {
        let end = at + c.len_utf8();
        match words.last_mut() {
            Some(word) if class(c) != 0 && class(c) == last => word.end = end,
            _ => words.push(at..end),
        }
        last = class(c);
    }
    words
}
