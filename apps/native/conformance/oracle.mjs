// Runs recordings through the product's own client state and prints every step for the Rust side.
// usage: node oracle.mjs <repo root> <recording.jsonl>... (see check.sh)
//
// Each line is one step of a case: what happened (`do`), what the client then sent (`input`,
// `request`) and what its state became (`expect`, as the parts that changed since the last step).
// The real EnvironmentThreadState and EnvironmentShellState run here; only the socket, the HTTP
// client and the cache around them are stand-ins.
import fs from "node:fs";
import { createRequire } from "node:module";
import { pathToFileURL } from "node:url";
import { madeEvents, mixedShell, mixedThread } from "./made.mjs";

const [repo, ...recordings] = process.argv.slice(2);
const client = `${repo}/packages/client-runtime`;
const own = (path) => import(pathToFileURL(`${client}/src/${path}`).href);
const { resolve } = createRequire(`${client}/package.json`);
const lib = (path) => import(pathToFileURL(resolve(path)).href);
const [Effect, Queue, Stream, SubscriptionRef, Option, Schema, Logger, Scope, Exit, Fiber] = await Promise.all(
  ["Effect", "Queue", "Stream", "SubscriptionRef", "Option", "Schema", "Logger", "Scope", "Exit", "Fiber"].map((name) => lib(`effect/${name}`)),
);
const { HttpClient, HttpClientResponse } = await lib("effect/http");
const contracts = await lib("@rs3/contracts");
const { makeEnvironmentThreadState } = await own("state/environmentThreads.ts");
const { makeEnvironmentShellState } = await own("state/environmentShells.ts");
const Controller = await own("state/threadHistoryController.ts");
const { ThreadSnapshotLoader } = await own("state/threadSnapshotHttp.ts");
const { ShellSnapshotLoader } = await own("state/shellSnapshotHttp.ts");
const { EnvironmentSupervisor } = await own("connection/supervisor.ts");
const { EnvironmentCacheStore } = await own("platform/persistence.ts");
const { TimelineHistoryGaps } = await own("platform/capabilities.ts");
const { AVAILABLE_CONNECTION_STATE, PrimaryConnectionTarget } = await own("connection/model.ts");

const say = process.stdout.write.bind(process.stdout);
console.log = console.warn = console.error = () => {};
const flush = () => (process.stdout.writableNeedDrain ? new Promise((done) => process.stdout.once("drain", done)) : undefined);

const target = new PrimaryConnectionTarget({ environmentId: contracts.EnvironmentId.make("env"), label: "env", httpBaseUrl: "http://env.invalid", wsBaseUrl: "ws://env.invalid" });
const prepared = { environmentId: target.environmentId, label: "env", httpBaseUrl: target.httpBaseUrl, socketUrl: target.wsBaseUrl, httpAuthorization: null, target };
const decodeWith = (schema) => Schema.decodeUnknownSync(Schema.toCodecJson(schema));
const decodeThreadItem = decodeWith(contracts.OrchestrationV2ThreadStreamItem);
const decodeShellItem = decodeWith(contracts.OrchestrationV2ShellStreamItem);
const settle = async () => { for (let i = 0; i < 4; i += 1) await new Promise(setImmediate); };

/** A client on a fake connection. `sent` collects the subscribe inputs, `send` delivers a batch. */
async function connect(tag, make) {
  const scope = Effect.runSync(Scope.make());
  const state = Effect.runSync(SubscriptionRef.make({ ...AVAILABLE_CONNECTION_STATE, phase: "connected" }));
  const session = Effect.runSync(SubscriptionRef.make(Option.none()));
  const preparedRef = Effect.runSync(SubscriptionRef.make(Option.some(prepared)));
  const sent = [], requests = [];
  let inbox;
  const rpc = { [tag]: (input) => { sent.push(input); inbox = Effect.runSync(Queue.unbounded()); return Stream.fromQueue(inbox); } };
  const config = { environment: { environmentId: target.environmentId, serverVersion: "1", databaseMigration: 1 }, threadSnapshotPagination: true };
  const newSession = () => Option.some({ client: rpc, initialConfig: Effect.succeed(config), ready: Effect.void, probe: Effect.void, inboundFrames: Effect.succeed(0), awaitingReply: Effect.succeed(false), closed: Effect.never });
  const supervisor = { target, state, session, prepared: preparedRef, connect: Effect.void, disconnect: Effect.void, retryNow: Effect.void };
  const nothing = () => Effect.void, none = () => Effect.succeedNone;
  const cache = { loadShell: none, saveShell: nothing, loadThread: none, saveThread: nothing, saveThreadIfNewer: () => Effect.succeed(false), removeThread: nothing, loadServerConfig: none, saveServerConfig: nothing, loadVcsRefs: none, saveVcsRefs: nothing, removeVcsRefs: nothing, clearVcsRefs: nothing, clear: nothing };
  const http = HttpClient.make((request, url) => Effect.callback((resume) => {
    const query = Object.fromEntries(url.searchParams);
    requests.push({ query, answer: (page) => resume(Effect.succeed(HttpClientResponse.fromWeb(request, Response.json(page)))) });
  }));
  const controller = await Effect.runPromise(Controller.ThreadHistoryController.pipe(Effect.provide(Controller.layer)));
  const provide = (effect) => effect.pipe(
    Effect.provideService(EnvironmentSupervisor, supervisor), Effect.provideService(EnvironmentCacheStore, cache),
    Effect.provideService(ThreadSnapshotLoader, { load: () => Effect.succeed({ _tag: "unavailable" }) }),
    Effect.provideService(ShellSnapshotLoader, { load: () => Effect.succeed(Option.none()) }),
    Effect.provideService(HttpClient.HttpClient, http), Effect.provideService(Controller.ThreadHistoryController, controller),
    Effect.provideService(TimelineHistoryGaps, true), Effect.provideService(Scope.Scope, scope), Effect.provide(Logger.layer([])),
  );
  const ref = await Effect.runPromise(provide(make));
  return {
    sent, requests, controller,
    get: () => SubscriptionRef.getUnsafe(ref),
    send: (items) => Effect.runSync(Queue.offerAll(inbox, items)),
    open: () => { Effect.runSync(SubscriptionRef.set(state, { ...AVAILABLE_CONNECTION_STATE, phase: "connected" })); Effect.runSync(SubscriptionRef.set(session, newSession())); },
    cut: () => { Effect.runSync(SubscriptionRef.set(session, Option.none())); Effect.runSync(SubscriptionRef.set(state, AVAILABLE_CONNECTION_STATE)); },
    close: () => Effect.runPromise(Scope.close(scope, Exit.void)),
  };
}

// ---- state as JSON, as the difference from the last step. Rows keep their identity until they
// change, so an equal reference is an equal value.

const same = (a, b) => a === b;
function difference(before, after, keys) {
  const out = {};
  for (const key of keys) {
    const [old, now] = [before?.[key], after[key]];
    if (same(old, now)) continue;
    if (!Array.isArray(now)) { out[key] = { value: now ?? null, absent: now === undefined }; continue; }
    const at = {};
    now.forEach((row, index) => { if (!same(old?.[index], row)) at[index] = row; });
    out[key] = { length: now.length, at };
  }
  return out;
}
const PROJECTION_KEYS = Object.keys(contracts.OrchestrationV2ThreadProjection.fields);
const SHELL_KEYS = Object.keys(contracts.OrchestrationV2ShellSnapshot.fields);
const threadView = (state) => ({ records: Option.getOrUndefined(state.data), rest: { status: state.status, sequence: state.sequence, error: Option.isSome(state.error), history: state.history }, rows: "visibleTurnItems", keys: PROJECTION_KEYS });
const shellView = (state) => ({ records: Option.getOrUndefined(state.snapshot), rest: { status: state.status, error: Option.isSome(state.error), generation: state.generation, removed: Object.fromEntries(state.removedAt) }, rows: "threads", keys: SHELL_KEYS });

/** Runs one case. `script(run)` calls the steps; each prints a line. */
async function runCase(name, kind, threadId, server, script) {
  const isThread = kind === "thread";
  const tag = isThread ? "orchestration.subscribeThread" : "orchestration.subscribeShell";
  const conn = await connect(tag, isThread ? makeEnvironmentThreadState(threadId) : makeEnvironmentShellState());
  const view = isThread ? threadView : shellView;
  const decode = isThread ? decodeThreadItem : decodeShellItem;
  let last, seen = 0, seenRequests = 0;
  const step = async (action, extra = {}) => {
    await settle();
    // Giving up on the cursor ends in a new subscription, which takes a few more turns.
    // From the third time on it first waits with an error on screen.
    const { status, error } = conn.get();
    const gaveUp = isThread && action.items && (status === "synchronizing" || Option.isSome(error)) && (last?.rest.status === "live" || action.items?.at(-1).kind === "synchronized");
    const held = isThread ? [] : (last?.records?.threads ?? []);
    const removes = (item) => item.kind === "snapshot" || item.kind === "thread.removed" || item.location === "archive";
    const mayRefuse = !isThread && action.items?.some((item) => item.kind === "snapshot-required" || (item.kind === "thread.patched" && (action.items.some(removes) || !held.some((thread) => thread.id === item.threadId))));
    for (let i = 0; conn.sent.length === seen && i < (gaveUp ? 40_000 : mayRefuse ? 60 : 0); i += 1) await new Promise((done) => setTimeout(done, 1));
    const state = conn.get();
    const now = { ...view(state), state };
    const line = { case: name, kind, threadId, do: action, ...extra };
    const inputs = conn.sent.slice(seen);
    seen = conn.sent.length;
    if (inputs.length) line.input = inputs.at(-1);
    line.expect = { rest: now.rest, set: now.records ? difference(last?.records, now.records, now.keys) : null, sameRows: last?.records?.[now.rows] === now.records?.[now.rows] };
    last = now;
    say(JSON.stringify(line) + "\n");
    await flush();
    // The state gave up on its cursor and subscribed again by itself: the server answers.
    if (inputs.length && action.items && server.hasBadText) server.dropText(now.rest.sequence);
    if (inputs.length && action.items) await run.answer(inputs.at(-1));
  };
  const load = { pending: undefined };
  const run = {
    server,
    step,
    items: async (raw) => { if (raw.length) { conn.send(raw.map((item) => { try { return decode(item); } catch (error) { throw new Error(`${name}: ${error.message}\n${JSON.stringify(item).slice(0, 400)}`); } })); await step({ items: raw }); } },
    answer: async (input, partly) => { const items = server.answer(input); await run.items(partly ? items.slice(0, partly(items.length)) : items); },
    open: async (partly) => { conn.open(); await step({ open: true }); await run.answer(conn.sent.at(-1), partly); },
    cut: async () => { conn.cut(); await step({ cut: true }); },
    state: () => last,
    /** Starts a load; its first request, if any, stays open until `page`. */
    load: async (target) => {
      const range = { ...(target.detach ? { detach: true } : {}), ...(target.gap ? { gapSeamItemId: target.gap } : {}), ...(target.runId ? { runId: target.runId } : {}), ...(target.start ? { throughStart: true } : {}) };
      load.pending = { result: undefined };
      const { pending } = load;
      Effect.runFork(conn.controller.loadEarlier(target_, threadId, target.entry, target.work, range).pipe(Effect.map((result) => { pending.result = result; })));
      await settle();
      await step({ load: target }, run.progress());
      return !pending.result;
    },
    progress: () => {
      const request = conn.requests[seenRequests];
      if (request && !load.pending.result) return { request: request.query };
      return { end: load.pending.result };
    },
    /** Answers the open request from the recording. False once the load is over. */
    page: async (pages) => {
      const request = conn.requests[seenRequests];
      const page = pages(request.query);
      if (!page) return false;
      seenRequests += 1;
      request.answer(page);
      await settle();
      await step({ page }, run.progress());
      return !load.pending.result;
    },
  };
  const target_ = target.environmentId;
  await script(run);
  await conn.close();
  say(JSON.stringify({ case: name, kind, end: true }) + "\n");
}

// ---- a server that has the recording: it answers a cursor it holds with a replay, anything else
// with the recorded snapshot and what followed.

function makeServer(kind, batches) {
  const all = batches.flat();
  const sequenceOf = (item) => item.sequence;
  const first = all.find((item) => item.kind === "snapshot");
  const base = kind === "thread" ? first?.snapshotSequence : first?.snapshot.snapshotSequence;
  let events = all.filter((item) => sequenceOf(item) !== undefined);
  let log = all.find((item) => item.kind === "synchronized" && item.eventLogId)?.eventLogId ?? "log-1";
  return {
    base, first, head: 0,
    get events() { return events; },
    /** Made-up text that fits no state. A real server's new snapshot would not contain it. */
    hasBadText: false,
    dropText(after) { const at = events.findIndex((item) => item.kind === "text-delta" && item.sequence > after); if (at >= 0 && at < this.head) { events = events.toSpliced(at, 1); this.head -= 1; } },
    get log() { return log; },
    restoreFromBackup(head) { log = "log-restored"; this.head = head; },
    next(count = 1) { const items = events.slice(this.head, this.head + count); this.head += items.length; return items; },
    get done() { return this.head >= events.length; },
    answer(input) {
      const past = events.slice(0, this.head);
      const cursor = input.afterSequence;
      const newest = past.at(-1)?.sequence ?? base;
      const holds = cursor !== undefined && (input.eventLogId === undefined || input.eventLogId === log) && cursor >= base && cursor <= newest;
      const marker = { kind: "synchronized", ...(input.eventLogId === log ? {} : { eventLogId: log }), ...(kind === "shell" ? { throughSequence: newest } : {}) };
      return holds ? [...past.filter((item) => item.sequence > cursor), marker] : [first, ...past, marker];
    },
  };
}

let seed = 1;
const random = () => { seed = (seed * 1103515245 + 12345) % 2147483648; return seed / 2147483648; };
const upTo = (count) => 1 + Math.floor(random() * count);

const scripts = {
  one_by_one: async (run) => { await run.open(); while (!run.server.done) await run.items(run.server.next()); },
  batches: async (run) => { await run.open(); while (!run.server.done) await run.items(run.server.next(upTo(30))); },
  repeated: async (run) => {
    await run.open(); let sent = [];
    while (!run.server.done) { const items = run.server.next(upTo(8)); await run.items(items); await run.items(items); sent = [...sent, ...items].slice(-40); if (random() < 0.3) await run.items(sent); }
  },
  // Later events no longer fit what the client holds. Text deltas notice; the rest applies as is.
  dropped: async (run) => { await run.open(); while (!run.server.done) { const items = run.server.next(upTo(6)); await run.items(items.filter(() => random() > 0.08)); } },
  cut: async (run) => {
    await run.open();
    while (!run.server.done) {
      await run.items(run.server.next(upTo(12)));
      if (random() > 0.25) continue;
      await run.cut();
      run.server.next(upTo(12));
      await run.open(random() < 0.5 ? (length) => Math.floor(length * random()) : undefined);
      if (random() < 0.5) { await run.cut(); await run.open(); }
    }
    await run.cut(); await run.open();
  },
  // The database went back in time and counts the same numbers again, under a new log id.
  restored: async (run) => {
    await run.open(); await run.items(run.server.next(Math.ceil(run.server.events.length * 0.6)));
    await run.cut(); run.server.restoreFromBackup(Math.floor(run.server.events.length * 0.3)); await run.open();
    while (!run.server.done) await run.items(run.server.next(upTo(20)));
    await run.cut(); await run.open();
  },
};

/** Every way of loading older rows that the recording has pages for, some with events in between. */
function historyScripts(pages) {
  const keyOf = (query) => JSON.stringify([query.cursor, query.view ?? "", query.throughEntryId ?? "", query.detach ?? ""]);
  const held = new Map(pages.map(({ cursor, query, page }) => [keyOf({ cursor, ...query }), page]));
  const find = (query) => held.get(keyOf(query)) ?? held.get(keyOf({ ...query, detach: undefined }));
  const entries = [...new Set(pages.filter(({ query }) => query.throughEntryId && !query.view).map(({ query }) => query.throughEntryId))];
  const all = async (run, target, between = 0) => {
    let open = await run.load(target);
    while (open) { if (between) await run.items(run.server.next(upTo(between))); open = await run.page(find); }
  };
  const rows = (run) => run.state().records.visibleTurnItems;
  const folds = (run) => rows(run).filter((row) => row.item.deferredWork).map((row) => row.sourceItemId);
  const gaps = (run) => (run.state().rest.history.gaps ?? []).map((gap) => gap.seamItemId);
  const finish = async (run) => { for (let i = 0; i < 40 && run.state().rest.history.hasMoreHistory; i += 1) await all(run, { earlier: true }); };
  const rest = async (run) => { while (!run.server.done) await run.items(run.server.next(upTo(25))); };
  return {
    earlier: async (run) => { await run.open(); await all(run, { earlier: true }, 8); await finish(run); await rest(run); await all(run, { earlier: true }); },
    start: async (run) => { await run.open(); await all(run, { start: true }); await rest(run); },
    work: async (run) => { await run.open(); for (const id of folds(run)) await all(run, { work: id }, 8); await finish(run); for (const id of folds(run)) await all(run, { work: id }); await rest(run); },
    gap: async (run) => { await run.open(); await run.items(run.server.next(20)); for (let i = 0; i < 20 && gaps(run).length; i += 1) await all(run, { gap: gaps(run)[0] }, 5); await finish(run); await rest(run); },
    jump: async (run) => {
      await run.open();
      for (const entry of entries) await all(run, { entry, detach: true }, 5);
      for (let i = 0; i < 20 && gaps(run).length; i += 1) await all(run, { gap: gaps(run).at(-1) }, 5);
      await finish(run); await rest(run); await run.cut(); await run.open();
    },
    jump_through: async (run) => { await run.open(); for (const entry of entries) await all(run, { entry }); await rest(run); },
    // A new snapshot arrives while a page is on its way.
    stale: async (run) => {
      await run.open();
      if (!(await run.load({ earlier: true }))) return;
      await run.cut(); run.server.restoreFromBackup(0); await run.open(); await run.page(find); await finish(run);
    },
  };
}

/** Loads pages of random size at random places, from a stand-in for the server's history that has
 * the whole recorded thread. Reaches what no recording does, such as a jump into a gap. */
function randomPaging(first, events) {
  const { projection } = first;
  const all = projection.visibleTurnItems.filter((row) => row.visibility === "local");
  const held = Math.min(8, all.length - 1);
  const rows = all.slice(-held), ids = new Set(rows.map((row) => row.sourceItemId));
  const start = { ...first, historyCursor: `c${all.length - held}`, hasMoreHistory: true, latestLocalTurnOrdinal: Math.max(...all.map((row) => row.item.ordinal)), projection: { ...projection, visibleTurnItems: rows, turnItems: projection.turnItems.filter((item) => ids.has(item.id)) } };
  const answer = (query) => {
    const end = Number(query.cursor.slice(1)), entry = all.findIndex((row) => row.sourceItemId === query.throughEntryId);
    const isJump = query.detach !== undefined && entry >= 0 && entry < end - 6;
    const from = isJump ? Math.max(0, entry - upTo(4) + 1) : Math.max(0, end - upTo(12));
    const more = from > 0;
    // A cursor counts positions, so after new activity its page can hold only rows already here.
    const isShifted = !isJump && more && random() < 0.1;
    const items = isShifted ? all.slice(-2) : all.slice(from, isJump ? Math.min(end, entry + upTo(4)) : end);
    return { snapshotSequence: first.snapshotSequence, items, nextCursor: more ? `c${from}` : null, hasMoreHistory: more, ...(isJump ? { detached: true } : {}), ...(random() < 0.5 && more ? { hasEarlierUserMessage: true } : {}) };
  };
  return [makeServer("thread", [[start], events]), async (run) => {
    await run.open();
    for (let i = 0; i < 40; i += 1) {
      const history = run.state().rest.history;
      const gaps = (history.gaps ?? []).map((gap) => gap.seamItemId);
      const pick = random();
      const target = pick < 0.45 ? { entry: all[Math.floor(random() * all.length)].sourceItemId, detach: random() < 0.85 }
        : pick < 0.75 && gaps.length ? { gap: gaps[Math.floor(random() * gaps.length)] }
        : pick < 0.78 ? { start: true } : { earlier: true };
      let open = await run.load(target);
      while (open) { if (random() < 0.3) await run.items(run.server.next(upTo(4))); open = await run.page(answer); }
      if (random() < 0.06) { await run.cut(); await run.open(); }
    }
  }];
}

/** `wire/gen/record.mjs` does not name its subscriptions: two of the shell and two of each thread.
 * Both get every event, so the first copy of a sequence goes to one and the second to the other. */
function withNames(lines) {
  if (lines[0]?.sub) return lines;
  const copies = new Map(), threads = new Map(), out = [];
  const copy = (key) => { const n = (copies.get(key) ?? 0) + 1; copies.set(key, n); return n; };
  let batch = 0, streaming;
  for (const { tag, part, value } of lines) {
    if (tag !== "orchestration.subscribeShell" && tag !== "orchestration.subscribeThread") continue;
    const isShell = tag.endsWith("Shell");
    if (part === "Input") { const id = isShell ? "shell" : value.threadId; out.push({ sub: `${isShell ? "shell" : `thread-${[...new Set([...threads.keys(), id])].indexOf(id)}`}/${copy(`in ${id}`)}`, part, value }); if (!isShell) threads.set(id, threads.size); continue; }
    if (part !== "Output") continue;
    const plain = isShell ? value : decodeThreadItem(value); // interned ids
    const id = isShell ? "shell" : (plain.projection?.thread.id ?? plain.event?.threadId ?? streaming);
    if (value.event) streaming = id;
    if (value.kind === "synchronized") { for (const n of [1, 2]) if (isShell && copy("shell marker") <= 2) out.push({ sub: `shell/${n}`, part, batch: ++batch, value }); continue; }
    const name = isShell ? "shell" : `thread-${[...threads.keys()].indexOf(id)}`;
    out.push({ sub: `${name}/${((copy(`${name} ${value.sequence ?? value.resolvedRepositoryIdentityRoots ?? "snapshot"}`) - 1) % 2) + 1}`, part, batch: ++batch, value });
  }
  return out;
}

async function runMade(name, kind, sub, batches) {
  const { first, events } = makeServer(kind, batches);
  const thread = sub.input.threadId;
  if (kind === "thread") {
    const { list, wrong, deletion } = madeEvents(first, events);
    for (const [script, made] of [["made", [...events, ...list]], ["made_wrong", [...events, ...list.slice(0, 20), ...wrong]], ["made_deleted", [...events, ...deletion]]]) {
      await runCase(`${name}/${script}`, kind, thread, makeServer(kind, [[first], made]), async (run) => { run.server.hasBadText = true; run.server.head = events.length; await run.open(); while (!run.server.done) await run.items(run.server.next()); await run.cut(); await run.open(); });
    }
  }
  for (let round = 0; round < 12; round += 1) {
    seed = 100 + round;
    if (kind === "thread" && first.historyCursor === undefined && first.projection.visibleTurnItems.length > 12) await runCase(`${name}/paging_${round}`, kind, thread, ...randomPaging(first, events));
    if (kind === "thread") {
      await runCase(`${name}/mixed_${round}`, kind, thread, makeServer(kind, [[first], mixedThread(first, events, random, 150)]), async (run) => { run.server.hasBadText = true; await run.open(); while (!run.server.done) await run.items(run.server.next(upTo(3))); await run.cut(); await run.open(); });
    } else {
      const mixed = mixedShell(first, events, random, 150);
      await runCase(`${name}/mixed_${round}`, kind, thread, makeServer(kind, [[mixed.first]]), async (run) => {
        await run.open();
        for (let i = 0; i < mixed.items.length; ) { const count = upTo(4); await run.items(mixed.items.slice(i, i + count)); i += count; if (random() < 0.05) { await run.cut(); await run.open(); } }
      });
    }
  }
}

for (const file of recordings) {
  const subs = new Map();
  const lines = withNames(fs.readFileSync(file, "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line)));
  for (const line of lines) {
    let sub = subs.get(line.sub);
    if (!sub) subs.set(line.sub, (sub = { batches: new Map(), pages: [] }));
    if (line.part === "Input") sub.input = line.value;
    if (line.part === "Output") sub.batches.set(line.batch, [...(sub.batches.get(line.batch) ?? []), line.value]);
    if (line.part === "Page") sub.pages.push(line.value);
  }
  const recording = file.split("/").at(-1).replace(".jsonl", "");
  for (const [name, sub] of subs) {
    const kind = name.startsWith("shell") ? "shell" : "thread";
    const batches = [...sub.batches.values()];
    if (!batches.flat().some((item) => item.kind === "snapshot")) continue;
    const run = async (script, body) => {
      seed = 1;
      await runCase(`${recording}/${name}/${script}`, kind, sub.input.threadId, makeServer(kind, batches), body);
    };
    const isHuge = batches.flat().length > 3000;
    for (const [script, body] of Object.entries(scripts)) {
      if (isHuge && !["batches", "cut"].includes(script)) continue;
      await run(script, body);
    }
    const isWhole = Number.isInteger(makeServer(kind, batches).base) && batches.flat().find((item) => item.kind === "snapshot").resolvedRepositoryIdentityRoots === undefined;
    if (isWhole && !isHuge && /\/(plain|full)$/.test(name)) await runMade(`${recording}/${name}`, kind, sub, batches);
    if (sub.pages.length) for (const [script, body] of Object.entries(historyScripts(sub.pages))) await run(script, body);
  }
}
await new Promise((done) => process.stdout.write("", done));
process.exit();
