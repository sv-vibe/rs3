// Writes generated cases with the web app's own answers. usage: see check.sh
import fs from "node:fs";
import { loadWeb } from "./web.mjs";

const [repo, output] = process.argv.slice(2);
const web = await loadWeb(repo, `
export { QrCode, QrSegment } from "@rs3/shared/qrCode";
export * as contracts from "@rs3/contracts";
export * as scoped from "./components/settings/scopedSettings";
export { resolveSettingsScope } from "./components/settings/settingsScope";
export { searchSettings, SETTINGS_SECTION_LABELS } from "./components/settings/settingsSearch";
export * as keys from "./components/settings/KeybindingsSettings.logic";
export { parseKeybindingShortcut, parseKeybindingWhenExpression, DEFAULT_RESOLVED_KEYBINDINGS } from "@rs3/shared/keybindings";
export { applyServerSettingsPatch } from "@rs3/shared/serverSettings";
export { resolveProjectSettings } from "@rs3/shared/projectSettings";
export { formatShortcutKeyParts } from "./keybindings";
export * as background from "@rs3/shared/backgroundActivitySettings";
export * as Schema from "effect/Schema";
export { mSource } from "gt-react";
`);
const { Schema, contracts, mSource } = web;
const codec = (schema) => { const json = Schema.toCodecJson(schema); return { read: Schema.decodeUnknownSync(json), write: Schema.encodeSync(json) }; };
const server = codec(contracts.ServerSettings);
const patches = codec(contracts.ServerSettingsPatch);
const overridesOf = codec(contracts.ProjectSettingsOverrides);
const file = codec(contracts.Rs3ProjectFile);
const background = codec(contracts.BackgroundActivitySettings);

let seed = 7;
const random = () => { seed = (seed * 1103515245 + 12345) % 2147483648; return seed / 2147483648; };
const pick = (items) => items[Math.floor(random() * items.length)];
const some = (table, chance) => Object.fromEntries(Object.entries(table).filter(() => random() < chance).map(([key, values]) => [key, pick(values)]));

const models = [{ instanceId: "opencode", model: "a/b" }, { instanceId: "opencode", model: "c/d", options: [{ id: "variant", value: "high" }] }, { instanceId: "work", model: "a/b" }];
const http = { type: "http", url: "https://mcp.test/", headers: [] };
const servers = [{}, { docs: { transport: http, enabled: true } }, { docs: { enabled: false } }, { files: { transport: { type: "stdio", command: "files", args: ["x"], env: [] }, enabled: false } }];
const project = {
  defaultModelSelection: models, defaultRuntimeMode: ["full-access", "approval-required"], defaultThreadEnvMode: ["local", "worktree"],
  newWorktreesStartFromOrigin: [true, false], worktreeSubmodules: ["skip", "init"].slice(0, 0), defaultAutoPull: [true, false],
  textGenerationModelSelection: models, threadTitleInstructions: ["", "Short"], sourceControlWriterModelSelection: models,
  sourceControlWritingStyle: [{ mode: "custom", customInstructions: "x", followChangeRequestTemplates: false }, { mode: "repo_conventions", customInstructions: "", followChangeRequestTemplates: true }],
  branchNamingMode: ["static", "ai"].slice(0, 1), branchNamePrefix: ["rs3", "me"], pullRequestMergeMethod: ["merge", "squash"],
  sidebarAutoSettleOnMerge: [true, false], sidebarAutoSettleAfterDays: [1, 3, 7], disabledSkills: [{ a: true }, { a: false, b: true }], mcpServers: servers,
  worktreeCleanup: [{ mode: "off" }, { mode: "custom", rules: { worktreeAfterDays: 3, worktreeOnMerge: true, worktreeOnDelete: false, worktreeUnchanged: true, worktreeKeepWhen: "any-local-files", worktreeSettledAfterDays: null } }],
};
for (const key of Object.keys(project)) if (project[key].length === 0) delete project[key];
const machine = {
  automaticGitFetchInterval: [30000, 60000], providerHealthRefreshInterval: [300000], backgroundActivityProfile: ["balanced", "performance"],
  backgroundActivity: [{ schemaVersion: 1, profile: "balanced", overrides: {} }, { schemaVersion: 1, profile: "custom", baseProfile: "performance", overrides: { pauseWhenHostLocked: false } }, { schemaVersion: 1, profile: "battery-saver", overrides: {} }],
  environmentName: ["", "Den"], enablePreviewTunnel: [true, false], keepAwake: [true, false].slice(0, 0),
  providerInstances: [{}, { work: { driver: "opencode", enabled: true, config: { customModels: ["x/y"] } } }, { work: { driver: "opencode", enabled: false } }],
  disabledSkills: [[], ["a"], ["a", "b"]], mcpServers: servers.filter((entry) => !entry.docs || entry.docs.transport),
  storageCleanup: [{ worktreeAfterDays: 5 }, { worktreeOnMerge: true }],
};
for (const key of Object.keys(machine)) if (machine[key].length === 0) delete machine[key];
const usable = (table, reads) => Object.fromEntries(Object.entries(table).flatMap(([key, values]) => {
  const kept = values.filter((value) => { try { return key in reads({ [key]: value }); } catch (error) { console.error(`skipped ${key}: ${String(error.message).split("\n")[0]}`); return false; } });
  return kept.length === 0 ? [] : [[key, kept]];
}));
// Old names for one background activity setting, which only old clients still save.
const { automaticGitFetchInterval: _fetch, providerHealthRefreshInterval: _health, backgroundActivityProfile: _profile, ...saved } = machine;
const projectValues = usable(project, (value) => overridesOf.read(value));
const machineValues = usable({ ...project, ...saved }, (value) => patches.read(value));
const settingsValues = usable({ ...project, ...machine }, (value) => server.read(value));
// A page never plans these over a project: its tools are saved in their own way.
const { disabledSkills: _skills, mcpServers: _servers, ...plannable } = projectValues;
const projects = ["p1", "p2"];
const settings = () => server.read({ ...some(settingsValues, 0.4), projectSettingsOverrides: Object.fromEntries(projects.filter(() => random() < 0.6).map((id) => [id, some(projectValues, 0.35)])) });
const patch = () => ({ ...some(machineValues, 0.2), ...(random() < 0.3 ? { projectSettingsOverrides: { [pick(projects)]: random() < 0.3 ? null : some(projectValues, 0.3) } } : {}) });

// What only old clients read is left out, and background activity is compared by what is in force.
const applied = (next) => {
  const { projectAutoPullOverrides, projectScriptOverrides, automaticGitFetchInterval, providerHealthRefreshInterval, backgroundActivityProfile, ...rest } = server.write(next);
  return { ...rest, backgroundActivity: background.write(web.background.normalizeServerBackgroundActivitySettings(next)) };
};
const cases = [];
const add = (kind, input, expected) => cases.push({ kind, input, expected: expected ?? null });

for (let at = 0; at < 1500; at++) {
  const current = settings();
  const change = patch();
  add("apply", { settings: server.write(current), patch: change }, applied(web.applyServerSettingsPatch(current, patches.read(change))));
  add("access", { patch: change }, contracts.requiredScopesForServerSettingsPatch(patches.read(change)).toSorted());
  add("background", { settings: server.write(current) }, background.write(web.background.normalizeServerBackgroundActivitySettings(current)));
  const held = random() < 0.5 ? null : some({ defaultRuntimeMode: ["approval-required"], baseBranch: ["main"], envMode: ["worktree", "local"], mcpServers: servers.slice(0, 1) }, 0.5);
  let read = null;
  try { read = held && file.read(held); } catch { /* not a project file */ }
  const id = pick([...projects, null]);
  const resolved = web.resolveProjectSettings(current, id, undefined, read ?? undefined);
  add("project", { settings: server.write(current), project: id, file: read && held }, { settings: server.write(resolved.settings), sources: resolved.sources });
}

const member = (environmentId, id, root) => ({ environmentId, id, workspaceRoot: root, physicalProjectKey: `${environmentId}:${root}`, title: "App", environmentLabel: environmentId });
const groups = [{ projectKey: "app", displayName: "App", memberProjects: [member("e1", "p1", "/a"), member("e1", "p2", "/b"), member("e2", "p1", "/a")] }, { projectKey: "solo", displayName: "Solo", memberProjects: [member("e3", "p1", "/s")] }];
const fields = { sourceControlWritingStyle: ["mode", ["customInstructions", "followChangeRequestTemplates"], undefined], defaultModelSelection: [undefined], defaultAutoPull: [undefined], mcpServers: [undefined] };
for (let at = 0; at < 1500; at++) {
  const environments = ["e1", "e2", "e3"].map((id) => ({ environmentId: id, label: id.toUpperCase(), connection: { phase: random() < 0.8 ? "connected" : "offline" }, serverConfig: random() < 0.9 ? { settings: settings(), environment: { serverVersion: "1.0.0" } } : null }));
  const choice = JSON.parse(JSON.stringify({ project: pick(["app", "app", "solo", "gone", undefined]), machine: pick(["e1", "e2", undefined, undefined, "gone"]), checkout: pick([undefined, undefined, undefined, "e1:/a", "e2:/a"]) }));
  const scope = web.resolveSettingsScope(choice, groups, environments);
  const input = { choice, environments: environments.map((environment) => ({ id: environment.environmentId, label: environment.label, connected: environment.connection.phase === "connected", settings: environment.serverConfig && server.write(environment.serverConfig.settings) })) };
  add("scope", { choice }, scope.kind === "unavailable" ? { unavailable: scope.message } : { kind: scope.kind, label: scope.label, environments: scope.environmentIds, checkouts: scope.members.map((item) => item.physicalProjectKey) });
  const answer = (plan) => ({ client: plan.clientPatch, writes: plan.serverWrites.map((write) => ({ environment: write.environmentId, patch: patches.write(write.patch) })), refused: plan.unavailableReason ?? null });
  const change = random() < 0.5 ? some(Object.fromEntries(Object.entries(machineValues).filter(([key]) => key in saved && key !== "disabledSkills" && key !== "mcpServers" || key in plannable)), 0.08) : { ...some(plannable, 0.12), ...(random() < 0.2 ? { timestampFormat: "24-hour" } : {}) };
  const isDevicePage = random() < 0.2;
  const { timestampFormat, ...rest } = change;
  add("plan", { ...input, change, isDevicePage }, answer(web.scoped.planScopedSettingsPatch(scope, environments, { ...patches.read(rest), ...(timestampFormat ? { timestampFormat } : {}) }, { deviceOnly: isDevicePage })));
  const key = pick(Object.keys(fields));
  const field = pick(fields[key]);
  const list = field === undefined ? [] : [field].flat();
  add("clear", { ...input, key, fields: list }, answer(web.scoped.planScopedSettingsClear(scope, environments, [key], field)));
  const found = web.scoped.listProjectOverrides(environments, [key], field);
  add("overriding", { ...input, key, fields: list }, found.map((entry) => [entry.environmentId, entry.projectId]));
  const connected = environments.filter((environment) => environment.connection.phase === "connected" && environment.serverConfig);
  const targets = scope.kind === "unavailable" ? [] : web.scoped.resolveScopedSettingsTargets(scope, connected.filter((environment) => scope.environmentIds.includes(environment.environmentId)));
  add("shown", { ...input, key }, { mixed: web.scoped.scopedSettingsAreMixed(targets, [key]), source: web.scoped.scopedSettingsSource(targets, [key]) });
}

const texts = ["mod+k", "ctrl+shift+p", "cmd+option+esc", "mod+space", "mod++", "++", "+", "", "a", "mod", "mod+a+b", "MOD+K", "mod+ k", "a b", "shift+f12", "mod+arrowup", "mod+,", "control+alt+x", "meta+/", "mod+ +"];
for (const text of texts) {
  const shortcut = web.parseKeybindingShortcut(text);
  add("shortcut", { text }, shortcut && { shortcut, input: web.keys.shortcutToKeybindingInput(shortcut), mac: web.formatShortcutKeyParts(shortcut, "MacIntel"), other: web.formatShortcutKeyParts(shortcut, "Linux") });
}
const words = ["a", "terminalFocus", "!", "&&", "||", "(", ")", "false", "editor.x", "$", "!!", "&"];
for (let at = 0; at < 1500; at++) {
  const text = Array.from({ length: 1 + Math.floor(random() * 8) }, () => pick(words)).join(pick([" ", " ", ""]));
  const node = web.parseKeybindingWhenExpression(text);
  add("when", { text }, node && { node, text: web.keys.whenAstToExpression(node), unknown: web.keys.unknownWhenVariables(node).toSorted() });
}
const defaults = web.DEFAULT_RESOLVED_KEYBINDINGS;
for (let at = 0; at < 150; at++) {
  const bindings = defaults.flatMap((binding) => {
    const roll = random();
    if (roll < 0.9) return [binding];
    if (roll < 0.93) return [];
    if (roll < 0.96) return [{ ...binding, whenAst: { type: "identifier", name: "false" } }];
    return [{ ...binding, shortcut: pick(defaults).shortcut }];
  });
  if (random() < 0.5) bindings.push({ command: "script.runTests.run", shortcut: pick(defaults).shortcut });
  for (const platform of ["Linux", "MacIntel"]) {
    const rows = web.keys.buildKeybindingRows(bindings, platform);
    const plain = rows.map((row) => ({ command: row.command, key: row.key, when: row.when, source: row.source, unassigned: row.isUnassigned, conflicts: row.conflicts, defaultKey: row.defaultKey ?? null, defaultWhen: row.defaultWhen ?? "", bound: row.binding != null }));
    add("rows", { bindings, mac: platform === "MacIntel" }, plain);
    const query = pick(["mod k", "ctrl+k", "terminal", "always", "custom", "unassigned", "script", "cmd+shift", "+", "x y", "Esc"]);
    add("filter", { bindings, mac: platform === "MacIntel", query }, web.keys.filterKeybindingRows(rows, query, mSource, platform).map((row) => rows.indexOf(row)));
    add("groups", { bindings, mac: platform === "MacIntel" }, web.keys.groupKeybindingRows(rows).map((group) => [mSource(group.title), group.rows.map((row) => rows.indexOf(row))]));
  }
}

const text = (value) => mSource(value);
const items = web.searchSettings("e").concat(web.searchSettings("a"), web.searchSettings("i"));
const all = [...new Map(items.map((item) => [`${item.to}#${item.targetId}#${text(item.title)}`, item])).values()];
const entries = all.map((item) => ({ title: text(item.title), page: text(web.SETTINGS_SECTION_LABELS[item.to]), terms: (item.searchTerms ?? []).map(text), secondary: item.secondary ?? false }));
for (const query of ["font", "auto", "  Auto  settle ", "réset", "thread", "git", "merge", "model", "a b", "zzz", "key", "chat font"]) {
  add("search", { query, entries }, web.searchSettings(query, all).map((item) => all.indexOf(item)));
}

for (const url of ["https://host.invalid/pair#token=example", "https://host.invalid/工作/pair#token=example", "a".repeat(271)]) {
  const segments = [web.QrSegment.makeBytes([...Buffer.from(url)])];
  const code = web.QrCode.encodeSegments(segments, web.QrCode.Ecc.LOW, 10, 10, 0, false);
  add("pairing QR", { url }, Array.from({ length: code.size }, (_, y) =>
    Array.from({ length: code.size }, (_, x) => code.getModule(x, y))));
}

fs.writeFileSync(output, JSON.stringify(cases));
const counts = {};
for (const { kind } of cases) counts[kind] = (counts[kind] ?? 0) + 1;
console.error(counts);
