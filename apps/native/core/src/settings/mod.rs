//! What the settings pages decide without a server: defaults, inheritance, what a change writes
//! where, and search. Settings are plain JSON, so a field this build does not know survives an edit.
//!
//! Ports `apps/web/src/components/settings/{scopedSettings,settingsScope,settingsSearch}.ts` and
//! the parts of `packages/shared` they use. `core/gen/check.sh` compares both.
pub mod background;
pub mod config;
pub mod contract;
pub mod keys;
pub mod nodes;
pub mod patch;
pub mod project;
pub mod qr;
pub mod scope;
pub mod scoped;
pub mod search;
#[cfg(test)]
mod tests;

use serde_json::{Map, Value};

pub use contract::contract;

pub type Object = Map<String, Value>;

/// A missing field counts as null, as in the contract.
pub fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Object(a), Value::Object(b)) => {
            let holds = |a: &Object, b: &Object| a.iter().all(|(key, value)| same(value, b.get(key).unwrap_or(&Value::Null)));
            holds(a, b) && holds(b, a)
        }
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b)),
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        _ => a == b,
    }
}

pub fn object(value: &Value) -> Object {
    value.as_object().cloned().unwrap_or_default()
}
