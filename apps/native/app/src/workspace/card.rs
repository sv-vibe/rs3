//! What the thread details card shows and how its rows look, as in the web's `ThreadDetailsPanel`.
use crate::live::Live;
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::{PopupMenu, PopupMenuItem},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use serde_json::{Map, Value, json};

pub const WIDTH: f32 = 280.;
/// The card's distance from the edges around it.
pub const GAP: f32 = 12.;
/// What stays free between the card and the conversation.
pub const CLEARANCE: f32 = 32.;
/// The narrowest conversation the card may stand beside.
const MIN_CHAT: f32 = 640.;
const PADDING: f32 = 48.;
pub const ROW: f32 = 32.;

/// The settings name, the title and whether it shows until the user chooses. The web app shares the names.
const ITEMS: [(&str, &str, bool); 11] = [
    ("environment", "Environment", true),
    ("workspace", "Local checkout or worktree", true),
    ("openIn", "Open in editor", true),
    ("scripts", "Project scripts", true),
    ("branch", "Branch and pull request", true),
    ("gitActions", "Git actions", false),
    ("repositories", "Repositories", true),
    ("changes", "Changes", true),
    ("lineage", "Lineage", true),
    ("sideChats", "Side chats", true),
    ("context", "Context window", false),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Block {
    Environment,
    Workspace,
    OpenIn,
    Scripts,
    Branch,
    Git,
    Repositories,
    Relationships,
    Context,
}

impl Block {
    const ALL: [(Block, &'static str); 9] = [
        (Block::Environment, "environment"),
        (Block::Workspace, "workspace"),
        (Block::OpenIn, "openIn"),
        (Block::Scripts, "scripts"),
        (Block::Branch, "branch"),
        (Block::Git, "git"),
        (Block::Repositories, "repositories"),
        (Block::Relationships, "relationships"),
        (Block::Context, "context"),
    ];

    /// Neighbours of one group share a section.
    pub fn group(self) -> usize {
        match self {
            Block::Environment | Block::Workspace | Block::OpenIn | Block::Scripts => 0,
            Block::Branch | Block::Git | Block::Repositories => 1,
            Block::Relationships => 2,
            Block::Context => 3,
        }
    }

    /// Kept when the window is too low for the whole card, tried in this order.
    pub fn fits(self, density: Density) -> bool {
        match density {
            Density::Full => true,
            Density::Compact => !matches!(self, Block::Environment | Block::Workspace | Block::Relationships),
            Density::Essential => matches!(self, Block::Scripts | Block::Branch | Block::Git | Block::Context),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Density {
    Full,
    Compact,
    Essential,
}

fn client(cx: &App) -> &Map<String, Value> {
    &crate::preferences::get(cx).client
}

pub fn shows(item: &str, cx: &App) -> bool {
    let chosen = |name: &str| client(cx).get("threadDetailsItems").and_then(|items| items.get(name)).and_then(Value::as_bool);
    // Split out of an older item, so they start as that one was set.
    let older = match item {
        "repositories" => chosen("gitActions"),
        "workspace" => chosen("environment"),
        "context" => client(cx).get("threadDetailsUsageEnabled").and_then(Value::as_bool),
        _ => None,
    };
    chosen(item).or(older).unwrap_or_else(|| ITEMS.iter().any(|(id, _, default)| *id == item && *default))
}

/// The blocks in the saved order. One it does not name follows its usual neighbour.
pub fn order(cx: &App) -> Vec<Block> {
    let saved = client(cx).get("threadDetailsOrder").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
    arrange(saved)
}

fn arrange<'a>(saved: impl Iterator<Item = &'a str>) -> Vec<Block> {
    let mut order: Vec<Block> = vec![];
    for block in saved.filter_map(|name| Block::ALL.iter().find(|(_, id)| *id == name)) {
        if !order.contains(&block.0) {
            order.push(block.0);
        }
    }
    for (index, (block, _)) in Block::ALL.iter().enumerate() {
        if order.contains(block) {
            continue;
        }
        let after = index.checked_sub(1).and_then(|before| order.iter().position(|held| *held == Block::ALL[before].0));
        order.insert(after.map_or(0, |at| at + 1), *block);
    }
    order
}

/// Chooses what the card shows.
pub fn menu(menu: PopupMenu, live: &Entity<Live>, cx: &App) -> PopupMenu {
    ITEMS.iter().fold(menu.label("Show in thread details"), |menu, (id, title, default)| {
        let (live, on) = (live.clone(), shows(id, cx));
        menu.item(PopupMenuItem::new(*title).checked(on).on_click(move |_, _, cx| {
            crate::preferences::change(&live, cx, |preferences| {
                let mut items = preferences.client.get("threadDetailsItems").and_then(Value::as_object).cloned().unwrap_or_default();
                // The item split out of this one keeps what it shows now.
                let split = match *id {
                    "gitActions" => Some("repositories"),
                    "environment" => Some("workspace"),
                    _ => None,
                };
                if let Some(split) = split.filter(|split| !items.contains_key(*split)) {
                    items.insert(split.into(), items.get(*id).cloned().unwrap_or(json!(true)));
                }
                if on != *default { items.insert((*id).into(), json!(!on)); } else { items.remove(*id); }
                preferences.client.insert("threadDetailsItems".into(), items.into());
            });
        }))
    })
}

/// Whether the card has room beside a conversation in an area this wide and high.
pub fn has_room(area: Size<Pixels>, scale: f32) -> bool {
    f32::from(area.width) - WIDTH * scale - GAP - CLEARANCE - PADDING >= MIN_CHAT && f32::from(area.height) - 2. * GAP >= 160.
}

/// How much the conversation gives up on its right, so that it stays clear of the card.
pub fn inset(width: Pixels, gutter: f32, scale: f32) -> Pixels {
    let beside = WIDTH * scale + GAP + CLEARANCE;
    px((crate::theme::CONTENT_WIDTH + 2. * beside - f32::from(width)).clamp(0., beside - gutter))
}

pub fn text(cx: &App) -> Hsla {
    cx.theme().foreground.opacity(0.8)
}

fn line(icon: impl Into<Icon>, label: SharedString, color: Hsla, cx: &App) -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .gap(px(10.))
        .text_size(rems(13. / 16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .child(icon.into().size_4().flex_none().text_color(cx.theme().muted_foreground))
        .child(div().flex_1().min_w_0().truncate().text_left().child(label))
}

fn chevron(cx: &App) -> Icon {
    Icon::new(IconName::ChevronDown).size_4().flex_none().text_color(cx.theme().muted_foreground)
}

/// A row to press. With `opens`, a chevron says that it leads to a menu.
pub fn button(id: impl Into<ElementId>, icon: impl Into<Icon>, label: impl Into<SharedString>, opens: bool, cx: &App) -> Button {
    let label = label.into();
    Button::new(id).ghost().w_full().h(px(ROW)).px(px(10.)).rounded(px(8.)).accessibility_label(label.clone()).child(line(icon, label, text(cx), cx).when(opens, |line| line.child(chevron(cx))))
}

/// The narrow half beside a row, which opens its menu.
pub fn more(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Button {
    Button::new(id).ghost().flex_none().w(px(ROW)).h(px(ROW)).px_0().rounded(px(8.)).accessibility_label(label).child(chevron(cx))
}

/// A row that only says something.
pub fn fact(id: impl Into<ElementId>, icon: impl Into<Icon>, label: impl Into<SharedString>, tip: impl Into<SharedString>, cx: &App) -> AnyElement {
    let tip = tip.into();
    line(icon, label.into(), cx.theme().muted_foreground, cx)
        .id(id)
        .role(Role::Label)
        .aria_label(tip.clone())
        .h(px(ROW))
        .px(px(10.))
        .tooltip(move |window, cx| component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
        .into_any_element()
}

/// Names a section, with a button at its end.
pub fn heading(title: &'static str, end: Option<AnyElement>, cx: &App) -> AnyElement {
    h_flex().h(px(ROW)).px(px(10.)).justify_between().text_size(rems(11. / 16.)).font_weight(FontWeight::MEDIUM).text_color(cx.theme().muted_foreground).child(title).children(end).into_any_element()
}

/// Sections of rows, with a line between them.
pub fn sections(blocks: Vec<(Block, Vec<AnyElement>)>, cx: &App) -> Vec<AnyElement> {
    let mut sections: Vec<(usize, Vec<AnyElement>)> = vec![];
    for (block, rows) in blocks.into_iter().filter(|(_, rows)| !rows.is_empty()) {
        match sections.last_mut().filter(|(group, _)| *group == block.group()) {
            Some((_, held)) => held.extend(rows),
            None => sections.push((block.group(), rows)),
        }
    }
    let border = cx.theme().border;
    sections.into_iter().enumerate().map(|(index, (_, rows))| v_flex().w_full().px_2().pt_2().pb(px(10.)).when(index > 0, |section| section.border_t_1().border_color(border)).children(rows).into_any_element()).collect()
}

#[cfg(test)]
mod tests {
    use super::{Block, CLEARANCE, GAP, MIN_CHAT, WIDTH, arrange, inset};
    use gpui_kit::px;

    #[test]
    fn a_block_missing_from_the_saved_order_follows_its_neighbour() {
        let order = arrange(["branch", "openIn", "gone", "openIn"].into_iter());
        assert_eq!(order[..2], [Block::Environment, Block::Workspace]);
        let at = |block| order.iter().position(|held| *held == block).unwrap();
        assert_eq!(at(Block::Git), at(Block::Branch) + 1);
        assert_eq!(at(Block::Scripts), at(Block::OpenIn) + 1);
        assert_eq!(order.len(), Block::ALL.len());
    }

    #[test]
    fn conversation_stays_clear_of_the_card() {
        for width in [1012., 1100., 1184., 1383., 1384., 2304.] {
            let inset = f32::from(inset(px(width), 32., 1.));
            let room = width - inset - 64.;
            let column = room.min(crate::theme::CONTENT_WIDTH);
            let right = 32. + (room + column) / 2.;
            assert!(right <= width - WIDTH - GAP - CLEARANCE + 0.01, "{width}: {right}");
            assert!(column >= MIN_CHAT, "{width}: {column}");
        }
    }
}
