//! What the timeline shows, built from a thread's records: messages, steps grouped and described in
//! words, and folds of finished work. Pure. Ports `apps/web/src/session-logic.ts`, `MessagesTimeline.logic.ts` and
//! `packages/client-runtime/src/work-log`; `conformance/` compares the rows of both.
mod activity;
mod command;
mod detail;
mod entry;
mod folds;
mod rows;
mod thought;
mod timeline;
mod tools;
mod turns;

pub use detail::{Block, WebResult, blocks, has_detail, needs_fetch, output};
pub use entry::{Entry, Status, Tone, compaction_tokens, one_line, workspace_path};
pub use rows::{Agents, Disclosure, Image, Kind, Line, rows};
pub use thought::{plain, preview};
pub use timeline::{Attribution, Delivery, Folds, ToolCallVisibility, attribution, delivery, elapsed, is_live, millis};

use super::projection::Projection;
use rs3_wire::generated::OrchestrationV2TurnItem as TurnItem;
use std::{collections::HashMap, sync::Arc};

/// The described steps of a thread, kept while their items do not change.
#[derive(Default)]
pub struct Entries(HashMap<String, Arc<Entry>>);

impl Entries {
    fn get(&mut self, row: &super::projection::Row) -> Arc<Entry> {
        let known = self.0.get(&row.source_item_id).filter(|entry| Arc::ptr_eq(&entry.item, &row.item) && entry.source_thread == row.source_thread_id);
        if let Some(entry) = known {
            return entry.clone();
        }
        let entry = Arc::new(Entry::new(row.item.clone(), &row.source_item_id, &row.source_thread_id));
        self.0.insert(row.source_item_id.clone(), entry.clone());
        entry
    }

    /// The entry of a thought that is over though its item still runs.
    fn settled(&mut self, entry: &Arc<Entry>) -> Arc<Entry> {
        let known = self.0.get(&entry.source_item).filter(|known| Arc::ptr_eq(&known.item, &entry.item) && known.status == Some(Status::Completed));
        if let Some(known) = known {
            return known.clone();
        }
        let mut settled = Entry::new(entry.item.clone(), &entry.source_item, &entry.source_thread);
        settled.status = Some(Status::Completed);
        let settled = Arc::new(settled);
        self.0.insert(entry.source_item.clone(), settled.clone());
        settled
    }

    /// Forgets the steps that are gone.
    fn trim(&mut self, projection: &Projection) {
        if self.0.len() > projection.rows.len() * 2 + 64 {
            let held: std::collections::HashSet<&str> = projection.rows.iter().map(|row| row.source_item_id.as_str()).collect();
            self.0.retain(|id, _| held.contains(id.as_str()));
        }
    }
}

fn is_steer(item: &TurnItem) -> bool {
    use rs3_wire::generated::OrchestrationV2UserMessageInputIntent as Intent;
    matches!(item, TurnItem::UserMessage(message) if matches!(message.input_intent, Intent::Steer | Intent::PromotedQueuedToSteer))
}
