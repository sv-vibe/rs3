//! The themes this client can draw with: the product's built-ins, the local server's published
//! themes, and this device's own copies.
use super::palette::{self, Palette};
use crate::theme::{self, Custom};
use gpui_kit::{App, Entity, component::ActiveTheme as _};
use serde_json::{Map, Value, json};
use std::sync::LazyLock;

const RESERVED: [&str; 13] = [
    "system", "light", "dark", "rs3-chat", "grove", "ocean", "ember", "iris", "rs3-chat-dark", "rs3-grove", "rs3-ocean", "rs3-ember", "rs3-iris",
];

/// Which card the user picked for a half of the look. Missing and null mean the product's own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    Standard,
    Builtin(String),
    Server(String),
    Own(String),
}

#[derive(Clone)]
pub struct Card {
    pub pick: Pick,
    pub title: String,
    /// The theme file the palette and previews read.
    pub theme: Value,
    pub has_css: bool,
    pub is_own: bool,
}

fn builtins() -> &'static [Value] {
    static ALL: LazyLock<Vec<Value>> = LazyLock::new(|| {
        let file: Value = serde_json::from_str(include_str!("themes.json")).expect("the bundled themes are JSON");
        file["themes"].as_array().cloned().unwrap_or_default()
    });
    &ALL
}

struct Published(Vec<Value>);
impl gpui_kit::Global for Published {}

fn reserved(id: &str) -> bool {
    RESERVED.contains(&id)
}

pub fn server(cx: &App) -> Vec<Value> {
    cx.try_global::<Published>().map(|held| held.0.clone()).unwrap_or_default()
}

pub fn set_server(themes: Vec<Value>, cx: &mut App) {
    let themes: Vec<Value> = themes.into_iter().filter(|theme| theme["id"].as_str().is_some_and(|id| !reserved(id))).collect();
    let is_same = cx.try_global::<Published>().is_some_and(|held| held.0 == themes);
    if is_same {
        return;
    }
    cx.set_global(Published(themes));
    apply_current(cx);
    cx.refresh_windows();
}

fn own_themes(client: &Map<String, Value>) -> Option<&Map<String, Value>> {
    client.get("nativeThemes").and_then(Value::as_object)
}

/// Reads a saved choice. A plain name is an own theme, as older versions saved it.
pub fn decode(value: Option<&Value>, client: &Map<String, Value>) -> Pick {
    let Some(name) = value.and_then(Value::as_str) else { return Pick::Standard };
    if own_themes(client).is_some_and(|themes| themes.contains_key(name)) {
        return Pick::Own(name.to_owned());
    }
    if let Some(id) = name.strip_prefix("builtin:") {
        return Pick::Builtin(id.to_owned());
    }
    if let Some(id) = name.strip_prefix("server:") {
        return Pick::Server(id.to_owned());
    }
    Pick::Own(name.to_owned())
}

pub fn encode(pick: &Pick) -> Option<String> {
    match pick {
        Pick::Standard => None,
        Pick::Builtin(id) => Some(format!("builtin:{id}")),
        Pick::Server(id) => Some(format!("server:{id}")),
        Pick::Own(name) => Some(name.clone()),
    }
}

fn theme_for<'a>(pick: &Pick, client: &'a Map<String, Value>, server: &'a [Value]) -> Option<&'a Value> {
    match pick {
        Pick::Standard => None,
        Pick::Builtin(id) => builtins().iter().find(|theme| theme["id"].as_str() == Some(id)),
        Pick::Server(id) => server.iter().find(|theme| theme["id"].as_str() == Some(id)),
        Pick::Own(name) => own_themes(client)?.get(name),
    }
}

/// The palette a saved choice names, or none when it is standard or no longer exists.
pub fn palette_of(pick: &Pick, dark: bool, client: &Map<String, Value>, cx: &App) -> Option<Palette> {
    let published = server(cx);
    let theme = theme_for(pick, client, &published)?;
    Palette::read(theme, dark)
}

/// The number of halves a pick has: light and/or dark.
pub fn has_half(pick: &Pick, dark: bool, client: &Map<String, Value>, cx: &App) -> bool {
    if *pick == Pick::Standard {
        return true;
    }
    palette_of(pick, dark, client, cx).is_some()
}

pub fn apply_client(client: &Map<String, Value>, cx: &mut App) {
    let (light, dark) = {
        let (light_pick, dark_pick) = (decode(client.get("nativeThemeLight"), client), decode(client.get("nativeThemeDark"), client));
        (palette_of(&light_pick, false, client, cx), palette_of(&dark_pick, true, client, cx))
    };
    theme::customize(Custom { light, dark }, cx);
}

pub fn apply_current(cx: &mut App) {
    let client = crate::preferences::get(cx).client.clone();
    apply_client(&client, cx);
}

fn clean_name(title: &str) -> String {
    let name = title.trim().chars().take(48).collect::<String>();
    if name.is_empty() { "My theme".into() } else { name }
}

/// A built-in, server or own theme as a theme file for editing.
pub fn as_file(theme: &Value, name: &str) -> Value {
    let mut file = Map::new();
    file.insert("version".into(), json!(1));
    file.insert("name".into(), json!(clean_name(name)));
    file.insert("appearance".into(), theme["appearance"].clone());
    for seed in ["canvas", "accent"] {
        if theme[seed].is_string() {
            file.insert(seed.into(), theme[seed].clone());
        }
    }
    let known = |colors: &Map<String, Value>| -> Value {
        Value::Object(colors.iter().filter(|(role, value)| palette::known_role(role) && value.as_str().and_then(palette::color).is_some()).map(|(role, value)| (role.clone(), value.clone())).collect())
    };
    file.insert("colors".into(), theme["colors"].as_object().map(known).unwrap_or_else(|| json!({})));
    if let Some(variants) = theme["variants"].as_object() {
        let kept: Map<String, Value> = variants.iter().filter(|(mode, colors)| matches!(mode.as_str(), "light" | "dark") && colors.is_object()).map(|(mode, colors)| (mode.clone(), known(colors.as_object().unwrap()))).collect();
        if !kept.is_empty() {
            file.insert("variants".into(), Value::Object(kept));
        }
    }
    Value::Object(file)
}

/// The cards of Settings > Appearance > Themes, in the web app's order.
pub fn cards(client: &Map<String, Value>, cx: &App) -> Vec<Card> {
    let mut all = vec![Card { pick: Pick::Standard, title: "rs3".into(), theme: Value::Null, has_css: false, is_own: false }];
    for theme in builtins() {
        if let Some(id) = theme["id"].as_str() {
            all.push(Card {
                pick: Pick::Builtin(id.to_owned()),
                title: theme["name"].as_str().unwrap_or(id).to_owned(),
                theme: theme.clone(),
                has_css: false,
                is_own: false,
            });
        }
    }
    for theme in server(cx) {
        if let Some(id) = theme["id"].as_str() {
            all.push(Card {
                pick: Pick::Server(id.to_owned()),
                title: theme["name"].as_str().unwrap_or(id).to_owned(),
                has_css: theme["css"].as_str().is_some_and(|css| !css.is_empty()),
                theme,
                is_own: false,
            });
        }
    }
    for (name, theme) in own_themes(client).into_iter().flatten() {
        all.push(Card { pick: Pick::Own(name.clone()), title: name.clone(), theme: theme.clone(), has_css: false, is_own: true });
    }
    all
}

/// The theme id a server's default setting names, once this client can draw it.
pub fn resolve_default(id: &str, client: &Map<String, Value>, cx: &App) -> Option<Pick> {
    if id.is_empty() {
        return Some(Pick::Standard);
    }
    let normal = match id {
        "rs3-chat-dark" => "rs3-chat",
        "rs3-grove" => "grove",
        "rs3-ocean" => "ocean",
        "rs3-ember" => "ember",
        "rs3-iris" => "iris",
        other => other,
    };
    if builtins().iter().any(|theme| theme["id"].as_str() == Some(normal)) {
        return Some(Pick::Builtin(normal.to_owned()));
    }
    if server(cx).iter().any(|theme| theme["id"].as_str() == Some(normal)) {
        return Some(Pick::Server(normal.to_owned()));
    }
    own_themes(client).filter(|themes| themes.contains_key(normal)).map(|_| Pick::Own(normal.to_owned()))
}

pub fn template(cx: &App) -> Value {
    palette::template(cx.theme())
}

fn set_choices(live: &Entity<crate::live::Live>, cx: &mut App, changes: Vec<(&'static str, Option<String>)>) {
    crate::preferences::change(live, cx, |preferences| {
        for (key, value) in &changes {
            match value {
                Some(value) => {
                    preferences.client.insert((*key).into(), json!(value));
                }
                None => {
                    preferences.client.remove(*key);
                }
            }
        }
    });
}

/// Chooses a theme for one half, as clicking its preview does.
pub fn choose_half(live: &Entity<crate::live::Live>, cx: &mut App, dark: bool, pick: &Pick) {
    let key = if dark { "nativeThemeDark" } else { "nativeThemeLight" };
    set_choices(live, cx, vec![(key, encode(pick))]);
}

/// Chooses a whole theme: both halves when it has both, otherwise the one it has.
pub fn choose(live: &Entity<crate::live::Live>, cx: &mut App, pick: &Pick) {
    let client = crate::preferences::get(cx).client.clone();
    match pick {
        Pick::Standard => set_choices(live, cx, vec![("nativeThemeLight", None), ("nativeThemeDark", None)]),
        _ => {
            let (light, dark) = (palette_of(pick, false, &client, cx).is_some(), palette_of(pick, true, &client, cx).is_some());
            if light && dark {
                let encoded = encode(pick);
                set_choices(live, cx, vec![("nativeThemeLight", encoded.clone()), ("nativeThemeDark", encoded)]);
            } else if light {
                choose_half(live, cx, false, pick);
            } else if dark {
                choose_half(live, cx, true, pick);
            }
        }
    }
}

/// Applies a theme's default choice once, for the environment it came from.
pub fn save_defaults(live: &mut crate::live::Live, cx: &mut App, next: rs3_core::store::Preferences) {
    let before = crate::preferences::get(cx);
    let keys = [
        ("nativeThemeLight", before.client.get("nativeThemeLight") != next.client.get("nativeThemeLight")),
        ("nativeThemeDark", before.client.get("nativeThemeDark") != next.client.get("nativeThemeDark")),
        ("nativeDefaultThemeApplied", before.client.get("nativeDefaultThemeApplied") != next.client.get("nativeDefaultThemeApplied")),
        ("nativeDefaultAppearanceApplied", before.client.get("nativeDefaultAppearanceApplied") != next.client.get("nativeDefaultAppearanceApplied")),
    ];
    let mode_changed = before.theme != next.theme;
    if keys.iter().all(|(_, changed)| !changed) && !mode_changed {
        return;
    }
    let client = next.client.clone();
    let theme = next.theme;
    let keys_owned: Vec<&'static str> = keys.iter().filter(|(_, changed)| *changed).map(|(key, _)| *key).collect();
    live.remember(move |preferences| {
        for key in keys_owned {
            match client.get(key) {
                Some(value) if !value.is_null() => {
                    preferences.client.insert(key.into(), value.clone());
                }
                _ => {
                    preferences.client.remove(key);
                }
            }
        }
        preferences.theme = theme;
    });
    crate::preferences::apply(next, cx);
}

pub fn duplicate(card: &Card, cx: &App) -> Value {
    let name = format!("{} copy", card.title);
    match card.pick {
        Pick::Standard => as_file(&template(cx), &name),
        _ => as_file(&card.theme, &name),
    }
}

pub fn saved_themes(client: &Map<String, Value>) -> Vec<(String, Value)> {
    own_themes(client).map(|themes| themes.iter().map(|(name, theme)| (name.clone(), theme.clone())).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_themes_read_for_both_halves() {
        for theme in builtins() {
            let id = theme["id"].as_str().unwrap();
            for dark in [false, true] {
                let palette = Palette::read(theme, dark).unwrap_or_else(|| panic!("{id} has no {} half", if dark { "dark" } else { "light" }));
                for role in ["canvas", "surface", "text", "textMuted", "border", "accent", "accentForeground", "sidebar", "sidebarForeground", "sidebarMutedForeground", "messageSurface", "codeBackground"] {
                    assert!(palette.get(role).is_some(), "{id} is missing {role}");
                }
            }
            assert!(super::super::palette::check(&as_file(theme, "Copy")).is_ok(), "{id} cannot be duplicated");
        }
    }

    #[test]
    fn older_own_choices_do_not_collide_with_builtins() {
        let mut client = Map::new();
        client.insert("nativeThemes".into(), json!({ "grove": { "appearance": "light", "colors": {} }, "Grove": { "appearance": "light", "colors": {} } }));
        assert_eq!(decode(Some(&json!("grove")), &client), Pick::Own("grove".into()));
        assert_eq!(decode(Some(&json!("Grove")), &client), Pick::Own("Grove".into()));
        assert_eq!(decode(Some(&json!("builtin:grove")), &client), Pick::Builtin("grove".into()));
        assert_eq!(decode(None, &client), Pick::Standard);
        assert_eq!(encode(&Pick::Builtin("grove".into())).as_deref(), Some("builtin:grove"));
        assert_eq!(encode(&Pick::Own("Grove".into())).as_deref(), Some("Grove"));
    }

    #[test]
    fn seeded_server_theme_needs_only_canvas_and_accent() {
        let theme = json!({ "appearance": "dark", "canvas": "#1a1b26", "accent": "#7aa2f7" });
        assert!(Palette::read(&theme, true).is_some());
        assert!(Palette::read(&theme, false).is_none());
        let file = as_file(&theme, "Nightfall copy");
        assert!(super::super::palette::check(&file).is_ok());
    }
}
