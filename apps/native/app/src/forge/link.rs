use super::{api::{ask, command}, widgets::told};
use crate::{live::{Live, on_thread}, model::split};
use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::{DialogAction, DialogButtonProps, DialogClose, DialogFooter},
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    *,
};
use rs3_core::forge::link::resolve;
use rs3_wire::methods::PullRequestsDetail;
use serde_json::json;
use std::{cell::{Cell, RefCell}, rc::Rc, time::Duration};

pub fn link_dialog(live: &Entity<Live>, key: &str, window: &mut Window, cx: &mut App) {
    let (env, thread) = split(key);
    if !live.read(cx).remote(key).is_some_and(|remote| remote.may("orchestration:operate") && remote.facts.lock().unwrap().capabilities.is_object()) { return; }
    let Some((own, repos)) = live.read(cx).remote(key).and_then(|remote| remote.link_projects(thread)) else {
        return told("Could not link the merge request", "Open a connected thread first.", true, window, cx);
    };
    let (live, env, thread) = (live.clone(), env.to_owned(), thread.to_owned());
    let field = cx.new(|cx| InputState::new(window, cx).placeholder("Merge request URL or #42"));
    let preview = Rc::new(RefCell::new(String::new()));
    let mut reading = None;
    let subscription = {
        let (live, env, repos, own, preview) = (live.clone(), env.clone(), repos.clone(), own.clone(), preview.clone());
        window.subscribe(&field, cx, move |field, event, window, cx| {
            if !matches!(event, InputEvent::Change) { return; }
            drop(reading.take());
            let text = field.read(cx).value();
            let (repo, number) = match resolve(&text, &own, &repos) {
                Ok(found) => found,
                Err(error) => {
                    *preview.borrow_mut() = if text.is_empty() { String::new() } else { error.into() };
                    return window.refresh();
                }
            };
            let identity = format!("{}/{} #{number}", repo.host, repo.path);
            *preview.borrow_mut() = identity.clone();
            window.refresh();
            if !repos.iter().any(|known| known.host.eq_ignore_ascii_case(&repo.host)) { return; }
            let input = json!({"projectId":repo.project, "repository":repo.path, "host":repo.host, "number":number});
            let (live, env, preview) = (live.clone(), env.clone(), preview.clone());
            reading = Some(window.spawn(cx, async move |cx| {
                cx.background_executor().timer(Duration::from_millis(300)).await;
                let Ok(answer) = cx.update(|_, cx| ask::<PullRequestsDetail>(&live, &env, input, cx)) else { return };
                if let Ok(detail) = answer.await {
                    *preview.borrow_mut() = format!("{} · {}\n{identity}", detail.title, detail.state.as_str());
                    let _ = cx.update(|window, _| window.refresh());
                }
            }));
        })
    };
    let first = Cell::new(true);
    let pending = Rc::new(Cell::new(false));
    let failure = Rc::new(RefCell::new(None::<SharedString>));
    window.open_dialog(cx, move |dialog, window, cx| {
        let _retain = &subscription;
        if first.replace(false) { field.focus_handle(cx).focus(window, cx); }
        let sending = pending.get();
        let valid = resolve(&field.read(cx).value(), &own, &repos).is_ok();
        let footer = DialogFooter::new().child(DialogClose::new().child(Button::new("cancel").outline().label("Cancel").disabled(sending)))
            .child(DialogAction::new().child(Button::new("link").primary().label("Link").disabled(!valid || sending).loading(sending)));
        let (field, live, env, thread, own, repos) = (field.clone(), live.clone(), env.clone(), thread.clone(), own.clone(), repos.clone());
        let error = failure.borrow().clone();
        let (pending, failure) = (pending.clone(), failure.clone());
        dialog.title("Link merge request").w(px(450.)).footer(footer)
            .overlay_closable(!sending).close_button(!sending)
            .on_cancel({ let pending = pending.clone(); move |_, _, _| !pending.get() })
            .button_props(DialogButtonProps::default().ok_text("Link").show_cancel(true))
            .child(v_flex().gap_3().text_sm().child("Paste a merge request URL or enter 123 / #123.")
                .child(Input::new(&field).aria_label("Merge request URL or number").disabled(sending))
                .child(div().text_color(cx.theme().muted_foreground).child(preview.borrow().clone()))
                .children(error.map(|error| div().id("link-error").role(Role::Alert).text_color(cx.theme().danger).child(error))))
            .on_ok(move |_, window, cx| {
                if pending.get() { return false; }
                if !live.read(cx).remote(&format!("{env}/")).is_some_and(|remote| remote.may("orchestration:operate")) {
                    *failure.borrow_mut() = Some("You cannot link merge requests in this environment.".into());
                    window.refresh();
                    return false;
                }
                let Ok((repo, number)) = resolve(&field.read(cx).value(), &own, &repos) else { return false };
                let url = format!("{}/-/merge_requests/{number}", repo.base);
                let request = on_thread("thread.pull-request.link", &thread, json!({"host":repo.host,"repository":repo.path,"number":number,"url":url,"source":"manual"}));
                pending.set(true);
                failure.borrow_mut().take();
                window.refresh();
                let (pending, failure) = (pending.clone(), failure.clone());
                let answer = command(&live, &env, request, cx);
                window.spawn(cx, async move |cx| {
                    let result = answer.await;
                    let _ = cx.update(|window, cx| {
                        pending.set(false);
                        match result {
                            Ok(()) => {
                                window.close_dialog(cx);
                                told("Merge request linked", url, false, window, cx);
                            }
                            Err(error) => {
                                *failure.borrow_mut() = Some(error);
                                window.refresh();
                            }
                        }
                    });
                }).detach();
                false
            })
    });
}
