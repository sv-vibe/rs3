use super::*;
use gpui_kit::component::{WindowExt as _, dialog::{DialogAction, DialogButtonProps, DialogClose, DialogFooter}, input::{Input, InputState, InputContentType, InputEvent}};
use rs3_wire::methods::SecretsStorePasted;
use std::{cell::{Cell, RefCell}, rc::Rc};

impl Composer {
    pub(super) fn add_secret(&self, window: &mut Window, cx: &mut Context<Self>) {
        let value = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("Paste the secret"));
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("API_KEY"));
        let thread = self.thread.clone();
        let view = cx.weak_entity();
        let first = Cell::new(true);
        let draft = self.input.read(cx).draft.value();
        let auto = Rc::new(RefCell::new(String::new()));
        let changes = {
            let (field, auto) = (name.clone(), auto.clone());
            window.subscribe(&value, cx, move |input, event, window, cx| {
                if !matches!(event, InputEvent::Change) { return; }
                if field.read(cx).value().as_ref() == auto.borrow().as_str() {
                    let next = logic::secret(&input.read(cx).value()).map_or(String::new(), |(name,_)| name.to_owned());
                    if next != *auto.borrow() {
                        *auto.borrow_mut() = next.clone();
                        field.update(cx, |state,cx| state.set_value(next,window,cx));
                    }
                }
                window.refresh();
            })
        };
        let names = window.subscribe(&name,cx,|_,event,window,_| if matches!(event,InputEvent::Change) { window.refresh(); });
        window.open_dialog(cx, move |dialog, window, cx| {
            let _retain = (&changes, &names);
            if first.replace(false) { value.focus_handle(cx).focus(window, cx); }
            let key = name.read(cx).value().trim().to_owned();
            let problem = if !key.is_empty() && (!logic::valid_key(&key) || key == value.read(cx).value().trim()) {
                Some("Use letters, digits and underscores, starting with a letter or underscore.")
            } else if draft.contains(&format!("{key} (saved in `")) { Some("This message already has a key with that name.") } else { None };
            let ready = !key.is_empty() && problem.is_none() && !value.read(cx).value().trim().is_empty() && value.read(cx).value().encode_utf16().count() <= 4096;
            let footer = DialogFooter::new().child(DialogClose::new().child(Button::new("cancel").ghost().label("Cancel")))
                .child(DialogAction::new().child(Button::new("store-secret").primary().label("Add to message").disabled(!ready)));
            let (view, thread, secret) = (view.clone(), thread.clone(), value.clone());
            let eye = value.clone();
            let shown = !value.read(cx).presentation().is_masked();
            let toggle = Button::new("reveal").ghost().icon(if shown { IconName::EyeOff } else { IconName::Eye })
                .accessibility_label(if shown { "Hide value" } else { "Show value" })
                .on_click(move |_, window, cx| eye.update(cx, |state,cx| state.toggle_masked(window,cx)));
            dialog.title("Add a secret").w(px(450.)).footer(footer)
                .button_props(DialogButtonProps::default().ok_text("Add to message").show_cancel(true))
                .child(v_flex().gap_2().text_sm()
                    .child("Kept out of chat, in a private file this agent's commands can read for 24 hours")
                    .child("Value").child(Input::new(&value).aria_label("Value").content_type(InputContentType::Password).suffix(toggle))
                    .child("Name").child(Input::new(&name).aria_label("Name"))
                    .children(problem.map(|text| div().text_xs().text_color(cx.theme().muted_foreground).child(text))))
                .on_ok(move |_,window,cx| {
                    if !ready { return false; }
                    let value = secret.read(cx).value();
                    let value = logic::secret(&value).map_or(value.trim(), |(_,value)| value);
                    view.update(cx, |this,cx| {
                        if this.thread != thread || !this.available("pastedSecretFiles",cx) || !this.suggestions.securing.insert(thread.clone()) { return false; }
                        let (env,id) = split(&thread);
                        let answer = ask::<SecretsStorePasted>(this.live(),env,json!({"threadId":id,"value":value}),cx);
                        let (key, thread) = (key.clone(), thread.clone());
                        cx.spawn_in(window, async move |this,cx| {
                            let saved = answer.await;
                            let _ = this.update_in(cx, |this,window,cx| {
                                this.suggestions.securing.remove(&thread);
                                let Ok(saved) = saved else { return cx.emit(Request::Refused("Could not secure all keys. Try again.".into())); };
                                let text = format!("{key} (saved in `{}`; read it inside commands and never print it)",saved.file);
                                if this.thread == thread { this.insert(&text, window, cx); }
                                else { this.restore(&thread,&text,cx); }
                            });
                        }).detach();
                        true
                    }).unwrap_or(false)
                })
        });
    }
}
