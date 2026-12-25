//! Older forms of values, turned into the current ones as the contract's decoder does.
use crate::generated::{
    OrchestrationV2NotificationSource as Source, OrchestrationV2NotificationSourceCommand as Command, OrchestrationV2NotificationSourceSubagent as Subagent,
    Work,
};

pub(crate) fn notification_source(source: Source) -> Source {
    match source {
        Source::BackgroundTask(task) if task.work == Some(Work::Subagent) => Subagent { child_thread_id: task.child_thread_id }.into(),
        Source::BackgroundCommand(command) => Command { command_count: command.command_count }.into(),
        source => source,
    }
}
