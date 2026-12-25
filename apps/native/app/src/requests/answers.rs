//! What counts as an answer. Ports `state/pendingUserInput.ts` and `secretRequest.ts` of the web client.
use super::{ApprovalOption, Decision, Question, SecretField, SecretRequest};
use gpui_kit::SharedString;
use regex::Regex;
use rs3_wire::generated::OrchestrationV2UserInputQuestionOption as QuestionOption;
use serde_json::{Map, Value};
use std::{collections::HashMap, fmt, sync::LazyLock};

/// A typed secret. It prints as `[hidden]`, so no log line can carry it.
#[derive(Clone, PartialEq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
    /// The value itself, for the one call that sends it.
    pub fn reveal(self) -> String {
        self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("[hidden]")
    }
}

/// What the user has chosen or typed for one question.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    pub selected: Vec<String>,
    pub text: Option<String>,
    /// The text is the agent's suggestion, not something the user typed.
    pub suggested: bool,
}

impl Draft {
    pub fn seeded(question: &Question) -> Self {
        let text = question.initial_answer.clone().filter(|_| allows_text(question));
        Draft { suggested: text.is_some(), text, ..Default::default() }
    }

    fn has_text(&self) -> bool {
        self.text.as_ref().is_some_and(|text| !text.trim().is_empty())
    }

    pub fn typed(&self) -> Option<&str> {
        self.text.as_deref().map(str::trim).filter(|text| !text.is_empty() && !self.suggested)
    }

    /// The option the click names. Typed text gives way to it.
    pub fn toggle(&mut self, question: &Question, option: &QuestionOption) {
        let value = option_value(option);
        self.text = Some(String::new());
        self.suggested = false;
        if question.multi_select != Some(true) {
            self.selected = vec![value.to_owned()];
        } else if let Some(at) = self.selected.iter().position(|chosen| chosen == value) {
            self.selected.remove(at);
        } else {
            self.selected.push(value.to_owned());
        }
    }

    pub fn set_text(&mut self, question: &Question, text: String) {
        if question.initial_answer.is_some() || !text.trim().is_empty() {
            self.selected.clear();
        }
        self.text = Some(text);
        self.suggested = false;
    }

    pub fn is_selected(&self, option: &QuestionOption) -> bool {
        !self.has_text() && self.selected.iter().any(|chosen| chosen == option_value(option))
    }
}

pub fn option_value(option: &QuestionOption) -> &str {
    option.value.as_deref().unwrap_or(&option.label)
}

pub fn allows_text(question: &Question) -> bool {
    question.allow_custom_answer != Some(false)
}

/// The answer to send for one question, or none while it still needs one.
fn answer(question: &Question, draft: &Draft) -> Option<Value> {
    let multiple = question.multi_select == Some(true);
    let required = question.required == Some(true);
    // Text cannot stand in for a required minimum of checked options.
    let needs_choice = multiple && required && question.min_selections.is_some();
    let text = draft.text.as_deref().filter(|_| allows_text(question));
    let text = if question.initial_answer.is_some() { text } else { text.map(str::trim).filter(|text| !text.is_empty()) };
    if let Some(text) = text.filter(|text| !text.is_empty() && !needs_choice) {
        return Some(text.into());
    }
    if question.required == Some(false) && question.options.is_empty() {
        return Some("".into());
    }
    let offered = |value: &&String| question.options.iter().any(|option| option_value(option) == *value);
    let selected: Vec<&String> = draft.selected.iter().filter(offered).collect();
    if !multiple {
        return selected.first().map(|value| value.as_str().into()).or(text.map(Value::from));
    }
    if selected.is_empty() {
        return match text {
            _ if needs_choice => None,
            Some(text) => Some(text.into()),
            // Checking nothing answers "none of these" unless a choice is required.
            None => (!required).then(|| Value::Array(Vec::new())),
        };
    }
    let least = question.min_selections.unwrap_or(1).max(0) as usize;
    (selected.len() >= least).then(|| selected.into_iter().cloned().collect())
}

/// The answers by question id, or none while a question still needs one. An optional choice left
/// open gets no entry.
pub fn answers(questions: &[Question], drafts: &HashMap<String, Draft>) -> Option<Map<String, Value>> {
    let mut answers = Map::new();
    for question in questions {
        let seeded = Draft::seeded(question);
        match answer(question, drafts.get(&question.id).unwrap_or(&seeded)) {
            Some(answer) => drop(answers.insert(question.id.clone(), answer)),
            None if question.required == Some(false) => {}
            None => return None,
        }
    }
    Some(answers)
}

/// The decisions to show: those with a button of their own, then those in the menu.
pub fn decisions(options: Option<&[ApprovalOption]>, can_remember: bool) -> (Vec<ApprovalOption>, Vec<ApprovalOption>) {
    let default = [
        (Decision::Cancel, "Cancel"),
        (Decision::Decline, "Decline"),
        (Decision::AcceptForSession, "Always allow this session"),
        (Decision::Accept, "Approve"),
    ];
    let options = options.map(<[_]>::to_vec).unwrap_or_else(|| {
        default.map(|(decision, label)| ApprovalOption { decision, label: label.into(), scope: None, warning: None }).to_vec()
    });
    let (main, mut more): (Vec<_>, Vec<_>) = options.into_iter().partition(|option| matches!(option.decision, Decision::Accept | Decision::Decline));
    more.retain(|option| option.scope.is_none() || can_remember);
    for option in more.iter_mut().filter(|option| option.scope.is_some()) {
        option.label = "Always allow in this project".into();
    }
    (main, more)
}

/// The inputs of a secret card. A request without fields has one, whose name is empty.
pub fn secret_fields(request: &SecretRequest) -> Vec<SecretField> {
    match &request.fields {
        None => vec![SecretField {
            name: "".into(),
            label: request.label.clone(),
            placeholder: request.placeholder.clone().unwrap_or("Paste the secret".into()),
            secret: true,
            optional: false,
        }],
        Some(fields) => fields
            .iter()
            .map(|field| SecretField { label: if field.optional { format!("{} (optional)", field.label).into() } else { field.label.clone() }, ..field.clone() })
            .collect(),
    }
}

/// The page a secret card may open, as address and host. Anything but http(s) is left out.
pub fn secret_page(request: &SecretRequest) -> Option<(SharedString, SharedString)> {
    static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"https?://[^\s<>"'`\[\]()]+"#).unwrap());
    let url = match &request.url {
        Some(url) => url.to_string(),
        // Only when the reason names one page: with several, the agent did not say which.
        None => {
            let mut links = LINK.find_iter(&request.reason).map(|link| link.as_str().trim_end_matches(['.', ',', ';', ':', '!', '?', '*', '_']));
            let first = links.next()?;
            links.all(|link| link == first).then(|| first.to_owned())?
        }
    };
    let host = page_host(&url)?.to_owned();
    Some((url.into(), host.into()))
}

/// The host a browser would open: a name before `@` is not it, and `\` ends it as `/` does.
fn page_host(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let authority = rest.split(['/', '\\', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?;
    (!host.is_empty()).then_some(host)
}
