//! Follows the theme environment of this app's own server: its published themes and defaults.
use super::*;
use crate::settings::themes::{self, Pick};
use rs3_core::store::{Theme as Preference, Via};
use serde_json::{Map, Value, json};

fn is_theme_environment(via: Option<&Via>) -> bool {
    crate::desktop::is_local(via)
}

fn generation_to_apply(theme: &str, set_at: &str, applied: Option<String>) -> Option<String> {
    if theme.is_empty() && set_at.is_empty() {
        return None;
    }
    let generation = if set_at.is_empty() { theme.to_owned() } else { format!("{theme}@{set_at}") };
    (applied.as_deref() != Some(&generation)).then_some(generation)
}

fn applied(client: &Map<String, Value>, key: &str, environment: &str) -> Option<String> {
    client.get(key)?.get(environment)?.as_str().map(str::to_owned)
}

fn mark_applied(client: &mut Map<String, Value>, key: &str, environment: &str, generation: &str) {
    let mut all = client.get(key).and_then(Value::as_object).cloned().unwrap_or_default();
    all.insert(environment.to_owned(), json!(generation));
    client.insert(key.to_owned(), Value::Object(all));
}

fn clear_theme(client: &mut Map<String, Value>) {
    client.remove("nativeThemeLight");
    client.remove("nativeThemeDark");
}

fn assign_theme(client: &mut Map<String, Value>, pick: &Pick, light: bool, dark: bool) {
    if light && dark {
        let encoded = json!(themes::encode(pick));
        client.insert("nativeThemeLight".into(), encoded.clone());
        client.insert("nativeThemeDark".into(), encoded);
    } else if light {
        client.insert("nativeThemeLight".into(), json!(themes::encode(pick)));
    } else if dark {
        client.insert("nativeThemeDark".into(), json!(themes::encode(pick)));
    }
}

impl Live {
    /// Takes up what the local server now publishes, and adopts a newly set theme or appearance once.
    pub(super) fn refresh_themes(&mut self, cx: &mut Context<Self>) {
        let Some((environment, published, settings)) = self.local_theme_environment() else { return };
        if let Some(themes) = published {
            themes::set_server(themes, cx);
        }
        let before = crate::preferences::get(cx).clone();
        let mut next = before.clone();
        let default_theme = settings["defaultTheme"].as_str().unwrap_or_default();
        let theme_set_at = settings["defaultThemeSetAt"].as_str().unwrap_or_default();
        let default_appearance = settings["defaultAppearance"].as_str().unwrap_or_default();
        let appearance_set_at = settings["defaultAppearanceSetAt"].as_str().unwrap_or_default();
        if let Some(generation) = generation_to_apply(default_appearance, appearance_set_at, applied(&next.client, "nativeDefaultAppearanceApplied", &environment))
            && let Some(mode) = match default_appearance {
                "system" => Some(Preference::System),
                "light" => Some(Preference::Light),
                "dark" => Some(Preference::Dark),
                _ => None,
            }
        {
            next.theme = mode;
            mark_applied(&mut next.client, "nativeDefaultAppearanceApplied", &environment, &generation);
        }
        if let Some(generation) = generation_to_apply(default_theme, theme_set_at, applied(&next.client, "nativeDefaultThemeApplied", &environment)) {
            if default_theme.is_empty() {
                clear_theme(&mut next.client);
                mark_applied(&mut next.client, "nativeDefaultThemeApplied", &environment, &generation);
            } else if let Some(pick) = themes::resolve_default(default_theme, &next.client, cx) {
                let (light, dark) = (themes::has_half(&pick, false, &next.client, cx), themes::has_half(&pick, true, &next.client, cx));
                if light || dark {
                    assign_theme(&mut next.client, &pick, light, dark);
                    if (light ^ dark) && (default_appearance.is_empty() || appearance_set_at < theme_set_at) {
                        next.theme = if dark { Preference::Dark } else { Preference::Light };
                    }
                    mark_applied(&mut next.client, "nativeDefaultThemeApplied", &environment, &generation);
                }
            }
        }
        if before.theme != next.theme || before.client != next.client {
            themes::save_defaults(self, cx, next);
        }
    }

    fn local_theme_environment(&self) -> Option<(String, Option<Vec<Value>>, Value)> {
        let joined = self
            .joined
            .iter()
            .filter(|joined| is_theme_environment(joined.via.as_ref()))
            .min_by_key(|joined| usize::from(joined.via != Some(Via::Local)))?;
        let facts = joined.remote.facts.lock().unwrap();
        let published = facts.themes.as_array().cloned();
        Some((joined.remote.id.clone(), published, facts.settings.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rs3_core::store::SshTarget;

    #[test]
    fn only_the_apps_own_server_publishes_themes() {
        assert!(is_theme_environment(Some(&Via::Local)));
        assert!(is_theme_environment(Some(&Via::Wsl { distro: None })));
        assert!(!is_theme_environment(Some(&Via::Ssh(SshTarget::default()))));
        assert!(!is_theme_environment(None));
    }

    #[test]
    fn a_theme_set_applies_once() {
        assert_eq!(generation_to_apply("", "", None), None);
        assert_eq!(generation_to_apply("nightfall", "t1", None).as_deref(), Some("nightfall@t1"));
        assert_eq!(generation_to_apply("nightfall", "t1", Some("nightfall@t1".into())), None);
        assert_eq!(generation_to_apply("nightfall", "t2", Some("nightfall@t1".into())).as_deref(), Some("nightfall@t2"));
    }
}
