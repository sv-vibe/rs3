//! What the generated types promise about building requests and about servers of another version.
use rs3_wire::{Expanded, Lenient, Rpc, generated::*, methods};
use serde_json::{from_value, json, to_value};

#[test]
fn requests_fill_in_their_fixed_fields() {
    let mut input = OrchestrationV2SubscribeThreadInput::new("t1");
    input.accept_compact_ids = Some(true);
    assert_eq!(to_value(input).unwrap(), json!({ "threadId": "t1", "acceptCompactIds": true }));

    let command: <methods::OrchestrationDispatchCommand as Rpc>::Input =
        OrchestrationV2CommandThreadArchive { command_id: "c1".into(), thread_id: "t1".into() }.into();
    assert_eq!(to_value(command).unwrap(), json!({ "type": "thread.archive", "commandId": "c1", "threadId": "t1" }));

    let visit = OrchestrationV2CommandThreadVisit {
        opened: Some(true),
        ..OrchestrationV2CommandThreadVisitRequired { thread_id: "t1".into(), command_id: "c1".into(), visited_at: "now".into() }.into()
    };
    let sent = json!({ "type": "thread.visit", "commandId": "c1", "threadId": "t1", "visitedAt": "now", "opened": true });
    assert_eq!(to_value(visit).unwrap(), sent);

    let clear = ClientServerSettingsPatch { fallback_model_selection: Some(None), ..Default::default() };
    assert_eq!(to_value(clear).unwrap(), json!({ "fallbackModelSelection": null }));
}

#[test]
fn newer_servers_decode() {
    let item = |event| from_value::<Expanded<OrchestrationV2ThreadStreamItem>>(json!({ "event": event, "sequence": 7, "kind": "event", "extra": 1 }));

    let OrchestrationV2ThreadStreamItem::Event(unknown) = item(json!({ "type": "thread.teleported", "payload": 1 })).unwrap().0 else {
        panic!("an event")
    };
    assert_eq!(unknown.sequence, 7);
    assert_eq!(unknown.event, OrchestrationV2DomainEvent::Unknown(json!({ "type": "thread.teleported", "payload": 1 })));

    let frame: OrchestrationV2CommandOutputFrame =
        from_value(json!({ "kind": "rewind", "text": "", "truncated": false, "running": true })).unwrap();
    assert_eq!(frame.kind.as_str(), "rewind");

    // A known event with a broken body must not pass for an unknown one.
    let error = item(json!({ "type": "thread.created", "payload": {} })).unwrap_err().to_string();
    assert!(error.contains("thread.created"), "{error}");
}

#[test]
fn lists_leave_out_elements_they_cannot_read() {
    let skills: Lenient<String> = from_value(json!(["a", { "name": "b" }, "c"])).unwrap();
    assert_eq!(skills.0, ["a", "c"]);
}

#[test]
fn decoding_fills_in_what_the_contract_fills_in() {
    let settings: ServerSettings = from_value(json!({ "defaultThreadEnvMode": "orbit", "hiddenThreadTags": ["a", 1], "worktreeSubmodules": "none" })).unwrap();
    assert_eq!(settings.default_thread_env_mode, Some(None));
    assert_eq!(settings.hidden_thread_tags.unwrap().0, ["a"]);
    assert_eq!(settings.worktree_submodules, Some(Some(WorktreeSubmodules::None)));
    assert_eq!(settings.storage_cleanup.unwrap().worktree_keep_when, Some(WorktreeKeepWhen::UncommittedChanges));

    let selection: ModelSelection = from_value(json!({ "model": "m", "options": { "effort": " high ", "fast": true, "old": 1 } })).unwrap();
    assert_eq!(to_value(selection.options).unwrap(), json!([{ "id": "effort", "value": "high" }, { "id": "fast", "value": true }]));

    let source = |value| to_value(from_value::<OrchestrationV2NotificationSource>(value).unwrap()).unwrap();
    assert_eq!(source(json!({ "kind": "background_task", "work": "subagent", "childThreadId": "t" })), json!({ "kind": "subagent", "childThreadId": "t" }));
    assert_eq!(source(json!({ "kind": "background_task" })), json!({ "kind": "background_task" }));
    assert_eq!(source(json!({ "kind": "background_command", "commandCount": 2 })), json!({ "kind": "command", "commandCount": 2 }));
}
