//! Snooze options, and going back to this device's defaults.
use crate::settings::{
    Settings,
    dialogs::{Ask, Kind, ask, confirm},
    table::{SETTINGS, Setting, Where},
};
use crate::settings::look::{Sizes as _};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    *,
};
use rs3_core::settings::{Object, contract, same};
use serde_json::{Value, json};

const DAYS: [(&str, &str); 9] = [("today", "Today"), ("tomorrow", "Tomorrow"), ("monday", "Monday"), ("tuesday", "Tuesday"), ("wednesday", "Wednesday"), ("thursday", "Thursday"), ("friday", "Friday"), ("saturday", "Saturday"), ("sunday", "Sunday")];

fn describe(preset: &Value) -> String {
    if preset["kind"] == "after" {
        let minutes = preset["minutes"].as_i64().unwrap_or_default();
        let (count, unit) = if minutes % 1440 == 0 { (minutes / 1440, "day") } else if minutes % 60 == 0 { (minutes / 60, "hour") } else { (minutes, "minute") };
        return format!("In {count} {unit}{}", if count == 1 { "" } else { "s" });
    }
    let day = DAYS.iter().find(|(day, _)| preset["day"] == *day).map_or("Later", |(_, name)| name);
    format!("{day}, {}", preset["time"].as_str().unwrap_or_default())
}

pub fn snooze(this: &mut Settings, setting: &Setting, _: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let shown = this.shown(setting, cx);
    let locked = shown.lock.is_some();
    let presets = if shown.is_mixed { vec![] } else { shown.value.as_array().cloned().unwrap_or_default() };
    let setting = SETTINGS.iter().find(|held| held.key == setting.key).expect("this row's own entry");
    let muted = cx.theme().colors.muted_foreground;
    let rows: Vec<AnyElement> = presets
        .iter()
        .enumerate()
        .map(|(index, preset)| {
            let name = describe(preset);
            let left: Vec<Value> = presets.iter().enumerate().filter(|(at, _)| *at != index).map(|(_, preset)| preset.clone()).collect();
            h_flex()
                .id(("preset", index))
                .role(Role::ListItem)
                .aria_label(name.clone())
                .gap_1()
                .text_sm()
                .child(div().flex_1().child(name.clone()))
                .child(Button::new("remove").ghost().xsmall().icon(IconName::X).disabled(locked).accessibility_label(format!("Remove snooze option {name}")).tooltip("Remove").on_click(cx.listener(move |this, _, _, cx| this.set(setting, json!(left), cx))))
                .into_any_element()
        })
        .collect();
    let note = if shown.is_mixed { Some("Mixed") } else if rows.is_empty() { Some("Menus offer only Custom…") } else { None };
    let held = presets.clone();
    v_flex()
        .w_full()
        .gap_0p5()
        .children(rows)
        .children(note.map(|note| div().text_xs().text_color(muted).child(note)))
        .child(h_flex().child(Button::new("add-snooze").outline().xs().mt_1().icon(IconName::Plus).label("Add option").disabled(locked).on_click(cx.listener(move |_, _, window, cx| add(setting, held.clone(), window, cx)))))
        .into_any_element()
}

fn add(setting: &'static Setting, held: Vec<Value>, window: &mut Window, cx: &mut Context<Settings>) {
    let view = cx.entity();
    let mut names: Vec<SharedString> = vec!["In".into()];
    names.extend(DAYS.iter().map(|(_, name)| SharedString::from(*name)));
    let asks = vec![
        Ask::new("When", "", Kind::Choice(names, 0)),
        Ask::new("Amount", "2", Kind::Line).only(0, 0),
        Ask::new("Unit", "", Kind::Choice(vec!["Minutes".into(), "Hours".into(), "Days".into()], 1)).only(0, 0),
        Ask::new("Time", "09:00", Kind::Line).hint("24-hour time, such as 18:30. For the days above."),
    ];
    ask("Add snooze option", "", "Add", asks, move |given, _, cx| {
        let preset = match given[0].choice() {
            0 => {
                let amount: i64 = given[1].text().parse().map_err(|_| "Enter a whole number.".to_owned())?;
                let minutes = amount * [1, 60, 1440][given[2].choice()];
                if !(1..=525_600).contains(&minutes) {
                    return Err("Pick a time between a minute and a year.".into());
                }
                json!({ "kind": "after", "minutes": minutes })
            }
            day => json!({ "kind": "at", "day": DAYS[day - 1].0, "time": time_of_day(given[3].text()).ok_or("Enter a time as HH:MM.")? }),
        };
        if held.contains(&preset) {
            return Err("That option is already in the list.".into());
        }
        let mut next = held.clone();
        next.push(preset);
        view.update(cx, |this, cx| this.set(setting, json!(next), cx));
        Ok(Task::ready(Ok(())))
    }, window, cx);
}

/// Reads `9:05` or `09:05` and writes the latter.
pub fn time_of_day(text: &str) -> Option<String> {
    let (hour, minute) = text.trim().split_once(':')?;
    let is_number = |part: &str, limit: u32| part.len() <= 2 && part.chars().all(|c| c.is_ascii_digit()) && part.parse::<u32>().is_ok_and(|value| value < limit);
    (is_number(hour, 24) && is_number(minute, 60) && minute.len() == 2).then(|| format!("{hour:0>2}:{minute}"))
}

/// Puts this device's own settings back, after naming them.
pub fn restore_defaults(this: &mut Settings, cx: &mut Context<Settings>) -> AnyElement {
    let hub = this.hub.read(cx);
    let changed: Vec<&'static Setting> = SETTINGS.iter().filter(|setting| setting.place == Where::Device && setting.is_read() && !contract().default(setting.key).is_null() && !same(&hub.client(setting.key), contract().default(setting.key))).collect();
    let is_unchanged = changed.is_empty();
    Button::new("restore-defaults")
        .ghost()
        .xs()
        .text_color(cx.theme().colors.muted_foreground)
        .icon(IconName::RotateCcw)
        .label("Restore device defaults")
        .disabled(is_unchanged)
        .on_click(cx.listener(move |_, _, window, cx| {
            let names: Vec<&str> = changed.iter().map(|setting| setting.title).collect();
            let defaults: Object = changed.iter().map(|setting| (setting.key.to_owned(), contract().default(setting.key).clone())).collect();
            let view = cx.entity();
            confirm("Restore default settings?", format!("This will reset: {}.", names.join(", ")), "Restore", move |_, cx| {
                let defaults = defaults.clone();
                view.update(cx, |this, cx| {
                    this.hub.update(cx, |hub, cx| hub.save_client(defaults, cx));
                    super::appearance::show(this, cx);
                });
            }, window, cx);
        }))
        .into_any_element()
}
