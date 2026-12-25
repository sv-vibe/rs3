//! The part of a terminal that runs beside the UI: it follows the server's stream, feeds the engine and
//! sends input. The UI thread only locks the engine for a moment.
use crate::live::terminal::{Place, describe};
use futures::{FutureExt as _, StreamExt as _, channel::mpsc::UnboundedSender, future::BoxFuture, stream::FuturesUnordered};
use parking_lot::{FairMutex, Mutex};
use rs3_core::{
    net::{CallError, Subscription},
    terminal::{input, replay},
};
use rs3_ghostty::{Colors, Terminal};
use rs3_wire::{
    Rpc,
    generated::{
        BracketedPaste, TerminalAttachInput, TerminalAttachInputRequired, TerminalAttachStreamEvent as Event, TerminalCloseInput, TerminalObserveInput, TerminalObserveInputRequired, TerminalResizeInput,
        TerminalSessionSnapshot, TerminalSessionStatus, TerminalWriteInput, TerminalWriteInputRequired,
    },
    methods::{TerminalAttach, TerminalClose, TerminalObserve, TerminalResize, TerminalWrite},
};
use serde::Serialize;
use std::{
    collections::VecDeque,
    sync::{Arc, atomic::{AtomicBool, Ordering}},
    time::Duration,
};
use tokio::{
    runtime::Handle,
    sync::{mpsc, watch},
    task::JoinHandle,
    time::sleep,
};

/// Output written while the UI may be waiting for the engine: a fraction of a millisecond's work.
const CHUNK: usize = 32 * 1024;
const HISTORY: i64 = 512 * 1024;
const RESIZE_REST: Duration = Duration::from_millis(150);

/// A cell's size until the terminal is drawn.
const CELL: (f32, f32) = (8., 16.);

pub enum News {
    /// There is something new to draw.
    Changed,
    /// The program is gone, or someone closed the terminal.
    Ended,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Text,
    /// One byte per character.
    Binary,
    /// The engine's own answer to the program.
    Reply,
}

struct Input {
    data: String,
    kind: Kind,
}

#[derive(Default)]
struct Link {
    /// The server's process, while it runs.
    pid: Option<i64>,
    is_running: bool,
    has_ended: bool,
    guards_writes: bool,
    generation: Option<String>,
    sequence: Option<i64>,
    /// The size every viewer of this terminal draws.
    grid: Option<(usize, usize)>,
    /// What is left of a sequence whose start the server cut off.
    skipping: u32,
    told: Option<String>,
}

pub struct Shared {
    pub engine: FairMutex<Terminal>,
    link: Mutex<Link>,
    is_dirty: AtomicBool,
    news: UnboundedSender<News>,
    input: mpsc::UnboundedSender<Input>,
    /// Counts how often the server started this view anew.
    attached: watch::Sender<u64>,
}

impl Shared {
    fn changed(&self) {
        if !self.is_dirty.swap(true, Ordering::AcqRel) {
            let _ = self.news.unbounded_send(News::Changed);
        }
    }

    /// Call it before reading what is to be drawn.
    pub fn seen(&self) {
        self.is_dirty.store(false, Ordering::Release);
    }

    pub fn grid(&self) -> Option<(usize, usize)> {
        self.link.lock().grid
    }

    fn write(&self, data: &[u8]) {
        for chunk in data.chunks(CHUNK) {
            let replies = {
                let mut engine = self.engine.lock();
                engine.write(chunk);
                engine.take_replies()
            };
            self.changed();
            if !replies.is_empty() {
                let _ = self.input.send(Input { data: String::from_utf8_lossy(&replies).into_owned(), kind: Kind::Reply });
            }
        }
    }

    /// Says something in the terminal itself, as the web app does.
    pub fn say(&self, text: &str) {
        self.write(format!("\r\n[terminal] {text}\r\n").as_bytes());
    }

    fn feed(&self, data: &str) {
        let skipping = self.link.lock().skipping;
        let (skipping, data) = replay::skip_continuation(skipping, data);
        self.link.lock().skipping = skipping;
        self.write(data.as_bytes());
    }

    /// The program's screen as the server remembers it.
    fn take(&self, snapshot: TerminalSessionSnapshot, is_restart: bool) {
        let (goes_on, is_new) = {
            let mut link = self.link.lock();
            let goes_on = !is_restart && snapshot.incremental == Some(true) && snapshot.session_generation.is_some() && snapshot.session_generation == link.generation;
            let is_new = link.sequence.is_none_or(|held| snapshot.sequence.is_none_or(|sequence| sequence > held));
            link.pid = snapshot.pid;
            link.is_running = snapshot.status == TerminalSessionStatus::Running;
            link.guards_writes = snapshot.supports_conditional_writes == Some(true);
            link.generation = snapshot.session_generation.clone();
            link.sequence = if goes_on { link.sequence.max(snapshot.sequence) } else { snapshot.sequence };
            link.told = None;
            if let (Some(cols), Some(rows)) = (snapshot.cols, snapshot.rows) {
                link.grid = Some((cols.max(1) as usize, rows.max(1) as usize));
            }
            if !goes_on {
                link.skipping = snapshot.history_sequence_state.unwrap_or(0) as u32;
            }
            (goes_on, is_new)
        };
        if !goes_on {
            let skipping = self.link.lock().skipping;
            let (skipping, history) = replay::skip_continuation(skipping, &snapshot.history);
            self.link.lock().skipping = skipping;
            let grid = self.grid();
            let mut engine = self.engine.lock();
            // The history places its text by the size it was written for.
            if let Some((cols, rows)) = grid.filter(|grid| *grid != engine.size()) {
                engine.resize(cols, rows, CELL);
            }
            // At most half a megabyte, so the wait is short.
            engine.restart(history.as_bytes());
            drop(engine);
            self.changed();
        } else if is_new && !snapshot.history.is_empty() {
            self.feed(&snapshot.history);
        }
        self.attached.send_modify(|count| *count += 1);
        if let Some(error) = &snapshot.error {
            self.complain(error);
        }
        match snapshot.status {
            TerminalSessionStatus::Exited => self.end("Process exited"),
            _ => self.link.lock().has_ended = false,
        }
    }

    fn end(&self, text: &str) {
        let first = {
            let mut link = self.link.lock();
            (link.is_running, link.pid) = (false, None);
            !std::mem::replace(&mut link.has_ended, true)
        };
        if first {
            self.say(text);
            let _ = self.news.unbounded_send(News::Ended);
        }
    }

    fn complain(&self, text: &str) {
        if self.link.lock().told.replace(text.to_owned()).as_deref() != Some(text) {
            self.say(text);
        }
    }

    fn receive(&self, event: Event) {
        let sequence = match &event {
            Event::Output(event) => event.sequence,
            Event::Cleared(event) => event.sequence,
            Event::Exited(event) => event.sequence,
            Event::Closed(event) => event.sequence,
            Event::Error(event) => event.sequence,
            Event::Activity(event) => event.sequence,
            _ => None,
        };
        {
            let mut link = self.link.lock();
            if matches!(event, Event::Output(_)) && sequence.is_some() && sequence <= link.sequence {
                return;
            }
            link.sequence = link.sequence.max(sequence);
        }
        match event {
            Event::Snapshot(event) => self.take(event.snapshot, false),
            Event::Restarted(event) => self.take(event.snapshot, true),
            Event::Output(event) => self.feed(&event.data),
            Event::Cleared(event) => {
                self.link.lock().skipping = 0;
                self.write(format!("\x1b[H\x1b[2J\x1b[3J{}", event.pending_control_sequence.unwrap_or_default()).as_bytes());
            }
            Event::Exited(_) => self.end("Process exited"),
            Event::Closed(_) => self.end("Terminal closed"),
            Event::Error(event) => self.complain(&event.message),
            Event::Activity(event) => {
                if let (Some(cols), Some(rows)) = (event.cols, event.rows) {
                    let grid = (cols.max(1) as usize, rows.max(1) as usize);
                    let previous = self.link.lock().grid.replace(grid);
                    if previous != Some(grid) {
                        // Vim can repaint in the very next event, before the next layout pass.
                        let mut engine = self.engine.lock();
                        if engine.size() != grid {
                            engine.resize_grid(grid.0, grid.1);
                        }
                        drop(engine);
                        self.changed();
                    }
                }
            }
            Event::Unknown(_) => {}
        }
    }
}

pub struct Session {
    pub shared: Arc<Shared>,
    place: Place,
    id: String,
    handle: Handle,
    size: watch::Sender<Option<(usize, usize)>>,
    attachment: Vec<JoinHandle<()>>,
    may_operate: bool,
}

impl Session {
    pub fn new(handle: Handle, place: Place, id: &str, colors: &Colors, news: UnboundedSender<News>) -> Self {
        let (input, incoming) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared {
            engine: FairMutex::new(Terminal::new(80, 24, colors)),
            link: Mutex::default(),
            is_dirty: AtomicBool::new(false),
            news,
            input,
            attached: watch::Sender::new(0),
        });
        // It outlives a hidden terminal, so a long paste goes on. It ends with the session.
        handle.spawn(send(Arc::downgrade(&shared), place.clone(), id.to_owned(), incoming));
        Self { shared, place, id: id.into(), handle, size: watch::Sender::new(None), attachment: vec![], may_operate: false }
    }

    pub fn is_attached(&self) -> bool {
        !self.attachment.is_empty()
    }

    /// Follows the terminal, starting it if the server does not have it yet. One that may only look
    /// watches what others started.
    pub fn attach(&mut self, may_operate: bool) {
        if self.is_attached() && self.may_operate == may_operate {
            return;
        }
        self.detach();
        self.may_operate = may_operate;
        let (shared, place, id) = (self.shared.clone(), self.place.clone(), self.id.clone());
        let environment = place.environment.clone();
        if !may_operate {
            let input = move || {
                let link = shared.link.lock();
                let mut input = TerminalObserveInput::from(TerminalObserveInputRequired { terminal_id: id.clone(), thread_id: place.thread.clone() });
                (input.after_sequence, input.session_generation) = (link.generation.as_ref().and(link.sequence), link.generation.clone());
                (input.max_history_bytes, input.supports_snapshot_sequence_state) = (Some(HISTORY), Some(true));
                input
            };
            self.attachment = vec![self.handle.spawn(follow(self.shared.clone(), environment.subscribe::<TerminalObserve>(input)))];
            return;
        }
        let size = self.size.subscribe();
        let input = move || {
            let link = shared.link.lock();
            let mut input = TerminalAttachInput::from(TerminalAttachInputRequired { terminal_id: id.clone(), thread_id: place.thread.clone() });
            input.cwd = Some(place.folder().to_owned());
            input.worktree_path = Some(place.worktree.clone());
            input.env = Some(place.variables());
            (input.after_sequence, input.session_generation) = (link.generation.as_ref().and(link.sequence), link.generation.clone());
            input.resume = link.generation.is_some().then_some(true);
            (input.max_history_bytes, input.supports_snapshot_sequence_state) = (Some(HISTORY), Some(true));
            if let Some((cols, rows)) = *size.borrow() {
                (input.cols, input.rows) = (Some(cols as i64), Some(rows as i64));
            }
            input
        };
        let resizing = resize(Arc::downgrade(&self.shared), self.place.clone(), self.id.clone(), self.size.subscribe(), self.shared.attached.subscribe());
        self.attachment = vec![self.handle.spawn(follow(self.shared.clone(), environment.subscribe::<TerminalAttach>(input))), self.handle.spawn(resizing)];
    }

    /// Stops following it. The program runs on, and the next attach asks only for what was missed.
    pub fn detach(&mut self) {
        self.attachment.drain(..).for_each(|task| task.abort());
    }

    pub fn resize(&self, cols: usize, rows: usize) {
        self.size.send_if_modified(|size| std::mem::replace(size, Some((cols, rows))) != Some((cols, rows)));
    }

    /// Sends input. A program that does not run gets none.
    pub fn send(&self, data: impl Into<String>, kind: Kind) {
        let data = data.into();
        if self.may_operate && !data.is_empty() && self.shared.link.lock().is_running {
            let _ = self.shared.input.send(Input { data, kind });
        }
    }

    /// Sends what the engine made of a key or a click.
    pub fn send_bytes(&self, bytes: Vec<u8>) {
        match String::from_utf8(bytes) {
            Ok(text) => self.send(text, Kind::Text),
            Err(error) => self.send(error.into_bytes().into_iter().map(char::from).collect::<String>(), Kind::Binary),
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.detach();
    }
}

/// Ends the terminal on the server.
pub async fn close(place: Place, id: String) -> Result<(), String> {
    let input = TerminalCloseInput { delete_history: Some(true), terminal_id: Some(id), thread_id: place.thread.clone() };
    place.environment.call::<TerminalClose>(&input).await.map(drop).map_err(|error| describe(&error))
}

async fn follow<R>(shared: Arc<Shared>, mut events: Subscription<R>)
where
    R: Rpc<Output = Event> + 'static,
    R::Error: Serialize + Send,
{
    while let Some(event) = events.next().await {
        match event {
            // The server sends more only once this is done with what it has.
            Ok(event) => shared.receive(event),
            Err(error) => shared.complain(&describe(&error)),
        }
        // A flood must not keep this thread from other work.
        tokio::task::yield_now().await;
    }
}

/// Tells the server the newest size once the user is done changing it, and again whenever the server started over.
async fn resize(shared: std::sync::Weak<Shared>, place: Place, id: String, mut size: watch::Receiver<Option<(usize, usize)>>, mut attached: watch::Receiver<u64>) {
    let mut sent = None;
    loop {
        let wanted = (*size.borrow_and_update(), *attached.borrow_and_update());
        if let ((Some((cols, rows)), 1..), true) = (wanted, sent != Some(wanted)) {
            sleep(RESIZE_REST).await;
            if size.has_changed().unwrap_or(false) || attached.has_changed().unwrap_or(false) {
                continue;
            }
            sent = Some(wanted);
            let input = TerminalResizeInput { cols: cols as i64, rows: rows as i64, terminal_id: id.clone(), thread_id: place.thread.clone() };
            for _ in 0..2 {
                if !shared.upgrade().is_some_and(|shared| shared.link.lock().is_running) || place.environment.call::<TerminalResize>(&input).await.is_ok() {
                    break;
                }
            }
        }
        let changed = tokio::select! {
            changed = size.changed() => changed,
            changed = attached.changed() => changed,
        };
        if changed.is_err() {
            return;
        }
    }
}

type Failed = CallError<<TerminalWrite as Rpc>::Error>;

#[derive(Clone)]
struct Target {
    place: Place,
    id: String,
}

struct Sender {
    shared: std::sync::Weak<Shared>,
    target: Target,
    /// Short writes whose answers are still to come.
    pending: FuturesUnordered<BoxFuture<'static, Result<(), Failed>>>,
}

impl Target {
    fn input(&self, data: &str) -> TerminalWriteInput {
        TerminalWriteInputRequired { data: data.into(), terminal_id: self.id.clone(), thread_id: self.place.thread.clone() }.into()
    }

    fn call(&self, input: TerminalWriteInput) -> BoxFuture<'static, Result<(), Failed>> {
        let environment = self.place.environment.clone();
        async move { environment.call::<TerminalWrite>(&input).await.map(drop) }.boxed()
    }
}

impl Sender {
    /// Sends a short write at once. It does not wait for the answer, which would add a round trip to every key.
    fn send(&self, data: &str, kind: Kind) {
        let mut input = self.target.input(data);
        (input.binary, input.reply) = ((kind == Kind::Binary).then_some(true), (kind == Kind::Reply).then_some(true));
        let mut call = self.target.call(input);
        match (&mut call).now_or_never() {
            Some(result) => self.report(result),
            None => self.pending.push(call),
        }
    }

    fn report(&self, result: Result<(), Failed>) {
        if let Err(CallError::Failed(_) | CallError::Defect(_)) = &result
            && let (Some(shared), Err(error)) = (self.shared.upgrade(), &result)
            && shared.link.lock().is_running
        {
            shared.say(&describe(error));
        }
    }

    /// Sends a long write piece by piece. An interrupt or an engine's answer that arrives meanwhile goes first; the
    /// rest waits in `later`. After an interrupt the remaining pieces are dropped.
    async fn send_long(&mut self, data: &str, incoming: &mut mpsc::UnboundedReceiver<Input>, later: &mut VecDeque<Input>) {
        let (pieces, bracketed) = (input::pieces(data), input::is_paste(data));
        let pid = self.shared.upgrade().and_then(|shared| {
            let link = shared.link.lock();
            link.guards_writes.then_some(link.pid).flatten()
        });
        let target = self.target.clone();
        let framed = |data: &str, phase: BracketedPaste| {
            let mut input = target.input(data);
            input.expected_pid = pid;
            if bracketed { input.bracketed_paste = Some(phase) } else { input.plain_write = Some(phase) }
            input
        };
        for (index, piece) in pieces.iter().enumerate() {
            let phase = match input::phase(index, pieces.len()) {
                Some("start") => BracketedPaste::Start,
                Some("end") => BracketedPaste::End,
                _ => BracketedPaste::Continue,
            };
            let mut call = target.call(framed(piece, phase));
            let mut interrupt = None;
            let result = loop {
                tokio::select! {
                    result = &mut call => break result,
                    Some(next) = incoming.recv(), if interrupt.is_none() => match next.kind {
                        Kind::Reply => self.send(&next.data, Kind::Reply),
                        Kind::Text if input::is_interrupt(&next.data) => interrupt = Some(next),
                        _ => later.push_back(next),
                    },
                }
            };
            let is_last = index + 1 == pieces.len();
            if interrupt.is_some() || result.is_err() {
                if !is_last {
                    let end = if bracketed { input::PASTE_END } else { "" };
                    let _ = target.call(framed(end, BracketedPaste::Abort)).await;
                }
                if let Some(interrupt) = interrupt {
                    self.send(&interrupt.data, interrupt.kind);
                } else if let Some(shared) = self.shared.upgrade() {
                    shared.say("Terminal paste interrupted. Paste again when the terminal is ready.");
                }
                return;
            }
        }
    }
}

async fn send(shared: std::sync::Weak<Shared>, place: Place, id: String, mut incoming: mpsc::UnboundedReceiver<Input>) {
    let mut sender = Sender { shared, target: Target { place, id }, pending: FuturesUnordered::new() };
    let mut later = VecDeque::new();
    loop {
        let next = match later.pop_front() {
            Some(next) => next,
            None => tokio::select! {
                next = incoming.recv() => match next {
                    Some(next) => next,
                    None => return,
                },
                Some(result) = sender.pending.next(), if !sender.pending.is_empty() => {
                    sender.report(result);
                    continue;
                }
            },
        };
        if next.kind == Kind::Text && input::pieces(&next.data).len() > 1 {
            sender.send_long(&next.data, &mut incoming, &mut later).await;
        } else {
            sender.send(&next.data, next.kind);
        }
    }
}
