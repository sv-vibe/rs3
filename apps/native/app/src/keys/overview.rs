//! All shortcuts in one place, grouped as in the web app's settings.
use super::{all, commands, rules::{COMMANDS, script}, rules as current, shortcuts};
use crate::palette::keycaps;
use gpui_kit::{component::{ActiveTheme as _, Sizable as _, WindowExt as _, button::Button, h_flex, v_flex}, *};
use std::cell::Cell;

const GROUPS: [(&str, &[&str]); 8] = [
    ("Navigation", &["navigation", "sidebar", "workspace", "rightPanel", "commandPalette", "filePicker", "projectSearch", "editor"]),
    ("Threads", &["thread", "chat", "pullRequest"]),
    ("Composer", &["composer", "modelPicker"]),
    ("Terminal", &["terminal"]),
    ("Preview & diff", &["preview", "diff"]),
    ("Appearance", &["theme", "appearance", "themeEditor"]),
    ("Project scripts", &["script"]),
    ("Other", &[]),
];

/// The commands this app has under their names in Settings, and the scripts with a shortcut.
fn rows(cx: &App) -> Vec<(usize, String, String)> {
    let known = all(cx).iter().filter_map(|command| COMMANDS.get(command.id.as_ref()).map(|name| (command.id.to_string(), name.to_string())));
    let scripts = current(cx).iter().filter_map(|rule| script(&rule.command).map(|id| (rule.command.clone(), format!("Run Script: {id}"))));
    let mut rows: Vec<_> = known
        .chain(scripts)
        .map(|(id, name)| {
            let prefix = id.split('.').next().unwrap_or("");
            let group = GROUPS.iter().position(|(_, prefixes)| prefixes.contains(&prefix)).unwrap_or(GROUPS.len() - 1);
            (group, name, id)
        })
        .collect();
    rows.sort_by_key(|(group, ..)| *group);
    rows.dedup();
    rows
}

pub fn open(window: &mut Window, cx: &mut App) {
    let (scroll, focus, starts) = (ScrollHandle::new(), cx.focus_handle(), Cell::new(true));
    window.open_dialog(cx, move |dialog, window, cx| {
        if starts.replace(false) {
            focus.focus(window, cx);
        }
        let colors = cx.theme().colors;
        let mut lines: Vec<AnyElement> = Vec::new();
        let mut last = None;
        for (at, (group, name, id)) in rows(cx).into_iter().enumerate() {
            if last.replace(group) != Some(group) {
                let title = GROUPS[group].0;
                lines.push(div().id(("shortcut-group", group)).role(Role::Heading).aria_level(3).aria_label(title).pt_3().pb_1().text_xs().font_weight(FontWeight::MEDIUM).text_color(colors.muted_foreground).child(title).into_any_element());
            }
            let keys = shortcuts(&id, cx);
            let spoken = if keys.is_empty() { "unassigned".to_owned() } else { keys.iter().map(|parts| parts.join("+")).collect::<Vec<_>>().join(" or ") };
            lines.push(
                h_flex()
                    .id(("shortcut", at))
                    .role(Role::ListItem)
                    .aria_label(format!("{name}: {spoken}"))
                    .justify_between()
                    .gap_4()
                    .py(px(5.))
                    .text_sm()
                    .child(div().min_w_0().truncate().child(name))
                    .child(if keys.is_empty() { div().text_xs().text_color(colors.muted_foreground).child("Unassigned").into_any_element() } else { h_flex().flex_none().gap_3().children(keys.iter().map(|parts| keycaps(parts, cx))).into_any_element() })
                    .into_any_element(),
            );
        }
        let room = (crate::titlebar::room(window).height * 0.8 - px(150.)).max(px(160.));
        dialog.title("Keyboard shortcuts").w(px(520.)).child(
            v_flex()
                .gap_3()
                .child(div().id("shortcuts").track_focus(&focus.clone().tab_stop(true)).on_key_down({
                    let scroll = scroll.clone();
                    move |event, window, _| {
                        let page = scroll.bounds().size.height * 0.9;
                        let by = match event.keystroke.key.as_str() {
                            "up" => px(-40.),
                            "down" => px(40.),
                            "pageup" => -page,
                            "pagedown" | "space" => page,
                            "home" => px(-100_000.),
                            "end" => px(100_000.),
                            _ => return,
                        };
                        let offset = scroll.offset();
                        scroll.set_offset(point(offset.x, (offset.y - by).clamp(-scroll.max_offset().y, px(0.))));
                        window.refresh();
                    }
                }).role(Role::List).aria_label("Keyboard shortcuts").max_h(room).overflow_y_scroll().track_scroll(&scroll).pr_2().children(lines))
                .child(
                    h_flex().justify_between().gap_3().text_xs().text_color(colors.muted_foreground).child("Shortcuts come from the server's keybindings.").child(
                        Button::new("edit-shortcuts").outline().small().label("Edit in settings").on_click(|_, window, cx| {
                            window.close_dialog(cx);
                            if let Some(shell) = commands::shell(window, cx) {
                                shell.update(cx, |shell, cx| shell.show_settings(crate::settings::Page::Keybindings, window, cx));
                            }
                        }),
                    ),
                ),
        )
    });
}
