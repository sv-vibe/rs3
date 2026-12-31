//! How each card looks, and which of its controls do what.
use super::{
    super::{
        Answer, Approval, ApprovalKind, Decision, MoveRequest, Override, Questions, SecretRequest, Unsupported,
        answers::{self, allows_text, decisions, option_value, secret_fields, secret_page},
        text::{self, Named},
    },
    Pane, digit, ids, kind_words,
};
use crate::theme;
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputContentType, Textarea},
        menu::{DropdownMenu as _, PopupMenuItem},
        scroll::ScrollableElement as _,
        text::TextView,
        v_flex,
    },
    prelude::FluentBuilder,
    *,
};

const PROCESS_GONE: &str = "Provider process is gone. Interrupt or restart the run to respond.";

fn card(id: (&'static str, u64), label: SharedString, focus: &FocusHandle, cx: &App) -> impl InteractiveElement + ParentElement + Styled + IntoElement + FluentBuilder + use<> {
    let colors = cx.theme().colors;
    v_flex().id(id).test_support().role(Role::Group).aria_label(label).track_focus(focus).flex_none().w_full().gap(px(10.)).p_3().rounded(px(12.)).border_1().border_color(colors.border).bg(theme::look(cx).composer).text_sm()
}

/// An area the size of its content that scrolls past `160px`, also with the arrow keys.
fn scroll_box(id: impl Into<ElementId>, (scroll, focus): &(ScrollHandle, FocusHandle), window: &Window, cx: &App) -> gpui_kit::Stateful<Div> {
    let ring = focus.is_focused(window) && window.last_input_was_keyboard();
    let handle = scroll.clone();
    div()
        .id(id)
        .max_h(px(160.))
        .overflow_y_scroll()
        .track_scroll(scroll)
        .track_focus(focus)
        .rounded(px(6.))
        .border_1()
        .border_color(if ring { cx.theme().ring } else { transparent_black() })
        .on_key_down(move |event, window, cx| {
            let page = handle.bounds().size.height;
            let by = match event.keystroke.key.as_str() {
                "up" => px(-20.),
                "down" => px(20.),
                "pageup" => -page,
                "pagedown" | "space" => page,
                "home" => -handle.max_offset().y,
                "end" => handle.max_offset().y,
                _ => return,
            };
            let y = (handle.offset().y - by).clamp(-handle.max_offset().y, px(0.));
            handle.set_offset(point(px(0.), y));
            window.refresh();
            cx.stop_propagation();
        })
}

fn named(text: &Named, cx: &App) -> StyledText {
    let warning = crate::theme::warning(cx);
    let style = HighlightStyle { color: Some(warning), background_color: Some(warning.opacity(0.15)), ..Default::default() };
    StyledText::new(text.text.clone()).with_highlights(text.names.iter().map(|run| (run.clone(), style)))
}

fn markdown(id: impl Into<ElementId>, text: &str, pane: WeakEntity<Pane>) -> TextView {
    TextView::markdown(id, text.to_owned())
        .selectable(true)
        // A picture's address could be a public host, and nothing is loaded that the user did not ask for.
        .image_source(|_| ImageSource::Resource(Resource::Embedded("".into())))
        .link_tooltip(|url, window, cx| crate::links::tooltip(url, window, cx))
        .on_link_click(move |url, _, window, cx| {
            let _ = pane.update(cx, |pane, cx| pane.open_link(url.to_string(), window, cx));
        })
}

impl Pane {
    fn open_link(&self, url: String, window: &Window, cx: &mut App) {
        let scope = self.scope.clone();
        self.tell(window, cx, move |host, _, cx| host.open_link(&scope, &url, cx));
    }

    fn error(&self, id: &SharedString, cx: &App) -> Option<impl IntoElement + use<>> {
        let error = self.errors.get(&self.key(id))?.clone();
        let danger = cx.theme().danger;
        Some(div().id("error").test_support().role(Role::Alert).aria_label(error.clone()).text_xs().text_color(danger).child(error))
    }

    fn approval(&mut self, approval: &Approval, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme().colors;
        let (name, detail_name) = kind_words(&approval.kind);
        let name = if approval.hooks.is_some() { "Push hooks approval" } else { name };
        let label: SharedString = approval.from.as_ref().map_or(name.into(), |from| format!("Approval from {from}").into());
        let id = &approval.request;
        let muted = colors.muted_foreground;
        let explained = self.explained.contains(id);
        let head = h_flex()
            .items_start()
            .gap_2()
            .child(Icon::new(IconName::Shield).size_4().mt(px(2.)).flex_none().text_color(crate::theme::warning(cx)))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .flex_wrap()
                    .gap_x_2()
                    .child(div().font_weight(FontWeight::MEDIUM).child(name))
                    .children(approval.app.clone().map(|app| div().text_xs().text_color(muted).child(app)))
                    .children(approval.from.clone().map(|from| {
                        let thread = approval.thread.clone();
                        h_flex().gap_1().text_xs().text_color(muted).child("Approval needed from").child(
                            Button::new("subagent").link().xsmall().label(from).on_click(cx.listener(move |this, _, window, cx| {
                                let thread = thread.clone();
                                let scope = this.scope.clone();
                                this.tell(window, cx, move |host, window, cx| host.open_thread(&scope, &thread, window, cx));
                            })),
                        )
                    })),
            )
            .children(approval.despite_full_access.is_some().then(|| {
                let id = id.clone();
                Button::new("why").link().xsmall().label("Why am I being asked this?").aria_expanded(explained).on_click(cx.listener(move |this, _, _, cx| {
                    if !this.explained.remove(&id) {
                        this.explained.insert(id.clone());
                    }
                    cx.notify();
                }))
            }));
        let inner = v_flex().gap_2().px(px(10.)).py_2().rounded(px(8.)).border_1().border_color(colors.border).bg(colors.background).text_xs();
        let body = if let Some(hooks) = &approval.hooks {
            let mono = cx.theme().mono_font_family.clone();
            let row = |name: &'static str, prefix: Option<String>, code: &str| {
                let shown = text::shown(code);
                let cut = shown.cut.map(|(hidden, end)| v_flex().child(div().text_color(crate::theme::warning(cx)).child(format!("… {hidden} characters are not shown. The text ends with:"))).child(named(&end, cx)));
                let label = format!("{name}: {}{code}", prefix.as_ref().map_or(String::new(), |prefix| format!("{prefix} ")));
                h_flex()
                    .id(SharedString::from(label.clone()))
                    .role(Role::Label)
                    .aria_label(label)
                    .items_start()
                    .gap_3()
                    .child(div().w(px(100.)).flex_none().text_color(muted).child(name))
                    .child(h_flex().flex_1().min_w_0().flex_wrap().gap_x_2().children(prefix).child(v_flex().min_w_0().font_family(mono.clone()).child(named(&shown.start, cx)).children(cut)))
            };
            inner
                .child("Run this repository's push hooks?")
                .child(row("Branch", None, &hooks.branch))
                .children(hooks.files.iter().map(|file| row("Hook file", None, file)))
                .children(hooks.commands.iter().map(|hook| row("Configured hook", Some(hook.name.clone()), &hook.command)))
        } else {
            let command = approval.kind == ApprovalKind::Command;
            let (raw, shown) = self.shown[id].clone();
            let mut text = |end: bool, text: &Named, cx: &mut Context<Self>| {
                let new = || {
                    let scroll = ScrollHandle::new();
                    if end {
                        scroll.scroll_to_bottom();
                    }
                    (scroll, cx.focus_handle().tab_index(0).tab_stop(true))
                };
                let scroll = self.scrolls.entry((id.clone(), end)).or_insert_with(new).clone();
                let clipped = scroll.0.max_offset().y > px(1.);
                let label = format!("{detail_name}: {}", text.text.chars().take(4000).collect::<String>());
                let area = scroll_box(if end { "end" } else { "detail" }, &scroll, window, cx)
                    .role(Role::Document)
                    .aria_label(label)
                    .line_height(px(20.))
                    .when(command, |area| area.font_family(cx.theme().mono_font_family.clone()))
                    .when(!command, |area| area.text_color(muted))
                    .child(named(text, cx));
                (area, clipped)
            };
            let (start, start_clipped) = text(false, &shown.start, cx);
            let color = crate::theme::warning(cx);
            let warn = |text: String| div().text_color(color).child(text);
            let copy = Button::new("copy").ghost().xsmall().icon(IconName::Copy).accessibility_label("Copy").tooltip("Copy").on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(raw.to_string())));
            let start = h_flex().items_start().gap_1().child(start.flex_1().min_w_0()).child(copy);
            match &shown.cut {
                None => inner.child(start).when(start_clipped, |inner| inner.child(warn("Scroll to read all of it.".into()))),
                Some((hidden, end)) => {
                    let (end, end_clipped) = text(true, end, cx);
                    let hidden = if *hidden == 1 { "… 1 character in the middle is not shown.".into() } else { format!("… {hidden} characters in the middle are not shown.") };
                    inner.child(start).child(warn(format!("{hidden} The text ends with:"))).child(end).when(start_clipped || end_clipped, |inner| inner.child(warn("Scroll each part to read all of it.".into())))
                }
            }
        };
        let explanation = approval.despite_full_access.as_ref().filter(|_| explained).map(|why| match why {
            Override::AskRule => "Full access skips approvals, but an ask rule in the agent's own settings matches this action, so it still asks. Remove or narrow that rule to stop these prompts.",
            _ => "Full access skips approvals, but the agent still stops for a few safety checks of its own that no setting can skip, such as a delete whose path it can't verify. rs3 can't turn these off, so check the request and approve it if it's what you expect.",
        });
        let off = !self.requests.can_answer || self.is_sending(id);
        let feedback = self.feedback.get(&self.key(id)).filter(|_| approval.live).map(|(input, _)| {
            let empty = input.read(cx).value().trim().is_empty();
            let approval = approval.clone();
            h_flex()
                .gap_2()
                .child(div().flex_1().min_w_0().child(Input::new(input).small().aria_label("Send feedback to decline this request").disabled(off)))
                .child(Button::new("send-feedback").outline().small().label("Decline with feedback").disabled(off || empty).on_click(cx.listener(move |this, _, window, cx| this.send_feedback(&approval, window, cx))))
        });
        card(("approval", hash(id)), label, &self.cards[id], cx)
            .child(head)
            .children(explanation.map(|text| div().id("explanation").role(Role::Note).aria_label(text).text_xs().text_color(muted).child(text)))
            .child(body)
            .children(approval.reason.clone().map(|reason| div().text_xs().text_color(muted).child(reason)))
            .children(feedback)
            .map(|card| if approval.live { card.child(self.decisions(approval, off, cx)) } else { card.child(div().text_xs().text_color(crate::theme::warning(cx)).child(PROCESS_GONE)) })
            .children(self.error(id, cx))
    }

    fn decisions(&self, approval: &Approval, off: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (main, more) = decisions(approval.options.as_deref(), self.requests.can_remember);
        let warned = |warning: &Option<String>| warning.as_ref().map(|_| Icon::new(IconName::TriangleAlert).size_3());
        let buttons = main.into_iter().map(|option| {
            let (icon, approval, decision) = (warned(&option.warning), approval.clone(), option.decision.clone());
            Button::new(SharedString::from(format!("decision-{}", option.decision.as_str())))
                .small()
                .map(|button| if option.decision == Decision::Accept { button.primary() } else { button.outline() })
                .label(option.label.clone())
                .when_some(icon, |button, icon| button.icon(icon))
                .when_some(option.warning, |button, warning| button.accessibility_label(format!("{}. {warning}", option.label)).tooltip(warning))
                .disabled(off)
                .on_click(cx.listener(move |this, _, window, cx| this.decide(&approval, decision.clone(), None, window, cx)))
        });
        let this = cx.weak_entity();
        let approval = approval.clone();
        let menu = (!more.is_empty()).then(|| {
            Button::new("more-decisions").outline().small().icon(IconName::Ellipsis).accessibility_label("More approval options").tooltip("More approval options").disabled(off).dropdown_menu_with_anchor(Anchor::BottomRight, move |menu, _, _| {
                more.iter().fold(menu.max_w(px(360.)), |menu, option| {
                    let (this, approval, decision) = (this.clone(), approval.clone(), option.decision.clone());
                    let (label, risk) = (SharedString::from(option.label.clone()), option.warning.clone().map(SharedString::from));
                    let name = risk.as_ref().map_or(label.clone(), |warning| format!("{label}. {warning}").into());
                    let item = PopupMenuItem::element(move |_, cx| {
                        v_flex().py_1().child(div().child(label.clone())).children(risk.clone().map(|text| {
                            h_flex().items_start().gap_1().text_xs().text_color(crate::theme::warning(cx)).child(Icon::new(IconName::TriangleAlert).size_3().mt(px(2.)).flex_none()).child(div().max_w(px(300.)).child(text))
                        }))
                    });
                    menu.item(item.accessibility_label(name).on_click(move |_, window, cx| {
                        let _ = this.update(cx, |this, cx| this.decide(&approval, decision.clone(), None, window, cx));
                    }))
                })
            })
        });
        h_flex().flex_wrap().justify_end().gap_2().children(buttons).children(menu)
    }

    fn secret(&mut self, request: &SecretRequest, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme().colors;
        let muted = colors.muted_foreground;
        let id = &request.item;
        let off = !self.requests.can_answer || self.is_sending(id);
        let (short, privacy) = match (request.file, &request.fields) {
            (false, _) => ("Hidden from agent", "Stored securely, never shown to the agent"),
            (true, None) => ("Agent access for 24h", "Kept out of chat, in a private file this agent's commands can read for 24 hours"),
            (true, Some(_)) => ("Agent access for 24h", "Kept out of chat, in private files this agent's commands can read for 24 hours"),
        };
        let fields = secret_fields(request);
        let single = request.fields.is_none();
        let inputs = fields.into_iter().zip(self.secrets.get(id).into_iter().flatten()).enumerate().map(|(index, (field, input))| {
            let state = input.state.clone();
            let shown = !state.read(cx).presentation().is_masked();
            let eye = field.secret.then(|| {
                let state = state.clone();
                // Named and marked as pressed, as a switch between two looks of the same field.
                Button::new("reveal")
                    .ghost()
                    .xsmall()
                    .icon(if shown { IconName::EyeOff } else { IconName::Eye })
                    .accessibility_label(format!("{} {}", if shown { "Hide" } else { "Show" }, field.label))
                    .toggled(shown)
                    .disabled(off)
                    .on_click(move |_, window, cx| state.update(cx, |state, cx| state.toggle_masked(window, cx)))
            });
            let is_name = !field.label.is_empty() && field.label.len() <= 48 && field.label.chars().enumerate().all(|(at, c)| c.is_ascii_uppercase() || c == '_' || (at > 0 && c.is_ascii_digit()));
            let input = Input::new(&input.state)
                .aria_label(format!("{}. {privacy}", field.label))
                // Marked as a password also while it shows, which keeps the value from screen readers.
                .when(field.secret, |input| input.content_type(InputContentType::Password))
                .disabled(off)
                .when(single && is_name, |input| input.prefix(div().pr_2().border_r_1().border_color(colors.border).font_family(cx.theme().mono_font_family.clone()).text_color(muted).child(field.label.clone())))
                .when_some(eye, Input::suffix);
            v_flex().id(("field", index)).gap_1().children((!single).then(|| div().px_1().text_xs().font_weight(FontWeight::MEDIUM).text_color(muted).child(field.label))).child(input)
        });
        let inputs: Vec<_> = inputs.collect();
        let link = secret_page(request).map(|(url, host)| {
            let address = url.clone();
            Button::new("page").link().small().label(host).icon(IconName::ArrowUpRight).tooltip(url).on_click(cx.listener(move |this, _, window, cx| this.open_link(address.to_string(), window, cx)))
        });
        let ready = self.secret_answer(request, cx).is_some();
        let (save, decline) = (request.clone(), request.clone());
        card(("secret", hash(id)), request.label.clone(), &self.cards[id], cx)
            .child(
                h_flex()
                    .gap_2()
                    .child(Icon::new(IconName::KeyRound).size_4().flex_none().text_color(crate::theme::warning(cx)))
                    .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(request.label.clone()))
                    .child(h_flex().id("privacy").flex_none().gap_1().text_xs().text_color(muted).child(Icon::new(IconName::ShieldCheck).size(px(14.))).child(short)),
            )
            .children((!request.reason.is_empty()).then(|| div().text_color(muted).child(request.reason.clone())))
            .children(link.map(|link| h_flex().child(link)))
            .children(inputs)
            .child(div().text_xs().text_color(muted).child(privacy))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(Button::new("save-secret").primary().small().label("Save securely").disabled(off || !ready).on_click(cx.listener(move |this, _, window, cx| this.save_secret(&save, window, cx))))
                    .child(Button::new("decline-secret").ghost().small().label("Decline").disabled(off).on_click(cx.listener(move |this, _, window, cx| this.decline_secret(&decline, window, cx)))),
            )
            .children(self.error(id, cx))
    }

    fn moving(&self, request: &MoveRequest, cx: &App) -> Option<impl IntoElement + use<>> {
        let body = self.moves.get(&request.item)?.clone();
        let title: SharedString = request.label.as_ref().map_or("Move this thread to another node?".into(), |label| format!("Move this thread to {label}?").into());
        let head = h_flex()
            .gap_2()
            .child(Icon::new(IconName::MonitorUp).size_4().flex_none().text_color(cx.theme().muted_foreground))
            .child(div().flex_1().min_w_0().font_weight(FontWeight::MEDIUM).child(title.clone()));
        Some(card(("move", hash(&request.item)), title, &self.cards[&request.item], cx).child(head).child(body))
    }

    fn unsupported(&self, request: &Unsupported, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme().colors;
        let (title, text) = if request.in_web {
            ("This app can't answer this request", format!("The agent is waiting on \"{}\", which this app does not know. Your server's web app may: open the thread there to answer it.", request.kind))
        } else {
            ("rs3 can't answer this request", format!("The agent is waiting on \"{}\", and no rs3 app can answer that. Interrupt the run to go on.", request.kind))
        };
        card(("unsupported", hash(&request.id)), title.into(), &self.cards[&request.id], cx)
            .child(h_flex().gap_2().child(Icon::new(IconName::Info).size_4().text_color(crate::theme::warning(cx))).child(div().font_weight(FontWeight::MEDIUM).child(title)))
            .child(div().id("text").test_support().role(Role::Note).aria_label(text.clone()).text_color(colors.muted_foreground).child(text))
            .children(request.in_web.then(|| {
                h_flex().justify_end().child(Button::new("open-web").outline().small().label("Open in web app").icon(IconName::ArrowUpRight).on_click(cx.listener(|this, _, window, cx| {
                    let scope = this.scope.clone();
                    this.tell(window, cx, move |host, window, cx| host.open_in_web(&scope, window, cx));
                })))
            }))
    }

    fn questions(&mut self, request: &Questions, window: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let colors = cx.theme().colors;
        let muted = colors.muted_foreground;
        let (key, at, count) = (self.key(&request.request), self.at(request), request.questions.len());
        let question = request.questions.get(at)?;
        let state = self.drafts.get(&key)?;
        let draft = state.answers.get(&question.id)?;
        let sending = self.sending.contains(&key);
        let off = sending || !request.live || !self.requests.can_answer;
        let collapsed = state.collapsed;
        let last = at + 1 >= count;
        let ready = if last { answers::answers(&request.questions, &state.answers) } else { answers::answers(&request.questions[at..=at], &state.answers) }.is_some();
        let toggle = key.clone();
        let dismiss = request.clone();
        let hint = if collapsed { "Show the question and its options" } else { "Hide the question and its options" };
        let head = h_flex()
            .gap_2()
            .child(div().flex_none().max_w(relative(0.5)).truncate().text_color(muted).child(question.header.clone()))
            .child(div().flex_1().min_w_0().truncate().text_color(muted).when(collapsed, |text| {
                let row = crate::markdown::Row::summary(crate::markdown::Kind::Text, "", &question.question);
                text.child(crate::timeline::summary_label(&row, 0, cx))
            }))
            .children((count > 1).then(|| div().id("count").test_support().role(Role::Label).aria_label(format!("Question {} of {count}", at + 1)).flex_none().text_xs().text_color(muted).child(format!("{}/{count}", at + 1))))
            .child(Button::new("collapse").ghost().xsmall().icon(if collapsed { IconName::ChevronUp } else { IconName::ChevronDown }).accessibility_label(hint).tooltip(hint).aria_expanded(!collapsed).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(draft) = this.drafts.get_mut(&toggle) {
                    draft.collapsed = !draft.collapsed;
                }
                cx.notify();
            })))
            .children(request.dismissible.then(|| {
                Button::new("dismiss").ghost().xsmall().icon(IconName::X).accessibility_label("Dismiss question without answering").tooltip("Dismiss question without answering").disabled(sending || !self.requests.can_answer).on_click(cx.listener(move |this, _, window, cx| {
                    let answer = Answer::DismissQuestions { thread: dismiss.thread.clone(), request: dismiss.request.clone() };
                    this.send(this.key(&dismiss.request), answer, window, cx, |_, _, _| {});
                }))
            }));
        let card = card(("question", hash(&request.request)), question.header.clone().into(), &self.cards[&request.request], cx)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let typing = this.field.as_ref().is_some_and(|field| field.input.read(cx).focus_handle(cx).is_focused(window));
                if !typing && !event.keystroke.modifiers.modified() && digit(&event.keystroke.key).is_some_and(|digit| this.pick(digit, window, cx)) {
                    cx.stop_propagation();
                }
            }))
            .child(head);
        if collapsed {
            return Some(card.children(self.error(&request.request, cx)));
        }
        let multiple = question.multi_select == Some(true);
        // A bare digit types when a field has the keyboard, so the shortcut then needs a modifier.
        let prefix = if self.options.iter().any(|option| option.is_focused(window)) { "" } else { "Alt+" };
        let options = question.options.iter().zip(&self.options).enumerate().map(|(index, (option, focus))| {
            let selected = draft.is_selected(option);
            let ring = focus.is_focused(window) && window.last_input_was_keyboard();
            let description = Some(&option.description).filter(|text| !text.is_empty() && **text != option.label).cloned();
            let mark = div().size_4().flex_none().mt(px(2.)).flex().items_center().justify_center().border_1().map(|mark| if multiple { mark.rounded(px(4.)) } else { mark.rounded_full() }).map(|mark| {
                if !selected {
                    mark.border_color(colors.foreground.opacity(0.55))
                } else if multiple {
                    mark.border_color(colors.primary).bg(colors.primary).child(Icon::new(IconName::Check).size_3().text_color(colors.primary_foreground))
                } else {
                    mark.border_color(colors.primary).bg(colors.primary).child(div().size(px(6.)).rounded_full().bg(colors.primary_foreground))
                }
            });
            let row = h_flex()
                .id(("option", index))
                .test_support()
                .role(if multiple { Role::CheckBox } else { Role::RadioButton })
                .aria_label(option.label.clone())
                .aria_toggled(if selected { accesskit::Toggled::True } else { accesskit::Toggled::False })
                .aria_position_in_set(index + 1)
                .aria_size_of_set(question.options.len())
                .when_some(description.clone(), |row, text| row.aria_description(text))
                .items_start()
                .gap(px(10.))
                .px_2()
                .py(px(6.))
                .rounded(px(6.))
                .border_1()
                .border_color(if ring { colors.ring } else { transparent_black() })
                .track_focus(focus)
                .when(!off, |row| row.cursor_pointer().hover(|row| row.bg(colors.accent)).on_click(cx.listener(move |this, _, window, cx| this.choose(index, window, cx))))
                .when(off, |row| row.opacity(0.5))
                .when(!selected, |row| row.text_color(colors.foreground.opacity(0.7)))
                .child(mark)
                .child(v_flex().flex_1().min_w_0().child(div().font_weight(FontWeight::MEDIUM).child(option.label.clone())).children(description.map(|text| div().text_xs().text_color(muted).child(text))))
                .children((index < 9).then(|| div().flex_none().px_1().rounded(px(4.)).border_1().border_color(colors.border).text_xs().text_color(muted).child(format!("{prefix}{}", index + 1))));
            let preview = option.preview.as_ref().map(|text| div().pl(px(34.)).pr_2().pb_1().text_xs().child(markdown(("preview", index), text, cx.weak_entity())));
            // Outside the row: it can hold links, and a click on a single choice moves on.
            v_flex().id(SharedString::from(format!("choice-{}-{}", question.id, option_value(option)))).child(row).children(preview)
        });
        let field = self.field.as_ref().filter(|_| allows_text(question)).map(|field| Textarea::new(&field.input).aria_label(question.question.clone()).disabled(off));
        let next = match (sending, last, at) {
            (true, ..) => "Submitting...",
            (_, false, _) => "Next question",
            (_, true, 0) => "Submit answer",
            _ => "Submit answers",
        };
        Some(
            card.child(div().id(SharedString::from(format!("text-{}", question.id))).role(Role::Paragraph).aria_label(question.question.clone()).child(markdown("question", &question.question, cx.weak_entity())))
                .children((!question.options.is_empty()).then(|| {
                    v_flex().id("options").role(if multiple { Role::Group } else { Role::RadioGroup }).aria_label(question.question.clone()).mx(px(-6.)).children(options)
                }))
                .children(field)
                .children((!request.live).then(|| div().text_xs().text_color(crate::theme::warning(cx)).child(PROCESS_GONE)))
                .child(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        .children((at > 0).then(|| Button::new("previous").ghost().small().icon(IconName::ChevronLeft).accessibility_label("Previous question").tooltip("Previous question").disabled(sending).on_click(cx.listener(|this, _, window, cx| this.previous(window, cx)))))
                        .child(Button::new("next").primary().small().label(next).disabled(off || !ready).on_click(cx.listener(|this, _, window, cx| this.next(window, cx)))),
                )
                .children(self.error(&request.request, cx)),
        )
    }
}

/// An element id for a server id of any length.
fn hash(id: &SharedString) -> u64 {
    use std::hash::{DefaultHasher, Hash as _, Hasher as _};
    let mut hasher = DefaultHasher::new();
    id.hash(&mut hasher);
    hasher.finish()
}

impl Render for Pane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let requests = self.requests.clone();
        let colors = cx.theme().colors;
        let size = crate::titlebar::room(window);
        let gutter = if self.is_narrow || size.width < px(640.) { 12. } else { 48. };
        let notices = self.notices.iter().enumerate().map(|(index, notice)| {
            h_flex()
                .id(("notice", index))
                .test_support()
                .role(Role::Status)
                .aria_label(format!("{}. {}", notice.title, notice.text))
                .flex_none()
                .gap_2()
                .px_3()
                .py_2()
                .rounded(px(12.))
                .border_1()
                .border_color(colors.border)
                .bg(colors.muted)
                .text_sm()
                .child(v_flex().flex_1().min_w_0().child(div().font_weight(FontWeight::MEDIUM).child(notice.title.clone())).child(div().text_xs().text_color(colors.muted_foreground).child(notice.text.clone())))
                .child(Button::new("close-notice").ghost().xsmall().icon(IconName::X).accessibility_label("Dismiss").on_click(cx.listener(move |this, _, _, cx| {
                    this.notices.remove(index);
                    cx.notify();
                })))
                .into_any_element()
        });
        let mut cards: Vec<AnyElement> = notices.collect();
        if ids(&requests).next().is_some() && !requests.can_answer {
            cards.push(div().flex_none().text_xs().text_color(colors.muted_foreground).child("This connection may look at requests but not answer them.").into_any_element());
        }
        cards.extend(requests.approvals.iter().map(|approval| self.approval(approval, window, cx).into_any_element()));
        cards.extend(requests.secrets.iter().map(|request| self.secret(request, cx).into_any_element()));
        cards.extend(requests.moves.iter().filter_map(|request| Some(self.moving(request, cx)?.into_any_element())));
        cards.extend(requests.unsupported.iter().map(|request| self.unsupported(request, cx).into_any_element()));
        cards.extend(requests.questions.first().and_then(|request| Some(self.questions(request, window, cx)?.into_any_element())));
        let count = ids(&requests).count();
        if count > 1 {
            cards.insert(0, div().flex_none().text_xs().text_color(colors.muted_foreground).child(format!("{count} requests are waiting")).into_any_element());
        }
        if cards.is_empty() {
            return div().into_any_element();
        }
        div()
            .w_full()
            .flex_none()
            .flex()
            .justify_center()
            .px(px(gutter))
            .pb_2()
            .child(v_flex().id("requests").role(Role::Region).aria_label("Requests").w_full().max_w(px(theme::CONTENT_WIDTH)).max_h(size.height * 0.6).gap_2().children(cards).overflow_y_scrollbar())
            .into_any_element()
    }
}
