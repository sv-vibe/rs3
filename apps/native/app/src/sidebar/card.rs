//! What the list tells of a thread the pointer rests on.
use super::{Sidebar, icon};
use gpui_kit::{assets::IconName, component::{ActiveTheme as _, Icon, h_flex, v_flex}, *};
use std::time::{Duration, Instant};

const DELAY: Duration = Duration::from_millis(300);

#[derive(Default)]
pub struct Card {
    /// The row under the pointer, with or without a card.
    over: SharedString,
    key: SharedString,
    is_shown: bool,
    waits: Option<Task<()>>,
    /// The next row shows its card at once when this was a moment ago.
    left: Option<Instant>,
}

impl Card {
    /// A row that went away does not say that the pointer left it.
    pub fn keep(&mut self, has: impl Fn(&SharedString) -> bool) {
        if !has(&self.over) {
            *self = Card::default();
        }
    }
}

impl Sidebar {
    pub fn hovered(&mut self, key: SharedString, is_on: bool, cx: &mut Context<Self>) {
        if !is_on {
            if self.card.over == key {
                self.card.over = "".into();
            }
            if self.card.key == key {
                self.hide_card(cx);
            }
            return;
        }
        self.card.over = key.clone();
        if self.thread(&key).is_none() || cx.has_active_drag() {
            return;
        }
        self.card.key = key;
        if self.card.left.is_some_and(|left| left.elapsed() < DELAY) {
            self.card.is_shown = true;
            return cx.notify();
        }
        self.card.waits = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DELAY).await;
            let _ = this.update(cx, |this, cx| {
                this.card.is_shown = true;
                cx.notify();
            });
        }));
    }

    /// While the pointer is on a row, each row is reused by itself: a list reused as one draws all its rows with any of them.
    pub fn is_pointed_at(&self) -> bool {
        !self.card.over.is_empty()
    }

    pub fn hide_card(&mut self, cx: &mut Context<Self>) {
        self.card.waits = None;
        self.card.key = "".into();
        if std::mem::take(&mut self.card.is_shown) {
            self.card.left = Some(Instant::now());
            cx.notify();
        }
    }

    pub fn render_card(&self, cx: &App) -> Option<AnyElement> {
        let thread = self.thread(&self.card.key).filter(|_| self.card.is_shown)?;
        let at = self.place(&self.card.key)?;
        let list = self.scroll.base_handle();
        let top = self.rows[..at].iter().fold(list.bounds().top() + list.offset().y, |top, row| top + row.height()) + px(2.);
        let colors = cx.theme().colors;
        let (muted, plain) = (colors.muted_foreground, colors.foreground.opacity(0.75));
        let line = |icon: AnyElement, text: SharedString, color: Hsla| h_flex().gap_2().h(px(16.)).child(icon).child(div().min_w_0().truncate().text_color(color).child(text));
        let small = |icon: IconName, color: Hsla| Icon::new(icon).size(px(12.)).flex_none().text_color(color).into_any_element();
        let model = self.model.read(cx);
        let environment = model.environment(&thread.key).map(|known| model.name(known)).unwrap_or_default();
        let project = self.projects.iter().find(|project| crate::model::split(&project.key) == (thread.environment(), &thread.project));
        let worktree = thread.worktree.as_deref().map(|path| path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or(path).to_owned());
        let lines = [
            project.map(|project| line(icon::render(&self.mark(project), px(12.), cx), self.project_name(&thread), plain)),
            Some(line(small(IconName::Laptop, muted), environment, plain)),
            thread.branch.clone().map(|branch| line(small(IconName::GitBranch, muted), branch.into(), muted)),
            worktree.map(|folder| line(small(IconName::FolderGit2, muted), folder.into(), muted)),
            Some(line(crate::theme::provider_icon(px(12.), cx).opacity(0.6).into_any_element(), self.model_name(&thread, cx), plain)),
            thread.has_error.then(|| {
                let (text, color) = if thread.usage_limited { ("Usage limit reached", crate::theme::warning(cx)) } else { ("Error occurred", colors.danger) };
                line(small(IconName::CircleAlert, color), text.into(), color)
            }),
        ];
        let card = v_flex()
            .max_w(px(320.))
            .px(px(12.))
            .py(px(12.))
            .gap(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(colors.border)
            .bg(colors.popover)
            .shadow_lg()
            .text_xs()
            .child(div().truncate().line_height(px(15.)).font_weight(FontWeight::MEDIUM).text_color(colors.foreground).child(thread.title.clone()))
            .child(v_flex().pl(px(2.)).gap(px(6.)).children(lines.into_iter().flatten()));
        Some(deferred(anchored().position(point(list.bounds().right() - px(4.), top)).snap_to_window_with_margin(px(8.)).child(card)).with_priority(1).into_any_element())
    }

    fn model_name(&self, thread: &rs3_core::state::list::ListThread, cx: &App) -> SharedString {
        let live = self.live.read(cx);
        let name = live.remote(&thread.key).and_then(|remote| {
            let facts = remote.facts.lock().unwrap();
            let provider = facts.providers.iter().find(|provider| provider.instance_id == thread.instance)?;
            provider.models.iter().find(|model| model.slug == thread.model).map(|model| model.name.clone())
        });
        name.unwrap_or_else(|| thread.model.clone()).into()
    }
}
