// Events the recordings lack, built from recorded ones, and random mixes of recorded events.
const clone = (value) => structuredClone(value);
const at = (n) => new Date(Date.UTC(2027, 0, 1) + n * 1000).toISOString();

/** Every record a recorded thread had, newest version last. */
function collect(first, events) {
  const p = clone(first.projection);
  const lists = { "run.": "runs", "run-attempt.": "attempts", "node.": "nodes", "message.": "messages", "turn-item.": "turnItems", "checkpoint.captured": "checkpoints", "provider-thread.": "providerThreads", "provider-turn.": "providerTurns", "subagent.": "subagents" };
  const local = p.visibleTurnItems.filter((row) => row.visibility === "local").map((row) => row.item);
  const records = Object.fromEntries(Object.values(lists).map((key) => [key, new Map((key === "turnItems" ? [...local, ...p[key]] : p[key]).map((r) => [r.id, r]))]));
  let thread = p.thread;
  for (const { event } of events) {
    if (!event) continue;
    if (event.type.startsWith("thread.") && event.payload.projectId) thread = event.payload;
    const key = Object.entries(lists).find(([prefix]) => event.type.startsWith(prefix))?.[1];
    if (key && event.payload.id) records[key].set(event.payload.id, event.payload);
  }
  return { thread, ...Object.fromEntries(Object.entries(records).map(([key, map]) => [key, [...map.values()]])) };
}

function eventMaker(threadId, start) {
  let sequence = start;
  const event = (type, payload, extra = {}) => ({ kind: "event", sequence: ++sequence, event: { id: `made-${sequence}`, threadId, occurredAt: at(sequence), type, payload: clone(payload), ...extra } });
  const delta = (fields) => ({ kind: "text-delta", sequence: ++sequence, occurredAt: at(sequence), ...fields });
  return { event, delta };
}

/** The unrecorded kinds and the known traps, one after the other. */
export function madeEvents(first, events) {
  const held = collect(first, events);
  const { thread } = held;
  const { event, delta } = eventMaker(thread.id, Math.max(first.snapshotSequence, ...events.map((e) => e.sequence)));
  const run = held.runs.at(-1) ?? { id: "run-x", threadId: thread.id, ordinal: 1, status: "running", providerInstanceId: "opencode", modelSelection: thread.modelSelection, providerThreadId: null, userMessageId: "m", rootNodeId: "n", activeAttemptId: null, requestedAt: at(0), startedAt: at(0), completedAt: null, checkpointId: null, contextHandoffId: null };
  const top = Math.max(0, ...held.turnItems.map((item) => item.ordinal)) + 10;
  const base = { threadId: thread.id, runId: run.id, nodeId: null, providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null, status: "running", title: null, startedAt: at(1), completedAt: null, updatedAt: at(1) };
  const item = (id, ordinal, fields) => event("turn-item.updated", { ...base, id, ordinal, ...fields });
  const reasoning = (id, ordinal, text = "", fields = {}) => item(id, ordinal, { type: "reasoning", text, streaming: true, ...fields });
  const message = (id, fields) => event("message.updated", { id, threadId: thread.id, runId: run.id, nodeId: null, role: "assistant", text: "", attachments: [], streaming: true, createdBy: "agent", creationSource: "provider", createdAt: at(1), updatedAt: at(1), ...fields });
  const user = (id, ordinal, fields) => item(id, ordinal, { type: "user_message", messageId: `m-${id}`, inputIntent: "turn_start", text: "hi", attachments: [], createdBy: "user", creationSource: "web", status: "completed", ...fields });
  const extraRun = (id, status, fields = {}) => event("run.updated", { ...run, id, ordinal: run.ordinal + 1, status, startedAt: null, completedAt: null, userMessageId: `m-${id}`, ...fields });
  const attempt = (id, runId, status) => event("run-attempt.updated", { id, runId, attemptOrdinal: 1, providerInstanceId: "opencode", providerThreadId: "pt", providerTurnId: null, rootNodeId: `root-${id}`, reason: "initial", status, startedAt: null, completedAt: null });
  const subagent = (fields) => ({ id: "agent-1", threadId: thread.id, runId: run.id, parentNodeId: "n", origin: "provider_native", createdBy: "agent", driver: "opencode", providerInstanceId: "opencode", providerThreadId: null, childThreadId: null, nativeTaskRef: null, prompt: "Look", title: null, model: null, status: "running", result: null, startedAt: at(1), completedAt: null, updatedAt: at(1), ...fields });
  const agentItem = (fields) => item("agent-item", top + 60, { type: "subagent", subagentId: "agent-1", origin: "provider_native", driver: "opencode", providerInstanceId: "opencode", childThreadId: null, prompt: "", promptOmitted: true, result: null, ...fields });
  const file = (path) => ({ path, kind: "modified", additions: 1, deletions: 0 });
  const checkpoint = { id: "cp-1", threadId: thread.id, scopeId: "s", runId: run.id, nodeId: "n", parentCheckpointId: null, appRunOrdinal: 1, ordinalWithinScope: 1, ref: "refs/x", status: "ready", files: [file("a"), file("b")], capturedAt: at(1) };
  const checkpointItem = (id, fields) => item(id, top + 61, { type: "checkpoint", checkpointId: "cp-1", scopeId: "s", files: [], status: "completed", filesOmitted: true, ...fields });
  const plan = { id: "plan-1", threadId: thread.id, runId: run.id, nodeId: "n" };
  const list = [
    event("thread.created", { ...thread, title: "Created again" }), event("thread.guest-share-updated", { ...thread, title: "Shared" }), event("thread.visited", { ...thread, lastVisitedAt: at(5) }),
    event("thread.visit-recorded", { lastVisitedAt: at(6) }), event("thread.visit-recorded", { lastVisitedAt: null, opens: null }),
    event("future.thing", { any: 1 }), item("future-item", top, { type: "hologram" }), event("thread.archived", { ...thread, id: "other" }, { threadId: "other" }),
    event("run.created", { ...run, status: "running", completedAt: null, startedAt: at(1) }),
    event("run.output-submitted", { runId: run.id, output: { value: { ok: true }, submittedAt: at(7) } }), event("run.updated", { ...run, status: "running", completedAt: null, startedAt: at(1) }),
    event("run.background-work-cancelled", { runId: run.id, restartCancelledBackgroundWork: [] }),
    // Streaming in UTF-16 units, then a preview that matches and one that does not.
    reasoning("think", top + 1), delta({ target: "turn-item", id: "think", offset: 0, chunk: "Идея 🤔 " }), delta({ target: "turn-item", id: "think", offset: 8, chunk: "👩‍👩‍👧\u00a0ok" }), delta({ target: "turn-item", id: "think", offset: 19, chunk: "!", updatedAt: at(9) }),
    reasoning("think", top + 1, "Идея 🤔 👩‍👩‍👧 ok…", { streaming: false, status: "completed", textOmitted: true }), reasoning("think", top + 1, "Another idea…", { streaming: false, status: "completed", textOmitted: true }),
    message("say"), item("say-item", top + 2, { type: "assistant_message", messageId: "say", text: "", streaming: true }),
    delta({ target: "message", id: "say", mirrorItemId: "say-item", offset: 0, chunk: "Hello 🎉" }), delta({ target: "message", id: "say", mirrorItemId: "say-item", offset: 8, chunk: "!", done: true, updatedAt: at(10), mirrorUpdatedAt: at(11) }),
    item("say-item", top + 2, { type: "assistant_message", messageId: "say", text: "", textOmitted: true, streaming: false, status: "completed" }),
    event("plan.updated", { ...plan, kind: "proposed_plan", status: "draft", markdown: "" }), item("plan-item", top + 3, { type: "proposed_plan", planId: "plan-1", markdown: "", streaming: true }),
    delta({ target: "plan", id: "plan-1", mirrorItemId: "plan-item", offset: 0, chunk: "# План 🎯" }), delta({ target: "plan", id: "plan-1", mirrorItemId: "plan-item", offset: 9, chunk: "\n1. Go", mirrorUpdatedAt: at(12) }),
    event("plan.updated", { ...plan, id: "todo-1", kind: "todo_list", status: "active", steps: [{ id: "s1", text: "One", status: "running" }] }), item("todo-item", top + 4, { type: "todo_list", planId: "todo-1", steps: [{ id: "s1", text: "One", status: "running" }] }),
    // One ordinal, so the ids decide the order.
    ...["b:2", "a_1", "B:1", "a-1", "A:1", "a:10", "a:9", "ab", "a.b", "a%3A"].map((id) => reasoning(id, top + 5, id)),
    reasoning("a:9", top + 7, "moved down"), reasoning("ab", Math.max(0, top - 9), "moved up"), reasoning("early", 0, "before everything", { runId: null }),
    // Queued, delivered, cancelled and rewound runs.
    extraRun("q1", "queued"), user("q1-item", top + 20, { runId: "q1", inputIntent: "queued_turn" }), extraRun("q1", "running", { startedAt: at(20) }), user("q1-item", top + 20, { runId: "q1", inputIntent: "queued_turn", text: "edited" }),
    extraRun("q2", "queued"), user("q2-item", top + 21, { runId: "q2", inputIntent: "queued_turn" }), extraRun("q2", "cancelled"), extraRun("q1", "rolled_back"), reasoning("q1-late", top + 22, "late", { runId: "q1" }), extraRun("q1", "completed", { startedAt: at(20) }),
    // A stop shows only with its request.
    extraRun("r1", "interrupted", { startedAt: at(21) }), attempt("a1", "r1", "superseded"), item("stop-result", top + 30, { type: "run_interrupt_result", runId: "r1", nodeId: "root-a1", message: "Stopped", status: "completed" }),
    item("stop", top + 29, { type: "run_interrupt_request", runId: "r1", message: "Stop" }), item("stop", top + 29, { type: "run_interrupt_request", runId: "r1", message: "Stop", status: "cancelled" }), item("stop", top + 29, { type: "run_interrupt_request", runId: "r1", message: "Stop", status: "completed" }), attempt("a1", "r1", "completed"),
    event("subagent.updated", subagent({})), agentItem({}), event("subagent.updated", subagent({ prompt: "", promptOmitted: true, result: "Done…", resultOmitted: true, status: "completed" })), agentItem({ resultOmitted: true, status: "completed" }),
    event("checkpoint.captured", checkpoint), checkpointItem("cp-a", {}), checkpointItem("cp-b", { filesTotal: { count: 5, additions: 5, deletions: 0 } }), checkpointItem("cp-c", { checkpointId: "missing" }),
    event("checkpoint.rollback-requested", { threadId: thread.id, scopeId: "s", checkpointId: "cp-1", requestId: "c", requestedAt: at(30) }, { cleanup: true }), event("run.updated", { ...run, status: "completed", completedAt: at(31) }, { cleanup: true }),
    ...held.providerTurns.slice(-1).flatMap(({ tokenUsage: _, turnTokenUsage, ...turn }) => [event("provider-turn.updated", { ...turn, tokenUsage: { usedTokens: 5, updatedAt: at(1) }, nativeTurnRef: null }), event("provider-turn.updated", turn), event("provider-turn.updated", { ...turn, completedAt: at(32), ...(turnTokenUsage ? { turnTokenUsage } : {}) })]),
    ...held.providerThreads.slice(-1).map((t) => event("provider-thread.updated", { ...t, id: "seat", status: "not_loaded", firstRunOrdinal: null, nativeThreadRef: null, providerSessionId: null })),
    // Text that does not fit: wrong place, finished item, unknown item. Each ends in a new snapshot.
    delta({ target: "message", id: "say", offset: 0, chunk: "again" }),
  ];
  const wrong = [delta({ target: "turn-item", id: "nowhere", offset: 0, chunk: "x" })];
  const deletion = [event("thread.deleted", { ...thread, deletedAt: at(40) }), event("thread.metadata-updated", { ...thread, title: "Too late" }), event("message.updated", held.messages[0] ?? message("say").event.payload)];
  return { list, wrong, deletion };
}

const STATUSES = ["pending", "running", "waiting", "completed", "failed", "cancelled"];
const RUN_STATUSES = ["queued", "running", "completed", "interrupted", "cancelled", "rolled_back", "waiting"];

/** Recorded thread events in a random order with random changes, numbered anew. */
export function mixedThread(first, events, random, count) {
  const held = collect(first, events);
  const { event, delta } = eventMaker(held.thread.id, first.snapshotSequence);
  const pick = (list) => list[Math.floor(random() * list.length)];
  const runIds = [...held.runs.map((run) => run.id), null];
  const ordinals = held.turnItems.map((item) => item.ordinal);
  const texts = new Map();
  const out = [];
  while (out.length < count) {
    const kind = random();
    if (kind < 0.5 && held.turnItems.length) {
      const item = clone(pick(held.turnItems));
      if (random() < 0.4) item.ordinal = Math.max(0, pick(ordinals) + Math.floor(random() * 3) - 1);
      if (random() < 0.3) item.status = pick(STATUSES);
      if (random() < 0.2) item.runId = pick(runIds);
      if (random() < 0.15) item.id += pick(["-a", "_A", ":b", "%3A"]);
      if (item.type === "user_message" && random() < 0.5) item.inputIntent = pick(["queued_turn", "steer", "turn_start", "promoted_queued_to_steer"]);
      if ("streaming" in item && random() < 0.6) { item.streaming = true; item.status = "running"; delete item.textOmitted; }
      if (item.type === "reasoning" && random() < 0.2) { item.textOmitted = true; item.text = item.text.slice(0, 12) + "…"; }
      if ("text" in item) texts.set(item.id, item);
      out.push(event("turn-item.updated", item, random() < 0.1 ? { cleanup: true } : {}));
    } else if (kind < 0.65 && texts.size) {
      const item = pick([...texts.values()]);
      const chunk = pick(["a", "é🎉", "\n\nmore", "👩‍👩‍👧"]);
      const offset = item.text.length + (random() < 0.05 ? 1 : 0);
      if (item.streaming && !item.textOmitted) { out.push(delta({ target: "turn-item", id: item.id, offset, chunk, ...(random() < 0.1 ? { done: true } : {}) })); if (offset === item.text.length) item.text += chunk; if (out.at(-1).done) texts.delete(item.id); }
    } else if (kind < 0.85 && held.runs.length) {
      const run = clone(pick(held.runs));
      if (random() < 0.7) run.status = pick(RUN_STATUSES);
      if (random() < 0.3) run.startedAt = null;
      out.push(event("run.updated", run));
    } else if (kind < 0.92 && held.attempts.length) {
      out.push(event("run-attempt.updated", { ...pick(held.attempts), status: pick(["superseded", "running", "completed"]) }));
    } else if (kind < 0.96 && held.messages.length) out.push(event("message.updated", pick(held.messages)));
    else out.push(event(pick(["thread.metadata-updated", "thread.active-reordered", "thread.tags-updated"]), { ...held.thread, title: `Title ${out.length}` }));
  }
  return out;
}

/** Shell deltas in a random order, some for threads the client was never sent, and snapshots in between. */
export function mixedShell(first, events, random, count) {
  const { snapshot } = first;
  const pick = (list) => list[Math.floor(random() * list.length)];
  const threads = [...snapshot.threads.slice(0, 12), ...events.filter((e) => e.kind === "thread.updated").map((e) => e.thread)];
  const patches = events.filter((e) => e.kind === "thread.patched").map((e) => e.patch);
  const start = { ...snapshot, threads: snapshot.threads.slice(0, 8), archivedThreads: snapshot.threads.slice(8, 10) };
  let sequence = snapshot.snapshotSequence;
  const identity = (name) => ({ canonicalKey: `gitlab.invalid/${name}`, locator: { source: "git-remote", remoteName: "origin", remoteUrl: `https://gitlab.invalid/${name}` } });
  const out = [];
  while (out.length < count) {
    const kind = random(), thread = pick(threads), project = pick(snapshot.projects);
    const location = random() < 0.15 ? "archive" : "active";
    if (kind < 0.3) out.push({ kind: "thread.updated", sequence: ++sequence, location, thread: random() < 0.5 ? thread : { ...thread, title: `T${sequence}`, tags: ["x"] } });
    else if (kind < 0.6) out.push({ kind: "thread.patched", sequence: ++sequence, location, threadId: random() < 0.95 ? pick(start.threads).id : thread.id, patch: patches.length && random() < 0.5 ? pick(patches) : { title: `P${sequence}`, branch: null, pinnedAt: random() < 0.5 ? null : at(sequence), itemCount: sequence } });
    else if (kind < 0.66) out.push({ kind: "thread.removed", sequence: ++sequence, location, threadId: thread.id });
    else if (kind < 0.76) out.push({ kind: "project.updated", sequence: ++sequence, project: { ...project, title: `Project ${sequence % 3}`, repositoryIdentity: random() < 0.6 ? null : identity("a") } });
    else if (kind < 0.8) out.push({ kind: "project.removed", sequence: ++sequence, projectId: project.id });
    else if (kind < 0.88) out.push({ kind: "cursor", sequence: ++sequence });
    else if (kind < 0.94) out.push({ kind: "snapshot", resolvedRepositoryIdentityRoots: random() < 0.5 ? [project.workspaceRoot] : [], snapshot: { ...start, projects: snapshot.projects.map((p) => ({ ...p, repositoryIdentity: random() < 0.5 ? identity("b") : null })) } });
    // Leaves threads out, which says nothing about whether they still exist.
    else out.push({ kind: "snapshot", snapshot: { ...start, snapshotSequence: ++sequence, threads: start.threads.filter(() => random() < 0.6) } });
  }
  return { first: { kind: "snapshot", snapshot: start }, items: out };
}
