//! Between the server's types and this module's: what a thread waits on, the call each answer
//! makes, and what the pickers offer.
use super::{
    Answer, Approval, ApprovalKind, Choices, Instance, Mode, MoveRequest, Questions, Requests, SecretField, SecretRequest, Secret, Selection, Unsupported,
};
use gpui_kit::SharedString;
use rs3_core::moves::{Shown, shown};
use rs3_wire::{
    Lenient, Map,
    generated::{
        Answer as SecretAnswer, AnswerDecline, AnswerSave, AnswerSaveSecret, AnswerSaveValues, Availability, ManagedPolicySummary,
        ModelSelection, OrchestrationDispatchCommandError2 as DispatchError, OrchestrationV2Command as Command,
        OrchestrationV2CommandRuntimeRequestRespond as Respond, OrchestrationV2CommandRuntimeRequestRespondRequired as RespondRequired,
        OrchestrationV2CommandThreadRuntimeModeSet as SetMode, OrchestrationV2CommandThreadUserInputDismiss as Dismiss,
        OrchestrationV2PendingRuntimeRequestSummaryKind as RequestKind, OrchestrationV2RuntimeRequest as RuntimeRequest,
        OrchestrationV2RuntimeRequestStatus as RequestStatus, OrchestrationV2TurnItem as TurnItem, 
        ProviderOptionDescriptor as Descriptor, ProviderOptionSelection,
        ProviderOptionSelectionValue as OptionValue, ResponseCapability, RuntimeMode, SecretRequestAnswerInput, SecretRequestErrorReason as Refusal,
        SecretStatus, SecretsAnswerRequestError, ServerProvider, ServerProviderState as State, Status as SignIn,
    },
};
use serde_json::Value;
use std::collections::HashSet;

/// What `thread` waits on, from its projection. Cheap enough for every change to its requests or items.
pub fn pending<'a>(thread: &str, requests: &[RuntimeRequest], items: impl Iterator<Item = &'a TurnItem> + Clone) -> Requests {
    let mut pending = Requests::default();
    for request in requests.iter().filter(|request| request.status == RequestStatus::Pending) {
        let live = matches!(request.response_capability, ResponseCapability::Live(_));
        let by_message = matches!(request.response_capability, ResponseCapability::Message(_));
        let unsupported = |in_web| Unsupported { id: request.id.clone().into(), kind: request.kind.as_str().to_owned().into(), in_web };
        let kind = match &request.kind {
            RequestKind::Command => ApprovalKind::Command,
            RequestKind::FileChange => ApprovalKind::FileChange,
            RequestKind::FileRead => ApprovalKind::FileRead,
            RequestKind::McpElicitation => ApprovalKind::McpElicitation,
            RequestKind::Permission => ApprovalKind::Permission,
            RequestKind::UserInput => {
                let item = items.clone().filter_map(|item| match item {
                    TurnItem::UserInputRequest(item) if item.request_id == request.id => Some(item),
                    _ => None,
                });
                // Without its item the questions are not known yet.
                if let Some(item) = item.last() {
                    pending.questions.push(Questions {
                        thread: thread.to_owned().into(),
                        request: request.id.clone().into(),
                        questions: item.questions.clone(),
                        live: live || by_message,
                        dismissible: by_message || item.response_mode.is_some(),
                    });
                }
                continue;
            }
            // The web client shows nothing for these two either.
            RequestKind::AuthRefresh | RequestKind::DynamicToolCall => {
                pending.unsupported.push(unsupported(false));
                continue;
            }
            RequestKind::Other(_) => {
                pending.unsupported.push(unsupported(true));
                continue;
            }
        };
        let item = items.clone().filter_map(|item| match item {
            TurnItem::ApprovalRequest(item) if item.request_id == request.id => Some(item),
            _ => None,
        });
        let item = item.last();
        let text = |text: Option<&String>| text.filter(|text| !text.is_empty()).map(|text| text.clone().into());
        pending.approvals.push(Approval {
            thread: thread.to_owned().into(),
            from: None,
            request: request.id.clone().into(),
            kind,
            detail: text(item.and_then(|item| item.prompt.as_ref())),
            reason: text(item.and_then(|item| item.reason.as_ref())),
            app: text(item.and_then(|item| item.app_name.as_ref())),
            hooks: item.and_then(|item| item.push_hooks.clone()),
            despite_full_access: item.and_then(|item| item.full_access_override.clone()),
            options: item.and_then(|item| item.options.clone()),
            live,
            feedback: matches!(&request.response_capability, ResponseCapability::Live(live) if live.supports_feedback == Some(true)),
        });
    }
    for item in items {
        if let TurnItem::HandoffRequest(item) = item
            && shown(item, item.thread_id == thread) == Shown::Pending
        {
            pending.moves.push(MoveRequest {
                item: item.id.clone().into(),
                node: item.environment_id.clone(),
                label: item.label.clone().map(Into::into),
                reason: item.reason.as_ref().map(|reason| reason.trim().to_owned().into()).filter(|reason: &SharedString| !reason.is_empty()),
            });
        }
        // A fork shows the request too, but only the thread that asked can answer it.
        let TurnItem::SecretRequest(item) = item else { continue };
        if item.secret_status != SecretStatus::Pending || item.thread_id != thread {
            continue;
        }
        let field = |field: &rs3_wire::generated::Field| SecretField {
            name: field.name.clone().into(),
            label: field.label.clone().into(),
            placeholder: field.placeholder.clone().unwrap_or_default().into(),
            secret: field.secret != Some(false),
            optional: field.optional == Some(true),
        };
        pending.secrets.push(SecretRequest {
            thread: thread.to_owned().into(),
            item: item.id.clone().into(),
            label: item.label.clone().into(),
            reason: item.reason.trim().to_owned().into(),
            url: item.url.clone().map(Into::into),
            placeholder: item.placeholder.clone().map(Into::into),
            file: item.delivery.is_some(),
            fields: item.fields.as_ref().map(|fields| fields.iter().map(field).collect()),
        });
    }
    pending
}

impl Requests {
    /// Adds a subagent's approvals, which the open thread shows under the subagent's title.
    pub fn add_subagent(&mut self, title: &str, pending: Requests) {
        self.approvals.extend(pending.approvals.into_iter().map(|approval| Approval { from: Some(title.to_owned().into()), ..approval }));
    }
}

/// The server call for an answer. Do not log `Secret`: the wire type prints its value.
pub enum Call {
    /// `orchestration.dispatchCommand`
    Dispatch(Command),
    /// `secrets.answerRequest`
    Secret(SecretRequestAnswerInput),
}

/// `command_id` is a new UUID for every attempt; an answer to a secret request does not carry one.
pub fn call(answer: Answer, command_id: impl Into<String>) -> Call {
    let secret = |thread: String, item: String, answer| Call::Secret(SecretRequestAnswerInput { answer, thread_id: thread, turn_item_id: item });
    match answer {
        Answer::Approval { thread, request, decision, feedback } => {
            let respond = Respond { decision: Some(decision), feedback, ..respond(command_id, request, thread) };
            Call::Dispatch(respond.into())
        }
        Answer::Questions { thread, request, answers } => {
            let respond = Respond { answers: Some(Value::Object(answers)), ..respond(command_id, request, thread) };
            Call::Dispatch(respond.into())
        }
        Answer::DismissQuestions { thread, request } => {
            Call::Dispatch(Dismiss { command_id: command_id.into(), request_id: request.into(), thread_id: thread.into() }.into())
        }
        Answer::Secret { thread, item, value } => {
            let save = AnswerSave::Secret(Box::new(AnswerSaveSecret { secret: value.reveal() }));
            secret(thread.into(), item.into(), SecretAnswer::Save(Box::new(save)))
        }
        Answer::SecretFields { thread, item, values } => {
            let values: Map<String, String> = values.into_iter().map(|(name, value)| (name.into(), Secret::reveal(value))).collect();
            let save = AnswerSave::Values(Box::new(AnswerSaveValues { values }));
            secret(thread.into(), item.into(), SecretAnswer::Save(Box::new(save)))
        }
        Answer::DeclineSecret { thread, item } => secret(thread.into(), item.into(), SecretAnswer::Decline(Box::new(AnswerDecline {}))),
    }
}

fn respond(command_id: impl Into<String>, request: SharedString, thread: SharedString) -> Respond {
    RespondRequired { command_id: command_id.into(), request_id: request.into(), thread_id: thread.into() }.into()
}

/// The server's own words for a refused command.
pub fn dispatch_failure(error: &DispatchError) -> Option<String> {
    match error {
        DispatchError::OrchestrationV2DispatchCommandError(error) => Some(error.message.clone()),
        DispatchError::EnvironmentAuthorizationError(error) => Some(error.message.clone()),
        DispatchError::Unknown(_) => None,
    }
}

/// Only known server errors have words of their own. Never show the text of any other failure of a
/// secret call: it can hold the value.
pub fn secret_failure(error: &SecretsAnswerRequestError) -> Option<String> {
    let error = match error {
        SecretsAnswerRequestError::SecretRequestError(error) => error,
        SecretsAnswerRequestError::EnvironmentAuthorizationError(error) => return Some(error.message.clone()),
        SecretsAnswerRequestError::Unknown(_) => return None,
    };
    let text = match error.reason {
        Refusal::LoadFailed => "Could not load the secret request.",
        Refusal::NotFound => "This secret request no longer exists.",
        Refusal::AlreadyAnswered => "This secret request was already answered.",
        Refusal::FieldsMismatch => "This request asks for different values. Update the app and try again.",
        Refusal::AgentStopped => "The agent that asked has stopped, so this secret can't be used.",
        Refusal::StoreFailed => "Could not store the secret.",
        Refusal::RecordFailed => "Saved the secret, but could not update the request.",
        _ => return None,
    };
    Some(text.into())
}

pub fn set_mode(command_id: impl Into<String>, thread: impl Into<String>, mode: RuntimeMode) -> Command {
    SetMode { command_id: command_id.into(), runtime_mode: mode, thread_id: thread.into() }.into()
}

impl From<&Selection> for ModelSelection {
    fn from(selection: &Selection) -> Self {
        let options = selection.options.iter().filter_map(|(id, value)| {
            let value = match value {
                Value::Bool(value) => OptionValue::Flag(*value),
                value => OptionValue::Text(value.as_str()?.to_owned()),
            };
            Some(ProviderOptionSelection { id: id.clone(), value })
        });
        let options: Vec<_> = options.collect();
        ModelSelection {
            instance_id: Some(Some(selection.instance.to_string())),
            options: (!options.is_empty()).then_some(Some(options)),
            ..ModelSelection::new(selection.model.clone())
        }
    }
}

impl From<&ModelSelection> for Selection {
    fn from(selection: &ModelSelection) -> Self {
        let options = selection.options.iter().flatten().flatten().map(|option| {
            let value = match &option.value {
                OptionValue::Flag(value) => Value::from(*value),
                OptionValue::Text(value) => value.clone().into(),
                OptionValue::Unknown(value) => value.clone(),
            };
            (option.id.clone(), value)
        });
        Selection { instance: selection.instance_id.clone().flatten().unwrap_or_default().into(), model: selection.model.clone().into(), options: options.collect() }
    }
}

const MODES: [RuntimeMode; 4] = [RuntimeMode::ApprovalRequired, RuntimeMode::AutoAcceptEdits, RuntimeMode::Auto, RuntimeMode::FullAccess];

/// What the pickers offer, from the server's configuration.
///
/// `started` is set once a thread has a turn: it then stays with providers that can go on with it.
#[allow(clippy::too_many_arguments)]
pub fn choices(
    providers: &[ServerProvider],
    profiles: Option<&Map<String, Lenient<Descriptor>>>,
    policy: Option<&ManagedPolicySummary>,
    selection: Selection,
    reported: Option<Selection>,
    mode: RuntimeMode,
    started: bool,
    can_change: bool,
) -> Choices {
    let current = providers.iter().find(|provider| provider.instance_id == selection.instance.as_ref());
    let group = |provider: &ServerProvider| provider.continuation.as_ref().map(|continuation| continuation.group_key.clone());
    let goes_on = |provider: &ServerProvider| {
        current.is_none_or(|current| provider.driver == current.driver && (group(current).is_none() || group(provider) == group(current)))
    };
    let instances = providers.iter().filter(|provider| is_ready(provider)).map(|provider| {
        let name = provider.display_name.clone().unwrap_or_else(|| provider.instance_id.clone());
        let mut models = provider.models.clone();
        // The server sends a list of options that several models share only once.
        for capabilities in models.iter_mut().filter_map(|model| model.capabilities.as_mut()) {
            if let Some(profile) = capabilities.option_profile_id.take() {
                capabilities.option_descriptors = profiles.and_then(|profiles| profiles.get(&profile)).map(|options| options.0.clone());
            }
        }
        Instance {
            id: provider.instance_id.clone().into(),
            disabled: (started && !goes_on(provider)).then(|| format!("{name} is unavailable in this thread. Start a new thread to switch providers.").into()),
            name: name.into(),
            models,
            backends: provider.sub_providers.clone().unwrap_or_default(),
        }
    });
    let instances = instances.collect();
    let supported = current.and_then(|provider| provider.supported_runtime_modes.as_deref()).filter(|modes| !modes.is_empty());
    let rank = |mode: &RuntimeMode| MODES.iter().position(|known| known == mode);
    let highest = policy.and_then(|policy| policy.limits.as_ref()?.max_runtime_mode.as_ref());
    let modes: Vec<Mode> = MODES
        .into_iter()
        .filter(|mode| supported.is_none_or(|supported| supported.contains(mode)))
        .map(|mode| Mode {
            refused: policy.zip(highest).filter(|(_, highest)| rank(&mode) > rank(highest)).map(|(policy, highest)| {
                format!("{} limits threads to {}.", policy.organization, super::pickers::mode_text(highest).0).into()
            }),
            mode,
        })
        .collect();
    // A thread kept in a mode its provider lacks runs in the first one it has.
    let mode = if modes.iter().any(|offered| offered.mode == mode) { mode } else { modes.first().map_or(mode, |offered| offered.mode.clone()) };
    Choices { instances, selection, reported, mode, modes, favorites: HashSet::new(), can_change, started, can_prefer: false }
}

pub fn automatic_model(providers: &[ServerProvider], settings: &Value, project: &str) -> Option<ModelSelection> {
    providers.iter().filter(|provider| is_ready(provider)).find_map(|provider| {
        let id = &provider.instance_id;
        if !rs3_core::settings::project::provider_enabled(settings, Some(project), id) {
            return None;
        }
        let hidden = settings["providerModelPreferences"][id]["hiddenModels"].as_array();
        let model = provider.models.iter()
            .filter(|model| model.is_custom || !hidden.is_some_and(|items| items.iter().any(|item| item == &model.slug)))
            .min_by_key(|model| (model.is_custom, model.is_default != Some(true)))?;
        Some(ModelSelection { instance_id: Some(Some(id.clone())), ..ModelSelection::new(model.slug.clone()) })
    })
}

/// Whether a provider's models can be used now. A warning still offers what earlier checks found.
fn is_ready(provider: &ServerProvider) -> bool {
    if !provider.enabled || provider.availability == Some(Availability::Unavailable) {
        return false;
    }
    let backends = provider.sub_providers.as_ref();
    let usable = |name: &String| backends.is_some_and(|backends| backends.iter().any(|backend| backend.name == *name && backend.unavailable_reason.is_none()));
    let warning = provider.status == State::Warning;
    provider.status == State::Ready
        || (warning && provider.models.iter().any(|model| model.sub_provider.as_ref().is_some_and(usable)))
        || (backends.is_none()
            && (provider.models_retained == Some(true)
                || (warning && provider.installed && provider.auth.status == SignIn::Authenticated && !provider.models.is_empty())))
}
