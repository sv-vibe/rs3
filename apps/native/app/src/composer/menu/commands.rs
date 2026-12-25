use super::*;
use crate::timeline::item::Kind as Item;

impl Composer {
    fn fork_point(&self, cx: &App) -> Option<(SharedString, SharedString)> {
        self.model.read(cx).items(&self.thread).iter().rev().find_map(|item| match &item.kind {
            Item::Reply { meta: Some(meta), .. } | Item::Meta { meta, .. } => meta.fork.clone(),
            _ => None,
        })
    }

    pub(super) fn available(&self, capability: &str, cx: &App) -> bool {
        let live = self.live().read(cx);
        live.has_capability(split(&self.thread).0, capability) && live.remote(&self.thread).is_some_and(|r| r.may("orchestration:operate"))
    }

    pub(super) fn command_rows(&mut self, menu: &mut Menu, query: &str, start: bool, expand: bool, cx: &mut Context<Self>) {
        let slash = menu.kind == Kind::Slash;
        let mut builtins = vec![("model","Switch response model for this thread")];
        if self.available("pastedSecretFiles", cx) { builtins.push(("secret","Add a key or password, kept out of chat")); }
        let refused = self.live().read(cx).side_chat_refused(&self.thread);
        // While a queued message is edited, these would act on another one.
        if !split(&self.thread).1.starts_with("new:") && !self.is_editing() {
            builtins.push(("side",refused.as_deref().unwrap_or("Ask a side question in a new side chat")));
            builtins.push(("btw",refused.as_deref().unwrap_or("Same as /side")));
            if self.fork_point(cx).is_some() { builtins.push(("fork","Fork from the last response")); }
            if self.available("freshContext",cx) { builtins.push(("clear","Start a fresh session; earlier messages stay visible")); }
        }
        let show_skills = crate::preferences::get(cx).client.get("showSkillsInSlashMenu").is_none_or(|v| v != false);
        let compact = slash && start && !self.running(cx) && self.attachments.read(cx).is_empty() && {
            let draft = &self.input.read(cx).draft;
            let written = write(&draft.blocks);
            written.value[written.offset(draft.selection.head)..].trim().is_empty()
        };
        let catalog = self.catalog(cx);
        let options = slash.then_some(logic::Slash { builtins:&builtins, commands:&catalog.commands, show_skills, start, driver:&catalog.driver });
        for item in logic::commands(&catalog.skills, options, query) {
            let name = item.name();
            let mut description = item.description();
            let (label, icon, action) = match item {
                CommandItem::Builtin(name, _) => (format!("/{name}"), match name { "model"=>IconName::Bot, "secret"=>IconName::Lock, _=>IconName::MessagesSquare }, Action::Builtin(name.to_owned())),
                CommandItem::Provider(_) if name == "compact" && !compact => continue,
                CommandItem::Provider(_) => (format!("/{name}"), IconName::SquareTerminal, Action::Insert(format!("/{name}"))),
                CommandItem::Skill(s) if expand && s.path.contains("://") => continue,
                CommandItem::Skill(s) => {
                    if !slash && description.is_empty() { description = "Run provider skill".into(); }
                    let label = if slash { format!("/skill:{name}") } else { logic::label(s).to_owned() };
                    (label, IconName::CodeXml, if expand { Action::Expand(s.path.clone()) } else { Action::Insert(format!("${name}")) })
                }
            };
            menu.rows.push(Row::new(label, description, icon, action));
        }
        menu.empty = if catalog.refresh.is_some() { "Searching workspace skills..." } else if slash { "No matching command." } else { "No skills found. Try / to browse provider commands." }.into();
    }

    fn fresh(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.available("freshContext",cx) || split(&self.thread).1.starts_with("new:") {
            cx.emit(Request::Refused("A fresh session is not available in this thread.".into()));
            return false;
        }
        self.suggestions.fresh.insert(self.thread.clone());
        cx.notify();
        true
    }

    pub(in crate::composer) fn fresh_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.suggestions.fresh.contains(&self.thread).then(|| h_flex().px_3().pt_2().gap_2().text_xs()
            .child(div().flex_1().child("The next message starts a fresh session. Earlier messages stay visible."))
            .child(Button::new("cancel-fresh").ghost().label("Cancel").accessibility_label("Cancel fresh session")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.suggestions.fresh.remove(&this.thread);
                    this.input.update(cx, |input,cx| input.focus(window,cx));
                    cx.notify();
                }))).into_any_element())
    }

    fn fork_latest(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.attachments.read(cx).is_empty() || self.input.read(cx).draft.value().contains("rs3-context://") {
            cx.emit(Request::Refused("Remove the attachments and context, then send it again.".into()));
            return false;
        }
        let Some((source, run)) = self.fork_point(cx) else {
            cx.emit(Request::Refused("Cannot fork from the last response.".into()));
            return false;
        };
        self.live().update(cx, |live,cx| live.fork(window.window_handle(), &self.thread, &source, &run, cx));
        true
    }

    pub(super) fn builtin(&mut self, name: &str, at: Pos, window: &mut Window, cx: &mut Context<Self>) {
        match name {
            "side" | "btw" => {
                if let Some(reason) = self.live().read(cx).side_chat_refused(&self.thread) { return cx.emit(Request::Refused(reason)); }
                self.replace(at, &format!("/{name} "), window, cx);
            }
            "model" => {
                self.replace(at, "", window, cx);
                crate::keys::run("modelPicker.toggle", window, cx);
            }
            "secret" => {
                self.replace(at, "", window, cx);
                self.add_secret(window, cx);
            }
            "clear" if self.fresh(cx) => self.replace(at, "", window, cx),
            "fork" if self.fork_latest(window, cx) => self.replace(at, "", window, cx),
            _ => {}
        }
    }

    pub(in crate::composer) fn local_command(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.suggestions.securing.contains(&self.thread) {
            cx.emit(Request::Refused("Secure or remove pending keys before sending.".into()));
            return true;
        }
        let text = self.input.read(cx).draft.value();
        let text = text.trim();
        if text.eq_ignore_ascii_case("/clear") {
            if self.fresh(cx) { self.take(cx); }
        } else if text.eq_ignore_ascii_case("/fork") {
            if self.fork_latest(window, cx) { self.take(cx); }
        } else if let Some(prompt) = logic::side_prompt(text) {
            if let Some(reason) = self.live().read(cx).side_chat_refused(&self.thread) {
                cx.emit(Request::Refused(reason));
                return true;
            }
            let files = match self.attachments.update(cx, |a,cx| a.take(cx)) {
                Ok(files) => files,
                Err(reason) => { cx.emit(Request::Refused(reason)); return true; }
            };
            let start = if prompt.is_empty() && files.is_empty() { SideStart::Empty } else { SideStart::Message { text:prompt.to_owned().into(), files } };
            self.take(cx);
            self.live().update(cx, |live,cx| live.start_side_chat(window.window_handle(), &self.thread, start, cx));
        } else {
            if self.suggestions.fresh.contains(&self.thread) && (self.running(cx) || !self.available("freshContext",cx)) {
                cx.emit(Request::Refused("Wait until the thread is ready to start a fresh session.".into()));
                return true;
            }
            return false;
        }
        self.menu = None;
        cx.notify();
        true
    }
}
