//! Controls in the web app's sizes and colours, for the pages laid out as there.
use gpui_kit::{
    assets::IconName,
    base::{Switch as Base, SwitchThumb, SwitchTrack},
    component::{ActiveTheme as _, Icon, Selectable as _, Sizable as _, button::{Button, ButtonVariants as _}, h_flex, menu::{DropdownMenu as _, PopupMenuItem}, tooltip::Tooltip},
    prelude::FluentBuilder as _,
    *,
};
use std::rc::Rc;

/// The web's button sizes.
pub trait Sizes {
    fn sm(self) -> Self;
    fn xs(self) -> Self;
}

impl Sizes for Button {
    fn sm(self) -> Self {
        self.small().h(px(28.)).px(px(9.)).font_weight(FontWeight::MEDIUM)
    }

    fn xs(self) -> Self {
        self.xsmall().h(px(24.)).px(px(7.)).font_weight(FontWeight::MEDIUM)
    }
}

/// A button that is only an icon, 28 px wide.
pub fn icon_button(id: impl Into<ElementId>, icon: IconName, label: &'static str) -> Button {
    Button::new(id).ghost().small().size(px(28.)).p_0().tooltip(label).accessibility_label(label).child(Icon::new(icon).size(px(16.)).opacity(0.8))
}

/// What an outlined control stands on.
pub fn fill(cx: &App) -> Hsla {
    let colors = cx.theme().colors;
    if cx.theme().is_dark() { colors.input.opacity(0.32) } else { colors.popover }
}

/// The list at the side of Settings.
pub fn side(cx: &App) -> Hsla {
    let colors = cx.theme().colors;
    if cx.theme().is_dark() && colors.sidebar == colors.background { colors.popover } else { colors.sidebar }
}

/// The icon at the start of a search field.
pub fn magnifier(cx: &App) -> Div {
    div().pr(px(4.)).child(Icon::new(IconName::Search).size_4().text_color(cx.theme().colors.foreground.opacity(0.8)))
}

pub fn chevron(cx: &App) -> Icon {
    Icon::new(IconName::ChevronDown).size(px(14.)).flex_none().text_color(cx.theme().colors.muted_foreground.opacity(0.7))
}

/// A field-like button that opens a list. Its width is fixed, so rows line up.
pub fn select(id: impl Into<ElementId>, label: impl Into<SharedString>, width: f32, cx: &App) -> Button {
    Button::new(id)
        .outline()
        .small()
        .h(px(28.))
        .w(px(width))
        .px(px(9.))
        .bg(fill(cx))
        .border_color(cx.theme().colors.input)
        .child(h_flex().w_full().gap(px(6.)).child(div().flex_1().min_w_0().truncate().text_left().child(label.into())).child(chevron(cx)))
}

/// A choice inside a sentence or a page's path: a name and a chevron.
pub fn pick(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Button {
    Button::new(id).sm().max_w(px(280.)).child(h_flex().min_w_0().gap(px(6.)).child(div().min_w_0().truncate().child(label.into())).child(chevron(cx)))
}

/// "Settings / General", at the left of a dialog's header. `parts` are the places above.
pub fn crumb(text: impl Into<SharedString>, is_last: bool, cx: &App) -> Div {
    let colors = cx.theme().colors;
    div().min_w_0().truncate().text_sm().font_weight(FontWeight::MEDIUM).text_color(if is_last { colors.foreground } else { colors.muted_foreground }).child(text.into())
}

pub fn slash(cx: &App) -> Div {
    div().flex_none().text_sm().text_color(cx.theme().colors.muted_foreground).child("/")
}

/// The hint for a key.
pub fn key(text: impl Into<SharedString>, cx: &App) -> Div {
    let colors = cx.theme().colors;
    h_flex().flex_none().h(px(20.)).min_w(px(20.)).justify_center().px_1().rounded(px(4.)).bg(colors.foreground.opacity(0.07)).text_xs().font_weight(FontWeight::MEDIUM).text_color(colors.muted_foreground).child(text.into())
}

pub fn heading(text: impl Into<SharedString>) -> Stateful<Div> {
    let text = text.into();
    div().id("heading").role(Role::Heading).aria_level(2).aria_label(text.clone()).min_w_0().text_base().font_weight(FontWeight::SEMIBOLD).child(text)
}

/// The rounded box around rows.
pub fn card(cx: &App) -> Div {
    let colors = cx.theme().colors;
    div().w_full().flex().flex_col().rounded(px(12.)).border_1().border_color(colors.border.opacity(0.6)).bg(colors.popover.opacity(0.4)).overflow_hidden()
}

/// The line between rows of a card.
pub fn divided(index: usize, row: impl IntoElement, cx: &App) -> Div {
    div().w_full().when(index > 0, |line| line.border_t_1().border_color(cx.theme().colors.border.opacity(0.5))).child(row)
}

type Change = Rc<dyn Fn(&bool, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Switch {
    id: ElementId,
    is_on: bool,
    is_disabled: bool,
    is_small: bool,
    label: SharedString,
    tooltip: Option<SharedString>,
    change: Option<Change>,
}

impl Switch {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self { id: id.into(), is_on: false, is_disabled: false, is_small: false, label: "".into(), tooltip: None, change: None }
    }

    pub fn checked(mut self, is_on: bool) -> Self {
        self.is_on = is_on;
        self
    }

    pub fn disabled(mut self, is_disabled: bool) -> Self {
        self.is_disabled = is_disabled;
        self
    }

    pub fn small(mut self) -> Self {
        self.is_small = true;
        self
    }

    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = label.into();
        self
    }

    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    pub fn on_click(mut self, change: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        self.change = Some(Rc::new(change));
        self
    }
}

impl RenderOnce for Switch {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = cx.theme().colors;
        let thumb = if self.is_small { 12. } else { 14. };
        let color = if self.is_on || !cx.theme().is_dark() { colors.background } else { colors.muted_foreground };
        let ring = colors.ring;
        Base::new(self.id.clone())
            .checked(self.is_on)
            .disabled(self.is_disabled)
            .accessibility_label(self.label)
            .when_some(self.change, |base, change| base.on_change(move |on, _, window, cx| change(&on, window, cx)))
            .when_some(self.tooltip, |base, text| base.tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx)))
            .flex_none()
            .rounded_full()
            .focus_visible(move |base| base.shadow(vec![BoxShadow { color: ring, offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(2.), inset: false }]))
            .child(
                SwitchTrack::new((self.id, "track"))
                    .checked(self.is_on)
                    .flex()
                    .items_center()
                    .w(px(thumb * 2. + 2.))
                    .h(px(thumb + 4.))
                    .p(px(2.))
                    .rounded_full()
                    .bg(if self.is_on { colors.primary } else { colors.input })
                    .when(self.is_on, |track| track.justify_end())
                    .when(self.is_disabled, |track| track.opacity(0.64))
                    .child(SwitchThumb::new(self.is_on).flex_none().size(px(thumb)).rounded_full().bg(color)),
            )
    }
}

/// Two or three views of one page, side by side, one of them chosen.
pub fn segments(id: &'static str, name: &'static str, choices: &[(&'static str, bool)], pick: impl Fn(usize, &mut Window, &mut App) + 'static, cx: &App) -> AnyElement {
    let colors = cx.theme().colors;
    let pick = Rc::new(pick);
    h_flex()
        .id(id)
        .role(Role::RadioGroup)
        .aria_label(name)
        .flex_none()
        .h(px(28.))
        .p(px(2.))
        .rounded(px(8.))
        .gap(px(2.))
        .bg(colors.input.opacity(0.4))
        .children(choices.iter().enumerate().map(|(index, (label, is_chosen))| {
            let pick = pick.clone();
            Button::new(*label)
                .ghost()
                .small()
                .h(px(24.))
                .px(px(10.))
                .rounded(px(6.))
                .label(*label)
                .font_weight(FontWeight::MEDIUM)
                .selected(*is_chosen)
                .aria_selected(*is_chosen)
                .text_color(if *is_chosen { colors.foreground } else { colors.muted_foreground })
                .when(*is_chosen, |button| button.bg(if cx.theme().is_dark() { colors.input.opacity(0.72) } else { colors.background }))
                .on_click(move |_, window, cx| pick(index, window, cx))
        }))
        .into_any_element()
}

/// The same choice as [`segments`] where the header has no room for them.
pub fn menu(id: &'static str, name: &'static str, choices: &[(&'static str, bool)], pick: impl Fn(usize, &mut App) + 'static, cx: &App) -> AnyElement {
    let choices = choices.to_vec();
    let now = choices.iter().find(|(_, is_chosen)| *is_chosen).map_or("", |(label, _)| label);
    let pick = Rc::new(pick);
    self::pick(id, now, cx)
        .outline()
        .accessibility_label(format!("{name}: {now}"))
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            choices.iter().enumerate().fold(menu, |menu, (index, (label, is_chosen))| {
                let pick = pick.clone();
                menu.item(PopupMenuItem::new(*label).checked(*is_chosen).on_click(move |_, _, cx| pick(index, cx)))
            })
        })
        .into_any_element()
}

/// An icon on a small stack of cards, over a page with nothing to show.
pub fn stacked(icon: IconName, cx: &App) -> Div {
    let colors = cx.theme().colors;
    let card = |inset: f32| div().absolute().rounded(px(7.)).border_1().border_color(colors.border).bg(colors.popover).top(px(inset)).bottom(px(inset));
    div()
        .relative()
        .w(px(48.))
        .h(px(36.))
        .mb_6()
        .child(card(5.).left_0().w(px(24.)))
        .child(card(5.).right_0().w(px(24.)))
        .child(card(0.).left(px(6.)).w(px(36.)).flex().items_center().justify_center().child(Icon::new(icon).size(px(18.))))
}

/// What stands in place of a list with nothing in it.
pub fn empty(icon: IconName, title: &'static str, text: &'static str, cx: &App) -> Div {
    let words = div().max_w(px(448.)).text_sm().line_height(px(20.)).text_center().text_color(cx.theme().colors.muted_foreground).child(text);
    gpui_kit::component::v_flex().w_full().items_center().px_6().py_8().gap_1().child(stacked(icon, cx)).child(div().text_sm().font_weight(FontWeight::MEDIUM).child(title)).child(words)
}
