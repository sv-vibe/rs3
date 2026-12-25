// Compares the timeline's lines with those the web app derives from the same records.
// usage: worklog <recording.jsonl> | node worklog.mjs <repo root>
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import readline from "node:readline";
import { pathToFileURL } from "node:url";

const repo = path.resolve(process.argv[2]);
const pnpm = `${repo}/node_modules/.pnpm`;
const esbuild = await import(pathToFileURL(`${pnpm}/${fs.readdirSync(pnpm).find((name) => /^esbuild@/.test(name))}/node_modules/esbuild/lib/main.js`).href);
const web = `${repo}/apps/web/src`;
const client = `${repo}/packages/client-runtime/src`;
const out = fs.mkdtempSync(path.join(os.tmpdir(), "rs3-worklog-"));
await esbuild.build({
  stdin: {
    resolveDir: web,
    contents: `
      import "${repo}/packages/shared/src/testing/i18n.ts";
      export * as rows from "${web}/components/chat/MessagesTimeline.logic.ts";
      export * as session from "${web}/session-logic.ts";
      export * as presentation from "${client}/work-log/presentation.ts";
      export * as icons from "${client}/work-log/entryIcon.ts";
      export * as execution from "${client}/state/threadExecution.ts";
      export * as contracts from "@rs3/contracts";
      export * as Schema from "effect/Schema";`,
  },
  bundle: true, format: "esm", platform: "node", outfile: `${out}/web.mjs`, logLevel: "error",
  alias: { "~": web }, jsx: "automatic", loader: { ".css": "empty", ".svg": "empty", ".png": "empty", ".wasm": "empty" },
  banner: { js: "import { createRequire as __r } from 'node:module'; const require = __r(import.meta.url);" },
});
globalThis.localStorage ??= undefined;
const { rows, session, presentation, icons, execution, contracts, Schema } = await import(pathToFileURL(`${out}/web.mjs`).href);
fs.rmSync(out, { recursive: true });

const decode = Schema.decodeUnknownSync(Schema.toCodecJson(contracts.OrchestrationV2ThreadProjection));
const failed = (entry) => presentation.workEntryDisplayIndicatesToolFailure(entry);

function lineOf(row, root) {
  const step = (entry) => [entry.id, rows.workEntryDisplayLabel(entry, root), icons.workEntryIconName(entry), failed(entry)];
  switch (row.kind) {
    case "message":
      return row.message.role === "user"
        ? ["user", row.message.id, row.groupedWithPrevious ?? false, row.groupedWithNext ?? false, row.continuesSteer ?? false]
        : ["reply", row.message.id, row.showAssistantMeta, row.assistantCopyStreaming, row.suppressEmptyResponse ?? false];
    case "assistant-meta": return [row.kind, row.message.id];
    case "proposed-plan": return [row.kind, row.id];
    case "html-render": return [row.kind, row.htmlRender.title];
    case "sent-message": return [row.kind, row.text];
    case "work": return [row.kind, row.groupedEntries.map(step), row.isExpandedToolGroup, row.displayLabel ?? null];
    case "work-live":
      return [row.kind, rows.liveWorkEntryLabel(row.entry, root, row.active), row.groupedEntries.map(step), row.expanded, row.active, row.thought ? presentation.liveThoughtLine(row.thought.detail ?? "") : null];
    case "working": return [row.kind, row.compacting ?? false, row.agents ? [row.agents.running, row.agents.expanded] : null];
    case "thinking": return [row.kind, Number(row.label?.match(/\d+/)?.[0] ?? (row.label ? 1 : 0)), row.groupId ? row.expanded : null];
    case "work-toggle": return [row.kind, row.summary, row.hiddenCount, row.expanded, row.toolSurface ?? icons.toolGroupSummaryIconName(row.summaryKind), row.hasFailure];
    case "viewed-images": return [row.kind, row.images.map((image) => [image.path, image.pending])];
    case "turn-fold": return [row.kind, row.label, row.expanded, row.agents?.running ?? 0, row.deferredWorkItemIds ?? []];
    case "attempt-fold": return [row.kind, row.expanded, [...row.deferredWorkItemIds]];
    case "context-compaction": return [row.kind, row.label, row.title ?? null, row.tokenCounts ? [row.tokenCounts.before, row.tokenCounts.after] : null, row.active, row.failed ?? false, row.compacted ?? false];
    case "event":
      return row.projectedItem.item.type === "subagent"
        ? ["subagents", (row.subagents ?? [row.projectedItem]).map(({ item }) => item.id), row.agentDisclosure ? [row.agentDisclosure.count, row.agentDisclosure.expanded] : null]
        : ["event", row.projectedItem.item.id, row.resourceSummary ?? false, row.stoppedBy?.threadId ?? null];
    default: return [row.kind];
  }
}

let views = 0, lines = 0;
const wrong = new Map();
for await (const text of readline.createInterface({ input: process.stdin })) {
  const { name, root, projection: raw, views: shown } = JSON.parse(text);
  const projection = decode(raw);
  const run = execution.deriveThreadActivityRun(projection);
  const runlessAt = execution.deriveRunlessWorkStartedAt(projection);
  const active = ["preparing", "queued", "starting", "running", "waiting"].includes(run?.status);
  const approvals = projection.runtimeRequests.filter((request) => request.status === "pending" && request.kind !== "user_input");
  const timelineEntries = session.deriveTimelineEntriesFromVisibleTurnItems({ visibleTurnItems: projection.visibleTurnItems, optimisticMessages: [], attempts: projection.attempts, nodes: projection.nodes, plans: projection.plans });
  for (const { folds, lines: ours } of shown) {
    views += 1;
    const theirs = rows.deriveMessagesTimelineRows({
      toolCallVisibility: folds.visibility, timelineEntries, latestRun: run, runningRunId: active && run.status !== "queued" ? run.runId : null, isWorking: active || runlessAt !== null, runlessWorkActive: runlessAt !== null,
      expandedRunIds: new Set(folds.runs), expandedAttemptIds: new Set(folds.attempts), expandedWorkGroupIds: new Set(folds.groups),
      pendingApprovalRequestIds: new Set(approvals.map((request) => request.id)), activeTurnStartedAt: null, turnDiffSummaries: [], supportsConversationRollback: false,
    }).map((row) => ({ id: row.id, continues: row.continuesWorkLog ?? false, shown: lineOf(row, root) }));
    lines += theirs.length;
    for (let at = 0; at < Math.max(ours.length, theirs.length); at += 1) {
      const [mine, other] = [ours[at], theirs[at]].map((line) => JSON.stringify(line ?? null));
      if (mine === other) continue;
      const key = `${theirs[at]?.shown[0]}/${ours[at]?.shown[0]}`;
      if (!wrong.has(key)) wrong.set(key, []);
      wrong.get(key).push(`${name} line ${at}\n  web:  ${other.slice(0, 600)}\n  here: ${mine.slice(0, 600)}`);
      if (ours[at]?.id !== theirs[at]?.id) break;
    }
  }
}
console.log(`${views} views, ${lines} lines`);
for (const [key, found] of wrong) console.log(`-- ${key}: ${found.length} differ, the first: ${found[0]}`);
process.exitCode = wrong.size ? 1 : 0;
