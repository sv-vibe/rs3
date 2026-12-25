// What the scripts that compare a port with the product share: the product's TypeScript in one
// bundle, and generated threads and queries.
import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";
import { pathToFileURL } from "node:url";

// Modules that look at the page they run in. Files the bundler would inline are empty.
const page = {
  translations: 'import { initializeGT } from "gt-react"; void initializeGT({ defaultLocale: "en" });',
  env: "export const isElectron = true;",
  editableFocus: "export const isEditableFocused = () => false;",
};
/** Loads a module written in TypeScript, as a file in `folder` would import it. */
export const load = async (repo, folder, entry) => {
  const store = `${repo}/node_modules/.pnpm`;
  const esbuild = createRequire(`${store}/${fs.readdirSync(store).find((name) => name.startsWith("esbuild@"))}/node_modules/esbuild/package.json`)("esbuild");
  const bundle = path.join(process.env.TMPDIR ?? "/tmp", `rs3-web-${process.pid}.mjs`);
  await esbuild.build({
    stdin: { contents: entry, resolveDir: `${repo}/${folder}`, loader: "ts" },
    outfile: bundle, bundle: true, format: "esm", platform: "neutral", mainFields: ["module", "main"], conditions: ["import"], logLevel: "error",
    alias: { "~": `${repo}/apps/web/src` }, loader: { ".css": "empty", ".svg": "empty", ".png": "empty", ".woff2": "empty" }, define: { "import.meta.env": "{}", "process.env.NODE_ENV": '"production"' }, external: ["node:*"],
    plugins: [{
      name: "page",
      setup(build) {
        build.onResolve({ filter: /(^|\/)(translations|env|editableFocus|.*\?[a-z&]+)$/ }, (args) => ({ path: args.path.split("/").at(-1), namespace: "page" }));
        build.onLoad({ filter: /.*/, namespace: "page" }, (args) => ({ contents: page[args.path] ?? "export default undefined;", resolveDir: `${repo}/apps/web` }));
      },
    }],
  });
  globalThis.window ??= globalThis;
  globalThis.document ??= undefined;
  const loaded = await import(pathToFileURL(bundle).href);
  fs.rmSync(bundle);
  return loaded;
};

export const lines = (file, rows) => fs.writeFileSync(file, `[\n${rows.map((row) => JSON.stringify(row)).join(",\n")}\n]\n`);

// A small generator with a fixed seed, so the files only change when the product does.
let seed = 7;
export const roll = (below) => {
  seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
  return Math.floor((seed / 4294967296) * below);
};
export const pick = (from) => from[roll(from.length)];
export const chance = (one) => roll(one) === 0;

export const things = ["thread", "sidebar", "Fix", "the", "GitHub", "VS Code", "JSONSchema", "café", "Cafe\u0301", "Résumé", "naïve", "of", "index.ts", ".env", "ты", "привет", "日本語", "トークン", "ド", "ト\u3099", "किताब", "rs3", "palette", "Julius's", "k8s", "2288", "22889", "a", "in", "model", "drafts", "search", "Compact", "Compaction", "perf:", "🚀", "☃", "Straße", "İstanbul", "vscode", "new", "New thread", "settings", "lakebed", "gomod", "go", "mod"];
export const phrase = (most) => Array.from({ length: 1 + roll(most) }, () => pick(things)).join(pick([" ", " ", " ", "-", "/", "  ", ""]));
export const mistyped = (value) => {
  const at = roll(value.length + 1);
  return pick([value.slice(0, at) + value.slice(at + 1), value.slice(0, at) + pick([..."abetrs1"]) + value.slice(at), value.slice(0, at) + (value[at + 1] ?? "") + (value[at] ?? "") + value.slice(at + 2), value.slice(0, 1 + roll(value.length))]);
};
export const now = 1_790_000_000_000;
export const ago = (days) => now - roll(days * 24) * 3_600_000;
export const subject = (id) => ({
  id: `${id}-8f2c-41aa-9d10`, title: phrase(5), branch: chance(2) ? pick(["rs3/", "rs3-", "feature/", ""]) + pick(["0a1b2c3d", phrase(2)]) : null, projectTitle: chance(4) ? null : phrase(2), environmentLabel: chance(3) ? phrase(1) : null,
  pullRequests: chance(3) ? [{ number: pick([12, 2288, 22889]), title: chance(3) ? null : phrase(3), references: [`owner/repo#${pick([12, 2288])}`, `https://git.test/owner/repo/pull/${pick([12, 2288, 22889])}`] }] : [],
  ...(chance(5) ? { issues: [{ displayKey: pick(["#12", "ENG-12"]), title: phrase(2), scope: "owner/repo", url: "https://git.test/owner/repo/issues/12" }] } : {}),
  activityAt: chance(6) ? null : ago(60),
  opens: chance(3) ? { openedAt: ago(30), score: 1 + roll(9), picks: Array.from({ length: roll(3) }, () => ({ query: pick(things).toLowerCase(), at: ago(30) })) } : null,
  ...(chance(8) ? { untouchedAutomated: true } : {}), ...(chance(4) ? { settled: true } : {}), ...(chance(5) ? { pinned: true } : {}),
});
/** The answers a server gives to a search in messages. */
export const messageMatches = (threads) => threads.filter(() => chance(3)).map((thread) => ({ thread, source: pick(["user", "assistant"]), quality: pick([0.3, 0.8, 1, 1.1, 1.25]), hits: 1 + roll(20), messageCreatedAt: new Date(ago(60)).toISOString() }));
/** Something typed that may or may not be there. */
export const typed = (known) => {
  let query = pick([phrase(2), pick(known), pick(known), pick(["pr 12", "#2288", "issue 12", "eng-12", "owner/repo#12", "https://git.test/owner/repo/pull/2288/files", "2288", "rs3-0a1b", "8f2c-41aa"])]);
  if (chance(3)) query = mistyped(query).toWellFormed();
  return chance(9) ? `"${query}"` : query;
};
export const names = (found) => [found.title, found.branch, found.projectTitle, found.pullRequests[0]?.title].filter(Boolean);
