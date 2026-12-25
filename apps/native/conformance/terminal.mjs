// Prints cases for `src/bin/terminal.rs`: input and what the product's own code makes of it.
// usage: node terminal.mjs <repo root> | rs3-terminal-conformance
import fs from "node:fs";
import { execFileSync } from "node:child_process";
import { createRequire } from "node:module";
import os from "node:os";
import path from "node:path";

const repo = path.resolve(process.argv[2]);
const pnpm = `${repo}/node_modules/.pnpm`;
const esbuild = createRequire(import.meta.url)(`${pnpm}/${fs.readdirSync(pnpm).find((name) => name.startsWith("esbuild@"))}/node_modules/esbuild`);
const folder = fs.mkdtempSync(path.join(os.tmpdir(), "rs3-terminal-"));
const entry = `
export * from "${repo}/packages/terminal-ghostty/src/links.ts";
export { skipTerminalSnapshotContinuation, terminalSequenceStateAfter, chunkTerminalWrite } from "${repo}/packages/contracts/src/terminal.ts";
export { getTerminalLabel, nextTerminalId } from "${repo}/packages/shared/src/terminalLabels.ts";
export { useTerminalUiStateStore } from "${repo}/apps/web/src/terminalUiStateStore.ts";
`;
await esbuild.build({ stdin: { contents: entry, resolveDir: `${repo}/apps/web` }, bundle: true, format: "esm", platform: "node", outfile: `${folder}/original.mjs`, logLevel: "error", tsconfigRaw: {} });
const real = await import(`${folder}/original.mjs`);
fs.rmSync(folder, { recursive: true });

let seed = 7;
const random = (below) => (seed = (seed * 48271) % 2147483647) % below;
const pick = (list) => list[random(list.length)];
const some = (most, make) => Array.from({ length: random(most) + 1 }, make);
const say = (kind, input, expect) => process.stdout.write(`${JSON.stringify({ kind, input, expect })}\n`);

// Links: every string of the product's own tests, the lines of its sources, and made-up lines.
const linesOf = (file) => fs.readFileSync(`${repo}/${file}`, "utf8").split("\n");
const quoted = linesOf("apps/web/src/terminal-links.test.ts").flatMap((line) => [...line.matchAll(/"((?:[^"\\]|\\.)*)"/g)].map((match) => { try { return JSON.parse(match[0]); } catch { return line; } }));
const bits = ["src/a.ts", "./b/c.rs:12:3", "C:\\x\\y.cs(3,7)", "~/notes.md", "[id]/page.tsx", "(home)/x.js", "https://a.invalid/b(c)?d=1.", "file:///tmp/a%20b.txt:3", "'my file.ts'", "\"a b/c d.go\"", "/usr/lib/a b.so", "line 5", " on line 9", ":", ", ", " ", "漢字/ファイル.txt", "[ERROR]", "..", "../..", "e\u0301/x.y:1", "👩‍💻", ">", "node:internal/a:12", "--> ", "a.ts:4-9", "`x/y`", "=", "@scope/pkg@1.2.3", "http://[::1]:80/x"];
const lines = [...quoted, ...linesOf("docs/user/terminal.md"), ...linesOf("apps/web/src/terminal/ghostty/surface.test.ts"), ...linesOf("AGENTS.md"), ...Array.from({ length: 4000 }, () => some(6, () => pick(bits)).join(pick(["", " "])))];
for (const line of lines) {
  const at = (index) => Buffer.byteLength(line.slice(0, index));
  const links = real.extractTerminalLinks(line);
  say("links", line, links.map((link) => ({ kind: link.kind, text: link.text, start: at(link.start), end: at(link.end) })));
  for (const link of links.filter((link) => link.kind === "path" && !link.text.startsWith("file:")).slice(0, 2))
    for (const [cwd, home] of [["/home/me/work", undefined], ["/srv/x/", "/var/me"], ["C:\\Users\\me\\x", undefined]]) say("resolve", [link.text, cwd, home ?? ""], real.resolveTerminalLinkTarget(link.text, cwd, "box", home));
}

// Replays that start inside a sequence.
const parts = ["\x1b[31m", "\x1b]0;title\x07", "\x1bP1$q\x1b\\", "\x1b_G\x1b\\", "text", "漢", "\u0085", "\u0084x", "é", "👩", "\r\n", "\x18", "\\", "\x07", "3", ";", "m", "\x1b", "\x1b\\", "\x9b", "\u{1f600}"];
for (let i = 0; i < 6000; i += 1) {
  const before = some(3, () => pick(parts)).join("");
  const cut = random(before.length) + 1;
  // A state that holds half of a character comes back through JSON only as a number.
  const state = real.terminalSequenceStateAfter(0, before.slice(0, cut));
  const data = some(6, () => pick(parts)).join("");
  if (state !== 0) say("skip", [state, data], real.skipTerminalSnapshotContinuation(state, data));
}
for (const size of [0, 5, 65535, 65536, 65537, 200000]) {
  const data = "a👩".repeat(size).slice(0, size).replace(/[\ud800-\udbff]$/, "");
  say("pieces", data, real.chunkTerminalWrite(data));
}
for (const id of ["term-1", "term-12", "Terminal-3", "term-3-0b7c2f5e-1111-2222-3333-0123456789ab", "term-3-x", "term-", "setup", "terminal-x", "терм-1"]) say("label", id, real.getTerminalLabel(id));
for (let i = 0; i < 50; i += 1) {
  const ids = some(6, () => pick(["term-1", "term-2", "term-3", "terminal-4", "x", "term-3-0b7c2f5e-1111-2222-3333-0123456789ab"]));
  say("next", ids, real.nextTerminalId(ids));
}

// Whole stories of one thread's terminals.
const thread = { environmentId: "env", threadId: "thread" };
for (let story = 0; story < 600; story += 1) {
  const store = real.useTerminalUiStateStore;
  store.getState().removeTerminalUiState(thread);
  const ids = ["term-1", "term-2", "term-3", "term-4", "term-5", "term-6"];
  const steps = some(14, () => {
    const id = pick(ids);
    const step = pick([["add", id], ["split", id, "horizontal"], ["split", id, "vertical"], ["open", random(2) === 0], ["activate", id], ["close", id], ["ensure", id], ["height", random(500)], ["list", ids.filter(() => random(2) === 0), pick(["one", "one", "one", "two"])]]);
    const state = store.getState();
    const [what, first, second] = step;
    if (what === "add") state.newTerminal(thread, first);
    if (what === "split") (second === "vertical" ? state.splitTerminalVertical : state.splitTerminal)(thread, first);
    if (what === "open") state.setTerminalOpen(thread, first);
    if (what === "activate") state.setActiveTerminal(thread, first);
    if (what === "close") state.closeTerminal(thread, first);
    if (what === "ensure") state.ensureTerminal(thread, first, { open: true, active: true });
    if (what === "height") state.setTerminalHeight(thread, first);
    if (what === "list") state.reconcileTerminalIds(thread, first, second);
    return { step, state: structuredClone(store.getState().terminalUiStateByThreadKey["env:thread"] ?? null) };
  });
  say("layout", steps.map(({ step }) => step), steps.map(({ state }) => state));
}
