//! The dialog that adds a node to a group: its address, then only what that machine still needs.
use super::nodes::{may_give_access, shown_name};
use crate::{
    live::{Live, Notice, describe},
    settings::{
        Settings,
        hub::Hub,
        look::{Sizes as _, icon_button},
        rows::choice,
        rpc::{AddNode, AuthorizeNode, CheckNode, GroupKey},
    },
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::{Dialog, DialogButtonProps, DialogFooter},
        h_flex,
        input::{Input, InputContentType, InputEvent, InputState},
        v_flex,
    },
    *,
};
use rs3_core::{net::CallError, settings::nodes::{self, BAD_ADDRESS, Step, fingerprint_command, is_at, next, parse}, store::SavedEnvironment};
use rs3_wire::generated::{NodeGroupNodeCheck as Check, NodeGroupNodeCheckSignIn as SignIn};
use serde_json::{Value, json};

/// A machine this app is connected to that is not in the group.
struct Candidate {
    id: String,
    label: SharedString,
    saved: Option<SavedEnvironment>,
}

enum Asking {
    Address,
    Confirm(Check),
    Password(Check),
    Command(Check),
}

#[derive(Clone, Copy, PartialEq)]
enum Busy {
    Checking,
    Adding,
}

struct Join {
    hub: Entity<Hub>,
    /// Outlives Settings, to tell how it went once that is closed.
    live: Entity<Live>,
    /// The member that does the work.
    host: String,
    host_label: SharedString,
    group: String,
    candidates: Vec<Candidate>,
    picked: Option<usize>,
    address: Entity<InputState>,
    password: Entity<InputState>,
    asking: Asking,
    busy: Option<Busy>,
    error: Option<SharedString>,
    /// The machine whose own server could not let the group in, so SSH is asked next.
    not_through: Option<String>,
    back: FocusHandle,
}

/// What a failed step means for the next one.
struct Failed {
    text: String,
    reason: String,
}

fn failed(error: CallError<Value>) -> Failed {
    match &error {
        CallError::Lost | CallError::NotConnected => Failed { text: "The connection was lost before the answer came. Look at the list of nodes before you try again.".into(), reason: String::new() },
        CallError::Failed(value) => Failed { text: describe(&error), reason: value["reason"].as_str().unwrap_or_default().into() },
        _ => Failed { text: describe(&error), reason: String::new() },
    }
}

pub fn open(this: &Settings, host: &str, group: &str, members: &[String], window: &mut Window, cx: &mut Context<Settings>) {
    let hub = this.hub.read(cx);
    let live = hub.live.clone();
    let saved = live.read(cx).saved();
    let candidates = hub.remotes.iter().filter(|remote| remote.is_connected() && remote.can("nodeGroups") && !members.contains(&remote.id));
    let candidates = candidates.map(|remote| Candidate { id: remote.id.clone(), label: shown_name(this, &remote.id, &remote.label), saved: saved.iter().find(|saved| saved.id == remote.id).cloned() }).collect();
    let host_label = hub.remote(host).map(|remote| remote.label.clone()).unwrap_or_default();
    let (hub, host, group) = (this.hub.clone(), host.to_owned(), group.to_owned());
    let view = cx.new(|cx| {
        let address = cx.new(|cx| InputState::new(window, cx).placeholder("user@host"));
        let password = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("Password"));
        for field in [&address, &password] {
            cx.subscribe_in(field, window, |this: &mut Join, _, event, window, cx| if matches!(event, InputEvent::Change) {
                if this.busy.is_none() {
                    this.error = None;
                }
                cx.notify();
                window.refresh();
            })
            .detach();
        }
        Join { hub, live, host, host_label, group, candidates, picked: None, address, password, asking: Asking::Address, busy: None, error: None, not_through: None, back: cx.focus_handle() }
    });
    let starts = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if starts.replace(false) {
            view.read(cx).address.focus_handle(cx).focus(window, cx);
        }
        draw(&view, dialog, cx)
    });
}

impl Join {
    fn typed(&self, cx: &App) -> String {
        self.address.read(cx).value().trim().to_owned()
    }

    /// The machine this app is connected to that is about to be added, if it is one.
    fn connected(&self, cx: &App) -> Option<&Candidate> {
        let typed = self.typed(cx);
        self.picked.map(|picked| &self.candidates[picked]).or_else(|| self.candidates.iter().find(|candidate| candidate.saved.as_ref().is_some_and(|saved| is_at(saved, &typed))))
    }

    fn pick(&mut self, picked: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.picked = picked;
        self.error = None;
        let address = picked.and_then(|picked| nodes::suggested(self.candidates[picked].saved.as_ref()?)).unwrap_or_default();
        self.address.update(cx, |field, cx| field.set_value(address, window, cx));
        self.address.focus_handle(cx).focus(window, cx);
        window.refresh();
    }

    fn ask(&mut self, asking: Asking, window: &mut Window, cx: &mut Context<Self>) {
        self.password.update(cx, |password, cx| password.set_value("", window, cx));
        match &asking {
            Asking::Address => self.address.focus_handle(cx).focus(window, cx),
            Asking::Password(_) => self.password.focus_handle(cx).focus(window, cx),
            Asking::Confirm(_) | Asking::Command(_) => self.back.focus(window, cx),
        }
        (self.asking, self.error) = (asking, None);
        window.refresh();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        match &self.asking {
            Asking::Address => self.check(window, cx),
            Asking::Confirm(check) => self.proceed(check.clone(), true, window, cx),
            Asking::Command(check) => {
                let check = check.clone();
                self.add(&check, json!({ "type": "ssh", "hostKey": check.host_key.key }), window, cx);
            }
            Asking::Password(check) => {
                let (check, password) = (check.clone(), self.password.read(cx).value());
                if !password.is_empty() {
                    self.add(&check, json!({ "type": "password", "hostKey": check.host_key.key, "password": password.as_ref() }), window, cx);
                }
            }
        }
    }

    fn check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let address = self.typed(cx);
        if parse(&address).is_none() {
            self.error = Some(BAD_ADDRESS.into());
            return window.refresh();
        }
        (self.busy, self.error) = (Some(Busy::Checking), None);
        window.refresh();
        let work = self.hub.read(cx).try_call::<CheckNode>(&self.host, json!({ "address": address }), cx);
        cx.spawn_in(window, async move |this, cx| {
            let answer = work.await.map_err(|error| failed(error).text).and_then(|check| serde_json::from_value::<Check>(check).map_err(|error| error.to_string()));
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = None;
                match answer {
                    Ok(check) => this.proceed(check, false, window, cx),
                    Err(why) => this.error = Some(why.into()),
                }
                window.refresh();
            });
        })
        .detach();
    }

    fn proceed(&mut self, check: Check, is_confirmed: bool, window: &mut Window, cx: &mut Context<Self>) {
        let through = self.connected(cx).map(|candidate| candidate.id.clone()).filter(|id| Some(id) != self.not_through.as_ref() && may_give_access(self.hub.read(cx), id));
        match (next(&check, through.is_some(), is_confirmed), through) {
            (Step::App, Some(node)) => self.add_through(&check, node, window, cx),
            (Step::Ready | Step::App, _) => self.add(&check, json!({ "type": "ssh", "hostKey": check.host_key.key }), window, cx),
            (Step::Confirm, _) => self.ask(Asking::Confirm(check), window, cx),
            (Step::Password, _) => self.ask(Asking::Password(check), window, cx),
            (Step::Command, _) => self.ask(Asking::Command(check), window, cx),
        }
    }

    fn add(&mut self, check: &Check, enrolment: Value, window: &mut Window, cx: &mut Context<Self>) {
        let work = self.hub.read(cx).try_call::<AddNode>(&self.host, json!({ "address": check.address, "enrolment": enrolment }), cx);
        self.finish(work, |this, reason, window, cx| {
            this.password.update(cx, |password, cx| password.set_value("", window, cx));
            // What was confirmed no longer holds.
            if reason == "host_key_changed" {
                let error = this.error.take();
                this.ask(Asking::Address, window, cx);
                this.error = error;
            }
        }, window, cx);
    }

    /// The app carries the key between the two servers, so nobody types a password.
    fn add_through(&mut self, check: &Check, node: String, window: &mut Window, cx: &mut Context<Self>) {
        let (hub, host, address, id) = (self.hub.clone(), self.host.clone(), check.address.clone(), node.clone());
        let work = cx.spawn(async move |_, cx| {
            let key = hub.read_with(cx, |hub, cx| hub.try_call::<GroupKey>(&host, json!({}), cx)).await?;
            let node = hub.read_with(cx, |hub, cx| hub.try_call::<AuthorizeNode>(&id, key, cx)).await?;
            hub.read_with(cx, |hub, cx| hub.try_call::<AddNode>(&host, json!({ "address": address, "enrolment": { "type": "app", "node": node } }), cx)).await
        });
        self.finish(work, move |this, reason, _, _| if !["already_in_group", "already_member"].contains(&reason) {
            this.not_through = Some(node);
        }, window, cx);
    }

    /// Waits for the node to be added. Closing the dialog does not stop that.
    fn finish(&mut self, work: Task<Result<Value, CallError<Value>>>, on_failure: impl FnOnce(&mut Self, &str, &mut Window, &mut Context<Self>) + 'static, window: &mut Window, cx: &mut Context<Self>) {
        (self.busy, self.error) = (Some(Busy::Adding), None);
        window.refresh();
        let (live, address) = (self.live.clone(), self.typed(cx));
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await.map_err(failed);
            let Some(this) = this.upgrade() else {
                if let Err(Failed { text, .. }) = result {
                    live.update(cx, |live, cx| live.tell(Notice::failed(format!("Could not add {address}"), text), cx));
                }
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = None;
                match result {
                    Ok(_) => window.close_dialog(cx),
                    Err(Failed { text, reason }) => {
                        this.error = Some(text.into());
                        on_failure(this, &reason, window, cx);
                    }
                }
                window.refresh();
            });
        })
        .detach();
    }
}

fn command(id: &'static str, text: String, cx: &App) -> impl IntoElement {
    let colors = cx.theme().colors;
    h_flex()
        .w_full()
        .items_start()
        .gap_2()
        .rounded(px(8.))
        .border_1()
        .border_color(colors.border)
        .bg(colors.muted.opacity(0.5))
        .p_2()
        .child(div().flex_1().min_w_0().py(px(3.)).text_xs().line_height(relative(1.5)).font_family(cx.theme().mono_font_family.clone()).child(text.clone()))
        .child(icon_button(id, IconName::Copy, "Copy command").on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))))
}

fn draw(view: &Entity<Join>, dialog: Dialog, cx: &mut App) -> Dialog {
    let this = view.read(cx);
    let colors = cx.theme().colors;
    let is_busy = this.busy.is_some();
    let act = |run: fn(&mut Join, &mut Window, &mut Context<Join>)| {
        let view = view.clone();
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| view.update(cx, |this, cx| run(this, window, cx))
    };
    let field = |name: &'static str, body: AnyElement| v_flex().w_full().gap_1p5().child(div().text_sm().font_weight(FontWeight::MEDIUM).child(name)).child(body);
    let host = &this.host_label;
    let (title, text, ok, body): (_, String, _, Vec<AnyElement>) = match &this.asking {
        Asking::Address => {
            let mut body = vec![];
            if !this.candidates.is_empty() {
                let names = std::iter::once("Another machine".into()).chain(this.candidates.iter().map(|candidate| candidate.label.clone()));
                let current = this.picked.map_or(0, |picked| picked + 1);
                let options: Vec<(SharedString, bool, Option<SharedString>)> = names.enumerate().map(|(index, name)| (name, index == current, None)).collect();
                let picked = options[current].0.clone();
                let view = view.clone();
                let menu = choice("machine", "Machine", picked, options, is_busy, move |index, window, cx| view.update(cx, |this, cx| this.pick(index.checked_sub(1), window, cx)), cx);
                body.push(field("Machine", h_flex().child(menu).into_any_element()).into_any_element());
            }
            let input = Input::new(&this.address).font_family(cx.theme().mono_font_family.clone()).aria_label("SSH address").disabled(is_busy);
            let hint = div().text_xs().text_color(colors.muted_foreground).child(format!("A name or address {host} can reach, or an alias from its SSH config."));
            body.push(field("SSH address", input.into_any_element()).child(hint).into_any_element());
            ("Add node", format!("{host} signs in there over SSH. Agents on every node of {} can then work on the new one with full access, and its agents on them.", this.group), "Continue", body)
        }
        Asking::Confirm(check) => {
            let print = div().w_full().rounded(px(8.)).border_1().border_color(colors.border).bg(colors.muted.opacity(0.5)).px_3().py(px(10.)).text_sm().font_family(cx.theme().mono_font_family.clone()).child(check.host_key.fingerprint.clone());
            let compare = command("copy-compare", fingerprint_command(&check.host_key.key), cx);
            let body = vec![field("Fingerprint it answers with", print.into_any_element()).into_any_element(), field("Run this on the machine to compare", compare.into_any_element()).into_any_element()];
            ("Is this the right machine?", format!("{host} has not connected to {} before. Compare the fingerprint before you go on.", check.address), "It matches", body)
        }
        Asking::Password(check) => {
            let mut body = vec![field("Password", Input::new(&this.password).content_type(InputContentType::Password).aria_label("Password").disabled(is_busy).into_any_element()).into_any_element()];
            if check.command.is_some() {
                let (view, check) = (view.clone(), check.clone());
                body.push(h_flex().child(Button::new("command-instead").outline().xs().label("Run a command there instead").disabled(is_busy).on_click(move |_, window, cx| view.update(cx, |this, cx| this.ask(Asking::Command(check.clone()), window, cx)))).into_any_element());
            }
            ("Sign in once", format!("The password for {} is used once, to let the group's nodes in with their own keys. rs3 does not store it.", check.address), "Add node", body)
        }
        Asking::Command(check) => {
            let body = check.command.iter().map(|text| command("copy-command", text.clone(), cx).into_any_element()).collect();
            let text = if check.sign_in == SignIn::Command { format!("{} takes no password. Run this command there,", check.address) } else { format!("Run this command on {},", check.address) };
            ("Run one command there", format!("{text} as the user rs3 runs as, then continue."), "I ran it", body)
        }
    };
    let is_first = matches!(this.asking, Asking::Address);
    let is_question = matches!(this.asking, Asking::Confirm(_));
    let is_empty = match &this.asking {
        Asking::Address => this.typed(cx).is_empty(),
        Asking::Password(_) => this.password.read(cx).value().is_empty(),
        _ => false,
    };
    let ok = match this.busy {
        Some(Busy::Checking) => "Checking…",
        Some(Busy::Adding) => "Adding…",
        None => ok,
    };
    let left = if is_first {
        Button::new("cancel").outline().label(if this.busy == Some(Busy::Adding) { "Close" } else { "Cancel" }).on_click(|_, window, cx| window.close_dialog(cx))
    } else {
        Button::new("back").outline().label("Back").track_focus(&this.back).disabled(is_busy).on_click(act(|this, window, cx| this.ask(Asking::Address, window, cx)))
    };
    let footer = DialogFooter::new().child(left).child(Button::new("next").primary().label(ok).disabled(is_busy || is_empty).on_click(act(Join::submit)));
    let error = this.error.clone().map(|error| {
        let more = if is_first && this.not_through.is_some() && this.not_through.as_ref() == this.connected(cx).map(|candidate| &candidate.id) { " Continue to sign in over SSH instead." } else { "" };
        let error = SharedString::from(format!("{error}{more}"));
        div().id("join-error").role(Role::Alert).aria_label(error.clone()).text_sm().text_color(colors.danger).child(error)
    });
    let waiting = (this.busy == Some(Busy::Adding)).then(|| {
        let text = "Starting rs3 there if needed and linking both machines. This can take a minute, and goes on if you close this.";
        div().id("joining").role(Role::Status).aria_label(text).text_sm().text_color(colors.muted_foreground).child(text)
    });
    let body = v_flex().w_full().gap_4().child(div().text_sm().text_color(colors.muted_foreground).child(text)).children(body).children(error).children(waiting);
    let submit = view.clone();
    dialog.title(title).w(px(500.)).overlay_closable(false).child(body).footer(footer).button_props(DialogButtonProps::default().show_cancel(true)).on_ok(move |_, window, cx| {
        // Enter never confirms a fingerprint nobody has read.
        if !is_question {
            submit.update(cx, |this, cx| this.submit(window, cx));
        }
        false
    })
}
