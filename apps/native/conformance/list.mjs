// Runs the product's own thread list code on generated threads and prints what it gives.
// usage: node list.mjs <repo root> <cases> [seed] (see list.sh)
import fs from "node:fs";
import { createRequire, stripTypeScriptTypes } from "node:module";
import { pathToFileURL } from "node:url";

const [repo, cases, seed = "1"] = process.argv.slice(2);
const client = `${repo}/packages/client-runtime`;
const { resolve } = createRequire(`${client}/package.json`);
const lib = (path) => import(pathToFileURL(resolve(path)).href);
const own = (path) => import(pathToFileURL(`${client}/src/state/${path}.ts`).href);
const Schema = await lib("effect/Schema");
const contracts = await lib("@rs3/contracts");
await import(pathToFileURL(`${repo}/packages/shared/src/testing/i18n.ts`).href);
const [list, sort, settled, inbox, status, models, shells, undo, older, grouping, entities] = await Promise.all(
  ["threadList", "threadSort", "threadSettled", "threadInbox", "threadStatus", "models", "threadShell", "threadUndo", "olderSettledThreads", "projectGrouping", "entities"].map(own),
);

/** The pure middle of a React module: imports what it needs from the packages directly. */
async function dragLogic() {
  const path = `${repo}/apps/web/src/components/Sidebar.logic.ts`;
  const source = fs.readFileSync(path, "utf8");
  const part = source.slice(source.indexOf("const SIDEBAR_MARKER_PREFIX"), source.indexOf("export function applySidebarThreadDrop"));
  const from = (path) => JSON.stringify(pathToFileURL(`${client}/src/state/${path}.ts`).href);
  const code = `import { activeOrderKeyAt, pinOrderKeyBetween, planPinnedReorder } from ${from("threadSort")};
const scopeThreadRef = (a, b) => [a, b], scopedThreadKey = (a) => a.join(":");
${stripTypeScriptTypes(part)}`;
  return import(`data:text/javascript;base64,${Buffer.from(code).toString("base64")}`);
}
const drag = await dragLogic();
const cards = await import(pathToFileURL(`${client}/src/threadRowLayout.ts`).href);
const rowSource = fs.readFileSync(`${repo}/apps/web/src/components/sidebar/SidebarThreadRow.tsx`, "utf8");
const spacer = rowSource.slice(rowSource.indexOf("function withoutStraySpacers"), rowSource.indexOf("const NO_INTENT_PREFETCH"));
const join = rowSource.slice(rowSource.indexOf("const endsOutline ="), rowSource.indexOf("  // In the row layout an end"));
const folderLines = Function("props", "titleLine", "variant", stripTypeScriptTypes(spacer + join) + "return [withoutFolderItems(props.layout[titleLine]), joinedLine];");
function cardCase() {
  const values = ["branch", "environment:compact", "projectName", "spacer", "title", "subagents", "pullRequest", "issues", "agents", "terminals", "unknown"];
  const lines = ["top", "middle", "bottom", "hidden"];
  const stored = chance(0.2) ? {} : Object.fromEntries([...lines.map((name) => [name, Array.from({length: int(6)}, () => pick(values))]), ["keep", chance(0.3) ? ["bottom"] : []]]);
  const layout = cards.resolveSidebarRowLayout(stored);
  const from = int(4), index = int(layout[lines[from]].length || 1), to = int(4), at = int(6);
  const token = layout[lines[from]][index];
  const next = token ? cards.moveSidebarRowToken(layout, token.key, lines[to], at) : layout;
  const titleLine = lines.find((line) => next[line].some((item) => item.id === "title"));
  const folder = folderLines({layout:next}, titleLine, "folder-multiline").map((line) => line.map((item) => item.form ? item.id + ":" + item.form : item.id));
  out("card", {stored, from, index, to, at}, {stored: cards.storedSidebarRowLayout(next), folder});
}
const sidebar = fs.readFileSync(`${repo}/apps/web/src/components/Sidebar.logic.ts`, "utf8");
const foldersSource = sidebar.slice(sidebar.indexOf("export function groupSidebarThreadsByProject"), sidebar.indexOf("export type SidebarTopStatusKind"));
const { groupSidebarThreadsByProject } = await import(`data:text/javascript;base64,${Buffer.from(stripTypeScriptTypes(foldersSource)).toString("base64")}`);

let state = Number(seed) >>> 0;
const random = () => {
  state = (state + 0x6d2b79f5) >>> 0;
  let t = Math.imul(state ^ (state >>> 15), 1 | state);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
const int = (n) => Math.floor(random() * n);
const pick = (items) => items[int(items.length)];
const chance = (p) => random() < p;
const maybe = (p, value) => (chance(p) ? value() : null);
const decodeThread = Schema.decodeUnknownSync(Schema.toCodecJson(contracts.OrchestrationV2ThreadShell));
const decodeProject = Schema.decodeUnknownSync(Schema.toCodecJson(contracts.OrchestrationProjectShell));
const iso = (ms) => new Date(ms).toISOString();
const NOW = Date.parse("2026-12-24T12:00:00.000Z");
// Few different times, so ties are common.
const past = () => iso(NOW - pick([0, 1000, 30_000, 61_000, 90_000, 3_600_000, 7_200_000, 86_400_000, 200_000_000, 400_000_000]));
const orderKey = () => maybe(0.4, () => pick(["b", "bn", "m", "mn", "n", "z", "0b", "0zzn", sort.activeOrderKeyAt(NOW - 3_600_000)]));
const ENVIRONMENTS = ["env-a", "Env-B", "env-c"];
const GROUPS = [
  { id: "g1", name: "Zeta" },
  { id: "G2", name: "alpha", icon: { kind: "emoji", emoji: "🎉" } },
  { id: "g3", name: "Éclair" },
];
const env = (key) => key.replace(":", "/");

function shell(id, environment, ids) {
  const state = pick(["idle", "idle", "completed", "completed", "completed", "running", "running", "waiting", "queued", "preparing", "starting", "failed", "interrupted", "cancelled"]);
  const busy = ["running", "waiting", "queued", "preparing", "starting"].includes(state);
  const hasRun = state !== "idle" || chance(0.5);
  const isSettled = chance(0.25);
  const nested = chance(0.12);
  const parent = nested ? pick(ids) : null;
  const task = () => ({ taskId: `t${int(9)}`, kind: pick(["subagent", "command", "monitor", "background_task"]), ...(chance(0.3) ? { awaited: true } : {}), ...(chance(0.25) ? { needsUserAction: true, ...(chance(0.8) ? { needsUserActionAt: past() } : {}) } : {}) });
  return {
    ...template,
    id, projectId: pick(["p1", "p2", "P3"]), title: `Thread ${id}`, status: state, creationSource: chance(0.1) ? "provider" : "web",
    lineage: { parentThreadId: parent, relationshipToParent: parent ? pick(["subagent", "subagent", "fork"]) : null, rootThreadId: parent ?? id, ...(parent && chance(0.3) ? { sideChat: true } : {}) },
    createdAt: past(), updatedAt: past(), archivedAt: maybe(0.06, past), deletedAt: null,
    latestRunId: hasRun ? "r1" : null, activeRunId: busy && hasRun ? "r1" : null,
    ...(chance(0.9) ? { latestRunRequestedAt: hasRun ? past() : null, latestRunStartedAt: hasRun ? past() : null, latestRunCompletedAt: hasRun && !busy ? past() : null } : {}),
    ...(chance(0.6) ? { activityRunStatus: busy && state !== "queued" ? state : maybe(0.1, () => "running") } : {}),
    latestUserMessageAt: maybe(0.8, past), ...(chance(0.7) ? { latestUserAuthoredMessageAt: maybe(0.8, past) } : {}),
    ...(chance(0.15) ? { pendingBackgroundTasks: [task(), task()].slice(0, 1 + int(2)) } : {}),
    pendingRuntimeRequest: maybe(0.15, () => ({ id: "q", kind: pick(["user_input", "user_input", "command", "permission", "auth_refresh"]), createdAt: past(), ...(chance(0.2) ? { userOnly: true } : {}) })),
    ...(chance(0.2) ? { blockedOnThreadWait: true } : {}), ...(chance(0.2) ? { runningSubagentCount: int(3) } : {}), ...(chance(0.1) ? { latestRunQuiet: true } : {}),
    lastError: state === "failed" ? "broken" : null, lastErrorClass: state === "failed" && chance(0.3) ? "usage_limit" : null,
    interactionMode: chance(0.2) ? "plan" : "default", hasActionableProposedPlan: chance(0.2),
    settledOverride: isSettled ? "settled" : maybe(0.2, () => "active"), settledAt: isSettled ? past() : null, unsettledAt: maybe(0.2, past),
    pinnedAt: maybe(0.2, past), pinOrderKey: orderKey(), activeOrderKey: orderKey(), ...(chance(0.7) ? { activeOrderAt: maybe(0.8, past) } : {}),
    snoozedAt: maybe(0.25, past), snoozedUntil: maybe(0.25, () => (chance(0.3) ? past() : iso(NOW + pick([60_000, 3_600_000, 90_000_000])))),
    ...(chance(0.9) ? { lastVisitedAt: maybe(0.8, past) } : {}), group: maybe(0.3, () => pick(GROUPS)),
    ...(chance(0.05) ? { handoff: { state: "departed", environmentId: pick(ENVIRONMENTS), threadId: pick(ids), handoffId: "h", label: "There", ...pick([{}, { progress: pick(["running", "waiting_for_user", "finished", "unreachable"]) }]) } } : {}),
    ...(chance(0.05) ? { delegatedFrom: { environmentId: pick(ENVIRONMENTS), threadId: pick(ids), title: "Parent" } } : {}),
  };
}

const template = {
  createdBy: "user", providerInstanceId: "opencode", modelSelection: { instanceId: "opencode", model: "m" }, runtimeMode: "full-access",
  branch: null, worktreePath: null, forkedFrom: null, activeProviderThreadId: null, latestVisibleMessage: null, itemCount: 0, visibleItemCount: 0,
};
const out = (kind, input, expect) => process.stdout.write(`${JSON.stringify({ kind, input, expect })}\n`);

// The product remembers threads by id for as long as it runs, so no two cases share one.
let made = 0;
function generated(count) {
  made += 1;
  const ids = Array.from({ length: count }, (_, at) => pick(["a", "B", "c", "-", "9", "Z"]) + pick(["x", "Y", "0", "_"]) + at.toString(36) + made.toString(36));
  const raw = ids.flatMap((id) => { const environment = pick(ENVIRONMENTS); return [{ environment, shell: shell(id, environment, ids) }]; });
  return raw.map(({ environment, shell }) => ({ environment, shell, decoded: decodeThread(shell) }));
}

function present(rows) {
  const asked = new Map(ENVIRONMENTS.map((environment) => [environment, shells.pendingSubagentRequestsByThread(rows.filter((row) => row.environment === environment).map((row) => row.decoded))]));
  const threads = rows.map(({ environment, decoded }) => {
    const request = asked.get(environment).get(decoded.id) ?? null;
    return models.presentThreadShell(environment, decoded, request === "user_only_input" ? "user_input" : request);
  });
  return { threads, asked };
}

const keyOf = (thread) => `${thread.environmentId}/${thread.id}`;
const STATUS = { connecting: "Connecting", reconnecting: "Reconnecting", offline: "Offline", approval: "Approval", input: "Input", action: "NeedsYou", preparing: "SettingUp", working: "Working", waiting: "Waiting", limited: "Limited", failed: "Failed" };
const DOT = { attention: "Attention", failed: "Failed", unread: "Unread", working: "Working" };

function wokeUnseen(thread, now) {
  if (thread.lastVisitedAt === undefined || thread.settledOverride === "settled") return false;
  const woke = settled.threadWokeAt(thread, { now });
  return woke !== null && !(thread.lastVisitedAt != null && Date.parse(thread.lastVisitedAt) >= Date.parse(woke));
}

function layoutEntries(layout, options) {
  const entries = [];
  const items = layout.items.map((item) => ["thread", keyOf(item.thread), item.groupEnd === true]);
  const shelves = [["Working", layout.workingShelfHeaderIndex, layout.workingCount], ["Snoozed", layout.snoozedShelfHeaderIndex, layout.snoozedCount], ["Settled", layout.settledShelfHeaderIndex, layout.settledCount]].filter(([, at]) => at !== null);
  const headings = [...(layout.groupHeadings ?? [])];
  const heading = ({ heading: h }) => ["group", h.section, h.group.id, h.group.icon?.emoji ?? null, h.threadKeys.map(env), h.partial, h.collapsed, h.active, h.dot && DOT[h.dot], h.sharedWakeAt && Date.parse(h.sharedWakeAt)];
  const range = (start, end, sections) => {
    const own = headings.filter((h) => sections.includes(h.heading.section));
    for (let at = start; at <= end; at += 1) {
      while (own.length && own[0].index <= at) entries.push(heading(own.shift()));
      if (at < end) entries.push(items[at]);
    }
  };
  const top = shelves[0]?.[1] ?? items.length;
  if (layout.projectFolders) {
    range(0, layout.projectFolders[0]?.startIndex ?? top, ["pinned"]);
    for (const folder of layout.projectFolders) {
      entries.push(["folder", folder.key, folder.collapsed, folder.dot && DOT[folder.dot]]);
      entries.push(...items.slice(folder.startIndex, folder.startIndex + folder.rowCount));
      if ((!folder.collapsed && folder.hiddenCount > 0) || folder.canShowLess) entries.push(["more", folder.key, folder.hiddenCount]);
    }
  } else range(0, top, ["pinned", "active"]);
  shelves.forEach(([name, at, count], index) => {
    entries.push(["shelf", name, count]);
    range(at, shelves[index + 1]?.[1] ?? items.length, [name.toLowerCase()]);
  });
  if (options.settledOpen && layout.hiddenSettledCount > 0) entries.push(["settled-more", layout.hiddenSettledCount]);
  return entries;
}

function layoutCase() {
  const rows = generated(int(30));
  // The product reads the wall clock in its tracker.
  let clock = NOW;
  const timers = [];
  const [realNow, realTimeout, realClear] = [Date.now, globalThis.setTimeout, globalThis.clearTimeout];
  Date.now = () => clock;
  globalThis.setTimeout = (run, wait) => { timers.length = 0; timers.push({ run, at: clock + wait }); return timers[0]; };
  globalThis.clearTimeout = () => { timers.length = 0; };
  try {
    const tracker = inbox.createInboxReturnTracker();
    const steps = [];
    let current = rows;
    const count = 1 + int(4);
    for (let step = 0; step < count; step += 1) {
      if (step > 0) {
        const next = clock + pick([500, 1500, 2000, 5000, 120_000]);
        while (timers.length && timers[0].at <= next) { clock = timers[0].at; timers.shift().run(); }
        clock = next;
        current = current.map((row) => {
          if (chance(0.6)) return row;
          const next = shell(row.shell.id, row.environment, rows.map((other) => other.shell.id));
          const changed = { ...row.shell, status: next.status, activeRunId: next.activeRunId, latestRunId: next.latestRunId, latestRunCompletedAt: next.latestRunCompletedAt ?? null, activityRunStatus: undefined, lastError: null, ...(chance(0.8) ? { pendingRuntimeRequest: null, pendingBackgroundTasks: [] } : {}), ...(chance(0.2) ? { activeOrderKey: "k", activeOrderAt: iso(clock) } : {}) };
          delete changed.activityRunStatus;
          return { ...row, shell: changed, decoded: decodeThread(changed) };
        });
      }
      const { threads, asked } = present(current);
      const observed = tracker.observe(threads);
      const workingShelf = chance(0.7);
      const folders = chance(0.25) ? [["f1", ["p1"]], ["f2", ["p2", "P3"]]] : null;
      const now = iso(clock);
      const options = {
        workingShelf, folders, open: maybe(0.5, () => (threads.length ? keyOf(pick(threads)) : "none")),
        toggled: ["g1", "G2", "snoozed:g1", "settled:g1", "settled:g3"].filter(() => chance(0.4)),
        workingOpen: chance(0.5), snoozedOpen: chance(0.5), settledOpen: chance(0.6), limit: pick([1, 3, 10]), unloaded: pick([0, 0, 4]),
        projects: maybe(0.3, () => ENVIRONMENTS.flatMap((environment) => ["p1", "P3"].map((project) => `${environment}/${project}`))),
        frontier: maybe(0.3, () => ({ settledAt: past(), ...(chance(0.5) ? { threadId: threads.length ? pick(threads).id : "a" } : {}) })),
        closed: ["f1", "f2"].filter(() => chance(0.3)), all: ["f1", "f2"].filter(() => chance(0.3)),
      };
      const under = new Set(threads.filter((thread) => thread.delegatedFrom && threads.some((parent) => parent.archivedAt === null && parent.id === thread.delegatedFrom.threadId && parent.environmentId === thread.delegatedFrom.environmentId)).map((thread) => entities.threadKey({ environmentId: thread.environmentId, threadId: thread.id })));
      const refs = (projects) => projects.flatMap((projectId) => ENVIRONMENTS.map((environmentId) => ({ environmentId, projectId })));
      const layout = list.buildThreadListItems({
        threads, environmentId: null, now, searchQuery: "", workingShelfEnabled: workingShelf, delegatedUnderParent: under,
        projectRefs: options.projects && options.projects.map((key) => { const [environmentId, projectId] = key.split("/"); return { environmentId, projectId }; }),
        projectFolders: folders && { groups: folders.map(([key, projects]) => ({ key, memberProjectRefs: refs(projects), keepEmpty: key === "f1" })), collapsedKeys: new Set(options.closed), showAllKeys: new Set(options.all) },
        isWorking: observed.isWorking, inboxReturnAt: observed.returnedAt, workingShelfExpanded: options.workingOpen, snoozedShelfExpanded: options.snoozedOpen, settledShelfExpanded: options.settledOpen,
        selectedThreadKey: options.open?.replace("/", ":") ?? null, settledLimit: options.limit, unloadedSettledCount: options.unloaded, toggledGroupKeys: new Set(options.toggled),
        ...(options.frontier ? { isListedSettled: (thread) => older.isListedSettledThread(thread.source, options.frontier) } : {}),
      });
      steps.push({
        rows: current.map(({ environment, shell }) => ({ environment, shell })), now: clock, options,
        expect: {
          requests: ENVIRONMENTS.map((environment) => Object.fromEntries([...asked.get(environment)].map(([id, request]) => [id, { approval: "Approval", user_input: "Input", user_only_input: "UserOnlyInput" }[request]]))),
          threads: threads.map((thread) => [
            settled.effectiveSnoozed(thread, { now }), settled.canSnooze(thread, { now }), Date.parse(settled.threadWokeAt(thread, { now }) ?? "") || null, observed.isWorking(thread),
            (() => {
              const row = status.resolveThreadListRowStatus(thread);
              if (row !== "ready") return row === "working" && thread.goal?.status === "active" ? "Goal" : STATUS[row];
              return wokeUnseen(thread, now) ? "Woke" : status.hasUnseenCompletion(thread) ? "Done" : null;
            })(),
            models.threadRuntimeCanArchive(thread.runtime),
            ["settle", "snooze", "unpin"].map((action) => undo.planThreadUndo(action, thread, { now }).map((step) => [step.action, Date.parse(step.restoreUnsettledAt ?? step.snoozedUntil ?? "") || (step.orderKey ?? null)])),
          ]),
          entries: layoutEntries(layout, options), wake: layout.nextSnoozeWakeAt && Date.parse(layout.nextSnoozeWakeAt),
        },
      });
    }
    return steps;
  } finally {
    [Date.now, globalThis.setTimeout, globalThis.clearTimeout] = [realNow, realTimeout, realClear];
  }
}

function dragCase() {
  const items = [{ kind: "marker", marker: "pinned-header" }];
  let at = 0;
  const section = (name, groupsFirst) => {
    const units = Array.from({ length: int(5) }, () => (chance(0.45) ? "group" : "thread"));
    if (groupsFirst) units.sort();
    for (const unit of units) {
      if (unit === "thread") items.push({ kind: "thread", key: `t${at++}`, section: name });
      else {
        const group = `g${at++}`, collapsed = chance(0.3), shown = collapsed ? int(4) - 1 : -1;
        items.push({ kind: "group", key: `group:${name}:${group}`, section: name, group, ...(collapsed ? { collapsed: true } : {}) });
        for (let member = 0, count = 1 + int(3); member < count; member += 1) items.push({ kind: "thread", key: `t${at++}`, section: name, group, ...(collapsed && member !== shown ? { hidden: true } : {}) });
      }
    }
    return units.length;
  };
  section("pinned", false);
  items.push({ kind: "marker", marker: "pinned-divider" });
  if (section("active", true) === 0) items.push({ kind: "marker", marker: "active-placeholder" });
  if (chance(0.5)) { items.push({ kind: "marker", marker: "working-header" }); section("working", false); }
  if (chance(0.5)) { items.push({ kind: "marker", marker: "snoozed-header" }); section("snoozed", true); }
  items.push({ kind: "marker", marker: "settled-header" });
  if (section("settled", false) === 0) items.push({ kind: "marker", marker: "settled-placeholder" });
  const from = int(items.length), over = int(items.length);
  if (items[from].kind === "marker") return;
  const target = drag.resolveSidebarDropTarget(items, drag.sidebarListItemId(items[from]), drag.sidebarListItemId(items[over]));
  const inSection = (name) => items.filter((item) => item.kind === "thread" && item.section === name).map((item) => item.key);
  const keys = (name, spread) => {
    const ids = inSection(name);
    const given = spread ? sort.generateSpreadPinOrderKeys(ids.length) : ids.map(() => pick(["b", "m", "mn", "n", "t"])).sort();
    return ids.map((id, index) => [id, chance(0.75) ? given[index] : null]);
  };
  const spread = chance(0.6);
  const pinnedKeys = keys("pinned", spread), activeKeys = keys("active", spread).map(([id, key]) => [id, key ?? (chance(0.5) ? sort.activeOrderKeyAt(NOW - 1000) : null)]);
  const threads = items.filter((item) => item.kind === "thread").map((item) => item.key);
  const writable = threads.filter(() => chance(0.9));
  const active = items[from];
  const [pinnedOrder, activeOrder] = [inSection("pinned"), inSection("active")];
  const pinned = active.section === "pinned" ? chance(0.9) : false;
  const realNow = Date.now;
  Date.now = () => NOW;
  let plan = null, group = null;
  if (target && active.kind === "thread") {
    plan = drag.planSidebarThreadDrop({ activeKey: active.key, activeSection: active.section, activePinned: pinned, activeSettled: active.section === "settled", target, pinnedOrder, pinnedKeysById: new Map(pinnedKeys), reorderableKeys: new Set(writable), activeOrder, activeKeysById: new Map(activeKeys) });
  } else if (target) {
    const members = items.filter((item) => item.kind === "thread" && item.group === active.group).map((item) => item.key);
    group = drag.planSidebarGroupMove({ members, target, keysById: new Map(target.section === "pinned" ? pinnedKeys : activeKeys), reorderableKeys: new Set(writable) });
  }
  Date.now = realNow;
  const writes = (assignments) => assignments.map(({ id, orderKey }) => [id, orderKey]);
  out("drag", { items, from, over, pinnedKeys, activeKeys, writable, pinnedOrder, activeOrder, pinned, now: NOW }, {
    target: target && { section: target.section, pinnedOrder: target.pinnedOrder, activeOrder: target.activeOrder, group: target.group, bounds: target.bounds ? [target.bounds.before, target.bounds.after] : null, heir: target.heir ?? null, above: target.above ?? [], stays: target.stays === true },
    group: group && writes(group),
    plan: !plan || plan.kind === "none" ? null : plan.kind === "settle" ? ["settle"] : plan.kind === "pin" ? ["pin", plan.orderKey ?? null, writes(plan.extraAssignments)] : plan.kind === "reorder-pinned" ? ["reorder", writes(plan.assignments)] : ["activate", writes(plan.assignments), plan.unpin, plan.unsettle, plan.unsnooze],
  });
}

function keysCase() {
  const key = () => maybe(0.85, () => pick(["", "", "0"]) + Array.from({ length: 1 + int(4) }, () => pick(["a", "b", "m", "n", "y", "z"])).join(""));
  const pairs = Array.from({ length: 40 }, () => [key(), key()]);
  const names = Array.from({ length: 12 }, () => Array.from({ length: int(5) }, () => pick([..."aAbBzZ019-_ éÉüñ./"])).join(""));
  out("keys", { pairs, count: int(60), times: [0, 1, NOW, NOW - 1], names }, {
    pairs: pairs.map(([a, b]) => sort.pinOrderKeyBetween(a, b)), times: [0, 1, NOW, NOW - 1].map(sort.activeOrderKeyAt), names: names.slice().sort((a, b) => a.localeCompare(b, "en")),
  });
}

function snoozeCase() {
  // Around both changes of the clocks, and any day.
  const now = new Date(pick([Date.parse("2026-03-28T00:00:00Z"), Date.parse("2026-10-24T00:00:00Z"), Date.parse("2026-12-29T00:00:00Z"), NOW]) + int(3 * 1440) * 60_000 + int(60) * 1000);
  const rules = Array.from({ length: 1 + int(6) }, () => (chance(0.4) ? { kind: "after", minutes: pick([1, 30, 60, 90, 180, 1440, 2880, 10_080]) } : { kind: "at", day: pick(["today", "tomorrow", "monday", "sunday", "wednesday", "friday"]), time: pick(["02:30", "01:30", "03:00", "09:00", "14:15", "18:00", "00:30"]) }));
  const time = (date) => `${String(date.getHours()).padStart(2, "0")}:${String(date.getMinutes()).padStart(2, "0")}`;
  const custom = [
    { mode: "duration", amount: pick(["1,5", "2", " 3 ", "0", "-1", "x", "0.5", ""]), unit: pick(["minutes", "hours", "days"]) },
    { mode: "date", date: pick(["2026-03-29", "2026-10-25", "2026-11-01", "2026-12-25", "2026-02-30", "26-1-1", "2027-01-01"]), time: pick(["02:30", "01:30", "09:00", "9:00", "24:00"]) },
  ];
  const wakes = [0, 30_000, 60_000, 59 * 60_000, 61 * 60_000, 25 * 3_600_000, 1e15].map((ahead) => now.getTime() + ahead);
  out("snooze", { now: now.getTime(), rules, custom, wakes }, {
    presets: settled.resolveSnoozePresets(now, { presets: rules, formatTime: time, locale: "en-US" }).map((preset) => [preset.label, preset.whenLabel, Date.parse(preset.snoozedUntil)]),
    custom: custom.map((input) => { const found = settled.resolveCustomSnooze(input, now); return found && Date.parse(found); }),
    wakes: wakes.map((at) => settled.snoozeWakeLabel(iso(Math.min(at, 253402300799000)), { now: now.toISOString() })),
  });
}

function projectsCase() {
  const identity = () => maybe(0.7, () => { const name = pick(["a", "b"]); return { canonicalKey: `gitlab.invalid/${name}`, locator: { source: "git-remote", remoteName: "origin", remoteUrl: `https://gitlab.invalid/${name}` }, ...(chance(0.6) ? { displayName: pick([`team/${name}`, `Team/${name}`]) } : {}), ...(chance(0.5) ? { name } : {}), ...(chance(0.7) ? { rootPath: pick(["/work/a", "/work/a/", "/", "C:\\work\\A", "//host/share", "\\\\host\\share"]) } : {}), ...(chance(0.2) ? { origin: { canonicalKey: "gitlab.invalid/up", ...(chance(0.5) ? { displayName: "Upstream" } : {}) } } : {}) }; });
  const projects = Array.from({ length: int(9) }, (_, at) => ({
    environment: pick(ENVIRONMENTS),
    shell: { id: `p${at}`, title: pick(["a", "b", "Web", "App"]), workspaceRoot: pick(["/work/a", "/work/a/", "/work/a/web", "/work/b", "C:/work/a", "c:\\work\\a\\web", "\\\\host\\share\\x", "/"]), repositoryIdentity: identity(), ...(chance(0.4) ? { sharedId: pick(["s1", "s2", null]) } : {}), defaultModelSelection: null, scripts: [], createdAt: past(), updatedAt: past(), ...(chance(0.3) ? { hasCustomTitle: true } : {}), ...(chance(0.2) ? { pinnedAt: past() } : {}), ...(chance(0.2) ? { archivedAt: past() } : {}) },
  }));
  const mode = pick(["repository", "repository_path", "separate"]);
  const groups = grouping.buildProjectGroups({ projects: projects.map(({ environment, shell }) => ({ ...decodeProject(shell), environmentId: environment })), settings: { sidebarProjectGroupingMode: mode, sidebarProjectGroupingOverrides: {} }, groupScratchProjects: true });
  const at = (ref) => `${ref.environmentId}/${ref.projectId}`;
  const selected = chance(0.5) ? groups.filter(() => chance(0.4)).map((group) => group.key) : ["missing"];
  const rows = Array.from({ length: int(18) }, (_, index) => {
    const source = pick(projects);
    const environment = source?.environment ?? "missing";
    return { environment, shell: { ...shell(`t${index}`, environment, ["parent"]), projectId: source && chance(0.9) ? source.shell.id : "missing" } };
  });
  const open = groups.filter((group) => !group.archived);
  const scope = open.filter((group) => selected.includes(group.key));
  const order = scope.length ? scope : [...open, ...groups.filter((group) => group.archived)];
  const folders = groupSidebarThreadsByProject(order, rows.map(({ environment, shell }) => ({ ...shell, environmentId: environment })),
    (group) => scope.length > 0 || (group.pinned && !group.archived));
  out("projects", { projects, mode, selected, rows }, {
    groups: groups.map((group) => [group.key, group.label, `${group.representative.environmentId}/${group.representative.id}`, group.memberProjectRefs.map(at).sort(), group.pinned, group.archived]),
    folders: folders.map(({ group, threads }) => [group.key, threads.map((thread) => thread.id)]),
  });
}

function olderCase() {
  const rows = generated(int(25));
  const { threads } = present(rows);
  const scopes = ENVIRONMENTS.map((environmentId) => ({ environmentId, projectIds: maybe(0.4, () => ["p1", "p2"].slice(0, 1 + int(2))) }));
  const cuts = new Map(ENVIRONMENTS.map((environment) => [environment, maybe(0.8, () => ({ before: past(), counts: ["p1", "p2", "P3"].map((projectId) => ({ projectId, count: int(6) })), asOfSequence: 1 }))]));
  const frontiers = ENVIRONMENTS.map(() => ({ frontier: maybe(0.8, () => ({ settledAt: past(), ...(chance(0.5) ? { threadId: pick(["a", "b", "B"]) } : {}) })), status: pick(["ready", "ready", "pending", "failed"]) }));
  const shelf = settledFrontier(frontiers);
  out("older", { rows: rows.map(({ environment, shell }) => ({ environment, shell })), scopes, cuts: [...cuts], frontiers }, {
    unloaded: scopes.map((scope) => older.unloadedOlderSettledCount({ scopes: [scope], threads, olderSettled: (id) => { const cut = cuts.get(id); return cut && { before: cut.before, beforeMs: Date.parse(cut.before), counts: new Map(cut.counts.map((c) => [c.projectId, c.count])) }; } })),
    frontier: shelf && [Date.parse(shelf.settledAt), shelf.threadId ?? null],
  });
}
const settledFrontier = (frontiers) => older.settledShelfFrontier(frontiers.map((pages) => ({ older: {}, pages: { reads: [], ...pages } })));

for (let index = 0; index < Number(cases); index += 1) {
  out("layout", {}, layoutCase());
  for (let more = 0; more < 6; more += 1) dragCase();
  keysCase();
  snoozeCase();
  projectsCase();
  olderCase();
  cardCase();
}
