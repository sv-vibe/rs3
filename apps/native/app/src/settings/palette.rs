//! Theme files of the web app: which of their colours this app has a place for, and reading them.
use crate::theme::Look;
use gpui_kit::{Hsla, Rgba, component::Theme, hsla};
use serde_json::{Value, json};
use std::collections::HashMap;

/// The web's colour roles that this app draws with.
const USED: [&str; 41] = [
    "canvas", "surface", "surfaceRaised", "surfaceOverlay", "text", "textMuted", "border", "input", "focus", "accent", "accentForeground", "secondary", "secondaryForeground", "muted",
    "mutedForeground", "error", "warning", "accentSurface", "accentSurfaceForeground", "messageSurface", "messageAction", "messageActionForeground", "messageActionHover", "codeBackground",
    "sidebar", "sidebarForeground", "sidebarMutedForeground", "sidebarRowHover", "sidebarRowActive", "sidebarBorder", "terminalBackground", "terminalForeground", "terminalCursor",
    "terminalSelection", "terminalScrollbar", "terminalScrollbarHover", "searchMatchBackground", "searchMatchForeground", "searchMatchActiveBackground", "searchMatchActiveForeground", "placeholder",
];
/// Roles the web app knows and this app has no place for. Kept in the file, so it still fits there.
const UNUSED: [&str; 20] = [
    "chrome", "toolbar", "toolbarForeground", "toolbarBorder", "toolbarControl", "toolbarControlForeground", "toolbarControlHover", "secondaryLabel", "iconMuted", "errorForeground", "errorSurface",
    "warningForeground", "warningSurface", "update", "updateForeground", "updateSurface", "messageForeground", "codeForeground", "sidebarControlSurface", "sidebarRowSelected",
];
const NAME_LIMIT: usize = 48;

#[derive(Clone, Debug, Default)]
pub struct Palette(HashMap<String, Hsla>);

/// Reads "#rgb", "#rrggbb", "#rrggbbaa", "oklch(l c h / a)" and "rgb(r g b / a)".
pub fn color(text: &str) -> Option<Hsla> {
    let text = text.trim().to_ascii_lowercase();
    if let Some(digits) = text.strip_prefix('#') {
        let digits = if matches!(digits.len(), 3 | 4) { digits.chars().flat_map(|digit| [digit, digit]).collect() } else { digits.to_owned() };
        let value = u32::from_str_radix(&digits, 16).ok()?;
        return match digits.len() {
            6 => Some(gpui_kit::rgb(value).into()),
            8 => Some(gpui_kit::rgba(value).into()),
            _ => None,
        };
    }
    let (name, rest) = text.split_once('(')?;
    let parts: Vec<&str> = rest.strip_suffix(')')?.split([' ', ',', '/']).filter(|part| !part.is_empty()).collect();
    if !(3..=4).contains(&parts.len()) {
        return None;
    }
    let part = |index: usize, whole: f32| -> Option<f32> {
        let text = *parts.get(index)?;
        let number = match text.strip_suffix('%') {
            Some(percent) => percent.parse::<f32>().ok()? / 100. * whole,
            None if text == "none" => 0.,
            None => text.strip_suffix("deg").unwrap_or(text).parse().ok()?,
        };
        number.is_finite().then_some(number)
    };
    let alpha = if parts.len() == 4 { part(3, 1.)?.clamp(0., 1.) } else { 1. };
    match name {
        "rgb" | "rgba" => Some(Rgba { r: part(0, 255.)? / 255., g: part(1, 255.)? / 255., b: part(2, 255.)? / 255., a: alpha }.into()),
        "oklch" => Some(from_oklch(part(0, 1.)?, part(1, 0.4)?, part(2, 360.)?, alpha)),
        _ => None,
    }
}

fn from_oklch(l: f32, c: f32, h: f32, a: f32) -> Hsla {
    let (x, y) = (c * h.to_radians().cos(), c * h.to_radians().sin());
    let cube = |value: f32| value * value * value;
    let (long, medium, short) = (cube(l + 0.396_337_78 * x + 0.215_803_76 * y), cube(l - 0.105_561_346 * x - 0.063_854_17 * y), cube(l - 0.089_484_18 * x - 1.291_485_5 * y));
    let encode = |value: f32| if value <= 0.003_130_8 { 12.92 * value } else { 1.055 * value.powf(1. / 2.4) - 0.055 }.clamp(0., 1.);
    let (r, g, b) = (
        4.076_741_7 * long - 3.307_711_6 * medium + 0.230_969_94 * short,
        -1.268_438 * long + 2.609_757_4 * medium - 0.341_319_4 * short,
        -0.004_196_086_3 * long - 0.703_418_6 * medium + 1.707_614_7 * short,
    );
    Rgba { r: encode(r), g: encode(g), b: encode(b), a }.into()
}

fn mix(under: Hsla, over: Hsla, part: f32) -> Hsla {
    under.blend(over.opacity(part))
}

impl Palette {
    /// The theme's colours for light or dark, or `None` when it has none for that.
    pub fn read(theme: &Value, dark: bool) -> Option<Self> {
        let mode = if dark { "dark" } else { "light" };
        let is_base = theme["appearance"] == mode;
        let mut colors = match (theme["canvas"].as_str().and_then(color), theme["accent"].as_str().and_then(color)) {
            (Some(canvas), Some(accent)) if is_base => seeded(canvas, accent),
            _ => HashMap::new(),
        };
        if is_base {
            match &theme["colors"] {
                Value::Object(given) => {
                    colors.extend(given.iter().filter_map(|(role, value)| Some((role.clone(), color(value.as_str()?)?))));
                }
                // A published theme may give only its two seeds.
                Value::Null if !colors.is_empty() => {}
                _ => return None,
            }
        } else {
            let given = theme["variants"][mode].as_object()?;
            colors.extend(given.iter().filter_map(|(role, value)| Some((role.clone(), color(value.as_str()?)?))));
        }
        Some(Self(colors))
    }

    pub fn get(&self, role: &str) -> Option<Hsla> {
        self.0.get(role).copied()
    }

    pub fn paint(&self, theme: &mut Theme, look: &mut Look, dark: bool) {
        let get = |role: &str| self.get(role);
        macro_rules! set {
            ($($role:literal => $($place:expr),+;)*) => { $( if let Some(color) = get($role) { $( $place = color; )+ } )* };
        }
        set! {
            "canvas" => theme.background;
            "surface" => theme.popover, look.composer;
            "surfaceOverlay" => theme.popover;
            "text" => theme.foreground, theme.accent_foreground, theme.popover_foreground, theme.secondary_foreground, theme.caret;
            "textMuted" => theme.muted_foreground;
            "mutedForeground" => theme.muted_foreground;
            "border" => theme.border, theme.sidebar_border, look.row_active_border, look.code_border;
            "input" => theme.input;
            "accent" => theme.primary, theme.primary_hover, theme.primary_active, theme.button_primary, theme.button_primary_hover, theme.button_primary_active, theme.ring, theme.link, theme.link_hover, look.link;
            "focus" => theme.ring;
            "accentForeground" => theme.primary_foreground, theme.button_primary_foreground;
            "secondary" => theme.secondary, theme.secondary_hover, theme.secondary_active;
            "secondaryForeground" => theme.secondary_foreground;
            "muted" => theme.muted;
            "accentSurface" => theme.accent;
            "accentSurfaceForeground" => theme.accent_foreground;
            "error" => theme.danger;
            "warning" => theme.warning;
            "messageSurface" => look.message;
            "codeBackground" => look.code;
            "sidebar" => theme.sidebar, theme.colors.list;
            "sidebarForeground" => theme.sidebar_foreground;
            "sidebarMutedForeground" => look.sidebar_muted;
            "sidebarRowHover" => theme.list_hover;
            "sidebarRowActive" => theme.list_active;
            "sidebarBorder" => theme.sidebar_border;
            "terminalScrollbar" => theme.scrollbar_thumb;
            "terminalScrollbarHover" => theme.scrollbar_thumb_hover;
        }
        if let Some(text) = get("text") {
            (look.prose, look.chip, look.quote) = (text.opacity(0.9), text.opacity(0.1), text.opacity(0.35));
        }
        if let Some(accent) = get("accent") {
            theme.selection = accent.opacity(if dark { 0.45 } else { 0.22 });
            look.selection = theme.selection;
            let hover = mix(accent, theme.background, 0.12);
            (theme.primary_hover, theme.primary_active, theme.button_primary_hover, theme.button_primary_active) = (hover, hover, hover, hover);
        }
    }
}

/// The colours of a file that gives only its two seeds, by simpler rules than the web app's.
fn seeded(canvas: Hsla, accent: Hsla) -> HashMap<String, Hsla> {
    let text = if canvas.l < 0.5 { hsla(accent.h, 0.1, 0.95, 1.) } else { hsla(accent.h, 0.15, 0.12, 1.) };
    let step = |part: f32| mix(canvas, text, part);
    let foreground = if accent.l > 0.62 { hsla(0., 0., 0.05, 1.) } else { hsla(0., 0., 1., 1.) };
    [
        ("canvas", canvas), ("accent", accent), ("accentForeground", foreground), ("text", text), ("textMuted", step(0.6)), ("surface", step(0.03)), ("surfaceOverlay", step(0.05)), ("border", step(0.12)),
        ("input", step(0.17)), ("secondary", step(0.08)), ("muted", step(0.04)), ("accentSurface", step(0.07)), ("messageSurface", mix(step(0.06), accent, 0.12)), ("codeBackground", step(0.035)),
        ("sidebar", step(0.03)), ("sidebarForeground", text), ("sidebarMutedForeground", step(0.6)), ("sidebarRowHover", step(0.07)), ("sidebarRowActive", step(0.12)), ("sidebarBorder", step(0.12)),
    ]
    .into_iter()
    .map(|(role, color)| (role.to_owned(), color))
    .collect()
}

/// The first thing wrong with a theme file, in the web app's words where it has them.
pub fn check(theme: &Value) -> Result<(), String> {
    if !theme.is_object() {
        return Err("Theme files must contain a JSON object.".into());
    }
    if theme["version"] != 1 {
        return Err("This theme file uses an unsupported version. Expected 1.".into());
    }
    if theme["name"].as_str().is_none_or(|name| name.trim().is_empty() || name.chars().count() > NAME_LIMIT) {
        return Err("Theme files need a name (48 characters or fewer).".into());
    }
    let base = match theme["appearance"].as_str() {
        Some(base @ ("light" | "dark")) => base,
        _ => return Err("Theme files need an appearance of \"light\" or \"dark\".".into()),
    };
    let mut halves = vec![theme["colors"].as_object().ok_or("Theme files need a colors object.")?];
    match &theme["variants"] {
        Value::Null => {}
        Value::Object(variants) => {
            for (name, colors) in variants {
                if !["light", "dark"].contains(&name.as_str()) {
                    return Err("Theme variants may only be named \"light\" or \"dark\".".into());
                }
                if name == base {
                    return Err(format!("Theme variants must not repeat the base appearance \"{base}\"."));
                }
                halves.push(colors.as_object().ok_or("Theme variants must be an object.")?);
            }
        }
        _ => return Err("Theme variants must be an object.".into()),
    }
    let seeds = ["canvas", "accent"].iter().filter(|seed| !theme[**seed].is_null()).map(|seed| (*seed, &theme[*seed]));
    for (role, value) in halves.into_iter().flat_map(|half| half.iter().map(|(role, value)| (role.as_str(), value))).chain(seeds) {
        if !USED.contains(&role) && !UNUSED.contains(&role) {
            return Err(format!("Unknown theme color role \"{role}\"."));
        }
        if value.as_str().and_then(color).is_none() {
            return Err(format!("\"{role}\" is not a color this app can read. Use #rrggbb or oklch()."));
        }
    }
    Ok(())
}

/// What a new theme starts from: the colours on screen.
pub fn template(theme: &Theme) -> Value {
    let hex = |color: Hsla| {
        let color = Rgba::from(theme.background.blend(color));
        let part = |value: f32| (value * 255.).round() as u8;
        format!("#{:02x}{:02x}{:02x}", part(color.r), part(color.g), part(color.b))
    };
    json!({
        "version": 1,
        "appearance": if theme.mode.is_dark() { "dark" } else { "light" },
        "colors": {
            "canvas": hex(theme.background), "surface": hex(theme.popover), "text": hex(theme.foreground), "textMuted": hex(theme.muted_foreground), "border": hex(theme.border), "accent": hex(theme.primary),
            "accentForeground": hex(theme.primary_foreground), "sidebar": hex(theme.sidebar), "sidebarForeground": hex(theme.sidebar_foreground), "error": hex(theme.danger),
        },
    })
}

pub fn roles() -> String {
    USED[..30].join(", ")
}

pub fn known_role(role: &str) -> bool {
    USED.contains(&role) || UNUSED.contains(&role)
}
