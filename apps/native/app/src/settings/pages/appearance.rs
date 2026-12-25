//! This device's look: light or dark, its colours, and text sizes.
use crate::{
    live::Notice,
    settings::{
        Settings,
        dialogs::{Ask, Kind, ask, confirm},
        palette::{self, Palette},
        look::Sizes as _,
        rows::{number, page_width, plain_section},
        table::Setting,
        themes::{self, Pick},
    },
    theme,
};
use super::previews::{Paint, circle, wireframe};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Colorize as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::{settings::Object, store::Theme as Preference};
use serde_json::{Value, json};

const SCHEMES: [(Preference, &str); 3] = [(Preference::System, "System"), (Preference::Light, "Light"), (Preference::Dark, "Dark")];

/// The theme a half is drawn with, if it is not the product's own.
fn half(this: &Settings, dark: bool, cx: &App) -> Option<Palette> {
    let client = &this.hub.read(cx).client;
    themes::palette_of(&chosen(this, dark, cx), dark, client, cx)
}

pub fn scheme(this: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let colors = cx.theme().colors;
    let current = theme::preferred(cx);
    let (light, dark) = (Paint::new(half(this, false, cx).as_ref(), false), Paint::new(half(this, true, cx).as_ref(), true));
    let width = ((page_width(window).min(848.) - 24.) / 3.).floor();
    let cards = SCHEMES.iter().map(|(preference, name)| {
        let is_chosen = *preference == current;
        let looks = match preference {
            Preference::System => vec![light, dark],
            Preference::Light => vec![light],
            Preference::Dark => vec![dark],
        };
        let live = this.hub.read(cx).live.clone();
        v_flex()
            .id(*name)
            .role(Role::RadioButton)
            .aria_label(*name)
            .aria_toggled(if is_chosen { accesskit::Toggled::True } else { accesskit::Toggled::False })
            .focusable()
            .tab_index(0)
            .w(px(width))
            .p(px(if is_chosen { 7. } else { 8. }))
            .gap(px(6.))
            .items_center()
            .rounded(px(12.))
            .map(|card| if is_chosen { card.border_2().border_color(colors.ring) } else { card.border_1().border_color(colors.border.opacity(0.7)).bg(colors.popover.opacity(0.4)).hover(|card| card.bg(colors.accent)) })
            .focus_visible(|card| card.border_color(colors.ring))
            .cursor_pointer()
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(if is_chosen { colors.foreground } else { colors.muted_foreground })
            .on_click(move |_, _, cx| crate::preferences::change(&live, cx, |choices| choices.theme = *preference))
            .child(wireframe(&looks, width - 18., cx))
            .child(*name)
    });
    let cards = h_flex().id("schemes").role(Role::RadioGroup).aria_label("Color scheme").w_full().gap_3().children(cards.collect::<Vec<_>>());
    plain_section("Color scheme", None, cards.into_any_element())
}

/// Shows the saved sizes and colours.
pub fn apply(client: &Object, cx: &mut App) {
    themes::apply_client(client, cx);
}

pub fn show(this: &Settings, cx: &mut App) {
    let client = this.hub.read(cx).client.clone();
    apply(&client, cx);
}

pub fn font_size(this: &mut Settings, setting: &Setting, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let key = setting.key;
    let saved = this.hub.read(cx).client(key).as_f64().unwrap_or(16.).round().to_string();
    let limits = if key == "fontSizeCode" { (10, 18) } else { (12, 20) };
    let field = number(this, key, &saved, limits, move |this, size, cx| {
        this.fields.remove(key);
        let changes: Object = [(key.to_owned(), json!(size))].into_iter().collect();
        this.hub.update(cx, |hub, cx| hub.save_client(changes, cx));
        show(this, cx);
    }, false, format!("{} in pixels", setting.title), window, cx);
    h_flex().gap_2().child(field).child(div().text_xs().text_color(cx.theme().colors.muted_foreground).child("px")).into_any_element()
}

/// The saved themes of this device, by name.
fn saved(this: &Settings, cx: &App) -> Vec<(String, Value)> {
    themes::saved_themes(&this.hub.read(cx).client)
}

fn store(this: &mut Settings, themes: Vec<(String, Value)>, light: Option<String>, dark: Option<String>, cx: &mut Context<Settings>) {
    let changes: Object = [
        ("nativeThemes".to_owned(), Value::Object(themes.into_iter().collect())),
        ("nativeThemeLight".to_owned(), json!(light)),
        ("nativeThemeDark".to_owned(), json!(dark)),
    ]
    .into_iter()
    .collect();
    this.hub.update(cx, |hub, cx| hub.save_client(changes, cx));
    show(this, cx);
}

fn chosen(this: &Settings, dark: bool, cx: &App) -> Pick {
    let client = &this.hub.read(cx).client;
    themes::decode(client.get(if dark { "nativeThemeDark" } else { "nativeThemeLight" }), client)
}

pub fn themes(this: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let colors = cx.theme().colors;
    let columns = if page_width(window) < 560. { 2. } else { 3. };
    let width = ((page_width(window).min(848.) - 8. * (columns - 1.)) / columns).floor();
    let client = this.hub.read(cx).client.clone();
    let current = (chosen(this, false, cx), chosen(this, true, cx));
    let cards: Vec<AnyElement> = themes::cards(&client, cx).into_iter().map(|card| {
        let title = card.title.clone();
        let id = match &card.pick {
            Pick::Standard => "standard".to_owned(),
            Pick::Builtin(id) => format!("builtin-{id}"),
            Pick::Server(id) => format!("server-{id}"),
            Pick::Own(name) => format!("own-{name}"),
        };
        let pick = card.pick.clone();
        let circles: Vec<AnyElement> = [(false, "light"), (true, "dark")].into_iter().filter_map(|(dark, half)| {
            if !themes::has_half(&card.pick, dark, &client, cx) {
                return None;
            }
            let palette = if card.pick == Pick::Standard { None } else { Palette::read(&card.theme, dark) };
            let is_chosen = (current.0 == pick && !dark) || (current.1 == pick && dark);
            let (view, pick) = (cx.entity(), pick.clone());
            let label = format!("Use {title} for {half} mode");
            Some(circle(format!("{id}-{half}"), label, Paint::new(palette.as_ref(), dark), dark, is_chosen, move |_, cx| {
                view.update(cx, |this, cx| {
                    let (other, all) = (chosen(this, !dark, cx), saved(this, cx));
                    let (light, night) = if dark { (themes::encode(&other), themes::encode(&pick)) } else { (themes::encode(&pick), themes::encode(&other)) };
                    store(this, all, light, night, cx);
                });
            }, cx))
        }).collect();
        let small = |id: &'static str, icon: IconName, what: &'static str| Button::new(id).ghost().small().icon(icon).tooltip(what).accessibility_label(format!("{what}: {title}"));
        let source = themes::duplicate(&card, cx);
        let mut actions = h_flex()
            .gap(px(2.))
            .child(small("duplicate", IconName::Copy, "Duplicate theme").on_click(cx.listener(move |_, _, window, cx| edit(None, source.clone(), window, cx))));
        if card.is_own && let Pick::Own(name) = card.pick.clone() {
            let (changed, theme, gone) = (name.clone(), card.theme.clone(), name);
            actions = actions
                .child(small("edit", IconName::Pencil, "Edit theme").on_click(cx.listener(move |_, _, window, cx| edit(Some(changed.clone()), theme.clone(), window, cx))))
                .child(small("remove", IconName::Trash, "Remove theme").on_click(cx.listener(move |_, _, window, cx| {
                    let (view, name) = (cx.entity(), gone.clone());
                    confirm(format!("Delete the theme {name}?"), "It is removed from this device. This cannot be undone.", "Delete", move |_, cx| view.update(cx, |this, cx| {
                        let left = saved(this, cx).into_iter().filter(|(held, _)| *held != name).collect();
                        let keep = |pick: Pick| if pick == Pick::Own(name.clone()) { Pick::Standard } else { pick };
                        let (light, dark) = (themes::encode(&keep(chosen(this, false, cx))), themes::encode(&keep(chosen(this, true, cx))));
                        store(this, left, light, dark, cx);
                    }), window, cx);
                })));
        }
        v_flex()
            .id(ElementId::Name(format!("theme-{id}").into()))
            .role(Role::Group)
            .aria_label(title.clone())
            .w(px(width))
            .rounded(px(12.))
            .border_1()
            .border_color(colors.border.opacity(0.7))
            .bg(colors.popover.opacity(0.6))
            .child(h_flex().h(px(78.)).pt(px(8.)).gap(px(10.)).justify_center().children(circles))
            .child(h_flex().px_3().pb_3().pt_2().gap_2().child(div().flex_1().min_w_0().truncate().text_sm().font_weight(FontWeight::MEDIUM).child(title.clone())).child(actions))
            .when(card.has_css, |card| card.child(div().px_3().pb_3().text_xs().text_color(colors.muted_foreground).child("Only its colors are used.")))
            .into_any_element()
    }).collect();
    let create = Button::new("new-theme").outline().xs().icon(IconName::Paintbrush).label("Create theme").on_click(cx.listener(|_, _, window, cx| edit(None, palette::template(cx.theme()), window, cx)));
    let add = Button::new("import-theme").outline().xs().icon(IconName::Plus).label("Add theme").tooltip("Import a theme file").on_click(cx.listener(|_, _, window, cx| import(window, cx)));
    plain_section("Themes", Some(h_flex().gap_2().child(create).child(add).into_any_element()), div().w_full().flex().flex_wrap().gap_2().children(cards).into_any_element())
}

fn import(window: &mut Window, cx: &mut Context<Settings>) {
    let files = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Import".into()) });
    cx.spawn_in(window, async move |this, cx| {
        let paths = match files.await {
            Ok(Ok(Some(paths))) => paths,
            Ok(Ok(None)) => return,
            _ => {
                let _ = this.update(cx, |this, cx| this.tell(Notice::failed("Could not import the theme", "The file picker is unavailable. Choose New theme to paste the file’s JSON."), cx));
                return;
            }
        };
        let Some(path) = paths.into_iter().next() else { return };
        let read = cx.background_spawn(async move {
            let too_large = std::fs::metadata(&path).is_ok_and(|file| file.len() > 1024 * 1024);
            let text = if too_large { Err("The file is too large for a theme.".to_owned()) } else { std::fs::read_to_string(&path).map_err(|error| error.to_string()) };
            (path.file_stem().map(|name| name.to_string_lossy().into_owned()).unwrap_or("Imported".into()), text)
        });
        let (name, text) = read.await;
        let _ = this.update_in(cx, |this, window, cx| match text.and_then(|text| parse(&text)).map(|theme| with_name(theme, &name)).and_then(|theme| palette::check(&theme).map(|()| theme)) {
            Ok(theme) => edit(None, theme, window, cx),
            Err(why) => this.tell(Notice::failed("Could not import the theme", why), cx),
        });
    })
    .detach();
}

fn with_name(mut theme: Value, name: &str) -> Value {
    if theme["name"].as_str().is_none_or(|name| name.trim().is_empty()) {
        theme["name"] = name.into();
    }
    theme
}

fn parse(text: &str) -> Result<Value, String> {
    serde_json::from_str(text).map_err(|error| format!("The file is not valid JSON: {error}"))
}

/// Shows a theme's text to change. Saving it applies it to the halves it has colours for.
fn edit(old: Option<String>, theme: Value, window: &mut Window, cx: &mut Context<Settings>) {
    let name = old.clone().unwrap_or_else(|| theme["name"].as_str().unwrap_or("My theme").to_owned());
    let mut body = theme;
    if let Some(fields) = body.as_object_mut() {
        fields.remove("name");
    }
    let text = serde_json::to_string_pretty(&body).unwrap_or_default();
    let view = cx.entity();
    let mut asks = vec![Ask::new("Name", name, Kind::Line)];
    let mut roles = Vec::new();
    for (role, value) in body["colors"].as_object().into_iter().flatten() {
        if let Some(color) = value.as_str().and_then(palette::color) {
            roles.push((role.clone(), color.to_hex()));
            asks.push(Ask::new(role.clone(), "", Kind::Color(color)));
        }
    }
    asks.push(Ask::new("Theme JSON", text, Kind::Lines).hint(format!("Changes in the color pickers override the corresponding JSON values. Available colors include {}.", palette::roles())));
    ask(if old.is_some() { "Edit theme" } else { "New theme" }, "", "Save", asks, move |given, _, cx| {
        let name = given[0].text().to_owned();
        if name.is_empty() {
            return Err("Enter a name.".into());
        }
        let mut theme = parse(given[roles.len() + 1].text())?;
        if let Some(colors) = theme["colors"].as_object_mut() {
            for ((role, before), next) in roles.iter().zip(&given[1..]) {
                if next.text().is_empty() {
                    colors.remove(role);
                } else if next.text() != before {
                    colors.insert(role.clone(), next.text().into());
                }
            }
        }
        if let Some(fields) = theme.as_object_mut() {
            fields.insert("name".into(), name.clone().into());
        }
        palette::check(&theme)?;
        view.update(cx, |this, cx| {
            let mut all = saved(this, cx);
            if Some(&name) != old.as_ref() && all.iter().any(|(held, _)| *held == name) {
                return Err(format!("A theme named {name} already exists."));
            }
            all.retain(|(held, _)| Some(held) != old.as_ref() && *held != name);
            all.push((name.clone(), theme.clone()));
            let half = |dark: bool, cx: &App| {
                let current = chosen(this, dark, cx);
                let was_this = old.as_ref().is_some_and(|old| current == Pick::Own(old.clone()));
                let pick = if Palette::read(&theme, dark).is_some() && (was_this || old.is_none()) {
                    Pick::Own(name.clone())
                } else if was_this {
                    Pick::Standard
                } else {
                    current
                };
                themes::encode(&pick)
            };
            let (light, dark) = (half(false, cx), half(true, cx));
            store(this, all, light, dark, cx);
            Ok(Task::ready(Ok(())))
        })
    }, window, cx);
}
