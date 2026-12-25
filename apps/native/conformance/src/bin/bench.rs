//! Times single updates on a recorded thread, without decoding and without dropping.
//! usage: bench <recording.jsonl> <subscription>   (for example recordings/history.jsonl ended/plain)
#[path = "../../../core/src/state/mod.rs"]
#[allow(unused)]
mod state;

use rs3_wire::{Expanded, generated::OrchestrationV2ThreadStreamItem as Item};
use serde_json::{Value, json};
use state::{Item as _, LoadTarget, ThreadState};
use std::{hint::black_box, time::{Duration, Instant}};

fn decode(value: &Value) -> Item {
    let text = value.to_string();
    serde_json::from_str::<Expanded<Item>>(&text).unwrap().0
}

fn report(name: &str, mut times: Vec<Duration>) {
    times.sort();
    let at = |share: f64| times[((times.len() - 1) as f64 * share) as usize].as_nanos() as f64 / 1000.0;
    println!("{name:<44} median {:>9.1} us   p99 {:>9.1} us   max {:>9.1} us   ({})", at(0.5), at(0.99), at(1.0), times.len());
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (file, name) = (args.next().unwrap(), args.next().unwrap());
    let (mut outputs, mut pages) = (Vec::new(), Vec::new());
    for line in std::fs::read_to_string(file).unwrap().lines() {
        let line: Value = serde_json::from_str(line).unwrap();
        if line["sub"] != *name {
            continue;
        }
        match line["part"].as_str() {
            Some("Output") => outputs.push(line["value"].clone()),
            Some("Page") => pages.push(line["value"].clone()),
            _ => {}
        }
    }
    let snapshot = outputs.iter().find(|item| item["kind"] == "snapshot").unwrap();
    let thread = snapshot["projection"]["thread"]["id"].as_str().unwrap_or_default().to_owned();
    let marker = json!({ "kind": "synchronized" });

    let mut times = (Vec::new(), Vec::new());
    for _ in 0..20 {
        let text = snapshot.to_string();
        let start = Instant::now();
        let decoded = serde_json::from_str::<Expanded<Item>>(&text).unwrap().0;
        times.0.push(start.elapsed());
        let items = vec![decoded, decode(&marker)];
        let mut state = ThreadState::new(&thread);
        let _ = state.subscribe();
        let start = Instant::now();
        assert!(!state.receive(items));
        times.1.push(start.elapsed());
    }
    report("snapshot, decode", times.0);
    report("snapshot, apply", times.1);

    let mut state = ThreadState::new(&thread);
    let _ = state.subscribe();
    assert!(!state.receive(vec![decode(snapshot), decode(&marker)]));
    println!("{} rows, {} items", state.projection().unwrap().rows.len(), state.projection().unwrap().turn_items.len());
    let mut sequence = state.sequence();
    let mut run = |label: &str, state: &mut ThreadState, count: i64, make: &mut dyn FnMut(i64) -> Value| {
        let mut times = Vec::new();
        for n in 0..count {
            sequence += 1;
            let mut value = make(n);
            value["sequence"] = sequence.into();
            let item = vec![decode(&value)];
            let start = Instant::now();
            let resubscribe = state.receive(item);
            black_box(state.take_changes());
            times.push(start.elapsed());
            assert!(!resubscribe, "{label}: {value}");
        }
        report(label, times);
    };
    let event = |kind: &str, payload: Value| json!({ "kind": "event", "event": { "id": "e", "threadId": thread, "occurredAt": "2027-01-01T00:00:00.000Z", "type": kind, "payload": payload } });

    let live: Vec<_> = outputs.iter().filter(|item| item["kind"] == "event").collect();
    if !live.is_empty() {
        run("recorded events, in order", &mut state, live.len() as i64, &mut |n| live[n as usize].clone());
    }
    let items = if snapshot["projection"]["turnItems"].as_array().is_some_and(|items| !items.is_empty()) { "turnItems" } else { "visibleTurnItems" };
    let last = |kind: &str| {
        let rows = snapshot["projection"][items].as_array().unwrap();
        rows.iter().rev().map(|row| if items == "turnItems" { row } else { &row["item"] }).find(|item| item["type"] == kind).unwrap().clone()
    };
    let mut reply = last("assistant_message");
    let run_record = snapshot["projection"]["runs"].as_array().unwrap().last().unwrap().clone();
    let ordinal = reply["ordinal"].as_i64().unwrap() + 1;
    reply["id"] = "bench-reply".into();
    reply["ordinal"] = ordinal.into();
    reply["messageId"] = "bench-message".into();
    reply["nativeItemRef"] = Value::Null;
    reply["status"] = "running".into();
    reply["streaming"] = true.into();
    for (label, size) in [("text delta, text grows from 0 to 100 kB", 100), ("text delta on a 1 MB text", 1_000_000)] {
        reply["text"] = "x".repeat(size).into();
        run("  (put the text in place)", &mut state, 1, &mut |_| event("turn-item.updated", reply.clone()));
        run(label, &mut state, 5000, &mut |n| {
            json!({ "kind": "text-delta", "occurredAt": "2027-01-01T00:00:00.000Z", "target": "turn-item", "id": "bench-reply", "offset": size as i64 + n * 20, "chunk": "twenty letters here." })
        });
    }
    reply["text"] = "short".into();
    run("turn item changes, last row", &mut state, 2000, &mut |_| event("turn-item.updated", reply.clone()));
    let first = snapshot["projection"][items][0].clone();
    let first = if items == "turnItems" { first } else { first["item"].clone() };
    run("turn item changes, first row", &mut state, 2000, &mut |_| event("turn-item.updated", first.clone()));
    run("new turn item at the end", &mut state, 1000, &mut |n| {
        let mut item = reply.clone();
        item["id"] = format!("bench-{n}").into();
        item["ordinal"] = (ordinal + 1 + n).into();
        event("turn-item.updated", item)
    });
    run("run status changes", &mut state, 1000, &mut |n| {
        let mut run = run_record.clone();
        run["status"] = if n % 2 == 0 { "running" } else { "completed" }.into();
        event("run.updated", run)
    });
    run("run rolled back and restored", &mut state, 200, &mut |n| {
        let mut run = run_record.clone();
        run["status"] = if n % 2 == 0 { "rolled_back" } else { "completed" }.into();
        event("run.updated", run)
    });

    if pages.is_empty() {
        return;
    }
    let mut state = ThreadState::new(&thread);
    let _ = state.subscribe();
    assert!(!state.receive(vec![decode(snapshot), decode(&marker)]));
    let mut times = Vec::new();
    let absent = Value::Null;
    // Work first: opening a fold never needs the rows above it.
    let folds: Vec<_> = state.projection().unwrap().rows.iter().filter(|row| row.item.deferred_work().is_some()).map(|row| row.source_item_id.clone()).collect();
    let targets = folds.into_iter().map(LoadTarget::Work).chain(std::iter::repeat_n(LoadTarget::Earlier, 100));
    for target in targets {
        let Ok(mut load) = state.load_history(target) else { continue };
        loop {
            // The recording kept only the parts of the query that differ between requests.
            let query: std::collections::BTreeMap<_, _> = load.request.query().into_iter().collect();
            let is_answer = |page: &&Value| {
                page["cursor"] == *query["cursor"] && ["view", "throughEntryId"].iter().all(|key| page["query"].get(key).unwrap_or(&absent).as_str() == query.get(key).copied())
            };
            let Some(page) = pages.iter().find(is_answer) else {
                state.cancel_load(&load);
                break;
            };
            let page = serde_json::from_str::<Expanded<_>>(&page["page"].to_string()).unwrap().0;
            let start = Instant::now();
            let end = state.add_page(&mut load, page);
            times.push(start.elapsed());
            if end.is_some() {
                break;
            }
        }
    }
    if times.is_empty() {
        return println!("no recorded page fits");
    }
    report("page of older rows, merge", times);
    println!("{} rows, {} items", state.projection().unwrap().rows.len(), state.projection().unwrap().turn_items.len());
}
