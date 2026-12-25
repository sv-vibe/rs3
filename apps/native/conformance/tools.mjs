// Writes core/src/state/worklog/tools.json: the names, icons and sentences of rs3's own MCP tools, taken from the
// product by running its code. usage: node tools.mjs <repo root>
import fs from "node:fs";
import { pathToFileURL } from "node:url";
const repo = process.argv[2];
const load = (path) => import(pathToFileURL(`${repo}/packages/${path}`).href);
const { RS3_MCP_TOOL_NAMES, resolveRs3McpToolDefinition } = await load("shared/src/rs3McpToolPresentation.ts");
const { rs3ToolSentence } = await load("client-runtime/src/work-log/rs3ToolSentences.ts");
const { summarizeRs3ToolCalls } = await load("client-runtime/src/rs3ToolSummary.ts");
const { resolveWorkEntryToolPresentation } = await load("client-runtime/src/work-log/presentation.ts");

await load("shared/src/testing/i18n.ts");

const STATUSES = ["inProgress", "completed", "failed", "declined", "stopped"];
const sentences = (toolName, input) => {
  const say = (status) => resolveWorkEntryToolPresentation({ label: "", toolTitle: "", toolLifecycleStatus: status, toolData: { input }, structuredPayload: { type: "dynamic_tool", toolName, input } }).displayName;
  return STATUSES.map(say);
};
const definitions = {}, actions = new Set();
const define = (key, name, input) => {
  const definition = resolveRs3McpToolDefinition(name, input);
  actions.add(definition.summaryAction);
  const texts = rs3ToolSentence(definition.labels);
  const numbered = texts?.changeRequest && ["link-pr", "unlink-pr", "watch-pr", "unwatch-pr"].includes(definition.summaryAction);
  definitions[key] = { action: definition.summaryAction, icon: definition.icon, text: sentences(name, input), ...(numbered ? { numbered: sentences(name, { ...input, number: 7 }).map((text) => text.replace("7", "{n}")) } : {}) };
};
for (const name of RS3_MCP_TOOL_NAMES) define(name, name, {});
define("pull_request_list?query", "pull_request_list", { query: "x" });
define("rs3_mcp_server_update?remove", "rs3_mcp_server_update", { server: null });
define("rs3_thread_configure", "rs3_thread_configure", { modelSelection: {} });
define("rs3_thread_configure?read", "rs3_thread_configure", {});

actions.add("schedule-create").add("schedule-update");
const KEYS = ["taskId", "threadId", "scheduledTaskId", "queuedRunId", "requestId", "worktreePath", "projectId", "cwd", "attachmentId", "name"];
const calls = (count, outcome, input = () => ({})) => Array.from({ length: count }, (_, i) => ({ input: input(i), output: {}, outcome }));
const summaries = {};
for (const action of [...actions].sort()) {
  const say = (list) => summarizeRs3ToolCalls(action, list).label;
  const pair = (outcome) => [say(calls(1, outcome)).replace("1", "#"), say(calls(7, outcome)).replace("7", "#")];
  const by = KEYS.find((key) => say(calls(2, "completed", () => ({ [key]: "same" }))) !== say(calls(2, "completed", (i) => ({ [key]: `other${i}` }))));
  summaries[action] = { done: pair("completed"), tried: pair("failed"), ...(by ? { by } : {}) };
}
const line = (object) => `{\n${Object.entries(object).map(([key, value]) => `${JSON.stringify(key)}: ${JSON.stringify(value)}`).join(",\n")}\n}`;
fs.writeFileSync(new URL("../core/src/state/worklog/tools.json", import.meta.url), `{"definitions": ${line(definitions)},\n"summaries": ${line(summaries)}}\n`);
