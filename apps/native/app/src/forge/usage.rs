//! Tokens used and limits left, over every connected server.
use super::{
    api::{Answer, ask},
    requests::connected,
    widgets::{amber, empty, failure, green, muted, plural, told, violet},
};
use crate::{
    live::Live,
    model::{Change, Model, now},
    settings::look::{self as web, Sizes as _, Switch},
    theme::{look, provider_icon},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Side, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        tooltip::Tooltip,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::forge::{
    list::time,
    usage::{self, Answer as Read, Merged, Model as ModelSum, percent, tokens},
};
use rs3_wire::{
    generated::{ServerProvider, UsageProviderKind as Provider, UsageSummary},
    methods::{ServerGetUsageSummary, ServerRefreshProviders, ServerUpdateSettings},
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

actions!(forge_usage, [Close, Refresh, ShowTokens, ShowLimits, Day, Week, Month, Quarter]);

pub fn init(cx: &mut App) {
    crate::keys::local("usage:Close", "escape", "Usage", Close, cx);
    crate::keys::local("usage:Refresh", "mod+r", "Usage", Refresh, cx);
    crate::keys::local("usage:ShowTokens", "t", "Usage", ShowTokens, cx);
    crate::keys::local("usage:ShowLimits", "l", "Usage", ShowLimits, cx);
    crate::keys::local("usage:Day", "mod+shift+1", "Usage", Day, cx);
    crate::keys::local("usage:Week", "mod+shift+2", "Usage", Week, cx);
    crate::keys::local("usage:Month", "mod+shift+3", "Usage", Month, cx);
    crate::keys::local("usage:Quarter", "mod+shift+4", "Usage", Quarter, cx);
}

/// How high the chart is.
const CHART: f32 = 224.;
/// The least width of the window where the header has room for its switches side by side.
const WIDE: f32 = 980.;
const PERIODS: [(i64, &str); 4] = [(1, "24h"), (7, "7d"), (30, "30d"), (90, "90d")];

pub struct Usage {
    live: Entity<Live>,
    model: Entity<Model>,
    limits: bool,
    days: i64,
    by_time: bool,
    answers: Vec<(SharedString, Answer<UsageSummary>)>,
    /// The days or hours the answers cover.
    periods: Vec<String>,
    merged: Merged,
    providers: Vec<(SharedString, Answer<Vec<ServerProvider>>)>,
    hidden: HashSet<SharedString>,
    hidden_providers: HashSet<String>,
    reading: usize,
    reads: Vec<Task<()>>,
    connected: Vec<SharedString>,
    /// Agents not to allow, of those that wait for an answer.
    declined: HashSet<(SharedString, String)>,
    is_answering: bool,
    focus: FocusHandle,
}

/// An agent whose usage may only be read once someone said so.
struct Question {
    environment: SharedString,
    instance: String,
    driver: String,
    label: String,
    /// What the server's settings hold for it.
    held: Value,
}

impl Question {
    fn key(&self) -> (SharedString, String) {
        (self.environment.clone(), self.instance.clone())
    }
}

fn name(provider: &Provider) -> String {
    match provider.as_str() {
        "opencode" => "OpenCode".into(),
        other => other[..1].to_uppercase() + &other[1..],
    }
}

impl Usage {
    pub fn new(live: Entity<Live>, model: Entity<Model>, _: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&model, |this, model, change, cx| if matches!(change, Change::Environments) && connected(model.read(cx)) != this.connected {
            this.refresh(cx);
        })
        .detach();
        let mut this = Self { live, model, limits: false, days: 7, by_time: false, answers: vec![], periods: vec![], merged: Merged::default(), providers: vec![], hidden: HashSet::new(), hidden_providers: HashSet::new(), reading: 0, reads: vec![], connected: vec![], declined: HashSet::new(), is_answering: false, focus: cx.focus_handle() };
        this.refresh(cx);
        this
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.connected = connected(self.model.read(cx));
        self.answers.retain(|(env, _)| self.connected.contains(env));
        self.providers.retain(|(env, _)| self.connected.contains(env));
        self.add_up(cx);
        self.reads.clear();
        self.reading = self.connected.len();
        for environment in self.connected.clone() {
            if self.limits {
                let answer = ask::<ServerRefreshProviders>(&self.live, &environment, json!({ "limitsOnly": true }), cx);
                self.reads.push(cx.spawn(async move |this, cx| {
                    let answer = answer.await.map(|answer| answer.providers.0);
                    let _ = this.update(cx, |this, cx| {
                        this.reading = this.reading.saturating_sub(1);
                        this.providers.retain(|(held, _)| *held != environment);
                        if let Ok(providers) = &answer
                            && let Some(remote) = this.live.read(cx).remote(&format!("{environment}/")) {
                            remote.configured(|facts| {
                                for provider in &mut facts.providers {
                                    if let Some(fresh) = providers.iter().find(|item| item.instance_id == provider.instance_id) {
                                        provider.usage_limits = fresh.usage_limits.clone();
                                    }
                                }
                            });
                        }
                        this.providers.push((environment, answer));
                        cx.notify();
                    });
                }));
                continue;
            }
            let (input, periods) = usage::window(self.days);
            let answer = ask::<ServerGetUsageSummary>(&self.live, &environment, input, cx);
            self.reads.push(cx.spawn(async move |this, cx| {
                let answer = answer.await;
                let _ = this.update(cx, |this, cx| {
                    this.reading = this.reading.saturating_sub(1);
                    this.periods = periods;
                    this.answers.retain(|(held, _)| *held != environment);
                    this.answers.push((environment, answer));
                    this.add_up(cx);
                });
            }));
        }
        cx.notify();
    }

    fn add_up(&mut self, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let shown = self.answers.iter().filter(|(environment, _)| !self.hidden.contains(environment));
        let read: Vec<Read> = shown
            .filter_map(|(environment, answer)| {
                let mut summary = answer.as_ref().ok()?.clone();
                summary.buckets.0.retain(|bucket| !self.hidden_providers.contains(bucket.provider.as_str()));
                summary.sources.0.retain(|source| !self.hidden_providers.contains(source.fingerprint.provider.as_str()));
                let label = model.environments.iter().find(|known| known.id == *environment).map(|known| model.name(known)).unwrap_or_default();
                Some(Read { environment: environment.to_string(), label: label.to_string(), summary })
            })
            .collect();
        self.merged = usage::merge(&read);
        cx.notify();
    }

    fn show(&mut self, limits: bool, cx: &mut Context<Self>) {
        if self.limits != limits {
            self.limits = limits;
            self.refresh(cx);
        }
    }

    fn set_days(&mut self, days: i64, cx: &mut Context<Self>) {
        if self.days != days && !self.limits {
            self.days = days;
            self.refresh(cx);
        }
    }

    fn color(&self, provider: &Provider, cx: &App) -> Hsla {
        let place = self.merged.providers.iter().position(|(held, _)| held == provider).unwrap_or(0);
        [look(cx).link, amber(cx), green(cx), violet(cx)][place % 4]
    }

    fn label(&self, environment: &str, cx: &App) -> SharedString {
        let model = self.model.read(cx);
        model.environments.iter().find(|known| known.id.as_ref() == environment).map(|known| model.name(known)).unwrap_or_default()
    }

    fn render_chart(&self, cx: &App) -> impl IntoElement {
        let hourly = self.days == 1;
        let held: &BTreeMap<String, Vec<(Provider, i64)>> = if hourly { &self.merged.hourly } else { &self.merged.daily };
        // An hour's bucket starts on the hour, and the window at any minute.
        let find = |period: &String| -> Vec<(Provider, i64)> {
            if !hourly {
                return held.get(period).cloned().unwrap_or_default();
            }
            let Some(start) = time(period) else { return vec![] };
            held.iter().filter(|(at, _)| time(at).is_some_and(|at| (start..start + 3_600_000).contains(&at))).flat_map(|(_, sums)| sums.clone()).collect()
        };
        let columns: Vec<(String, Vec<(Provider, i64)>)> = self.periods.iter().map(|period| (usage::period(period), find(period))).collect();
        let peak = columns.iter().map(|(_, sums)| sums.iter().map(|(_, sum)| sum).sum::<i64>()).max().unwrap_or(0).max(1);
        let (first, last) = (columns.first().map(|column| column.0.clone()).unwrap_or_default(), columns.last().map(|column| column.0.clone()).unwrap_or_default());
        let said = format!("{} processed tokens from {first} to {last}, at most {}", if hourly { "Hourly" } else { "Daily" }, tokens(peak));
        let bars = columns.into_iter().enumerate().map(|(index, (label, sums))| {
            let total: i64 = sums.iter().map(|(_, sum)| sum).sum();
            let tip: SharedString = format!("{label}: {}", tokens(total)).into();
            let parts: Vec<_> = sums.iter().map(|(provider, sum)| div().w_full().h(px(CHART * *sum as f32 / peak as f32)).bg(self.color(provider, cx))).collect();
            div().id(("bar", index)).flex_1().h_full().flex().flex_col().justify_end().hover(|bar| bar.bg(cx.theme().accent)).tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)).child(v_flex().w_full().rounded_t(px(2.)).overflow_hidden().children(parts))
        });
        v_flex()
            .w_full()
            .gap_1()
            .child(h_flex().id("chart").role(Role::Image).aria_label(said).w_full().h(px(CHART)).items_end().gap(px(2.)).border_b_1().border_color(cx.theme().border).children(bars.collect::<Vec<_>>()))
            .child(h_flex().justify_between().child(muted(first, cx).text_xs()).child(muted(last, cx).text_xs()))
    }

    fn questions(&self, cx: &App) -> Vec<Question> {
        let live = self.live.read(cx);
        let asked = self.answers.iter().filter(|(environment, _)| !self.hidden.contains(environment)).filter_map(|(environment, answer)| Some((environment, answer.as_ref().ok()?)));
        asked
            .flat_map(|(environment, summary)| summary.access_requests.iter().flat_map(|requests| requests.iter()).map(move |request| (environment, request)))
            .filter_map(|(environment, request)| {
                let held = live.remote(&format!("{environment}/"))?.setting("", "providerInstances")[&request.instance_id].clone();
                let label = held["displayName"].as_str().map_or_else(|| name(&request.provider), str::to_owned);
                held["usageAccess"].is_null().then(|| Question { environment: environment.clone(), instance: request.instance_id.clone(), driver: request.driver.clone(), label, held })
            })
            .collect()
    }

    fn answer(&mut self, allow: bool, window: &mut Window, cx: &mut Context<Self>) {
        let saves: Vec<_> = self
            .questions(cx)
            .into_iter()
            .map(|question| {
                let access = if allow && !self.declined.contains(&question.key()) { "allowed" } else { "denied" };
                let mut instance = if question.held.is_object() { question.held } else { json!({ "driver": question.driver }) };
                instance["usageAccess"] = access.into();
                let change = json!({ "patch": {}, "providerInstanceMutation": { "operation": "upsert", "instanceId": question.instance, "instance": instance } });
                ask::<ServerUpdateSettings>(&self.live, &question.environment, change, cx)
            })
            .collect();
        self.is_answering = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = None;
            for save in saves {
                failed = save.await.err().or(failed);
            }
            let _ = this.update_in(cx, |this, window, cx| {
                this.is_answering = false;
                match failed {
                    Some(error) => told("Could not save usage access", error, true, window, cx),
                    None => this.refresh(cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_questions(&self, questions: Vec<Question>, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let several = questions.iter().any(|question| question.environment != questions[0].environment);
        let none = questions.iter().all(|question| self.declined.contains(&question.key()));
        let rows = questions.into_iter().enumerate().map(|(index, question)| {
            let (key, on) = (question.key(), !self.declined.contains(&question.key()));
            let reads = if question.driver == "opencode" { "Usage database and Go key" } else { "Session history" };
            let reads = if several { format!("{reads} on {}", self.label(&question.environment, cx)) } else { reads.into() };
            let switch = Switch::new(("allow", index)).checked(on).disabled(self.is_answering).accessibility_label(question.label.clone()).on_click(cx.listener(move |this, on: &bool, _, cx| {
                if *on {
                    this.declined.remove(&key);
                } else {
                    this.declined.insert(key.clone());
                }
                cx.notify();
            }));
            let words = v_flex().flex_1().min_w_0().gap(px(2.)).child(div().text_sm().line_height(px(20.)).font_weight(FontWeight::MEDIUM).child(question.label)).child(muted(reads, cx).text_xs().line_height(px(16.)));
            web::divided(index, h_flex().gap_3().px(px(14.)).py_3().child(h_flex().size(px(20.)).justify_center().child(provider_icon(px(20.), cx))).child(words).child(switch), cx)
        });
        let rows: Vec<_> = rows.collect();
        v_flex()
            .id("usage-access")
            .role(Role::Group)
            .aria_label("Show agent usage?")
            .w_full()
            .max_w(px(384.))
            .mx_auto()
            .min_h(crate::titlebar::room(window).height.min(px(777.)) * 0.7)
            .justify_center()
            .gap_5()
            .child(v_flex().gap_1().child(div().text_xl().line_height(px(28.)).font_weight(FontWeight::SEMIBOLD).child("Show agent usage?")).child(muted("rs3 reads these from each agent, system-wide. Pick which agents to allow.", cx).line_height(px(20.))))
            .child(web::card(cx).children(rows))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(Button::new("deny").outline().sm().h(px(32.)).px(px(11.)).bg(web::fill(cx)).label("Don't allow").disabled(self.is_answering).on_click(cx.listener(|this, _, window, cx| this.answer(false, window, cx))))
                    .child(Button::new("allow").primary().sm().h(px(32.)).px(px(11.)).label("Allow").loading(self.is_answering).disabled(self.is_answering || none).on_click(cx.listener(|this, _, window, cx| this.answer(true, window, cx)))),
            )
            .into_any_element()
    }

    fn render_tokens(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let faint = cx.theme().muted_foreground;
        let sum = self.merged.tokens.clone();
        let total = sum.as_ref().map_or(0, usage::total);
        let hourly = self.days == 1;
        let has_room = crate::titlebar::room(window).width >= px(1024.);
        let is_wide = crate::titlebar::room(window).width >= px(768.);
        let breakdown = if self.by_time { self.render_periods(hourly, cx) } else { self.render_models(total, cx) };
        let breakdown = breakdown.unwrap_or_else(|| muted("No activity in this window.", cx).w_full().py_6().text_center().into_any_element());
        let shares = self.merged.providers.iter().map(|(provider, held)| {
            let share = if total == 0 { 0. } else { held.tokens as f64 / total as f64 };
            v_flex()
                .gap_1()
                .child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .text_sm()
                        .child(div().flex_none().size(px(8.)).rounded_full().bg(self.color(provider, cx)))
                        .when(provider.as_str() == "opencode", |row| row.child(provider_icon(px(16.), cx)))
                        .child(name(provider))
                        .child(div().flex_1().text_size(px(11.)).text_color(faint).child(plural(held.sessions as usize, "session")))
                        .child(div().font_weight(FontWeight::MEDIUM).child(tokens(held.tokens))),
                )
                .child(muted(format!("{} of tokens", percent(share)), cx).text_xs())
        });
        let shares: Vec<_> = shares.collect();
        let metric = |label: &'static str, value: i64| v_flex().w(relative(if is_wide { 0.25 } else { 0.5 })).gap(px(2.)).child(muted(label, cx).text_xs()).child(div().text_base().font_weight(FontWeight::MEDIUM).child(tokens(value)));
        let head = |text: &'static str| div().id(text).role(Role::Heading).aria_level(2).aria_label(text).text_sm().font_weight(FontWeight::MEDIUM).child(text);
        let types = sum.clone().map(|sum| {
            let thinking = sum.output_tokens.min(sum.reasoning_tokens);
            let parts = [("Cached input", sum.cached_input_tokens, look(cx).link), ("Uncached input", sum.uncached_input_tokens, violet(cx)), ("Cache writes", sum.cache_creation_tokens, amber(cx)), ("Output", sum.output_tokens - thinking, green(cx)), ("Thinking", thinking, green(cx).opacity(0.5))];
            let shown: Vec<_> = parts.into_iter().filter(|(_, count, _)| *count > 0).collect();
            let bar = shown.iter().map(|(_, count, tone)| div().h_full().min_w(px(4.)).flex_basis(px(0.)).flex_grow(*count as f32 / total.max(1) as f32 * 100.).rounded(px(2.)).bg(*tone)).collect::<Vec<_>>();
            let key = shown.iter().map(|(label, count, tone)| h_flex().gap(px(6.)).child(div().size(px(8.)).rounded(px(2.)).bg(*tone)).child(div().text_color(faint).child(*label)).child(tokens(*count))).collect::<Vec<_>>();
            v_flex()
                .gap(px(10.))
                .child(h_flex().id("types").role(Role::Image).aria_label(shown.iter().map(|(label, count, _)| format!("{label} {}", tokens(*count))).collect::<Vec<_>>().join(", ")).w_full().h(px(8.)).gap(px(2.)).rounded_full().overflow_hidden().children(bar))
                .child(h_flex().flex_wrap().gap_x_4().gap_y_1().text_xs().children(key))
        });
        let messages: Vec<SharedString> = self.answers.iter().filter(|(environment, _)| !self.hidden.contains(environment)).flat_map(|(environment, answer)| match answer {
            Err(error) => vec![format!("{}: {error}", self.label(environment, cx)).into()],
            Ok(summary) => summary.sources.iter().filter(|source| matches!(source.status.as_str(), "partial" | "failed")).filter_map(|source| source.message.clone()).map(Into::into).collect(),
        }).collect();
        let old = self.merged.behind.iter().map(|environment| format!("{} runs an older version that counts usage differently, so it is left out.", self.label(environment, cx))).chain(self.merged.ahead.iter().map(|environment| format!("{} runs a newer version. Update this app to count its usage.", self.label(environment, cx))));
        let notes: Vec<_> = messages.into_iter().map(|text| text.to_string()).chain(old).map(|text| muted(text, cx).text_xs()).collect();
        v_flex()
            .w_full()
            .gap_6()
            .children(notes)
            .child(
                div()
                    .w_full()
                    .flex()
                    .gap_6()
                    .when(!has_room, |row| row.flex_col())
                    .child(
                        v_flex()
                            .flex_none()
                            .when(has_room, |side| side.w(px(288.)))
                            .gap_5()
                            .child(v_flex().gap_1().child(div().text_size(px(36.)).line_height(px(40.)).font_weight(FontWeight::SEMIBOLD).child(tokens(total))).child(muted(plural(self.merged.sessions as usize, "session"), cx).text_xs()))
                            .children(shares),
                    )
                    .child(v_flex().flex_1().min_w_0().gap_3().child(head(if hourly { "Hourly processed tokens" } else { "Daily processed tokens" })).child(self.render_chart(cx))),
            )
            .child(v_flex().gap_2().child(head("Totals")).child(h_flex().w_full().flex_wrap().gap_y_4().py_1().child(metric("Processed tokens", total)).child(metric("Cached input", sum.as_ref().map_or(0, |sum| sum.cached_input_tokens))).child(metric("Uncached input", sum.as_ref().map_or(0, |sum| sum.uncached_input_tokens))).child(metric("Output", sum.as_ref().map_or(0, |sum| sum.output_tokens)))))
            .children(types.filter(|_| total > 0).map(|types| v_flex().when(has_room, |half| half.w(relative(0.5)).pr_6()).gap(px(10.)).child(head("Tokens by type")).child(types)))
            .child(
                v_flex()
                    .gap_3()
                    .child(h_flex().w_full().justify_between().gap_3().child(head("Breakdown")).child({
                        let page = cx.entity();
                        web::segments("breakdown", "Breakdown", &[("Model", !self.by_time), (if hourly { "Hour" } else { "Day" }, self.by_time)], move |index, _, cx| page.update(cx, |page, cx| {
                            page.by_time = index == 1;
                            cx.notify();
                        }), cx)
                    }))
                    .child(breakdown),
            )
            .into_any_element()
    }

    fn render_models(&self, total: i64, cx: &mut Context<Self>) -> Option<AnyElement> {
        let peak = self.merged.models.first().map(|model| usage::total(&model.tokens)).filter(|peak| *peak > 0)?;
        let border = cx.theme().border;
        let rows = self.merged.models.iter().enumerate().map(|(index, model)| {
            let count = usage::total(&model.tokens);
            let share = percent(count as f64 / total.max(1) as f64);
            let shown = model.clone();
            h_flex()
                .id(("model", index))
                .role(Role::Button)
                .aria_label(format!("{}, {} tokens, {share}", model.model, tokens(count)))
                .focusable()
                .tab_index(0)
                .w_full()
                .px_2()
                .py(px(10.))
                .gap_4()
                .border_b_1()
                .border_color(border.opacity(0.5))
                .cursor_pointer()
                .text_sm()
                .hover(|row| row.bg(cx.theme().muted.opacity(0.5)))
                .focus_visible(|row| row.bg(cx.theme().muted.opacity(0.5)))
                .on_click(cx.listener(move |this, _, window, cx| this.open_model(shown.clone(), window, cx)))
                .child(muted((index + 1).to_string(), cx).w(px(24.)))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(6.))
                        .child(h_flex().gap_2().min_w_0().when(model.provider.as_str() == "opencode", |line| line.child(provider_icon(px(14.), cx))).child(div().min_w_0().truncate().child(model.model.clone())))
                        .child(div().h(px(2.)).rounded_full().w(px((count as f32 / peak as f32 * 192.).max(2.))).bg(self.color(&model.provider, cx))),
                )
                .child(muted(share, cx).w(px(70.)).text_right())
                .child(div().w(px(80.)).text_right().child(tokens(count)))
        });
        let head = h_flex().w_full().px_2().py_2().gap_4().border_b_1().border_color(border).text_xs().text_color(cx.theme().muted_foreground).child(div().w(px(24.)).child("#")).child(div().flex_1().child("Model")).child(div().w(px(70.)).text_right().child("Share")).child(div().w(px(80.)).text_right().child("Tokens"));
        Some(v_flex().w_full().child(head).children(rows.collect::<Vec<_>>()).into_any_element())
    }

    fn render_periods(&self, hourly: bool, cx: &App) -> Option<AnyElement> {
        let held = if hourly { &self.merged.hourly } else { &self.merged.daily };
        if held.is_empty() {
            return None;
        }
        let providers: Vec<&Provider> = self.merged.providers.iter().map(|(provider, _)| provider).collect();
        let cell = |text: String| div().w(px(100.)).text_right().child(text);
        let head = h_flex().w_full().px_2().py_2().border_b_1().border_color(cx.theme().border).text_xs().text_color(cx.theme().muted_foreground).child(div().flex_1().child(if hourly { "Hour" } else { "Day" })).children(providers.iter().map(|provider| cell(name(provider)))).child(cell("Total".into()));
        let rows = held.iter().rev().map(|(start, sums)| {
            let of = |provider: &Provider| sums.iter().find(|(held, _)| held == provider).map_or(0, |(_, sum)| *sum);
            let total = sums.iter().map(|(_, sum)| sum).sum();
            h_flex().w_full().px_2().py_2().border_b_1().border_color(cx.theme().border.opacity(0.5)).text_sm().child(div().flex_1().child(usage::period(start))).children(providers.iter().map(|provider| cell(tokens(of(provider))).text_color(cx.theme().muted_foreground))).child(cell(tokens(total)))
        });
        Some(v_flex().w_full().child(head).children(rows.collect::<Vec<_>>()).into_any_element())
    }

    fn open_model(&self, model: ModelSum, window: &mut Window, cx: &mut Context<Self>) {
        window.open_dialog(cx, move |dialog, _, cx| {
            let sum = &model.tokens;
            let input = sum.cached_input_tokens + sum.uncached_input_tokens + sum.cache_creation_tokens;
            let hit = if input == 0 { "0.0%".into() } else { percent(sum.cached_input_tokens as f64 / input as f64) };
            let row = |label: &'static str, value: String| h_flex().w_full().justify_between().text_sm().child(muted(label, cx)).child(div().font_weight(FontWeight::MEDIUM).child(value));
            dialog.title(model.model.clone()).w(px(420.)).child(
                v_flex()
                    .gap_2()
                    .child(row("Tokens", tokens(usage::total(sum))))
                    .child(row("Cache hit", hit))
                    .child(row("Cached input", tokens(sum.cached_input_tokens)))
                    .child(row("Uncached input", tokens(sum.uncached_input_tokens)))
                    .child(row("Cache writes", tokens(sum.cache_creation_tokens)))
                    .child(row("Output", tokens(sum.output_tokens)))
                    .child(row("Provider", name(&model.provider))),
            )
        });
    }

    fn render_limits(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut cards: Vec<AnyElement> = vec![];
        for (environment, answer) in self.providers.iter().filter(|(environment, _)| !self.hidden.contains(environment)) {
            let label = self.label(environment, cx);
            let providers = match answer {
                Ok(providers) => providers,
                Err(error) => {
                    cards.push(failure("limits-failed", format!("{label}: {error}").into(), cx, cx.listener(|this, _, _, cx| this.refresh(cx))).into_any_element());
                    continue;
                }
            };
            for provider in providers {
                let Some(limits) = provider.usage_limits.as_ref().filter(|limits| !limits.windows.is_empty()) else { continue };
                let rows = limits.windows.iter().map(|window| {
                    let (left, unit) = limit(window.used_percent.0, cx);
                    let resets = window.resets_at.as_deref().and_then(time).map(|at| (at - now()).max(0) / 60_000).map(|minutes| match minutes {
                        0..60 => format!("resets in {minutes}m"),
                        60..1440 => format!("resets in {}h", minutes / 60),
                        _ => format!("resets in {}d", minutes / 1440),
                    });
                    let resets = resets.unwrap_or_default();
                    h_flex()
                        .id(ElementId::Name(window.id.clone().into()))
                        .role(Role::ListItem)
                        .aria_label(format!("{}: {left}% {unit}, {resets}", window.label))
                        .w_full()
                        .gap_4()
                        .text_sm()
                        .child(div().w(px(170.)).child(window.label.clone()))
                        .child(div().flex_1().h(px(6.)).rounded_full().bg(cx.theme().secondary).child(div().h_full().rounded_full().w(relative(left as f32 / 100.)).bg(if left < 15. { cx.theme().danger } else { look(cx).link })))
                        .child(div().w(px(70.)).text_right().child(format!("{left}% {unit}")))
                        .child(muted(resets, cx).w(px(110.)).text_xs())
                });
                let title = provider.display_name.clone().unwrap_or_else(|| provider.driver.to_string());
                cards.push(v_flex().w_full().gap_2().child(h_flex().gap_2().child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(title)).child(muted(label.clone(), cx).text_xs())).children(rows.collect::<Vec<_>>()).into_any_element());
            }
        }
        if !cards.is_empty() {
            return v_flex().w_full().gap_6().children(cards).into_any_element();
        }
        if self.reading > 0 { empty("Loading limits…", "", cx) } else { empty("No limits to show", "Providers that report limits appear here.", cx) }.into_any_element()
    }
}

impl EventEmitter<DismissEvent> for Usage {}

impl Focusable for Usage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// A menu to tick what to count, under a name that says what is ticked.
fn picks(id: &'static str, many: &'static str, choices: Vec<(String, SharedString, bool)>, page: Entity<Usage>, set: fn(&mut Usage, &str, bool), cx: &App) -> impl IntoElement + use<> {
    let shown: Vec<&SharedString> = choices.iter().filter(|(_, _, on)| *on).map(|(_, name, _)| name).collect();
    let label: SharedString = match shown[..] {
        _ if shown.len() == choices.len() => format!("All {many}").into(),
        [] => format!("No {many}").into(),
        [one] => one.clone(),
        _ => format!("{} {many}", shown.len()).into(),
    };
    let all = shown.len() == choices.len();
    web::pick(id, label, cx).ghost().px_1().dropdown_menu_with_anchor(Anchor::TopLeft, move |menu: PopupMenu, _, _| {
        let (every, ids) = (page.clone(), choices.iter().map(|(id, ..)| id.clone()).collect::<Vec<_>>());
        let first = PopupMenuItem::new(format!("All {many}")).checked(all).on_click(move |_, _, cx| every.update(cx, |page, cx| {
            ids.iter().for_each(|id| set(page, id, true));
            page.add_up(cx);
        }));
        choices.iter().fold(menu.check_side(Side::Right).item(first).separator(), |menu, (id, label, on)| {
            let (page, id, on) = (page.clone(), id.clone(), *on);
            menu.item(PopupMenuItem::new(label.clone()).checked(on).on_click(move |_, _, cx| page.update(cx, |page, cx| {
                set(page, &id, !on);
                page.add_up(cx);
            })))
        })
    })
}

impl Render for Usage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = cx.entity();
        let environments: Vec<_> = self.connected.iter().map(|environment| (environment.to_string(), self.label(environment, cx), !self.hidden.contains(environment))).collect();
        let mut providers: Vec<Provider> = self.answers.iter().filter_map(|(_, answer)| answer.as_ref().ok()).flat_map(|summary| summary.sources.iter()).map(|source| source.fingerprint.provider.clone()).chain([Provider::Opencode]).collect();
        providers.sort_by_key(name);
        providers.dedup();
        let providers = providers.iter().map(|provider| (provider.as_str().to_owned(), name(provider).into(), !self.hidden_providers.contains(provider.as_str()))).collect();
        let environments = picks("environments", "environments", environments, page.clone(), |page, id, on| if on { page.hidden.remove(id); } else { page.hidden.insert(id.to_owned().into()); }, cx);
        let providers = picks("providers", "providers", providers, page.clone(), |page, id, on| if on { page.hidden_providers.remove(id); } else { page.hidden_providers.insert(id.into()); }, cx);
        let views = [("Tokens", !self.limits), ("Limits", self.limits)];
        let periods = PERIODS.map(|(days, label)| (label, days == self.days));
        let (shown, dated) = (page.clone(), page);
        let show = move |index: usize, cx: &mut App| shown.update(cx, |page, cx| page.show(index == 1, cx));
        let date = move |index: usize, cx: &mut App| dated.update(cx, |page, cx| page.set_days(PERIODS[index].0, cx));
        let switches: Vec<AnyElement> = if crate::titlebar::room(window).width >= px(WIDE) {
            let dates = (!self.limits).then(|| web::segments("period", "Period", &periods, move |index, _, cx| date(index, cx), cx));
            dates.into_iter().chain([web::segments("view", "Usage view", &views, move |index, _, cx| show(index, cx), cx)]).collect()
        } else {
            let dates = (!self.limits).then(|| web::menu("period", "Period", &periods, date, cx));
            dates.into_iter().chain([web::menu("view", "Usage view", &views, show, cx)]).collect()
        };
        let failed = self.answers.iter().find_map(|(_, answer)| answer.as_ref().err()).filter(|_| self.answers.iter().all(|(_, answer)| answer.is_err()));
        let questions = self.questions(cx);
        let body = if !questions.is_empty() {
            self.render_questions(questions, window, cx)
        } else if self.connected.is_empty() {
            empty(if self.limits { "Connect an environment to see limits." } else { "Connect an environment to see usage." }, "", cx).into_any_element()
        } else if self.limits {
            self.render_limits(cx)
        } else if let Some(error) = failed.cloned() {
            failure("usage-failed", error, cx, cx.listener(|this, _, _, cx| this.refresh(cx))).into_any_element()
        } else if self.answers.is_empty() {
            empty("Loading usage…", "", cx).into_any_element()
        } else {
            self.render_tokens(window, cx)
        };
        v_flex()
            .size_full()
            .key_context("Usage")
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &Close, _, cx| cx.emit(DismissEvent)))
            .on_action(cx.listener(|this, _: &Refresh, _, cx| this.refresh(cx)))
            .on_action(cx.listener(|this, _: &ShowTokens, _, cx| this.show(false, cx)))
            .on_action(cx.listener(|this, _: &ShowLimits, _, cx| this.show(true, cx)))
            .on_action(cx.listener(|this, _: &Day, _, cx| this.set_days(1, cx)))
            .on_action(cx.listener(|this, _: &Week, _, cx| this.set_days(7, cx)))
            .on_action(cx.listener(|this, _: &Month, _, cx| this.set_days(30, cx)))
            .on_action(cx.listener(|this, _: &Quarter, _, cx| this.set_days(90, cx)))
            .child(
                h_flex()
                    .flex_none()
                    .pl_5()
                    .pr_2()
                    .h(px(48.))
                    .gap_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(h_flex().flex_1().min_w_0().gap_2().child(web::crumb("Usage", false, cx).flex_none()).child(web::slash(cx)).child(environments).child(web::slash(cx)).child(providers))
                    .children(switches)
                    .child(web::icon_button("refresh", IconName::RefreshCw, if self.limits { "Refresh limits" } else { "Refresh usage" }).disabled(self.reading > 0).on_click(cx.listener(|this, _, _, cx| this.refresh(cx))))
                    .child(web::icon_button("close-usage", IconName::X, "Close (Esc)").accessibility_label("Close").on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent)))),
            )
            .child(div().id("usage-body").flex_1().min_h_0().overflow_y_scroll().child(div().w_full().max_w(px(1024.)).mx_auto().px_6().pt_6().pb(px(48.)).child(body)))
    }
}

pub fn limit(used: f64, cx: &App) -> (f64, &'static str) {
    let used = used.clamp(0., 100.).round();
    if crate::preferences::get(cx).client.get("usageLimitsShowUsed").is_some_and(|v| v == true) {
        (used, "used")
    } else {
        (100. - used, "left")
    }
}
