//! Pictures and what is known of a sound file.
use super::doc::WHOLE_BYTES;
use crate::live::{Problem, Workspace};
use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme as _, Icon, Sizable as _, button::{Button, ButtonVariants as _}, h_flex, spinner::Spinner, v_flex},
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::files::{extension, size_label};
use std::{io::Cursor, sync::Arc};

/// A picture is held whole and unpacked. This is 8000 by 8000.
const PIXELS: u64 = 64_000_000;
const ZOOM: f32 = 1.25;
const MARGIN: f32 = 16.;

enum State {
    Loading,
    Failed(SharedString),
    Picture(Arc<RenderImage>),
    Sound(Vec<(&'static str, String)>),
}

/// Bytes of the workspace shown as a picture or as a list of facts.
pub struct Media {
    workspace: Workspace,
    path: String,
    is_sound: bool,
    state: State,
    /// Without it the picture fits the view.
    zoom: Option<f32>,
    revision: Option<String>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    load: Task<()>,
}

impl Focusable for Media {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Media {
    pub fn new(workspace: Workspace, path: String, is_sound: bool, cx: &mut Context<Self>) -> Self {
        let mut this = Self { workspace, path, is_sound, state: State::Loading, zoom: None, revision: None, scroll: ScrollHandle::new(), focus: cx.focus_handle(), load: Task::ready(()) };
        this.load(cx);
        this
    }

    /// Reads the file again if it changed.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        let (workspace, path, known, is_sound) = (self.workspace.clone(), self.path.clone(), self.revision.clone(), self.is_sound);
        self.load = cx.spawn(async move |this, cx| {
            let fetched = async {
                let asset = workspace.asset(workspace.resource(&path, true)).await?;
                if asset.revision.is_some() && asset.revision == known {
                    return Ok(None);
                }
                Ok(Some((workspace.fetch(&asset.url, WHOLE_BYTES).await?, asset.revision)))
            };
            let (state, revision) = match fetched.await {
                Ok(None) => return,
                Ok(Some((bytes, revision))) => {
                    let Ok(svg) = this.read_with(cx, |_, cx| cx.svg_renderer()) else { return };
                    (cx.background_spawn(async move { if is_sound { facts(&path, bytes) } else { picture(&path, bytes, svg) } }).await, revision)
                }
                Err(Problem::NotConnected | Problem::Unknown) if known.is_some() => return,
                Err(problem) => (State::Failed(problem.text()), None),
            };
            let _ = this.update(cx, |this, cx| {
                (this.state, this.revision) = (state, revision);
                cx.notify();
            });
        });
    }

    fn natural(&self) -> Option<Size<f32>> {
        let State::Picture(image) = &self.state else { return None };
        // An SVG is drawn at twice its size.
        let scale = if extension(&self.path) == "svg" { 2. } else { 1. };
        Some(image.size(0).map(|side| side.0 as f32 / scale))
    }

    /// The share of its size at which the picture fits, never more than all of it.
    fn fitting(&self) -> f32 {
        let (Some(natural), room) = (self.natural(), self.scroll.bounds().size) else { return 1. };
        ((f32::from(room.width) - 2. * MARGIN) / natural.width).min((f32::from(room.height) - 2. * MARGIN) / natural.height).clamp(0.01, 1.)
    }

    fn set_zoom(&mut self, zoom: Option<f32>, cx: &mut Context<Self>) {
        self.zoom = zoom.map(|zoom| zoom.clamp(0.05, 20.));
        cx.notify();
    }

    fn zoom_by(&mut self, by: f32, cx: &mut Context<Self>) {
        let zoom = self.zoom.unwrap_or_else(|| self.fitting());
        self.set_zoom(Some(zoom * by), cx);
    }

    fn facts(&self, facts: &[(&'static str, String)], cx: &App) -> AnyElement {
        let colors = cx.theme().colors;
        let name = self.path.rsplit(['/', '\\']).next().unwrap_or(&self.path).to_owned();
        let rows = facts.iter().map(|(label, value)| {
            h_flex().id(*label).role(Role::ListItem).aria_label(format!("{label}: {value}")).gap_4().child(div().w(px(110.)).flex_none().text_color(colors.muted_foreground).child(*label)).child(div().min_w_0().child(value.clone()))
        });
        v_flex()
            .id("facts")
            .size_full()
            .overflow_y_scroll()
            .p_6()
            .gap_4()
            .text_sm()
            .child(h_flex().gap_2().child(Icon::new(IconName::FileHeadphone).size_5()).child(div().font_weight(FontWeight::MEDIUM).child(name)))
            .child(v_flex().id("audio-details").role(Role::List).aria_label("Audio details").gap_1p5().children(rows))
            .into_any_element()
    }
}

impl Render for Media {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let name = self.path.rsplit(['/', '\\']).next().unwrap_or(&self.path).to_owned();
        let image = match &self.state {
            State::Loading => {
                let label = if self.is_sound { "Loading file" } else { "Loading image…" };
                return v_flex().id("loading").role(Role::Status).aria_label(label).size_full().items_center().justify_center().child(Spinner::new()).into_any_element();
            }
            State::Failed(reason) => {
                let title = if self.is_sound { "Unable to load audio." } else { "Unable to load image." };
                return v_flex()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .p_6()
                    .text_sm()
                    .child(div().text_color(colors.danger).child(title))
                    .child(div().text_xs().text_color(colors.muted_foreground).child(reason.clone()))
                    .child(Button::new("retry").outline().small().label("Retry").on_click(cx.listener(|this, _, _, cx| {
                        this.state = State::Loading;
                        this.load(cx);
                        cx.notify();
                    })))
                    .into_any_element();
            }
            State::Sound(facts) => return self.facts(facts, cx),
            State::Picture(image) => image.clone(),
        };
        let natural = self.natural().unwrap_or_default();
        if self.scroll.bounds().size.width == px(0.) {
            // The share that fits is known once there is a place to fit in.
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
        let picture = match self.zoom {
            None => div().size_full().p(px(MARGIN)).child(img(image).size_full().object_fit(ObjectFit::ScaleDown)),
            Some(zoom) => div().min_w_full().min_h_full().flex().items_center().justify_center().child(img(image).flex_none().w(px(natural.width * zoom)).h(px(natural.height * zoom)).object_fit(ObjectFit::Fill)),
        };
        let percent = (self.zoom.unwrap_or_else(|| self.fitting()) * 100.).round();
        let button = |id: &'static str, icon: IconName, label: &'static str| Button::new(id).ghost().small().icon(icon).accessibility_label(label).tooltip(label);
        let is_fitted = self.zoom.is_none();
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                match event.keystroke.key.as_str() {
                    "+" | "=" => this.zoom_by(ZOOM, cx),
                    "-" => this.zoom_by(1. / ZOOM, cx),
                    "0" => this.set_zoom(None, cx),
                    "1" => this.set_zoom(Some(1.), cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(
                div()
                    .id("picture")
                    .role(Role::Image)
                    .aria_label(name)
                    .flex_1()
                    .min_h_0()
                    .overflow_scroll()
                    .track_scroll(&self.scroll)
                    .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                        if event.modifiers.secondary(cx) {
                            let up = f32::from(event.delta.pixel_delta(px(20.)).y);
                            this.zoom_by((up / 200.).exp(), cx);
                            cx.stop_propagation();
                        }
                    }))
                    .child(picture),
            )
            .child(
                h_flex()
                    .flex_none()
                    .px_2()
                    .py_1()
                    .gap_1()
                    .border_t_1()
                    .border_color(colors.border)
                    .text_xs()
                    .text_color(colors.muted_foreground)
                    .child(div().flex_1().child(format!("{} × {}", natural.width, natural.height)))
                    .child(button("zoom-out", IconName::ZoomOut, "Zoom out").on_click(cx.listener(|this, _, _, cx| this.zoom_by(1. / ZOOM, cx))))
                    .child(Button::new("actual").ghost().small().label(format!("{percent}%")).accessibility_label("Actual image size").tooltip("Actual image size").on_click(cx.listener(|this, _, _, cx| this.set_zoom(Some(1.), cx))))
                    .child(button("zoom-in", IconName::ZoomIn, "Zoom in").on_click(cx.listener(|this, _, _, cx| this.zoom_by(ZOOM, cx))))
                    .child(button("fit", IconName::Scan, "Fit image").when(is_fitted, |button| button.secondary()).on_click(cx.listener(|this, _, _, cx| this.set_zoom(None, cx)))),
            )
            .into_any_element()
    }
}

/// Reads a picture, unless unpacking it would take the memory of a very large one.
pub fn decode(path: &str, bytes: Vec<u8>, svg: SvgRenderer) -> Result<Arc<RenderImage>, String> {
    let format = if extension(path) == "svg" { ImageFormat::Svg } else {
        let reader = image::ImageReader::new(Cursor::new(&bytes)).with_guessed_format().map_err(|error| error.to_string())?;
        let format = match reader.format() {
            Some(image::ImageFormat::Png) => ImageFormat::Png,
            Some(image::ImageFormat::Jpeg) => ImageFormat::Jpeg,
            Some(image::ImageFormat::WebP) => ImageFormat::Webp,
            Some(image::ImageFormat::Gif) => ImageFormat::Gif,
            Some(image::ImageFormat::Bmp) => ImageFormat::Bmp,
            Some(image::ImageFormat::Tiff) => ImageFormat::Tiff,
            Some(image::ImageFormat::Ico) => ImageFormat::Ico,
            _ => return Err("This kind of image cannot be shown here. Save it or open it in another app.".into()),
        };
        let (width, height) = reader.into_dimensions().map_err(|error| error.to_string())?;
        if u64::from(width) * u64::from(height) > PIXELS {
            return Err(format!("The image is too large to show ({width} × {height})."));
        }
        format
    };
    let bytes = if format == ImageFormat::Svg { crate::svg::without_files(bytes).ok_or("The drawing could not be read.")? } else { bytes };
    Image::from_bytes(format, bytes).to_image_data(svg).map_err(|error| error.to_string())
}

fn picture(path: &str, bytes: Vec<u8>, svg: SvgRenderer) -> State {
    decode(path, bytes, svg).map_or_else(|error| State::Failed(error.into()), State::Picture)
}

fn facts(path: &str, bytes: Vec<u8>) -> State {
    use lofty::{file::{AudioFile as _, TaggedFileExt as _}, probe::Probe, tag::Accessor as _};
    let mut facts = vec![("Size", size_label(bytes.len() as u64))];
    let read = Probe::new(Cursor::new(&bytes)).guess_file_type().map_err(|error| error.to_string()).and_then(|probe| probe.read().map_err(|error| error.to_string()));
    let file = match read {
        Ok(file) => file,
        Err(_) => {
            facts.insert(0, ("Format", extension(path).to_uppercase()));
            facts.push(("Details", "They could not be read from this file.".into()));
            return State::Sound(facts);
        }
    };
    let known = file.properties();
    let seconds = known.duration().as_secs();
    let length = if seconds >= 3600 { format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60) } else { format!("{}:{:02}", seconds / 60, seconds % 60) };
    facts.insert(0, ("Length", length));
    facts.insert(0, ("Format", format!("{:?}", file.file_type()).to_uppercase()));
    facts.extend(known.sample_rate().map(|rate| ("Sample rate", format!("{rate} Hz"))));
    facts.extend(known.channels().map(|count| ("Channels", match count { 1 => "Mono".into(), 2 => "Stereo".into(), count => count.to_string() })));
    facts.extend(known.bit_depth().map(|depth| ("Bit depth", format!("{depth} bits"))));
    facts.extend(known.audio_bitrate().map(|rate| ("Bitrate", format!("{rate} kbit/s"))));
    if let Some(tag) = file.primary_tag().or(file.first_tag()) {
        facts.extend([("Title", tag.title()), ("Artist", tag.artist()), ("Album", tag.album())].into_iter().filter_map(|(label, value)| Some((label, value?.into_owned()))));
    }
    State::Sound(facts)
}
