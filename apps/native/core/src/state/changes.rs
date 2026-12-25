/// One edit to a list, in the order the edits happened.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RowChange {
    /// The row at this index has new content.
    Updated(usize),
    /// `removed` rows starting at `at` gave way to `added` new ones.
    Replaced { at: usize, removed: usize, added: usize },
}

/// The edits that turn `old` into `new`: per-row updates when the rows stay in place, otherwise
/// one replacement of the part between the shared start and the shared end.
pub fn splice<T>(old: &[T], new: &[T], same_row: impl Fn(&T, &T) -> bool, same_content: impl Fn(&T, &T) -> bool, changes: &mut Vec<RowChange>) {
    if old.len() == new.len() && old.iter().zip(new).all(|(a, b)| same_row(a, b)) {
        changes.extend((0..new.len()).filter(|&i| !same_content(&old[i], &new[i])).map(RowChange::Updated));
        return;
    }
    let same = |a: &T, b: &T| same_row(a, b) && same_content(a, b);
    let start = old.iter().zip(new).take_while(|(a, b)| same(a, b)).count();
    let end = old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(a, b)| same(a, b)).count();
    changes.push(RowChange::Replaced { at: start, removed: old.len() - start - end, added: new.len() - start - end });
}
