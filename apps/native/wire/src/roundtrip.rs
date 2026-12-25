//! Replays recorded server traffic through the generated types and prints what they lose or change.
//! usage: roundtrip <session.jsonl>, one `{tag, part, value}` per line. A line can also carry the
//! `plain` form its compact `value` has to expand to.
#[path = "roundtrip_methods.rs"]
#[rustfmt::skip]
mod roundtrip_methods;

use rs3_wire::{Rpc, generated::OrchestrationV2ThreadProjection, restore_history_page, restore_snapshot};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json, value::RawValue};
use std::{
    collections::{BTreeMap, HashMap},
    time::{Duration, Instant},
};

type Outcome = Result<(Value, Duration), String>;

fn run<M: Rpc>(part: &str, body: &str) -> Outcome
where
    M::Input: DeserializeOwned,
    M::Output: Serialize,
    M::Error: Serialize,
{
    match part {
        "Input" => decode::<M::Input>(body),
        "Output" => decode::<M::Output>(body),
        _ => decode::<M::Error>(body),
    }
}

fn decode<T: Serialize + DeserializeOwned>(body: &str) -> Outcome {
    let start = Instant::now();
    let typed: T = serde_json::from_str(body).map_err(|e| e.to_string())?;
    let spent = start.elapsed();
    Ok((serde_json::to_value(&typed).map_err(|e| e.to_string())?, spent))
}

/// What a client holds after also putting back omitted items and bodies.
fn restored(tag: &str, mut value: Value) -> Value {
    if tag == "OrchestrationV2ThreadHistoryPage" {
        let mut page = serde_json::from_value(value).expect("a history page");
        restore_history_page(&mut page);
        return json!(page);
    }
    if value.get("projection").is_some() {
        let omits = value.as_object_mut().and_then(|object| object.remove("turnItemsOmitLocalVisible"));
        let mut projection = serde_json::from_value(value["projection"].take()).expect("a projection");
        restore_snapshot(&mut projection, omits == Some(json!(true)));
        value["projection"] = json!(projection);
    }
    value
}

fn diff(path: &str, a: &Value, b: &Value, out: &mut Vec<String>) {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for (k, v) in x {
                match y.get(k) {
                    Some(w) => diff(&format!("{path}.{k}"), v, w, out),
                    None => out.push(format!("lost {path}.{k}")),
                }
            }
            out.extend(y.keys().filter(|k| !x.contains_key(*k)).map(|k| format!("added {path}.{k}")));
        }
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => {
            x.iter().zip(y).for_each(|(v, w)| diff(&format!("{path}[]"), v, w, out));
        }
        (Value::Number(x), Value::Number(y)) if x.as_f64() == y.as_f64() => {}
        _ if a == b => {}
        _ => out.push(format!("changed {path}")),
    }
}

#[derive(serde::Deserialize)]
struct Line<'a> {
    tag: String,
    part: String,
    #[serde(borrow)]
    value: &'a RawValue,
    #[serde(borrow)]
    plain: Option<&'a RawValue>,
}

fn main() {
    let path = std::env::args().nth(1).expect("usage: roundtrip <session.jsonl>");
    let file = std::fs::read_to_string(path).expect("readable file");
    let (mut same, mut total, mut bytes, mut spent, mut slowest) = (0, 0, 0, Duration::ZERO, (Duration::ZERO, 0));
    let mut problems: BTreeMap<String, usize> = BTreeMap::new();
    let mut threads: HashMap<String, Vec<(bool, OrchestrationV2ThreadProjection)>> = HashMap::new();
    for line in file.lines() {
        let line: Line = serde_json::from_str(line).expect("a recorded line");
        let body = line.value.get();
        let sent: Value = serde_json::from_str(body).expect("JSON");
        let mut found = vec![];
        match roundtrip_methods::run(&line.tag, &line.part, body) {
            Err(e) => found.push(format!("decode: {}", e.split(" at line").next().unwrap_or(&e))),
            Ok((back, took)) => {
                spent += took;
                slowest = slowest.max((took, body.len()));
                // An expanded value differs from what was sent, so it needs another yardstick.
                match line.plain {
                    Some(plain) => {
                        let plain: Value = serde_json::from_str(plain.get()).expect("JSON");
                        diff("", &plain, &restored(&line.tag, back.clone()), &mut found);
                    }
                    None if sent.get("ids").is_some() => {}
                    None => diff("", &sent, &back, &mut found),
                }
                if line.plain.is_none() && back["kind"] == "snapshot" && back.get("projection").is_some() {
                    let projection: OrchestrationV2ThreadProjection =
                        serde_json::from_value(restored(&line.tag, back)["projection"].take()).expect("a projection");
                    threads.entry(projection.thread.id.clone()).or_default().push((sent.get("ids").is_some(), projection));
                }
            }
        }
        total += 1;
        bytes += body.len();
        same += usize::from(found.is_empty());
        for f in found {
            *problems.entry(format!("{} {}: {f}", line.tag, line.part)).or_default() += 1;
        }
    }
    println!("{same} of {total} records survive, {bytes} bytes, decoded in {spent:?}, slowest {:?} for {} bytes", slowest.0, slowest.1);
    for (problem, count) in problems {
        println!("{count:5} {problem}");
    }
    for (id, snapshots) in threads {
        let find = |compact| snapshots.iter().find(|(is_compact, _)| *is_compact == compact).map(|(_, projection)| projection);
        if let (Some(plain), Some(compact)) = (find(false), find(true)) {
            compare(&id, plain, compact);
        }
    }
}

/// The compact subscription also asks for shorter bodies and a smaller window. Everything else has
/// to match the plain one, record by record.
fn compare(thread: &str, plain: &OrchestrationV2ThreadProjection, compact: &OrchestrationV2ThreadProjection) {
    let json = |projection| serde_json::to_value(projection).expect("JSON");
    let (plain, compact) = (json(plain), json(compact));
    println!("thread {thread}, compact against plain:");
    for (field, value) in compact.as_object().expect("a projection") {
        let mut found = BTreeMap::<String, usize>::new();
        let Some(records) = value.as_array() else {
            let mut changes = vec![];
            diff("", &plain[field], value, &mut changes);
            println!("  {field}: {changes:?}");
            continue;
        };
        let key = |record: &Value| record.get("sourceItemId").or_else(|| record.get("id")).map(Value::to_string);
        let known: HashMap<_, _> = plain[field].as_array().into_iter().flatten().map(|record| (key(record), record)).collect();
        let mut identical = 0;
        for record in records {
            let mut changes = vec![];
            match known.get(&key(record)) {
                Some(twin) => diff("", twin, record, &mut changes),
                None => changes.push("not in the plain one".into()),
            }
            identical += usize::from(changes.is_empty());
            changes.into_iter().for_each(|change| *found.entry(change).or_default() += 1);
        }
        println!("  {field}: {identical} of {} identical, plain has {} {found:?}", records.len(), known.len());
    }
}
