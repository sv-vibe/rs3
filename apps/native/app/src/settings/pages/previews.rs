//! Small drawings of what a colour scheme or a theme looks like.
use crate::settings::{look::fill, palette::Palette};
use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme as _, Icon},
    prelude::FluentBuilder as _,
    *,
};

/// What a drawing takes from a theme.
#[derive(Clone, Copy)]
pub struct Paint {
    canvas: Hsla,
    side: Hsla,
    surface: Hsla,
    accent: Hsla,
    message: Hsla,
    action: Hsla,
}

impl Paint {
    /// The product's own colours, or a theme's where it has them.
    pub fn new(theme: Option<&Palette>, dark: bool) -> Self {
        let [canvas, side, surface, accent, message, action] = if dark { [0x0a0a0a, 0x0f0f10, 0x121212, 0x1c1c1f, 0x27272a, 0x8b9cff] } else { [0xfcfcfc, 0xfafafa, 0xffffff, 0xf4f4f5, 0xe4e4e7, 0x4f46e5] };
        let of = |role: &str, own: u32| theme.and_then(|theme| theme.get(role)).unwrap_or(rgb(own).into());
        let action = theme.and_then(|theme| theme.get("messageAction").or(theme.get("accent"))).unwrap_or(rgb(action).into());
        Self { canvas: of("canvas", canvas), side: of("sidebar", side), surface: of("surface", surface), accent: of("accent", accent), message: of("messageSurface", message), action }
    }
}

/// The app's window in outline. `width` is the drawing's, which half of it may be cut from.
fn window(paint: Paint, width: f32, height: f32) -> Div {
    let line = hsla(0., 0., 0.5, 0.25);
    let block = |x: f32, y: f32, w: f32, h: f32| div().absolute().left(px(width * x)).top(px(height * y)).w(px(width * w)).h(px(height * h));
    let boxed = |x, y, w, h| block(x, y, w, h).bg(paint.surface).border_1().border_color(line);
    let rows = [rgb(0x34d399).into(), paint.action, rgb(0xfbbf24).into()].into_iter().enumerate().map(move |(index, color): (usize, Hsla)| {
        let y = 0.08 + 0.46 * (0.18 + index as f32 * 0.3);
        [block(0.772, y - 0.013, 0.014, 0.026).rounded_full().bg(color.opacity(0.55)), block(0.80, y - 0.014, 0.085, 0.028).rounded(px(2.)).bg(line)]
    });
    div()
        .absolute()
        .left_0()
        .top_0()
        .w(px(width))
        .h(px(height))
        .bg(paint.canvas)
        .child(block(0., 0., 0.22, 1.).bg(paint.side).border_r_1().border_color(line))
        .child(boxed(0.03, 0.08, 0.16, 0.08).rounded(px(6.)))
        .child(block(0.03, 0.22, 0.16, 0.07).rounded(px(6.)).bg(paint.accent))
        .child(block(0.03, 0.32, 0.16, 0.07).rounded(px(6.)).bg(paint.message.opacity(0.7)))
        .child(block(0.03, 0.42, 0.16, 0.07).rounded(px(6.)).bg(paint.message.opacity(0.5)))
        .child(block(0.48, 0.11, 0.24, 0.09).rounded(px(8.)).bg(paint.message))
        .child(block(0.27, 0.28, 0.34, 0.05).rounded(px(4.)).bg(line))
        .child(block(0.27, 0.38, 0.26, 0.05).rounded(px(4.)).bg(line))
        .child(boxed(0.26, 0.77, 0.68, 0.15).rounded(px(6.)))
        .child(block(0.275, 0.825, 0.22, 0.04).rounded_full().bg(line.opacity(0.7)))
        .child(block(0.875, 0.8, 0.0475, 0.0875).rounded_full().bg(paint.action))
        .child(boxed(0.75, 0.08, 0.2, 0.46).rounded(px(8.)))
        .children(rows.flatten().collect::<Vec<_>>())
}

/// One look, or two of them split down the middle.
pub fn wireframe(looks: &[Paint], width: f32, cx: &App) -> AnyElement {
    const HEIGHT: f32 = 140.;
    let whole = div().relative().w(px(width)).h(px(HEIGHT)).rounded(px(8.)).overflow_hidden().border_1().border_color(cx.theme().colors.border.opacity(0.6));
    match looks {
        [left, right] => {
            let half = (width / 2.).round();
            whole
                .child(window(*right, width, HEIGHT))
                .child(div().absolute().left_0().top_0().w(px(half)).h_full().overflow_hidden().child(window(*left, width, HEIGHT)))
                .into_any_element()
        }
        looks => whole.children(looks.first().map(|look| window(*look, width, HEIGHT))).into_any_element(),
    }
}

/// A theme's light or dark half as a coloured circle that can be chosen.
pub fn circle(id: String, label: String, paint: Paint, dark: bool, is_chosen: bool, choose: impl Fn(&mut Window, &mut App) + 'static, cx: &App) -> AnyElement {
    let colors = cx.theme().colors;
    let layer = |angle: f32, color: Hsla| div().absolute().inset_0().rounded_full().bg(linear_gradient(angle, linear_color_stop(color, 0.), linear_color_stop(color.opacity(0.), 0.7)));
    let ball = div().relative().size(px(52.)).rounded_full().overflow_hidden().bg(paint.canvas).child(layer(45., paint.action.opacity(0.5))).child(layer(225., paint.accent));
    let badge = is_chosen.then(|| {
        let icon = Icon::new(if dark { IconName::Moon } else { IconName::Sun }).size(px(10.));
        div().absolute().right(px(1.)).bottom(px(1.)).size(px(16.)).flex().items_center().justify_center().rounded_full().border_1().border_color(colors.border).bg(colors.background).child(icon)
    });
    let tip: SharedString = label.clone().into();
    div()
        .id(ElementId::Name(id.into()))
        .role(Role::Button)
        .aria_label(label)
        .aria_toggled(if is_chosen { accesskit::Toggled::True } else { accesskit::Toggled::False })
        .tab_index(0)
        .focusable()
        .relative()
        .size(px(68.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_2()
        .border_color(if is_chosen { colors.ring } else { hsla(0., 0., 0., 0.) })
        .cursor_pointer()
        .hover(|ring| ring.bg(fill(cx)))
        .focus_visible(|ring| ring.border_color(colors.foreground.opacity(0.6)))
        .tooltip(move |window, cx| component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            choose(window, cx);
        })
        .child(ball)
        .when_some(badge, |ring, badge| ring.child(badge))
        .into_any_element()
}
