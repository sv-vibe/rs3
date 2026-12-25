//! What an opened step shows. Ports `itemDetail.ts` and the web's `V2ItemInspector.tsx`.
use super::{
    activity::{self, pattern},
    entry::{Entry, is_active, workspace_path},
};
use rs3_wire::generated::{OrchestrationV2FileSearchResult as Found, OrchestrationV2PlanStepStatus as StepStatus, OrchestrationV2TurnItem as TurnItem, OrchestrationV2TurnItemStatus as ItemStatus};
use serde::de::IgnoredAny;
use serde_json::{Map, Value};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Block {
    /// A shell command, with its exit code when that says it failed.
    Command { text: String, exit: Option<i64> },
    /// Markdown.
    Prose(String),
    Code { text: String, language: Option<&'static str>, failed: bool },
    /// An input of a tool call.
    Input { name: String, text: String, language: Option<&'static str> },
    /// Part of a file. `start` is set when it is not the whole file.
    File { path: String, start: Option<usize>, text: String, note: Option<String> },
    Diff(String),
    Counts { added: i64, removed: i64 },
    Results(Vec<WebResult>),
    /// Steps of a plan: true for done, none for the one in progress.
    Tasks(Vec<(Option<bool>, String)>),
    /// Something about the output, in the app's own words.
    Note(&'static str),
    /// Images the tool returned, by their place in the output.
    Images(usize),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct WebResult {
    pub title: String,
    pub url: Option<String>,
    pub snippet: Option<String>,
}

const MAX_BLOCK_DEPTH: usize = 4;
const MAX_FILE_LINES: usize = 2_000;
const MAX_IMAGES: usize = 20;

fn is_cut(value: &Value) -> bool {
    value.get("truncated") == Some(&Value::Bool(true)) && value.get("summary").is_some_and(Value::is_string)
}

/// Whether the server left out part of the step's body.
pub fn needs_fetch(item: &TurnItem) -> bool {
    match item {
        TurnItem::Reasoning(item) => item.text_omitted == Some(true),
        TurnItem::Subagent(item) => item.prompt_omitted == Some(true) || item.result_omitted == Some(true),
        TurnItem::CommandExecution(item) => item.output_omitted == Some(true),
        TurnItem::DynamicTool(item) => item.output_omitted == Some(true) || is_cut(&item.input),
        TurnItem::Notification(item) => item.detail_truncated == Some(true),
        _ => false,
    }
}

/// Whether opening the step shows more than its row.
pub fn has_detail(item: &TurnItem) -> bool {
    match item {
        TurnItem::CommandExecution(item) => !item.input.trim().is_empty() || item.output_omitted == Some(true) || item.output.as_deref().is_some_and(|output| !output.trim().is_empty()),
        TurnItem::Reasoning(item) => !item.text.trim().is_empty() || item.text_omitted == Some(true),
        TurnItem::FileChange(_) => true,
        TurnItem::DynamicTool(tool) => tool.output_omitted == Some(true) || !inputs(&tool.input).is_empty() || output(item).is_some(),
        TurnItem::Notification(notice) => needs_fetch(item) || notice.detail.as_deref().is_some_and(|detail| !detail.trim().is_empty()),
        TurnItem::Subagent(_) => false,
        _ => !blocks(item, None).is_empty(),
    }
}

/// The text of the content blocks a tool returned, or None when it is some other value.
fn block_text(value: &Value, depth: usize) -> Option<String> {
    if depth > MAX_BLOCK_DEPTH {
        return None;
    }
    let object = match value {
        Value::String(text) => return Some(text.clone()),
        Value::Array(blocks) => {
            let parts: Option<Vec<String>> = blocks.iter().map(|block| block_text(block, depth + 1)).collect();
            return parts.map(|parts| parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n"));
        }
        Value::Object(object) => object,
        _ => return None,
    };
    let text = |key: &str| object.get(key).and_then(Value::as_str);
    match text("type") {
        Some("text") if text("text").is_some() => return text("text").map(str::to_owned),
        Some("content") if object.get("content").is_some_and(Value::is_object) => return block_text(&object["content"], depth + 1),
        Some("image") => return Some(if image(value) { String::new() } else { "[image]".into() }),
        Some("resource_link") if text("uri").is_some() => return text("uri").map(str::to_owned),
        Some("resource") => {
            let resource = object.get("resource")?;
            return resource.get("text").or(resource.get("uri"))?.as_str().map(str::to_owned);
        }
        _ => {}
    }
    let keys: Vec<&str> = object.keys().map(String::as_str).filter(|key| !matches!(*key, "isError" | "is_error" | "_meta")).collect();
    match keys[..] {
        ["content"] => block_text(&object["content"], depth + 1),
        ["content", "structuredContent"] | ["structuredContent", "content"] => {
            let text = block_text(&object["content"], depth + 1);
            let has_images = image_count(&object["content"]) > 0;
            match pretty(&object["structuredContent"]) {
                Some(structured) if has_images || text.as_deref().is_none_or(|text| text.trim().is_empty()) => Some(structured),
                _ => text,
            }
        }
        _ => None,
    }
}

/// An image the server can serve on its own.
fn image(block: &Value) -> bool {
    let is_image = block.get("type").and_then(Value::as_str) == Some("image");
    is_image && (block.get("mimeType").is_some() || block.get("source").is_some()) && block.get("uri").is_none()
}

fn image_count(output: &Value) -> usize {
    let blocks = match output {
        Value::Array(blocks) => blocks.as_slice(),
        Value::Object(object) => match object.get("content") {
            Some(Value::Array(blocks)) => blocks.as_slice(),
            _ => std::slice::from_ref(output),
        },
        _ => return 0,
    };
    blocks.iter().filter(|block| image(block) || block.get("content").is_some_and(image)).count().min(MAX_IMAGES)
}

fn pretty(value: &Value) -> Option<String> {
    let is_empty = match value {
        Value::Null => true,
        Value::String(text) => text.trim().is_empty(),
        Value::Array(entries) => entries.is_empty(),
        Value::Object(entries) => entries.is_empty(),
        _ => false,
    };
    if is_empty { None } else { serde_json::to_string_pretty(value).ok() }
}

fn is_json(text: &str) -> bool {
    serde_json::from_str::<IgnoredAny>(text).is_ok()
}

/// Lays JSON out over lines. Works on the text, so no number or repeated key changes.
fn laid_out(json: &str) -> String {
    let (mut result, mut depth, mut is_text, mut is_escaped) = (String::with_capacity(json.len() * 2), 0usize, false, false);
    let mut chars = json.chars().filter(|c| !c.is_control()).peekable();
    let line = |result: &mut String, depth: usize| {
        result.push('\n');
        result.extend(std::iter::repeat_n("  ", depth));
    };
    while let Some(c) = chars.next() {
        if is_text {
            result.push(c);
            is_text = is_escaped || c != '"';
            is_escaped = c == '\\' && !is_escaped;
            continue;
        }
        match c {
            ' ' => {}
            '{' | '[' => {
                result.push(c);
                while chars.next_if_eq(&' ').is_some() {}
                if let Some(end) = chars.next_if(|next| matches!(next, '}' | ']')) {
                    result.push(end);
                } else {
                    depth += 1;
                    line(&mut result, depth);
                }
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                line(&mut result, depth);
                result.push(c);
            }
            ',' => {
                result.push(c);
                line(&mut result, depth);
            }
            ':' => result.push_str(": "),
            _ => {
                is_text = c == '"';
                result.push(c);
            }
        }
    }
    result
}

/// JSON text laid out, also when it is one document per line; other text as it is.
fn readable(text: &str) -> String {
    let trimmed = text.trim();
    if !trimmed.starts_with(['{', '[']) {
        return text.to_owned();
    }
    if is_json(trimmed) {
        return laid_out(trimmed);
    }
    let documents: Vec<&str> = trimmed.lines().filter(|line| !line.trim().is_empty()).collect();
    if documents.iter().all(|line| is_json(line)) { documents.iter().map(|line| laid_out(line)).collect::<Vec<_>>().join("\n\n") } else { text.to_owned() }
}

fn language_of(text: &str) -> Option<&'static str> {
    let text = text.trim();
    (text.starts_with(['{', '[']) && (is_json(text) || text.split("\n\n").all(is_json))).then_some("json")
}

fn value_text(value: &Value) -> Option<String> {
    match block_text(value, 0) {
        Some(text) => (!text.trim().is_empty()).then(|| readable(&text)),
        None => pretty(value),
    }
}

/// Everything a finished step returned, as text to show or copy.
pub fn output(item: &TurnItem) -> Option<String> {
    let kept = |text: &str| (!text.trim().is_empty()).then(|| text.to_owned());
    match item {
        TurnItem::Notification(item) => item.detail.as_deref().map(str::trim).and_then(kept),
        TurnItem::CommandExecution(item) => item.output.as_deref().and_then(kept),
        TurnItem::DynamicTool(item) if item.output_omitted == Some(true) => None,
        TurnItem::DynamicTool(item) => {
            let output = item.output.as_ref()?;
            match output.get("result").filter(|_| output.get("rs3McpApp").is_some()) {
                Some(result) => value_text(result.get("structuredContent").filter(|value| pretty(value).is_some()).or(result.get("content")).unwrap_or(result)),
                None => value_text(output),
            }
        }
        TurnItem::FileSearch(item) => search_failure(item.status == ItemStatus::Failed, item.results.as_deref()).or_else(|| kept(&search_text(item.results.as_deref()?))),
        TurnItem::WebSearch(_) => {
            let results = web_results(item).into_iter().map(|result| [Some(result.title), result.url, result.snippet].into_iter().flatten().collect::<Vec<_>>().join("\n"));
            kept(&results.collect::<Vec<_>>().join("\n\n"))
        }
        _ => None,
    }
}

fn web_results(item: &TurnItem) -> Vec<WebResult> {
    let TurnItem::WebSearch(item) = item else { return vec![] };
    let clean = |text: &Option<String>| text.as_deref().map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned);
    let result = |found: &rs3_wire::generated::OrchestrationV2TurnItemWebSearchResult| {
        let (title, url) = (clean(&found.title), clean(&found.url));
        WebResult { url: url.clone().filter(|url| title.as_ref() != Some(url)), title: title.or(url).unwrap_or_else(|| "Search result".into()), snippet: clean(&found.snippet) }
    };
    item.results.iter().flatten().map(result).collect()
}

/// Results under one heading per file, the way `rg --heading` prints them.
fn search_text(results: &[Found]) -> String {
    let mut groups: Vec<(&str, Vec<String>)> = Vec::new();
    for found in results {
        let preview = found.preview.as_deref().unwrap_or("").trim_end();
        let line = match (found.line, found.column) {
            (Some(line), Some(column)) => Some(format!("{line}:{column}: {preview}").trim_end().to_owned()),
            (Some(line), None) => Some(format!("{line}: {preview}").trim_end().to_owned()),
            _ => (!preview.trim().is_empty()).then(|| preview.to_owned()),
        };
        match groups.iter_mut().find(|(file, _)| *file == found.file_name) {
            Some((_, lines)) => lines.extend(line),
            None => groups.push((&found.file_name, line.into_iter().collect())),
        }
    }
    let is_list = groups.iter().all(|(_, lines)| lines.is_empty());
    let text = groups.into_iter().map(|(file, lines)| std::iter::once(file.to_owned()).chain(lines).collect::<Vec<_>>().join("\n"));
    text.collect::<Vec<_>>().join(if is_list { "\n" } else { "\n\n" })
}

/// A failed search is recorded as a single result without a line.
fn search_failure(failed: bool, results: Option<&[Found]>) -> Option<String> {
    let [found] = results.filter(|_| failed)? else { return None };
    let preview = found.preview.as_deref()?.trim();
    if found.line.is_some() || preview.is_empty() {
        return None;
    }
    let error: Option<Map<String, Value>> = serde_json::from_str(preview).ok();
    let message = error.as_ref().filter(|error| error.len() == 1).and_then(|error| error.get("message")?.as_str()).map(str::trim);
    Some(message.filter(|message| !message.is_empty()).unwrap_or(preview).to_owned())
}

/// The named inputs of a tool call, or its whole input under an empty name.
fn inputs(input: &Value) -> Vec<Block> {
    let Some(object) = input.as_object().filter(|_| !is_cut(input)) else {
        return value_text(input).map(|text| Block::Input { name: String::new(), language: language_of(&text), text }).into_iter().collect();
    };
    let block = |(name, value): (&String, &Value)| {
        let text = match value {
            Value::String(text) if !text.is_empty() => text.clone(),
            value => value.to_string(),
        };
        let language = match name.as_str() {
            "html" => Some("html"),
            _ if !value.is_string() => Some("json"),
            _ => language_of(&text),
        };
        Block::Input { name: name.clone(), text, language }
    };
    object.iter().map(block).collect()
}

pattern!(WHOLE, r"(?s)\r?\n\r?\n\(End of file - total (\d+) lines\)(?:\r?\n\r?\n<system-reminder>.*</system-reminder>)?\r?\n?$");
pattern!(PARTIAL, r"(?s)\r?\n\r?\n(\((?:Output capped at [^)\r\n]+\. )?Showing lines (\d+)-\d+(?: of \d+)?\. Use offset=\d+ to continue\.\))(?:\r?\n\r?\n<system-reminder>.*</system-reminder>)?\r?\n?$");
pattern!(WRAPPED, r"(?s)^<path>([^\r\n]+)</path>\r?\n(?:<type>[^\r\n]*</type>\r?\n)?<content>\r?\n(.*?)(?:\r?\n)?</content>\s*$");
pattern!(NUMBERED, r"^ *(\d+)(?:: ?| *\t)(.*)$");

/// The lines of a file a read returned, without their numbers.
fn file_read(item: &TurnItem) -> Option<Block> {
    let TurnItem::DynamicTool(tool) = item else { return None };
    if tool.status != ItemStatus::Completed || tool.output_omitted == Some(true) || activity::classify(tool.tool_name.as_deref()) != activity::Activity::Read {
        return None;
    }
    let raw = block_text(tool.output.as_ref()?, 0)?;
    let paths = activity::file_paths(&tool.input);
    let (path, body) = match (WRAPPED.captures(&raw), &paths[..]) {
        (Some(found), _) => (paths.first().cloned().unwrap_or_else(|| found[1].to_owned()), found.get(2)?.as_str().to_owned()),
        (None, [path]) => (path.clone(), raw.clone()),
        _ => return None,
    };
    let (whole, partial) = (WHOLE.captures(&body), PARTIAL.captures(&body));
    let end = whole.as_ref().or(partial.as_ref()).and_then(|found| found.get(0)).map_or(body.len(), |found| found.start());
    let text: Vec<&str> = body[..end].lines().collect();
    if text.len() > MAX_FILE_LINES || text.is_empty() {
        return None;
    }
    let numbered: Option<Vec<(usize, &str)>> = text.iter().map(|line| NUMBERED.captures(line).and_then(|found| Some((found[1].parse().ok()?, found.get(2)?.as_str())))).collect();
    let numbered = numbered.filter(|lines| lines.windows(2).all(|pair| pair[1].0 == pair[0].0 + 1));
    let input = |key: &str| tool.input.get(key).and_then(Value::as_u64);
    let first = numbered.as_ref().map_or(input("offset").unwrap_or(1) as usize, |lines| lines[0].0);
    let total: Option<usize> = whole.as_ref().and_then(|found| found[1].parse().ok());
    let is_part = first > 1 || partial.is_some() || total.map_or(input("limit").is_some(), |total| text.len() < total);
    Some(Block::File {
        path,
        start: is_part.then_some(first),
        text: numbered.map_or(text.join("\n"), |lines| lines.into_iter().map(|(_, line)| line).collect::<Vec<_>>().join("\n")),
        note: partial.map(|found| found[1].to_owned()),
    })
}

/// What an opened step shows, for the item as loaded.
pub fn blocks(item: &TurnItem, root: Option<&str>) -> Vec<Block> {
    let mut blocks = Vec::new();
    let plain = |text: &str| Block::Code { text: text.to_owned(), language: None, failed: false };
    let returned = |blocks: &mut Vec<Block>, missing: &'static str| match output(item) {
        Some(text) => blocks.push(Block::Code { language: language_of(&text), text, failed: false }),
        None if needs_fetch(item) => {}
        None if !missing.is_empty() => blocks.push(Block::Note(missing)),
        None => {}
    };
    match item {
        TurnItem::Reasoning(item) if !item.text.trim().is_empty() => blocks.push(Block::Prose(item.text.clone())),
        TurnItem::CommandExecution(command) => {
            blocks.push(Block::Command { text: command.input.trim().to_owned(), exit: command.exit_code.filter(|code| *code != 0) });
            returned(&mut blocks, if is_active(Some(&command.status)) { "" } else { "No output." });
        }
        TurnItem::FileChange(change) => {
            let changes = change.changes.as_deref().unwrap_or_default();
            let lines = changes.iter().map(|change| match &change.old_path {
                Some(old) => format!("{} {} → {}", change.operation.as_str(), workspace_path(old, root), workspace_path(&change.path, root)),
                None => format!("{} {}", change.operation.as_str(), workspace_path(&change.path, root)),
            });
            let lines: Vec<String> = lines.collect();
            if lines.len() > 1 || changes.iter().any(|change| change.old_path.is_some()) {
                blocks.push(plain(&lines.join("\n")));
            } else {
                blocks.push(plain(changes.first().map_or(&change.file_name, |change| &change.path)));
            }
            if change.additions.is_some() || change.deletions.is_some() {
                blocks.push(Block::Counts { added: change.additions.unwrap_or(0), removed: change.deletions.unwrap_or(0) });
            }
            match change.diff_str.as_deref().filter(|diff| !diff.trim().is_empty()) {
                Some(text) if change.status == ItemStatus::Failed => blocks.push(Block::Code { text: text.into(), language: None, failed: true }),
                Some(diff) => blocks.push(Block::Diff(diff.to_owned())),
                None => {}
            }
        }
        TurnItem::FileSearch(search) => {
            blocks.extend(search.pattern.as_deref().filter(|pattern| !pattern.trim().is_empty()).map(plain));
            match search_failure(search.status == ItemStatus::Failed, search.results.as_deref()) {
                Some(text) => blocks.push(Block::Code { text, language: None, failed: true }),
                None => returned(&mut blocks, ""),
            }
        }
        TurnItem::WebSearch(search) => {
            blocks.extend(search.patterns.as_deref().filter(|patterns| !patterns.is_empty()).map(|patterns| plain(&patterns.join("\n"))));
            let results = web_results(item);
            if !results.is_empty() {
                blocks.push(Block::Results(results));
            }
        }
        TurnItem::DynamicTool(tool) => {
            let images = tool.output.as_ref().filter(|_| tool.output_omitted != Some(true) && activity::image_path(tool.viewed_image_path.as_deref()).is_none()).map_or(0, image_count);
            if let Some(file) = file_read(item).filter(|_| images == 0) {
                return vec![file];
            }
            if images > 0 {
                blocks.push(Block::Images(images));
            }
            blocks.extend(inputs(&tool.input));
            let is_over = !is_active(Some(&tool.status)) && images == 0 && tool.output_omitted != Some(true);
            returned(&mut blocks, if is_over { "No output." } else { "" });
        }
        TurnItem::ApprovalRequest(item) => blocks.extend(item.prompt.as_deref().filter(|prompt| !prompt.trim().is_empty()).map(plain)),
        TurnItem::UserInputRequest(item) => {
            let questions = item.questions.iter().map(|question| std::iter::once(question.question.clone()).chain(question.options.iter().map(|option| format!("- {}", option.label))).collect::<Vec<_>>().join("\n\n"));
            let text = questions.collect::<Vec<_>>().join("\n\n");
            blocks.extend((!text.is_empty()).then_some(Block::Prose(text)));
        }
        TurnItem::Notification(notice) => match output(item) {
            Some(text) => blocks.push(Block::Code { language: language_of(&text), text, failed: false }),
            None => blocks.push(plain(&notice.summary)),
        },
        TurnItem::SystemNotice(item) => blocks.push(plain(&item.message)),
        TurnItem::Error(item) => blocks.push(Block::Code { text: item.failure.message.clone(), language: None, failed: false }),
        TurnItem::TodoList(item) => {
            let state = |status: &StepStatus| match status {
                StepStatus::Completed => Some(true),
                StepStatus::Running => None,
                _ => Some(false),
            };
            blocks.push(Block::Tasks(item.steps.iter().map(|step| (state(&step.status), step.text.clone())).collect()));
        }
        _ => {}
    }
    blocks
}

impl Entry {
    /// An image the step opened, and its size when the server knows it.
    pub fn viewed_image(&self) -> Option<(&str, Option<(u32, u32)>)> {
        let TurnItem::DynamicTool(tool) = &*self.item else { return None };
        if self.status == Some(super::Status::Failed) {
            return None;
        }
        let read = || self.detail.as_deref().filter(|_| self.action() == super::entry::Action::Read);
        let path = self.image_path().or_else(|| activity::image_path(read()))?;
        let size = tool.viewed_image_dimensions.as_ref().map(|size| (size.width as u32, size.height as u32));
        Some((path, size))
    }

    /// The subagent task a call to delegate work started.
    pub fn delegated_task(&self) -> Option<String> {
        let TurnItem::DynamicTool(tool) = &*self.item else { return None };
        let is_delegation = super::tools::definition(tool.tool_name.as_deref(), Some(&tool.input)).is_some_and(|definition| definition.action == "delegate");
        is_delegation.then(|| activity::returned(tool.output.as_ref()))??.get("taskId")?.as_str().map(str::to_owned)
    }

    /// Whether a group shows the step. `live` counts one that still runs.
    pub fn is_visible(&self, live: bool) -> bool {
        use super::Status::*;
        if let TurnItem::Reasoning(item) = &*self.item {
            return !item.text.trim().is_empty() || item.text_omitted == Some(true);
        }
        (live && self.status == Some(Running)) || self.status == Some(Stopped) || !self.is_tool() || self.has_failed() || self.has_succeeded()
    }

    pub fn has_succeeded(&self) -> bool {
        use super::Status::*;
        self.is_tool() && !self.has_failed() && !matches!(self.status, Some(Failed | Declined | Running | Stopped | Idle))
    }
}
