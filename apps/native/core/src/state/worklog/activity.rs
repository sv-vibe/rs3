//! What a tool call did, read from its name, input and output. Ports of `toolActivity.ts`,
//! `toolOutput.ts` and the parts of `mediaPreview.ts` the work log uses.
use rs3_wire::generated::OrchestrationV2TurnItemFileChange as FileChange;
use serde_json::Value;

macro_rules! pattern {
    ($name:ident, $source:expr) => {
        static $name: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new($source).expect("a valid pattern"));
    };
}
pub(super) use pattern;

pub fn text_of(value: Option<&Value>) -> Option<&str> {
    value?.as_str()
}

fn trimmed(value: Option<&Value>) -> Option<&str> {
    text_of(value).map(str::trim).filter(|text| !text.is_empty())
}

pattern!(COMPLETED, r"(?i)\s+(?:complete|completed)\s*$");

pub fn compact_label(value: &str) -> &str {
    COMPLETED.find(value).map_or(value, |found| &value[..found.start()]).trim()
}

#[derive(Default)]
pub struct Envelope {
    /// The object inside the text blocks and JSON a tool's result came wrapped in.
    pub data: Option<Value>,
    pub failed: bool,
}

const TERMINAL_OUTPUT: &str = "\nCommand output:\n";
const MAX_BYTES: usize = 128 * 1024;

pub fn read_result(value: &Value) -> Envelope {
    read_at(value, 0)
}

fn read_at(value: &Value, depth: usize) -> Envelope {
    match value {
        _ if depth > 4 => Envelope::default(),
        Value::String(text) if text.len() <= MAX_BYTES && text.trim_start().starts_with(['{', '[', '"']) => serde_json::from_str(text).map_or_else(|_| Envelope::default(), |value| read_at(&value, depth + 1)),
        Value::Array(blocks) => blocks.iter().fold(Envelope::default(), |mut found, block| {
            let text = block.get("text").or_else(|| block.get("content")?.get("text"));
            let inner = text.map(|text| read_at(text.get("text").unwrap_or(text), depth + 1)).unwrap_or_default();
            found.data = found.data.or(inner.data);
            found.failed |= inner.failed;
            found
        }),
        Value::Object(record) => {
            let is_true = |key: &str| record.get(key) == Some(&Value::Bool(true));
            let tag = text_of(record.get("_tag")).is_some_and(|tag| tag.ends_with("Error") || tag.ends_with("Failure"));
            let failed = is_true("isError") || is_true("is_error") || tag || record.get("error").is_some_and(|error| !error.is_null());
            let content = record.get("structuredContent").filter(|value| !value.is_null()).or_else(|| record.get("content")).filter(|value| !value.is_null()).cloned();
            let terminal = || text_of(record.get("output"))?.split_once(TERMINAL_OUTPUT).map(|(_, rest)| Value::from(rest));
            match content.or_else(terminal) {
                Some(content) => {
                    let inner = read_at(&content, depth + 1);
                    Envelope { data: inner.data, failed: failed || inner.failed }
                }
                None => Envelope { data: Some(value.clone()), failed },
            }
        }
        _ => Envelope::default(),
    }
}

/// What a finished rs3 tool returned, unless it failed.
pub fn returned(output: Option<&Value>) -> Option<Value> {
    let result = read_result(output?);
    result.data.filter(|_| !result.failed)
}

const PATH_KEYS: [&str; 8] = ["path", "filePath", "file_path", "relativePath", "filename", "fileName", "newPath", "oldPath"];
const NESTED_KEYS: [&str; 7] = ["locations", "item", "input", "result", "rawInput", "data", "changes"];
const MAX_PATHS: usize = 8;

fn collect(value: &Value, paths: &mut Vec<String>, depth: usize) {
    if depth > 4 || paths.len() >= MAX_PATHS {
        return;
    }
    match value {
        Value::Array(entries) => entries.iter().for_each(|entry| collect(entry, paths, depth + 1)),
        Value::Object(record) => {
            for path in PATH_KEYS.iter().filter_map(|key| text_of(record.get(*key))) {
                if paths.len() < MAX_PATHS && !path.trim().is_empty() && !paths.iter().any(|known| known == path) {
                    paths.push(path.to_owned());
                }
            }
            NESTED_KEYS.iter().filter_map(|key| record.get(*key)).for_each(|nested| collect(nested, paths, depth + 1));
        }
        _ => {}
    }
}

/// The files a tool call names, from its input.
pub fn file_paths(input: &Value) -> Vec<String> {
    let mut paths = Vec::new();
    collect(input, &mut paths, 1);
    paths
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Activity {
    Command,
    Read,
    Search,
    Other,
}

/// What a tool other than the built-in kinds does, going by its name.
pub fn classify(tool: Option<&str>) -> Activity {
    let Some(tool) = tool.map(str::trim).filter(|tool| !tool.is_empty() && !tool.contains("__") && !tool.contains(['.', '/'])) else { return Activity::Other };
    let name: String = tool.chars().filter(|c| !matches!(c, '_' | '-') && !c.is_whitespace()).collect::<String>().to_lowercase();
    match name.as_str() {
        "find" | "grep" | "glob" | "rg" | "ls" => Activity::Search,
        "terminal" | "bash" | "shell" => Activity::Command,
        "read" | "readfile" => Activity::Read,
        _ => Activity::Other,
    }
}

/// "Searched x in y", from whichever of the usual input fields are set.
pub fn search_label(data: &Value) -> Option<String> {
    let has_keys = |value: &&Value| value.as_object().is_some_and(|record| !record.is_empty());
    let input = [data.get("rawInput"), data.get("input"), data.get("item").and_then(|item| item.get("input"))].into_iter().flatten().find(has_keys).unwrap_or(data);
    let first = |keys: &[&str]| keys.iter().find_map(|key| trimmed(input.get(*key))).map(str::to_owned);
    let query = first(&["pattern", "query", "searchTerm", "regex", "grep", "needle"]);
    let glob = first(&["glob", "globPattern", "glob_pattern", "include", "filePattern", "file_pattern"]);
    let target = first(&["path", "target_directory", "targetDirectory", "directory", "cwd", "root"]).and_then(|target| target.split(['/', '\\']).rfind(|part| !part.is_empty() && *part != ".").map(str::to_owned));
    match (query, glob, target) {
        (Some(query), glob, target) if target.is_some() || glob.is_some() => Some(format!("Searched {query} in {}", target.or(glob)?)),
        (_, Some(glob), Some(target)) => Some(format!("Searched files {glob} in {target}")),
        (_, Some(glob), None) => Some(format!("Searched files {glob}")),
        (Some(query), None, None) => Some(format!("Searched {query}")),
        (None, None, Some(target)) => Some(format!("Searched in {target}")),
        _ => None,
    }
}

pub fn read_label(path: &str, more: usize) -> String {
    let path = path.trim();
    let suffix = if more > 0 { format!(" +{more} more") } else { String::new() };
    if path.is_empty() { format!("Read file{suffix}") } else { format!("Read {path}{suffix}") }
}

pub fn is_script_tool(tool: Option<&str>) -> bool {
    matches!(tool, Some("js" | "cua_repl.js" | "node_repl.js"))
}

pattern!(DESKTOP_CODE, r#"\bsky\s*\.|["']@oai/sky["']"#);

pub fn drives_desktop(tool: Option<&str>, input: &Value) -> bool {
    tool == Some("cua_repl.js") || is_script_tool(tool) && text_of(input.get("code")).is_some_and(|code| DESKTOP_CODE.is_match(code))
}

/// The name and arguments of a skill call.
pub fn skill<'a>(tool: Option<&str>, input: &'a Value) -> Option<(&'a str, Option<&'a str>)> {
    if tool != Some("Skill") {
        return None;
    }
    Some((trimmed(input.get("skill"))?, trimmed(input.get("args"))))
}

pub fn dynamic_title(tool: Option<&str>, input: &Value, title: Option<&str>) -> Option<String> {
    if is_script_tool(tool) {
        let is_name = |title: &&str| !title.eq_ignore_ascii_case("js") && !tool.is_some_and(|tool| title.eq_ignore_ascii_case(tool));
        let shown = trimmed(input.get("title")).or_else(|| title.map(str::trim).filter(|title| !title.is_empty()).filter(is_name));
        return Some(shown.unwrap_or(if drives_desktop(tool, input) { "Computer use" } else { "Run JavaScript" }).to_owned());
    }
    skill(tool, input).map(|(name, _)| format!("Skill: {name}"))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FileAction {
    Create,
    Edit,
}

pub fn file_action(item: &FileChange) -> Option<FileAction> {
    let operation = match item.changes.as_deref() {
        None | Some([]) => item.operation.as_ref()?.as_str(),
        Some([change]) => match change.operation.as_str() {
            "add" | "added" | "create" => "create",
            "modify" | "modified" | "update" | "edit" if change.old_path.as_ref().is_none_or(|old| old.is_empty() || *old == change.path) => "edit",
            _ => return None,
        },
        Some(_) => return None,
    };
    match operation {
        "create" => Some(FileAction::Create),
        "edit" => Some(FileAction::Edit),
        _ => None,
    }
}

pattern!(FAILURE_HINT, r"(?i)enoent|no such|no files found|not found|commandnotfound|not recognized|cannot (?:find path|be found)|exit");
pattern!(FAILURE, r"(?i)file not found|no files found|enoent|no such file|commandnotfoundexception|command not found|is not recognized as the name of a cmdlet|a parameter cannot be found that matches parameter name|exit(?:ed)? with exit code\s+[1-9]\d*|exit code\s*[:\s]\s*[1-9]\d*\b");
pattern!(EXITED, r"(?im)^[ \t]*(?:(?:command|process)[ \t]+)?exit(?:ed)? with code[ \t]+[1-9]\d*\.?[ \t]*\r?$");

/// Some providers report success even when the output describes a failure.
pub fn indicates_failure(text: &str) -> bool {
    let has = |needle: &str| text.to_lowercase().contains(needle);
    FAILURE_HINT.is_match(text)
        && (FAILURE.is_match(text) || EXITED.is_match(text) || has("cannot find path") && has("because it does not exist") || has("is not recognized") && has("the term '"))
}

const IMAGE_ENDINGS: [&str; 15] = [".apng", ".avif", ".bmp", ".gif", ".ico", ".heic", ".heif", ".jfif", ".jpeg", ".jpg", ".png", ".svg", ".tif", ".tiff", ".webp"];
pattern!(REMOTE, r"(?i)^[a-z][a-z\d+.-]+://");

/// The trimmed path of an image a tool opened, when a client can load it.
pub fn image_path(path: Option<&str>) -> Option<&str> {
    let path = path?.trim();
    let is_remote = REMOTE.is_match(path) && !path.to_lowercase().starts_with("file:");
    (path.len() <= 4096 && !path.contains(['\r', '\n']) && !is_remote && IMAGE_ENDINGS.iter().any(|ending| path.to_lowercase().ends_with(ending))).then_some(path)
}

/// The text a tool showed the user as the agent's own words.
pub fn sent_message(tool: Option<&str>, output: Option<&Value>) -> Option<String> {
    is_tool(tool, "send_to_user").then(|| returned(output))??.get("sentMessage")?.as_str().filter(|text| !text.trim().is_empty()).map(str::to_owned)
}

/// The title of an HTML page a tool rendered into the conversation.
pub fn html_render(tool: Option<&str>, output: Option<&Value>) -> Option<String> {
    let render = is_tool(tool, "html_render").then(|| returned(output))??.get("htmlRender")?.clone();
    text_of(render.get("attachmentId"))?;
    render.get("height")?.as_f64()?;
    let title = text_of(render.get("title"))?.trim();
    Some(if title.is_empty() { "HTML".into() } else { title.to_owned() })
}

/// Code mode reports a script's calls of rs3 tools as one call with the script's result.
fn is_tool(tool: Option<&str>, id: &str) -> bool {
    tool == Some("execute") || super::tools::tool_id(tool) == Some(id)
}
