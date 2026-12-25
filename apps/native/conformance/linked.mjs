// node conformance/linked.mjs ../.. > /tmp/linked.json
// RS3_LINKED_CASES=/tmp/linked.json cargo test -p rs3-core linked_matches_web -- --ignored
import { mkdtemp, readdir, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const repo = resolve(process.argv[2]);
const pnpm = join(repo, "node_modules/.pnpm");
const esbuildDir = (await readdir(pnpm)).find((name) => name.startsWith("esbuild@"));
const { build } = await import(pathToFileURL(join(pnpm, esbuildDir, "node_modules/esbuild/lib/main.js")));
const tmp = await mkdtemp(join(tmpdir(), "rs3-linked-"));
const original = join(tmp, "web.mjs");
let web;
try {
  await build({
    stdin: {
      resolveDir: repo,
      contents: `export * from "./packages/client-runtime/src/threadPullRequests.ts";`,
    },
    bundle: true, platform: "node", format: "esm", outfile: original,
    banner: { js: "import { createRequire } from 'node:module'; const require = createRequire(import.meta.url);" },
  });
  web = await import(pathToFileURL(original));
} finally {
  await rm(tmp, { recursive: true });
}

let seed = 814;
const next = (n) => (seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0) % n;
const pick = (items) => items[next(items.length)];
const day = () => new Date(Date.UTC(2026, 0, 1 + next(9))).toISOString();

const cases = Array.from({ length: 256 }, () => {
  const links = Array.from({ length: next(61) }, (_, index) => {
    const number = index + 1;
    const host = pick(["first.invalid", "second.invalid", "first.invalid"]);
    const repository = pick(["team/project", "team/app", "team/project"]);
    const url = `http://${host}/${repository}/-/merge_requests/${number}`;
    const state = pick(["open", "open", "open", "merged", "closed"]);
    const source = pick(["manual", "agent", "stack", "agent", "stack-dismissed", "created"]);
    const snapshot = next(6) === 0 ? null : {
      state, title: `Request ${number}`,
      headBranch: `branch-${next(8)}`, baseBranch: pick(["main", `branch-${next(8)}`]),
      isDraft: next(3) === 0, syncedAt: day(), updatedAt: pick([null, day()]),
      checksState: pick([null, "passing", "pending", "failing"]),
      reviewDecision: pick([null, "approved", "changes-requested", "review-required"]),
      mergeability: pick(["mergeable", "conflicting", "unknown"]),
      mergedAt: state === "merged" ? day() : null, closedAt: state === "closed" ? day() : null,
    };
    return { number, host, repository, url, source, snapshot, linkedAt: day(), stack: null };
  });
  for (const link of links) {
    if (next(4) !== 0) continue;
    const group = links.filter((member) => member.host === link.host && member.repository === link.repository).slice(0, next(8));
    link.stack = {
      id: pick(["a", "b"]), base: "main", number: link.number, url: link.url,
      layers: group.reverse().map((member) => ({ number: member.number, headBranch: "branch", state: "open" })),
    };
  }
  const lines = web.pullRequestListLines(web.resolveThreadPullRequestChains(links));
  const visible = web.visibleThreadPullRequests(links).map((link) => links.indexOf(link));
  const sorts = Object.fromEntries(web.LINKED_PULL_REQUEST_SORTS.map((sort) => [
    sort, web.sortPullRequestListLines(lines, sort).map(({ link, depth, stack }) => [links.indexOf(link), depth, stack?.size ?? null]),
  ]));
  return { links, visible, sorts };
});
process.stdout.write(JSON.stringify(cases));
