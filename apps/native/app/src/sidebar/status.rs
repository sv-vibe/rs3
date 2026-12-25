//! How a thread's state looks: its colour and its mark, as the web app draws them.
use crate::theme::look;
use gpui_kit::{assets::IconName, component::{ActiveTheme as _, Icon}, *};
use rs3_core::state::list::{Dot, Status};
use std::sync::{Arc, LazyLock};

/// On light and on dark. None where the state is no news.
fn tones(status: Status) -> Option<[u32; 2]> {
    match status {
        Status::Approval | Status::Limited => Some([0xbb4d00, 0xffb900]),
        Status::Input | Status::NeedsYou => Some([0x4f39f6, 0xa3b3ff]),
        Status::Failed => Some([0xc10007, 0xff6467]),
        Status::Done => Some([0x007a55, 0x00d492]),
        Status::Working | Status::Goal | Status::SettingUp | Status::Woke => Some([0x1447e6, 0x51a2ff]),
        Status::Waiting | Status::Connecting | Status::Reconnecting | Status::Offline => None,
    }
}

pub fn color(status: Status, cx: &App) -> Hsla {
    tones(status).map_or(look(cx).sidebar_muted, |tones| rgb(tones[usize::from(cx.theme().is_dark())]).into())
}

pub fn of_dot(dot: Dot) -> Status {
    match dot {
        Dot::Attention => Status::Approval,
        Dot::Failed => Status::Failed,
        Dot::Unread => Status::Done,
        Dot::Working => Status::Working,
    }
}

const FILLED: [Status; 7] = [Status::Done, Status::Failed, Status::Limited, Status::Input, Status::NeedsYou, Status::Approval, Status::Woke];

/// `FilledGlyphIcon` of the web app: a filled shape, what is cut out of it, and what is drawn beside it.
fn filled(status: Status, color: u32) -> Arc<Image> {
    const DISC: &str = r#"<circle cx="12" cy="12" r="10"/>"#;
    let (shape, glyph, beside) = match status {
        Status::Done => (DISC, "m7.5 12 3 3 6-6", ""),
        Status::Input => (DISC, "M9.1 9a3 3 0 0 1 5.82 1c0 2-2.91 3-2.91 3M12 17h.01", ""),
        Status::NeedsYou => (r#"<circle cx="10" cy="8" r="4"/><path d="M2 21a8 8 0 0 1 12-6.9V21z"/>"#, "", "M20 13v4.5M20 21h.01"),
        Status::Approval => (r#"<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/>"#, "M12 8v4M12 16h.01", ""),
        Status::Woke => (r#"<circle cx="12" cy="13" r="8"/>"#, "M12 9.5V13l2.25 2", "M5 3 2 6m20 0-3-3"),
        _ => (DISC, "M12 7v5.5M12 16.5h.01", ""),
    };
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="28" height="28" viewBox="0 0 24 24" stroke-linecap="round" stroke-linejoin="round"><mask id="m" maskUnits="userSpaceOnUse" x="0" y="0" width="24" height="24"><rect width="24" height="24" fill="#fff"/><path d="{glyph}" fill="none" stroke="#000" stroke-width="2.5"/></mask><g fill="#{color:06x}" stroke="#{color:06x}" stroke-width="2"><g mask="url(#m)">{shape}</g><path d="{beside}" fill="none"/></g></svg>"##
    );
    Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()))
}

pub fn mark(status: Status, size: Pixels, cx: &App) -> AnyElement {
    static DRAWN: LazyLock<Vec<[Arc<Image>; 2]>> = LazyLock::new(|| FILLED.map(|status| tones(status).unwrap_or_default().map(|color| filled(status, color))).into());
    if let Some(at) = FILLED.iter().position(|filled| *filled == status) {
        return img(DRAWN[at][usize::from(cx.theme().is_dark())].clone()).flex_none().size(size).into_any_element();
    }
    let icon = match status {
        Status::Working | Status::Goal | Status::SettingUp => IconName::CircleDashed,
        Status::Waiting => IconName::CircleDotDashed,
        _ => IconName::Unplug,
    };
    Icon::new(icon).size(size).flex_none().text_color(color(status, cx)).into_any_element()
}
