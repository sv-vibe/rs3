//! The palette's theme commands, as `CommandPaletteThemeItems.tsx`.
use super::{Command, add};
use crate::{
    palette::{
        Intent, items,
        rows::{Group, Item},
    },
    preferences,
    settings::themes::{self, Pick},
};
use gpui_kit::{assets::IconName, component::ActiveTheme as _, *};

pub(super) fn register(cx: &mut App) {
    add(
        Command::new("theme.select", "Change theme", IconName::Palette, |window, cx| {
            items::with_shell(window, cx, |shell, window, cx| shell.open_palette(Intent::Themes, window, cx));
        })
        .words(&["change theme", "appearance", "colors", "palette"])
        .menu(|_, cx| vec![Group::new("themes", "Change theme", theme_rows(cx))]),
        cx,
    );
}

fn theme_rows(cx: &App) -> Vec<Item> {
    let client = &preferences::get(cx).client;
    let dark = cx.theme().is_dark();
    let current = themes::decode(client.get(if dark { "nativeThemeDark" } else { "nativeThemeLight" }), client);
    themes::cards(client, cx)
        .into_iter()
        .map(|card| {
            let (light, night) = (themes::has_half(&card.pick, false, client, cx), themes::has_half(&card.pick, true, client, cx));
            let description = match (light, night) {
                (true, false) => Some("For light mode"),
                (false, true) => Some("For dark mode"),
                _ => None,
            };
            let value = match &card.pick {
                Pick::Standard => "theme:standard".to_owned(),
                Pick::Builtin(id) => format!("theme:palette:{id}"),
                Pick::Server(id) => format!("theme:server:{id}"),
                Pick::Own(name) => format!("theme:own:{name}"),
            };
            let pick = card.pick.clone();
            let title: SharedString = card.title.into();
            let mut item = Item::run(value, title, IconName::Palette, &["theme", "appearance"], move |window, cx| {
                items::with_shell(window, cx, |shell, _, cx| themes::choose(&shell.live, cx, &pick));
            });
            item.is_current = card.pick == current;
            if let Some(description) = description {
                item = item.described(description, false);
            }
            item
        })
        .collect()
}
