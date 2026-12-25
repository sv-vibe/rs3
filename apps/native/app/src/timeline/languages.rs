//! The small icons that stand for a language, as the web app draws them. `languages.json` holds the
//! icons of `apps/web/src/pierre-icons.ts` and the names that lead to each.
use gpui_kit::{Hsla, IntoElement, SharedString, Styled as _, TransformationMatrix, canvas, component::ActiveTheme as _, px, rgb};
use serde::Deserialize;
use std::{collections::HashMap, sync::LazyLock};

#[derive(Deserialize)]
struct Known {
    names: HashMap<String, String>,
    /// The view box, the colours in light and dark, and the shapes.
    icons: HashMap<String, (String, String, String, String)>,
}

pub struct Language {
    path: SharedString,
    svg: Vec<u8>,
    colors: [Hsla; 2],
}

/// The icon of a language by its name in a code fence, if it has one of its own.
pub fn find(name: &str) -> Option<&'static Language> {
    static ALL: LazyLock<(HashMap<String, String>, HashMap<String, Language>)> = LazyLock::new(|| {
        let known: Known = serde_json::from_str(include_str!("languages.json")).expect("languages.json");
        let color = |hex: &str| rgb(u32::from_str_radix(&hex[1..], 16).unwrap_or_default()).into();
        let icons = known.icons.into_iter().map(|(name, (view, light, dark, shapes))| {
            let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{view}">{}</svg>"#, shapes.replace("currentColor", "#000"));
            let icon = Language { path: format!("languages/{name}.svg").into(), svg: svg.into_bytes(), colors: [color(&light), color(&dark)] };
            (name, icon)
        });
        (known.names, icons.collect())
    });
    ALL.1.get(ALL.0.get(name)?)
}

impl Language {
    pub fn view(&'static self) -> impl IntoElement {
        canvas(
            |_, _, _| (),
            |bounds, _, window, cx| {
                let color = self.colors[usize::from(cx.theme().is_dark())];
                let _ = window.paint_svg(bounds, self.path.clone(), Some(&self.svg), TransformationMatrix::unit(), color, cx);
            },
        )
        .size(px(14.))
    }
}
