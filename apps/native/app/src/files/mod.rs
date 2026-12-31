//! Files of a thread's folder: the tree, the editor, and previews of what is not text.
mod doc;
mod explorer;
mod file;
mod grid;
mod media;
mod plain;
mod search;
pub mod tree;
mod web;

use crate::{
    live::{Live, Workspace},
    model::{Change, Item, Model},
    timeline::item::{Kind as Row, State},
    panel::{Kind, Panel},
};
use doc::Doc;
pub use doc::say_unsaved;
use explorer::Explorer;
use file::FileTab;
pub use search::SearchContents;
pub use explorer::{DragFile, PickFile};
use gpui_kit::{
    assets::IconName,
    component::{
        WindowExt as _,
        button::{Button, ButtonVariants as _},
        menu::{PopupMenu, PopupMenuItem},
        notification::Notification,
    },
    *,
};
use rs3_core::{
    files::{self, Excerpt},
    panel::Surface,
    store::Store,
};
use rs3_wire::methods::ShellOpenInEditor;
use serde_json::json;
use std::{collections::HashMap, rc::Rc, sync::Arc, time::Duration};

/// What the message box is asked for.
pub enum Event {
    /// Name this file in the message.
    Mention(SharedString),
    Quote(Excerpt),
    /// A file whose tab is closed could not be saved.
    Unsaved(SharedString),
}

/// What the file views share.
pub struct Files {
    pub live: Entity<Live>,
    pub panel: WeakEntity<Panel>,
    pub store: Option<Arc<Store>>,
    explorers: HashMap<String, WeakEntity<Explorer>>,
    documents: Entity<Documents>,
    /// Open windows of the web process. Dropping one closes it.
    pages: Vec<Entity<web::Page>>,
    refresh: Task<()>,
}

/// All windows edit the same document and serialize writes to its one recovery copy.
pub struct Documents {
    docs: Vec<WeakEntity<Doc>>,
    unsaved: Vec<Entity<Doc>>,
    recovery: Task<()>,
}

impl Documents {
    pub fn new() -> Self {
        Self { docs: vec![], unsaved: vec![], recovery: Task::ready(()) }
    }

    pub fn drain(&mut self) -> Task<()> {
        std::mem::replace(&mut self.recovery, Task::ready(()))
    }
}

impl EventEmitter<Changed> for Documents {}
impl EventEmitter<Event> for Documents {}

/// The agent may have changed files of the open thread.
pub struct Changed;

impl EventEmitter<Event> for Files {}
impl EventEmitter<Changed> for Files {}

pub fn init(cx: &mut App) {
    explorer::init(cx);
    file::init(cx);
    plain::init(cx);
    search::init(cx);
}

/// Adds the file views to the panel.
pub fn register(panel: &Entity<Panel>, live: &Entity<Live>, model: &Entity<Model>, cx: &mut App) -> Entity<Files> {
    let files = cx.new(|cx| {
        cx.subscribe(model, |this: &mut Files, model, change, cx| {
            let Change::Items { thread, at, added, .. } = change else { return };
            let is_done = |item: &Item| matches!(&item.kind, Row::Step(step) if step.state != State::Running) || matches!(item.kind, Row::Turn { running: 0, .. } | Row::Group { .. });
            if this.panel.upgrade().is_some_and(|panel| panel.read(cx).thread() == thread) && model.read(cx).items(thread).iter().skip(*at).take(*added).any(is_done) {
                this.changed(cx);
            }
        })
        .detach();
        let documents = live.read(cx).documents.clone();
        cx.subscribe_self(|this, _: &Changed, cx| this.documents.update(cx, |_, cx| cx.emit(Changed))).detach();
        Files { live: live.clone(), panel: panel.downgrade(), store: live.read(cx).store(), explorers: HashMap::new(), documents, pages: vec![], refresh: Task::ready(()) }
    });
    let refused = {
        let live = live.clone();
        Rc::new(move |thread: &SharedString, cx: &App| live.read(cx).workspace(thread).is_none().then(|| "Files are only available when a project is open.".into()))
    };
    let (shared, opened) = (files.clone(), files.clone());
    panel.update(cx, |panel, _| {
        panel.register(Kind {
            name: "files",
            label: "Files",
            icon: IconName::Files,
            letter: Some('F'),
            refused,
            new: Rc::new(|_, _| Surface::single("files")),
            build: Rc::new(move |thread, _, window, cx| {
                let workspace = shared.read(cx).live.read(cx).workspace(thread);
                Rc::new(Files::explorer(&shared, workspace, window, cx))
            }),
        });
        panel.register(Kind {
            name: "file",
            label: "File",
            icon: IconName::File,
            letter: None,
            refused: Rc::new(|_, _| None),
            new: Rc::new(|_, _| Surface::single("file")),
            build: Rc::new(move |thread, surface, window, cx| {
                let workspace = opened.read(cx).live.read(cx).workspace(thread);
                Rc::new(cx.new(|cx| FileTab::new(&opened, workspace, surface, window, cx)))
            }),
        });
    });
    files
}

impl Files {
    /// Bursts of finished steps make one refresh.
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.refresh = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            let _ = this.update(cx, |_, cx| cx.emit(Changed));
        });
    }

    /// The tree of a folder, shared by the tabs that show it.
    fn explorer(files: &Entity<Self>, workspace: Option<Workspace>, window: &mut Window, cx: &mut App) -> Entity<Explorer> {
        let key = workspace.as_ref().map(Workspace::key).unwrap_or_default();
        if let Some(explorer) = files.read(cx).explorers.get(&key).and_then(WeakEntity::upgrade) {
            return explorer;
        }
        let explorer = cx.new(|cx| Explorer::new(files.clone(), workspace, window, cx));
        files.update(cx, |files, _| {
            files.explorers.retain(|_, explorer| explorer.upgrade().is_some());
            files.explorers.insert(key, explorer.downgrade());
        });
        explorer
    }

    /// Opens the MCP app or the HTML render of a tool call, by the ids of its thread and its item.
    pub fn open_item(files: &Entity<Files>, key: &str, thread: &str, item: &str, window: &mut Window, cx: &mut App) {
        if let Some(workspace) = files.read(cx).live.read(cx).workspace(key) {
            web::open_item(files, workspace, thread, item, window, cx);
        }
    }

    /// Opens an HTML file of a thread, wherever it is on that thread's computer.
    pub fn open_page(files: &Entity<Files>, key: &str, path: &str, window: &mut Window, cx: &mut App) {
        if let Some(workspace) = files.read(cx).live.read(cx).workspace(key) {
            web::open_file(files, workspace, path, window, cx);
        }
    }

    pub fn search_contents(files: &Entity<Self>, window: &mut Window, cx: &mut App) {
        let shared = files.read(cx);
        let thread = shared.panel.upgrade().map(|panel| panel.read(cx).thread().clone()).unwrap_or_default();
        search::open(files, shared.live.read(cx).workspace(&thread), window, cx);
    }

    pub fn open(&self, path: &str, line: Option<u64>, preview: bool, window: &mut Window, cx: &mut App) {
        let _ = self.panel.update(cx, |panel, cx| panel.open_file(path, line, preview, window, cx));
    }

    pub fn local<T: serde::de::DeserializeOwned + Default>(&self, name: &str) -> T {
        self.store.as_ref().map(|store| store.local.get(name)).unwrap_or_default()
    }

    pub fn set_local(&self, name: &'static str, value: &impl serde::Serialize, cx: &App) {
        let Some(store) = self.store.clone() else { return };
        store.local.set(name, value);
        cx.background_spawn(async move {
            if let Err(error) = store.local.save(name) {
                eprintln!("{name} was not saved: {error}");
            }
        })
        .detach();
    }
}

/// Reports what did not work.
pub fn fail(title: &'static str, text: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    struct Failed;
    window.push_notification(Notification::error(text).id1::<Failed>(title).title(title), cx);
}

/// The buttons of a dialog that asks for something.
fn footer(accept: &'static str) -> component::dialog::DialogFooter {
    component::dialog::DialogFooter::new()
        .child(component::dialog::DialogClose::new().child(Button::new("cancel").outline().label("Cancel")))
        .child(component::dialog::DialogAction::new().child(Button::new("accept").primary().label(accept)))
}

/// Keeps a closing window until what was typed is saved, for a short while at most.
pub fn hold_window(files: &Entity<Files>, window: &mut Window, cx: &mut App) -> bool {
    let documents = files.read(cx).documents.clone();
    let docs = documents.update(cx, Documents::flush);
    if docs.is_empty() {
        return false;
    }
    let recovery = documents.update(cx, |documents, _| documents.drain());
    window
        .spawn(cx, async move |cx| {
            recovery.await;
            for _ in 0..40 {
                cx.background_executor().timer(Duration::from_millis(50)).await;
                if !cx.update(|_, cx| docs.iter().any(|doc| doc.read(cx).is_saving())).unwrap_or(false) {
                    break;
                }
            }
            let _ = cx.update(|_, cx| cx.defer(crate::desktop::quit));
        })
        .detach();
    true
}

fn file_icon(path: &str) -> IconName {
    match files::kind(path) {
        files::Kind::Image => IconName::FileImage,
        files::Kind::Video => IconName::FileVideoCamera,
        files::Kind::Audio => IconName::FileHeadphone,
        files::Kind::Archive => IconName::FileArchive,
        files::Kind::Sqlite => IconName::Database,
        files::Kind::Font => IconName::FileType,
        files::Kind::Xlsx | files::Kind::Ods => IconName::FileSpreadsheet,
        files::Kind::Pptx | files::Kind::Odp => IconName::Presentation,
        files::Kind::Html => IconName::CodeXml,
        files::Kind::Text if files::delimiter(path).is_some() => IconName::FileSpreadsheet,
        files::Kind::Text if !matches!(files::extension(path).as_str(), "" | "txt" | "log") => IconName::FileCode,
        _ => IconName::FileText,
    }
}

/// The name of an editor, from `packages/contracts/src/editor.ts`.
fn editor_label(id: &str) -> String {
    let known = [
        ("cursor", "Cursor"), ("trae", "Trae"), ("kiro", "Kiro"), ("vscode", "VS Code"), ("vscode-insiders", "VS Code Insiders"), ("vscodium", "VSCodium"), ("zed", "Zed"),
        ("antigravity", "Antigravity"), ("idea", "IntelliJ IDEA"), ("aqua", "Aqua"), ("clion", "CLion"), ("datagrip", "DataGrip"), ("dataspell", "DataSpell"), ("goland", "GoLand"),
        ("phpstorm", "PhpStorm"), ("pycharm", "PyCharm"), ("rider", "Rider"), ("rubymine", "RubyMine"), ("rustrover", "RustRover"), ("webstorm", "WebStorm"),
    ];
    known.iter().find(|(known, _)| *known == id).map_or_else(|| id.to_owned(), |(_, label)| (*label).to_owned())
}

/// Opens a file in a program of the server's machine, which is this one where this is offered.
fn open_in(workspace: Workspace, editor: String, path: String, line: Option<u64>, reveals: bool, window: &mut Window, cx: &mut App) {
    let target = workspace.absolute(&path);
    window
        .spawn(cx, async move |cx| {
            let position = line.map_or(json!({}), |line| json!({ "line": line }));
            let mut input = json!({ "cwd": target, "editor": editor, "position": position, "projectRoot": workspace.folder });
            if reveals {
                input["reveal"] = true.into();
            }
            if let Err(problem) = workspace.call::<ShellOpenInEditor>(input).await {
                let _ = cx.update(|window, cx| {
                    struct Failed;
                    window.push_notification(Notification::error(problem.text()).id1::<Failed>("editor").title(format!("Could not open in {}", editor_label(&editor))), cx);
                });
            }
        })
        .detach();
}

/// The menu items that open a file outside the app.
fn open_with(menu: PopupMenu, workspace: &Workspace, path: &str, is_nested: bool, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
    let editors = workspace.editors();
    let item = |label: String, editor: &str, reveals: bool| {
        let (workspace, editor, path) = (workspace.clone(), editor.to_owned(), path.to_owned());
        PopupMenuItem::new(label).on_click(move |_, window, cx| open_in(workspace.clone(), editor.clone(), path.clone(), None, reveals, window, cx))
    };
    let menu = if editors.iter().any(|editor| editor == "file-manager") { menu.item(item("Open".into(), "file-manager", false)) } else { menu };
    let menu = match workspace.reveal_label() {
        Some(label) => menu.item(item(label.into(), "file-manager", true)),
        None => menu,
    };
    let items: Vec<_> = editors.iter().filter(|editor| *editor != "file-manager").map(|editor| (editor_label(editor), editor.clone())).collect();
    if items.is_empty() {
        return menu;
    }
    let (workspace, path) = (workspace.clone(), path.to_owned());
    let list = move |menu: PopupMenu| {
        items.iter().fold(menu, |menu, (label, editor)| {
            let (workspace, editor, path) = (workspace.clone(), editor.clone(), path.clone());
            menu.item(PopupMenuItem::new(label.clone()).on_click(move |_, window, cx| open_in(workspace.clone(), editor.clone(), path.clone(), None, false, window, cx)))
        })
    };
    if is_nested { menu.submenu("Open with", window, cx, move |menu, _, _| list(menu)) } else { list(menu) }
}

/// The row of the thread details that opens the folder in the editor used last, and lists the others.
pub fn open_row(live: &Entity<Live>, key: &str, cx: &App) -> Option<AnyElement> {
    use crate::workspace::card;
    use component::menu::DropdownMenu as _;
    const LAST: &str = "lastEditor";
    let workspace = live.read(cx).workspace(key)?;
    let editors = workspace.editors();
    let store = live.read(cx).store();
    let last: String = store.as_ref().map(|store| store.local.get(LAST)).unwrap_or_default();
    let name = |editor: &str| if editor == "file-manager" { "File manager".to_owned() } else { editor_label(editor) };
    let chosen = editors.iter().find(|editor| **editor == last).or_else(|| editors.iter().find(|editor| *editor != "file-manager")).or(editors.first())?.clone();
    let open = move |editor: &str| {
        let (workspace, editor, store) = (workspace.clone(), editor.to_owned(), store.clone());
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            if let Some(store) = &store {
                store.local.set(LAST, &editor);
                if let Err(error) = store.local.save(LAST) {
                    eprintln!("the editor was not remembered: {error}");
                }
            }
            open_in(workspace.clone(), editor.clone(), workspace.folder.clone(), None, false, window, cx);
        }
    };
    let icon = if chosen == "file-manager" { IconName::FolderOpen } else { IconName::CodeXml };
    let main = card::button("open-in", icon, format!("Open in {}", name(&chosen)), false, cx).flex_1().min_w_0().on_click(open(&chosen));
    let more = card::more("open-in-menu", "Choose an editor", cx).dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| editors.iter().fold(menu, |menu, editor| menu.item(PopupMenuItem::new(name(editor)).checked(*editor == chosen).on_click(open(editor)))));
    Some(component::h_flex().w_full().child(main).child(more).into_any_element())
}

/// Saves a copy of a file on this machine, where the user says.
fn save_as(workspace: Workspace, path: String, window: &mut Window, cx: &mut App) {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(&path).to_owned();
    let folder = dirs::download_dir().or_else(dirs::home_dir).unwrap_or_default();
    let asked = cx.prompt_for_new_path(&folder, Some(&name));
    window
        .spawn(cx, async move |cx| {
            let target = match asked.await {
                Ok(Ok(Some(target))) => target,
                Ok(Ok(None)) => return,
                // A system without a file dialog: next to the user's other downloads.
                _ => unused_name(&folder, &name),
            };
            let saved = async {
                let asset = workspace.asset(workspace.resource(&path, true)).await?;
                workspace.download(&asset.url, &target, Default::default()).await?;
                if !workspace.is_local() {
                    crate::office::mark_foreign(&target);
                }
                Ok(())
            };
            let saved: Result<(), crate::live::Problem> = saved.await;
            let _ = cx.update(|window, cx| match saved {
                Ok(()) => window.push_notification(Notification::success(format!("Saved as {}", target.display())), cx),
                Err(problem) => fail("Could not save file", problem.text(), window, cx),
            });
        })
        .detach();
}

fn unused_name(folder: &std::path::Path, name: &str) -> std::path::PathBuf {
    let (stem, extension) = name.rsplit_once('.').filter(|(stem, _)| !stem.is_empty()).map_or((name, String::new()), |(stem, extension)| (stem, format!(".{extension}")));
    (1..).map(|count| folder.join(if count == 1 { name.to_owned() } else { format!("{stem} ({count}){extension}") })).find(|path| !path.exists()).unwrap_or_else(|| folder.join(name))
}
