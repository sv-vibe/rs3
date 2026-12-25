//! A file in a tab: an editor for text, and a view of its own for anything else.
use super::{
    Changed, Event, Files, doc::{Disk, Doc, DocEvent}, explorer::Explorer, file_icon, grid::Grid, media::{self, Media}, open_with,
    plain::{Body, Plain, Quoted}, save_as, web,
};
use crate::{live::{Problem, Workspace, is_absolute}, panel::TabView};
use gpui_kit::{
    assets::IconName,
    base::input::{InputEvent, Position},
    component::{
        ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Editor, EditorState, Input, InputState, RopeExt as _, Textarea, TextareaState, default_context_menu},
        menu::DropdownMenu as _,
        resizable::{h_resizable, resizable_panel},
        spinner::Spinner,
        table::{DataTable, TableState},
        text::{RangeHighlight, TextView, TextViewState},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::{
    files::{self, Excerpt, Kind, LineIndex, fence_language},
    panel::Surface,
};
use std::{cell::Cell, collections::HashMap, sync::{Arc, Mutex}, time::Duration};

actions!(file, [GoToLine, QuoteSelection, CommentOnSelection, SaveNow, CloseMarkdownFind, NextMarkdownMatch, PreviousMarkdownMatch]);

const TABLE_ROWS: usize = 100_000;
/// Above this a picture in a Markdown file is left out.
const PICTURE_BYTES: usize = 16 * 1024 * 1024;

pub fn init(cx: &mut App) {
    crate::keys::local("files.file.NextMarkdownMatch.enter", "enter", "MarkdownFind", NextMarkdownMatch, cx);
    crate::keys::local("files.file.PreviousMarkdownMatch.shift+enter", "shift+enter", "MarkdownFind", PreviousMarkdownMatch, cx);
    crate::keys::local("files.file.CloseMarkdownFind.escape", "escape", "MarkdownFind", CloseMarkdownFind, cx);
    crate::keys::local("files.file.GoToLine.ctrl+g", "ctrl+g", "FileTab", GoToLine, cx);
    crate::keys::local("files.file.SaveNow.ctrl+s", "ctrl+s", "FileTab", SaveNow, cx);
}

/// Pictures of a Markdown file by their address in it. `None` waits or failed.
type Pictures = Arc<Mutex<HashMap<String, Option<Arc<RenderImage>>>>>;

pub struct FileTab {
    files: Entity<Files>,
    workspace: Option<Workspace>,
    path: String,
    kind: Kind,
    doc: Option<Entity<Doc>>,
    editor: Option<Entity<EditorState>>,
    plain: Option<Entity<Plain>>,
    media: Option<Entity<Media>>,
    table: Option<Entity<TableState<Grid>>>,
    pictures: Pictures,
    markdown: Option<Entity<TextViewState>>,
    query: Option<(Entity<InputState>, Subscription)>,
    found: Vec<std::ops::Range<usize>>,
    current: usize,
    remote_image: Arc<std::sync::atomic::AtomicBool>,
    explorer: Option<Entity<Explorer>>,
    is_rendered: bool,
    wraps: bool,
    is_exploring: bool,
    has_selection: bool,
    is_copied: bool,
    is_kept: bool,
    /// The line to show once there is text.
    reveal: Option<usize>,
    seen: Option<u64>,
    work: Task<()>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for FileTab {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match (&self.editor, &self.plain, &self.media) {
            (Some(editor), ..) if !self.is_rendered => editor.read(cx).focus_handle(cx),
            (_, Some(plain), _) => plain.read(cx).focus_handle(cx),
            (.., Some(media)) => media.read(cx).focus_handle(cx),
            _ => self.focus.clone(),
        }
    }
}

impl TabView for FileTab {
    fn title(&self, _: &App) -> SharedString {
        self.path.rsplit(['/', '\\']).next().unwrap_or(&self.path).to_owned().into()
    }

    fn icon(&self, _: &App) -> Icon {
        Icon::new(file_icon(&self.path))
    }

    fn is_pending(&self, cx: &App) -> bool {
        self.doc.as_ref().is_some_and(|doc| doc.read(cx).is_pending())
    }

    fn show(&mut self, surface: &Surface, window: &mut Window, cx: &mut Context<Self>) {
        let request = surface.data.get("revealRequestId").and_then(|value| value.as_u64());
        if request == self.seen {
            return;
        }
        self.seen = request;
        self.reveal = surface.data.get("revealLine").and_then(|value| value.as_u64()).map(|line| line as usize);
        if self.reveal.is_some() {
            self.is_rendered = false;
        }
        self.show_line(window, cx);
        cx.notify();
    }

    fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(plain) = &self.plain {
            return plain.update(cx, |plain, cx| plain.open_find(window, cx));
        }
        if self.is_rendered && self.kind == Kind::Markdown {
            if self.query.is_none() {
                let query = cx.new(|cx| InputState::new(window, cx).placeholder("Find"));
                let changed = cx.subscribe(&query, |this, query, event, cx| {
                    match event {
                        InputEvent::Change => {
                            this.current = 0;
                            this.found.clear();
                            let needle = query.read(cx).value();
                            if !needle.is_empty() && let Some(view) = &this.markdown
                                && let Ok(pattern) = regex::RegexBuilder::new(&regex::escape(&needle)).case_insensitive(true).build() {
                                this.found = pattern.find_iter(view.read(cx).rendered_text().as_str()).take(10000).map(|m| m.range()).collect();
                            }
                            this.highlight(0, cx);
                        }
                        _ => {}
                    }
                });
                self.query = Some((query, changed));
            }
            if let Some((query, _)) = &self.query {
                query.update(cx, |query, cx| { query.focus(window, cx); query.select_all(window, cx); });
            }
            cx.notify();
            return;
        }
        if let Some(editor) = self.editor.clone() {
            self.is_rendered = false;
            editor.update(cx, |editor, cx| {
                editor.focus(window, cx);
                editor.open_search(false, cx);
            });
            cx.notify();
        }
    }
}

impl FileTab {
    pub fn new(files: &Entity<Files>, workspace: Option<Workspace>, surface: &Surface, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let path = surface.text("relativePath").unwrap_or_default().to_owned();
        let kind = files::kind(&path);
        let is_text = matches!(kind, Kind::Text | Kind::Markdown | Kind::Html | Kind::Mermaid);
        let is_media = matches!(kind, Kind::Image | Kind::Audio);
        let doc = workspace.as_ref().filter(|_| is_text).map(|workspace| Files::doc(files, workspace, &path, cx));
        let media = workspace.as_ref().filter(|_| is_media).map(|workspace| cx.new(|cx| Media::new(workspace.clone(), path.clone(), kind == Kind::Audio, cx)));
        let mut subscriptions = vec![cx.subscribe(files, |this: &mut Self, _, _: &Changed, cx| {
            if let Some(media) = &this.media {
                media.update(cx, Media::load);
            }
            this.pictures.lock().unwrap().retain(|_, picture| picture.is_some());
        })];
        let mut default_wrap = crate::preferences::word_wrap(cx);
        subscriptions.push(cx.observe_global_in::<crate::preferences::Current>(window, move |this, window, cx| {
            let wraps = crate::preferences::word_wrap(cx);
            if wraps != default_wrap {
                default_wrap = wraps;
                this.wraps = wraps;
                if let Some(editor) = &this.editor {
                    editor.update(cx, |editor, cx| editor.set_soft_wrap(wraps, window, cx));
                }
                cx.notify();
            }
        }));
        if let Some(doc) = &doc {
            doc.update(cx, |doc, _| doc.viewers += 1);
            subscriptions.push(cx.subscribe_in(doc, window, |this, _, event, window, cx| {
                if matches!(event, DocEvent::Replaced) {
                    this.load(window, cx);
                }
                cx.notify();
            }));
            subscriptions.push(cx.observe(doc, |_, _, cx| cx.notify()));
        }
        cx.on_release(|this, cx| {
            if let Some(doc) = &this.doc {
                doc.update(cx, |doc, cx| {
                    doc.viewers -= 1;
                    doc.flush(cx);
                });
            }
        })
        .detach();
        let shared = files.read(cx);
        let is_rendered = match kind {
            Kind::Markdown => shared.local::<Option<bool>>("renderMarkdown").unwrap_or(false),
            _ => files::delimiter(&path).is_some() && shared.local::<Option<bool>>("renderTable").unwrap_or(true),
        };
        let (wraps, is_exploring) = (crate::preferences::word_wrap(cx), shared.local::<Option<bool>>("fileExplorerOpen").unwrap_or(false));
        let mut this = Self {
            files: files.clone(),
            workspace,
            path,
            kind,
            doc,
            editor: None,
            plain: None,
            media,
            table: None,
            pictures: Pictures::default(),
            markdown: None,
            query: None,
            found: vec![],
            current: 0,
            remote_image: Default::default(),
            explorer: None,
            is_rendered,
            wraps,
            is_exploring,
            has_selection: false,
            is_copied: false,
            is_kept: false,
            reveal: None,
            seen: None,
            work: Task::ready(()),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        this.load(window, cx);
        this.show(surface, window, cx);
        this
    }

    /// Puts the text of the file into the view for it.
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.doc.clone() else { return };
        match doc.read(cx).disk.clone() {
            Disk::Loading | Disk::Failed(_) => (self.editor, self.plain, self.table) = (None, None, None),
            Disk::Text(_) => {
                self.plain = None;
                let text = doc.read(cx).text().unwrap_or_default();
                self.load_editor(&text, window, cx);
                self.load_table(window, cx);
                self.show_line(window, cx);
            }
            Disk::Binary(bytes) => {
                self.editor = None;
                self.set_plain(Body::Bytes(bytes), window, cx);
            }
            Disk::Large(text) => {
                self.editor = None;
                self.work = cx.spawn_in(window, async move |this, cx| {
                    let (text, lines) = cx.background_spawn(async move { (text.clone(), Arc::new(LineIndex::new(&text))) }).await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.set_plain(Body::Text { text, lines }, window, cx);
                        this.show_line(window, cx);
                        cx.notify();
                    });
                });
            }
        }
    }

    fn set_plain(&mut self, body: Body, window: &mut Window, cx: &mut Context<Self>) {
        self.is_rendered = false;
        let path = self.path.clone();
        let plain = cx.new(|cx| Plain::new(path, body, window, cx));
        self._subscriptions.push(cx.subscribe(&plain, |this, _, quoted: &Quoted, cx| this.files.update(cx, |_, cx| cx.emit(Event::Quote(quoted.0.clone())))));
        self.plain = Some(plain);
    }

    fn load_editor(&mut self, text: &SharedString, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = &self.editor {
            if editor.read(cx).value() == *text { return; }
            // The place stays when the agent changes the file.
            editor.update(cx, |editor, cx| {
                let (scroll, cursor, had_focus) = (editor.scroll_offset(), editor.cursor_position(), editor.focus_handle(cx).is_focused(window));
                editor.set_value(text.clone(), window, cx);
                if had_focus {
                    editor.set_cursor_position(cursor, window, cx);
                }
                editor.set_scroll_offset(scroll, cx);
            });
            return;
        }
        let (language, wraps) = (fence_language(&self.path), self.wraps);
        let editor = cx.new(|cx| EditorState::new(window, cx).language(language).line_number(true).folding(false).soft_wrap(wraps).searchable(true).default_value(text.clone()));
        self._subscriptions.push(cx.subscribe(&editor, |this, editor, event, cx| {
            if matches!(event, InputEvent::Change) && let Some(doc) = &this.doc {
                let text = editor.read(cx).value();
                doc.update(cx, |doc, cx| doc.edit(&text, cx));
                // The next opened file no longer takes this tab.
                let (path, is_pending) = (this.path.clone(), doc.read(cx).is_pending());
                if is_pending && !std::mem::replace(&mut this.is_kept, true) {
                    let _ = this.files.read(cx).panel.clone().update(cx, |panel, cx| panel.keep_file(&path, cx));
                }
            }
        }));
        self._subscriptions.push(cx.observe(&editor, |this, editor, cx| {
            let has_selection = !editor.read(cx).selected_range().is_empty();
            if this.has_selection != has_selection {
                this.has_selection = has_selection;
                cx.notify();
            }
        }));
        self.editor = Some(editor);
    }

    fn load_table(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(delimiter), true, Some(doc)) = (files::delimiter(&self.path), self.is_rendered, &self.doc) else { return };
        let Some(text) = doc.read(cx).text() else { return };
        self.work = cx.spawn_in(window, async move |this, cx| {
            let grid = cx.background_spawn(async move { Grid::new(files::table(&text, delimiter, TABLE_ROWS)) }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                match &this.table {
                    Some(table) => table.update(cx, |table, cx| {
                        *table.delegate_mut() = grid;
                        table.refresh(cx);
                    }),
                    None => this.table = Some(cx.new(|cx| TableState::new(grid, window, cx).cell_selectable(true).col_movable(false).sortable(false))),
                }
                cx.notify();
            });
        });
    }

    fn show_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(line), wraps) = (self.reveal, self.wraps) else { return };
        if let Some(plain) = &self.plain {
            plain.update(cx, |plain, cx| plain.show_line(line, cx));
        } else if let Some(editor) = &self.editor {
            editor.update(cx, |editor, cx| {
                let last = editor.text().lines_len().saturating_sub(1);
                let row = line.saturating_sub(1).min(last);
                editor.set_cursor_position(Position::new(row as u32, 0), window, cx);
                let height = editor.line_height().unwrap_or(px(20.));
                if !wraps {
                    editor.set_scroll_offset(point(px(0.), -height * row.saturating_sub(8) as f32), cx);
                }
            });
        } else {
            return;
        }
        self.reveal = None;
    }

    fn set_rendered(&mut self, is_rendered: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !is_rendered && self.query.is_some() { self.close_find(window, cx); }
        self.remote_image = Default::default();
        self.is_rendered = is_rendered;
        let name = if self.kind == Kind::Markdown { "renderMarkdown" } else { "renderTable" };
        self.files.read(cx).set_local(name, &is_rendered, cx);
        self.load_table(window, cx);
        cx.notify();
    }

    /// The lines of the selection. Its last line does not count when nothing of it is chosen.
    fn selected_lines(&self, cx: &App) -> Option<(usize, usize)> {
        let editor = self.editor.as_ref()?.read(cx);
        let range = editor.selected_range();
        if range.is_empty() {
            return None;
        }
        let place = |offset| editor.text().offset_to_position(offset);
        let (first, last) = (place(range.start), place(range.end));
        let last_line = if last.character == 0 && last.line > first.line { last.line } else { last.line + 1 };
        Some((first.line as usize + 1, last_line as usize))
    }

    fn quote(&mut self, comment: &str, cx: &mut Context<Self>) {
        if let (Some(lines), Some(editor)) = (self.selected_lines(cx), &self.editor) {
            let excerpt = Excerpt::new(&self.path, &editor.read(cx).value(), lines, comment);
            self.files.update(cx, |_, cx| cx.emit(Event::Quote(excerpt)));
        } else if let Some(plain) = &self.plain {
            plain.update(cx, |plain, cx| plain.quote(cx));
        }
    }

    fn comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((first, last)) = self.selected_lines(cx) else { return };
        let place = if first == last { format!("{} L{first}", self.path) } else { format!("{} L{first} to L{last}", self.path) };
        let input = cx.new(|cx| TextareaState::new(window, cx).rows(4).placeholder("Add a comment for the agent"));
        let (view, starts) = (cx.entity(), Cell::new(true));
        window.open_dialog(cx, move |dialog, window, cx| {
            if starts.replace(false) {
                input.focus_handle(cx).focus(window, cx);
            }
            let (view, value) = (view.clone(), input.clone());
            let muted = cx.theme().muted_foreground;
            dialog
                .title("Comment on selection")
                .w(px(460.))
                .child(v_flex().gap_2().child(Textarea::new(&input).aria_label("Comment")).child(div().text_xs().text_color(muted).child(place.clone())))
                .footer(super::footer("Add to chat"))
                .on_ok(move |_, _, cx| {
                    let comment = value.read(cx).value();
                    view.update(cx, |this, cx| this.quote(&comment, cx));
                    true
                })
        });
    }

    fn ask_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let count = match (&self.editor, &self.plain) {
            (Some(editor), _) => editor.read(cx).text().lines_len(),
            (_, Some(plain)) if plain.read(cx).is_text() => plain.read(cx).count(),
            _ => return,
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(format!("1 to {count}")));
        let (view, starts) = (cx.entity(), Cell::new(true));
        window.open_dialog(cx, move |dialog, window, cx| {
            if starts.replace(false) {
                input.focus_handle(cx).focus(window, cx);
            }
            let (view, value) = (view.clone(), input.clone());
            dialog.title("Go to line").w(px(320.)).child(Input::new(&input).aria_label("Line number")).footer(super::footer("Go")).on_ok(move |_, window, cx| {
                if let Ok(line) = value.read(cx).value().trim().parse::<usize>() {
                    // The dialog gives the focus back as it closes, so the line waits for that.
                    let view = view.clone();
                    window.defer(cx, move |window, cx| {
                        view.update(cx, |this, cx| {
                            this.is_rendered = false;
                            this.reveal = Some(line);
                            this.show_line(window, cx);
                            cx.notify();
                        })
                    });
                }
                true
            })
        });
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let text = match self.doc.as_ref().map(|doc| doc.read(cx)) {
            Some(doc) => match &doc.disk {
                Disk::Large(text) => text.to_string(),
                _ => doc.text().unwrap_or_default().into(),
            },
            None => return,
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.is_copied = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = this.update(cx, |this, cx| {
                this.is_copied = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_explorer(&mut self, show: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        self.is_exploring = show.is_some() || !self.is_exploring;
        self.files.read(cx).set_local("fileExplorerOpen", &self.is_exploring, cx);
        if self.is_exploring {
            let explorer = self.explorer(window, cx);
            let path = show.unwrap_or(&self.path).to_owned();
            explorer.update(cx, |explorer, cx| explorer.reveal(&path, cx));
        }
        cx.notify();
    }

    fn explorer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<Explorer> {
        self.explorer.get_or_insert_with(|| Files::explorer(&self.files, self.workspace.clone(), window, cx)).clone()
    }

    /// A link in the file: another file beside it, or a page for the browser.
    fn follow(&mut self, link: &str, window: &mut Window, cx: &mut Context<Self>) {
        if crate::links::web(link).is_some() {
            let Some(workspace) = &self.workspace else { return };
            let (live, environment) = (self.files.read(cx).live.clone(), workspace.environment().to_owned());
            return live.update(cx, |live, cx| live.open_link(&environment, link, cx));
        }
        if link.starts_with("mailto:") {
            return cx.open_url(link);
        }
        let (path, fragment) = link.split_once('#').unwrap_or((link, ""));
        if path.is_empty() || path.contains(':') {
            return;
        }
        let line = fragment.strip_prefix('L').and_then(|line| line.split('-').next()?.parse().ok());
        let path = beside(&self.path, path);
        let files = self.files.clone();
        window.defer(cx, move |window, cx| files.update(cx, |files, cx| files.open(&path, line, true, window, cx)));
    }

    /// Fetches the pictures the text asked for while it was drawn.
    fn fetch_pictures(&mut self, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace.clone() else { return };
        let wanted: Vec<String> = self.pictures.lock().unwrap().iter().filter(|(address, picture)| picture.is_none() && !address.is_empty()).map(|(address, _)| address.clone()).collect();
        let (pictures, folder) = (self.pictures.clone(), self.path.clone());
        if wanted.is_empty() {
            return;
        }
        self.work = cx.spawn(async move |this, cx| {
            for address in wanted {
                let path = beside(&folder, &address);
                let fetched = async {
                    let asset = workspace.asset(workspace.resource(&path, true)).await?;
                    workspace.fetch(&asset.url, PICTURE_BYTES).await
                };
                let Ok(bytes) = fetched.await else { continue };
                let Ok(svg) = this.read_with(cx, |_, cx| cx.svg_renderer()) else { return };
                if let Ok(picture) = cx.background_spawn(async move { media::decode(&path, bytes, svg) }).await {
                    pictures.lock().unwrap().insert(address, Some(picture));
                    let _ = this.update(cx, |_, cx| cx.notify());
                }
            }
        });
    }

    fn highlight(&mut self, by: isize, cx: &mut Context<Self>) {
        let Some(view) = &self.markdown else { return };
        self.current = (self.current as isize + by).rem_euclid(self.found.len().max(1) as isize) as usize;
        let color = cx.theme().colors.warning;
        view.update(cx, |view, cx| {
            let _ = view.set_range_highlights(self.found.iter().enumerate().map(|(i, range)| {
                RangeHighlight::new(range.clone(), color.opacity(if i == self.current { 0.65 } else { 0.25 }))
            }), cx);
            if let Some(range) = self.found.get(self.current) { let _ = view.reveal_range(range.clone(), cx); }
        });
        cx.notify();
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.query = None;
        self.found.clear();
        self.highlight(0, cx);
        self.focus.focus(window, cx);
    }

    fn markdown(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(text) = self.doc.as_ref().and_then(|doc| doc.read(cx).text()) else { return loading() };
        let (pictures, view) = (self.pictures.clone(), cx.entity().downgrade());
        let before = pictures.lock().unwrap().len();
        let remote = self.remote_image.clone();
        let omitted = remote.load(std::sync::atomic::Ordering::Relaxed);
        // What the text asks for is known once it is drawn.
        cx.on_next_frame(window, move |this, _, cx| {
            if !omitted && this.remote_image.load(std::sync::atomic::Ordering::Relaxed) { cx.notify(); }
            if this.pictures.lock().unwrap().len() != before {
                this.fetch_pictures(cx);
            }
        });
        let follow = view.clone();
        let state = self.markdown.get_or_insert_with(|| cx.new(|cx| TextViewState::markdown(&text, cx).scrollable(true)));
        state.update(cx, |state, cx| state.set_text(&text, cx));
        let body = TextView::new(state)
            .selectable(true)
            .scrollable(true)
            .p_5()
            .text_sm()
            .image_source(move |address| {
                if address.starts_with("data:") {
                    return address.clone().into();
                }
                // Nothing on another host is fetched for a file.
                if address.contains("://") || address.starts_with("//") {
                    remote.store(true, std::sync::atomic::Ordering::Relaxed);
                    return blank();
                }
                let mut pictures = pictures.lock().unwrap();
                match pictures.entry(address.to_string()).or_default() {
                    Some(picture) => ImageSource::Render(picture.clone()),
                    None => blank(),
                }
            })
            .link_tooltip(|link, window, cx| crate::links::tooltip(link, window, cx))
            .on_link_click(move |link, _, window, cx| {
                let _ = follow.update(cx, |this, cx| this.follow(link, window, cx));
            })
            .on_task_toggle(move |event, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    let Some(doc) = this.doc.as_ref().filter(|doc| doc.read(cx).may_write()) else { return };
                    doc.update(cx, |doc, cx| {
                        let Some(text) = doc.text() else { return };
                        let mut text = text.to_string();
                        text.replace_range(event.marker_range(), if event.checked() { "[x]" } else { "[ ]" });
                        doc.edit(&text, cx);
                        cx.emit(DocEvent::Replaced);
                    });
                });
            })
            .into_any_element();
        let bar = self.query.as_ref().map(|(query, _)| {
            let button = |id: &'static str, icon: IconName, label: &'static str| Button::new(id).ghost().xsmall().icon(icon).accessibility_label(label).tooltip(label);
            let status = if self.found.is_empty() { "0/0".to_owned() } else { format!("{}/{}", self.current + 1, self.found.len()) };
            h_flex().key_context("MarkdownFind").px_2().py_1().gap_1().flex_none()
                .on_action(cx.listener(|this, _: &NextMarkdownMatch, _, cx| this.highlight(1, cx)))
                .on_action(cx.listener(|this, _: &PreviousMarkdownMatch, _, cx| this.highlight(-1, cx)))
                .on_action(cx.listener(|this, _: &CloseMarkdownFind, window, cx| this.close_find(window, cx)))
                .child(div().flex_1().min_w_0().child(Input::new(query).small().aria_label("Find in file")))
                .child(div().id("matches").role(Role::Status).aria_label(status.clone()).text_xs().child(status))
                .child(button("prev", IconName::ChevronUp, "Previous match").on_click(cx.listener(|this, _, _, cx| this.highlight(-1, cx))))
                .child(button("next", IconName::ChevronDown, "Next match").on_click(cx.listener(|this, _, _, cx| this.highlight(1, cx))))
                .child(button("close", IconName::Close, "Close").on_click(cx.listener(|this, _, window, cx| this.close_find(window, cx))))
        });
        v_flex().size_full().children(bar)
            .when(omitted, |view| view.child(div().px_3().py_1().text_xs().text_color(cx.theme().colors.muted_foreground).child("Remote images are hidden.")))
            .child(div().flex_1().min_h_0().child(body)).into_any_element()
    }

    fn header(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let is_outside = is_absolute(&self.path);
        let project = self.workspace.as_ref().map(|workspace| workspace.project.clone()).unwrap_or_default();
        let mut parts: Vec<(String, String)> = vec![];
        if is_outside {
            parts.push((self.path.clone(), self.path.clone()));
        } else {
            parts.push((project.to_string(), String::new()));
            let mut at = String::new();
            for name in self.path.split('/') {
                at = if at.is_empty() { name.to_owned() } else { format!("{at}/{name}") };
                parts.push((name.to_owned(), at.clone()));
            }
        }
        let last = parts.len() - 1;
        let crumbs = parts.into_iter().enumerate().flat_map(|(at, (label, folder))| {
            let separator = (at > 0).then(|| Icon::new(IconName::ChevronRight).size_3().text_color(colors.muted_foreground).into_any_element());
            let crumb = if at == last {
                div().id(("crumb", at)).truncate().child(label).into_any_element()
            } else {
                Button::new(("crumb", at)).ghost().xsmall().text_color(colors.muted_foreground).label(label.clone()).accessibility_label(format!("Browse {label}")).on_click(cx.listener(move |this, _, window, cx| this.toggle_explorer(Some(&folder), window, cx))).into_any_element()
            };
            separator.into_iter().chain([crumb])
        }).collect::<Vec<_>>();
        let button = |id: &'static str, icon: IconName, label: &'static str| Button::new(id).ghost().small().icon(Icon::new(icon).size_3p5()).accessibility_label(label).tooltip(label);
        let shows_editor = self.editor.is_some() && !self.is_rendered;
        let has_text = self.doc.as_ref().is_some_and(|doc| matches!(doc.read(cx).disk, Disk::Text(_) | Disk::Large(_)));
        let is_table = files::delimiter(&self.path).is_some();
        let toggle = match (self.kind, self.is_rendered) {
            _ if self.editor.is_none() => None,
            (Kind::Markdown, true) => Some((IconName::CodeXml, "Show markdown source")),
            (Kind::Markdown, false) => Some((IconName::Eye, "Show rendered markdown")),
            (_, true) if is_table => Some((IconName::CodeXml, "Show source")),
            (_, false) if is_table => Some((IconName::Table2, "Show table")),
            _ => None,
        };
        let opens_page = matches!(self.kind, Kind::Html | Kind::Mermaid);
        let editors = self.workspace.clone().filter(|workspace| !workspace.editors().is_empty());
        let office_label = (self.workspace.is_some() && crate::office::is_office(&self.path)).then(|| crate::office::label(&self.path, cx));
        let (office_workspace, office_store, office_path) = (self.workspace.clone(), self.files.read(cx).store.clone(), self.path.clone());
        let path = self.path.clone();
        let copy_label = if self.is_copied { "Copied" } else { "Copy contents" };
        let (wraps, explores) = (self.wraps, self.is_exploring);
        h_flex()
            .flex_none()
            .h(px(36.))
            .px_2()
            .gap_0p5()
            .border_b_1()
            .border_color(colors.border)
            .child(h_flex().id("path").role(Role::Navigation).aria_label("File path").flex_1().min_w_0().overflow_x_scroll().whitespace_nowrap().text_xs().children(crumbs))
            .when_some(office_label, |bar, label| {
                let (workspace, store, path) = (office_workspace.clone(), office_store.clone(), office_path.clone());
                bar.child(Button::new("open-office").ghost().small().label(label.clone()).accessibility_label(label.clone()).tooltip(label).on_click(move |_, window, cx| {
                    if let Some(workspace) = workspace.clone() {
                        crate::office::open_workspace(workspace, store.clone(), path.clone(), window, cx);
                    }
                }))
            })
            .when_some(editors, |bar, workspace| {
                bar.child(button("open-with", IconName::SquareArrowOutUpRight, "Open in another app").dropdown_menu(move |menu, window, cx| open_with(menu, &workspace, &path, false, window, cx)))
            })
            .when(shows_editor, |bar| {
                bar.child(button("wrap", IconName::TextWrap, if wraps { "Disable word wrap" } else { "Enable word wrap" }).selected(wraps).on_click(cx.listener(|this, _, window, cx| {
                    this.wraps = !this.wraps;
                    if let Some(editor) = &this.editor {
                        editor.update(cx, |editor, cx| editor.set_soft_wrap(this.wraps, window, cx));
                    }
                    cx.notify();
                })))
            })
            .when_some(toggle, |bar, (icon, label)| bar.child(button("rendered", icon, label).on_click(cx.listener(|this, _, window, cx| this.set_rendered(!this.is_rendered, window, cx)))))
            .when(self.kind == Kind::Audio, |bar| bar.child(button("play", IconName::Play, "Play audio").on_click(cx.listener(|this, _, window, cx| this.open_page(window, cx)))))
            .when(opens_page, |bar| bar.child(button("page", IconName::Eye, if self.kind == Kind::Html { "Show rendered page" } else { "Show rendered diagram" }).on_click(cx.listener(|this, _, window, cx| this.open_page(window, cx)))))
            .when(has_text, |bar| bar.child(button("copy", if self.is_copied { IconName::Check } else { IconName::Copy }, copy_label).on_click(cx.listener(|this, _, _, cx| this.copy(cx)))))
            .when(self.workspace.is_some(), |bar| bar.child(button("save", IconName::Download, "Save file").on_click(cx.listener(|this, _, window, cx| {
                if let Some(workspace) = this.workspace.clone() {
                    save_as(workspace, this.path.clone(), window, cx);
                }
            }))))
            .when(!is_outside, |bar| bar.child(button("explorer", IconName::FolderTree, if explores { "Hide file explorer" } else { "Show file explorer" }).selected(explores).on_click(cx.listener(|this, _, window, cx| this.toggle_explorer(None, window, cx)))))
            .into_any_element()
    }

    fn open_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(workspace) = self.workspace.clone() {
            web::open_file(&self.files, workspace, &self.path, window, cx);
        }
    }

    fn notices(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let colors = cx.theme().colors;
        let line = |text: String| h_flex().id("notice").role(Role::Status).aria_label(text.clone()).flex_none().px_3().py_1p5().gap_2().flex_wrap().border_b_1().border_color(colors.border).text_xs().text_color(colors.muted_foreground).child(div().flex_1().min_w(px(180.)).child(text));
        let Some(doc) = self.doc.clone() else { return vec![] };
        let doc = doc.read(cx);
        let mut notices = vec![];
        let is_read_only = !doc.is_outside() && doc.workspace.may("filesystem:write") == Some(false);
        if is_read_only {
            notices.push(line("Read-only connection. Unsaved edits are kept until write access returns.".into()).into_any_element());
        }
        if doc.has_conflict() {
            let is_busy = doc.is_overwriting() || is_read_only;
            notices.push(
                line(if doc.recovered { "Recovered unsaved changes. Saving replaces the file on disk." } else { "The file changed on disk while you were editing. Saving replaces that change." }.into())
                    .child(Button::new("overwrite").outline().xsmall().label("Save").disabled(is_busy).on_click(cx.listener(|this, _, _, cx| {
                        if let Some(doc) = &this.doc {
                            doc.update(cx, Doc::overwrite);
                        }
                    })))
                    .child(Button::new("discard").outline().xsmall().label("Load the file and drop my changes").disabled(doc.is_overwriting()).on_click(cx.listener(|this, _, _, cx| {
                        if let Some(doc) = &this.doc {
                            doc.update(cx, Doc::discard);
                        }
                    })))
                    .into_any_element(),
            );
        }
        if let Some(error) = &doc.error {
            notices.push(
                line(format!("Could not save file. {error}"))
                    .child(Button::new("retry-save").outline().xsmall().label("Retry").on_click(cx.listener(|this, _, _, cx| {
                        if let Some(doc) = &this.doc {
                            doc.update(cx, Doc::flush);
                        }
                    })))
                    .into_any_element(),
            );
        }
        if matches!(doc.disk, Disk::Binary(_)) {
            notices.push(line("The file is binary and cannot be displayed as text.".into()).into_any_element());
        }
        if self.is_rendered && self.table.as_ref().is_some_and(|table| table.read(cx).delegate().table.truncated) {
            notices.push(line(format!("The table shows part of this file: the first {TABLE_ROWS} rows, 1024 columns and 2000 characters of a cell.")).into_any_element());
        }
        notices
    }

    fn failure(&self, problem: &Problem, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let codes = [
            ("path_not_file", "The path is a directory or special file, not a regular file."),
            ("workspace_path_outside_root", "The requested path is outside the workspace."),
            ("resolved_path_outside_root", "The path resolves to a location outside the workspace."),
            ("operation_failed", "The file could not be accessed or read. It may be missing or inaccessible."),
        ];
        let reason: SharedString = codes.iter().find(|(code, _)| problem.is(code)).map_or_else(|| problem.text(), |(_, text)| (*text).into());
        let folder = self.workspace.as_ref().map(|workspace| workspace.folder.clone()).unwrap_or_default();
        v_flex()
            .id("failure")
            .size_full()
            .overflow_y_scroll()
            .p_4()
            .gap_2()
            .text_sm()
            .child(div().text_color(colors.danger).child(reason))
            .child(div().text_xs().text_color(colors.muted_foreground).child(format!("Attempted path: {}", self.path)))
            .child(div().text_xs().text_color(colors.muted_foreground).child(format!("Workspace folder: {folder}. Check the link's path or locate the file in Files.")))
            .child(h_flex().child(Button::new("retry").outline().small().label("Retry").on_click(cx.listener(|this, _, _, cx| {
                if let Some(doc) = &this.doc {
                    doc.update(cx, Doc::reload);
                }
            }))))
            .into_any_element()
    }

    /// What only the web view can show.
    fn page_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let label = match self.kind {
            Kind::Pdf => "This PDF opens in its own window.",
            Kind::Video => "This video opens in its own window.",
            Kind::Archive | Kind::Sqlite | Kind::Font => "This file opens in its own window.",
            _ => "This document opens in its own window.",
        };
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .p_6()
            .text_sm()
            .child(Icon::new(file_icon(&self.path)).size_8().text_color(cx.theme().muted_foreground))
            .child(label)
            .child(Button::new("open-page").primary().small().label("Open").on_click(cx.listener(|this, _, window, cx| this.open_page(window, cx))))
            .into_any_element()
    }

    fn code(&mut self, editor: Entity<EditorState>, cx: &mut Context<Self>) -> AnyElement {
        let is_read_only = self.doc.as_ref().is_none_or(|doc| doc.read(cx).is_outside() || !doc.read(cx).may_write());
        let (state, view) = (editor.clone(), cx.entity());
        let name = self.title(cx);
        let bar = self.has_selection.then(|| {
            h_flex()
                .id("selection")
                .role(Role::Toolbar)
                .aria_label("Selection actions")
                .occlude()
                .absolute()
                .bottom_3()
                .right_4()
                .p_0p5()
                .gap_0p5()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().popover)
                .shadow_md()
                .child(Button::new("quote").ghost().xsmall().icon(IconName::Quote).label("Quote").accessibility_label("Quote selection in composer").on_click(cx.listener(|this, _, _, cx| this.quote("", cx))))
                .child(Button::new("comment").ghost().xsmall().icon(IconName::MessageCircle).label("Comment").accessibility_label("Comment on selection").on_click(cx.listener(|this, _, window, cx| this.comment(window, cx))))
        });
        div()
            .relative()
            .size_full()
            .child(
                Editor::new(&editor)
                    .h_full()
                    .appearance(false)
                    .bordered(false)
                    .readonly(is_read_only)
                    .aria_label(format!("Contents of {name}"))
                    .context_menu(move |menu, _, cx| {
                        let has_selection = view.read(cx).has_selection;
                        default_context_menu(menu, state.read(cx).context_menu_capabilities())
                            .separator()
                            .menu_with_disabled("Quote selection in composer", !has_selection, Box::new(QuoteSelection))
                            .menu_with_disabled("Comment on selection…", !has_selection, Box::new(CommentOnSelection))
                            .menu("Go to line…", Box::new(GoToLine))
                    }),
            )
            .children(bar)
            .into_any_element()
    }

    fn body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.workspace.is_none() {
            return message("Files are only available when a project is open.", cx);
        }
        if let Some(media) = &self.media {
            return media.clone().into_any_element();
        }
        let Some(doc) = self.doc.clone() else { return self.page_card(cx) };
        if let Disk::Failed(problem) = &doc.read(cx).disk {
            return self.failure(&problem.clone(), cx);
        }
        if let Some(plain) = &self.plain {
            return plain.clone().into_any_element();
        }
        let Some(editor) = self.editor.clone() else { return loading() };
        if self.is_rendered && self.kind == Kind::Markdown {
            return self.markdown(window, cx);
        }
        if self.is_rendered {
            return match &self.table {
                Some(table) => div().size_full().child(DataTable::new(table).bordered(false).accessibility_label(self.title(cx))).into_any_element(),
                None => loading(),
            };
        }
        self.code(editor, cx)
    }
}

/// An address beside a file, or from the top of the folder.
fn beside(file: &str, address: &str) -> String {
    let mut parts: Vec<&str> = if address.starts_with('/') { vec![] } else { file.split('/').collect() };
    parts.pop();
    for part in address.split('/') {
        match part {
            "" | "." => {}
            ".." => drop(parts.pop()),
            part => parts.push(part),
        }
    }
    parts.join("/")
}

fn blank() -> ImageSource {
    ImageSource::Render(Arc::new(RenderImage::new(vec![])))
}

fn loading() -> AnyElement {
    div().id("loading").role(Role::Status).aria_label("Loading file").size_full().flex().items_center().justify_center().child(Spinner::new()).into_any_element()
}

fn message(text: &'static str, cx: &App) -> AnyElement {
    div().p_4().text_sm().text_color(cx.theme().muted_foreground).child(text).into_any_element()
}

impl Render for FileTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = self.header(cx);
        let notices = self.notices(cx);
        let body = self.body(window, cx);
        let content = v_flex().size_full().min_w_0().children(notices).child(div().flex_1().min_h_0().child(body));
        let explorer = (self.is_exploring && !is_absolute(&self.path)).then(|| self.explorer(window, cx));
        v_flex()
            .key_context("FileTab")
            .track_focus(&self.focus)
            .size_full()
            .bg(cx.theme().background)
            .on_action(cx.listener(|this, _: &GoToLine, window, cx| this.ask_line(window, cx)))
            .on_action(cx.listener(|this, _: &QuoteSelection, _, cx| this.quote("", cx)))
            .on_action(cx.listener(|this, _: &CommentOnSelection, window, cx| this.comment(window, cx)))
            .on_action(cx.listener(|this, _: &SaveNow, _, cx| {
                if let Some(doc) = &this.doc {
                    doc.update(cx, Doc::flush);
                }
            }))
            .child(header)
            .child(div().flex_1().min_h_0().map(|area| match explorer {
                Some(explorer) => area.child(h_resizable("file-and-tree").child(resizable_panel().child(content)).child(resizable_panel().size(px(220.)).size_range(px(160.)..px(420.)).child(explorer))),
                None => area.child(content),
            }))
    }
}
