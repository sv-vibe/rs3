//! What the user answers while an agent waits, and the pickers under the message box.
//!
//! Views only: [`Pane`] draws [`Requests`] and hands every [`Answer`] to its [`Host`]; [`Pickers`]
//! draws [`Choices`] and reports each [`Picked`]. `wire` turns both into the server's types.
//!
//! Known gap: a question cannot be answered with attachments here. The web app can.
mod answers;
mod options;
mod pane;
mod pickers;
mod search;
mod text;
#[cfg(test)]
mod tests;
pub mod wire;

pub use answers::Secret;
pub use options::{Instance, Selection};
pub use pane::{Host, Pane};
pub use pickers::{Choices, Favorite, Mode, Modes, Picked, Pickers, commands, keys, model_label};

use gpui_kit::{SharedString, assets::icon_assets};
use rs3_wire::generated::{
    OrchestrationV2UserInputQuestion as Question, ProviderApprovalDecision as Decision, ProviderApprovalFullAccessOverride as Override,
    ProviderApprovalOption as ApprovalOption, ProviderApprovalPushHooks as PushHooks, ProviderRequestKind as ApprovalKind,
};

icon_assets!(pub Icons, [ArrowUpRight, Gauge, KeyRound, Lock, MonitorUp, PenLine, Shield, ShieldCheck, ShieldOff, X]);

/// Everything a thread waits on, oldest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Requests {
    pub approvals: Vec<Approval>,
    pub questions: Vec<Questions>,
    pub secrets: Vec<SecretRequest>,
    pub moves: Vec<MoveRequest>,
    pub unsupported: Vec<Unsupported>,
    /// `orchestration:operate`: without it nothing here can be answered.
    pub can_answer: bool,
    /// `settings:write`: without it the server refuses "Always allow in this project".
    pub can_remember: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Approval {
    /// The thread that asked: the open one, or a subagent's.
    pub thread: SharedString,
    /// Set when a subagent asked.
    pub from: Option<SharedString>,
    pub request: SharedString,
    pub kind: ApprovalKind,
    pub detail: Option<SharedString>,
    pub reason: Option<SharedString>,
    pub app: Option<SharedString>,
    pub hooks: Option<PushHooks>,
    /// Why it asks although the thread has full access.
    pub despite_full_access: Option<Override>,
    /// The decisions the server offers. Without any, the four every approval has.
    pub options: Option<Vec<ApprovalOption>>,
    /// Whether the agent can still take an answer.
    pub live: bool,
    pub feedback: bool,
}

/// One request, which can hold several questions.
#[derive(Clone, Debug, PartialEq)]
pub struct Questions {
    pub thread: SharedString,
    pub request: SharedString,
    pub questions: Vec<Question>,
    pub live: bool,
    pub dismissible: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SecretRequest {
    pub thread: SharedString,
    pub item: SharedString,
    pub label: SharedString,
    pub reason: SharedString,
    pub url: Option<SharedString>,
    pub placeholder: Option<SharedString>,
    /// Saved to a file the agent's commands can read, rather than hidden from the agent.
    pub file: bool,
    pub fields: Option<Vec<SecretField>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SecretField {
    pub name: SharedString,
    pub label: SharedString,
    pub placeholder: SharedString,
    pub secret: bool,
    pub optional: bool,
}

/// An agent asks to go on with its thread on another node.
#[derive(Clone, Debug, PartialEq)]
pub struct MoveRequest {
    pub item: SharedString,
    /// The node the agent suggests, and its name.
    pub node: Option<String>,
    pub label: Option<SharedString>,
    pub reason: Option<SharedString>,
}

/// A request this app cannot answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Unsupported {
    pub id: SharedString,
    /// The server's name for it.
    pub kind: SharedString,
    /// Whether the web app has a card for it, as far as this build knows.
    pub in_web: bool,
}

/// One answer. `wire::call` gives the server method and fields for it.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Approval { thread: SharedString, request: SharedString, decision: Decision, feedback: Option<String> },
    Questions { thread: SharedString, request: SharedString, answers: serde_json::Map<String, serde_json::Value> },
    DismissQuestions { thread: SharedString, request: SharedString },
    /// For a request without fields.
    Secret { thread: SharedString, item: SharedString, value: Secret },
    /// For a request with fields: only those that have a value.
    SecretFields { thread: SharedString, item: SharedString, values: Vec<(SharedString, Secret)> },
    DeclineSecret { thread: SharedString, item: SharedString },
}
