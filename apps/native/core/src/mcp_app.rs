//! The host's side of an MCP app, without a window or a server. Follows `mcpApps/host.ts`; `web_tests`
//! compares the two. Whatever an app sends is hostile, so only what is read here gets through.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Map, Value, json};

const PROTOCOL: &str = "2026-01-26";
const MESSAGE_BYTES: usize = 256 * 1024;
const PENDING: usize = 16;
const NAME_UNITS: usize = 200;

/// What an app asks for. The answer goes to [`Host::answer`] with the id that came with it.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    CallTool { name: String, arguments: Value },
    ReadResource { uri: String },
    OpenLink { url: String },
    SendMessage { text: String },
    /// Holds `content`, `structuredContent` or both.
    UpdateModelContext(Value),
    Download(Vec<File>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Contents {
    Bytes(Vec<u8>),
    /// A resource of the app's server.
    Link(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct File {
    pub name: String,
    pub contents: Contents,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// Goes to the app.
    Post(Value),
    Ask(u64, Request),
    SizeChanged { width: Option<f64>, height: Option<f64> },
    /// The app wants to be closed.
    Close,
    /// The app is done and may be closed.
    Closed,
}

/// Why a request came to nothing. A refusal by the user is told apart where the app can tell it.
#[derive(Clone, Debug, PartialEq)]
pub struct Refusal(pub String);

#[derive(Debug, PartialEq)]
enum Kind {
    CallTool,
    Resource,
    Download,
    Empty,
}

pub struct Host {
    /// The app's `csp` and `permissions`, shown back to it.
    app: Value,
    version: String,
    context: Value,
    is_ready: bool,
    call: Option<(Value, Option<Value>)>,
    is_call_sent: bool,
    /// Requests on their way: our number, the app's id and what the answer is shaped like.
    pending: Vec<(u64, Value, Kind)>,
    sent_context: Option<Value>,
    asked: u64,
    closing: Option<String>,
}

impl Host {
    pub fn new(app: Value, version: &str, context: Value) -> Self {
        Self { app, version: version.into(), context, is_ready: false, call: None, is_call_sent: false, pending: vec![], sent_context: None, asked: 0, closing: None }
    }

    /// Reads one message, as the JSON text it came in.
    pub fn receive(&mut self, text: &str) -> Vec<Step> {
        let Ok(Value::Object(message)) = serde_json::from_str::<Value>(text) else { return vec![] };
        if message.get("jsonrpc") != Some(&json!("2.0")) {
            return vec![];
        }
        let id = message.get("id").filter(|id| id.is_string() || id.is_number()).cloned();
        let method = message.get("method").and_then(Value::as_str);
        if text.len() > MESSAGE_BYTES {
            return match (id, method) {
                (Some(id), Some(_)) => vec![fail(&id, -32600, "Message too large.")],
                _ => vec![],
            };
        }
        let empty = Map::new();
        let params = message.get("params").and_then(Value::as_object).unwrap_or(&empty);
        match (id, method) {
            (Some(id), Some(method)) => self.request(id, method, params),
            (None, Some(method)) => self.notice(method, params),
            (Some(id), None) if (message.contains_key("result") || message.contains_key("error")) && self.closing.is_some() && id.as_str() == self.closing.as_deref() => {
                self.closing = None;
                vec![Step::Closed]
            }
            _ => vec![],
        }
    }

    fn request(&mut self, id: Value, method: &str, params: &Map<String, Value>) -> Vec<Step> {
        let text = |key: &str| params.get(key).and_then(Value::as_str);
        match method {
            "ui/initialize" => {
                self.sent_context = Some(self.context.clone());
                let mut sandbox = Map::new();
                for key in ["csp", "permissions"] {
                    if let Some(value) = self.app.get(key) {
                        sandbox.insert(key.into(), value.clone());
                    }
                }
                vec![reply(&id, json!({
                    "protocolVersion": PROTOCOL,
                    "hostInfo": { "name": "rs3-code", "version": self.version },
                    "hostCapabilities": {
                        "openLinks": {}, "serverTools": {}, "serverResources": {}, "logging": {}, "message": { "text": {} },
                        "updateModelContext": { "text": {}, "structuredContent": {} }, "downloadFile": {}, "sandbox": sandbox,
                    },
                    "hostContext": self.context,
                }))]
            }
            "ping" => vec![reply(&id, json!({}))],
            "tools/call" => {
                let arguments = params.get("arguments").filter(|value| !value.is_null()).cloned().unwrap_or(json!({}));
                match text("name").filter(|name| !name.trim().is_empty() && arguments.is_object()) {
                    Some(name) => self.ask(id, Kind::CallTool, Request::CallTool { name: name.into(), arguments }),
                    None => vec![fail(&id, -32602, "tools/call needs a tool name and object arguments.")],
                }
            }
            "resources/read" => match text("uri").filter(|uri| !uri.trim().is_empty()) {
                Some(uri) => self.ask(id, Kind::Resource, Request::ReadResource { uri: uri.into() }),
                None => vec![fail(&id, -32602, "resources/read needs a uri.")],
            },
            "ui/open-link" => match text("url").filter(|url| is_web(url)) {
                Some(url) => self.ask(id, Kind::Empty, Request::OpenLink { url: url.into() }),
                None => vec![fail(&id, -32602, "Only http(s) links can be opened.")],
            },
            "ui/message" => {
                let block = |block: &Value| (block["type"] == "text").then(|| block["text"].as_str().map(str::to_owned)).flatten();
                let texts: Option<Vec<String>> = match params.get("content") {
                    Some(Value::Array(blocks)) => blocks.iter().map(block).collect(),
                    Some(one) => block(one).map(|text| vec![text]),
                    None => None,
                };
                match texts.filter(|texts| text("role") == Some("user") && !texts.is_empty()).map(|texts| texts.join("\n").trim().to_owned()) {
                    None => vec![fail(&id, -32602, "Only text messages from the user role are supported.")],
                    Some(text) if text.is_empty() => vec![fail(&id, -32602, "ui/message needs non-empty text.")],
                    Some(text) => self.ask(id, Kind::Empty, Request::SendMessage { text }),
                }
            }
            // An app in a window of its own has that one place.
            "ui/request-display-mode" => vec![reply(&id, json!({ "mode": self.context["displayMode"] }))],
            "ui/update-model-context" => {
                let (content, structured) = (params.get("content"), params.get("structuredContent"));
                if content.is_some_and(|content| !content.is_array()) || structured.is_some_and(|structured| !structured.is_object()) {
                    return vec![fail(&id, -32602, "Model context needs content blocks or an object of structured content.")];
                }
                let context = [("content", content), ("structuredContent", structured)].into_iter().filter_map(|(key, value)| Some((key.to_owned(), value?.clone())));
                self.ask(id, Kind::Empty, Request::UpdateModelContext(Value::Object(context.collect())))
            }
            "ui/download-file" => match downloads(params.get("contents")) {
                Some(files) => self.ask(id, Kind::Download, Request::Download(files)),
                None => vec![fail(&id, -32602, "ui/download-file needs embedded resources or resource links.")],
            },
            method => vec![fail(&id, -32601, &format!("Method not found: {method}"))],
        }
    }

    fn ask(&mut self, id: Value, kind: Kind, request: Request) -> Vec<Step> {
        if self.pending.len() >= PENDING {
            return vec![fail(&id, -32000, "Too many requests in flight.")];
        }
        self.asked += 1;
        self.pending.push((self.asked, id, kind));
        vec![Step::Ask(self.asked, request)]
    }

    /// The answer to a request, in the server's own form.
    pub fn answer(&mut self, asked: u64, result: Result<Value, Refusal>) -> Vec<Step> {
        let Some(at) = self.pending.iter().position(|(number, ..)| *number == asked) else { return vec![] };
        let (_, id, kind) = self.pending.remove(at);
        vec![match (kind, result) {
            (Kind::CallTool, Ok(result)) => reply(&id, tool_result(&result)),
            (Kind::Resource, Ok(result)) => reply(&id, result),
            (Kind::Empty | Kind::Download, Ok(_)) => reply(&id, json!({})),
            (Kind::Download, Err(_)) => reply(&id, json!({ "isError": true })),
            (_, Err(Refusal(reason))) => fail(&id, -32000, &reason),
        }]
    }

    fn notice(&mut self, method: &str, params: &Map<String, Value>) -> Vec<Step> {
        match method {
            "ui/notifications/initialized" if !self.is_ready => {
                self.is_ready = true;
                let mut steps = self.send_call();
                steps.extend(self.context_changes());
                steps
            }
            "ui/notifications/size-changed" => {
                let side = |key: &str| params.get(key).and_then(Value::as_f64);
                let (width, height) = (side("width"), side("height"));
                if width.is_none() && height.is_none() { vec![] } else { vec![Step::SizeChanged { width, height }] }
            }
            "ui/notifications/request-teardown" => vec![Step::Close],
            _ => vec![],
        }
    }

    fn send_call(&mut self) -> Vec<Step> {
        let Some((arguments, result)) = self.call.as_ref().filter(|_| self.is_ready && !self.is_call_sent) else { return vec![] };
        self.is_call_sent = true;
        let arguments = if arguments.is_object() { arguments.clone() } else { json!({}) };
        let mut steps = vec![notify("ui/notifications/tool-input", json!({ "arguments": arguments }))];
        steps.extend(result.as_ref().map(|result| notify("ui/notifications/tool-result", tool_result(result))));
        steps
    }

    /// The tool call that made the app. A running one has no result yet.
    pub fn set_call(&mut self, arguments: Value, result: Option<Value>) -> Vec<Step> {
        if !self.is_call_sent {
            if self.call.as_ref().is_none_or(|(_, result)| result.is_none()) {
                self.call = Some((arguments, result));
            }
            return self.send_call();
        }
        match (&mut self.call, result) {
            (Some((_, held @ None)), Some(result)) => {
                let step = notify("ui/notifications/tool-result", tool_result(&result));
                *held = Some(result);
                vec![step]
            }
            _ => vec![],
        }
    }

    pub fn set_context(&mut self, context: Value) -> Vec<Step> {
        self.context = context;
        self.context_changes()
    }

    fn context_changes(&mut self) -> Vec<Step> {
        // The app may get no message before it says it is ready.
        let Some(sent) = self.sent_context.as_ref().filter(|_| self.is_ready) else { return vec![] };
        let changes: Map<String, Value> = self.context.as_object().into_iter().flatten().filter(|(key, value)| sent.get(*key) != Some(*value)).map(|(key, value)| (key.clone(), value.clone())).collect();
        self.sent_context = Some(self.context.clone());
        if changes.is_empty() { vec![] } else { vec![notify("ui/notifications/host-context-changed", Value::Object(changes))] }
    }

    /// Asks the app to finish. Its answer is [`Step::Closed`], and the caller waits only so long.
    pub fn close(&mut self) -> Vec<Step> {
        if !self.is_ready || self.closing.is_some() {
            return vec![Step::Closed];
        }
        let id = "rs3-host-0";
        self.closing = Some(id.into());
        vec![Step::Post(json!({ "jsonrpc": "2.0", "id": id, "method": "ui/resource-teardown", "params": {} }))]
    }
}

fn is_web(url: &str) -> bool {
    let start = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    start.starts_with("http://") || start.starts_with("https://")
}

fn notify(method: &str, params: Value) -> Step {
    Step::Post(json!({ "jsonrpc": "2.0", "method": method, "params": params }))
}

fn reply(id: &Value, result: Value) -> Step {
    Step::Post(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn fail(id: &Value, code: i32, message: &str) -> Step {
    Step::Post(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }))
}

fn is_block(block: &Value) -> bool {
    let has = |fields: &[&str]| fields.iter().all(|field| block[*field].is_string());
    match block["type"].as_str() {
        Some("text") => has(&["text"]),
        Some("image" | "audio") => has(&["data", "mimeType"]),
        Some("resource_link") => has(&["uri", "name"]),
        Some("resource") => block["resource"]["uri"].is_string() && (block["resource"]["text"].is_string() || block["resource"]["blob"].is_string()),
        _ => false,
    }
}

/// The MCP Apps SDK rejects a whole message over one field it does not know.
fn tool_result(result: &Value) -> Value {
    let content: Vec<Value> = result["content"].as_array().into_iter().flatten().filter(|block| is_block(block)).cloned().collect();
    let mut clean = json!({ "content": content });
    for key in ["structuredContent", "_meta"] {
        if result[key].is_object() {
            clean[key] = result[key].clone();
        }
    }
    if result["isError"] == true {
        clean["isError"] = true.into();
    }
    clean
}

/// The bytes of what a server or an app gave as a resource.
pub fn resource_bytes(content: &Value) -> Option<Vec<u8>> {
    if let Some(text) = content["text"].as_str() {
        return Some(text.as_bytes().to_vec());
    }
    let blob: String = content["blob"].as_str()?.chars().filter(|c| !matches!(c, '\n' | '\r')).collect();
    STANDARD.decode(blob).ok()
}

fn file_name(uri: Option<&str>, name: Option<&str>) -> String {
    let named = name.filter(|name| !name.trim().is_empty());
    let last = || uri.map(|uri| uri.split(['?', '#']).next().unwrap_or("").split('/').rfind(|part| !part.is_empty()).unwrap_or("download"));
    let (mut safe, mut units) = (String::new(), 0);
    for c in named.or_else(last).unwrap_or("download").chars() {
        let c = if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || (c as u32) < 32 { '-' } else { c };
        units += c.len_utf16();
        if units > NAME_UNITS {
            break;
        }
        safe.push(c);
    }
    if safe.is_empty() { "download".into() } else { safe }
}

fn downloads(contents: Option<&Value>) -> Option<Vec<File>> {
    let contents = contents?.as_array().filter(|contents| !contents.is_empty())?;
    contents.iter().map(|entry| match entry["type"].as_str()? {
        "resource" => {
            let resource = &entry["resource"];
            Some(File { name: file_name(resource["uri"].as_str(), resource["name"].as_str()), contents: Contents::Bytes(resource_bytes(resource)?) })
        }
        "resource_link" => {
            let uri = entry["uri"].as_str()?;
            Some(File { name: file_name(Some(uri), entry["name"].as_str()), contents: Contents::Link(uri.into()) })
        }
        _ => None,
    }).collect()
}

/// The app a tool call shows, if the call is that server's own tool. Follows `mcpAppFromToolItem`.
pub fn reference(tool: Option<&str>, output: &Value) -> Option<Value> {
    let app = &output["rs3McpApp"];
    let name = |key: &str| app[key].as_str().filter(|name| !name.trim().is_empty() && name.encode_utf16().count() <= 256);
    let (id, server, own) = (name("attachmentId")?, name("server")?, name("tool")?);
    let uri = app["resourceUri"].as_str().filter(|uri| uri.starts_with("ui://") && uri.encode_utf16().count() <= 4096)?;
    let part = |name: &str| -> String { name.encode_utf16().map(|unit| char::from_u32(unit.into()).filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')).unwrap_or('_')).collect() };
    let qualifier = if server.starts_with("claude.ai ") { part(server).split('_').filter(|part| !part.is_empty()).collect::<Vec<_>>().join("_") } else { part(server) };
    if tool != Some(&format!("{server}.{own}")) && tool != Some(&format!("mcp__{qualifier}__{}", part(own))) {
        return None;
    }
    let mut known = json!({ "attachmentId": id, "server": server, "tool": own, "resourceUri": uri });
    let mut csp = Map::new();
    for key in ["connectDomains", "resourceDomains", "frameDomains", "baseUriDomains"] {
        let domains: Vec<&str> = app["csp"][key].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|domain| is_domain(domain)).take(32).collect();
        if !domains.is_empty() {
            csp.insert(key.into(), json!(domains));
        }
    }
    if !csp.is_empty() {
        known["csp"] = csp.into();
    }
    let permissions: Map<String, Value> = ["camera", "microphone", "geolocation", "clipboardWrite"].into_iter().filter(|key| app["permissions"][*key].is_object()).map(|key| (key.into(), json!({}))).collect();
    if !permissions.is_empty() {
        known["permissions"] = permissions.into();
    }
    if app["prefersBorder"].is_boolean() {
        known["prefersBorder"] = app["prefersBorder"].clone();
    }
    Some(known)
}

/// An origin with a scheme, whose first label may be `*`.
fn is_domain(domain: &str) -> bool {
    let Some((scheme, host)) = domain.split_once("://") else { return false };
    let (host, port) = host.split_once(':').map_or((host, None), |(host, port)| (host, Some(port)));
    let host = host.strip_prefix("*.").unwrap_or(host);
    domain.len() <= 256
        && ["http", "https", "ws", "wss"].iter().any(|known| scheme.eq_ignore_ascii_case(known))
        && host.split('.').all(|label| !label.is_empty() && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        && port.is_none_or(|port| (1..=5).contains(&port.len()) && port.bytes().all(|byte| byte.is_ascii_digit()))
}

/// The `allow` of the app's frame. Follows `mcpAppAllowAttribute`.
pub fn allowed(permissions: &Value) -> String {
    let names = [("camera", "camera"), ("microphone", "microphone"), ("geolocation", "geolocation"), ("clipboardWrite", "clipboard-write")];
    names.iter().filter(|(key, _)| permissions[*key].is_object()).map(|(_, name)| *name).collect::<Vec<_>>().join("; ")
}

/// Follows `mcpAppFileName`.
pub fn page_name(tool: &str) -> String {
    let mut name = String::new();
    for c in tool.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') {
            name.push(c);
        } else if !name.ends_with('\u{0}') {
            name.push('\u{0}');
        }
    }
    let name: String = name.replace('\u{0}', "-").chars().take(80).collect();
    format!("{}.html", if name.is_empty() { "app" } else { &name })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs what `conformance/mcp-app.mjs` sent to the web app's own host and compares every message back.
    #[test]
    fn answers_like_the_web_app() {
        let made: Value = serde_json::from_str(include_str!("mcp_app.json")).unwrap();
        for case in made["references"].as_array().unwrap() {
            assert_eq!(json!(reference(case[0].as_str(), &json!({ "rs3McpApp": case[1] }))), case[2], "{case}");
        }
        let cases = made["cases"].as_array().unwrap().clone();
        assert!(cases.len() > 100);
        for case in cases {
            let mut host = Host::new(case["app"].clone(), "1.0", case["context"].clone());
            let (mut posted, mut asked, mut waiting) = (vec![], vec![], vec![]);
            for step in case["steps"].as_array().unwrap() {
                let steps = match step[0].as_str().unwrap() {
                    "receive" => host.receive(step[1].as_str().unwrap()),
                    "call" => host.set_call(step[1]["arguments"].clone(), step[1].get("result").cloned()),
                    "context" => host.set_context(step[1].clone()),
                    "answer" if waiting.is_empty() => vec![],
                    "answer" => host.answer(waiting.remove(0), if step[1] == true { Ok(step[2].clone()) } else { Err(Refusal(step[2].as_str().unwrap().into())) }),
                    other => panic!("{other}"),
                };
                for step in steps {
                    match step {
                        Step::Post(message) => posted.push(message),
                        Step::Ask(id, request) => {
                            waiting.push(id);
                            asked.push(seen(&request));
                        }
                        Step::SizeChanged { width, height } => asked.push(json!(["size", width, height])),
                        Step::Close => asked.push(json!(["close"])),
                        Step::Closed => {}
                    }
                }
            }
            assert_eq!((json!(posted), json!(asked)), (case["posted"].clone(), case["asked"].clone()), "{}", case["steps"]);
        }
    }

    fn seen(request: &Request) -> Value {
        match request {
            Request::CallTool { name, arguments } => json!(["tool", name, arguments]),
            Request::ReadResource { uri } => json!(["read", uri]),
            Request::OpenLink { url } => json!(["link", url]),
            Request::SendMessage { text } => json!(["message", text]),
            Request::UpdateModelContext(context) => json!(["context", context]),
            Request::Download(files) => json!(["download", files.iter().map(|file| match &file.contents {
                Contents::Bytes(bytes) => json!([file.name, STANDARD.encode(bytes)]),
                Contents::Link(uri) => json!([file.name, { "uri": uri }]),
            }).collect::<Vec<_>>()]),
        }
    }
}
