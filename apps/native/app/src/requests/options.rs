//! A model's options: which there are, what each is set to, and how a pick changes them. Ports
//! `modelTraits.ts` and the option helpers of `packages/shared/src/model.ts`.
//!
//! Left out: "ultrathink" typed in the message, which on the web locks the reasoning level.
use gpui_kit::SharedString;
use rs3_wire::generated::{
    ProviderOptionChoice as Choice, ProviderOptionDescriptor as Descriptor, ProviderOptionDescriptorSelect as Select, Role, ServerProviderModel as Model, ServerProviderSubProvider as SubProvider,
};
use serde_json::Value;

/// The choice that sends no variant, unlike a variant some provider calls "default".
const NO_VARIANT: &str = "rs3:default";
const REASONING: [&str; 8] =
    ["reasoningEffort", "effort", "reasoning", "variant", "reasoning_effort", "thinking_level", "thought_level", "thinking"];

/// A set up provider, with the models it offers.
#[derive(Clone, Debug, PartialEq)]
pub struct Instance {
    pub id: SharedString,
    pub name: SharedString,
    pub models: Vec<Model>,
    /// The backends its models run on. Each is a section of its own.
    pub backends: Vec<SubProvider>,
    /// Why this thread cannot use it.
    pub disabled: Option<SharedString>,
}

/// A model and the options set for it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Selection {
    pub instance: SharedString,
    pub model: SharedString,
    /// Strings and booleans by option id.
    pub options: Vec<(String, Value)>,
}

impl Selection {
    pub fn get(&self, id: &str) -> Option<&Value> {
        self.options.iter().find(|(option, _)| option == id).map(|(_, value)| value)
    }
}

pub fn find_model<'a>(instances: &'a [Instance], selection: &Selection) -> Option<&'a Model> {
    let models = &instances.iter().find(|instance| instance.id == selection.instance)?.models;
    let wanted = selection.model.trim();
    models
        .iter()
        .find(|model| model.slug == wanted)
        .or_else(|| models.iter().find(|model| model.name.eq_ignore_ascii_case(wanted)))
        .or_else(|| models.iter().find(|model| model.aliases.iter().flatten().any(|alias| alias.eq_ignore_ascii_case(wanted))))
}

/// The model's options, each set to what the selection says or else to its default.
pub fn options(model: &Model, selection: &Selection) -> Vec<Descriptor> {
    let known = model.capabilities.iter().flat_map(|capabilities| capabilities.option_descriptors.iter().flatten());
    let has_ultracode = known.clone().any(|option| matches!(option, Descriptor::Boolean(option) if option.id == "ultracode"));
    // Ultracode was an effort level before it became a switch of its own.
    let old_ultracode = has_ultracode && selection.get("effort").is_some_and(|value| value == "ultracode");
    let set = |id: &str| match id {
        "effort" if old_ultracode => Some(Value::from("xhigh")),
        "ultracode" if old_ultracode => Some(selection.get(id).cloned().unwrap_or(true.into())),
        // A provider may default to fast; rs3 only uses it when the user chose it.
        "fastMode" => Some(selection.get(id).cloned().unwrap_or(false.into())),
        id => selection.get(id).cloned(),
    };
    known
        .filter_map(|option| match option {
            Descriptor::Boolean(option) => {
                let mut option = option.clone();
                option.current_value = set(&option.id).and_then(|value| value.as_bool()).or(option.current_value);
                Some(Descriptor::Boolean(option))
            }
            Descriptor::Select(option) => {
                let mut option = option.clone();
                if option.id == "agent" {
                    // Plan mode has its own control.
                    option.options.retain(|choice| choice.id != "plan");
                    option.current_value.take_if(|value| value == "plan");
                    if option.options.is_empty() {
                        return None;
                    }
                }
                let set = set(&option.id).and_then(|value| Some(value.as_str()?.trim().to_owned())).filter(|value| !value.is_empty());
                option.current_value = resolve(&option, set.as_deref().or(option.current_value.as_deref()));
                Some(Descriptor::Select(option))
            }
            Descriptor::Unknown(_) => None,
        })
        .collect()
}

fn default_choice(option: &Select) -> Option<String> {
    option.options.iter().find(|choice| choice.is_default == Some(true)).map(|choice| choice.id.clone())
}

fn resolve(option: &Select, value: Option<&str>) -> Option<String> {
    let fallback = || option.current_value.clone().or_else(|| default_choice(option));
    match value {
        None => fallback(),
        Some(value) if option.options.is_empty() => Some(value.into()),
        Some(value) if !option.options.iter().any(|choice| choice.id == value) => fallback(),
        Some(value) if is_typed(option, value) => default_choice(option),
        Some(value) => Some(value.into()),
    }
}

/// A level that is set by typing its name in the message, so pickers do not offer it.
fn is_typed(option: &Select, value: &str) -> bool {
    option.prompt_injected_values.iter().flatten().any(|typed| typed == value)
}

pub fn choices(option: &Select) -> impl Iterator<Item = &Choice> {
    option.options.iter().filter(|choice| !is_typed(option, &choice.id))
}

/// What a select shows as chosen. `reported` is what the provider says it used, for display only.
pub fn current(option: &Select, selection: &Selection, reported: Option<&Selection>) -> Option<String> {
    let explicit = selection.get(&option.id).is_some();
    if !explicit
        && let Some(reported) = reported.filter(|reported| reported.instance == selection.instance && reported.model == selection.model)
        && let Some(value) = reported.get(&option.id).and_then(Value::as_str)
    {
        return Some(value.into());
    }
    if option.id == "variant" && !explicit {
        // Without one none is sent, which is the catalog's Default choice.
        return option.options.iter().any(|choice| choice.id == NO_VARIANT).then(|| NO_VARIANT.into());
    }
    option.current_value.clone().or_else(|| default_choice(option))
}

fn is_reasoning(option: &Select) -> bool {
    option.role == Some(Role::Reasoning) || REASONING.contains(&option.id.as_str())
}

/// What a select shows its choice as.
pub fn label(option: &Select, selection: &Selection, reported: Option<&Selection>) -> Option<String> {
    let value = current(option, selection, reported);
    match option.options.iter().find(|choice| Some(&choice.id) == value.as_ref()) {
        Some(choice) => Some(choice.label.clone()),
        None if value.as_deref() == Some("default") => Some("Default".into()),
        None if option.id == "variant" => Some("Unknown".into()),
        None if option.id == "thinking" => Some(option.label.clone()),
        None => None,
    }
}

/// The option that sets how hard the model thinks.
pub fn reasoning(options: &[Descriptor]) -> Option<&Descriptor> {
    let select = options.iter().find(|option| matches!(option, Descriptor::Select(option) if is_reasoning(option)));
    select.or_else(|| options.iter().find(|option| matches!(option, Descriptor::Boolean(option) if REASONING.contains(&option.id.as_str()))))
}

/// The selection with one option changed. Every option with a value is then sent, as on the web.
pub fn with_option(options: &[Descriptor], selection: &Selection, id: &str, value: Value) -> Selection {
    let options = options
        .iter()
        .filter_map(|option| {
            let (option_id, held) = match option {
                Descriptor::Boolean(option) => (&option.id, option.current_value.map(Value::from)),
                Descriptor::Select(option) => (&option.id, option.current_value.clone().or_else(|| default_choice(option)).map(Value::from)),
                Descriptor::Unknown(_) => return None,
            };
            let value = if option_id == id { Some(value.clone()) } else { held };
            Some((option_id.clone(), value?))
        })
        .collect();
    Selection { options, ..selection.clone() }
}

/// The next or previous reasoning level, going round at the ends.
pub fn step_reasoning(options: &[Descriptor], selection: &Selection, reported: Option<&Selection>, up: bool) -> Option<Selection> {
    let option = options.iter().find_map(|option| match option {
        Descriptor::Select(option) if is_reasoning(option) => Some(option),
        _ => None,
    })?;
    let levels: Vec<&Choice> = choices(option).collect();
    if levels.len() < 2 {
        return None;
    }
    let now = current(option, selection, reported);
    let at = levels.iter().position(|level| Some(&level.id) == now.as_ref());
    let next = match (at, up) {
        (Some(at), true) => (at + 1) % levels.len(),
        (Some(at), false) => (at + levels.len() - 1) % levels.len(),
        (None, true) => 0,
        (None, false) => levels.len() - 1,
    };
    Some(with_option(options, selection, &option.id, levels[next].id.clone().into()))
}

/// Whether a service tier is a faster one.
pub fn is_fast(choice: &Choice) -> bool {
    choice.id != "default" && (["ultrafast", "fast", "priority"].contains(&choice.id.as_str()) || ["Fast", "Ultrafast"].contains(&choice.label.as_str()))
}

/// What the button that opens the options says.
pub fn summary(options: &[Descriptor], selection: &Selection, reported: Option<&Selection>) -> String {
    let mut labels: Vec<String> = Vec::new();
    let mut reasoning = None;
    // The speed in words, and whether it is a fast one.
    let mut speed: Option<(String, bool)> = None;
    for option in options {
        match option {
            Descriptor::Boolean(option) => match (option.id.as_str(), option.current_value == Some(true)) {
                ("fastMode", fast) => speed = Some((if fast { "Fast" } else { "Normal" }.into(), fast)),
                ("ultracode", false) => {}
                ("ultracode", true) => labels.push(option.label.clone()),
                (_, on) => labels.push(format!("{} {}", option.label, if on { "On" } else { "Off" })),
            },
            Descriptor::Select(option) => {
                let value = current(option, selection, reported);
                let choice = option.options.iter().find(|choice| Some(&choice.id) == value.as_ref());
                if option.id == "serviceTier" {
                    let fast = choice.is_some_and(is_fast);
                    if fast || (value.as_deref() == Some("default") && option.options.iter().any(is_fast)) {
                        speed = Some((choice.map_or("Normal".into(), |choice| choice.label.clone()), fast));
                        continue;
                    }
                }
                let Some(label) = label(option, selection, reported) else { continue };
                if reasoning.is_none() && is_reasoning(option) {
                    reasoning = Some(labels.len());
                }
                labels.push(label);
            }
            Descriptor::Unknown(_) => {}
        }
    }
    match (speed, reasoning) {
        (Some((speed, _)), _) if labels.is_empty() => return speed,
        (Some((speed, true)), Some(at)) => labels[at] = format!("{} {speed}", labels[at]),
        (Some((speed, true)), None) => labels.push(speed),
        _ => {}
    }
    labels.join(" · ")
}
