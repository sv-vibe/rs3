//! The product's colours, sizes and fonts, from `apps/web/src/index.css`, applied to gpui-kit's theme.
use gpui_kit::{
    App, Global, Hsla, Rgba, SharedString,
    component::{ActiveTheme as _, Theme, ThemeMode, highlighter::HighlightTheme},
    hsla, px, rgb, rgba,
};
use crate::settings::palette::Palette;
use rs3_core::store::Theme as Preference;
use serde_json::json;
use std::{borrow::Cow, sync::{Arc, LazyLock}};

pub const CONTENT_WIDTH: f32 = 736.;
pub const SIDEBAR_WIDTH: f32 = 256.;
pub const TOPBAR_HEIGHT: f32 = 52.;

/// Colours the views need that gpui-kit's theme has no name for.
#[derive(Clone, Copy)]
pub struct Look {
    pub prose: Hsla,
    pub message: Hsla,
    pub code: Hsla,
    pub code_border: Hsla,
    pub chip: Hsla,
    pub quote: Hsla,
    pub link: Hsla,
    pub selection: Hsla,
    pub composer: Hsla,
    pub composer_border: Hsla,
    pub row_active_border: Hsla,
    pub sidebar_muted: Hsla,
}

impl Global for Look {}

fn drawn(svg: String) -> Arc<gpui_kit::Image> {
    Arc::new(gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Svg, svg.into_bytes()))
}

/// The product's name as drawn on the web, from `Rs3Wordmark.tsx`.
pub fn wordmark(cx: &App) -> Arc<gpui_kit::Image> {
    const PATHS: &str = "M0 88V49Q0 24 24 24H39V41H27Q19 41 19 50V88Z M45 88V72H74Q79 72 79 68Q79 65 74 64L61 61Q44 58 44 43Q44 24 65 24H97L88 40H66Q62 40 62 43Q62 46 67 47L80 50Q98 54 98 68Q98 88 76 88Z M109 10H153Q174 10 174 31Q174 43 164 48Q176 53 176 66Q176 88 153 88H103L112 71H150Q157 71 157 64Q157 57 150 57H121L130 41H149Q155 41 155 34Q155 27 149 27H100Z";
    static DRAWN: LazyLock<[Arc<gpui_kit::Image>; 2]> = LazyLock::new(|| {
        ["#18181b", "#f5f5f5"].map(|color| drawn(format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 10 176 78" width="176" height="78"><path fill="{color}" d="{PATHS}"/></svg>"#)))
    });
    DRAWN[usize::from(cx.theme().is_dark())].clone()
}

/// The mark of OpenCode, the only provider, from `packages/provider-opencode/src/client.ts`.
pub fn provider_icon(size: gpui_kit::Pixels, cx: &App) -> gpui_kit::Img {
    use gpui_kit::Styled as _;
    static DRAWN: LazyLock<[Arc<gpui_kit::Image>; 2]> = LazyLock::new(|| {
        [("#CFCECD", "#211E1E"), ("#4B4646", "#F1ECEC")].map(|(inner, frame)| {
            drawn(format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="-4 0 40 40" width="80" height="80"><path fill="{inner}" d="M24 32H8V16H24V32Z"/><path fill="{frame}" fill-rule="evenodd" d="M24 8H8V32H24V8ZM32 40H0V0H32V40Z"/></svg>"#))
        })
    });
    gpui_kit::img(DRAWN[usize::from(cx.theme().is_dark())].clone()).flex_none().size(size)
}

pub fn look(cx: &App) -> Look {
    *cx.global::<Look>()
}

pub fn init(cx: &mut App) {
    // Static cuts of the variable font, without its STAT table: with it, Windows files them under "Inter Text".
    let fonts: [&'static [u8]; 6] = [
        include_bytes!("../fonts/Inter-Regular.ttf"),
        include_bytes!("../fonts/Inter-Medium.ttf"),
        include_bytes!("../fonts/Inter-SemiBold.ttf"),
        include_bytes!("../fonts/Inter-Bold.ttf"),
        include_bytes!("../fonts/Inter-Italic.ttf"),
        include_bytes!("../fonts/Inter-SemiBoldItalic.ttf"),
    ];
    if let Err(error) = cx.text_system().add_fonts(fonts.map(Cow::Borrowed).to_vec()) {
        eprintln!("bundled fonts failed to load: {error}");
    }
    // The web's mono stack resolves to Liberation Mono on most Linux desktops; gpui-kit picks elsewhere.
    let mono = "Liberation Mono";
    let installed = cfg!(target_os = "linux") && cx.text_system().all_font_names().iter().any(|name| name == mono);
    Theme::update(cx, |theme| {
        theme.font_family = "Inter".into();
        if installed {
            theme.mono_font_family = mono.into();
        }
    });
    set_mode(cx.theme().mode, cx);
}

struct Preferred(Preference);
impl Global for Preferred {}

/// The sizes and colours this device's settings ask for.
#[derive(Clone, Default)]
pub struct Custom {
    pub light: Option<Palette>,
    pub dark: Option<Palette>,
}

impl Global for Custom {}

pub fn customize(custom: Custom, cx: &mut App) {
    cx.set_global(custom);
    set_mode(cx.theme().mode, cx);
}

pub fn preferred(cx: &App) -> Preference {
    cx.try_global::<Preferred>().map_or(Preference::System, |preferred| preferred.0)
}

/// Applies the user's choice.
pub fn prefer(preference: Preference, cx: &mut App) {
    cx.set_global(Preferred(preference));
    match preference {
        Preference::System => set_mode(cx.window_appearance().into(), cx),
        Preference::Light => set_mode(ThemeMode::Light, cx),
        Preference::Dark => set_mode(ThemeMode::Dark, cx),
    }
}

/// The system switched between light and dark.
pub fn follow_system(mode: ThemeMode, cx: &mut App) {
    if cx.try_global::<Preferred>().is_none_or(|preferred| preferred.0 == Preference::System) {
        set_mode(mode, cx);
    }
}

pub fn set_mode(mode: ThemeMode, cx: &mut App) {
    let fonts: (SharedString, SharedString) = (cx.theme().font_family.clone(), cx.theme().mono_font_family.clone());
    let preferences = crate::preferences::get(cx);
    let (interface, code) = (preferences.font_size_interface.clamp(12, 20), preferences.font_size_code.clamp(10, 18));
    let custom = cx.try_global::<Custom>().cloned().unwrap_or_default();
    Theme::change(mode, None, cx);
    let dark = mode.is_dark();
    let pick = |light: u32, night: Rgba| -> Hsla { if dark { night.into() } else { rgb(light).into() } };
    let white = |percent: f32| -> Rgba { hsla(0., 0., 1., percent / 100.).into() };
    let foreground = pick(0x18181b, rgb(0xf5f5f5));
    let background = pick(0xfcfcfc, rgb(0x000000));
    let border = pick(0xe4e4e7, white(8.));
    let muted_foreground = pick(0x71717b, rgb(0xa1a1a1));
    let accent = pick(0xf4f4f5, white(4.));
    let card = pick(0xffffff, rgb(0x111111));
    let primary = pick(0x1b4ed8, rgb(0x346bf1));
    let sidebar = pick(0xfafafa, rgb(0x000000));
    let sidebar_foreground = pick(0x18181b, rgb(0xf1f3f7));
    let row_active = pick(0xffffff, rgba(0xf1f3f71c));
    let link = pick(0x1447e6, rgb(0x51a2ff));
    Theme::update(cx, |theme| {
        (theme.font_family, theme.mono_font_family) = fonts;
        theme.font_size = px(interface.into());
        theme.mono_font_size = px(code.into());
        theme.radius = px(8.);
        theme.radius_lg = px(12.);
        theme.highlight_theme = syntax(dark);
        theme.foreground = foreground;
        theme.background = background;
        theme.border = border;
        theme.input = pick(0xd4d4d8, white(11.));
        theme.muted = pick(0xfafafa, white(3.));
        theme.muted_foreground = muted_foreground;
        theme.accent = accent;
        theme.accent_foreground = foreground;
        theme.popover = card;
        theme.popover_foreground = foreground;
        theme.secondary = pick(0xf4f4f5, white(6.));
        theme.secondary_hover = pick(0xe4e4e7, white(9.));
        theme.secondary_active = pick(0xe4e4e7, white(12.));
        theme.secondary_foreground = foreground;
        theme.primary = primary;
        theme.primary_foreground = rgb(0xffffff).into();
        theme.primary_hover = pick(0x3160db, rgb(0x3061d9));
        theme.primary_active = theme.primary_hover;
        theme.button_primary = primary;
        theme.button_primary_foreground = theme.primary_foreground;
        theme.button_primary_hover = theme.primary_hover;
        theme.button_primary_active = theme.primary_hover;
        theme.ring = primary;
        theme.caret = foreground;
        theme.link = link;
        theme.link_hover = link;
        theme.selection = primary.opacity(if dark { 0.45 } else { 0.22 });
        theme.danger = pick(0xfb2c36, rgb(0xfb414a));
        theme.success = rgb(0x00bc7d).into();
        theme.sidebar = sidebar;
        theme.sidebar_foreground = sidebar_foreground;
        theme.sidebar_border = border;
        theme.colors.list = sidebar;
        theme.list_hover = pick(0xfcfcfc, rgba(0xf1f3f714));
        theme.list_active = row_active;
        theme.list_active_border = border;
        theme.scrollbar = hsla(0., 0., 0., 0.);
        theme.scrollbar_thumb = pick(0xd9d9d9, white(36.));
        theme.scrollbar_thumb_hover = pick(0xbfbfbf, white(45.));
    });
    let mut look = Look {
        prose: foreground.opacity(0.9),
        message: pick(0xebebed, rgb(0x1e1e1e)),
        code: pick(0xfafafa, white(3.5)),
        code_border: if dark { hsla(0., 0., 0., 0.) } else { border.opacity(0.7) },
        chip: foreground.opacity(0.1),
        quote: foreground.opacity(0.35),
        link,
        selection: primary.opacity(if dark { 0.45 } else { 0.22 }),
        composer: card,
        composer_border: if dark { white(5.).into() } else { hsla(0., 0., 0., 0.08) },
        row_active_border: border,
        sidebar_muted: pick(0x71717b, rgb(0xa3a3a3)),
    };
    if let Some(palette) = if dark { &custom.dark } else { &custom.light } {
        Theme::update(cx, |theme| palette.paint(theme, &mut look, dark));
    }
    if dark {
        look.row_active_border = hsla(0., 0., 0., 0.);
    }
    cx.set_global(look);
}

/// The web's code colours: pierre-dark, and pierre-light as darkened by `readableSyntaxTheme.ts`.
fn syntax(dark: bool) -> Arc<HighlightTheme> {
    let base = if dark { HighlightTheme::default_dark() } else { HighlightTheme::default_light() };
    let color = |light: &str, night: &str| json!({ "color": if dark { night } else { light } });
    let [comment, string, number, constant, keyword, variable] = [
        color("#5c5c5c", "#737373"),
        color("#106a2b", "#5ecc71"),
        color("#0b5267", "#68cdf2"),
        color("#735b02", "#ffd452"),
        color("#b12251", "#ff678d"),
        color("#8f4e17", "#ffa359"),
    ];
    let [punctuation, function, class, operator, tag, attribute, escape] = [
        color("#4b4b4b", "#636363"),
        color("#693acf", "#9d6afb"),
        color("#912ba7", "#d568ea"),
        color("#006781", "#08c0ef"),
        color("#a13d23", "#ff855e"),
        color("#0e6b46", "#60d199"),
        color("#0c6659", "#61d5c0"),
    ];
    let mut theme = serde_json::to_value(base.as_ref()).unwrap_or_default();
    theme["style"]["syntax"] = json!({
        "attribute": attribute, "boolean": number, "comment": comment, "comment_doc": comment, "constant": constant,
        "constructor": class, "embedded": variable, "enum": class, "function": function, "keyword": keyword,
        "label": variable, "link_text": keyword, "link_uri": keyword, "number": number, "operator": operator,
        "preproc": keyword, "property": variable, "punctuation": punctuation, "punctuation.bracket": punctuation,
        "punctuation.delimiter": punctuation, "punctuation.list_marker": punctuation, "punctuation.special": keyword,
        "string": string, "string.escape": escape, "string.regex": escape, "string.special": string,
        "string.special.symbol": string, "tag": tag, "tag.doctype": punctuation, "text.literal": string,
        "title": tag, "type": class, "variable": variable, "variable.special": constant, "variant": class,
    });
    serde_json::from_value(theme).map_or(base, Arc::new)
}

/// The web's `--warning-foreground`, which stays readable as text.
pub fn warning(cx: &App) -> Hsla {
    rgb(if cx.theme().is_dark() { 0xffb900 } else { 0xbb4d00 }).into()
}
