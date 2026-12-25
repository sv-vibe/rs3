//! The dialog that puts a folder's repository on a forge.
use super::{call, folder::Folder, open_form};
use crate::live::Remote;
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        radio::{Radio, RadioGroup},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_wire::{
    generated::{SourceControlProviderDiscoveryItem as Found, SourceControlPublishRepositoryResult as Published, SourceControlPublishRepositoryResultStatus as Outcome},
    methods::{ServerDiscoverSourceControl, SourceControlPublishRepository},
};
use serde_json::{Value, json};
use std::sync::Arc;

/// A forge the server can reach, or why it cannot.
#[derive(Clone, Debug, PartialEq)]
pub struct Forge {
    pub kind: String,
    pub label: SharedString,
    pub account: Option<String>,
    pub host: Option<String>,
    pub refusal: Option<SharedString>,
}

/// The value of an optional field the server writes as `{"_tag": "Some", "value": …}`.
fn optional(value: &impl serde::Serialize) -> Option<String> {
    json!(value)["value"].as_str().map(str::to_owned)
}

/// `buildAddProjectRemoteSourceReadiness` over the forges the user's settings offer.
pub async fn forges(remote: Arc<Remote>) -> Result<Vec<Forge>, String> {
    let offered = remote.facts.lock().unwrap().settings["offeredSourceControlProviders"].clone();
    let found = call::<ServerDiscoverSourceControl>(&remote, json!({})).await?;
    let is_offered = |forge: &&Found| offered[&forge.kind].as_bool().unwrap_or(forge.kind == "gitlab");
    let read = |forge: &Found| {
        let refusal = match (forge.status.as_str(), forge.auth.status.as_str()) {
            ("available", "unauthenticated") => Some(optional(&forge.auth.detail).unwrap_or_else(|| format!("{} is not authenticated. Open Source Control settings for setup guidance.", forge.label))),
            ("available", _) => None,
            _ => Some(forge.install_hint.clone()),
        };
        Forge { kind: forge.kind.clone(), label: forge.label.clone().into(), account: optional(&forge.auth.account), host: optional(&forge.auth.host), refusal: refusal.map(Into::into) }
    };
    let mut forges: Vec<Forge> = found.source_control_providers.iter().filter(is_offered).map(read).collect();
    forges.sort_by_key(|forge| (forge.refusal.is_some(), forge.label.clone()));
    Ok(forges)
}

struct Publish {
    folder: Entity<Folder>,
    forges: Option<Result<Vec<Forge>, String>>,
    chosen: usize,
    path: Entity<InputState>,
    remote_name: Entity<InputState>,
    is_public: bool,
    is_https: bool,
    shows_more: bool,
    step: Step,
    error: Option<String>,
}

enum Step {
    Provider,
    Repository,
    Publishing,
    Done(Box<Published>),
}

pub fn open<V>(folder: Entity<Folder>, window: &mut Window, cx: &mut Context<V>) {
    let form = cx.new(|cx| {
        let remote = folder.read(cx).remote.clone();
        cx.spawn_in(window, async move |this: WeakEntity<Publish>, cx| {
            let found = forges(remote).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.forges = Some(found);
                this.choose(0, window, cx);
            });
        })
        .detach();
        Publish {
            folder,
            forges: None,
            chosen: 0,
            path: cx.new(|cx| InputState::new(window, cx).placeholder("group/project")),
            remote_name: cx.new(|cx| InputState::new(window, cx).default_value("origin")),
            is_public: false,
            is_https: false,
            shows_more: false,
            step: Step::Provider,
            error: None,
        }
    });
    let start = form.read(cx).path.focus_handle(cx);
    open_form("Publish repository", 480., form, Some(start), Publish::go_on, window, cx);
}

impl Publish {
    fn forge(&self) -> Option<&Forge> {
        self.forges.as_ref()?.as_ref().ok()?.get(self.chosen)
    }

    fn choose(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.chosen = index;
        let start = self.forge().and_then(|forge| forge.account.clone()).map(|account| format!("{account}/")).unwrap_or_default();
        self.path.update(cx, |path, cx| path.set_value(start, window, cx));
        cx.notify();
    }

    fn go_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.step {
            Step::Provider if self.forge().is_some_and(|forge| forge.refusal.is_none()) => {
                self.step = Step::Repository;
                self.path.focus_handle(cx).focus(window, cx);
                cx.notify();
            }
            Step::Repository => self.publish(cx),
            Step::Provider | Step::Publishing => {}
            Step::Done(_) => window.close_dialog(cx),
        }
    }

    /// The path names an owner and a repository.
    fn is_complete(&self, cx: &App) -> bool {
        let path = self.path.read(cx).value();
        path.trim().split_once('/').is_some_and(|(owner, name)| !owner.trim().is_empty() && !name.trim().is_empty())
    }

    fn publish(&mut self, cx: &mut Context<Self>) {
        let Some(forge) = self.forge().cloned().filter(|_| self.is_complete(cx)) else { return };
        let (remote, cwd) = (self.folder.read(cx).remote.clone(), self.folder.read(cx).cwd.clone());
        let name = self.remote_name.read(cx).value().trim().to_owned();
        let mut input = json!({
            "cwd": cwd, "provider": forge.kind, "repository": self.path.read(cx).value().trim(), "visibility": if self.is_public { "public" } else { "private" },
            "remoteName": if name.is_empty() { "origin" } else { &name }, "protocol": if self.is_https { "https" } else { "ssh" },
        });
        if let Some(host) = forge.host {
            input["expectedHost"] = Value::from(host);
        }
        (self.step, self.error) = (Step::Publishing, None);
        cx.notify();
        // Goes on without the dialog: the repository may exist by the time it closes.
        let folder = self.folder.clone();
        cx.spawn(async move |this, cx| {
            let result = call::<SourceControlPublishRepository>(&remote, input).await;
            folder.update(cx, |folder, cx| folder.refresh(cx));
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(published) => this.step = Step::Done(Box::new(published)),
                    Err(error) => (this.step, this.error) = (Step::Repository, Some(error)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_providers(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let forges = match &self.forges {
            None => return div().text_color(colors.muted_foreground).child("Loading providers...").into_any_element(),
            Some(Err(error)) => return div().text_color(colors.danger).child(error.clone()).into_any_element(),
            Some(Ok(forges)) if forges.is_empty() => return div().text_color(colors.muted_foreground).child("Open Settings -> Source control & issues to configure this provider.").into_any_element(),
            Some(Ok(forges)) => forges.clone(),
        };
        let rows: Vec<_> = forges
            .iter()
            .enumerate()
            .map(|(index, forge)| {
                let setup = forge.refusal.clone();
                v_flex()
                    .p_3()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(if index == self.chosen { colors.primary } else { colors.border })
                    .child(Radio::new(("forge", index)).label(forge.label.clone()).checked(index == self.chosen).disabled(setup.is_some()).on_change(cx.listener(move |this, _: &bool, window, cx| this.choose(index, window, cx))))
                    .children(setup.map(|reason| v_flex().pl_6().text_xs().text_color(colors.muted_foreground).child(div().text_color(super::warning(cx)).child("Setup Required")).child(reason)))
            })
            .collect();
        v_flex().gap_2().child(div().font_weight(FontWeight::MEDIUM).child("Provider")).children(rows).into_any_element()
    }

    fn render_repository(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let label = |text: &'static str| div().font_weight(FontWeight::MEDIUM).child(text);
        let busy = matches!(self.step, Step::Publishing);
        let host = self.forge().and_then(|forge| forge.host.clone());
        v_flex()
            .gap_3()
            .child(v_flex().gap_1().child(label("Repository")).child(Input::new(&self.path).aria_label("Repository").disabled(busy).when_some(host, |input, host| input.prefix(div().text_xs().text_color(colors.muted_foreground).child(format!("{host}/"))))))
            .child(v_flex().gap_1().child(label("Visibility")).child(
                RadioGroup::vertical("visibility").disabled(busy).selected_index(Some(self.is_public as usize)).child("Private: only invited people").child("Public: anyone on the web").on_change(cx.listener(|this, index: &usize, _, cx| {
                    this.is_public = *index == 1;
                    cx.notify();
                })),
            ))
            .child(Button::new("advanced").ghost().small().self_start().icon(if self.shows_more { IconName::ChevronDown } else { IconName::ChevronRight }).label("Advanced").aria_expanded(self.shows_more).on_click(cx.listener(|this, _, _, cx| {
                this.shows_more = !this.shows_more;
                cx.notify();
            })))
            .when(self.shows_more, |lines| {
                lines.child(v_flex().gap_1().child(label("Remote")).child(Input::new(&self.remote_name).aria_label("Remote").disabled(busy))).child(v_flex().gap_1().child(label("Protocol")).child(
                    RadioGroup::horizontal("protocol").disabled(busy).selected_index(Some(self.is_https as usize)).child("SSH").child("HTTPS").on_change(cx.listener(|this, index: &usize, _, cx| {
                        this.is_https = *index == 1;
                        cx.notify();
                    })),
                ))
            })
            .when(busy, |lines| lines.child(div().id("publishing").role(Role::Status).text_color(colors.muted_foreground).child(format!("Publishing repository to {}...", self.forge().map(|forge| forge.label.clone()).unwrap_or_default()))))
            .children(self.error.clone().map(|error| v_flex().id("publish-error").role(Role::Alert).aria_label(error.clone()).text_xs().text_color(colors.danger).child(div().font_weight(FontWeight::MEDIUM).child("Publish failed")).child(error)))
            .into_any_element()
    }

    fn render_done(&self, published: &Published, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let label = self.forge().map(|forge| forge.label.clone()).unwrap_or_default();
        let (title, text) = if published.status == Outcome::Pushed {
            ("Repository published", format!("{} is now live on {label}.", published.branch))
        } else {
            ("Repository created", format!("Remote \"{}\" is set up. Make a commit and push it to share your code.", published.remote_name))
        };
        let url = published.repository.url.clone();
        v_flex()
            .gap_3()
            .items_center()
            .child(Icon::new(IconName::CircleCheck).size_6().text_color(colors.success))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(div().text_xs().text_color(colors.muted_foreground).child(text))
            .child(div().font_family(cx.theme().mono_font_family.clone()).text_xs().child(published.repository.name_with_owner.clone()))
            .child(Button::new("open-forge").outline().small().label(format!("Open on {label}")).on_click(move |_, _, cx| crate::links::open(&url, cx)))
            .into_any_element()
    }
}

impl Render for Publish {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let close = |label: &'static str| Button::new("close").outline().label(label).on_click(|_, window, cx| window.close_dialog(cx));
        let (body, buttons) = match &self.step {
            Step::Provider => {
                let is_ready = self.forge().is_some_and(|forge| forge.refusal.is_none());
                let next = Button::new("next").primary().label("Next").disabled(!is_ready).on_click(cx.listener(|this, _, window, cx| this.go_on(window, cx)));
                (self.render_providers(cx), vec![close("Cancel"), next])
            }
            Step::Repository | Step::Publishing => {
                let busy = matches!(self.step, Step::Publishing);
                let back = Button::new("back").outline().label("Back").disabled(busy).on_click(cx.listener(|this, _, _, cx| {
                    this.step = Step::Provider;
                    cx.notify();
                }));
                let publish = Button::new("publish").primary().label(if busy { "Publishing..." } else { "Publish" }).disabled(busy || !self.is_complete(cx)).on_click(cx.listener(|this, _, _, cx| this.publish(cx)));
                (self.render_repository(cx), vec![back, publish])
            }
            Step::Done(published) => (self.render_done(published, cx), vec![close("Done")]),
        };
        v_flex().gap_4().text_sm().child(div().text_color(colors.muted_foreground).child("Pick where to host it, then point us at a repo to push to.")).child(body).child(h_flex().justify_end().gap_2().children(buttons))
    }
}
