//! What the window says while this computer's own server starts, or when it does not.
use crate::live::{Live, upgrading};
use gpui_kit::{
    component::{
        ActiveTheme as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::host::{Status, Trouble, server::Kind};

fn words(title: &'static str, text: String, cx: &App) -> Div {
    v_flex().gap_1().child(div().id("server-title").role(Role::Heading).aria_level(1).aria_label(title).text_lg().font_weight(FontWeight::MEDIUM).child(title)).child(div().text_sm().text_color(cx.theme().muted_foreground).child(text))
}

/// Fills the window while there is nothing else to show. `None` if the server has nothing to say.
pub fn panel(live: &Entity<Live>, cx: &App) -> Option<AnyElement> {
    let view = match live.read(cx).local_status()? {
        Status::Off | Status::Ready { .. } => return None,
        Status::Starting => words("Starting rs3", "The server on this computer is starting.".into(), cx).items_center(),
        Status::Upgrading(progress) => {
            let hint = if progress.is_long { "This step can take several minutes. " } else { "" };
            words("Upgrading your data", format!("{}. {hint}Do not close rs3.", upgrading(progress)), cx).items_center()
        }
        Status::Failing(trouble) => v_flex().w(px(560.)).max_w_full().child(report(trouble, live, cx)),
    };
    Some(v_flex().id("server").role(Role::Status).size_full().items_center().justify_center().px_6().child(view).into_any_element())
}

/// The same report beside threads that are still there to read.
pub fn details(live: &Entity<Live>, window: &mut Window, cx: &mut App) {
    let live = live.clone();
    window.open_dialog(cx, move |dialog, _, cx| {
        let Some(Status::Failing(trouble)) = live.read(cx).local_status() else { return dialog.title("rs3 runs again").w(px(420.)) };
        let report = report(trouble, &live, cx);
        dialog.w(px(600.)).child(report)
    });
}

fn report(trouble: &Trouble, live: &Entity<Live>, cx: &App) -> Div {
    let colors = cx.theme().colors;
    let title = if trouble.kind == Kind::Owned { "This rs3 home is unavailable" } else { "rs3 could not start" };
    let desk = live.read(cx).desk.clone();
    let log = desk.map(|desk| desk.log());
    let place = log.as_ref().map(|log| log.display().to_string()).unwrap_or_default();
    let output = if trouble.output.trim().is_empty() { "The server wrote no output.".to_owned() } else { trouble.output.trim().to_owned() };
    let next = if trouble.is_final { "rs3 will not try again on its own." } else { "rs3 tries again in the background." };
    let copied = format!("{}\n\nVersion {}\n\n{output}", trouble.reason, crate::VERSION);
    let retry = live.clone();
    v_flex()
        .gap_4()
        .child(words(title, trouble.reason.clone(), cx))
        .child(div().id("server-output").role(Role::Document).aria_label("Server output").max_h(px(260.)).overflow_scroll().p_3().rounded(px(8.)).bg(colors.muted).font_family(cx.theme().mono_font_family.clone()).text_xs().child(output))
        .child(div().text_xs().text_color(colors.muted_foreground).child(format!("Version {}. {next} Logs: {place}", crate::VERSION)))
        .child(
            h_flex()
                .gap_2()
                .child(Button::new("server-retry").primary().label("Try again").on_click(move |_, window, cx| {
                    retry.read(cx).retry_local();
                    window.close_all_dialogs(cx);
                }))
                .child(super::copy_button("server-copy", "Copy details", copied))
                .when_some(log.filter(|log| log.exists()), |row, log| row.child(Button::new("server-log").outline().label("Open log").on_click(move |_, _, cx| super::open_path(log.clone(), cx))))
                .child(Button::new("server-quit").ghost().label("Quit").on_click(|_, _, cx| super::quit(cx))),
        )
}
