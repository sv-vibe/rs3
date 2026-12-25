//! A project's mark: its own icon, the icon file in its folder, or the letters of its name.
use gpui_kit::{component::{ActiveTheme as _, Icon}, prelude::FluentBuilder as _, *};
use rs3_core::state::list::Project;
use rs3_wire::generated::{ProjectIconColor, ProjectIconOverride, StoredProjectIcon};
use std::sync::Arc;

/// Pictures are equal only as the same one, so comparing rows never compares their bytes.
#[derive(Clone, Debug)]
pub struct Picture(pub Arc<Image>);

impl PartialEq for Picture {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Mark {
    Picture(Picture),
    Emoji(SharedString),
    /// An icon file of the app, and its colour.
    Symbol(SharedString, usize),
    Letters(SharedString, usize),
}

/// In the order the web app picks from, as text on light and on dark.
const COLORS: [(&str, u32, u32); 18] = [
    ("gray", 0x4a5565, 0x99a1af),
    ("red", 0xe7000b, 0xff6467),
    ("orange", 0xf54900, 0xff8904),
    ("amber", 0xe17100, 0xffb900),
    ("yellow", 0xd08700, 0xfdc700),
    ("lime", 0x5ea500, 0x9ae600),
    ("green", 0x00a63e, 0x05df72),
    ("emerald", 0x009966, 0x00d492),
    ("teal", 0x009689, 0x00d5be),
    ("cyan", 0x0092b8, 0x00d3f2),
    ("sky", 0x0084d1, 0x00bcff),
    ("blue", 0x155dfc, 0x51a2ff),
    ("indigo", 0x4f39f6, 0x7c86ff),
    ("violet", 0x7f22fe, 0xa684ff),
    ("purple", 0x9810fa, 0xc27aff),
    ("fuchsia", 0xc800de, 0xed6aff),
    ("pink", 0xe60076, 0xfb64b6),
    ("rose", 0xec003f, 0xff637e),
];

pub fn color_names() -> impl Iterator<Item = (usize, &'static str)> {
    COLORS.iter().map(|color| color.0).enumerate()
}

pub fn color(index: usize, dark: bool) -> Hsla {
    let (_, light, night) = COLORS[index];
    rgb(if dark { night } else { light }).into()
}

pub fn color_index(color: &ProjectIconColor) -> usize {
    COLORS.iter().position(|(name, ..)| *name == color.as_str()).unwrap_or(0)
}

/// The colour that belongs to a name nobody chose one for.
fn color_of(name: &str) -> usize {
    let name = name.trim().to_lowercase();
    let seed = if name.is_empty() { "project" } else { &name };
    seed.chars().fold(0, |index, c| (index * 31 + c as usize) % COLORS.len())
}

fn symbol(name: &str) -> SharedString {
    format!("icons/{name}.svg").into()
}

pub fn stored(icon: &StoredProjectIcon) -> Option<Mark> {
    Some(match icon {
        StoredProjectIcon::Emoji(icon) => Mark::Emoji(icon.emoji.clone().into()),
        StoredProjectIcon::Monogram(icon) => Mark::Letters(icon.text.clone().into(), color_index(&icon.color)),
        // Older servers keep letters in a field of this kind.
        StoredProjectIcon::Lucide(icon) => match icon.monogram_text.as_ref().or(icon.monogram.as_ref()) {
            Some(text) => Mark::Letters(text.clone().into(), color_index(&icon.color)),
            None => Mark::Symbol(symbol(&icon.name), color_index(&icon.color)),
        },
        StoredProjectIcon::Unknown(_) => return None,
    })
}

/// `file` is the icon file, once read.
pub fn of_project(project: &Project, file: Option<&Picture>) -> Mark {
    if project.is_scratch {
        return Mark::Symbol(symbol("message-square"), 0);
    }
    let own = project.icon.as_ref().and_then(stored);
    own.or_else(|| file.cloned().map(Mark::Picture)).unwrap_or_else(|| Mark::Letters(rs3_core::monogram::project_monogram(&project.title).into(), color_of(&project.title)))
}

pub fn render(mark: &Mark, size: Pixels, cx: &App) -> AnyElement {
    let dark = cx.theme().is_dark();
    let frame = div().flex().flex_none().items_center().justify_center().size(size);
    match mark {
        Mark::Picture(picture) => frame.child(img(picture.0.clone()).size(size).object_fit(ObjectFit::Contain).rounded(px(3.))),
        Mark::Emoji(emoji) => frame.text_size(size * 0.8).line_height(size).child(emoji.clone()),
        Mark::Symbol(path, tone) => frame.child(Icon::empty().path(path.clone()).size(size).text_color(color(*tone, dark))),
        Mark::Letters(text, tone) => {
            let tone = color(*tone, dark);
            frame.rounded(px(4.)).bg(tone.opacity(0.15)).text_size(size / 2.).line_height(size).font_weight(FontWeight::BOLD).text_color(tone).when(text.chars().count() == 1, |mark| mark.text_size(size * 0.7)).child(text.clone())
        }
    }
    .into_any_element()
}

/// The icon given to a group.
pub fn chosen(icon: &ProjectIconOverride) -> Option<Mark> {
    Some(match icon {
        ProjectIconOverride::Emoji(icon) => Mark::Emoji(icon.emoji.clone().into()),
        ProjectIconOverride::Monogram(icon) => Mark::Letters(icon.text.clone().into(), color_index(&icon.color)),
        ProjectIconOverride::Lucide(icon) => Mark::Symbol(symbol(&icon.name), color_index(&icon.color)),
        ProjectIconOverride::Unknown(_) => return None,
    })
}
