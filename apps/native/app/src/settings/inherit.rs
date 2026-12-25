//! Shows where a setting's value comes from, and which projects have their own.
use super::{Settings, rows::Shown, table::{Control, Setting, Where}};
use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme as _, Icon, Sizable as _, button::{Button, ButtonVariants as _}, h_flex, popover::Popover, v_flex},
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::settings::{contract, project::Source, same, scoped::{self, Change}};
use serde_json::Value;

struct Layer {
    name: &'static str,
    value: String,
    is_in_force: bool,
}

/// How a value reads in one line.
pub fn describe(setting: &Setting, value: &Value) -> String {
    let null = |text: &str| text.to_owned();
    if let Control::Choice(options) = setting.control
        && let Some((_, label)) = options.iter().find(|(option, _)| *option == value.as_str())
    {
        return label.to_string();
    }
    match value {
        Value::Null => match setting.control {
            Control::Model { none: Some(none), .. } => null(none),
            Control::Days { .. } => null("Never"),
            _ if setting.key == "defaultThreadEnvMode" || setting.key == "worktreeSubmodules" => null("Inherit"),
            _ => null("Not set"),
        },
        Value::Bool(true) => null("On"),
        Value::Bool(false) => null("Off"),
        Value::Number(days) if matches!(setting.control, Control::Days { .. }) => format!("{days} day{}", if days.as_i64() == Some(1) { "" } else { "s" }),
        Value::Number(number) => number.to_string(),
        Value::String(text) if text.is_empty() => null("Empty"),
        Value::String(text) => text.clone(),
        Value::Array(items) => format!("{} item{}", items.len(), if items.len() == 1 { "" } else { "s" }),
        Value::Object(_) => match (value["model"].as_str(), value["profile"].as_str()) {
            (Some(model), _) => model.into(),
            (_, Some("custom")) => null("Advanced"),
            (_, Some(profile)) => profile.into(),
            _ => null("Custom"),
        },
    }
}

fn layers(setting: &Setting, target: &scoped::Target, environment: &Value) -> Vec<Layer> {
    let own = setting.read(&target.settings, target.project.as_deref());
    let shared = setting.read(environment, None);
    let default = match setting.fields {
        [field] if setting.key == "worktreeCleanup" => contract().default("storageCleanup")[*field].clone(),
        fields => scoped::pick(contract().default(setting.key), fields),
    };
    let backed = contract().project_file.get(setting.key);
    let mut source = target.sources.get(setting.key).copied().unwrap_or(Source::Environment);
    if source == Source::Project && !setting.fields.is_empty() && same(&own, &shared) {
        source = Source::Environment;
    }
    let is_set = !same(&shared, &default);
    let inherits = || "Inherits".to_owned();
    let mut layers = Vec::new();
    if target.project.is_some() && setting.place == Where::Project {
        layers.push(Layer { name: "Project", value: if source == Source::Project { describe(setting, &own) } else { inherits() }, is_in_force: source == Source::Project });
    }
    layers.push(Layer { name: "Environment", value: if is_set { describe(setting, &shared) } else { inherits() }, is_in_force: source == Source::Environment && is_set });
    if target.project.is_some() && backed.is_some() {
        layers.push(Layer { name: "rs3.json", value: if source == Source::File { describe(setting, &own) } else { inherits() }, is_in_force: source == Source::File });
    }
    layers.push(Layer { name: "Default", value: describe(setting, backed.map_or(&default, |backed| &backed.built_in)), is_in_force: source == Source::Environment && !is_set });
    layers
}

fn summary(this: &Settings, setting: &Setting, shown: &Shown) -> String {
    let default = this.now.targets.first().zip(this.now.environments.iter().find(|environment| Some(&environment.id) == this.now.targets.first().map(|target| &target.environment)));
    let is_default = default.and_then(|(target, environment)| environment.settings.as_ref().map(|settings| layers(setting, target, settings))).is_some_and(|layers| layers.last().is_some_and(|layer| layer.is_in_force));
    match shown.source {
        _ if shown.is_mixed => "Mixed across selected environments".into(),
        None => "Mixed across selected environments".into(),
        Some(Source::Project) => "Overridden for this project".into(),
        Some(Source::File) => "Inherited from the repository's rs3.json".into(),
        Some(Source::Environment) if is_default => "Built-in default".into(),
        Some(Source::Environment) if this.now.scope.is_project() => match &this.now.targets[..] {
            [only] => format!("Inherited from {}", only.label),
            _ => "Inherited from environment".into(),
        },
        Some(Source::Environment) => "Set on the environment".into(),
    }
}

/// The small button beside a setting's name that opens the explanation.
pub fn button(this: &Settings, setting: &'static Setting, shown: &Shown, cx: &mut Context<Settings>) -> AnyElement {
    let colors = cx.theme().colors;
    let targeted: Vec<_> = this.now.environments.iter().filter(|environment| this.now.targets.iter().any(|target| target.environment == environment.id)).collect();
    let overriding = if this.now.scope.is_project() { vec![] } else { scoped::overriding(&targeted, &[setting.key], setting.fields) };
    let mut summary = summary(this, setting, shown);
    if !overriding.is_empty() {
        summary = format!("{summary} · {} project override{}", overriding.len(), if overriding.len() == 1 { "" } else { "s" });
    }
    let color = if shown.is_mixed { colors.warning } else if shown.source == Some(Source::Project) { colors.primary } else { colors.muted_foreground };
    let trigger = Button::new("inheritance").ghost().xsmall().icon(Icon::new(IconName::Layers).text_color(color)).tooltip(summary.clone()).accessibility_label(format!("{summary}. Show where this value comes from"));
    let view = cx.entity();
    Popover::new(ElementId::Name(format!("inheritance-{}", setting.id()).into()))
        .trigger(trigger)
        .content(move |_, _, cx| {
            let this = view.read(cx);
            let colors = cx.theme().colors;
            let many = this.now.targets.len() > 1;
            let targets = this.now.targets.iter().filter_map(|target| {
                let settings = this.now.environments.iter().find(|environment| environment.id == target.environment)?.settings.as_ref()?;
                let layers = layers(setting, target, settings).into_iter().map(|layer| {
                    h_flex()
                        .id(layer.name)
                        .role(Role::ListItem)
                        .aria_label(format!("{}: {}{}", layer.name, layer.value, if layer.is_in_force { ", in use" } else { "" }))
                        .px_2()
                        .py_1()
                        .gap_3()
                        .rounded(px(6.))
                        .text_color(if layer.is_in_force { colors.foreground } else { colors.muted_foreground })
                        .when(layer.is_in_force, |line| line.bg(colors.foreground.opacity(0.06)).font_weight(FontWeight::MEDIUM))
                        .child(div().flex_1().child(layer.name))
                        .child(div().max_w(px(150.)).truncate().child(layer.value))
                        .child(div().w(px(14.)).when(layer.is_in_force, |mark| mark.child(Icon::new(IconName::Check).size_3p5().text_color(colors.primary))))
                });
                let place = this.now.scope.checkouts.iter().find(|checkout| checkout.environment == target.environment && Some(&checkout.project) == target.project.as_ref()).map(|checkout| checkout.root.clone());
                let name = place.filter(|_| many).map_or(target.label.clone(), |place| format!("{} · {place}", target.label));
                Some(v_flex().p_2().child(div().px_2().pb_1().text_xs().text_color(colors.muted_foreground).child(name)).child(v_flex().text_sm().children(layers)))
            });
            let clear = (!overriding.is_empty()).then(|| {
                let (view, projects) = (view.clone(), overriding.clone());
                let names = overriding.iter().map(|(environment, project)| {
                    let group = this.now.groups.iter().find(|group| group.checkouts.iter().any(|checkout| checkout.environment == *environment && checkout.project == *project));
                    div().px_2().py_1().text_sm().child(group.map_or(project.clone(), |group| group.name.clone()))
                });
                v_flex()
                    .p_2()
                    .border_t_1()
                    .border_color(colors.border)
                    .child(h_flex().px_2().text_xs().text_color(colors.muted_foreground).child(div().flex_1().child("Overridden by")).child(
                        Button::new("clear-overrides").link().xsmall().label(if overriding.len() == 1 { "Reset it" } else { "Reset all" }).on_click(move |_, _, cx| {
                            let change = Change::ClearProjects { projects: projects.clone(), keys: vec![setting.key], fields: if setting.key == "worktreeCleanup" { vec![] } else { setting.fields.to_vec() } };
                            view.update(cx, |this, cx| this.save(change, cx));
                        }),
                    ))
                    .children(names)
            });
            v_flex().w(px(300.)).max_h(px(420.)).id("inheritance").overflow_y_scroll().children(targets).children(clear)
        })
        .into_any_element()
}
