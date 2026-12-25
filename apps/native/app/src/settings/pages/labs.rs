use crate::settings::{Settings, look};
use gpui_kit::{assets::IconName, component::{ActiveTheme as _, Icon, h_flex, v_flex}, *};

pub fn notice(this: &Settings, cx: &mut Context<Settings>) -> Option<AnyElement> {
    if this.hub.read(cx).client("labsWarningAccepted") == true {
        return None;
    }
    let title = "These are EXPERIMENTAL features.";
    let warning = cx.theme().warning;
    let dismiss = look::icon_button("dismiss-labs", IconName::X, "Dismiss").on_click(cx.listener(|this, _, _, cx| {
        this.hub.update(cx, |hub, cx| hub.save_client([("labsWarningAccepted".into(), true.into())].into_iter().collect(), cx));
    }));
    Some(h_flex().id("labs-notice").role(Role::Alert).aria_label(title).items_start().gap_3().p_3().rounded_lg().border_1().border_color(warning.opacity(0.4)).bg(warning.opacity(0.09))
        .child(Icon::new(IconName::TriangleAlert).size_4().mt_1().text_color(warning))
        .child(v_flex().flex_1().min_w_0().gap_1().child(div().text_sm().font_weight(FontWeight::MEDIUM).child(title))
            .child(div().text_xs().child("Things here can break, change and disappear at any point")))
        .child(dismiss).into_any_element())
}
