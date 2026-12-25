//! HTTP quota sources and dedicated text generation APIs of a single environment.
use super::{managed, patch, providers::report};
use crate::{live::Notice, settings::{
    Settings, dialogs::{Ask, Kind, ask, confirm}, picker::{self, Entry},
    rows::{Line, note, section}, rpc::GeneratorModels, table::Setting,
}};
use crate::settings::look::{Sizes as _};
use gpui_kit::{component::{WindowExt as _, Disableable as _, button::{Button, ButtonVariants as _}, h_flex, switch::Switch}, *};
use rs3_core::settings::object;
use serde_json::{Value, json};

const GENERATORS: &str = "textGenerators";
const USAGE: &str = "usageLimitSources";

pub fn render(this: &Settings, env: &str, cx: &mut Context<Settings>) -> Vec<AnyElement> {
    let Some(remote) = this.hub.read(cx).remote(env) else { return vec![] };
    let mut sections = Vec::new();
    for (field, title, add) in [(USAGE, "Usage providers", "Add HTTP source"), (GENERATORS, "Text generators", "Add generator")] {
        let generator = field == GENERATORS;
        if generator && !remote.policy()["limits"]["providers"]["allowedDrivers"].is_null() { continue; }
        let locked = !remote.may("providers:manage") || managed(this, env, field, cx).is_some();
        let add_env = env.to_owned();
        let action = Button::new(add).outline().xs().label(add).disabled(locked).on_click(cx.listener(move |this, _, window, cx| {
            edit(this, add_env.clone(), field, None, window, cx);
        }));
        let mut rows = vec![];
        for (id, config) in object(&remote.config("settings")[field]) {
            let url = config[if generator { "baseUrl" } else { "url" }].as_str().unwrap_or_default();
            let name = config["label"].as_str().unwrap_or(url).to_owned();
            let kind = if generator { "" } else if config["kind"] == "http" { "HTTP quota source" } else { "CLIProxyAPI" };
            let description = [kind, if name != url { url } else { "" }, if config["enabled"] == false { "Disabled" } else { "" }]
                .into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
            let disabled = locked || managed(this, env, &format!("{field}.{id}"), cx).is_some();
            let mut buttons = h_flex().gap_2();
            if generator {
                let (place, key) = (env.to_owned(), id.clone());
                let (owner, edited) = (env.to_owned(), id.clone());
                let (host, toggle) = (env.to_owned(), id.clone());
                let updates = remote.can("textGeneratorUpdates");
                let held = config.clone();
                buttons = buttons
                    .child(Button::new("models").outline().xs().label("Show models").disabled(!remote.may("providers:manage")).on_click(cx.listener(move |this, _, window, cx| models(this, &place, &key, None, window, cx))))
                    .child(Button::new("edit").outline().xs().label("Edit").accessibility_label(format!("Edit {name}")).disabled(disabled).on_click(cx.listener(move |this, _, window, cx| edit(this, owner.clone(), field, Some(edited.clone()), window, cx))))
                    .child(Switch::new("enabled").accessibility_label(format!("Enable {name}")).checked(config["enabled"] == true).disabled(disabled).on_click(cx.listener(move |this, on: &bool, _, cx| {
                        let mut next = held.clone();
                        next["enabled"] = (*on).into();
                        let value = if updates { json!({"update":next}) } else { next };
                        report(patch(this, &host, json!({field:{&toggle:value}}), cx), "Could not update generator", |_| {}, cx);
                    })));
            }
            let (place, key, label) = (env.to_owned(), id.clone(), name.clone());
            buttons = buttons.child(Button::new("remove").ghost().xs().label("Remove").accessibility_label(format!("Remove {name}")).disabled(disabled).on_click(cx.listener(move |_, _, window, cx| {
                let (view, place, key) = (cx.entity(), place.clone(), key.clone());
                confirm(format!("Remove {label}?"), if generator { "Selections using it fall back to the default text generation model." } else { "Its limits will no longer appear in Usage." }, "Remove", move |_, cx| view.update(cx, |this, cx| {
                    report(patch(this, &place, json!({field:{&key:null}}), cx), "Could not remove source", |_| {}, cx);
                }), window, cx);
            })));
            rows.push(Line::new(format!("{field}-{id}"), name, description).control(buttons).into_any_element());
        }
        if rows.is_empty() { rows.push(note(if generator { "No text generators configured." } else { "No usage sources configured." }, cx)); }
        sections.push(section(title, Some(action.into_any_element()), rows, cx));
    }
    sections
}

fn edit(this: &Settings, env: String, field: &'static str, editing: Option<String>, window: &mut Window, cx: &mut Context<Settings>) {
    let generator = field == GENERATORS;
    let Some(remote) = this.hub.read(cx).remote(&env) else { return };
    let saved = editing.as_ref().map(|id| remote.config("settings")[field][id].clone()).unwrap_or_default();
    let endpoint = if generator { "baseUrl" } else { "url" };
    let secret = if generator { "apiKey" } else { "managementKey" };
    let text = |key: &str| saved[key].as_str().unwrap_or_default().to_owned();
    let mut asks = vec![
        Ask::new(if generator { "Base URL" } else { "URL" }, text(endpoint), Kind::Line).placeholder(if generator { "http://localhost:11434/v1" } else { "http://localhost:8080/limits" }),
        Ask::new(if generator { "API key" } else { "Bearer token (optional)" }, "", Kind::Secret(!saved[secret].is_null() && saved[secret] != "")),
        Ask::new("Label (optional)", text("label"), Kind::Line),
    ];
    if generator {
        asks.push(Ask::new("API", "", Kind::Choice(vec!["OpenAI-compatible".into(), "Anthropic".into()], usize::from(saved["kind"] == "anthropic"))));
    }
    let title = if editing.is_some() { "Edit generator" } else if generator { "Add generator" } else { "Add HTTP source" };
    let view = cx.entity();
    ask(title, "The environment connects to this address.", if generator { "Connect" } else { "Add source" }, asks, move |given, _, cx| {
        let address = given[0].text();
        let url = url::Url::parse(address).ok().filter(|u| matches!(u.scheme(), "http" | "https") && u.username().is_empty() && u.password().is_none()).ok_or("Enter an HTTP or HTTPS URL without credentials.")?;
        if generator && (url.query().is_some() || url.fragment().is_some()) { return Err("Remove the query or fragment from the base URL.".into()); }
        let this = view.read(cx);
        let remote = this.hub.read(cx).remote(&env).ok_or("Reconnect the environment.")?;
        let settings = remote.config("settings");
        let sources = object(&settings[field]);
        if editing.as_ref().is_some_and(|id| !sources.contains_key(id)) { return Err("This generator was removed.".into()); }
        let kind = if !generator { "http" } else if given[3].choice() == 1 { "anthropic" } else { "openaiCompatible" };
        let host = &url[url::Position::BeforeHost..url::Position::AfterPort];
        let base = if generator { "custom".to_owned() } else { format!("http-{}", host.replace(':', "-")) };
        let existing = sources.iter().find(|(_, value)| !generator && value["kind"] == kind && value[endpoint] == address).map(|(key, _)| key.clone());
        let id = editing.clone().or(existing).unwrap_or_else(|| {
            (1..).map(|i| if i == 1 { base.clone() } else { format!("{base}-{i}") }).find(|id| {
                !sources.contains_key(id) && (!generator || (settings["providerInstances"][id].is_null() && !remote.config("providers").as_array().into_iter().flatten().any(|p| p["instanceId"] == id.as_str())))
            }).expect("a free source id")
        });
        let mut config = json!({"kind":kind, endpoint:address, secret:given[1].text(), "enabled":saved["enabled"] != false});
        if !given[2].text().is_empty() { config["label"] = given[2].text().into(); }
        if editing.is_some() && given[1].text().is_empty() && !saved[secret].is_null() { config[secret] = saved[secret].clone(); }
        let check = generator.then(|| this.hub.read(cx).call::<GeneratorModels>(&env, json!({"id":id,"config":config}), cx));
        let next = if editing.is_some() && remote.can("textGeneratorUpdates") { json!({"update":config}) } else { config };
        let (view, env) = (view.clone(), env.clone());
        Ok(cx.spawn(async move |cx| {
            if let Some(check) = check { check.await?; }
            cx.update(|cx| patch(view.read(cx), &env, json!({field:{id:next}}), cx)).await
        }))
    }, window, cx);
}

pub fn models(this: &Settings, env: &str, id: &str, setting: Option<&'static Setting>, window: &mut Window, cx: &mut Context<Settings>) {
    let work = this.hub.read(cx).call::<GeneratorModels>(env, json!({"id":id,"refresh":setting.is_none()}), cx);
    let (env, id) = (env.to_owned(), id.to_owned());
    cx.spawn_in(window, async move |this, cx| {
        let result = work.await;
        let _ = this.update_in(cx, |this, window, cx| {
            let data = match result {
                Ok(data) => data,
                Err(why) => return this.tell(Notice::failed("Could not load models", why), cx),
            };
            let entries = data["models"].as_array().into_iter().flatten().filter_map(|m| {
                let slug = m["id"].as_str()?;
                Some(Entry::new(slug, m["name"].as_str().unwrap_or(slug)).second(slug))
            }).collect();
            let view = cx.entity();
            picker::open(setting.map_or("Models", |s| s.title), entries, None, move |model, _, cx| {
                if let Some(setting) = setting {
                    view.update(cx, |this, cx| {
                        if this.now.targets.first().is_some_and(|target| target.environment == env) {
                            this.set(setting, json!({"instanceId":id,"model":model}), cx);
                        }
                    });
                }
            }, window, cx);
        });
    }).detach();
}

pub fn test_button(this: &Settings, selection: &Value, cx: &Context<Settings>) -> Option<AnyElement> {
    let env = this.now.targets.first()?.environment.clone();
    let remote = this.hub.read(cx).remote(&env)?;
    let id = selection["instanceId"].as_str()?.to_owned();
    let model = selection["model"].as_str()?.to_owned();
    if !remote.may("providers:manage") || remote.config("settings")[GENERATORS][&id]["enabled"] != true {
        return None;
    }
    Some(Button::new("test-generator").outline().sm().label("Test").accessibility_label(format!("Test {model}")).on_click(cx.listener(move |this, _, window, cx| {
        let work = this.hub.read(cx).call::<GeneratorModels>(&env, json!({"id":id, "model":model, "test":true}), cx);
        let model = model.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(_) => window.push_notification(component::notification::Notification::new().message(format!("{model} answered. It works.")).autohide(true), cx),
                Err(why) => this.tell(Notice::failed("Could not test model", why), cx),
            });
        }).detach();
    })).into_any_element())
}
