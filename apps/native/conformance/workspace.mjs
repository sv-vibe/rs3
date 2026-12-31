// Prints cases of the product's decisions about workspaces, one JSON line each, for
// `core/src/workspace/tests.rs`. usage: node workspace.mjs <repo root> > cases.jsonl
import { createRequire, registerHooks } from "node:module";
import { pathToFileURL } from "node:url";

// The web app's own imports leave out the extension.
registerHooks({
  resolve: (specifier, context, next) => {
    for (const ending of ["", ".ts", ".tsx", "/index.ts"]) {
      try { return next(specifier + ending, context); } catch (error) { if (!specifier.startsWith(".") || ending === "/index.ts") throw error; }
    }
  },
});

const repo = process.argv[2];
const own = (path) => import(pathToFileURL(`${repo}/${path}`).href);
const lib = (path) => import(pathToFileURL(createRequire(`${repo}/packages/client-runtime/package.json`).resolve(path)).href);
await own("apps/web/src/i18n/initializeI18n.ts");
const Schema = await lib("effect/Schema");
const contracts = await lib("@rs3/contracts");
const Actions = await own("apps/web/src/components/GitActionsControl.logic.ts");
const Toolbar = await own("apps/web/src/components/BranchToolbar.logic.ts");
const Scripts = await own("apps/web/src/projectScripts.ts");
const SharedScripts = await own("packages/shared/src/projectScripts.ts");
const Git = await own("packages/shared/src/git.ts");
const Paths = await own("packages/shared/src/path.ts");
const Projects = await own("packages/client-runtime/src/state/projects.ts");
const AddProject = await own("packages/client-runtime/src/operations/projects.ts");
const Repositories = await own("packages/client-runtime/src/state/threadRepositories.ts");
const Relations = await own("packages/client-runtime/src/state/threadRelationships.ts");
const Subagents = await own("packages/client-runtime/src/state/threadSubagents.ts");
const { changeRequestTerminologyFor } = await own("packages/client-runtime/src/state/vcs.ts");

let seed = 7;
const random = (count) => (seed = (seed * 1103515245 + 12345) % 2147483648) % count;
const pick = (list) => list[random(list.length)];
const some = (list) => list.filter(() => random(2) === 0);
const say = (name, args, expect) => console.log(JSON.stringify({ name, args, expect: expect === undefined ? null : expect }));
const decode = (schema, value) => Schema.decodeUnknownSync(Schema.toCodecJson(schema))(value);

// ---- git

const branches = [null, "main", "feature/x", "rs3/1a2b3c4d", "rs3-1a2b3c4d", "rs3/12345678-1234-4abc-8def-123456789abc", "RS3/1A2B3C4D", "rs3/xyz"];
const count = () => pick([0, 0, 1, 7]);
const pr = () => pick([null, null, { number: 4, title: "T", url: "http://x/4", baseRef: "main", headRef: "f", state: pick(["open", "closed", "merged"]) }]);
const local = () => ({
  isRepo: random(8) > 0, hasPrimaryRemote: random(4) > 0, isDefaultRef: random(3) === 0, refName: pick(branches), hasWorkingTreeChanges: random(2) === 0,
  workingTree: { files: [], insertions: count(), deletions: count() },
  ...pick([{}, { sourceControlProvider: { kind: pick(["gitlab", "other"]), name: "n", baseUrl: "http://x" } }]),
  ...pick([{}, { branchChanges: { baseRef: pick([null, "main"]), insertions: count(), deletions: count() } }]),
});
const remote = () => ({ hasUpstream: random(3) > 0, aheadCount: count(), behindCount: count(), pr: pr(), ...pick([{}, { aheadOfDefaultCount: count() }]) });
for (let i = 0; i < 1500; i += 1) {
  const status = random(40) === 0 ? null : { ...local(), ...remote() };
  const busy = random(8) === 0;
  const primary = status?.hasPrimaryRemote ?? true;
  say("menu", [status, busy], Actions.buildMenuItems(status, busy, primary).map((item) => [item.label, Actions.getMenuActionDisabledReason({ item, gitStatus: status, isBusy: busy, hasPrimaryRemote: primary })]));
  const quick = Actions.resolveQuickAction(status, busy, status?.isDefaultRef ?? false, primary);
  say("quick", [status, busy], [quick.label, quick.kind, quick.action ?? quick.hint ?? null]);
  const action = pick(["push", "commit_push", "commit_push_pr", "create_pr"]);
  const commits = random(2) === 0;
  const copy = Actions.resolveDefaultBranchActionDialogCopy({ action, branchName: "main", includesCommit: commits, terminology: changeRequestTerminologyFor(status) });
  say("confirm", [action, "main", commits, status], [copy.title, copy.description, copy.continueLabel]);
  say("refusal", [action, "main", commits], Actions.resolveFeatureBranchUnavailableReason({ action, branchName: "main", hasWorkingTreeChanges: commits }));
  if (status === null) continue;
  const recorded = pick(branches);
  say("live", [recorded, status], Actions.resolveLiveThreadBranchUpdate({ threadBranch: recorded, gitStatus: status })?.branch);
  const totals = Actions.resolveChangesTotals(status);
  say("totals", [status], [totals.insertions, totals.deletions, totals.baseRef]);
}
for (let i = 0; i < 300; i += 1) {
  const events = Array.from({ length: 1 + random(5) }, () => pick([
    () => ({ _tag: "snapshot", local: local(), remote: pick([null, remote()]) }), () => ({ _tag: "localUpdated", local: local() }), () => ({ _tag: "remoteUpdated", remote: pick([null, remote()]) }),
  ])());
  say("apply", events, events.reduce(Git.applyGitStatusStreamEvent, null));
}

// ---- branches

for (const name of [...branches.slice(1), " rs3/1a2b3c4d ", "rs3/1a2b3c4", "rs3-12345678-1234-4abc-8def-123456789abc", "rs3/12345678-1234-5abc-8def-123456789abc"]) say("temporary", [name], Git.isTemporaryWorktreeBranch(name));
for (const name of ["", "  my new  branch ", "a\tb\n c", "a\u00a0b", "-x-", " / "]) say("sanitize", [name], Git.sanitizeNewRefName(name));
for (const name of ["origin/a/b", "up/stream/a", "main", "/x", "x/", "origin/"]) for (const from of [null, "origin", "up/stream", "x"]) say("local", [name, from], Git.deriveLocalBranchNameFromRemoteRef(name, from ?? undefined));
const roots = ["/work/app", "/work/app/packages/ui", "/work/tree-1", "/work/application", "C:\\work\\app", "c:/work/app/ui", "\\\\host\\share\\app", "/"];
for (const worktree of [null, ...roots]) for (const mode of ["local", "worktree"]) {
  say("locked", [worktree, mode], Toolbar.resolveLockedWorkspaceLabel(worktree, mode));
  for (const flag of [true, false]) for (const other of [true, false]) say("effective", [worktree, flag, mode, other], Toolbar.resolveEffectiveEnvMode({ activeWorktreePath: worktree, hasServerThread: flag, draftThreadEnvMode: mode, preparingWorktree: other }));
  for (const next of [null, "/b"]) say("after", [next, worktree, mode], Toolbar.resolveDraftEnvModeAfterBranchChange({ nextWorktreePath: next, currentWorktreePath: worktree, effectiveEnvMode: mode }));
  for (const branch of [null, "main"]) for (const isRemote of [null, true, false]) for (const origin of [true, false])
    say("trigger", [worktree, mode, branch, isRemote, origin], Toolbar.resolveBranchTriggerLabel({ activeWorktreePath: worktree, effectiveEnvMode: mode, resolvedActiveBranch: branch, resolvedActiveBranchIsRemote: isRemote, startFromOrigin: origin }));
}
for (const project of roots) for (const root of [null, ...roots]) for (const current of [null, "/work/tree-1"]) for (const claimed of [null, ...roots]) {
  const isDefault = random(2) === 0;
  const target = Toolbar.resolveBranchSelectionTarget({ activeProjectCwd: project, activeProjectCheckoutRoot: root ?? undefined, activeWorktreePath: current, refName: { isDefault, worktreePath: claimed } });
  say("target", [project, root, current, claimed, isDefault], [target.checkoutCwd, target.nextWorktreePath, target.reuseExistingWorktree, target.staysInActiveCheckout]);
}

// ---- scripts

const script = (id) => ({ id, name: id, command: `run ${id}`, icon: "play", runOnWorktreeCreate: false });
for (const name of ["Test", "  Run All!  ", "", "---", "A very long name for a script here", "über größe", "test"]) for (const taken of [[], ["test"], ["test", "test-2"], ["a-very-long-name-for-a-s", "script", "run-all"]]) say("script-id", [name, taken], Scripts.nextProjectScriptId(name, taken));
for (const settings of [
  { projectSettingsOverrides: {}, projectScriptOverrides: {}, defaultProjectScripts: [script("d")] }, { projectSettingsOverrides: { p: { defaultProjectScripts: [script("o")] } }, projectScriptOverrides: {}, defaultProjectScripts: [script("d")] },
  { projectSettingsOverrides: { p: {} }, projectScriptOverrides: { p: null }, defaultProjectScripts: [script("d")] }, { projectSettingsOverrides: {}, projectScriptOverrides: { p: [script("l")] }, defaultProjectScripts: [] },
  { projectSettingsOverrides: {}, projectScriptOverrides: { p: [script("l")] }, defaultProjectScripts: [script("d")], projectSettingsFolded: true },
]) for (const scripts of [[], [script("s")]]) say("scripts", [settings, "p", scripts], SharedScripts.resolveProjectScripts(settings, { id: "p", scripts }));
for (const command of ["npm test", "a\nb\r\nc", ""]) say("typed", [command], SharedScripts.projectScriptTerminalInput(command));

// ---- paths

const typed = [...roots, "", " ", "~", "~/", "~/dev", "~/dev/", "~/../x", "~/a/../../b/./c", ".", "./x", "../x/", "..\\x", "a/b", "a\\b", "//srv/share", "//srv/share/a", "///a//b/", "/a/b/", "/a/./b/../c", "/..", "C:", "C:\\", "c:/a/../b", "C:\\a\\", "\\\\srv\\share", "\\\\srv", "/a\\b", "/a b/c ", "dev"];
for (const path of typed) {
  for (const cwd of [null, "/work/app", "C:\\work"]) for (const windows of [true, false]) say("dispatch", [path, cwd, windows], Projects.resolveProjectPathForDispatch(path, cwd, windows ? "win32" : "linux"));
  say("title", [path], Projects.inferProjectTitleFromPath(path));
  say("parent", [path], Projects.getBrowseParentPath(path));
  say("browse", [path], [Projects.getBrowseDirectoryPath(path), Projects.getBrowseLeafPathSegment(path), Projects.appendBrowsePathSegment(path, "next"), AddProject.getAddProjectInitialQuery(path), Paths.normalizeProjectPathForComparison(path)]);
  for (const name of ["", " app ", "a/b"]) say("destination", [path, name], AddProject.getCloneDestinationPath(path, name));
}
for (const url of ["", "git@host:group/app.git", "git@host:app.git", "host:group/app", "ssh://git@host:22/group/app.git", "ssh://git@host/group/a#b.git", "https://host/group/app.git", "https://host/group/app?x=1#y", "https://host", "https://host:8080", "file:///srv/app.git", "/srv/app.git", "/srv/a?b#c", "~/app", "../app/", "C:\\src\\app", "https://host/group/app/", "https://host/.."]) say("clone-name", [url], AddProject.getCloneDirectoryName(url));

// ---- repositories

const choice = (index) => ({ path: `/r/${index}`, name: `r${index}` });
for (const length of [0, 1, 2, 8, 9]) {
  const choices = Array.from({ length }, (_, index) => choice(index));
  for (const list of [null, choices]) for (const chosen of [undefined, [], ["/r/0"], ["/r/1", "/r/0", "/gone"], choices.map((entry) => entry.path)]) {
    const selection = Repositories.resolveWorktreeRepositorySelection({ choices: list?.map((entry) => ({ repositoryPath: entry.path, name: entry.name })) ?? null, chosen });
    say("select", [list, chosen ?? null], [selection.selected, selection.label, selection.needsChoice, selection.strategyRepositories?.map((entry) => entry.path) ?? null]);
  }
}
const at = "2026-01-01T00:00:00.000Z";
const scope = (index) => ({ id: `scope-${index}`, threadId: "t", runId: null, nodeId: "n", parentScopeId: null, providerThreadId: null, kind: "manual", ordinalWithinParent: 0, advancesAppRunCount: false, cwd: pick([`/r/${index}`, `/task/r${index}`, `/task/r1/sub${index}`]), createdAt: at, ...(random(5) ? { repositoryPath: `/r/${index}` } : {}), ...(random(2) ? { label: pick(["b", "A", "a"]) } : {}) });
const checkpoint = (index) => ({ id: `c${index}`, threadId: "t", scopeId: `scope-${random(5)}`, runId: pick([null, "run"]), nodeId: "n", parentCheckpointId: null, providerTurnId: null, ordinalWithinScope: random(9), appRunOrdinal: 1, ref: "r", status: "ready", files: [], capturedAt: at });
for (let i = 0; i < 300; i += 1) {
  const scopes = Array.from({ length: random(6) }, (_, index) => scope(index));
  const checkpoints = Array.from({ length: random(8) }, (_, index) => checkpoint(index));
  const pins = some([0, 1, 2, 7].map(choice));
  const task = pick([null, { anchor: "a", projectId: "p", projectIsWorktree: true, projectPath: "/task/app", projectRoot: "/r/0", root: "/task", repositories: some([1, 2, 3, 4]).map((index) => ({ name: `r${index}`, repositoryPath: `/r/${index}`, worktreePath: `/task/r${index}` })) }]);
  const cwd = pick([null, "/r/1"]);
  const reaches = random(3) > 0;
  const { visible } = Repositories.threadRepositorySections({ changed: Repositories.threadChangedRepositories({ checkpointScopes: scopes, checkpoints }), pinned: pins.map((pin) => ({ repositoryPath: pin.path, name: pin.name })), threadCwd: cwd, showAll: true, taskFolder: task, reachesTracked: reaches });
  say("sections", [scopes, checkpoints, pins, cwd, task, reaches], visible.map((section) => [section.key, section.name, section.cwd, section.origin]));
}

// ---- relations

const statuses = ["idle", "running", "completed", "failed", "interrupted", "rolled_back"];
const minute = () => `2026-01-01T00:${String(10 + random(40))}:00.000Z`;
const ids = ["a", "b", "c", "d", "e", "f"];
const thread = (id) => {
  const relationship = pick([null, "fork", "subagent"]);
  const parent = relationship === null ? null : pick(ids.filter((other) => other !== id));
  const time = minute();
  return {
    id, title: id, projectId: "p", createdBy: "user", creationSource: "web", modelSelection: { instanceId: "opencode", model: "m" }, providerInstanceId: "opencode", runtimeMode: "full-access", interactionMode: "default", branch: null, worktreePath: null,
    activeProviderThreadId: null, forkedFrom: relationship === "fork" && random(2) ? { type: "run", threadId: pick(ids.filter((other) => other !== id)), runId: "r" } : null,
    lineage: { parentThreadId: parent, relationshipToParent: relationship, rootThreadId: "a" }, createdAt: time, updatedAt: time, archivedAt: null, deletedAt: null, settledAt: null, settledOverride: null,
  };
};
const shell = (id) => ({ ...thread(id), latestRunId: pick([null, "run"]), activeRunId: null, status: pick(statuses), ...pick([{}, { activityRunStatus: pick([null, "running", "waiting"]) }]), latestVisibleMessage: null, latestUserMessageAt: null, itemCount: 0, visibleItemCount: 0, pendingRuntimeRequest: null, hasActionableProposedPlan: false });
const subagent = (index) => ({ id: `s${index}`, threadId: "a", runId: null, parentNodeId: "n", origin: "provider_native", createdBy: "agent", driver: "opencode", providerInstanceId: "opencode", providerThreadId: null, childThreadId: pick([null, "b", "c", "x"]), nativeTaskRef: null, prompt: "p", title: null, model: null, status: pick(["idle", "pending", "running", "waiting", "completed", "failed"]), ...(random(2) ? { parked: true } : {}), result: null, startedAt: pick([null, minute()]), completedAt: null, updatedAt: minute() });
const transfer = (index) => ({ id: `t${index}`, type: pick(["fork", "merge_back"]), sourceThreadId: pick(ids), targetThreadId: pick(ids), sourcePoint: { threadId: "a" }, basePoint: null, sourceProviderInstanceId: null, targetProviderInstanceId: null, targetRunId: null, createdBy: "user", error: null, resolution: null, status: pick(["pending", "consumed", "failed"]), createdAt: at, updatedAt: at, consumedAt: null });
for (let i = 0; i < 400; i += 1) {
  const shells = some(ids).map(shell);
  const open = thread("a");
  const subagents = Array.from({ length: random(5) }, (_, index) => subagent(index));
  const transfers = Array.from({ length: random(4) }, (_, index) => transfer(index));
  const threads = shells.map((entry) => decode(contracts.OrchestrationV2ThreadShell, entry));
  const projection = { thread: decode(contracts.OrchestrationV2AppThread, open), subagents: subagents.map((entry) => decode(contracts.OrchestrationV2Subagent, entry)), contextTransfers: transfers.map((entry) => decode(contracts.OrchestrationV2ContextTransfer, entry)) };
  const graph = Relations.deriveThreadRelationshipGraph({ threads, projection });
  const rows = Relations.orderWebThreadLineageRows({ graph, rows: Relations.immediateThreadRelationships(graph, "a"), currentThreadId: "a", mergeTargetThreadId: Relations.resolveMergeBackTargetThreadId(projection) });
  say("relations", [shells, open, subagents, transfers], rows.map((row) => [row.threadId, row.edge.kind, Relations.isParentThreadRelationship(row.edge, "a"), Relations.threadRelationshipRowStatus(graph, row)]));
}

for (let i = 0; i < 600; i += 1) {
  const child = () => ({ environmentId: pick(["n", "m"]), threadId: pick(["b", "c"]), label: "node2", ...pick([{}, { unreachableSince: at }]), ...pick([{}, { awaitingApproval: true }]) });
  const subagents = Array.from({ length: random(6) }, (_, index) => ({ ...subagent(index), ...pick([{}, { childThreadId: null, remoteChild: child() }]) }));
  const known = subagents.map((entry) => decode(contracts.OrchestrationV2Subagent, entry));
  say("remoteTasks", [subagents], Subagents.oneTaskPerRemoteThread(known).map((agent) => [agent.id, Subagents.remoteSubagentStanding(agent)]));
}

const Bindings = await own("apps/web/src/lib/projectScriptKeybindings.ts");
for (const key of [" ", "escape", "a", "f9"]) {
  for (let mask = 0; mask < 32; mask++) {
    const shortcut = { key, modKey: !!(mask & 1), ctrlKey: !!(mask & 2), metaKey: !!(mask & 4), altKey: !!(mask & 8), shiftKey: !!(mask & 16) };
    const command = "script.build.run";
    say("shortcut", [shortcut], Bindings.keybindingValueForCommand([{ command, shortcut }], command));
  }
}
const { parseRs3ProjectFile } = await own("packages/shared/src/rs3ProjectFile.ts");
const current = [{ id: "test", name: "Test", command: "npm test", runOnWorktreeCreate: false, icon: "test" }];
for (const name of ["TEST", "Local", " Build "]) {
  for (const command of ["npm test", " npm run build "]) {
    const contents = JSON.stringify({ scripts: [{ name, command }] });
    const parsed = parseRs3ProjectFile(contents);
    const imports = parsed.scripts.filter(s => !current.some(c => c.command === s.command || c.name.toLowerCase() === s.name.toLowerCase()));
    say("imports", [contents, current], imports.map(s => ({ ...s, id: "", icon: "play", runOnWorktreeCreate: false })));
  }
}

const { formatSubagentDisplayTitle } = await own("packages/client-runtime/src/state/subagentDisplay.ts");
const { orchestrationV2WorktreePending } = await own("packages/shared/src/orchestrationV2ThreadError.ts");
// The low bits of `random` repeat too soon for runs of many fields.
const choose = (list) => list[Math.floor((random(2147483648) / 2147483648) * list.length)];
const parts = ["/root/", "/root", "/", "a", "look_at  it", "_", "éa b", "Subagent:", "SUBAGENT: ", " "];
for (let i = 0; i < 1500; i += 1) {
  const title = Array.from({ length: choose([1, 2, 3, 4, 5]) }, () => choose(parts)).join("");
  say("agentTitle", [title], formatSubagentDisplayTitle(title));
}
for (let i = 0; i < 1500; i += 1) {
  const runs = Array.from({ length: choose([0, 1, 2, 3]) }, (_, index) => ({
    id: `r${index}`, threadId: "a", ordinal: index + 1, providerInstanceId: "opencode", modelSelection: { instanceId: "opencode", model: "m" }, providerThreadId: null, userMessageId: "m", rootNodeId: null, activeAttemptId: null,
    status: choose(["queued", "preparing", "running", "completed", "failed", "interrupted", "cancelled"]), requestedAt: at, startedAt: choose([null, null, `2026-01-01T00:0${choose([0, 1, 2, 3])}:00.000Z`]), completedAt: choose([null, `2026-01-01T00:0${choose([0, 1, 2, 3])}:00.000Z`]), checkpointId: null, contextHandoffId: null,
    ...choose([{}, { workspacePreparation: { type: "root" } }, { workspacePreparation: { type: "worktree", baseRef: "main" } }, { workspacePreparation: { type: "worktree", baseRef: "main" } }]),
  }));
  const path = choose([null, null, null, "/w"]);
  say("lacksWorktree", [path, runs], orchestrationV2WorktreePending(path, runs.map((run) => decode(contracts.OrchestrationV2Run, run))));
}
