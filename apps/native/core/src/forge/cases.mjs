// Writes cases and the TypeScript originals' answers to them.
// usage: node cases.mjs <product checkout> <file>; then RS3_FORGE_CASES=<file> cargo test -p rs3-core forge -- --ignored
import * as fs from "node:fs";
import { createRequire } from "node:module";
const [root, out] = process.argv.slice(2);
const runtime = `${root}/packages/client-runtime/src`;
const query = await import(`${runtime}/pullRequestQuery.ts`);
const merge = await import(`${runtime}/pullRequestListMerge.ts`);
const usage = await import(`${root}/packages/shared/src/usageMerge.ts`);
const logic = await import(`${root}/apps/web/src/components/pullRequest/pullRequestList.logic.ts`);

let seed = 7;
const random = () => ((seed = (seed * 1103515245 + 12345) % 2147483648) / 2147483648);
const pick = (list) => list[Math.floor(random() * list.length)];
const some = (count, make) => Array.from({ length: Math.floor(random() * (count + 1)) }, make);
const clean = (value) => JSON.parse(JSON.stringify(value));

const values = ["bug", "Bug", '"good first"', "a,b", '"a,b",c', "true", "false", "approved", "changes_requested", "none", "passing", "failure", "pending", "@me", "me", "@otto", "otto", "draft", "pr", "", '"', '\\"x', '"a\\"b"', "area:web", "/path", "x".repeat(210), "🙂".repeat(120), "ä"];
const names = ["label", "-label", "author", "-author", "draft", "-draft", "review", "-review", "checks", "status", "is", "-is", "sort", "type", "area", "-area", "Label", "C", "http", "9x"];
const token = () => pick([() => `${pick(names)}:${pick(values)}`, () => pick(["fix", "cart", '"two words"', '"open', 'a"b c"d', "C:\\\\x", "é", "#12", "-"])])();
const filters = () => clean({ author: pick([undefined, "me", "@me", "otto"]), draft: pick([undefined, "only", "hide"]), review: pick([undefined, "approved", "none"]), checks: pick([undefined, "passing", "failing"]), labels: pick([undefined, [["bug"]], [["Bug", "docs"], ["x"]]]), excludedLabels: pick([undefined, ["wip"]]) });
const parse = Array.from({ length: 6000 }, () => {
  const text = some(5, token).join(pick([" ", "  ", "\t"])), menu = filters(), next = pick([filters(), query.pullRequestMenuFilters(query.parsePullRequestQuery(text).filters, menu)]), reset = random() < 0.1;
  const typed = query.parsePullRequestQuery(text), changed = query.applyPullRequestFilterChange(text, menu, next, reset);
  return { query: text, menu, next: clean(next), reset, answer: [typed.text, typed.filters, query.typedAuthorsConflict(typed.filters)], combined: query.combinePullRequestFilters(menu, typed.filters), changed: [changed.query, changed.filters] };
});

const day = (n) => new Date(1.7e12 + n * 36e5).toISOString();
const entry = (host) => {
  const number = Math.floor(random() * 30) + 1, size = random() < 0.4 ? 0 : Math.floor(random() * 50);
  return clean({ projectId: "p", projectTitle: "P", provider: "gitlab", host, repository: "demo/shop", number, title: pick(["Fix cart", "Add cart discounts", "Bump 12", "Docs"]), url: `https://${host}/${number}`, author: pick([null, { login: "you", name: null, avatarUrl: null }, { login: "Otto", name: null, avatarUrl: null }]), headBranch: pick(["fix", "cart-2"]), baseBranch: "main", state: pick(["open", "open", "merged", "closed"]), isDraft: random() < 0.2, mergeability: pick(["mergeable", "conflicting", "unknown"]), additions: size, deletions: 0, createdAt: day(Math.floor(random() * 20)), updatedAt: day(Math.floor(random() * 20)), viewerReviewRequested: random() < 0.3, labels: pick([[], [{ name: "bug", color: null }], [{ name: "Docs", color: null }, { name: "x", color: null }]]), checksState: pick([undefined, "passing", "failing", "pending"]), reviewDecision: pick([undefined, "approved", "changes-requested", "review-required"]) });
};
const lists = Array.from({ length: 300 }, () => {
  const answers = ["a", "b"].map((environment) => [environment, { viewers: { "h.invalid": pick(["you", "otto"]) }, providers: [], entries: some(25, () => entry("h.invalid")), errors: [], truncated: random() < 0.5, nextCursors: pick([{}, { "h.invalid demo/shop": "2" }]) }]);
  const merged = merge.mergePullRequestLists(answers), text = pick(["cart", "#12", "otto fix", "docs", ""]), narrow = filters(), involvement = pick(["all", "authored", "reviewing"]);
  const urls = (rows) => rows.map((row) => row.url);
  const groups = logic.groupPullRequestsByInvolvement(merged.entries, merged.viewers);
  return {
    answers, text, filters: narrow, involvement, merged: urls(merged.entries), cursors: merged.nextCursors,
    ranked: urls(logic.rankPullRequestMatches(merged.entries.filter((row) => logic.matchesPullRequestQuery(row, text)), text)),
    filtered: urls(merged.entries.filter((row) => logic.matchesPullRequestFilters(row, narrow, logic.pullRequestEntryViewer(row, merged.viewers)))),
    sorted: Object.fromEntries(["ready", "blocked", "updated", "newest", "oldest", "largest", "smallest"].map((sort) => [sort, logic.sortPullRequestGroups(groups, sort, "", undefined, involvement).map((group) => [group.label, urls(group.entries)])])),
  };
});

const summary = (environment) => {
  const sources = some(3, () => ({ fingerprint: clean({ hostId: pick(["h1", "h2"]), provider: pick(["opencode", "codex"]), resolvedHomePath: pick(["/a", "/b"]), volumeId: "v", physicalSourceId: pick([undefined, "disk1", "disk2"]) }), status: pick(["ok", "ok", "partial", "failed", "missing"]), scannedFiles: 1, skippedFiles: 0, malformedRecords: 0, distinctSessions: Math.floor(random() * 9), message: null }));
  const cells = new Map();
  for (const bucket of some(12, () => clean({ day: pick(["2026-01-01", "2026-01-02"]), hourStart: pick([undefined, "2026-01-01T05:00:00.000Z", "2026-01-02T06:00:00.000Z"]), provider: pick(["opencode", "codex"]), model: pick(["m1", "m 2"]), sourcePath: pick([undefined, "/a", "/b"]), records: 2, sessions: 1, totals: { uncachedInputTokens: Math.floor(random() * 1e6), cachedInputTokens: Math.floor(random() * 1e6), cacheCreationTokens: Math.floor(random() * 1e6), outputTokens: Math.floor(random() * 1e6), reasoningTokens: 5 } }))) cells.set(JSON.stringify([bucket.day, bucket.hourStart, bucket.provider, bucket.model, bucket.sourcePath]), bucket);
  return { environmentId: environment, label: environment, summary: { contractVersion: pick([3, 4, 7, 7, 7, 7, 8]), readAt: day(Math.floor(random() * 4)), timeZone: "UTC", sinceDay: "2026-01-01", untilDay: "2026-01-02", scanDurationMs: 1, sources, buckets: [...cells.values()] } };
};
const usages = Array.from({ length: 2000 }, () => {
  const answers = ["a", "b", "c"].slice(0, 1 + Math.floor(random() * 3)).map(summary), merged = usage.mergeUsage(answers, 7);
  const spread = (days, key) => days.map((held) => [held[key], [...held.byProvider].map(([provider, sum]) => [provider, sum.totalTokens])]);
  const wrong = (direction) => merged.contractMismatches.filter((held) => held.direction === direction).map((held) => held.environmentId);
  return { answers, answer: [merged.totalTokens, merged.records, merged.sessions, merged.providers.map((held) => [held.provider, held.totalTokens, held.records, held.sessions]), merged.models.map((held) => [held.provider, held.model, held.tokens, held.records]), spread(merged.daily, "day"), spread(merged.hourly, "hourStart"), wrong("serverBehind"), wrong("clientBehind")] };
});
// This one imports through the web app's own aliases, so it is bundled first.
const esbuild = createRequire(`${root}/node_modules/.pnpm/node_modules/`)("esbuild");
const web = `${root}/apps/web/src`, bundle = `${out}.detail.mjs`;
await esbuild.build({ entryPoints: [`${web}/components/pullRequest/pullRequestDetail.logic.ts`], bundle: true, platform: "node", format: "esm", outfile: bundle, alias: { "~": web }, logLevel: "error", banner: { js: `import { createRequire as rs3 } from "node:module"; const require = rs3(import.meta.url);` } });
const detail = await import(bundle);
fs.rmSync(bundle);
const reviewers = await import(`${runtime}/pullRequestReviewers.ts`);
const actions = await import(`${runtime}/pullRequestActions.ts`);
const person = () => pick([null, { login: "otto", name: null, avatarUrl: null }, { login: "ci", name: null, avatarUrl: null, isBot: true }]);
const kinds = ["merge", "ready", "draft", "close", "reopen", "update-branch", "enable-auto-merge", "disable-auto-merge", "revert", "delete-branch"];
const talks = Array.from({ length: 500 }, () => {
  const ids = Array.from({ length: 20 }, (_, n) => `n${n}`).sort(() => random() - 0.5), note = () => ({ id: ids.pop(), author: person(), body: "b", createdAt: day(Math.floor(random() * 40)), url: null });
  const thread = (path) => clean({ id: `t${random()}`, path, line: path && 3, side: "right", isResolved: random() < 0.4, isOutdated: false, comments: some(3, note), commentCount: pick([undefined, 5]), nextCommentsCursor: pick([undefined, "c"]) });
  const reviewThreads = some(3, () => thread("a.ts")), overviewThreads = some(1, () => thread(null));
  const comments = [...some(6, () => ({ ...note(), kind: pick(["issue-comment", "review"]), path: null, reviewState: pick([null, "APPROVED", "CHANGES_REQUESTED", "dismissed", "COMMENTED"]), approvalConfirmed: pick([undefined, undefined, true, false]) })).map(clean), ...reviewThreads.flatMap((held) => (random() < 0.5 ? held.comments.map((comment) => ({ ...comment, kind: "review-comment", path: "a.ts", reviewState: null })) : []))].sort((a, b) => Date.parse(a.createdAt) - Date.parse(b.createdAt));
  const activity = clean({ currentApprovers: pick([undefined, undefined, [{ login: "otto", name: null, avatarUrl: null }]]), commentCount: comments.length, commentsTruncated: false, comments, reviewThreads, overviewThreads, commits: some(3, () => ({ oid: `${random()}`, messageHeadline: "m", committedDate: day(Math.floor(random() * 40)) })) });
  const items = detail.pullRequestConversationItems(comments, [...reviewThreads, ...overviewThreads]), filter = { bots: random() < 0.5, resolved: random() < 0.5 };
  const names = (list) => list.map((item) => [item.id, item.kind === "comment" ? [] : [item.root, ...item.replies].map((comment) => comment.id), item.moreReplies ?? 0]);
  const listed = () => kinds.filter(() => random() < 0.8), state = pick(["open", "open", "open", "merged", "closed"]);
  const pr = clean({ provider: "gitlab", projectId: "p", projectTitle: "P", host: "h", repository: "a/b", number: 1, title: "t", url: "https://h/a/b/-/merge_requests/1", author: person(), body: "", state, isDraft: random() < 0.3, headBranch: "h", baseBranch: "b", mergeability: pick(["mergeable", "mergeable", "conflicting", "unknown"]), additions: 1, deletions: 1, changedFiles: 1, createdAt: day(-1), updatedAt: day(50), mergedAt: state === "merged" ? day(30) : null, closedAt: state === "open" ? null : day(31), labels: [], reviewers: [], workspaceRoot: "/", autoMergeEnabled: pick([undefined, true, false]), baseComparison: pick([undefined, "behind", "up-to-date"]), checks: some(3, () => ({ name: "c", status: pick(["success", "success", "failure", "pending", "skipped"]), description: null, url: null })), capabilities: { diff: true, comment: true, search: true, actions: listed(), mergeMethods: ["merge", "squash", "rebase"], updateMethods: ["rebase"], deleteBranch: true, review: { inlineComment: true, reply: true, resolve: true, verdicts: [] }, reviewers: { request: true, listCandidates: true } }, viewerPermissions: { actions: listed(), comment: true, resolve: true, verdicts: [], requestReviewers: true, updateMethods: pick([undefined, ["rebase"]]) }, mergeCapabilities: { merge: random() < 0.5, squash: random() < 0.5, rebase: false } });
  const may = (action) => actions.canPerformPullRequestAction(pr, action), states = new Set(pr.checks.map((check) => check.status));
  const checksState = states.has("failure") ? "failing" : states.has("pending") ? "pending" : states.has("success") ? "passing" : null;
  const primary = detail.resolvePullRequestPrimaryControl({ ...pr, autoMergeEnabled: pr.autoMergeEnabled, checksState, hasMergeMethod: actions.allowedPullRequestMergeMethods(pr).length > 0, canMerge: may("merge"), canMarkReady: may("ready"), canEnableAutoMerge: may("enable-auto-merge") });
  const reviews = reviewers.pullRequestReviewerEntries(activity).map((entry) => [entry.author?.login ?? null, entry.reviewState, entry.outdated]);
  return { reviews, activity, detail: pr, filter, items: names(items), filtered: names(detail.filterPullRequestConversationItems(items, filter, "gitlab")), timeline: detail.buildPullRequestTimeline({ ...pr, ...activity }, () => "").map((event) => [event.kind === "review" ? "comment" : event.kind, event.thread?.id ?? event.id]), can: kinds.filter(may), primary };
});
fs.writeFileSync(out, JSON.stringify({ parse, lists, usage: usages, talks }));
console.log(parse.length, lists.length, usages.length, talks.length);
