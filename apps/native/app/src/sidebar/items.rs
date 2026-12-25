use super::{icon, row::{Shape, ThreadRow}};
use crate::theme::look;
use gpui_kit::{assets::IconName, component::{Icon, h_flex}, *};
use rs3_core::state::list::card::{Card, id};
use serde_json::Value;
use std::rc::Rc;

#[derive(Debug, PartialEq, Eq)]
pub struct Items {
    pub card: Card,
    pub branch: bool,
    pub folder: [Vec<&'static str>; 2],
}

impl Items {
    pub fn read(cx: &App) -> Rc<Self> {
        let card = Card::read(crate::preferences::get(cx).client.get("sidebarRowLayout").unwrap_or(&Value::Null));
        let branch = card.lines[..3].iter().flatten().any(|token| token.starts_with("branch:"));
        Rc::new(Self { folder: card.folder(), card, branch })
    }
}

impl ThreadRow {
    pub fn item(&self, token: &str, cx: &App) -> Option<AnyElement> {
        let mark = |icon| Icon::new(icon).size(px(14.)).flex_none();
        let badge = |icon, text: SharedString| h_flex().flex_none().gap_1().child(mark(icon)).child(text).into_any_element();
        let name = |text: SharedString| div().min_w_0().truncate().child(text);
        let place = |icon, text| {
            let line = h_flex().min_w_0().gap_1().child(mark(icon));
            if token.ends_with(":compact") { line.into_any_element() } else { line.child(name(text)).into_any_element() }
        };
        Some(match id(token) {
            "projectIcon" => icon::render(self.mark.as_ref()?, px(16.), cx),
            "projectName" => name(self.project.clone()).into_any_element(),
            "spacer" => div().flex_1().min_w_0().into_any_element(),
            "environment" => place(IconName::Laptop, self.environment.clone()),
            "branch" => place(IconName::GitBranch, self.branch.clone()?),
            "agents" => crate::theme::provider_icon(px(14.), cx).opacity(0.6).into_any_element(),
            "subagents" if self.subagents > 0 => badge(IconName::Bot, self.subagents.to_string().into()),
            "issues" if self.issues > 0 => badge(IconName::CircleDot, self.issues.to_string().into()),
            "terminals" if self.terminals > 0 => badge(IconName::Terminal, self.terminals.to_string().into()),
            "pullRequest" => badge(IconName::GitPullRequest, self.pull_request.clone()?),
            _ => return None,
        })
    }

    pub fn card_lines(&self, title: AnyElement, mut state: Option<AnyElement>, pen: Option<Icon>, pin: Option<component::button::Button>, cx: &App) -> Vec<AnyElement> {
        let (mut title, mut pen, mut pin) = (Some(title), pen, pin);
        let hidden = self.items.card.lines[3].contains(&"time");
        let mut lines = vec![];
        for (index, line) in self.items.card.lines[..3].iter().enumerate() {
            let mut row = h_flex().w_full().gap(px(6.)).text_xs().text_color(look(cx).sidebar_muted);
            if index == 0 { row = row.children(pen.take()).children(pin.take()); }
            for token in line {
                row = row.children(match id(token) {
                    "title" => title.take(),
                    "time" => state.take(),
                    _ => self.item(token, cx),
                });
            }
            if index == 0 && hidden { row = row.child(div().flex_1()).children(state.take()); }
            lines.push(row.h(px(20.)).mt(px(if index == 0 { 0. } else { 2. })).into_any_element());
        }
        lines
    }

    pub fn folder_items(&self, line: usize, cx: &App) -> Vec<AnyElement> {
        if self.shape == Shape::FolderCard || self.shape == Shape::Grouped {
            self.items.folder[line].iter().filter_map(|token| self.item(token, cx)).collect()
        } else { vec![] }
    }
}
