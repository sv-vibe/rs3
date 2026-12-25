//! Images of a thread, loaded when their line is drawn and dropped again when too many are held.
use super::item::Source;
use crate::live::Live;
use gpui_kit::*;
use std::{collections::HashMap, sync::Arc};

/// Decoded pixels kept in memory. A line that comes back into view loads its image again.
const BUDGET: usize = 96 * 1024 * 1024;
/// Enough for a line at twice its size.
const THUMBNAIL: u32 = 1200;
/// Above what any screen shows at once.
pub const FULL: u32 = 4096;

pub enum Loaded {
    Loading,
    Ready(Arc<RenderImage>),
    Failed(SharedString),
}

struct Held {
    state: Loaded,
    /// The frame it was last drawn in.
    used: u64,
}

pub struct Images {
    held: HashMap<Source, Held>,
    /// Sizes stay known after an image was dropped, so its line keeps its height.
    sizes: HashMap<Source, (u32, u32)>,
    frame: u64,
    pub(super) revision: u64,
    /// The longest side to decode to.
    side: u32,
}

impl Default for Images {
    fn default() -> Self {
        Self::with_side(THUMBNAIL)
    }
}

fn bytes(image: &RenderImage) -> usize {
    let size = image.size(0);
    size.width.0 as usize * size.height.0 as usize * 4
}

impl Images {
    pub fn with_side(side: u32) -> Self {
        Self { held: HashMap::new(), sizes: HashMap::new(), frame: 0, revision: 0, side }
    }

    pub fn size(&self, source: &Source) -> Option<(u32, u32)> {
        self.sizes.get(source).copied()
    }

    pub fn next_frame(&mut self) {
        self.frame += 1;
    }

    pub fn clear(&mut self, window: &mut Window, cx: &mut App) {
        self.sizes.clear();
        for (_, held) in self.held.drain() {
            if let Loaded::Ready(image) = held.state {
                cx.drop_image(image, Some(window));
            }
        }
    }

    pub fn forget(&mut self, source: &Source) {
        self.held.remove(source);
    }

    pub fn get(&mut self, source: &Source) -> Option<&Loaded> {
        let frame = self.frame;
        self.held.get_mut(source).map(|held| {
            held.used = frame;
            &held.state
        })
    }

    /// Takes in an image, and drops the ones unseen the longest when all together are too large.
    fn insert(&mut self, source: Source, state: Loaded, cx: &mut App) {
        if let Loaded::Ready(image) = &state {
            let size = image.size(0);
            self.sizes.insert(source.clone(), (size.width.0 as u32, size.height.0 as u32));
        }
        self.revision += 1;
        self.held.insert(source, Held { state, used: self.frame });
        let size = |held: &Held| if let Loaded::Ready(image) = &held.state { bytes(image) } else { 0 };
        let mut total: usize = self.held.values().map(size).sum();
        while total > BUDGET {
            // One drawn a moment ago would only be loaded again.
            let oldest = self.held.iter().filter(|(_, held)| held.used + 1 < self.frame && size(held) > 0).min_by_key(|(_, held)| held.used);
            let Some(source) = oldest.map(|(source, _)| source.clone()) else { break };
            if let Some(Held { state: Loaded::Ready(image), .. }) = self.held.remove(&source) {
                total -= bytes(&image);
                cx.drop_image(image, None);
            }
        }
    }
}

/// Starts loading an image unless that has been done. `images` finds the store again when it arrives.
pub fn load<V: 'static>(source: &Source, thread: &str, live: &Entity<Live>, images: fn(&mut V) -> &mut Images, view: &mut V, cx: &mut Context<V>) {
    if images(view).held.contains_key(source) {
        return;
    }
    let side = images(view).side;
    let work = live.read(cx).image(thread, source.clone(), side, cx.svg_renderer());
    let source = source.clone();
    images(view).insert(source.clone(), Loaded::Loading, cx);
    cx.spawn(async move |this, cx| {
        let state = match work.await {
            Ok(image) => Loaded::Ready(image),
            Err(reason) => Loaded::Failed(reason),
        };
        let _ = this.update(cx, |view, cx| {
            // Forgotten in the meantime, by another thread being opened.
            if images(view).held.contains_key(&source) {
                images(view).insert(source, state, cx);
                cx.notify();
            }
        });
    })
    .detach();
}

/// Reads an image and makes it no larger than `side` pixels either way.
pub fn decode(bytes: &[u8], side: u32, svg: &SvgRenderer) -> Option<Arc<RenderImage>> {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]);
    if head.contains("<svg") {
        return svg.render_single_frame(&crate::svg::without_files(bytes.to_vec())?, 1.0).ok();
    }
    crate::attachments::pictures::shown(bytes, side).ok()
}
