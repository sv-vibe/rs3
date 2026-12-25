//! Reads CSV and TSV. Follows `packages/shared/src/delimitedPreview.ts`.

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    pub rows: Vec<Vec<String>>,
    /// Whether rows, columns or parts of cells were left out, or a quote never ends.
    pub truncated: bool,
}

const MAX_COLUMNS: usize = 1024;
const MAX_CELL: usize = 2000;

pub fn table(text: &str, delimiter: char, max_rows: usize) -> Table {
    let delimiter = if delimiter == ',' && uses_semicolons(text) { ';' } else { delimiter };
    let text = text.trim_start_matches('\u{feff}').trim_start_matches(['\r', '\n']);
    let mut table = Table::default();
    let (mut row, mut cell) = (Vec::new(), String::new());
    let (mut quoted, mut has_content) = (false, false);
    // Whether anything followed the last line break.
    let mut is_open = false;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        is_open = true;
        if c == '"' {
            if quoted && chars.next_if(|(_, next)| *next == '"').is_some() {
                cell.push('"');
                has_content = true;
                continue;
            }
            if quoted || !has_content {
                quoted = !quoted;
                continue;
            }
        }
        if quoted || c != delimiter && c != '\n' && c != '\r' {
            cell.push(c);
            has_content = true;
            continue;
        }
        end_cell(&mut row, &mut cell, &mut table.truncated);
        has_content = false;
        if c != delimiter {
            table.rows.push(std::mem::take(&mut row));
            is_open = false;
            let end = if c == '\r' && chars.next_if(|(_, next)| *next == '\n').is_some() { at + 2 } else { at + 1 };
            if table.rows.len() == max_rows {
                table.truncated |= end < text.len();
                return table;
            }
        }
    }
    if is_open {
        end_cell(&mut row, &mut cell, &mut table.truncated);
        table.rows.push(row);
    }
    table.truncated |= quoted;
    table
}

fn end_cell(row: &mut Vec<String>, cell: &mut String, truncated: &mut bool) {
    let mut cell = std::mem::take(cell);
    if row.len() == MAX_COLUMNS {
        *truncated = true;
        return;
    }
    if let Some((end, _)) = cell.char_indices().scan(0, |units, (at, c)| { *units += c.len_utf16(); Some((at, *units)) }).find(|(_, units)| *units > MAX_CELL) {
        cell.truncate(end);
        *truncated = true;
    }
    row.push(cell);
}

/// Whether a file with the extension of comma-separated values separates them with semicolons.
/// Every record is compared with the first one; a quoted field can settle a tie.
fn uses_semicolons(text: &str) -> bool {
    #[derive(PartialEq)]
    enum Quote {
        Plain,
        Inside,
        Closed,
    }
    let text = text.trim_start_matches('\u{feff}').trim_start_matches(['\r', '\n']);
    let lower = text.get(..8.min(text.len())).unwrap_or_default().to_lowercase();
    let mark = lower.strip_prefix("\"sep=;\"").or(lower.strip_prefix("sep=;"));
    if mark.is_some_and(|rest| rest.starts_with(['\r', '\n'])) {
        return true;
    }
    let mut header: Option<(usize, usize)> = None;
    let (mut commas, mut semicolons, mut records) = (0, 0, 0);
    let (mut has_content, mut quote) = (false, Quote::Plain);
    let (mut separator, mut after_quoted): (Option<char>, Option<char>) = (None, None);
    let mut end_record = |has_content: &mut bool, commas: &mut usize, semicolons: &mut usize| -> Option<bool> {
        let counts = (std::mem::take(commas), std::mem::take(semicolons));
        if !std::mem::take(has_content) {
            return None;
        }
        let Some(header) = header else {
            header = Some(counts);
            return (counts.1 == 0).then_some(false);
        };
        records += 1;
        if counts.1 != header.1 {
            return Some(header.0 == 0 && counts.0 == 0 && counts.1 > 0);
        }
        (header.0 == 0 || counts.0 != header.0).then_some(true)
    };
    let mut previous = ' ';
    for c in text.chars() {
        let follows_return = std::mem::replace(&mut previous, c) == '\r';
        if quote == Quote::Inside {
            has_content = true;
            if c == '"' {
                quote = Quote::Closed;
            }
            continue;
        }
        if follows_return && c == '\n' {
            continue;
        }
        if quote == Quote::Closed {
            if c == '"' {
                quote = Quote::Inside;
                continue;
            }
            quote = Quote::Plain;
            if separator.is_none() && matches!(c, ',' | ';') {
                return c == ';';
            }
            if separator == Some(c) || matches!(c, '\r' | '\n') {
                after_quoted = after_quoted.or(separator);
            }
        }
        if matches!(c, '\r' | '\n') {
            if let Some(answer) = end_record(&mut has_content, &mut commas, &mut semicolons) {
                return answer;
            }
            separator = None;
            continue;
        }
        let starts_record = !std::mem::replace(&mut has_content, true);
        if c == '"' && (starts_record || separator.is_some()) {
            quote = Quote::Inside;
            continue;
        }
        commas += usize::from(c == ',');
        semicolons += usize::from(c == ';');
        separator = matches!(c, ',' | ';').then_some(c);
    }
    if quote != Quote::Inside {
        if quote == Quote::Closed {
            after_quoted = after_quoted.or(separator);
        }
        if let Some(answer) = end_record(&mut has_content, &mut commas, &mut semicolons) {
            return answer;
        }
    }
    match (records > 0, header) {
        (true, _) | (_, None) => after_quoted == Some(';'),
        (false, Some((commas, semicolons))) => after_quoted.map_or(semicolons > commas, |c| c == ';'),
    }
}
