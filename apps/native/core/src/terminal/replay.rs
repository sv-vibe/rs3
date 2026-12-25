//! Joins output to a history whose last escape sequence the server cut off, as `skipTerminalSnapshotContinuation`
//! in the product's `terminal.ts` does.

const GROUND: u32 = 0;
const ESCAPE: u32 = 1;
const INTERMEDIATE: u32 = 2;
const CSI: u32 = 3;
const DCS: u32 = 4;
const STRING: u32 = 5;
const OSC: u32 = 6;

/// The parser's state after one UTF-16 unit, and the control byte that ended a sequence with how many
/// bytes of its character are left. Bits above the low three hold a high surrogate.
fn next(state: u32, unit: u16) -> (u32, Option<(u8, usize)>) {
    if unit == 0x1b {
        return (ESCAPE, None);
    }
    if state == GROUND || unit == 0x18 || unit == 0x1a {
        return (GROUND, None);
    }
    let mut mode = state & 7;
    if unit < 0x80 {
        let to = match mode {
            ESCAPE => match unit {
                0..0x20 | 0x7f => mode,
                0x20..0x30 => INTERMEDIATE,
                0x5b => CSI,
                0x5d => OSC,
                0x50 => DCS,
                0x58 | 0x5e | 0x5f => STRING,
                _ => GROUND,
            },
            INTERMEDIATE if unit >= 0x30 && unit != 0x7f => GROUND,
            CSI if unit >= 0x40 && unit != 0x7f => GROUND,
            OSC if unit == 0x07 => GROUND,
            _ => mode,
        };
        return (to, None);
    }
    if mode == OSC {
        return (mode, None);
    }
    let unit = u32::from(unit);
    let codepoint = match unit {
        0xd800..=0xdbff => return (mode | unit << 3, None),
        0xdc00..=0xdfff if state < 8 => return (mode, None),
        0xdc00..=0xdfff => 0x10000 + (((state >> 3) - 0xd800) << 10) + (unit - 0xdc00),
        _ => unit,
    };
    // Inside a sequence the parser reads bytes, so a continuation byte below 0xa0 is a control.
    let rest = if codepoint > 0xffff { 2 } else { usize::from(codepoint > 0x7ff) };
    for left in (0..=rest).rev() {
        let byte = 0x80 | (codepoint >> (6 * left) & 0x3f) as u8;
        mode = match byte {
            0xa0.. => mode,
            0x9d => return (OSC, None),
            0x90 => DCS,
            0x9b => CSI,
            0x98 | 0x9e | 0x9f => STRING,
            _ => return (GROUND, Some((byte, left))),
        };
    }
    (mode, None)
}

struct Scan {
    state: u32,
    /// Bytes read.
    end: usize,
    control: String,
    /// How many replacement characters stand for what was left of a character.
    replaced: usize,
}

fn scan(mut state: u32, data: &str) -> Scan {
    let mut out = Scan { state, end: 0, control: String::new(), replaced: 0 };
    let mut last = "";
    'characters: for (at, character) in data.char_indices() {
        for unit in character.encode_utf16(&mut [0; 2]) {
            if state == GROUND {
                break 'characters;
            }
            // Controls inside a CSI take effect even when the CSI itself is dropped.
            if state & 7 == CSI && *unit < 0x10 {
                out.control.push(character);
            }
            let (to, ended) = next(state, *unit);
            state = to;
            if let Some((byte, left)) = ended {
                last = match byte {
                    0x84 => "\x1bD",
                    0x85 => "\x1bE",
                    0x88 => "\x1bH",
                    0x8d => "\x1bM",
                    _ => last,
                };
                out.replaced = left;
            }
        }
        out.end = at + character.len_utf8();
    }
    out.control.push_str(last);
    out.state = state;
    out
}

/// Skips the rest of a sequence whose start is missing. Returns the state to skip on with, zero once
/// the sequence is over, and what the terminal should get of `data`.
pub fn skip_continuation(state: u32, data: &str) -> (u32, String) {
    if data.is_empty() || state == GROUND {
        return (state, data.into());
    }
    if state == ESCAPE {
        return (GROUND, data.strip_prefix('\\').map_or_else(|| format!("\x1b{data}"), str::to_owned));
    }
    let limit = data.find('\x1b').unwrap_or(data.len());
    let found = scan(state, &data[..limit]);
    let rest = &data[found.end..];
    if found.state == GROUND || rest.is_empty() {
        return (found.state, found.control + &"\u{fffd}".repeat(found.replaced) + rest);
    }
    // Whether a last ESC starts a new sequence or ends this one shows only in what follows.
    if rest.len() == 1 {
        return (ESCAPE, found.control);
    }
    (GROUND, found.control + rest.strip_prefix("\x1b\\").unwrap_or(rest))
}
