use super::{
    Answer, Decision, Host, Pane, Picked, Pickers, Requests, Secret, Selection, keys,
    wire::{self, Call},
};
use core::prelude::v1::test;
use gpui_kit::{base::Root, component::input::{Textarea, TextareaState}, test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _}, *};
use rs3_wire::generated::{ModelSelection, OrchestrationV2Command, RuntimeMode, SecretRequestAnswerInput};
use serde_json::{Value, json};
use std::{cell::RefCell, rc::Rc, time::Duration};

#[path = "examples.rs"]
mod examples;
use examples::{THREAD, choices, requests};

// The server calls

/// The call as sent, and what the contract's own types read back from it.
fn sent(answer: Answer) -> Value {
    match wire::call(answer, "command-1") {
        Call::Dispatch(command) => {
            let value = serde_json::to_value(&command).unwrap();
            let read: OrchestrationV2Command = serde_json::from_value(value.clone()).unwrap();
            assert!(!matches!(read, OrchestrationV2Command::Unknown(_)) && read == command);
            value
        }
        Call::Secret(input) => {
            let value = serde_json::to_value(&input).unwrap();
            assert_eq!(serde_json::from_value::<SecretRequestAnswerInput>(value.clone()).unwrap(), input);
            value
        }
    }
}

#[test]
fn every_answer_has_the_fields_the_server_reads() {
    let (thread, request, item) = (|| "t".into(), || "r".into(), || "i".into());
    for decision in ["accept", "acceptForSession", "acceptAlways", "decline", "cancel"] {
        assert_eq!(
            sent(Answer::Approval { thread: thread(), request: request(), decision: decision.into(), feedback: None }),
            json!({ "type": "runtime-request.respond", "commandId": "command-1", "threadId": "t", "requestId": "r", "decision": decision })
        );
    }
    assert_eq!(
        sent(Answer::Approval { thread: thread(), request: request(), decision: Decision::Decline, feedback: Some("Use yarn".into()) }),
        json!({ "type": "runtime-request.respond", "commandId": "command-1", "threadId": "t", "requestId": "r", "decision": "decline", "feedback": "Use yarn" })
    );
    let answers = json!({ "one": "PostgreSQL", "many": ["Lint", "Tests"] });
    assert_eq!(
        sent(Answer::Questions { thread: thread(), request: request(), answers: answers.as_object().unwrap().clone() }),
        json!({ "type": "runtime-request.respond", "commandId": "command-1", "threadId": "t", "requestId": "r", "answers": answers })
    );
    assert_eq!(
        sent(Answer::DismissQuestions { thread: thread(), request: request() }),
        json!({ "type": "thread.user-input.dismiss", "commandId": "command-1", "threadId": "t", "requestId": "r" })
    );
    assert_eq!(
        sent(Answer::Secret { thread: thread(), item: item(), value: Secret::new("s3cret") }),
        json!({ "threadId": "t", "turnItemId": "i", "answer": { "type": "save", "secret": "s3cret" } })
    );
    assert_eq!(
        sent(Answer::SecretFields { thread: thread(), item: item(), values: vec![("password".into(), Secret::new("s3cret"))] }),
        json!({ "threadId": "t", "turnItemId": "i", "answer": { "type": "save", "values": { "password": "s3cret" } } })
    );
    assert_eq!(sent(Answer::DeclineSecret { thread: thread(), item: item() }), json!({ "threadId": "t", "turnItemId": "i", "answer": { "type": "decline" } }));
}

#[test]
fn a_pick_becomes_the_servers_command() {
    let selection = Selection { instance: "main".into(), model: "m".into(), options: vec![("effort".into(), "high".into()), ("fastMode".into(), true.into())] };
    let sent = ModelSelection::from(&selection);
    assert_eq!(
        serde_json::to_value(&sent).unwrap(),
        json!({ "instanceId": "main", "model": "m", "options": [{ "id": "effort", "value": "high" }, { "id": "fastMode", "value": true }] })
    );
    assert_eq!(Selection::from(&sent), selection);
    let mode = wire::set_mode("c", "t", RuntimeMode::AutoAcceptEdits);
    assert_eq!(serde_json::to_value(mode).unwrap(), json!({ "type": "thread.runtime-mode.set", "commandId": "c", "threadId": "t", "runtimeMode": "auto-accept-edits" }));
}

#[test]
fn a_secret_prints_as_hidden() {
    let answer = Answer::SecretFields { thread: "t".into(), item: "i".into(), values: vec![("password".into(), Secret::new("s3cret"))] };
    assert!(!format!("{answer:?}").contains("s3cret"));
}

#[test]
fn a_secret_page_shows_the_host_a_browser_opens() {
    let host = |url: &str| {
        let mut request = requests("secret").secrets.remove(0);
        request.url = Some(url.to_owned().into());
        super::answers::secret_page(&request).map(|(_, host)| host.to_string())
    };
    assert_eq!(host("https://bank.example@evil.example/login").as_deref(), Some("evil.example"));
    assert_eq!(host("https://evil.example\\@bank.example").as_deref(), Some("evil.example"));
    assert_eq!(host("javascript:alert(1)"), None);
    assert_eq!(host("file:///etc/passwd"), None);
}

// The views

#[derive(Default)]
struct Log {
    answers: Vec<Answer>,
    aside: Vec<String>,
    fail: bool,
    message_focused: usize,
}

struct TestHost(Rc<RefCell<Log>>);

impl Host for TestHost {
    fn answer(&self, _: &SharedString, answer: Answer, _: &mut Window, cx: &mut App) -> Task<Result<(), Option<SharedString>>> {
        self.0.borrow_mut().answers.push(answer);
        let log = self.0.clone();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_millis(100)).await;
            if std::mem::take(&mut log.borrow_mut().fail) { Err(None) } else { Ok(()) }
        })
    }
    fn set_aside(&self, _: &SharedString, text: &str, _: &mut Window, _: &mut App) {
        self.0.borrow_mut().aside.push(text.into());
    }
    fn focus_message(&self, _: &mut Window, _: &mut App) {
        self.0.borrow_mut().message_focused += 1;
    }
    fn open_thread(&self, _: &SharedString, _: &SharedString, _: &mut Window, _: &mut App) {}
    fn open_link(&self, _: &SharedString, _: &str, _: &mut App) {}
    fn move_card(&self, _: &SharedString, _: &super::MoveRequest, _: &mut Window, _: &mut App) -> Option<AnyView> { None }
    fn open_in_web(&self, _: &SharedString, _: &mut Window, _: &mut App) {}
}

struct Frame {
    pane: Entity<Pane>,
    message: Entity<TextareaState>,
    pickers: Entity<Pickers>,
    picked: Vec<Picked>,
}

impl Render for Frame {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let root = div().size_full().child(self.pane.clone()).child(Textarea::new(&self.message).aria_label("Message")).child(self.pickers.clone());
        keys(root, &self.pane)
    }
}

struct Ui<'a> {
    cx: &'a mut TestAppContext,
    window: AnyWindowHandle,
    frame: Entity<Frame>,
    log: Rc<RefCell<Log>>,
}

impl<'a> Ui<'a> {
    fn new(cx: &'a mut TestAppContext) -> Self {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::init(cx);
            crate::keys::init(cx);
        });
        let (log, mut frame) = (Rc::new(RefCell::new(Log::default())), None);
        let window = cx.open_window(size(px(900.), px(1400.)), |window, cx| {
            let host = TestHost(log.clone());
            let view = cx.new(|cx| {
                let pickers = cx.new(|cx| Pickers::new(window, cx));
                pickers.update(cx, |pickers, cx| pickers.show(choices(Selection { instance: "main".into(), model: "claude/opus-5".into(), options: Vec::new() }, RuntimeMode::ApprovalRequired), cx));
                let target = pickers.clone();
                super::commands(move |_, _| Some(target.clone()), cx);
                cx.subscribe(&pickers, |this: &mut Frame, _, picked: &Picked, _| this.picked.push(picked.clone())).detach();
                Frame { pane: cx.new(|_| Pane::new(host)), message: cx.new(|cx| TextareaState::new(window, cx).submit_on_enter(true)), pickers, picked: Vec::new() }
            });
            frame = Some(view.clone());
            Root::new(view, window, cx)
        });
        let mut ui = Ui { cx, window: window.into(), frame: frame.unwrap(), log };
        ui.window(|window, _| window.activate_window());
        ui.focus_message();
        ui
    }

    fn window<R>(&mut self, act: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let result = self.cx.update_window(self.window, |_, window, cx| {
            window.render_frame(cx);
            let result = act(window, cx);
            window.render_frame(cx);
            result
        });
        self.cx.run_until_parked();
        let _ = self.cx.update_window(self.window, |_, window, cx| window.simulate_next_frame(cx));
        result.unwrap()
    }

    fn focus_message(&mut self) {
        let frame = self.frame.clone();
        self.window(|window, cx| frame.read(cx).message.clone().update(cx, |message, cx| message.focus(window, cx)));
    }

    fn pane<R>(&mut self, act: impl FnOnce(&mut Pane, &mut Window, &mut Context<Pane>) -> R) -> R {
        let pane = self.frame.read_with(self.cx, |frame, _| frame.pane.clone());
        self.window(|window, cx| pane.update(cx, |pane, cx| act(pane, window, cx)))
    }

    fn show(&mut self, requests: Requests) {
        self.pane(|pane, window, cx| pane.show(THREAD.into(), requests, window, cx));
    }

    fn gone(&mut self) {
        self.show(Requests { can_answer: true, ..Default::default() });
    }

    fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            self.window(|window, cx| window.press(key, cx));
        }
    }

    fn keys(&mut self, text: &str) {
        self.window(|window, cx| window.input(text, cx));
    }

    fn click(&mut self, label: &str) {
        self.window(|window, cx| {
            let at = window.find_by_label(label).bounds().center();
            window.pointer_move(at, None, cx);
            window.pointer_down(at, MouseButton::Left, cx);
            window.pointer_up(at, MouseButton::Left, cx);
        });
    }

    fn has(&mut self, label: &str) -> bool {
        self.window(|window, _| !window.find_all_by_label(label).is_empty())
    }

    fn wait(&mut self, ms: u64) {
        self.cx.executor().advance_clock(Duration::from_millis(ms));
        self.cx.run_until_parked();
        self.window(|_, _| {});
    }

    fn answers(&mut self) -> Vec<Answer> {
        std::mem::take(&mut self.log.borrow_mut().answers)
    }

    fn aside(&mut self) -> Vec<String> {
        std::mem::take(&mut self.log.borrow_mut().aside)
    }

    fn picked(&mut self) -> Vec<Picked> {
        self.frame.update(self.cx, |frame, _| std::mem::take(&mut frame.picked))
    }
}

fn answered(id: &str, answers: Value) -> Answer {
    Answer::Questions { thread: THREAD.into(), request: id.to_owned().into(), answers: answers.as_object().unwrap().clone() }
}

#[gpui_kit::test]
fn an_approval_takes_no_key_meant_for_the_message(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.keys("wait");
    ui.window(|window, cx| window.key_down("enter", false, cx));
    ui.show(requests("approval"));
    ui.window(|window, cx| window.key_up("enter", cx));
    ui.press("enter space alt-1 1 y");
    assert_eq!(ui.answers(), []);
}

#[gpui_kit::test]
fn an_approval_is_given_on_purpose_and_can_be_tried_again(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.show(requests("approval"));
    ui.log.borrow_mut().fail = true;
    ui.click("Approve");
    // The second click finds the first still on its way.
    ui.click("Approve");
    let approve = Answer::Approval { thread: THREAD.into(), request: "command-1".into(), decision: Decision::Accept, feedback: None };
    assert_eq!(ui.answers(), [approve.clone()]);
    ui.wait(150);
    assert!(ui.has("Failed to submit approval decision."));
    ui.click("Approve");
    assert!(!ui.has("Failed to submit approval decision."));
    assert_eq!(ui.answers(), [approve]);
}

#[gpui_kit::test]
fn lasting_decisions_are_in_the_menu(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    let mut asked = requests("approval");
    ui.show(asked.clone());
    ui.click("More approval options");
    ui.click("Always allow in this project");
    assert!(matches!(&ui.answers()[..], [Answer::Approval { decision: Decision::AcceptAlways, .. }]));
    ui.gone();
    ui.wait(150);
    asked.can_remember = false;
    ui.show(asked);
    ui.click("More approval options");
    assert!(ui.has("Cancel") && !ui.has("Always allow in this project"));
}

#[gpui_kit::test]
fn an_option_is_chosen_by_its_number(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.show(requests("question"));
    // A bare digit belongs to the message box, which has the keyboard.
    ui.press("2");
    ui.wait(300);
    assert_eq!(ui.answers(), []);
    ui.press("alt-2");
    ui.wait(300);
    assert_eq!(ui.answers(), [answered("question-1", json!({ "database": "sqlite" }))]);
}

#[gpui_kit::test]
fn a_held_number_answers_one_question(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.show(requests("several"));
    for _ in 0..40 {
        ui.window(|window, cx| window.key_down("alt-1", false, cx));
        ui.wait(30);
    }
    assert!(ui.has("Question 2 of 3"));
    ui.window(|window, cx| window.key_up("alt-1", cx));
    ui.press("alt-1 alt-2");
    assert_eq!(ui.window(|window, _| window.find_by_label("Next question").disabled()), None, "the held key chose nothing here");
}

#[gpui_kit::test]
fn several_questions_are_answered_in_turn_and_kept_when_sending_fails(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.show(requests("several"));
    ui.press("alt-1");
    ui.wait(300);
    ui.press("alt-1");
    assert_eq!(ui.window(|window, _| window.find_by_label("Next question").disabled()), Some(true), "two checks are needed");
    ui.press("alt-3");
    ui.click("Next question");
    ui.pane(|pane, window, cx| pane.typed("!", window, cx));
    ui.log.borrow_mut().fail = true;
    ui.press("enter");
    let answers = answered("several-1", json!({ "style": "Tabs", "checks": ["Lint", "Tests"], "name": "rs3-tools!" }));
    assert_eq!(ui.answers(), [answers.clone()]);
    ui.wait(150);
    assert!(ui.has("Failed to submit user input."));
    ui.press("enter");
    assert_eq!(ui.answers(), [answers]);
    ui.wait(150);
    ui.gone();
    assert_eq!(ui.aside(), Vec::<String>::new(), "a sent answer is not set aside");
}

#[gpui_kit::test]
fn typed_text_survives_an_answer_from_elsewhere(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.show(requests("question"));
    ui.pane(|pane, window, cx| pane.typed("Neither, use", window, cx));
    ui.keys(" files");
    ui.gone();
    assert_eq!(ui.aside(), ["Neither, use files"]);
    assert_eq!(ui.log.borrow().message_focused, 1);
    assert!(ui.has("Your typed text was set aside. The request closed before it was sent. The text is in the message box."));
    // Also when the thread is not open at the time.
    ui.show(requests("question"));
    ui.pane(|pane, window, cx| pane.typed("Later", window, cx));
    ui.pane(|pane, window, cx| pane.show("other".into(), Requests::default(), window, cx));
    assert_eq!(ui.aside(), Vec::<String>::new());
    ui.gone();
    assert_eq!(ui.aside(), ["Later"]);
    // And when an option takes its place.
    ui.show(requests("question"));
    ui.pane(|pane, window, cx| pane.typed("Files", window, cx));
    ui.press("alt-1");
    assert_eq!(ui.aside(), ["Files"]);
    ui.wait(300);
    assert_eq!(ui.answers(), [answered("question-1", json!({ "database": "PostgreSQL" }))]);
}

#[gpui_kit::test]
fn a_secret_is_never_told_and_leaves_no_trace(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.show(requests("secret"));
    let field = "GITLAB_TOKEN. Stored securely, never shown to the agent";
    let told = |ui: &mut Ui, text: &str| {
        ui.window(|window, _| {
            let said = window.elements().iter().any(|element| [element.value(), element.label(), element.description()].into_iter().flatten().any(|said| said.contains(text)));
            let drawn = gpui_kit::base::test_support::texts(window).iter().any(|drawn| drawn.text().contains(text));
            (said, drawn)
        })
    };
    ui.click(field);
    ui.keys("s3cret");
    assert_eq!(told(&mut ui, "s3cret"), (false, false));
    ui.press("ctrl-a ctrl-c");
    assert!(ui.cx.read_from_clipboard().is_none());
    ui.click("Show GITLAB_TOKEN");
    assert!(!told(&mut ui, "s3cret").0, "shown to the eye only");
    ui.click("Hide GITLAB_TOKEN");
    ui.log.borrow_mut().fail = true;
    ui.click(field);
    ui.press("enter");
    let saved = Answer::Secret { thread: THREAD.into(), item: "secret-1".into(), value: Secret::new("s3cret") };
    assert_eq!(ui.answers(), [saved.clone()]);
    assert_eq!(ui.window(|window, _| window.find_by_label("Save securely").disabled()), Some(true));
    ui.wait(150);
    assert!(ui.has("Could not answer the request. Try again."));
    // The keyboard is back in the field.
    ui.press("enter");
    assert_eq!(ui.answers(), [saved]);
    ui.wait(150);
    // Neither the field nor its undo history holds the value.
    ui.click(field);
    ui.press("ctrl-z");
    ui.click("Save securely");
    assert_eq!(ui.answers(), []);
    // A value typed for a request that ends is dropped, not moved to the message.
    ui.keys("half");
    ui.gone();
    assert_eq!(ui.aside(), Vec::<String>::new());
    assert_eq!(ui.log.borrow().message_focused, 1);
    assert!(ui.has("The secret request ended. What you typed was cleared and not saved."));
}

#[gpui_kit::test]
fn an_unknown_request_points_to_the_web_app(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.show(requests("unknown"));
    assert!(ui.has("Open in web app"));
    assert!(ui.window(|window, _| window.elements().iter().any(|element| element.label().is_some_and(|label| label.contains("browser_sign_in")))));
}

#[gpui_kit::test]
fn the_popup_works_by_keyboard(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.press("ctrl-shift-m");
    ui.keys("gate 250");
    // The popup stays, with the keyboard on the levels.
    ui.press("enter");
    let [Picked::Model(model)] = &ui.picked()[..] else { panic!() };
    assert_eq!((model.model.as_ref(), model.options.len()), ("gate/m250", 0));
    ui.press("down enter");
    let [Picked::Model(model)] = &ui.picked()[..] else { panic!() };
    assert_eq!(model.options, [("effort".to_owned(), "high".into()), ("fastMode".to_owned(), false.into())]);
    // Full access is above what the policy allows, so going back from the first mode passes it.
    ui.press("ctrl-shift-a up enter");
    assert_eq!(ui.picked(), [Picked::Mode(RuntimeMode::Auto)]);
    ui.press("escape");
    ui.keys("back in the message");
    assert_eq!(ui.frame.read_with(ui.cx, |frame, cx| frame.message.read(cx).value()), "back in the message");
    ui.press("ctrl-shift-e escape ctrl-shift-m ctrl-shift-m");
    assert_eq!(ui.picked(), []);
}
