use crate::settings::{Settings, table::Setting};
use gpui_kit::{component::{ActiveTheme as _, Sizable as _, button::{Button, ButtonVariants as _}, h_flex, v_flex, menu::{DropdownMenu as _, PopupMenuItem}}, *};
use rs3_core::state::list::card::{Card, id};

const LABELS: [&str; 4] = ["Top", "Middle", "Bottom", "Hidden"];

pub fn customize(this: &mut Settings, _: &Setting, _: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let expanded = this.open.contains("sidebarRowLayout");
    Button::new("card-layout").outline().small().label(if expanded { "Done" } else { "Customize" }).accessibility_label("Customize sidebar thread rows").aria_expanded(expanded)
        .on_click(cx.listener(|this, _, window, cx| {
            this.fold("sidebarRowLayout", cx);
            if this.open.contains("sidebarRowLayout") {
                this.sought = Some("sidebarRowLayout".into());
                cx.on_next_frame(window, |this, _, cx| this.seek(cx));
            }
        })).into_any_element()
}

fn label(item: &str) -> &'static str {
    match id(item) {
        "title" => "Thread title",
        "projectIcon" => "Project icon",
        "projectName" => "Project name",
        "branch" => "Branch and worktree",
        "environment" => "Environment",
        "terminals" => "Running terminals",
        "subagents" => "Running subagents",
        "pullRequest" => "Merge request",
        "issues" => "Linked issues",
        "agents" => "Provider",
        "time" => "Time and status",
        _ => "Spacer",
    }
}

pub fn editor(this: &Settings, cx: &mut Context<Settings>) -> AnyElement {
    let card = Card::read(&this.hub.read(cx).client("sidebarRowLayout"));
    let mut body = v_flex().gap_3().text_xs();
    for (from, line) in card.lines.iter().enumerate() {
        let mut tokens = h_flex().flex_wrap().gap_1();
        for (index, &token) in line.iter().enumerate() {
            let (card, view) = (card.clone(), cx.entity());
            let name = label(token);
            let button = Button::new(("card-item", from * 100 + index)).small().outline().label(name).accessibility_label(format!("{} line, {name}", LABELS[from]));
            tokens = tokens.child(button.dropdown_menu(move |mut menu, _, _| {
                let action = |title: String, to: usize, at: usize| {
                    let (mut next, view) = (card.clone(), view.clone());
                    next.move_item(from, index, to, at);
                    PopupMenuItem::new(title).on_click(move |_, _, cx| view.update(cx, |this, cx| save(this, &next, cx)))
                };
                if index > 0 { menu = menu.item(action("Move left".into(), from, index - 1)); }
                if index + 1 < card.lines[from].len() { menu = menu.item(action("Move right".into(), from, index + 1)); }
                for (to, label) in LABELS.iter().enumerate() {
                    if from != to && !(to == 3 && id(token) == "title") {
                        let name = if to == 3 { if token == "spacer" { "Remove".into() } else { "Hide".into() } } else { format!("Move to {}", label.to_lowercase()) };
                        menu = menu.item(action(name, to, usize::MAX));
                    }
                }
                let form = match token {
                    "branch:wide" => Some("branch:compact"), "branch:compact" => Some("branch:wide"),
                    "environment:wide" => Some("environment:compact"), "environment:compact" => Some("environment:wide"),
                    _ => None,
                };
                if let Some(form) = form {
                    let (mut next, view) = (card.clone(), view.clone());
                    next.lines[from][index] = form;
                    menu = menu.item(PopupMenuItem::new(if form.ends_with("wide") { "Icon and name" } else { "Icon only" })
                        .on_click(move |_, _, cx| view.update(cx, |this, cx| save(this, &next, cx))));
                }
                menu
            }));
        }
        if from < 3 && card.lines.iter().flatten().filter(|item| **item == "spacer").count() < 6 {
            let mut next = card.clone();
            next.lines[from].push("spacer");
            tokens = tokens.child(Button::new(("add-spacer", from)).small().ghost().label("+ Spacer").accessibility_label(format!("Add spacer to {}", LABELS[from])).on_click(cx.listener(move |this, _, _, cx| save(this, &next, cx))));
        }
        body = body.child(v_flex().gap_1().child(div().text_color(cx.theme().muted_foreground).child(LABELS[from])).child(tokens));
    }
    body.into_any_element()
}

fn save(this: &mut Settings, card: &Card, cx: &mut Context<Settings>) {
    this.hub.update(cx, |hub, cx| hub.save_client([("sidebarRowLayout".into(), card.stored())].into_iter().collect(), cx));
}
