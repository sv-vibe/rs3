//! The sites whose links open without a question.
use crate::settings::{
    Settings,
    dialogs::{Ask, Kind, ask},
    look::Sizes as _,
    table::Setting,
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    *,
};

/// The web app's contract does not know this list, so it is not saved the way other settings are.
pub fn trusted(this: &mut Settings, setting: &Setting, _: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let locked = this.shown(setting, cx).lock.is_some();
    let sites = crate::preferences::get(cx).trusted_sites.clone();
    let rows: Vec<AnyElement> = sites
        .iter()
        .enumerate()
        .map(|(index, site)| {
            let held = site.clone();
            h_flex()
                .id(("site", index))
                .role(Role::ListItem)
                .aria_label(site.clone())
                .gap_1()
                .text_sm()
                .child(div().flex_1().min_w_0().truncate().child(site.clone()))
                .child(Button::new("remove").ghost().xsmall().icon(IconName::X).disabled(locked).accessibility_label(format!("Stop trusting {site}")).tooltip("Remove").on_click(cx.listener(move |_, _, _, cx| {
                    crate::links::trust(&held, false, cx);
                    cx.notify();
                })))
                .into_any_element()
        })
        .collect();
    let note = rows.is_empty().then(|| div().text_xs().text_color(cx.theme().colors.muted_foreground).child("No trusted sites yet"));
    v_flex()
        .w_full()
        .gap_0p5()
        .children(rows)
        .children(note)
        .child(h_flex().child(Button::new("add-site").outline().xs().mt_1().icon(IconName::Plus).label("Add site").disabled(locked).on_click(cx.listener(|_, _, window, cx| add(window, cx)))))
        .into_any_element()
}

fn add(window: &mut Window, cx: &mut Context<Settings>) {
    let view = cx.entity();
    let asks = vec![Ask::new("Site", "", Kind::Line).placeholder("gitlab.example.com")];
    ask("Add trusted site", "", "Add", asks, move |given, _, cx| {
        let site = crate::links::site(given[0].text()).ok_or("Enter the name of a site, such as gitlab.example.com.")?;
        if crate::preferences::get(cx).trusted_sites.contains(&site) {
            return Err("That site is already in the list.".into());
        }
        crate::links::trust(&site, true, cx);
        view.update(cx, |_, cx| cx.notify());
        Ok(Task::ready(Ok(())))
    }, window, cx);
}
