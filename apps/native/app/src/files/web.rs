//! What needs a web view opens in a window of the `rs3-webhost` process: MCP apps, HTML and the files
//! only the web app's viewers can show. The process gets one signed address and nothing else of the
//! user's; what a page asks for is answered here, and the user is asked in this app's own window.
use super::{Changed, Files, fail, footer, unused_name};
use crate::{
    attachments::kinds::safe_name,
    live::{Problem, Workspace},
    theme::Look,
};
use futures::{StreamExt as _, channel::{mpsc, oneshot}};
use gpui_kit::{
    component::{ActiveTheme as _, Colorize as _, WindowExt as _, notification::Notification, v_flex},
    *,
};
use rs3_core::{
    files::{Kind, kind},
    mcp_app::{self, Contents, File, Host, Refusal, Request, Step},
};
use rs3_wire::methods::{McpAppsCallTool, McpAppsReadResource, McpAppsToolInfo, McpAppsUpdateModelContext, OrchestrationGetTurnItem};
use serde_json::{Map, Value, json};
use std::{
    cell::Cell,
    io::{BufRead as _, BufReader, Write as _},
    process::{Command, Stdio},
    rc::Rc,
    time::{Duration, Instant},
};

const DOWNLOAD_BYTES: usize = 25 * 1024 * 1024;
/// How long an app may take to finish when its window closes.
const CLOSING: Duration = Duration::from_secs(2);
/// A question cannot be accepted sooner than this.
const READING: Duration = Duration::from_millis(700);
const VIEWER_START: Duration = Duration::from_secs(15);

enum Shows {
    File { path: String },
    Render,
    App { host: Host, server: String, thread: String, item: String },
}

/// One window of the web process.
pub struct Page {
    files: WeakEntity<Files>,
    workspace: Workspace,
    key: String,
    shows: Shows,
    /// Dropping it ends the process.
    lines: Option<mpsc::UnboundedSender<Value>>,
    revision: Option<String>,
    is_ready: bool,
    context: Value,
    definition: Option<Value>,
    is_asking: bool,
    _changes: Vec<Subscription>,
}

/// Opens an HTML file, or a file for the web app's viewers.
pub fn open_file(files: &Entity<Files>, workspace: Workspace, path: &str, window: &mut Window, cx: &mut App) {
    let key = format!("{}:{path}", workspace.key());
    if focus(files, &key, cx) {
        return;
    }
    let (files, path) = (files.clone(), path.to_owned());
    window
        .spawn(cx, async move |cx| {
            let asset = file_address(&workspace, &path).await;
            let _ = cx.update(|window, cx| match asset {
                Ok((url, revision)) => {
                    let name = path.rsplit(['/', '\\']).next().unwrap_or(&path).to_owned();
                    let page = page_kind(&path);
                    let url = if page == "viewer" { viewer(&workspace, &url, &name, revision.as_deref(), cx) } else { url };
                    let setup = json!({ "kind": page, "title": name, "url": url, "width": 960, "height": 760 });
                    start(&files, workspace, key, Shows::File { path }, revision, setup, window, cx);
                }
                Err(problem) => fail("Unable to open this file", problem.text(), window, cx),
            });
        })
        .detach();
}

/// Opens what a tool call made: its MCP app or its HTML render.
pub fn open_item(files: &Entity<Files>, workspace: Workspace, thread: &str, item: &str, window: &mut Window, cx: &mut App) {
    let key = format!("{}:item:{item}", workspace.environment());
    if focus(files, &key, cx) {
        return;
    }
    let (files, thread, item) = (files.clone(), thread.to_owned(), item.to_owned());
    window
        .spawn(cx, async move |cx| {
            let opened = async {
                let found = tool_call(&workspace, &thread, &item).await?;
                let output = &found["output"];
                let app = mcp_app::reference(found["toolName"].as_str(), output);
                let render = output["htmlRender"].clone();
                let is_app = app.is_some();
                let app = app.unwrap_or_default();
                let reference = if is_app { &app } else { &render };
                let Some(id) = reference["attachmentId"].as_str() else { return Err(Problem::Refused { code: String::new(), text: "This tool call has no page.".into(), details: Value::Null }) };
                let title = reference[if is_app { "server" } else { "title" }].as_str().unwrap_or("Page").to_owned();
                let mut resource = json!({ "_tag": "attachment", "attachmentId": id, "mimeType": "text/html", "disposition": "inline" });
                resource["fileName"] = if is_app { mcp_app::page_name(app["tool"].as_str().unwrap_or_default()) } else { "Page.html".into() }.into();
                if is_app {
                    resource["renderIntent"] = "mcp-app".into();
                    resource["mcpAppDocumentId"] = uuid::Uuid::new_v4().to_string().into();
                }
                let asset = workspace.asset(resource).await?;
                let address = workspace.address().ok_or(Problem::NotConnected)?;
                Ok((found, app, is_app, title, format!("{address}{}", asset.url), asset.proof))
            };
            let opened = opened.await;
            let _ = cx.update(|window, cx| {
                let (found, app, is_app, title, url, proof) = match opened {
                    Ok(opened) => opened,
                    Err(problem) => return fail("Unable to open this page", problem.text(), window, cx),
                };
                let theme = json!({ "appearance": appearance(cx), "variables": variables(cx) });
                if !is_app {
                    let url = format!("{url}#rs3-theme={}", encode(&theme.to_string()));
                    let setup = json!({ "kind": "page", "title": title, "url": url, "width": 900, "height": 720 });
                    return start(&files, workspace, key, Shows::Render, None, setup, window, cx);
                }
                // Only a server that binds the app to its document gets a bridge; without one the app cannot run.
                let Some(proof) = proof else {
                    let text = format!("The {title} app needs a newer rs3 server on this environment. Update the server to use it.");
                    return fail("Unable to open this app", text, window, cx);
                };
                let separator = if url.contains('?') { '&' } else { '?' };
                let url = format!("{url}{separator}rs3-color-scheme={}", appearance(cx));
                let setup = json!({
                    "kind": "app", "title": title, "url": url, "proof": proof, "allow": mcp_app::allowed(&app["permissions"]),
                    "resources": (["connectDomains", "resourceDomains"].into_iter().flat_map(|key| app["csp"][key].as_array().into_iter().flatten()).collect::<Vec<_>>()),
                    "frames": app["csp"]["frameDomains"].as_array().cloned().unwrap_or_default(), "width": 760, "height": 560,
                });
                let mut host = Host::new(app.clone(), crate::VERSION, app_context(&json!({ "width": 760, "height": 560 }), None, cx));
                host.set_call(found["input"].clone(), found["output"].get("result").cloned());
                start(&files, workspace, key, Shows::App { host, server: title, thread, item }, None, setup, window, cx);
            });
        })
        .detach();
}

async fn tool_call(workspace: &Workspace, thread: &str, item: &str) -> Result<Value, Problem> {
    let found = workspace.call::<OrchestrationGetTurnItem>(json!({ "threadId": thread, "itemId": item })).await?;
    Ok(serde_json::to_value(found).unwrap_or_default()["item"].take())
}

fn page_kind(path: &str) -> &'static str {
    match kind(path) {
        Kind::Html => "page",
        Kind::Video | Kind::Audio => "media",
        _ => "viewer",
    }
}

async fn file_address(workspace: &Workspace, path: &str) -> Result<(String, Option<String>), Problem> {
    let resource = match (&workspace.thread, kind(path), workspace.relative(path)) {
        // Lets the page load what lies beside it.
        (Some(thread), Kind::Html, Some(path)) => json!({ "_tag": "workspace-file", "threadId": thread, "path": path }),
        // The server shows no text by itself, so a diagram's source is lent as a download.
        (_, kind, _) => workspace.resource(path, kind == Kind::Mermaid),
    };
    let asset = workspace.asset(resource).await?;
    let address = workspace.address().ok_or(Problem::NotConnected)?;
    Ok((format!("{address}{}", asset.url), asset.revision))
}

/// The page of the server that shows one file. The file's address goes into the fragment, which stays here.
/// The revision makes a changed file another page: a new fragment alone would load nothing.
fn viewer(workspace: &Workspace, url: &str, name: &str, revision: Option<&str>, cx: &App) -> String {
    let address = workspace.address().unwrap_or_default();
    let src = url.strip_prefix(&address).unwrap_or(url);
    format!("{address}/viewer.html?{}#src={}&name={}&theme={}&local={}", encode(revision.unwrap_or_default()), encode(src), encode(name), appearance(cx), u8::from(workspace.is_local()))
}

fn encode(text: &str) -> String {
    text.bytes().map(|byte| if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) { (byte as char).to_string() } else { format!("%{byte:02X}") }).collect()
}

fn focus(files: &Entity<Files>, key: &str, cx: &mut App) -> bool {
    let Some(page) = files.read(cx).pages.iter().find(|page| page.read(cx).key == key).cloned() else { return false };
    page.read(cx).say(json!({ "focus": true }));
    true
}

fn program() -> std::path::PathBuf {
    let name = format!("rs3-webhost{}", std::env::consts::EXE_SUFFIX);
    std::env::current_exe().ok().and_then(|own| Some(own.parent()?.join(&name))).unwrap_or(name.into())
}

#[allow(clippy::too_many_arguments)]
fn start(files: &Entity<Files>, workspace: Workspace, key: String, shows: Shows, revision: Option<String>, mut setup: Value, window: &mut Window, cx: &mut App) {
    setup["background"] = cx.theme().background.to_hex().into();
    setup["dark"] = cx.theme().is_dark().into();
    let is_viewer = setup["kind"] == "viewer";
    let child = Command::new(program()).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(error) => return fail("Could not open a page window", format!("The web page helper did not start: {error}"), window, cx),
    };
    let (lines, mut waiting) = mpsc::unbounded::<Value>();
    let (heard, mut hears) = mpsc::unbounded::<Value>();
    let (input, output) = (child.stdin.take(), child.stdout.take());
    std::thread::spawn(move || {
        let Some(mut input) = input else { return };
        while let Some(line) = futures::executor::block_on(waiting.next()) {
            if writeln!(input, "{line}").and_then(|()| input.flush()).is_err() {
                return;
            }
        }
    });
    std::thread::spawn(move || {
        for line in output.into_iter().flat_map(|output| BufReader::new(output).lines()).map_while(Result::ok) {
            if let Ok(line) = serde_json::from_str(&line) && heard.unbounded_send(line).is_err() {
                break;
            }
        }
        if child.wait().is_ok_and(|status| !status.success()) {
            let _ = heard.unbounded_send(json!({ "failed": true }));
        }
    });
    let _ = lines.unbounded_send(setup);
    let page = cx.new(|cx| {
        let changes = vec![
            cx.subscribe(files, |this: &mut Page, _, _: &Changed, cx| this.reload(cx)),
            cx.observe_global::<Look>(|this: &mut Page, cx| this.show_theme(cx)),
        ];
        Page { files: files.downgrade(), workspace, key, shows, lines: Some(lines), revision, is_ready: !is_viewer, context: Value::Null, definition: None, is_asking: false, _changes: changes }
    });
    files.update(cx, |files, _| files.pages.push(page.clone()));
    page.update(cx, |page, cx| page.read_definition(cx));
    let ended = page.clone();
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        let page = ended;
        while let Some(line) = hears.next().await {
            let _ = handle.update(cx, |_, window, cx| page.update(cx, |page, cx| page.hear(line, window, cx)));
        }
        let _ = handle.update(cx, |_, window, cx| {
            if !page.read(cx).is_ready {
                fail("Unable to show this page", "The web page helper closed unexpectedly.", window, cx);
            }
            let files = page.read(cx).files.clone();
            let _ = files.update(cx, |files, _| files.pages.retain(|other| *other != page));
        });
    })
    .detach();
    if is_viewer {
        let page = page.downgrade();
        window
            .spawn(cx, async move |cx| {
                cx.background_executor().timer(VIEWER_START).await;
                let _ = page.update_in(cx, |page, window, cx| {
                    if !page.is_ready {
                        (page.is_ready, page.lines) = (true, None);
                        fail("Unable to show this file", "This environment's server has no viewer for this app yet. Update the server, or save the file and open it in another app.", window, cx);
                    }
                });
            })
            .detach();
    }
}

impl Page {
    fn say(&self, line: Value) {
        if let Some(lines) = &self.lines {
            let _ = lines.unbounded_send(line);
        }
    }

    fn hear(&mut self, line: Value, window: &mut Window, cx: &mut Context<Self>) {
        if line["ready"] == true {
            self.is_ready = true;
        }
        if line["failed"] == true {
            self.is_ready = false;
        }
        if let Some(url) = line["open"].as_str().or(line["refused"].as_str()) {
            self.open_link(url, window, cx);
        }
        if line["unprotected"] == true {
            window.push_notification(Notification::warning("This page runs without the web engine's sandbox, because this computer does not let bubblewrap or xdg-dbus-proxy run. Close it if you do not trust where it comes from."), cx);
        }
        if !line["context"].is_null() {
            self.context = line["context"].clone();
            self.show_theme(cx);
        }
        if line["stopped"].is_string() {
            self.lines = None;
            if let Shows::App { server, .. } = &self.shows {
                let text = if line["stopped"] == "navigated" { format!("The {server} app left its page and was stopped") } else { format!("The {server} app needs a newer rs3 server on this environment. Update the server to use it.") };
                window.push_notification(Notification::warning(text), cx);
            }
        }
        let clicked = line["clicked"] == true;
        let Shows::App { host, .. } = &mut self.shows else { return };
        let steps = if let Some(text) = line["message"].as_str() { host.receive(text) } else if line["closing"] == true { host.close() } else { return };
        self.act(steps, clicked, window, cx);
        if line["closing"] == true {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(CLOSING).await;
                let _ = this.update(cx, |this, _| this.lines = None);
            })
            .detach();
        }
    }

    fn act(&mut self, steps: Vec<Step>, clicked: bool, window: &mut Window, cx: &mut Context<Self>) {
        for step in steps {
            match step {
                Step::Post(message) => self.say(json!({ "post": message })),
                Step::Ask(id, request) => self.ask(id, request, clicked, window, cx),
                // The window is the user's to size.
                Step::SizeChanged { .. } => {}
                Step::Close => {
                    if let Shows::App { host, .. } = &mut self.shows {
                        let steps = host.close();
                        self.act(steps, false, window, cx);
                    }
                }
                Step::Closed => self.lines = None,
            }
        }
    }

    fn ask(&mut self, id: u64, request: Request, clicked: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Shows::App { server, thread, item, .. } = &self.shows else { return };
        let (workspace, server) = (self.workspace.clone(), server.clone());
        let scope = json!({ "threadId": thread, "itemId": item });
        let with = move |more: Value| {
            let mut input = scope.clone();
            if let (Value::Object(input), Value::Object(more)) = (&mut input, more) {
                input.extend(more);
            }
            input
        };
        let conversation = workspace.thread.clone();
        cx.spawn_in(window, async move |this, cx| {
            let declined = || Refusal("Declined by the user.".into());
            let answer = async {
                match request {
                    Request::CallTool { name, arguments } => {
                        let info = workspace.call::<McpAppsToolInfo>(with(json!({ "name": name }))).await.map_err(refuse)?;
                        if !info.callable {
                            return Err(Refusal("This app cannot call that tool.".into()));
                        }
                        if !info.read_only {
                            let tool = info.title.clone().unwrap_or_else(|| name.clone());
                            let detail = serde_json::to_string_pretty(&arguments).unwrap_or_default();
                            if !Self::approve(&this, format!("Allow {server} to run {tool}?"), detail, "Allow", cx).await? {
                                return Err(declined());
                            }
                        }
                        let result = workspace.call::<McpAppsCallTool>(with(json!({ "name": name, "arguments": arguments }))).await.map_err(refuse)?;
                        Ok(serde_json::to_value(result).unwrap_or_default())
                    }
                    Request::ReadResource { uri } => {
                        let read = workspace.call::<McpAppsReadResource>(with(json!({ "uri": uri }))).await.map_err(refuse)?;
                        Ok(serde_json::to_value(read).unwrap_or_default())
                    }
                    Request::OpenLink { url } => {
                        if !clicked {
                            return Err(Refusal("Links open only from a click in the app.".into()));
                        }
                        let _ = this.update(cx, |this, cx| this.open_page(&url, cx));
                        Ok(Value::Null)
                    }
                    Request::SendMessage { text } => {
                        let Some(thread) = conversation else { return Err(Refusal("Messages are not available here.".into())) };
                        if !Self::approve(&this, format!("Send this message from {server}?"), text.clone(), "Send", cx).await? {
                            return Err(declined());
                        }
                        let key: SharedString = format!("{}/{thread}", workspace.environment()).into();
                        let _ = this.update(cx, |this, cx| this.files.update(cx, |files, cx| files.live.update(cx, |live, cx| live.send(key, text.into(), vec![], crate::composer::Mode::Auto, cx))));
                        Ok(Value::Null)
                    }
                    Request::UpdateModelContext(context) => {
                        let mut input = with(context);
                        input["conversationThreadId"] = conversation.into();
                        workspace.call::<McpAppsUpdateModelContext>(input).await.map_err(refuse)?;
                        Ok(Value::Null)
                    }
                    Request::Download(mut files) => {
                        // The question must name the file as it will be written.
                        files.iter_mut().for_each(|file| file.name = safe_name(&file.name));
                        let names: Vec<&str> = files.iter().map(|file| file.name.as_str()).collect();
                        if !Self::approve(&this, format!("Save {} from {server}?", names.join(", ")), String::new(), "Save", cx).await? {
                            return Err(declined());
                        }
                        for file in files {
                            let (name, bytes) = Self::contents(file, &workspace, &with).await?;
                            let target = cx.background_spawn(async move { save(&name, &bytes) }).await.map_err(|error| Refusal(error.to_string()))?;
                            let _ = cx.update(|window, cx| window.push_notification(Notification::success(format!("Saved as {}", target.display())), cx));
                        }
                        Ok(Value::Null)
                    }
                }
            };
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Shows::App { host, .. } = &mut this.shows {
                    let steps = host.answer(id, answer);
                    this.act(steps, false, window, cx);
                }
            });
        })
        .detach();
    }

    async fn contents(file: File, workspace: &Workspace, with: &impl Fn(Value) -> Value) -> Result<(String, Vec<u8>), Refusal> {
        let bytes = match file.contents {
            Contents::Bytes(bytes) => bytes,
            Contents::Link(uri) => {
                let read = workspace.call::<McpAppsReadResource>(with(json!({ "uri": uri }))).await.map_err(|problem| refuse(problem))?;
                read.contents.first().and_then(mcp_app::resource_bytes).ok_or_else(|| Refusal(format!("{} has no contents.", file.name)))?
            }
        };
        if bytes.len() > DOWNLOAD_BYTES { Err(Refusal(format!("{} is too large to save.", file.name))) } else { Ok((file.name, bytes)) }
    }

    /// Asks in this app's own window, where the page can neither draw nor click.
    async fn approve(this: &WeakEntity<Self>, title: String, detail: String, accept: &'static str, cx: &mut AsyncWindowContext) -> Result<bool, Refusal> {
        let (sender, answer) = oneshot::channel();
        let asked = this.update_in(cx, |this, window, cx| {
            if this.lines.is_none() || this.is_asking || window.has_active_dialog(cx) {
                return Err(Refusal("rs3 could not ask for approval here.".into()));
            }
            this.is_asking = true;
            crate::desktop::raise(window, cx);
            question(title, detail, accept, sender, window, cx);
            Ok(())
        });
        asked.map_err(|_| Refusal("The app document was closed.".into()))??;
        let answer = answer.await.unwrap_or(false);
        // The page may have gone while the question stood.
        let is_open = this.update(cx, |this, _| {
            this.is_asking = false;
            this.lines.is_some()
        });
        if is_open.unwrap_or(false) { Ok(answer) } else { Err(Refusal("The app document was closed.".into())) }
    }

    fn open_page(&self, url: &str, cx: &mut App) {
        let Some(files) = self.files.upgrade() else { return };
        let (live, environment) = (files.read(cx).live.clone(), self.workspace.environment().to_owned());
        live.update(cx, |live, cx| live.open_link(&environment, url, cx));
    }

    /// Any page can try to open a link without a click, so the user is asked.
    fn open_link(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let is_web = url.starts_with("https://") || url.starts_with("http://");
        if !is_web || matches!(self.shows, Shows::App { .. }) || self.is_asking || window.has_active_dialog(cx) {
            return;
        }
        self.is_asking = true;
        let (sender, answer) = oneshot::channel();
        crate::desktop::raise(window, cx);
        question("Open this link in your browser?".into(), url.into(), "Open", sender, window, cx);
        let url = url.to_owned();
        cx.spawn(async move |this, cx| {
            let answer = answer.await.unwrap_or(false);
            let _ = this.update(cx, |this, cx| {
                this.is_asking = false;
                match crate::links::web(&url) {
                    // The user has just seen this address, so they are not asked about its site too.
                    Some(web) if answer && crate::links::local_port(&web).is_none() => cx.open_url(web.as_str()),
                    Some(_) if answer => this.open_page(&url, cx),
                    _ => {}
                }
            });
        })
        .detach();
    }

    /// The file or the tool call may have changed.
    fn reload(&mut self, cx: &mut Context<Self>) {
        let workspace = self.workspace.clone();
        match &self.shows {
            Shows::File { path } => {
                let (path, known) = (path.clone(), self.revision.clone());
                cx.spawn(async move |this, cx| {
                    let Ok((url, revision)) = file_address(&workspace, &path).await else { return };
                    if revision.is_none() || revision == known {
                        return;
                    }
                    let _ = this.update(cx, |this, cx| {
                        this.revision = revision;
                        let name = path.rsplit(['/', '\\']).next().unwrap_or(&path);
                        this.say(json!({ "load": if page_kind(&path) != "viewer" { url } else { viewer(&workspace, &url, name, this.revision.as_deref(), cx) } }));
                    });
                })
                .detach();
            }
            Shows::App { thread, item, .. } => {
                let (thread, item) = (thread.clone(), item.clone());
                cx.spawn(async move |this, cx| {
                    let Ok(call) = tool_call(&workspace, &thread, &item).await else { return };
                    let _ = this.update(cx, |this, _| {
                        if let Shows::App { host, .. } = &mut this.shows {
                            let steps = host.set_call(call["input"].clone(), call["output"].get("result").cloned());
                            steps.into_iter().for_each(|step| if let Step::Post(message) = step { this.say(json!({ "post": message })) });
                        }
                    });
                })
                .detach();
            }
            Shows::Render => {}
        }
    }

    /// The description of the app's own tool goes to the app.
    fn read_definition(&mut self, cx: &mut Context<Self>) {
        let Shows::App { thread, item, .. } = &self.shows else { return };
        let (workspace, thread, item) = (self.workspace.clone(), thread.clone(), item.clone());
        cx.spawn(async move |this, cx| {
            let Ok(call) = tool_call(&workspace, &thread, &item).await else { return };
            let name = call["output"]["rs3McpApp"]["tool"].clone();
            let Ok(info) = workspace.call::<McpAppsToolInfo>(json!({ "threadId": thread, "itemId": item, "name": name })).await else { return };
            let _ = this.update(cx, |this, cx| {
                this.definition = info.tool;
                this.show_theme(cx);
            });
        })
        .detach();
    }

    fn show_theme(&mut self, cx: &mut Context<Self>) {
        let steps = match &mut self.shows {
            Shows::App { host, .. } => host.set_context(app_context(&self.context, self.definition.as_ref(), cx)),
            Shows::Render => vec![Step::Post(json!({ "jsonrpc": "2.0", "method": "ui/notifications/host-context-changed", "params": { "theme": appearance(cx), "styles": { "variables": variables(cx) } } }))],
            Shows::File { .. } => {
                self.say(json!({ "dark": cx.theme().is_dark() }));
                vec![]
            }
        };
        steps.into_iter().for_each(|step| if let Step::Post(message) = step { self.say(json!({ "post": message })) });
    }
}

/// Why the server refused, in the words of `McpAppRequestError`.
fn refuse(problem: Problem) -> Refusal {
    let reasons = [
        ("not-an-app", "This tool call has no MCP app."),
        ("provider-unsupported", "This thread's provider cannot run MCP app requests."),
        ("session-stopped", "The app's thread is not running. Send a message in the thread that created it to use the app again."),
        ("tool-not-callable", "This app cannot call that tool."),
        ("unsupported-content", "Only text and structured content are supported."),
        ("request-failed", "The app's MCP server request failed."),
    ];
    Refusal(reasons.iter().find(|(code, _)| problem.is(code)).map_or_else(|| problem.text().into(), |(_, text)| (*text).into()))
}

/// A question whose text comes from a page: it is shown as plain text and can be scrolled.
fn question(title: String, detail: String, accept: &'static str, answer: oneshot::Sender<bool>, window: &mut Window, cx: &mut App) {
    let (answer, opened) = (Rc::new(Cell::new(Some(answer))), Instant::now());
    window.open_dialog(cx, move |dialog, _, cx| {
        let (yes, no) = (answer.clone(), answer.clone());
        let reply = |sender: &Cell<Option<oneshot::Sender<bool>>>, is_yes: bool| if let Some(sender) = sender.take() { let _ = sender.send(is_yes); };
        let colors = cx.theme().colors;
        let detail = (!detail.is_empty()).then(|| {
            div().id("detail").max_h(px(280.)).overflow_y_scroll().p_2().rounded_md().bg(colors.muted).font_family(cx.theme().mono_font_family.clone()).text_xs().child(detail.clone())
        });
        dialog
            .title(title.clone())
            .w(px(460.))
            .child(v_flex().children(detail))
            .footer(footer(accept))
            .on_ok(move |_, _, _| {
                // The page chose this moment: a key meant for something else must not answer.
                let is_read = opened.elapsed() > READING;
                if is_read {
                    reply(&yes, true);
                }
                is_read
            })
            .on_close(move |_, _, _| reply(&no, false))
    });
}

fn save(name: &str, bytes: &[u8]) -> std::io::Result<std::path::PathBuf> {
    let folder = dirs::download_dir().or_else(dirs::home_dir).unwrap_or_default();
    let target = unused_name(&folder, name);
    let mut file = std::fs::File::create_new(&target)?;
    file.write_all(bytes)?;
    drop(file);
    crate::office::mark_foreign(&target);
    Ok(target)
}

fn appearance(cx: &App) -> &'static str {
    if cx.theme().is_dark() { "dark" } else { "light" }
}

/// The app's colours and fonts by the names pages use. Follows `htmlRenderTheme`.
fn variables(cx: &App) -> Map<String, Value> {
    let theme = cx.theme();
    let c = theme.colors;
    let colors = [
        ("background", c.background), ("foreground", c.foreground), ("muted", c.muted), ("muted-foreground", c.muted_foreground), ("card", c.popover), ("card-foreground", c.popover_foreground),
        ("popover", c.popover), ("popover-foreground", c.popover_foreground), ("secondary", c.secondary), ("secondary-foreground", c.secondary_foreground), ("border", c.border), ("input", c.input),
        ("ring", c.ring), ("primary", c.primary), ("primary-foreground", c.primary_foreground), ("accent", c.primary), ("accent-foreground", c.primary_foreground), ("accent-surface", c.accent),
        ("accent-surface-foreground", c.accent_foreground), ("destructive", c.danger), ("destructive-foreground", c.danger), ("destructive-surface", c.background.blend(c.danger.opacity(0.1))),
        ("warning", c.warning), ("warning-foreground", c.warning), ("warning-surface", c.background.blend(c.warning.opacity(0.1))), ("success", c.success), ("success-foreground", c.success),
        ("info", c.info), ("info-foreground", c.info), ("code-background", c.muted), ("code-foreground", c.foreground), ("chart-1", c.primary), ("chart-2", c.chart_1), ("chart-3", c.chart_2),
        ("chart-4", c.chart_3), ("chart-5", c.chart_4), ("chart-6", c.chart_5),
    ];
    let mut variables: Map<String, Value> = colors.into_iter().map(|(name, color)| (format!("--{name}"), color.to_hex().into())).collect();
    let others = [
        ("--radius", "0.625rem"),
        ("--font-sans", "-apple-system, BlinkMacSystemFont, \"Segoe UI\", system-ui, sans-serif"),
        ("--font-mono", "\"SF Mono\", \"SFMono-Regular\", Menlo, Consolas, \"Liberation Mono\", monospace"),
    ];
    variables.extend(others.map(|(name, value)| (name.into(), value.into())));
    variables
}

/// What an app is told of the place it is shown in. `seen` is what the web view says of itself.
fn app_context(seen: &Value, definition: Option<&Value>, cx: &App) -> Value {
    let own = variables(cx);
    // Follows `mcpAppStyleVariables`.
    let names = [
        ("--color-background-primary", "--background"), ("--color-background-secondary", "--card"), ("--color-background-tertiary", "--muted"), ("--color-background-inverse", "--foreground"),
        ("--color-background-info", "--info"), ("--color-background-danger", "--destructive-surface"), ("--color-background-warning", "--warning-surface"), ("--color-text-primary", "--foreground"),
        ("--color-text-secondary", "--muted-foreground"), ("--color-text-tertiary", "--muted-foreground"), ("--color-text-inverse", "--background"), ("--color-text-info", "--info-foreground"),
        ("--color-text-danger", "--destructive-foreground"), ("--color-text-success", "--success-foreground"), ("--color-text-warning", "--warning-foreground"), ("--color-border-primary", "--border"),
        ("--color-border-secondary", "--input"), ("--color-border-danger", "--destructive"), ("--color-ring-primary", "--ring"), ("--font-sans", "--font-sans"), ("--font-mono", "--font-mono"), ("--border-radius-md", "--radius"),
    ];
    let styles: Map<String, Value> = names.iter().map(|(name, from)| ((*name).into(), own[*from].clone())).collect();
    let mut context = json!({
        "theme": appearance(cx), "styles": { "variables": styles }, "displayMode": "inline", "availableDisplayModes": ["inline"],
        "containerDimensions": { "width": seen["width"], "height": seen["height"] }, "platform": "desktop",
        "userAgent": format!("rs3-code/{}", crate::VERSION), "safeAreaInsets": { "top": 0, "right": 0, "bottom": 0, "left": 0 },
        "deviceCapabilities": { "touch": seen["touch"] == true, "hover": seen["hover"] != false },
    });
    for key in ["locale", "timeZone"] {
        if seen[key].is_string() {
            context[key] = seen[key].clone();
        }
    }
    if let Some(tool) = definition {
        context["toolInfo"] = json!({ "tool": tool });
    }
    context
}
