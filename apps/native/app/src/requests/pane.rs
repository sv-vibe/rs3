//! The cards an agent waits on, stacked above the message box.
//!
//! No card takes the keyboard by itself, and none answers from a key pressed elsewhere: an approval
//! is given only with a click, or Enter or Space on a focused button.
mod cards;

use super::{
    Answer, Approval, ApprovalKind, Decision, MoveRequest, Questions, Requests, SecretRequest,
    answers::{self, Draft, Secret, allows_text, secret_fields},
    text,
};
use gpui_kit::{
    component::input::{InputEvent, InputState, TextareaState},
    *,
};
use std::{collections::{HashMap, HashSet}, rc::Rc, time::Duration};

/// How long a single choice shows as chosen before the next question comes.
const ADVANCE: Duration = Duration::from_millis(200);

/// What the pane needs from the window around it.
pub trait Host: 'static {
    /// Sends an answer. It must not touch the pane before it returns. An error may carry words for the user; never any that hold a secret.
    fn answer(&self, scope: &SharedString, answer: Answer, window: &mut Window, cx: &mut App) -> Task<Result<(), Option<SharedString>>>;
    /// Adds text the user typed for a question to the thread's message draft: the question closed
    /// before it was sent, or an option took its place.
    fn set_aside(&self, scope: &SharedString, text: &str, window: &mut Window, cx: &mut App);
    /// The card that had the keyboard is gone.
    fn focus_message(&self, window: &mut Window, cx: &mut App);
    /// Opens a subagent's thread.
    fn open_thread(&self, scope: &SharedString, thread: &SharedString, window: &mut Window, cx: &mut App);
    /// Opens a page that the agent named.
    fn open_link(&self, scope: &SharedString, url: &str, cx: &mut App);
    /// What to show in the card of an agent that asks to move its thread. It sends the answer itself.
    fn move_card(&self, scope: &SharedString, request: &MoveRequest, window: &mut Window, cx: &mut App) -> Option<AnyView>;
    /// Opens the open thread in the web app.
    fn open_in_web(&self, scope: &SharedString, window: &mut Window, cx: &mut App);
}

/// A request of a thread: the scope it was shown under, and its id.
type Key = (SharedString, SharedString);

#[derive(Default)]
struct QuestionDraft {
    answers: HashMap<String, Draft>,
    at: usize,
    collapsed: bool,
}

struct AnswerField {
    key: Key,
    question: String,
    input: Entity<TextareaState>,
    _changes: Subscription,
}

struct SecretInput {
    state: Entity<InputState>,
    _changes: Subscription,
}

#[derive(Clone, PartialEq)]
struct Notice {
    title: SharedString,
    text: SharedString,
}

pub struct Pane {
    pub is_narrow: bool,
    host: Rc<dyn Host>,
    scope: SharedString,
    requests: Requests,
    drafts: HashMap<Key, QuestionDraft>,
    /// What is typed for an agent whose request is declined, by request.
    feedback: HashMap<Key, (Entity<InputState>, Subscription)>,
    field: Option<AnswerField>,
    /// By request. Held only while the card shows: never saved, and gone when another thread opens.
    secrets: HashMap<SharedString, Vec<SecretInput>>,
    shown: HashMap<SharedString, (SharedString, Rc<text::Shown>)>,
    scrolls: HashMap<(SharedString, bool), (ScrollHandle, FocusHandle)>,
    cards: HashMap<SharedString, FocusHandle>,
    options: Vec<FocusHandle>,
    /// By request, while the card shows.
    moves: HashMap<SharedString, AnyView>,
    explained: HashSet<SharedString>,
    sending: HashSet<Key>,
    sent: HashSet<Key>,
    errors: HashMap<Key, SharedString>,
    notices: Vec<Notice>,
    advance: Option<Task<()>>,
    /// The key that is down, and whether it repeats by now. X11 does not say so itself.
    down: Option<SharedString>,
    held: bool,
}

impl Pane {
    pub fn new(host: impl Host) -> Self {
        Pane {
            is_narrow: false,
            host: Rc::new(host),
            scope: "".into(),
            requests: Requests::default(),
            drafts: HashMap::new(),
            feedback: HashMap::new(),
            field: None,
            secrets: HashMap::new(),
            shown: HashMap::new(),
            scrolls: HashMap::new(),
            cards: HashMap::new(),
            options: Vec::new(),
            moves: HashMap::new(),
            explained: HashSet::new(),
            sending: HashSet::new(),
            sent: HashSet::new(),
            errors: HashMap::new(),
            notices: Vec::new(),
            advance: None,
            down: None,
            held: false,
        }
    }

    fn key(&self, id: &SharedString) -> Key {
        (self.scope.clone(), id.clone())
    }

    /// Shows what the open thread waits on. `scope` names that thread and tells it from every other
    /// one, also of another server. Call it when the thread opens and on every change to its requests.
    pub fn show(&mut self, scope: SharedString, requests: Requests, window: &mut Window, cx: &mut Context<Self>) {
        let moved = scope != self.scope;
        if !moved && requests == self.requests {
            return;
        }
        let ids: HashSet<SharedString> = ids(&requests).collect();
        let lost_keyboard = self.cards.iter().any(|(id, card)| (moved || !ids.contains(id)) && card.contains_focused(window, cx));
        if moved {
            // Never kept behind another thread.
            self.secrets.clear();
            self.moves.clear();
            self.notices.clear();
            self.advance = None;
            self.scope = scope;
        } else if self.requests.secrets.iter().any(|old| !ids.contains(&old.item) && !self.sending.contains(&self.key(&old.item)) && self.has_secret(&old.item, cx)) {
            self.note("The secret request ended", "What you typed was cleared and not saved.");
        }
        self.requests = requests;
        self.cards.retain(|id, _| ids.contains(id));
        self.explained.retain(|id| ids.contains(id));
        self.secrets.retain(|id, _| ids.contains(id));
        self.moves.retain(|id, _| ids.contains(id));
        for request in &self.requests.moves {
            if !self.moves.contains_key(&request.item)
                && let Some(card) = self.host.move_card(&self.scope, request, window, cx)
            {
                self.moves.insert(request.item.clone(), card);
            }
        }
        self.scrolls.retain(|(id, _), _| ids.contains(id));
        for id in &ids {
            self.cards.entry(id.clone()).or_insert_with(|| cx.focus_handle());
        }
        self.shown = std::mem::take(&mut self.shown).into_iter().filter(|(id, _)| ids.contains(id)).collect();
        for approval in &self.requests.approvals {
            let text = approval.detail.clone().unwrap_or_else(|| kind_words(&approval.kind).0.into());
            if self.shown.get(&approval.request).is_none_or(|(old, _)| *old != text) {
                self.shown.insert(approval.request.clone(), (text.clone(), Rc::new(text::shown(&text))));
            }
        }
        let closed: HashSet<Key> = self.drafts.keys().chain(self.feedback.keys()).chain(self.errors.keys()).chain(&self.sent).filter(|(scope, id)| *scope == self.scope && !ids.contains(id)).cloned().collect();
        for key in closed {
            // One being sent is settled by its result.
            if !self.sending.contains(&key) {
                self.close(&key, window, cx);
            }
        }
        for approval in self.requests.approvals.clone().iter().filter(|approval| approval.feedback && approval.live) {
            let key = self.key(&approval.request);
            if !self.feedback.contains_key(&key) {
                let input = cx.new(|cx| InputState::new(window, cx).placeholder("Send feedback to decline this request"));
                let approval = approval.clone();
                let sent = cx.subscribe_in(&input, window, move |this, _, event, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.send_feedback(&approval, window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                });
                self.feedback.insert(key, (input, sent));
            }
        }
        for request in self.requests.secrets.clone() {
            if !self.secrets.contains_key(&request.item) {
                let inputs = self.secret_inputs(&request, window, cx);
                self.secrets.insert(request.item.clone(), inputs);
            }
        }
        self.show_question(window, cx);
        if lost_keyboard {
            self.tell(window, cx, |host, window, cx| host.focus_message(window, cx));
        }
        cx.notify();
    }

    /// Calls the host once whoever called this pane is done, so the host may use them again.
    fn tell(&self, window: &Window, cx: &mut App, call: impl FnOnce(&dyn Host, &mut Window, &mut App) + 'static) {
        let host = self.host.clone();
        window.defer(cx, move |window, cx| call(&*host, window, cx));
    }

    fn set_aside(&self, scope: SharedString, text: String, window: &Window, cx: &mut App) {
        self.tell(window, cx, move |host, window, cx| host.set_aside(&scope, &text, window, cx));
    }

    fn note(&mut self, title: &'static str, text: &'static str) {
        let notice = Notice { title: title.into(), text: text.into() };
        if !self.notices.contains(&notice) {
            self.notices.push(notice);
        }
    }

    /// Lets go of a request that is no longer waiting. Text that was never sent goes to the message box.
    fn close(&mut self, key: &Key, window: &mut Window, cx: &mut Context<Self>) {
        let sent = self.sent.remove(key);
        self.errors.remove(key);
        let mut unsent: Vec<String> = Vec::new();
        if let Some((input, _)) = self.feedback.remove(key) {
            unsent.push(input.read(cx).value().trim().to_owned());
        }
        if let Some(draft) = self.drafts.remove(key) {
            let mut typed: Vec<_> = draft.answers.into_iter().filter_map(|(id, draft)| Some((id, draft.typed()?.to_owned()))).collect();
            typed.sort();
            unsent.extend(typed.into_iter().map(|(_, text)| text));
        }
        if self.field.as_ref().is_some_and(|field| field.key == *key) {
            self.field = None;
        }
        unsent.retain(|text| !text.is_empty());
        if !sent && !unsent.is_empty() {
            self.set_aside(key.0.clone(), unsent.join("\n\n"), window, cx);
            if key.0 == self.scope {
                self.note("Your typed text was set aside", "The request closed before it was sent. The text is in the message box.");
            }
        }
    }

    fn send(&mut self, key: Key, answer: Answer, window: &mut Window, cx: &mut Context<Self>, failed: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static) {
        if !self.requests.can_answer || !self.sending.insert(key.clone()) {
            return;
        }
        self.errors.remove(&key);
        let fallback = match &answer {
            Answer::Approval { .. } => "Failed to submit approval decision.",
            Answer::Questions { .. } => "Failed to submit user input.",
            Answer::DismissQuestions { .. } => "Failed to dismiss the question.",
            _ => "Could not answer the request. Try again.",
        };
        let carries_text = matches!(answer, Answer::Questions { .. } | Answer::Approval { feedback: Some(_), .. });
        let is_secret = matches!(answer, Answer::Secret { .. } | Answer::SecretFields { .. });
        let result = self.host.clone().answer(&key.0, answer, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = result.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.sending.remove(&key);
                let waiting = key.0 != this.scope || ids(&this.requests).any(|id| id == key.1);
                match result {
                    Ok(()) if carries_text => drop(this.sent.insert(key.clone())),
                    Ok(()) => {}
                    Err(message) if waiting => {
                        this.errors.insert(key.clone(), message.unwrap_or(fallback.into()));
                        failed(this, window, cx);
                    }
                    Err(_) if is_secret => this.note("The secret request ended", "What you typed was cleared and not saved."),
                    Err(_) => {}
                }
                if !waiting {
                    this.close(&key, window, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn is_sending(&self, id: &SharedString) -> bool {
        self.sending.contains(&self.key(id))
    }

    // Approvals

    fn decide(&mut self, approval: &Approval, decision: Decision, feedback: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if !approval.live {
            return;
        }
        let answer = Answer::Approval { thread: approval.thread.clone(), request: approval.request.clone(), decision, feedback };
        self.send(self.key(&approval.request), answer, window, cx, |_, _, _| {});
    }

    fn send_feedback(&mut self, approval: &Approval, window: &mut Window, cx: &mut Context<Self>) {
        let Some((input, _)) = self.feedback.get(&self.key(&approval.request)) else { return };
        let feedback = input.read(cx).value().trim().to_owned();
        if !feedback.is_empty() {
            self.decide(approval, Decision::Decline, Some(feedback), window, cx);
        }
    }

    // Questions

    fn question(&self) -> Option<&Questions> {
        self.requests.questions.first()
    }

    fn at(&self, request: &Questions) -> usize {
        self.drafts.get(&self.key(&request.request)).map_or(0, |draft| draft.at).min(request.questions.len().saturating_sub(1))
    }

    /// Prepares the open question: its draft, its field and a focus handle for each option.
    fn show_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = self.question().cloned() else {
            self.field = None;
            self.advance = None;
            return;
        };
        let key = self.key(&request.request);
        let draft = self.drafts.entry(key.clone()).or_default();
        for question in &request.questions {
            draft.answers.entry(question.id.clone()).or_insert_with(|| Draft::seeded(question));
        }
        let Some(question) = request.questions.get(self.at(&request)) else { return };
        if self.field.as_ref().is_some_and(|field| field.key == key && field.question == question.id) {
            return;
        }
        let had_keyboard = self.field.as_ref().is_some_and(|field| field.input.read(cx).focus_handle(cx).is_focused(window));
        let option_had_keyboard = self.options.iter().any(|option| option.is_focused(window));
        self.advance = None;
        self.options = question.options.iter().map(|_| cx.focus_handle().tab_index(0).tab_stop(true)).collect();
        let draft = &self.drafts[&key].answers[&question.id];
        let placeholder = if question.options.is_empty() { "Type your answer" } else { "Type your own answer, or leave this blank to use the selected option" };
        let input = cx.new(|cx| {
            TextareaState::new(window, cx).auto_grow(1, 6).submit_on_enter(true).placeholder(placeholder).default_value(draft.text.clone().unwrap_or_default())
        });
        input.update(cx, |input, cx| input.set_selected_range(input.text().len()..input.text().len(), cx));
        let changes = cx.subscribe_in(&input, window, |this, input, event, window, cx| match event {
            InputEvent::Change => this.typed_answer(input.read(cx).value().to_string(), cx),
            InputEvent::PressEnter { shift: false, .. } => this.next(window, cx),
            InputEvent::Focus | InputEvent::Blur => cx.notify(),
            _ => {}
        });
        let chosen = question.options.iter().position(|option| draft.is_selected(option)).unwrap_or(0);
        if (had_keyboard || option_had_keyboard) && !question.options.is_empty() && (option_had_keyboard || !allows_text(question)) {
            window.focus(&self.options[chosen], cx);
        } else if had_keyboard || option_had_keyboard {
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        self.field = Some(AnswerField { key, question: question.id.clone(), input, _changes: changes });
        cx.notify();
    }

    fn typed_answer(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(field) = &self.field else { return };
        let question = self.question().and_then(|request| request.questions.iter().find(|question| question.id == field.question)).cloned();
        let draft = self.drafts.get_mut(&field.key).and_then(|draft| draft.answers.get_mut(&field.question));
        if let (Some(question), Some(draft)) = (question, draft) {
            draft.set_text(&question, text);
            self.sent.remove(&field.key);
            self.advance = None;
            cx.notify();
        }
    }

    fn choose(&mut self, option: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = self.question().cloned() else { return };
        if !self.requests.can_answer || !request.live || self.is_sending(&request.request) {
            return;
        }
        let question = &request.questions[self.at(&request)];
        let (key, Some(option)) = (self.key(&request.request), question.options.get(option)) else { return };
        let Some(draft) = self.drafts.get_mut(&key).and_then(|draft| draft.answers.get_mut(&question.id)) else { return };
        let displaced = draft.typed().map(str::to_owned);
        draft.toggle(question, option);
        if let Some(field) = &self.field {
            field.input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        if let Some(text) = displaced {
            self.set_aside(key.0.clone(), text, window, cx);
            self.note("Your typed text was set aside", "The option you chose replaced it. The text is in the message box.");
        }
        self.advance = (question.multi_select != Some(true)).then(|| {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(ADVANCE).await;
                let _ = this.update_in(cx, |this, window, cx| this.next(window, cx));
            })
        });
        cx.notify();
    }

    /// Chooses an option by its number. False when no question takes it. A held key repeats, and must
    /// not answer the question after this one.
    fn pick(&mut self, digit: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(request) = self.question() else { return false };
        let collapsed = self.drafts.get(&self.key(&request.request)).is_some_and(|draft| draft.collapsed);
        let count = request.questions.get(self.at(request)).map_or(0, |question| question.options.len());
        if digit > count || collapsed || !request.live || !self.requests.can_answer || self.is_sending(&request.request) {
            return false;
        }
        if !self.held {
            self.choose(digit - 1, window, cx);
        }
        true
    }

    /// Alt and a digit choose an option wherever the keyboard is.
    pub(super) fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = SharedString::from(event.keystroke.key.clone());
        self.held = event.is_held || self.down.as_ref() == Some(&key);
        self.down = Some(key);
        if event.keystroke.modifiers == Modifiers::alt() && digit(&event.keystroke.key).is_some_and(|digit| self.pick(digit, window, cx)) {
            cx.stop_propagation();
        }
    }

    pub(super) fn key_up(&mut self) {
        self.down = None;
        self.held = false;
    }

    /// Takes text typed while no field had the keyboard: a digit chooses an option, anything else
    /// goes into the open question's answer. False when nothing here wants it.
    pub fn typed(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if digit(text).is_some_and(|digit| self.pick(digit, window, cx)) {
            return true;
        }
        if !self.focus_answer(window, cx) {
            return false;
        }
        if let Some(field) = &self.field {
            field.input.update(cx, |input, cx| input.insert(text.to_owned(), window, cx));
        }
        true
    }

    /// Moves the keyboard to the open question's answer. False when it takes none.
    pub fn focus_answer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(request) = self.question() else { return false };
        let takes_text = request.live && self.requests.can_answer && request.questions.get(self.at(request)).is_some_and(allows_text);
        let key = self.key(&request.request);
        let Some(field) = self.field.as_ref().filter(|_| takes_text && !self.sending.contains(&key)) else { return false };
        field.input.update(cx, |input, cx| input.focus(window, cx));
        if let Some(draft) = self.drafts.get_mut(&key) {
            draft.collapsed = false;
        }
        cx.notify();
        true
    }

    /// Goes to the next question, or sends the answers after the last one.
    fn next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.advance = None;
        let Some(request) = self.question().cloned().filter(|request| request.live) else { return };
        let (key, at) = (self.key(&request.request), self.at(&request));
        let Some(draft) = self.drafts.get_mut(&key) else { return };
        if at + 1 < request.questions.len() {
            if answers::answers(&request.questions[at..=at], &draft.answers).is_some() {
                draft.at = at + 1;
                self.show_question(window, cx);
            }
        } else if let Some(answers) = answers::answers(&request.questions, &draft.answers) {
            let answer = Answer::Questions { thread: request.thread.clone(), request: request.request.clone(), answers };
            self.send(key, answer, window, cx, |_, _, _| {});
        }
    }

    fn previous(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.question().map(|request| self.key(&request.request)) else { return };
        if let Some(draft) = self.drafts.get_mut(&key) {
            draft.at = draft.at.saturating_sub(1);
            self.show_question(window, cx);
        }
    }

    // Secrets

    fn secret_inputs(&self, request: &SecretRequest, window: &mut Window, cx: &mut Context<Self>) -> Vec<SecretInput> {
        let new = |field: super::SecretField| {
            let state = cx.new(|cx| InputState::new(window, cx).masked(field.secret).placeholder(field.placeholder));
            let request = request.clone();
            let changes = cx.subscribe_in(&state, window, move |this, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } => this.save_secret(&request, window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            });
            SecretInput { state, _changes: changes }
        };
        secret_fields(request).into_iter().map(new).collect()
    }

    fn has_secret(&self, item: &SharedString, cx: &App) -> bool {
        self.secrets.get(item).is_some_and(|inputs| inputs.iter().any(|input| input.state.read(cx).text().len() > 0))
    }

    /// The values to save. None until every required field has one.
    fn secret_answer(&self, request: &SecretRequest, cx: &App) -> Option<Answer> {
        let mut values = Vec::new();
        for (field, input) in secret_fields(request).into_iter().zip(self.secrets.get(&request.item)?) {
            let value = input.state.read(cx).value().trim().to_owned();
            if !value.is_empty() {
                values.push((field.name, Secret::new(value)));
            } else if !field.optional {
                return None;
            }
        }
        let (thread, item) = (request.thread.clone(), request.item.clone());
        match request.fields {
            Some(_) => (!values.is_empty()).then_some(Answer::SecretFields { thread, item, values }),
            None => Some(Answer::Secret { thread, item, value: values.pop()?.1 }),
        }
    }

    fn save_secret(&mut self, request: &SecretRequest, window: &mut Window, cx: &mut Context<Self>) {
        let Some(answer) = self.secret_answer(request, cx).filter(|_| self.requests.can_answer && !self.is_sending(&request.item)) else { return };
        // The fields empty at once, and new ones take their place so that no undo step keeps a value.
        // Only a failed answer puts the values back.
        let typed: Vec<_> = self.secrets.get(&request.item).into_iter().flatten().map(|input| input.state.read(cx).value()).collect();
        let card = self.cards[&request.item].clone();
        if card.contains_focused(window, cx) {
            // The field that has the keyboard goes; the card holds on to it until the result is in.
            window.focus(&card, cx);
        }
        let inputs = self.secret_inputs(request, window, cx);
        self.secrets.insert(request.item.clone(), inputs);
        let scope = self.scope.clone();
        let item = request.item.clone();
        self.send(self.key(&request.item), answer, window, cx, move |this, window, cx| {
            if this.scope != scope { return; }
            let Some(inputs) = this.secrets.get(&item) else { return };
            for (input, value) in inputs.iter().zip(typed) {
                input.state.update(cx, |input, cx| input.set_value(value, window, cx));
            }
            if let Some(input) = inputs.first().filter(|_| card.is_focused(window)) {
                input.state.update(cx, |input, cx| input.focus(window, cx));
            }
        });
    }

    fn decline_secret(&mut self, request: &SecretRequest, window: &mut Window, cx: &mut Context<Self>) {
        let answer = Answer::DeclineSecret { thread: request.thread.clone(), item: request.item.clone() };
        self.send(self.key(&request.item), answer, window, cx, |_, _, _| {});
    }
}

fn ids(requests: &Requests) -> impl Iterator<Item = SharedString> {
    let approvals = requests.approvals.iter().map(|approval| &approval.request);
    let questions = requests.questions.iter().map(|request| &request.request);
    let secrets = requests.secrets.iter().map(|request| &request.item);
    let moves = requests.moves.iter().map(|request| &request.item);
    approvals.chain(questions).chain(secrets).chain(moves).chain(requests.unsupported.iter().map(|request| &request.id)).cloned()
}

fn digit(key: &str) -> Option<usize> {
    key.parse().ok().filter(|digit| (1..=9).contains(digit) && key.len() == 1)
}

/// What an approval is called, and what the text in it is.
fn kind_words(kind: &ApprovalKind) -> (&'static str, &'static str) {
    match kind {
        ApprovalKind::Command => ("Command approval", "Command"),
        ApprovalKind::FileChange => ("File change approval", "File change"),
        ApprovalKind::FileRead => ("File read approval", "File to read"),
        ApprovalKind::McpElicitation => ("App access approval", "App access request"),
        ApprovalKind::Permission | ApprovalKind::Other(_) => ("App permission approval", "Permission request"),
    }
}
