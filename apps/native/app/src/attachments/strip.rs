//! The strip above the message's text, the button that adds to it and the area that takes drops.
use super::{Attachments, Entry, Origin, State, kinds, preview, transfer::Source};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::{DropdownMenu as _, PopupMenuItem},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};

const TILE: Pixels = px(64.);

/// Opens the file picker; on a server that shares this computer's disk it also offers folders.
pub fn attach_button(owner: &Entity<Attachments>, cx: &App) -> AnyElement {
    let icon = Icon::new(IconName::Paperclip).text_color(cx.theme().muted_foreground);
    let attachments = owner.read(cx);
    let is_here = attachments.server(&attachments.thread, cx).is_some_and(|server| server.is_here());
    let button = Button::new("attach").ghost().size(px(28.)).p_0().child(icon.size_4());
    let owner = owner.clone();
    if !is_here {
        return button.accessibility_label("Attach files").tooltip("Attach files").on_click(move |_, _, cx| owner.update(cx, |this, cx| this.pick(false, cx))).into_any_element();
    }
    button
        .accessibility_label("Attach files or a folder")
        .tooltip("Attach files or a folder")
        .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, _| {
            let item = |label: &'static str, icon: IconName, folders: bool| {
                let owner = owner.clone();
                PopupMenuItem::new(label).icon(icon).on_click(move |_, _, cx| owner.update(cx, |this, cx| this.pick(folders, cx)))
            };
            menu.item(item("Files…", IconName::File, false)).item(item("Folder…", IconName::Folder, true))
        })
        .into_any_element()
}

/// Lets `area` take files dragged from other apps, and says so while they are over it.
pub fn drop_area<E: InteractiveElement + ParentElement + Styled>(area: E, owner: &Entity<Attachments>, cx: &mut App) -> E {
    let is_over = owner.update(cx, |this, cx| {
        this.dragged = this.dragged.take().filter(|_| cx.has_active_drag());
        this.dragged.is_some()
    });
    let colors = cx.theme().colors;
    let (mover, dropper) = (owner.clone(), owner.clone());
    let overlay = is_over.then(|| {
        div()
            .absolute()
            .inset_2()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(12.))
            .border_2()
            .border_dashed()
            .border_color(colors.primary)
            .bg(colors.background.opacity(0.9))
            .text_sm()
            .font_weight(FontWeight::MEDIUM)
            .child("Drop files to attach")
    });
    // Not `on_drop`: gpui skips it when a key was pressed after the pointer last moved.
    let drops = canvas(
        |_, _, _| (),
        move |_, _, window, _| {
            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture
                    && let Some(paths) = dropper.update(cx, |this, _| this.dragged.take())
                {
                    dropper.update(cx, |this, cx| this.add_paths(paths, cx));
                }
            });
        },
    );
    area.relative()
        .on_drag_move(move |event: &DragMoveEvent<ExternalPaths>, window, cx| {
            let is_over = event.bounds.contains(&event.event.position);
            if mover.read(cx).dragged.is_some() != is_over {
                let paths = is_over.then(|| event.drag(cx).paths().to_vec());
                mover.update(cx, |this, _| this.dragged = paths);
                window.refresh();
            }
        })
        .child(drops.absolute().size_0())
        .children(overlay.map(deferred))
}

impl Attachments {
    fn remove_button(&self, entry: &Entry, cx: &mut Context<Self>) -> Button {
        let id = entry.id.clone();
        let label = SharedString::from(format!("Remove {}", entry.name));
        Button::new(ElementId::Name(format!("remove-{id}").into())).ghost().xsmall().icon(IconName::Close).accessibility_label(label).on_click(cx.listener(move |this, _, _, cx| this.remove(&id, cx)))
    }

    fn retry_button(&self, entry: &Entry, cx: &mut Context<Self>) -> Option<Button> {
        let State::Failed(reason) = &entry.state else { return None };
        let id = entry.id.clone();
        let label = SharedString::from(format!("Retry upload for {}", entry.name));
        Some(Button::new(ElementId::Name(format!("retry-{id}").into())).ghost().xsmall().icon(IconName::RefreshCw).accessibility_label(label).tooltip(reason.clone()).on_click(cx.listener(move |this, _, _, cx| this.retry(&id, cx))))
    }

    fn tile(&self, entry: &Entry, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme().colors;
        // Over a picture of any colour, and over the button that shows it.
        let backed = |button: Button| div().occlude().absolute().rounded(px(6.)).bg(colors.background.opacity(0.85)).child(button);
        let note = match entry.state {
            State::Preparing => Some("Preparing".to_owned()),
            State::Uploading(Some(percent)) => Some(format!("{percent}%")),
            State::Missing => Some("Attach again".to_owned()),
            _ => None,
        };
        let id = entry.id.clone();
        let can_show = !matches!(entry.state, State::Preparing | State::Missing);
        div()
            .id(ElementId::Name(format!("attachment-{}", entry.id).into()))
            .role(Role::ListItem)
            .aria_label(entry.name.clone())
            .relative()
            .size(TILE)
            .flex_none()
            .overflow_hidden()
            .rounded(px(8.))
            .border_1()
            .border_color(if matches!(entry.state, State::Failed(_)) { colors.danger } else { colors.border })
            .bg(colors.background)
            .map(|frame| match &entry.tile {
                Some(tile) => frame.child(img(tile.clone()).absolute().inset_0().size_full().rounded(px(7.)).object_fit(ObjectFit::Cover)),
                None => frame.child(Icon::new(IconName::Image).absolute().inset(px(23.)).size_4().text_color(colors.muted_foreground)),
            })
            .child(
                div()
                    .id("preview")
                    .role(Role::Button)
                    .aria_label(format!("Preview {}", entry.name))
                    .relative()
                    .size_full()
                    .rounded(px(7.))
                    .border_2()
                    .border_color(transparent_black())
                    .when(can_show, |button| {
                        button.tab_index(0).focus_visible(|button| button.border_color(colors.ring)).cursor_pointer().on_click(cx.listener(move |this, _, window, cx| this.show(&id, window, cx)))
                    }),
            )
            .children(note.map(|note| div().absolute().bottom_0().left_0().right_0().px_1().bg(colors.background.opacity(0.85)).text_size(px(10.)).text_center().child(note)))
            .when(matches!(entry.source, Source::Memory(_)), |tile| {
                let warning = "Draft attachment could not be saved locally and may be lost on navigation.";
                tile.child(backed(Button::new("unsaved").ghost().xsmall().icon(IconName::TriangleAlert).accessibility_label("Draft attachment may not persist").tooltip(warning)).top_0p5().left_0p5())
            })
            .children(self.retry_button(entry, cx).map(|button| backed(button).bottom_0p5().left_0p5()))
            .child(backed(self.remove_button(entry, cx)).top_0p5().right_0p5())
    }

    fn row(&self, entry: &Entry, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme().colors;
        let size = kinds::size_label(entry.size);
        let (note, is_wrong) = match &entry.state {
            State::Uploading(Some(percent)) => (format!("{percent}%"), false),
            State::Missing => ("Attach again".to_owned(), true),
            State::Failed(reason) => (reason.to_string(), true),
            _ => (size, false),
        };
        let id = entry.id.clone();
        let office = (crate::office::is_office(&entry.name) && entry.source != Source::Gone).then(|| crate::office::label(&entry.name, cx));
        h_flex()
            .id(ElementId::Name(format!("attachment-{}", entry.id).into()))
            .role(Role::ListItem)
            .aria_label(format!("{}, {note}", entry.name))
            .w_full()
            .min_w_0()
            .gap_2()
            .py(px(2.))
            .text_sm()
            .child(Icon::new(if entry.is_paste { IconName::FileText } else { IconName::File }).size_4().flex_none().text_color(colors.muted_foreground))
            .child(
                div()
                    .id("open")
                    .role(Role::Button)
                    .aria_label(format!("Open {}", entry.name))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .border_b_1()
                    .border_color(transparent_black())
                    .when(entry.source != Source::Gone, |name| {
                        name.tab_index(0).cursor_pointer().hover(|name| name.underline()).focus_visible(|name| name.border_color(colors.ring)).on_click(cx.listener(move |this, _, window, cx| this.open_draft_file(&id, window, cx)))
                    })
                    .child(entry.name.clone()),
            )
            .children(office.map(|label| {
                let id = entry.id.clone();
                Button::new(ElementId::Name(format!("open-office-{}", entry.id).into()))
                    .ghost()
                    .xsmall()
                    .icon(IconName::ExternalLink)
                    .accessibility_label(label.clone())
                    .tooltip(label)
                    .on_click(cx.listener(move |this, _, window, cx| this.open_draft_file(&id, window, cx)))
            }))
            .child(div().flex_none().max_w(relative(0.5)).truncate().text_xs().text_color(if is_wrong { colors.danger } else { colors.muted_foreground }).child(note))
            .children(self.retry_button(entry, cx))
            .child(self.remove_button(entry, cx))
    }

    fn show(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let images: Vec<&Entry> = self.shown().filter(|entry| entry.is_image && !matches!(entry.state, State::Preparing | State::Missing)).collect();
        let at = images.iter().position(|entry| entry.id == id).unwrap_or(0);
        let items = images.iter().map(|entry| (entry.name.clone(), Origin::Draft { source: entry.source.clone(), size: entry.size })).collect();
        preview::open(cx.entity(), items, at, window, cx);
    }
}

impl Render for Attachments {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (images, files): (Vec<&Entry>, Vec<&Entry>) = self.shown().partition(|entry| entry.is_image);
        let tiles: Vec<_> = images.into_iter().map(|entry| self.tile(entry, cx)).collect();
        let rows: Vec<_> = files.into_iter().map(|entry| self.row(entry, cx)).collect();
        if tiles.is_empty() && rows.is_empty() {
            return div().into_any_element();
        }
        v_flex()
            .id("attachments")
            .role(Role::List)
            .aria_label("Attachments")
            .w_full()
            .max_h(px(220.))
            .overflow_y_scroll()
            .px(px(12.))
            .pt(px(12.))
            .gap_2()
            .when(!tiles.is_empty(), |strip| strip.child(h_flex().flex_none().flex_wrap().gap_2().children(tiles)))
            .when(!rows.is_empty(), |strip| strip.child(v_flex().flex_none().w_full().children(rows)))
            .into_any_element()
    }
}
