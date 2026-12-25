//! Code colours, from gpui-kit's tree-sitter highlighter. The first use of a language compiles its
//! queries, which can take a tenth of a second, so this runs in the background.
use crate::markdown::Code;
use gpui_kit::{
    App, HighlightStyle, SharedString, Task,
    component::{
        ActiveTheme as _, Rope,
        highlighter::{HighlightTheme, SyntaxHighlighter},
    },
};
use std::{collections::HashMap, ops::Range, rc::Rc, sync::{Arc, Mutex}};

type Ranges = Rc<[(Range<usize>, HighlightStyle)]>;

#[derive(Clone, Default, Debug)]
pub struct Styles {
    ranges: Ranges,
    /// The theme the colours are for, or were last asked for.
    asked: Option<bool>,
}

impl Code {
    /// The colours known so far for part of the block, relative to its start.
    pub fn colors(&self, part: Range<usize>) -> Vec<(Range<usize>, HighlightStyle)> {
        let ranges = self.styles.borrow().ranges.clone();
        let first = ranges.partition_point(|(range, _)| range.end <= part.start);
        ranges[first..]
            .iter()
            .take_while(|(range, _)| range.start < part.end)
            .map(|(range, style)| (range.start.max(part.start) - part.start..range.end.min(part.end) - part.start, *style))
            .collect()
    }

    /// Starts working out the colours unless that has been done for this theme.
    pub fn ask(&self, cx: &App) -> Option<Task<Vec<(Range<usize>, HighlightStyle)>>> {
        let dark = cx.theme().is_dark();
        if self.styles.borrow().asked == Some(dark) {
            return None;
        }
        self.styles.borrow_mut().asked = Some(dark);
        let (language, text, theme) = (self.language.clone(), self.text.clone(), cx.theme().highlight_theme.clone());
        Some(cx.background_executor().spawn(async move { highlight(&language, &text, &theme) }))
    }

    pub fn set_colors(&self, colors: Vec<(Range<usize>, HighlightStyle)>) {
        self.styles.borrow_mut().ranges = colors.into();
    }

    /// Takes the colours of a shorter version of this block, to show until its own are ready.
    pub fn grow_from(&self, old: &Code) {
        if self.language == old.language && self.text.starts_with(old.text.as_ref()) {
            self.styles.borrow_mut().ranges = old.styles.borrow().ranges.clone();
        }
    }
}

pub fn highlight(language: &SharedString, text: &SharedString, theme: &Arc<HighlightTheme>) -> Vec<(Range<usize>, HighlightStyle)> {
    let language = match language.as_ref() {
        "" | "output" | "result" | "text" | "txt" | "plain" | "plaintext" => return vec![],
        "shell" | "zsh" | "console" => "bash",
        "jsx" => "tsx",
        "mts" | "cts" => "typescript",
        "mjs" | "cjs" => "javascript",
        "h" => "c",
        "hpp" | "cc" | "cxx" => "cpp",
        "patch" => "diff",
        other => other,
    };
    // Making a highlighter costs far more than colouring a block with it.
    static READY: Mutex<Option<HashMap<String, SyntaxHighlighter>>> = Mutex::new(None);
    let mut ready = READY.lock().unwrap_or_else(|broken| broken.into_inner());
    let highlighter = ready.get_or_insert_default().entry(language.to_owned()).or_insert_with(|| SyntaxHighlighter::new(language));
    highlighter.update(None, &Rope::from_str(text), None);
    highlighter.styles(&(0..text.len()), theme.as_ref())
}
