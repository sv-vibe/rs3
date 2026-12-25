// Compacts recorded plain values with the server's own code, and writes each next to what the
// TypeScript client restores from it, for `roundtrip` to compare with the Rust decoder.
// usage: node compact-cases.mjs <repo root> <session.jsonl> <out.jsonl>
import fs from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

const [repo, session, out] = process.argv.slice(2).map((path) => resolve(path));
const load = (path) => import(pathToFileURL(path).href);
const Schema = await load(createRequire(`${repo}/packages/contracts/package.json`).resolve("effect/Schema"));
const contracts = await load(`${repo}/packages/contracts/src/index.ts`);
const bodies = await load(`${repo}/packages/shared/src/orchestrationV2DedupedBodies.ts`);
const bounded = await load(`${repo}/packages/shared/src/orchestrationV2BoundedSnapshot.ts`);
const { compactProjectionItemBodiesForWire, compactHistoryPageForWire } = await load(`${repo}/apps/server/src/orchestration-v2/WireProjection.ts`);

const lines = [];
const codec = (name) => {
  const schema = Schema.toCodecJson(contracts[name]);
  const decode = Schema.decodeUnknownSync(schema);
  const encode = Schema.encodeUnknownSync(schema);
  // Through text both ways, since decoding a compact value consumes its ids.
  return { decode: (value) => decode(structuredClone(value)), encode: (value) => JSON.parse(JSON.stringify(encode(value))) };
};
const add = (tag, type, compacted, restore = (value) => value) => {
  const value = type.encode(compacted);
  lines.push({ tag, part: "Output", value, plain: type.encode(restore(type.decode(value))) });
};

const recorded = fs.readFileSync(session, "utf8").trim().split("\n").map((line) => JSON.parse(line)).filter((line) => line.part === "Output");
const of = (tag) => recorded.filter((line) => line.tag === tag).map((line) => line.value);
const COMPACT = { compactShell: true, idTable: true };

const shellItem = codec("OrchestrationV2ShellStreamItem");
let shell;
for (const value of of("orchestration.subscribeShell")) {
  const item = shellItem.decode(value);
  if (item.kind === "snapshot") shell ??= item.snapshot;
  if (["snapshot", "thread.updated"].includes(item.kind)) add("orchestration.subscribeShell", shellItem, { ...item, ...COMPACT });
}
for (const project of shell.projects) add("orchestration.subscribeShell", shellItem, { kind: "project.updated", sequence: 1, project, compactShell: true });
add("orchestration.subscribeShell", shellItem, { kind: "snapshot", snapshot: { ...shell, projects: [], threads: [], archivedThreads: [] }, ...COMPACT });

const { snapshotSequence, schemaVersion, projects, threads } = shell;
// Rows the recording lacks: a settled child thread, and one whose provider is not its model's.
const child = { ...threads[0], id: "child", settledAt: threads[0].createdAt, itemCount: 3, visibleItemCount: 2, providerInstanceId: "other", lineage: { ...threads[0].lineage, parentThreadId: threads[0].id, relationshipToParent: "subagent", rootThreadId: threads[0].id } };
const rows = [...threads, child];
const counts = projects.map((project) => ({ projectId: project.id, count: 2 }));
const plainPages = [
  ["orchestration.getArchivedShellSnapshot", "OrchestrationV2ArchivedShellSnapshot", { schemaVersion, snapshotSequence, projects, threads: rows }],
  ["orchestration.getThreadFamily", "OrchestrationV2ThreadFamily", { snapshotSequence, threads: rows }],
  ["orchestration.getOlderSettledThreads", "OrchestrationV2OlderSettledThreadsPage", { snapshotSequence, threads: rows, counts }],
  ["OrchestrationV2ShellHttpSnapshot", "OrchestrationV2ShellHttpSnapshot", { ...shell, threads: rows }],
];
for (const [tag, name, page] of plainPages) add(tag, codec(name), { ...page, ...COMPACT });

const threadItem = codec("OrchestrationV2ThreadStreamItem");
const historyPage = codec("OrchestrationV2ThreadHistoryPage");
const boundedSnapshot = codec("OrchestrationV2ThreadBoundedSnapshot");
for (const value of of("orchestration.subscribeThread")) {
  if (value.kind !== "snapshot" || value.ids) continue;
  const recordedItem = threadItem.decode(value);
  const { projection } = recordedItem;
  const like = projection.turnItems.find((item) => item.type === "assistant_message");
  const base = Object.fromEntries(Object.entries(like).filter(([key]) => !["type", "messageId", "text", "streaming"].includes(key)));
  const now = projection.updatedAt;
  const long = `**Heading**\nSome [text](https://example.org/a) 👍🏽 ${"word ".repeat(200)}`;
  const file = (n) => ({ path: `src/${n}.ts`, kind: "modified", additions: n, deletions: 1 });
  const subagents = [["short", "running"], [long, "completed"], ["done", "failed"]].map(([text, status], n) => ({
    id: `sub${n}`, threadId: projection.thread.id, runId: null, parentNodeId: "node", origin: "app_owned", createdBy: "agent", driver: "opencode",
    providerInstanceId: "opencode", providerThreadId: null, childThreadId: null, nativeTaskRef: null, prompt: text, title: n === 2 ? "Title" : null,
    model: null, status, result: n === 0 ? null : text, startedAt: null, completedAt: null, updatedAt: now,
  }));
  const extra = [
    ...subagents.map((record) => ({ ...base, id: `item-${record.id}`, type: "subagent", status: record.status, subagentId: record.id, origin: record.origin, driver: record.driver, providerInstanceId: record.providerInstanceId, childThreadId: null, prompt: record.prompt, result: record.result })),
    { ...base, id: "lost", type: "subagent", status: "completed", subagentId: "nobody", origin: "app_owned", driver: "opencode", providerInstanceId: "opencode", childThreadId: null, prompt: "", promptOmitted: true, result: null },
    { ...base, id: "reasoning", type: "reasoning", status: "completed", text: long, streaming: false },
  ];
  const files = [file(1), file(2)];
  const checkpoints = projection.checkpoints.map((checkpoint, n) => ({ ...checkpoint, files, ...(n % 2 ? { filesTotal: { count: 9, additions: 9, deletions: 9 } } : {}) }));
  const withFiles = (item) => {
    const record = checkpoints.find((checkpoint) => checkpoint.id === item.checkpointId);
    return record ? { ...item, files, ...(record.filesTotal ? { filesTotal: record.filesTotal } : {}) } : item;
  };
  const visibleTurnItems = [...projection.visibleTurnItems.map((row) => row.item), ...extra].map(withFiles).map((item, position) => ({
    position, visibility: "local", sourceThreadId: projection.thread.id, sourceItemId: item.id, item,
  }));
  // Another thread's row keeps its markers: its records are not here.
  visibleTurnItems.splice(1, 0, { ...visibleTurnItems[0], visibility: "inherited", sourceThreadId: "elsewhere", item: { ...like, id: "inherited", text: "", textOmitted: true } });
  const local = visibleTurnItems.filter((row) => row.visibility === "local").map((row) => row.item);
  const full = { ...projection, subagents, checkpoints, visibleTurnItems, turnItems: [...local, { ...local[0], id: "hidden" }] };
  for (const smaller of [(p) => p, compactProjectionItemBodiesForWire]) {
    const deduped = bounded.omitLocalVisibleTurnItems(bodies.dedupeSnapshotBodies(smaller(full)));
    const compacted = { ...recordedItem, projection: deduped, turnItemsOmitLocalVisible: true, idTable: true };
    const restore = ({ turnItemsOmitLocalVisible: flag, ...item }) => ({ ...item, projection: bounded.boundedSnapshotProjection({ projection: item.projection, turnItemsOmitLocalVisible: flag }) });
    add("orchestration.subscribeThread", threadItem, compacted, restore);
    const { snapshotSequence: sequence, historyCursor = null, hasMoreHistory = false, latestLocalTurnOrdinal = null } = recordedItem;
    add("OrchestrationV2ThreadBoundedSnapshot", boundedSnapshot, { snapshotSequence: sequence, historyCursor, hasMoreHistory, latestLocalTurnOrdinal, projection: deduped, turnItemsOmitLocalVisible: true, idTable: true }, restore);
    const page = { snapshotSequence: sequence, items: full.visibleTurnItems, nextCursor: null, hasMoreHistory: false, subagents, messages: full.messages };
    const smallPage = bodies.dedupeHistoryPageBodies(smaller === compactProjectionItemBodiesForWire ? compactHistoryPageForWire(page) : page);
    add("OrchestrationV2ThreadHistoryPage", historyPage, { ...smallPage, idTable: true }, bodies.restoreHistoryPageBodies);
  }
}
fs.writeFileSync(out, lines.map((line) => JSON.stringify(line)).join("\n"));
const text = JSON.stringify(lines.map((line) => line.value));
console.log(`${lines.length} cases`, Object.fromEntries(["textOmitted", "filesOmitted", "promptOmitted", "resultOmitted", "compactShell", '"ids"'].map((word) => [word, text.split(word).length - 1])));
