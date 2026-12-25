//! Replays the steps `oracle.mjs` prints through the Rust state and compares both after each one.
#[path = "../../core/src/state/mod.rs"]
#[allow(unused)]
mod state;
mod view;

use rs3_wire::Expanded;
use rs3_wire::generated::{OrchestrationV2ShellStreamItem as ShellItem, OrchestrationV2ThreadHistoryPage as Page, OrchestrationV2ThreadStreamItem as ThreadItem};
use serde_json::{Map, Value, json, value::RawValue};
use state::{HistoryLoad, LoadEnd, LoadTarget, RowChange, ShellState, ThreadState};
use std::{collections::BTreeMap, io::BufRead};

#[derive(serde::Deserialize)]
struct Line<'a> {
    case: String,
    kind: String,
    #[serde(rename = "threadId", default)]
    thread_id: String,
    #[serde(rename = "do", borrow, default)]
    action: Option<Action<'a>>,
    input: Option<Value>,
    request: Option<Value>,
    end: Option<Value>,
    #[serde(borrow)]
    expect: Option<&'a RawValue>,
}

#[derive(serde::Deserialize)]
struct Action<'a> {
    #[serde(default)]
    open: bool,
    #[serde(default)]
    cut: bool,
    #[serde(borrow)]
    items: Option<Vec<&'a RawValue>>,
    load: Option<Value>,
    #[serde(borrow)]
    page: Option<&'a RawValue>,
}

#[derive(serde::Deserialize)]
struct Expect {
    rest: Map<String, Value>,
    set: Option<BTreeMap<String, Change>>,
    #[serde(rename = "sameRows")]
    same_rows: bool,
}

/// A plain value, or the rows of a list that are new.
#[derive(serde::Deserialize)]
struct Change {
    #[serde(default)]
    value: Value,
    #[serde(default)]
    absent: bool,
    length: Option<usize>,
    #[serde(default)]
    at: BTreeMap<usize, Value>,
}

enum Subject {
    Thread(Box<ThreadState>, Option<HistoryLoad>),
    Shell(Box<ShellState>),
}

struct Case {
    subject: Subject,
    /// The original's records, put together from its differences.
    records: Option<Map<String, Value>>,
    generation: (Value, u64),
    /// What a view would show that redraws only what `take_changes` names.
    screen: Vec<Option<u64>>,
    steps: usize,
    shown: Option<Value>,
    lags: bool,
}

#[derive(Default)]
struct Tally {
    cases: usize,
    steps: usize,
    failed: Vec<String>,
    extra_redraws: usize,
    resyncs: usize,
}

/// The first place where the two values differ. Numbers compare by value.
fn first_difference(path: &str, theirs: &Value, ours: &Value) -> Option<String> {
    match (theirs, ours) {
        (Value::Object(a), Value::Object(b)) => a
            .iter()
            .find_map(|(key, value)| match b.get(key) {
                Some(other) => first_difference(&format!("{path}.{key}"), value, other),
                None => Some(format!("{path}.{key}: missing here, theirs {}", short(value))),
            })
            .or_else(|| b.iter().find(|(key, _)| !a.contains_key(*key)).map(|(key, value)| format!("{path}.{key}: only here, {}", short(value)))),
        (Value::Array(a), Value::Array(b)) => a
            .iter()
            .zip(b)
            .enumerate()
            .find_map(|(index, (x, y))| first_difference(&format!("{path}[{index}]"), x, y))
            .or_else(|| (a.len() != b.len()).then(|| format!("{path}: {} entries, theirs {}", b.len(), a.len()))),
        (Value::Number(a), Value::Number(b)) if a.as_f64() == b.as_f64() => None,
        _ if theirs == ours => None,
        _ => Some(format!("{path}: {}, theirs {}", short(ours), short(theirs))),
    }
}

fn short(value: &Value) -> String {
    let text = value.to_string();
    text.chars().take(160).collect()
}

fn describe(end: &LoadEnd) -> Value {
    match end {
        LoadEnd::Loaded => json!({"_tag": "loaded"}),
        LoadEnd::Nothing => json!({"_tag": "noop"}),
        LoadEnd::Busy => json!({"_tag": "busy"}),
        LoadEnd::Failed(message) => json!({"_tag": "error", "message": message}),
        LoadEnd::Resubscribe => json!({"_tag": "resubscribe"}),
    }
}

fn target(load: &Value) -> LoadTarget {
    let text = |key: &str| load[key].as_str().map(str::to_owned);
    if let Some(anchor) = text("work") {
        LoadTarget::Work(anchor)
    } else if let Some(seam) = text("gap") {
        LoadTarget::Gap(seam)
    } else if let Some(id) = text("entry") {
        LoadTarget::Entry { id, run_id: text("runId"), detach: load["detach"] == true }
    } else if load["start"] == true {
        LoadTarget::Start
    } else {
        LoadTarget::Earlier
    }
}

fn read<T: serde::de::DeserializeOwned>(raw: &RawValue) -> Result<T, String> {
    serde_json::from_str(raw.get()).map_err(|error| format!("decode: {error} in {}", raw.get().chars().take(300).collect::<String>()))
}

impl Case {
    fn new(line: &Line) -> Self {
        let subject = match line.kind.as_str() {
            "thread" => Subject::Thread(Box::new(ThreadState::new(&line.thread_id)), None),
            _ => Subject::Shell(Box::default()),
        };
        Self { subject, records: None, generation: (Value::Null, 0), screen: Vec::new(), steps: 0, shown: None, lags: false }
    }

    fn subscribe(&mut self) -> Value {
        let input = match &mut self.subject {
            Subject::Thread(state, _) => serde_json::to_value(state.subscribe()),
            Subject::Shell(state) => serde_json::to_value(state.subscribe(true, false, false)),
        };
        input.unwrap()
    }

    fn step(&mut self, line: &Line, tally: &mut Tally) -> Result<(), String> {
        let action = line.action.as_ref().unwrap();
        let expect = &rs3_wire::from_json::<Expect>(line.expect.unwrap().get()).map_err(|error| format!("bad expectation: {error}"))?;
        self.steps += 1;
        let mut input = None;
        let mut progress = None;
        if action.open {
            input = Some(self.subscribe());
        }
        if action.cut {
            match &mut self.subject {
                Subject::Thread(state, _) => state.disconnected(),
                Subject::Shell(state) => state.disconnected(),
            }
        }
        if let Some(items) = &action.items {
            let gave_up = match &mut self.subject {
                Subject::Thread(state, _) => {
                    let items = items.iter().map(|raw| read::<Expanded<ThreadItem>>(raw).map(|item| item.0)).collect::<Result<_, _>>()?;
                    state.receive(items)
                }
                Subject::Shell(state) => {
                    let items = items.iter().map(|raw| read::<Expanded<ShellItem>>(raw).map(|item| item.0)).collect::<Result<_, _>>()?;
                    state.receive(items)
                }
            };
            if gave_up {
                tally.resyncs += 1;
                input = Some(self.subscribe());
            }
        }
        if let Subject::Thread(state, load) = &mut self.subject {
            if let Some(wanted) = &action.load {
                progress = Some(match state.load_history(target(wanted)) {
                    Ok(started) => {
                        let query = started.request.query().into_iter().collect::<BTreeMap<_, _>>();
                        let query = json!({ "request": query });
                        *load = Some(started);
                        query
                    }
                    Err(end) => json!({ "end": describe(&end) }),
                });
            }
            if let Some(page) = action.page {
                let page = read::<Expanded<Page>>(page)?.0;
                let active = load.as_mut().ok_or("a page without a load")?;
                progress = Some(match state.add_page(active, page) {
                    None => json!({ "request": active.request.query().into_iter().collect::<BTreeMap<_, _>>() }),
                    Some(end) => json!({ "end": describe(&end) }),
                });
            }
        }
        self.compare_sent(line, input, progress)?;
        self.compare_screen(expect, tally)?;
        self.merge(expect)?;
        let is_small = self.screen.len() < 150;
        self.compare_records(expect.set.as_ref().filter(|_| !is_small && self.steps % 50 != 0))?;
        self.compare_rest(expect)
    }

    fn compare_sent(&self, line: &Line, input: Option<Value>, progress: Option<Value>) -> Result<(), String> {
        let mut theirs = line.input.clone();
        // This client takes the socket's snapshot; the original would load it over HTTP.
        if let Some(Value::Object(theirs)) = &mut theirs {
            theirs.remove("httpSnapshotFallback");
        }
        let difference = first_difference("input", &theirs.unwrap_or_default(), &input.unwrap_or_default());
        let theirs = match (&line.request, &line.end) {
            (Some(request), _) => json!({ "request": request }),
            (None, Some(end)) => json!({ "end": end }),
            _ => Value::Null,
        };
        difference.or_else(|| first_difference("load", &theirs, &progress.unwrap_or_default())).map_or(Ok(()), Err)
    }

    /// Redraws only the rows the change list names and checks that nothing else moved.
    fn compare_screen(&mut self, expect: &Expect, tally: &mut Tally) -> Result<(), String> {
        let (changes, rows) = match &mut self.subject {
            Subject::Thread(state, _) => (state.take_changes().rows, view::thread_rows(state)),
            Subject::Shell(state) => (state.take_changes().threads, view::shell_rows(state)),
        };
        if expect.same_rows && !changes.is_empty() {
            tally.extra_redraws += 1;
        }
        for change in changes {
            match change {
                RowChange::Updated(at) => *self.screen.get_mut(at).ok_or("update outside the rows")? = None,
                RowChange::Replaced { at, removed, added } => {
                    if at + removed > self.screen.len() {
                        return Err(format!("replacement outside the rows: {change:?} of {}", self.screen.len()));
                    }
                    self.screen.splice(at..at + removed, (0..added).map(|_| None));
                }
            }
        }
        if self.screen.len() != rows.len() {
            return Err(format!("redraw leaves {} rows, the state has {}", self.screen.len(), rows.len()));
        }
        for (index, (drawn, row)) in self.screen.iter_mut().zip(rows).enumerate() {
            match drawn {
                Some(drawn) if *drawn != row => return Err(format!("row {index} changed without being named")),
                Some(_) => {}
                None => *drawn = Some(row),
            }
        }
        Ok(())
    }

    fn merge(&mut self, expect: &Expect) -> Result<(), String> {
        let Some(set) = &expect.set else {
            self.records = None;
            return Ok(());
        };
        let records = self.records.get_or_insert_default();
        for (key, change) in set {
            if let Some(length) = change.length {
                let rows = records.entry(key.clone()).or_insert_with(|| json!([])).as_array_mut().ok_or("not a list")?;
                rows.resize(length, Value::Null);
                for (index, row) in &change.at {
                    rows[*index] = row.clone();
                }
            } else if change.absent {
                records.remove(key);
            } else {
                records.insert(key.clone(), change.value.clone());
            }
        }
        Ok(())
    }

    /// Compares every record, or for a long thread only the lists the original changed.
    fn compare_records(&self, only: Option<&BTreeMap<String, Change>>) -> Result<(), String> {
        let ours = match &self.subject {
            Subject::Thread(state, _) => view::thread_records(state, |key| only.is_none_or(|only| only.contains_key(key))),
            Subject::Shell(state) => view::shell_records(state),
        };
        let (Some(theirs), Some(ours)) = (&self.records, &ours) else {
            return if self.records.is_some() == ours.is_some() { Ok(()) } else { Err("only one side has records".into()) };
        };
        for (key, value) in theirs {
            if only.is_some_and(|only| !only.contains_key(key)) {
                continue;
            }
            if let Some(difference) = first_difference(key, value, ours.get(key).unwrap_or(&Value::Null)) {
                return Err(difference);
            }
        }
        ours.keys().find(|key| !theirs.contains_key(*key)).map_or(Ok(()), |key| Err(format!("{key}: only here")))
    }

    fn compare_rest(&mut self, expect: &Expect) -> Result<(), String> {
        let (mut ours, generation) = match &self.subject {
            Subject::Thread(state, _) => (view::thread_rest(state), 0),
            Subject::Shell(state) => (view::shell_rest(state), state.generation()),
        };
        let mut theirs = expect.rest.clone();
        // Steps that publish no records leave the original showing an older sequence than its
        // cursor, which the next subscribe input has.
        let shown = theirs.get("sequence").cloned();
        let published_no_records = expect.set.as_ref().is_none_or(BTreeMap::is_empty);
        self.lags = shown.as_ref() != Some(&ours["sequence"]) && shown == self.shown && (published_no_records || self.lags);
        self.shown = shown;
        if self.lags && let Value::Object(ours) = &mut ours {
            ours.remove("sequence");
            theirs.remove("sequence");
        }
        // Generations count per process there; what matters is when they move.
        let generation = (theirs.remove("generation").unwrap_or_default(), generation);
        let moved = (generation.0 != self.generation.0 && self.steps > 1, generation.1 != self.generation.1);
        self.generation = generation;
        if moved.0 != moved.1 {
            return Err(format!("generation moved: {}, theirs {}", moved.1, moved.0));
        }
        first_difference("", &Value::Object(theirs), &ours).map_or(Ok(()), Err)
    }
}

fn main() {
    let mut tally = Tally::default();
    let mut current: Option<(String, Result<Case, ()>)> = None;
    for line in std::io::stdin().lock().split(b'\n') {
        let bytes = line.unwrap();
        let line: Line = match serde_json::from_slice(&bytes) {
            Ok(line) => line,
            Err(error) => panic!("bad oracle line: {error}: {}", String::from_utf8_lossy(&bytes[..bytes.len().min(300)])),
        };
        if current.as_ref().is_none_or(|(name, _)| *name != line.case) {
            tally.cases += 1;
            current = Some((line.case.clone(), Ok(Case::new(&line))));
        }
        let Some((name, slot)) = &mut current else { continue };
        let Ok(case) = slot else { continue };
        let steps = case.steps;
        let result = if line.action.is_some() { case.step(&line, &mut tally) } else { case.compare_records(None) };
        tally.steps += case.steps - steps;
        if let Err(problem) = result {
            tally.failed.push(format!("{name} step {}: {problem}", case.steps));
            *slot = Err(());
        }
    }
    println!(
        "{} cases, {} steps compared, {} resyncs, {} steps with rows redrawn that the original kept",
        tally.cases, tally.steps, tally.resyncs, tally.extra_redraws
    );
    tally.failed.iter().for_each(|problem| println!("FAIL {problem}"));
    println!("{} cases differ", tally.failed.len());
    std::process::exit(i32::from(!tally.failed.is_empty()));
}
