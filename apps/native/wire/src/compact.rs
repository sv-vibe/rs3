//! The compact wire forms JSON Schema cannot express: interned ids and shell rows without their
//! default fields. Ports of `orchestrationV2IdTable.ts` and `orchestrationV2ShellWire.ts`.
use crate::generated::*;
use crate::from_json;
use crate::support::{Deserialize, Deserializer, Value};
use serde::de::{DeserializeOwned, Error as _};
use serde_json::{Map, json, value::RawValue};

type Object = Map<String, Value>;

/// A value that may arrive compact. Decoding expands it, so `.0` always has the plain form.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(transparent)]
pub struct Expanded<T>(pub T);

/// Undoes a type's compact form on the parsed JSON.
pub trait CompactWire {
    fn expand(value: &mut Object);
}

impl<'de, T: CompactWire + DeserializeOwned> Deserialize<'de> for Expanded<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let sent = Box::<RawValue>::deserialize(d)?;
        let mut value = from_json(sent.get()).map_err(D::Error::custom)?;
        if let Value::Object(object) = &mut value {
            T::expand(object);
        }
        serde_json::from_value(value).map(Self).map_err(D::Error::custom)
    }
}

impl CompactWire for OrchestrationV2ThreadStreamItem {
    fn expand(value: &mut Object) {
        expand_ids(value, Some("projection"));
    }
}

impl CompactWire for OrchestrationV2ThreadBoundedSnapshot {
    fn expand(value: &mut Object) {
        expand_ids(value, Some("projection"));
    }
}

impl CompactWire for OrchestrationV2ThreadHistoryPage {
    fn expand(value: &mut Object) {
        expand_ids(value, None);
    }
}

impl CompactWire for OrchestrationV2ShellStreamItem {
    fn expand(value: &mut Object) {
        match value.get("kind").and_then(Value::as_str) {
            Some("snapshot") => expand_shell_snapshot(value, Some("snapshot"), &["projects", "threads", "archivedThreads"]),
            Some("thread.updated") => expand_shell_row(value, "thread", expand_thread),
            Some("project.updated") => expand_shell_row(value, "project", expand_project),
            _ => {}
        }
    }
}

impl CompactWire for OrchestrationV2ShellHttpSnapshot {
    fn expand(value: &mut Object) {
        expand_shell_snapshot(value, None, &["projects", "threads", "archivedThreads"]);
    }
}

impl CompactWire for OrchestrationV2ArchivedShellSnapshot {
    fn expand(value: &mut Object) {
        expand_shell_snapshot(value, None, &["projects", "threads"]);
    }
}

impl CompactWire for OrchestrationV2ThreadFamily {
    fn expand(value: &mut Object) {
        expand_shell_snapshot(value, None, &["threads"]);
    }
}

impl CompactWire for OrchestrationV2OlderSettledThreadsPage {
    fn expand(value: &mut Object) {
        expand_shell_snapshot(value, None, &["threads", "counts"]);
    }
}

fn take_ids(value: &mut Object) -> Option<Vec<Value>> {
    if !value.get("ids")?.is_array() {
        return None;
    }
    match value.remove("ids") {
        Some(Value::Array(ids)) => Some(ids),
        _ => None,
    }
}

/// The object that holds the records: the value itself, or one of its fields.
fn container<'a>(value: &'a mut Object, key: Option<&str>) -> Option<&'a mut Object> {
    match key {
        Some(key) => value.get_mut(key)?.as_object_mut(),
        None => Some(value),
    }
}

/// An index the table lacks stays a number, which then fails to decode as an id.
fn look_up(value: &mut Value, ids: &[Value]) {
    if let Some(id) = value.as_u64().and_then(|index| ids.get(index as usize)) {
        *value = id.clone();
    }
}

// ---- ids of thread records

fn expand_ids(value: &mut Object, key: Option<&str>) {
    let Some(ids) = take_ids(value) else { return };
    for records in container(value, key).into_iter().flat_map(Map::values_mut) {
        match records {
            Value::Array(records) => records.iter_mut().filter_map(Value::as_object_mut).for_each(|record| expand_record(record, &ids)),
            Value::Object(record) => expand_record(record, &ids),
            _ => {}
        }
    }
}

fn expand_record(record: &mut Object, ids: &[Value]) {
    for (key, value) in record {
        match value {
            Value::Number(_) if key == "id" || key.ends_with("Id") => look_up(value, ids),
            Value::Array(items) if key.ends_with("Ids") => items.iter_mut().for_each(|item| look_up(item, ids)),
            Value::Object(item) if key == "item" => expand_record(item, ids),
            _ => {}
        }
    }
}

// ---- shell rows

/// What a missing field of a compact shell row stands for.
pub enum ShellDefault {
    Null,
    EmptyArray,
    Text(&'static str),
    Bool(bool),
    Int(i64),
}

fn fill(row: &mut Object, key: &str, value: impl FnOnce() -> Value) {
    if !row.contains_key(key) {
        row.insert(key.to_owned(), value());
    }
}

fn fill_defaults(row: &mut Object, defaults: &[(&str, ShellDefault)]) {
    for (key, default) in defaults {
        fill(row, key, || match default {
            ShellDefault::Null => Value::Null,
            ShellDefault::EmptyArray => json!([]),
            ShellDefault::Text(text) => json!(text),
            ShellDefault::Bool(flag) => json!(flag),
            ShellDefault::Int(number) => json!(number),
        });
    }
}

fn copy_missing(row: &mut Object, key: &str, source: Option<Value>) {
    if let Some(value) = source {
        fill(row, key, || value);
    }
}

fn expand_thread(row: &mut Object) {
    fill_defaults(row, THREAD_SHELL_DEFAULTS);
    let text = |value: Option<&Value>| value.filter(|value| value.is_string()).cloned();
    copy_missing(row, "providerInstanceId", text(row.get("modelSelection").and_then(|selection| selection.get("instanceId"))));
    copy_missing(row, "visibleItemCount", row.get("itemCount").filter(|count| count.is_number()).cloned());
    copy_missing(row, "updatedAt", text(row.get("settledAt")).or_else(|| text(row.get("createdAt"))));
    let id = text(row.get("id"));
    if id.is_some() {
        fill(row, "lineage", || json!({}));
    }
    if let Some(lineage) = row.get_mut("lineage").and_then(Value::as_object_mut) {
        fill(lineage, "parentThreadId", || Value::Null);
        fill(lineage, "relationshipToParent", || Value::Null);
        copy_missing(lineage, "rootThreadId", id);
    }
}

fn expand_project(row: &mut Object) {
    fill_defaults(row, PROJECT_SHELL_DEFAULTS);
    copy_missing(row, "updatedAt", row.get("createdAt").filter(|at| at.is_string()).cloned());
}

fn expand_shell_row(value: &mut Object, key: &str, expand: fn(&mut Object)) {
    if value.remove("compactShell") != Some(Value::Bool(true)) {
        return;
    }
    if let Some(row) = container(value, Some(key)) {
        expand(row);
    }
}

fn rows<'a>(container: &'a mut Object, key: &str) -> impl Iterator<Item = &'a mut Object> {
    container.get_mut(key).and_then(Value::as_array_mut).into_iter().flatten().filter_map(Value::as_object_mut)
}

fn expand_shell_snapshot(value: &mut Object, key: Option<&str>, lists: &[&str]) {
    let ids = take_ids(value);
    let compact = value.remove("compactShell") == Some(Value::Bool(true));
    let Some(snapshot) = container(value, key) else { return };
    if let Some(ids) = ids {
        expand_shell_ids(snapshot, &ids);
    }
    if compact {
        for list in lists {
            fill(snapshot, list, || json!([]));
        }
        rows(snapshot, "projects").for_each(expand_project);
        for threads in ["threads", "archivedThreads"] {
            rows(snapshot, threads).for_each(expand_thread);
        }
    }
}

const PROJECT_IDS: &[&str] = &["id", "workspaceRoot"];
const THREAD_IDS: &[&str] =
    &["id", "projectId", "providerInstanceId", "branch", "worktreePath", "activeProviderThreadId", "latestRunId", "activeRunId"];

fn expand_shell_ids(snapshot: &mut Object, ids: &[Value]) {
    let look_up_in = |row: &mut Object, keys: &[&str]| {
        for key in keys {
            if let Some(value) = row.get_mut(*key) {
                look_up(value, ids);
            }
        }
    };
    let look_up_inside = |row: &mut Object, field: &str, keys: &[&str]| {
        if let Some(inner) = container(row, Some(field)) {
            look_up_in(inner, keys);
        }
    };
    for project in rows(snapshot, "projects") {
        look_up_in(project, PROJECT_IDS);
        look_up_inside(project, "defaultModelSelection", &["instanceId", "model"]);
    }
    for list in ["threads", "archivedThreads"] {
        for thread in rows(snapshot, list) {
            look_up_in(thread, THREAD_IDS);
            look_up_inside(thread, "modelSelection", &["instanceId", "model"]);
            look_up_inside(thread, "lineage", &["parentThreadId", "rootThreadId"]);
            if let Some(history) = thread.get_mut("providerInstanceHistory").and_then(Value::as_array_mut) {
                history.iter_mut().for_each(|entry| look_up(entry, ids));
            }
        }
    }
    if let Some(older) = container(snapshot, Some("olderSettled")) {
        rows(older, "counts").for_each(|count| look_up_in(count, &["projectId"]));
    }
    rows(snapshot, "counts").for_each(|count| look_up_in(count, &["projectId"]));
}
