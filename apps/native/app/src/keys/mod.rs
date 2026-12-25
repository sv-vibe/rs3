//! Keyboard shortcuts and the commands they run. Features add their commands here, so the palette,
//! menus, tooltips and keys share one name, one shortcut and one idea of what is possible now.
pub mod commands;
pub mod overview;
pub mod press;
pub mod rules;
mod themes;
#[cfg(test)]
mod tests;

use gpui_kit::{assets::IconName, component::WindowExt as _, *};
use press::Press;
use rules::{Asked, DEFAULTS, Rule, Shortcut};
use std::{
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

/// The rules are the web app's, which also runs on Macs.
const MAC: bool = false;
/// Longer than any system waits before a held key repeats.
const REPEAT: Duration = Duration::from_millis(700);

type Run = Rc<dyn Fn(&mut Window, &mut App)>;

/// Something the user can do from the keyboard, the palette or a menu.
#[derive(Clone)]
pub struct Command {
    /// The contract's id where it has one: rules in the keybindings file name it.
    pub id: SharedString,
    pub icon: IconName,
    /// Other words the palette finds it by.
    pub words: &'static [&'static str],
    /// What it is called now, or none while it cannot be done.
    pub offer: Rc<dyn Fn(&Window, &App) -> Option<SharedString>>,
    /// What it is about, such as the thread it copies.
    pub about: Option<Rc<dyn Fn(&Window, &App) -> Option<SharedString>>>,
    /// The palette lists it, but there is nothing for it to show yet.
    pub idle: Option<Rc<dyn Fn(&Window, &App) -> bool>>,
    pub run: Run,
    pub listing: Listing,
    /// Whether holding the key goes on running it.
    pub repeats: bool,
    /// A shortcut the keybindings file has no name for.
    pub fixed: Option<Shortcut>,
    /// Focus context required by a fixed shortcut.
    pub context: Option<&'static str>,
    /// Leaves the key to what has focus, such as Bold while text is selected.
    pub yields: Option<Rc<dyn Fn(&Window, &App) -> bool>>,
}

/// How the palette shows a command.
#[derive(Clone, Default)]
pub enum Listing {
    /// Only its shortcut runs it.
    Hidden,
    #[default]
    Action,
    /// Goes on in the palette.
    Stays,
    /// Lists choices.
    Menu(Rc<dyn Fn(&Window, &App) -> Vec<crate::palette::rows::Group>>),
}

impl Command {
    pub fn new(id: impl Into<SharedString>, title: &'static str, icon: IconName, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self { id: id.into(), icon, words: &[], offer: Rc::new(move |_, _| Some(title.into())), about: None, idle: None, run: Rc::new(run), listing: Listing::Action, repeats: false, fixed: None, context: None, yields: None }
    }

    pub fn words(mut self, words: &'static [&'static str]) -> Self {
        self.words = words;
        self
    }

    /// Names it by the state of the app, and says when it cannot be done.
    pub fn offered(mut self, offer: impl Fn(&Window, &App) -> Option<SharedString> + 'static) -> Self {
        self.offer = Rc::new(offer);
        self
    }

    /// Offers it under its name only while `is_offered`.
    pub fn when(self, is_offered: impl Fn(&Window, &App) -> bool + 'static) -> Self {
        let offer = self.offer.clone();
        self.offered(move |window, cx| offer(window, cx).filter(|_| is_offered(window, cx)))
    }

    pub fn about(mut self, about: impl Fn(&Window, &App) -> Option<SharedString> + 'static) -> Self {
        self.about = Some(Rc::new(about));
        self
    }

    pub fn idle(mut self, is_idle: impl Fn(&Window, &App) -> bool + 'static) -> Self {
        self.idle = Some(Rc::new(is_idle));
        self
    }

    pub fn hidden(mut self) -> Self {
        self.listing = Listing::Hidden;
        self
    }

    pub fn stays(mut self) -> Self {
        self.listing = Listing::Stays;
        self
    }

    pub fn menu(mut self, groups: impl Fn(&Window, &App) -> Vec<crate::palette::rows::Group> + 'static) -> Self {
        self.listing = Listing::Menu(Rc::new(groups));
        self
    }

    pub fn repeats(mut self) -> Self {
        self.repeats = true;
        self
    }

    pub fn fixed(mut self, keys: &str) -> Self {
        self.fixed = Shortcut::parse(keys);
        self
    }

    pub fn yields(mut self, yields: impl Fn(&Window, &App) -> bool + 'static) -> Self {
        self.yields = Some(Rc::new(yields));
        self
    }
}

/// A key on its way to whatever has focus.
pub struct Pressed<'a> {
    pub stroke: &'a Keystroke,
    pub press: Press,
    pub is_repeat: bool,
    /// It writes text, or belongs to an input method that does.
    pub types: bool,
    terminal: bool,
    preview: bool,
}

impl Pressed<'_> {
    /// The command it stands for, of those `handles` accepts.
    pub fn command(&self, editable: bool, composer: bool, handles: &dyn Fn(&str) -> bool, window: &Window, cx: &App) -> Option<SharedString> {
        let keys = cx.global::<Keys>();
        let facts = |name: &str| match name {
            "editableFocus" => editable,
            "composerFocus" => composer,
            "terminalFocus" => self.terminal,
            "previewFocus" => self.preview,
            name => (keys.facts)(name, window, cx),
        };
        let asked = Asked { press: &self.press, mac: MAC, facts: &facts, handles };
        let shell = commands::shell(window, cx);
        let scripts = shell.as_ref().map_or(&[][..], |shell| shell.read(cx).scripts.as_slice());
        asked.command_or_script(&keys.rules, scripts).map(|command| command.to_owned().into())
    }
}

pub struct Keys {
    /// The rules app commands follow, and those of the open thread's server for its scripts.
    rules: Arc<Vec<Rule>>,
    commands: Vec<Command>,
    /// The names of the rules' conditions that hold now.
    facts: Rc<dyn Fn(&str, &Window, &App) -> bool>,
    held: Option<(Keystroke, Instant)>,
    layout: String,
}

impl Global for Keys {}

pub fn init(cx: &mut App) {
    let defaults = Arc::new(DEFAULTS.clone());
    let layout = cx.keyboard_layout().name().to_owned();
    cx.set_global(Keys { rules: defaults, commands: vec![], facts: Rc::new(|_, _, _| false), held: None, layout });
    cx.on_keyboard_layout_change(|cx| cx.global_mut::<Keys>().layout = cx.keyboard_layout().name().to_owned()).detach();
    cx.intercept_keystrokes(|event, window, cx| {
        if crate::settings::capture(&event.keystroke, window, cx) || take(event, window, cx) || crate::terminal::send_key(event, window, cx) {
            cx.stop_propagation();
        }
    })
    .detach();
}

/// The commands added so far, to add again below others.
fn take_all(cx: &mut App) -> Vec<Command> {
    std::mem::take(&mut cx.global_mut::<Keys>().commands)
}

/// Adds a command, or replaces the one with its id. The palette lists them in this order.
pub fn add(command: Command, cx: &mut App) {
    let commands = &mut cx.global_mut::<Keys>().commands;
    match commands.iter_mut().find(|known| known.id == command.id) {
        Some(known) => *known = command,
        None => commands.push(command),
    }
}

pub fn local(id: &'static str, key: &str, context: &'static str, action: impl Action, cx: &mut App) {
    let mut command = Command::new(id, "", IconName::Keyboard, move |window, cx| window.dispatch_action(action.boxed_clone(), cx)).fixed(key).hidden();
    command.context = Some(context);
    command.repeats = key.contains("arrow") || matches!(key, "pageup" | "pagedown" | "f3" | "shift+f3");
    add(command, cx);
}

pub fn all(cx: &App) -> &[Command] {
    &cx.global::<Keys>().commands
}

pub fn find<'a>(id: &str, cx: &'a App) -> Option<&'a Command> {
    all(cx).iter().find(|command| command.id == id)
}

/// Runs a command if it can be done now, from a button or a menu.
pub fn run(id: &str, window: &mut Window, cx: &mut App) {
    if let Some(command) = find(id, cx).filter(|command| (command.offer)(window, cx).is_some()) {
        (command.run.clone())(window, cx);
    }
}

pub fn set_rules(rules: Option<Arc<Vec<Rule>>>, cx: &mut App) {
    let keys = cx.global::<Keys>();
    let is_new = |held: &Arc<Vec<Rule>>, new: &Option<Arc<Vec<Rule>>>| new.as_ref().is_some_and(|new| !Arc::ptr_eq(held, new));
    if is_new(&keys.rules, &rules) {
        let keys = cx.global_mut::<Keys>();
        keys.rules = rules.unwrap_or(keys.rules.clone());
        cx.refresh_windows();
    }
}

pub fn rules(cx: &App) -> &[Rule] {
    &cx.global::<Keys>().rules
}

pub fn set_facts(facts: impl Fn(&str, &Window, &App) -> bool + 'static, cx: &mut App) {
    cx.global_mut::<Keys>().facts = Rc::new(facts);
}

/// A key came up, or the window lost the keyboard.
pub fn released(cx: &mut App) {
    if cx.global::<Keys>().held.is_some() {
        cx.global_mut::<Keys>().held = None;
    }
}

/// Every shortcut of a command, each as the keys it takes, best first.
pub fn shortcuts(id: &str, cx: &App) -> Vec<Vec<String>> {
    let rules = rules(cx);
    if let Some(fixed) = find(id, cx).and_then(|command| command.fixed.as_ref()) {
        return vec![fixed.parts(MAC)];
    }
    // Not from `facts`, which read the window: it asks for these while it draws.
    let needs_modifier = crate::preferences::needs_modifier("", cx);
    let here = |name: &str| ["isDesktop", if MAC { "isMac" } else { "" }].contains(&name) || name == rules::NEEDS_MODIFIER && needs_modifier;
    let place = rules::place(rules, id, MAC, &here);
    rules::shortcuts(rules, id, MAC, &|name| here(name) || place.contains(&name)).iter().map(|shortcut| shortcut.parts(MAC)).collect()
}

/// A command's shortcut as people write it, such as `Ctrl+K`.
pub fn label(id: &str, cx: &App) -> Option<SharedString> {
    shortcuts(id, cx).first().map(|parts| parts.join(if MAC { "" } else { "+" }).into())
}

/// A tooltip that ends in the command's shortcut.
pub fn hint(text: &str, id: &str, cx: &App) -> SharedString {
    label(id, cx).map_or_else(|| text.to_owned().into(), |keys| format!("{text} ({keys})").into())
}

fn take(event: &KeystrokeEvent, window: &mut Window, cx: &mut App) -> bool {
    let stroke = &event.keystroke;
    if stroke.is_modifier_key() || stroke.key.is_empty() {
        return false;
    }
    let now = Instant::now();
    let keys = cx.global_mut::<Keys>();
    let is_repeat = keys.held.as_ref().is_some_and(|(held, at)| held == stroke && now - *at < REPEAT);
    keys.held = Some((stroke.clone(), now));
    let as_text = event.input_preference == InputPreference::CharacterInput;
    let press = press::read(stroke, window.modifiers(), as_text, &keys.layout);
    // GPUI also says so of Enter and Tab, which type nothing.
    let composes = stroke.is_ime_in_progress() && stroke.key.chars().count() == 1;
    let types = as_text || composes || press::is_text(&press);
    let within = |name: &str| event.context_stack.iter().any(|context| context.contains(name));
    let terminal = within("Terminal") || within("TerminalFind");
    let pressed = Pressed { stroke, press, is_repeat, types, terminal, preview: within("Panel") && !terminal && !within("SideChat") };
    if let Some(palette) = commands::shell(window, cx).map(|shell| shell.read(cx).palette.clone()).filter(|palette| palette.read(cx).is_open()) {
        return palette.update(cx, |palette, cx| palette.key(&pressed, window, cx));
    }
    let (composer, editable) = (within("MessageBox"), within("MessageBox") || within("Input"));
    if !composes && !within("PopupMenu") {
        let codes = pressed.press.keys(MAC, false);
        if let Some(command) = all(cx).iter().find(|command| {
            command.context.is_some_and(within) && command.fixed.as_ref().is_some_and(|fixed| fixed.is_pressed(&pressed.press, &codes, MAC))
        }).cloned() {
            if !is_repeat || command.repeats {
                (command.run)(window, cx);
            }
            return true;
        }
    }
    // What is typed into text stays text, whatever the rules say.
    if composes || editable && types || within("PopupMenu") || window.has_active_dialog(cx) {
        return false;
    }
    let can = |id: &str, cx: &App| find(id, cx).is_some_and(|command| (command.offer)(window, cx).is_some());
    let fixed = || {
        let codes = pressed.press.keys(MAC, false);
        all(cx).iter().find(|command| command.fixed.as_ref().is_some_and(|fixed| fixed.is_pressed(&pressed.press, &codes, MAC)) && command.context.is_none()).map(|command| command.id.clone())
    };
    let Some(id) = pressed.command(editable, composer, &|id| rules::script(id).is_some() || can(id, cx), window, cx).or_else(fixed) else { return false };
    if let Some(script) = rules::script(&id) {
        let Some(shell) = commands::shell(window, cx) else { return false };
        let actions = shell.read(cx).work.scripts.clone();
        return is_repeat || actions.update(cx, |actions, cx| actions.run_shortcut(script, window, cx));
    }
    let Some(command) = find(&id, cx).filter(|_| can(&id, cx)).cloned() else { return false };
    if command.yields.is_some_and(|yields| yields(window, cx)) {
        return false;
    }
    if !is_repeat || command.repeats {
        (command.run)(window, cx);
    }
    true
}
