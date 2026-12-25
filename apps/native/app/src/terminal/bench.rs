//! Lets a script type into the terminals and read them. See `app/src/bench.rs`.
use super::*;
use serde_json::{Value, json};

pub fn run(rest: &str, view: &Entity<View>, window: &mut Window, cx: &mut App) -> Value {
    let (command, rest) = rest.split_once(' ').unwrap_or((rest, ""));
    let text = rest.replace("\\e", "\x1b").replace("\\r", "\r").replace("\\n", "\n");
    let surface = view.read(cx).active_surface(cx);
    match command {
        "do" => {
            let action: Option<Box<dyn Action>> = match rest {
                "toggle" => Some(Box::new(Toggle)),
                "split" => Some(Box::new(Split)),
                "stack" => Some(Box::new(SplitVertical)),
                "new" => Some(Box::new(New)),
                "close" => Some(Box::new(Close)),
                "next" => Some(Box::new(Next)),
                "rename" => Some(Box::new(Rename)),
                "restart" => Some(Box::new(Restart)),
                "paste" => Some(Box::new(Paste)),
                "copy" => Some(Box::new(Copy)),
                "chat" => Some(Box::new(surface::AddToChat)),
                _ => None,
            };
            if let Some(action) = action {
                window.dispatch_action(action, cx);
            }
        }
        "type" => {
            if let Some(surface) = surface {
                surface.update(cx, |surface, cx| surface.enter(&text, cx));
            }
        }
        // The private display's fake pointer has no wheel that GPUI hears.
        "wheel" => {
            if let Some(surface) = surface {
                let position = surface.read(cx).bounds.center();
                let delta = ScrollDelta::Pixels(point(px(0.), px(rest.parse().unwrap_or(0.))));
                window.dispatch_event(PlatformInput::Scroll(ScrollEvent { position, delta, ..Default::default() }), cx);
            }
        }
        "clip" => cx.write_to_clipboard(ClipboardItem::new_string(text)),
        "clipboard" => return json!(cx.read_from_clipboard().and_then(|item| item.text())),
        "mark" => {
            if let Some(surface) = surface {
                surface.update(cx, |surface, cx| surface.replace_and_mark_text_in_range(None, &text, None, window, cx));
            }
        }
        "commit" => {
            if let Some(surface) = surface {
                surface.update(cx, |surface, cx| surface.replace_text_in_range(None, &text, window, cx));
            }
        }
        _ => {
            let view = view.read(cx);
            return json!({ "open": view.is_open(cx), "layout": view.layout_json(cx), "active": surface.map(|surface| surface.read(cx).describe(window)) });
        }
    }
    Value::Null
}
