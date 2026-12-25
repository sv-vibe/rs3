//! Puts back what the server leaves out of thread records, and applies streamed text. Ports of
//! `orchestrationV2BoundedSnapshot.ts` and `orchestrationV2DedupedBodies.ts`.
//!
//! A marker (`*_omitted`) that is still set afterwards means the field holds a preview or nothing,
//! and `getTurnItem` has the full body.
use crate::generated::{
    OrchestrationV2Checkpoint, OrchestrationV2ConversationMessage, OrchestrationV2ProjectedTurnItem, OrchestrationV2Subagent,
    OrchestrationV2ThreadHistoryPage, OrchestrationV2ThreadProjection, OrchestrationV2TurnItem, OrchestrationV2TurnItemCheckpointFile,
    Visibility,
};
use std::collections::HashMap;

/// The records that hold the bodies a turn item repeats.
pub trait BodySource {
    fn message_text(&self, id: &str) -> Option<&str>;
    fn checkpoint_files(&self, id: &str) -> Option<&[OrchestrationV2TurnItemCheckpointFile]>;
    fn subagent(&self, id: &str) -> Option<&OrchestrationV2Subagent>;
}

/// For one live event. It repeats a record that was just sent, so the search starts at the newest.
impl BodySource for OrchestrationV2ThreadProjection {
    fn message_text(&self, id: &str) -> Option<&str> {
        self.messages.iter().rfind(|message| message.id == id).map(|message| message.text.as_str())
    }
    fn checkpoint_files(&self, id: &str) -> Option<&[OrchestrationV2TurnItemCheckpointFile]> {
        self.checkpoints.iter().rfind(|checkpoint| checkpoint.id == id).map(|checkpoint| checkpoint.files.as_slice())
    }
    fn subagent(&self, id: &str) -> Option<&OrchestrationV2Subagent> {
        self.subagents.iter().rfind(|subagent| subagent.id == id)
    }
}

struct Index<'a> {
    messages: HashMap<&'a str, &'a str>,
    checkpoints: HashMap<&'a str, &'a [OrchestrationV2TurnItemCheckpointFile]>,
    subagents: HashMap<&'a str, &'a OrchestrationV2Subagent>,
}

impl<'a> Index<'a> {
    fn new(
        messages: &'a [OrchestrationV2ConversationMessage],
        checkpoints: &'a [OrchestrationV2Checkpoint],
        subagents: &'a [OrchestrationV2Subagent],
    ) -> Self {
        Self {
            messages: messages.iter().map(|message| (message.id.as_str(), message.text.as_str())).collect(),
            checkpoints: checkpoints.iter().map(|checkpoint| (checkpoint.id.as_str(), checkpoint.files.as_slice())).collect(),
            subagents: subagents.iter().map(|subagent| (subagent.id.as_str(), subagent)).collect(),
        }
    }
}

impl BodySource for Index<'_> {
    fn message_text(&self, id: &str) -> Option<&str> {
        self.messages.get(id).copied()
    }
    fn checkpoint_files(&self, id: &str) -> Option<&[OrchestrationV2TurnItemCheckpointFile]> {
        self.checkpoints.get(id).copied()
    }
    fn subagent(&self, id: &str) -> Option<&OrchestrationV2Subagent> {
        self.subagents.get(id).copied()
    }
}

/// Call on every decoded thread snapshot before using it. `omits_local_visible` is the snapshot's
/// `turn_items_omit_local_visible`: its local visible rows lead the full `turn_items`.
pub fn restore_snapshot(projection: &mut OrchestrationV2ThreadProjection, omits_local_visible: bool) {
    let OrchestrationV2ThreadProjection { thread, messages, checkpoints, subagents, turn_items, visible_turn_items, .. } = projection;
    let source = Index::new(messages, checkpoints, subagents);
    // Inherited rows belong to another thread, whose records this snapshot lacks.
    let is_local = |row: &OrchestrationV2ProjectedTurnItem| row.visibility == Visibility::Local || row.source_thread_id == thread.id;
    turn_items.iter_mut().for_each(|item| restore_turn_item(item, &source));
    visible_turn_items.iter_mut().filter(|row| is_local(row)).for_each(|row| restore_turn_item(&mut row.item, &source));
    if omits_local_visible {
        let local = visible_turn_items.iter().filter(|row| is_local(row)).map(|row| row.item.clone());
        turn_items.splice(0..0, local);
    }
}

/// Call on every decoded history page before using it.
pub fn restore_history_page(page: &mut OrchestrationV2ThreadHistoryPage) {
    let source = Index::new(page.messages.as_deref().unwrap_or_default(), &[], page.subagents.as_deref().unwrap_or_default());
    page.items.iter_mut().for_each(|row| restore_turn_item(&mut row.item, &source));
}

/// Call on the item of every `turn-item.updated` event, with the projection it applies to.
pub fn restore_turn_item(item: &mut OrchestrationV2TurnItem, source: &impl BodySource) {
    let restore_text = |text: &mut String, omitted: &mut Option<bool>, message_id: &str| {
        if *omitted == Some(true) && let Some(full) = source.message_text(message_id) {
            full.clone_into(text);
            *omitted = None;
        }
    };
    match item {
        OrchestrationV2TurnItem::UserMessage(item) => restore_text(&mut item.text, &mut item.text_omitted, &item.message_id),
        OrchestrationV2TurnItem::AssistantMessage(item) => restore_text(&mut item.text, &mut item.text_omitted, &item.message_id),
        OrchestrationV2TurnItem::Checkpoint(item) if item.files_omitted == Some(true) => {
            let Some(files) = source.checkpoint_files(&item.checkpoint_id) else { return };
            let total = item.files_total.as_ref().map_or(0, |total| total.count);
            if files.is_empty() && total > 0 {
                return;
            }
            item.files = files.to_vec();
            // A record capped for transport is itself only the start of the list.
            if files.len() as i64 >= total {
                item.files_omitted = None;
                item.files_total = None;
            }
        }
        OrchestrationV2TurnItem::Subagent(item) => {
            if (item.prompt_omitted == Some(true) || item.result_omitted == Some(true))
                && let Some(record) = source.subagent(&item.subagent_id)
            {
                restore_prompt(&mut item.prompt, &mut item.prompt_omitted, record);
                restore_result(&mut item.result, &mut item.result_omitted, record);
            }
        }
        _ => {}
    }
}

/// Call on every `subagent.updated` record, with the record it replaces.
pub fn restore_subagent(subagent: &mut OrchestrationV2Subagent, previous: Option<&OrchestrationV2Subagent>) {
    if let Some(previous) = previous {
        restore_prompt(&mut subagent.prompt, &mut subagent.prompt_omitted, previous);
        restore_result(&mut subagent.result, &mut subagent.result_omitted, previous);
    }
}

// The record's own field can be a preview; its marker then carries over.
fn restore_prompt(prompt: &mut String, omitted: &mut Option<bool>, record: &OrchestrationV2Subagent) {
    if *omitted == Some(true) && prompt.is_empty() && !record.prompt.is_empty() {
        record.prompt.clone_into(prompt);
        *omitted = record.prompt_omitted;
    }
}

fn restore_result(result: &mut Option<String>, omitted: &mut Option<bool>, record: &OrchestrationV2Subagent) {
    if *omitted == Some(true) && result.is_none() && record.result.is_some() {
        result.clone_from(&record.result);
        *omitted = record.result_omitted;
    }
}

/// Appends the chunk of a text delta. False leaves the text alone and means the client holds other
/// text than the server assumed: subscribe again for a new snapshot. Offsets count UTF-16 units.
#[must_use]
pub fn append_text(text: &mut String, offset: i64, chunk: &str) -> bool {
    let matches = usize::try_from(offset) == Ok(utf16_len(text));
    if matches {
        crate::push_text(text, chunk);
    }
    matches
}

/// Length as JavaScript counts it. Every UTF-8 lead byte is one unit, a four-byte one is two.
pub fn utf16_len(text: &str) -> usize {
    text.bytes().map(|byte| usize::from(byte & 0xC0 != 0x80) + usize::from(byte >= 0xF0)).sum()
}

/// Whether a settled reasoning item's preview (`text_omitted`) is the start of the text already
/// streamed. If so keep showing the streamed text; if not, the provider corrected it.
pub fn reasoning_preview_matches(preview: &str, text: &str) -> bool {
    let is_space = |c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}';
    let words = |text: &str| text.split(is_space).filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ");
    words(text).starts_with(&words(preview.strip_suffix('…').unwrap_or(preview)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_offsets_count_utf16_units() {
        for text in ["", "abc", "é", "日本", "👍🏽 ok", "a\u{10FFFF}\u{FFFF}"] {
            assert_eq!(utf16_len(text), text.encode_utf16().count(), "{text:?}");
        }
        let mut text = "👍".to_owned();
        assert!(!append_text(&mut text, 4, "!"));
        assert!(append_text(&mut text, 2, "!"));
        assert_eq!(text, "👍!");
    }
}
