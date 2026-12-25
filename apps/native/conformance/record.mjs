// Records shell and thread streams while real commands run. usage: record.mjs <base> <outDir> [scenario...]
// One JSON line per message: {sub, part, batch, value}. `sub` names a subscription; its Input holds the options sent.
import fs from "node:fs";
const [base, outDir, ...only] = process.argv.slice(2);
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
const pair = new URL(fs.readFileSync(base + "/pair.txt", "utf8"));
const tokenFile = base + "/conformance-token.txt";
if (!fs.existsSync(tokenFile)) {
  const r = await fetch(pair.origin + "/oauth/token", { method: "POST", body: new URLSearchParams({ grant_type: "urn:ietf:params:oauth:grant-type:token-exchange", subject_token: new URLSearchParams(pair.hash.slice(1)).get("token"), subject_token_type: "urn:rs3:params:oauth:token-type:environment-bootstrap", requested_token_type: "urn:ietf:params:oauth:token-type:access_token", client_label: "conformance" }) });
  if (!r.ok) throw new Error(await r.text());
  fs.writeFileSync(tokenFile, (await r.json()).access_token, { mode: 0o600 });
}
const auth = { authorization: "Bearer " + fs.readFileSync(tokenFile, "utf8") };
const { ticket } = await (await fetch(pair.origin + "/api/auth/websocket-ticket/rpc", { method: "POST", headers: auth })).json();
const ws = new WebSocket(pair.origin.replace("http", "ws") + "/ws?orchestrationProtocol=2&frameParts=1&ackWindow=4&wsTicket=" + encodeURIComponent(ticket));
await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject; });

let sink, nextId = 0, batch = 0, partial = "", lastItem = 0;
const open = new Map();
const write = (sub, part, value) => sink?.write(JSON.stringify({ sub, part, batch, value }) + "\n");
const send = (tag, payload, handler) => { const id = String(++nextId); open.set(id, handler); ws.send(JSON.stringify({ _tag: "Request", id, tag, payload, headers: [] })); return id; };
ws.onclose = (e) => { if (!ws.done) { console.log("closed", e.code, e.reason); process.exit(1); } };
ws.onmessage = ({ data }) => {
  if (data[0] === "\u001e") { partial += data.slice(1); return; }
  data = partial + data; partial = "";
  for (const m of [JSON.parse(data)].flat()) {
    if (m._tag === "Ping") ws.send('{"_tag":"Pong"}');
    if (m._tag === "Chunk") { batch += 1; lastItem = Date.now(); open.get(m.requestId)?.chunk(m.values); ws.send(JSON.stringify({ _tag: "Ack", requestId: m.requestId })); }
    if (m._tag === "Exit") { open.get(m.requestId)?.exit(m.exit); open.delete(m.requestId); }
  }
};
const call = (tag, payload = {}) => new Promise((resolve, reject) => send(tag, payload, { chunk() {}, exit: (e) => (e._tag === "Success" ? resolve(e.value) : reject(new Error(JSON.stringify(e.cause).slice(0, 400)))) }));
const subs = new Map();
const subscribe = async (sub, tag, payload) => {
  write(sub, "Input", payload);
  const state = { items: [], done: false };
  await new Promise((resolve) => {
    state.id = send(tag, payload, {
      chunk: (values) => { for (const v of values) { write(sub, "Output", v); state.items.push(v); if (v.kind === "synchronized" || v.kind === "snapshot-required") resolve(); } },
      exit: (e) => { write(sub, "Exit", e._tag === "Success" ? null : e.cause); state.done = true; resolve(); },
    });
  });
  subs.set(sub, state);
  return state;
};
const drop = (sub) => { const s = subs.get(sub); if (s && !s.done) { open.delete(s.id); ws.send(JSON.stringify({ _tag: "Interrupt", requestId: s.id })); } subs.delete(sub); };
const quiet = async (ms = 700) => { while (Date.now() - lastItem < ms) await wait(50); };

const plain = { requestCompletionMarker: true, acceptTextDeltas: true };
const full = { requestCompletionMarker: true, acceptBoundedSnapshot: true, acceptDeferredWork: true, acceptDeferredTurns: true, acceptCompactTurnItems: true, acceptPrunedOffWindowMessages: true, acceptHistoryGap: true, acceptDedupedBodies: true, acceptTextDeltas: true, acceptCompactItemBodies: true };
const follow = async (threadId, name = "thread") => {
  await subscribe(`${name}/plain`, "orchestration.subscribeThread", { threadId, ...plain });
  await subscribe(`${name}/whole`, "orchestration.subscribeThread", { threadId, requestCompletionMarker: true });
  await subscribe(`${name}/full`, "orchestration.subscribeThread", { threadId, ...full });
  await subscribe(`${name}/ids`, "orchestration.subscribeThread", { threadId, ...full, acceptCompactIds: true });
};
const shell = { requestCompletionMarker: true, acceptShellDeltas: true };
const history = async (sub, threadId, cursor, query = {}) => {
  const params = { cursor, dedupeBodies: "1", compactItemBodies: "1", ...(query.view ? {} : { deferWork: "1", deferTurns: "1" }), ...query };
  const r = await fetch(`${pair.origin}/api/orchestration/threads/${encodeURIComponent(threadId)}/history?${new URLSearchParams(params)}`, { headers: { ...auth, "x-rs3-orchestration-protocol": "2" } });
  const page = await r.json();
  if (!r.ok) throw new Error(JSON.stringify(page).slice(0, 300));
  write(sub, "Page", { query, cursor, page });
  return page;
};

const rejected = [];
const dispatch = async (type, fields) => {
  try { return await call("orchestration.dispatchCommand", { type, commandId: crypto.randomUUID(), ...fields }); }
  catch (e) { rejected.push(`${type}: ${e.message}`); }
};
const model = (id = "script") => ({ instanceId: "opencode", model: `local/${id}` });
const projectId = await (async () => {
  const dir = base + "/own-project";
  const shellState = await new Promise((resolve) => { const got = []; send("orchestration.subscribeShell", shell, { chunk: (v) => { got.push(...v); if (v.some((x) => x.kind === "synchronized")) resolve(got); }, exit() {} }); });
  const find = (items) => items.flatMap((i) => i.snapshot?.projects ?? []).find((p) => p.workspaceRoot === dir)?.id;
  if (!find(shellState)) throw new Error("add the project first: rs3 project add " + dir);
  return find(shellState);
})();
const creation = { createdBy: "user", creationSource: "web" };
const create = async (title, runtimeMode = "full-access", interactionMode = "default") => {
  const threadId = crypto.randomUUID();
  await dispatch("thread.create", { ...creation, threadId, projectId, title, modelSelection: model(), runtimeMode, interactionMode, branch: null, worktreePath: null });
  return threadId;
};
const say = (threadId, script, mode = { type: "start_immediately" }, extra = {}) =>
  dispatch("message.dispatch", { ...creation, threadId, messageId: crypto.randomUUID(), text: typeof script === "string" ? script : "Do it\nSCRIPT:" + JSON.stringify(script), attachments: [], dispatchMode: mode, ...extra });
const view = (name = "thread") => {
  const runs = new Map(), requests = new Map(), checkpoints = [], items = new Map();
  for (const i of subs.get(`${name}/plain`).items) {
    const p = i.projection;
    for (const r of p?.runs ?? []) runs.set(r.id, r);
    for (const r of p?.runtimeRequests ?? []) requests.set(r.id, r);
    checkpoints.push(...(p?.checkpoints ?? []));
    const e = i.event;
    if (e?.type.startsWith("run.") && e.payload.status) runs.set(e.payload.id, e.payload);
    if (e?.type === "runtime-request.updated") requests.set(e.payload.id, e.payload);
    if (e?.type === "checkpoint.captured") checkpoints.push(e.payload);
    if (e?.type === "turn-item.updated") items.set(e.payload.id, e.payload);
  }
  return { runs: [...runs.values()], requests: [...requests.values()], checkpoints, items: [...items.values()] };
};
const until = async (what, test, ms = 30000) => { const end = Date.now() + ms; for (;;) { const got = test(); if (got) return got; if (Date.now() > end) { rejected.push("timed out: " + what); return; } await wait(30); } };
const idle = (name, count) => until(`${count} runs to end`, () => { if (subs.get(`${name}/plain`).items.length === 0) return; const { runs } = view(name); return runs.length >= count && runs.every((r) => !["preparing", "queued", "starting", "running", "waiting"].includes(r.status)); }, 120000);
const active = (name = "thread") => until("a running run", () => view(name).runs.find((r) => r.status === "running"));

const scenarios = {
  async organize() {
    const t = await create("Organize me"); await follow(t);
    await say(t, [[{ say: "First answer.\n\n", times: 40, chunk: 7, delay: 20 }]]); await idle("thread", 1);
    const on = (type, fields = {}) => dispatch(type, { threadId: t, ...fields });
    await on("thread.metadata.update", { title: "Renamed" });
    await on("thread.visit", { visitedAt: new Date().toISOString(), opened: true, searchQuery: "ren" });
    await on("thread.visit", { visitedAt: new Date().toISOString() });
    await on("thread.mark-unread");
    await on("thread.pin", { orderKey: "a0" }); await on("thread.pin.reorder", { orderKey: "a5" }); await on("thread.unpin");
    await on("thread.active.reorder", { orderKey: "b1" });
    await on("thread.tag.set", { tag: "later", tagged: true }); await on("thread.tag.set", { tag: "later", tagged: false });
    await on("thread.group.set", { group: { id: crypto.randomUUID(), name: "Group" } });
    await on("thread.tool-overrides.set", { toolOverrides: { skills: { x: false } } });
    await on("thread.snooze", { snoozedUntil: new Date(Date.now() + 9e6).toISOString() }); await on("thread.unsnooze", { reason: "user" });
    await on("thread.settle"); await on("thread.unsettle", { reason: "user" }); await on("thread.auto-settle.set", { enabled: false });
    await on("thread.runtime-mode.set", { runtimeMode: "approval-required" }); await on("thread.interaction-mode.set", { interactionMode: "plan" });
    await on("thread.model-selection.set", { modelSelection: model("multi-turn") }); await on("provider.switch", { modelSelection: model("showcase") });
    const pr = { host: "gitlab.invalid", repository: "group/Repo", number: 7 };
    await on("thread.pull-request.link", { ...pr, url: "https://gitlab.invalid/group/Repo/-/merge_requests/7", source: "manual" });
    await on("thread.pull-request-link.sync", { ...pr, snapshot: { state: "open", title: "MR", headBranch: "a", baseBranch: "main", isDraft: false, updatedAt: null, syncedAt: new Date().toISOString() }, stack: null });
    await on("thread.pull-request.watch", { ...pr, watching: true, link: { url: "https://gitlab.invalid/group/Repo/-/merge_requests/7", source: "manual" } });
    await on("thread.pull-request.unlink", pr);
    const issue = { tracker: "gitlab", host: "gitlab.invalid", scope: "group/repo", key: "3" };
    await on("thread.issue.link", { ...issue, projectId, url: "https://gitlab.invalid/group/repo/-/issues/3", displayKey: "#3", title: "Issue", source: "manual" }); await on("thread.issue.unlink", issue);
    await on("thread.archive"); await quiet(300); await on("thread.unarchive"); await quiet();
    await on("thread.delete"); await until("the deletion", () => subs.get("thread/plain").items.some((i) => i.event?.type === "thread.deleted")); await quiet();
  },
  async queue() {
    const t = await create("Queue"); await follow(t);
    const long = [[{ say: "Working on it, step by step.\n\n", times: 200, chunk: 9, delay: 15 }]];
    await say(t, long); const first = await active();
    await say(t, "queued one", { type: "queue_after_active" }); await say(t, "queued two", { type: "queue_after_active" }); await say(t, "queued three", { type: "queue_after_active" });
    const queued = await until("queued runs", () => { const q = view().runs.filter((r) => r.status === "queued"); return q.length >= 3 && q; });
    if (queued) {
      await dispatch("queued-run.edit", { threadId: t, runId: queued[0].id, text: "queued one, edited" });
      await dispatch("queued-run.reorder", { threadId: t, runId: queued[2].id, beforeRunId: queued[0].id });
      await dispatch("queued-run.cancel", { threadId: t, runId: queued[1].id });
      await dispatch("queued-message.promote-to-steer", { threadId: t, queuedRunId: queued[2].id, targetRunId: first.id });
    }
    await wait(500);
    await say(t, "steer now", { type: "steer_active", targetRunId: first.id }); await wait(500);
    await dispatch("run.interrupt", { threadId: t, runId: first.id, holdQueue: true }); await quiet();
    await dispatch("queue.resume", { threadId: t }); await quiet(1500);
    await say(t, long); const next = await active(); await wait(300);
    if (next) await say(t, "restart with this", { type: "restart_active", targetRunId: next.id }); await quiet(1500);
    await say(t, long); await active(); await wait(200); await dispatch("thread.stop", { threadId: t }); await quiet(1500);
  },
  async tools() {
    const t = await create("Tools"); await follow(t);
    fs.writeFileSync(base + "/own-project/a.txt", "one\ntwo\n");
    await say(t, [
      [{ reason: "Thinking about it.\n\n", times: 40, chunk: 11, delay: 20 }, { say: "Reading.", chunk: 3, delay: 10 }, { tool: "read", args: { path: "a.txt" } }, { tool: "grep", args: { pattern: "two" } }, { tool: "glob", args: { pattern: "*" } }],
      [{ tool: "write", args: { path: base + "/own-project/b.txt", content: "new\nfile\n" } }],
      [{ tool: "edit", args: { path: base + "/own-project/b.txt", oldString: "new", newString: "old" } }],
      [{ tool: "shell", args: { command: "for i in 1 2 3; do echo $i; sleep 0.2; done" } }, { tool: "shell", args: { command: "exit 3" } }],
      [{ tool: "subagent", args: { agent: "general", description: "Sub task", prompt: "Look around" } }],
      [{ tool: "webfetch", args: { url: "http://127.0.0.1:1/" } }, { tool: "execute", args: { code: "return await search('submit output')" } }],
      [{ say: "All done, with **bold**.\n\n", times: 30, chunk: 5, delay: 10 }],
    ]); await idle("thread", 1); await quiet(1500);
    await say(t, "/compact"); await quiet(1500);
    const { checkpoints } = view();
    if (checkpoints[0]) await dispatch("checkpoint.rollback", { threadId: t, scopeId: checkpoints[0].scopeId, checkpointId: checkpoints[0].id, restoreFiles: false }); await quiet(1500);
    await say(t, "again after the rewind"); await quiet(1500);
  },
  async requests() {
    const t = await create("Requests", "approval-required"); await follow(t);
    const bash = (n) => [[{ tool: "shell", args: { command: `echo ${n} > probe-${n}.txt` } }], [{ say: "Finished." }]];
    const pending = () => until("a pending request", () => view().requests.find((r) => r.status === "pending"), 15000);
    await say(t, bash(1)); let r = await pending(); if (r) await dispatch("runtime-request.respond", { threadId: t, requestId: r.id, decision: "accept" }); await quiet(1200);
    await say(t, bash(2)); r = await pending(); if (r) await dispatch("runtime-request.respond", { threadId: t, requestId: r.id, decision: "decline" }); await quiet(1200);
    const ask = [[{ reason: "Which one? ", times: 5, chunk: 6, delay: 5 }, { tool: "question", args: { questions: [{ header: "Scope", question: "Which scope?", options: [{ label: "Local", description: "Here" }, { label: "Global", description: "All" }] }] } }], [{ say: "Thanks." }]];
    await say(t, ask); r = await pending();
    if (r) { const card = view().items.find((i) => i.type === "user_input_request" && i.requestId === r.id); await dispatch("runtime-request.respond", { threadId: t, requestId: r.id, answers: { [card?.questions?.[0]?.id ?? "0"]: "Local" } }); } await quiet(1200);
    await say(t, ask); r = await pending(); if (r) await dispatch("thread.user-input.dismiss", { threadId: t, requestId: r.id }); await quiet(1500);
  },
  async plan() {
    const t = await create("Plan", "full-access", "plan"); await follow(t);
    await say(t, [[{ reason: "Planning. ", times: 6, chunk: 5, delay: 5 }, { say: "# Plan\n\n1. Look\n2. Change\n\n", times: 20, chunk: 8, delay: 20 }]]); await idle("thread", 1); await quiet(1500);
    await say(t, [[{ say: "<proposed_plan>\n# Plan\n\n1. Look\n2. Change\n</proposed_plan>", chunk: 6, delay: 10 }]]); await quiet(1500);
  },
  async emoji() {
    const t = await create("Emoji"); await follow(t);
    await say(t, [[{ reason: "Идея 🤔 — ok.\n\n", times: 40, chunk: 4, delay: 20 }, { say: "Привет 👩‍👩‍👧 мир 🎉\n\n", times: 40, chunk: 5, delay: 20 }]]); await idle("thread", 1);
    await say(t, [[{ say: "Split 🎉 pairs.\n\n🎉", times: 20, chunk: 1, delay: 20 }]]); await idle("thread", 2); await quiet(1200);
  },
  // Half an emoji waits long enough to be sent alone: to the subscriptions, a replay and new snapshots.
  async split() {
    const t = await create("Split"); await follow(t);
    const [half, pair, rest] = ["One \ud83c", "\udf89 two \ud83d", "\udc4d three"];
    for (const [turn, field] of ["reason", "say"].entries()) {
      const before = subs.get("thread/plain").items.length;
      await say(t, [[{ [field]: half }, { wait: 2500 }, { [field]: pair }, { wait: 2500 }, { [field]: rest }, ...(turn ? [] : [{ say: "Done." }])]]);
      const sent = await until("half an emoji", () => subs.get("thread/plain").items.slice(before).find((i) => (i.event?.payload.text ?? i.chunk ?? "").isWellFormed() === false), 20000);
      const { eventLogId } = subs.get("thread/plain").items.find((i) => i.kind === "synchronized");
      if (sent) await subscribe(`split/replay-${field}`, "orchestration.subscribeThread", { threadId: t, ...full, afterSequence: sent.sequence, eventLogId });
      await subscribe(`split/plain-${field}`, "orchestration.subscribeThread", { threadId: t, ...plain });
      await subscribe(`split/full-${field}`, "orchestration.subscribeThread", { threadId: t, ...full });
      await idle("thread", turn + 1); await quiet(1200);
    }
  },
  async fork() {
    const t = await create("Source"); await follow(t);
    for (let i = 0; i < 3; i++) { await say(t, [[{ reason: "Hm. " }, { say: `Answer ${i}. `, times: 5, chunk: 9, delay: 5 }]]); await idle("thread", i + 1); } await quiet(1200);
    const run = view().runs[1], target = crypto.randomUUID();
    await dispatch("thread.fork", { ...creation, sourceThreadId: t, targetThreadId: target, sourcePoint: { type: "run", runId: run?.id }, title: "Fork" });
    await quiet(); await follow(target, "fork");
    await say(target, [[{ say: "In the fork. ", times: 5, chunk: 9, delay: 5 }]]); await quiet(1500);
    const last = view("fork").runs.at(-1);
    await dispatch("thread.merge_back", { ...creation, sourceThreadId: target, targetThreadId: t, sourcePoint: { type: "run", runId: last?.id } }); await quiet(1200);
    await say(t, "after the merge"); await quiet(1500);
    const side = crypto.randomUUID();
    await dispatch("thread.fork", { ...creation, sourceThreadId: t, targetThreadId: side, sourcePoint: { type: "latest_stable" }, sideChat: true }); await quiet();
  },
  async output() {
    const t = await create("Output"); await follow(t);
    await say(t, [[{ tool: "execute", args: { code: "return await tools.rs3.t3_submit_output({ output: { ok: true } })" } }], [{ say: "Submitted." }]], undefined, { outputSchema: { type: "object", properties: { ok: { type: "boolean" } }, required: ["ok"] } });
    await idle("thread", 1); await quiet(1500);
  },
  // Replays from every kind of cursor: current, behind, far behind, and one from another event log.
  async resume() {
    const t = await create("Resume"); await follow(t);
    await say(t, [[{ say: "One.\n\n", times: 60, chunk: 7, delay: 20 }]]); await wait(900);
    const { eventLogId } = subs.get("thread/plain").items.find((i) => i.kind === "synchronized");
    const last = () => subs.get("thread/plain").items.reduce((n, i) => Math.max(n, i.sequence ?? i.snapshotSequence ?? 0), 0);
    const middle = last(); drop("thread/full"); await idle("thread", 1); await quiet(1200);
    const resumeAt = (sub, afterSequence, id = eventLogId) => subscribe(sub, "orchestration.subscribeThread", { threadId: t, ...full, afterSequence, ...(id ? { eventLogId: id } : {}) });
    await resumeAt("resume/middle", middle); await resumeAt("resume/current", last()); await resumeAt("resume/start", 1); await resumeAt("resume/otherlog", middle, crypto.randomUUID()); await resumeAt("resume/future", last() + 100000);
    const s = subs.get("shell/plain"), log = s.items.find((i) => i.kind === "synchronized").eventLogId, first = s.items.find((i) => i.kind === "snapshot").snapshot.snapshotSequence;
    await subscribe("shellresume/behind", "orchestration.subscribeShell", { ...shell, afterSequence: first, eventLogId: log });
    await subscribe("shellresume/otherlog", "orchestration.subscribeShell", { ...shell, afterSequence: first, eventLogId: crypto.randomUUID() });
    await subscribe("shellresume/refused", "orchestration.subscribeShell", { ...shell, afterSequence: first, eventLogId: crypto.randomUUID(), httpSnapshotFallback: true });
    await say(t, "after the resume"); await quiet(1500);
  },
  async delegate() {
    const t = await create("Parent"); await follow(t);
    await say(t, [[{ say: "Delegating soon. ", times: 60, chunk: 9, delay: 25 }]]); const run = await active();
    if (run) await dispatch("delegated_task.request", { ...creation, parentThreadId: t, parentRunId: run.id, parentNodeId: run.rootNodeId, task: "Look into it", title: "Child", modelSelection: model(), runtimeMode: "full-access", interactionMode: "default" });
    await quiet(2500);
    await say(t, [[{ tool: "shell", args: { command: "sleep 1; echo late", background: true } }], [{ say: "Started." }]]); await quiet(2500);
  },
  async history() {
    const ids = JSON.parse(fs.readFileSync(base + "/bench-threads.json"));
    const t = await create("Many turns"); 
    for (let i = 0; i < 4; i++) await call("orchestration.dispatchCommand", { type: "message.dispatch", commandId: crypto.randomUUID(), ...creation, threadId: t, messageId: crypto.randomUUID(), text: "warm up", attachments: [], dispatchMode: { type: "start_immediately" } }).then(() => wait(1500));
    await follow(t);
    // Many short turns to page through, one folded turn, then a running turn longer than the bounded window.
    const steps = (n) => [...Array.from({ length: n }, (_, i) => [{ reason: `Step ${i}. ` }, { say: `Looking at ${i}. ` }, { tool: "shell", args: { command: `echo ${i}` } }]), [{ say: "Done with the steps." }]];
    let turns = 4;
    for (let i = 0; i < 70; i++) { await say(t, `short turn ${i}`); await idle("thread", ++turns); }
    await say(t, steps(120)); await idle("thread", ++turns); await quiet(1500);
    for (let i = 0; i < 12; i++) { await say(t, steps(4)); await idle("thread", ++turns); }
    await quiet(1200);
    // Pages for each way of loading history. Later loads start from cursors that earlier pages returned.
    const load = async (name, id) => {
      const { items } = await subscribe(`${name}/plain`, "orchestration.subscribeThread", { threadId: id, ...plain });
      const { items: [snap] } = await subscribe(`${name}/full`, "orchestration.subscribeThread", { threadId: id, ...full });
      const whole = items[0].projection.visibleTurnItems, seen = new Map();
      const page = async (cursor, query = {}) => { const key = JSON.stringify([cursor, query]); if (!seen.has(key)) seen.set(key, await history(`${name}/full`, id, cursor, query)); return seen.get(key); };
      const walk = async (cursor, query, limit) => { const pages = []; while (cursor && limit-- > 0) { pages.push(await page(cursor, query)); cursor = pages.at(-1).nextCursor; } return pages; };
      const work = async (rows) => { for (const row of rows.filter((r) => r.item.deferredWork).slice(0, 3)) await walk(row.item.deferredWork.cursor, { view: "work", throughEntryId: row.sourceItemId }, 12); };
      await work(snap.projection.visibleTurnItems.toReversed());
      await walk(snap.historyGapCursor, {}, 20);
      for (const older of await walk(snap.historyCursor, {}, 40)) await work(older.items);
      if (snap.historyCursor) {
        const early = whole[Math.floor(whole.length / 12)].sourceItemId;
        for (const start of [snap.historyCursor, snap.historyGapCursor]) {
          const [landed] = await walk(start, { throughEntryId: early, detach: "1" }, 6);
          if (landed?.nextCursor) await walk(landed.nextCursor, {}, 20);
        }
        await walk(snap.historyCursor, { throughEntryId: early }, 6);
      }
    };
    await load("folded", t);
    const before = view().items.length;
    await say(t, steps(230)); await until("a long turn", () => view().items.length > before + 540, 120000);
    await load("running", t);
    await idle("thread", ++turns); await quiet(1500);
    await load("ended", t);
    await load("long", ids["Bench long"]);
  },
};

for (const [name, run] of Object.entries(scenarios)) {
  if (only.length && !only.includes(name)) continue;
  sink = fs.createWriteStream(`${outDir}/${name}.jsonl`);
  await subscribe("shell/plain", "orchestration.subscribeShell", shell);
  await subscribe("shell/compact", "orchestration.subscribeShell", { ...shell, compactShell: true, compactIds: true, omitIdleSubagents: true, omitOlderSettled: true });
  await run().catch((e) => rejected.push(`${name}: ${e.stack}`));
  for (const sub of [...subs.keys()]) drop(sub);
  await new Promise((r) => sink.end(r));
  sink = undefined;
  console.log(name, "recorded", fs.statSync(`${outDir}/${name}.jsonl`).size, "bytes");
}
for (const r of rejected) console.log("rejected", r);
ws.done = true; process.exit();
