// Runs the web's own quoting of responses on made input, for core/src/cite.rs and app/src/timeline/cite.rs.
// usage: node cite.mjs <repo root>
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { pathToFileURL } from "node:url";

const repo = path.resolve(process.argv[2]);
const pnpm = `${repo}/node_modules/.pnpm`;
const esbuild = await import(pathToFileURL(`${pnpm}/${fs.readdirSync(pnpm).find((name) => /^esbuild@/.test(name))}/node_modules/esbuild/lib/main.js`).href);
const web = `${repo}/apps/web/src`;
const shared = `${repo}/packages/shared/src`;
const out = fs.mkdtempSync(path.join(os.tmpdir(), "rs3-cite-"));
await esbuild.build({
  stdin: {
    resolveDir: shared,
    contents: `
      export * as cite from "${shared}/assistantCitations.ts";
      export * as records from "${web}/lib/composerContextRecords.ts";
      export * as select from "${web}/lib/assistantTextSelection.ts";
      export * as pipeline from "${shared}/markdownPipeline.ts";
      export { unified } from "unified"; export { default as remarkParse } from "remark-parse"; export { default as remarkRehype } from "remark-rehype";
      export { ComposerContextRecord } from "@rs3/contracts"; export * as Schema from "effect/Schema";`,
  },
  bundle: true, format: "esm", platform: "node", outfile: `${out}/web.mjs`, logLevel: "error", alias: { "~": web }, jsx: "automatic",
  loader: { ".css": "empty", ".svg": "empty", ".png": "empty", ".wasm": "empty" },
  banner: { js: "import { createRequire as __r } from 'node:module'; const require = __r(import.meta.url);" },
});
globalThis.localStorage ??= undefined;
const { cite, records, select, pipeline, unified, remarkParse, remarkRehype, ComposerContextRecord, Schema } = await import(pathToFileURL(`${out}/web.mjs`).href);
fs.rmSync(out, { recursive: true });

let seed = 11;
const random = (below) => { seed = (seed * 1103515245 + 12345) % 2147483648; return Math.floor((seed / 2147483648) * below); };
const pick = (list) => list[random(list.length)];
const many = (count, make) => Array.from({ length: count }, make);

const bits = ["a", "a", "b", "the ", "The", " ", " ", "  ", "\n", "\n\n", "\t", "\u00a0", "\ufeff", "\u0085", "é", "😀", "👩‍👩‍👧", "ß", "(", ")", "'", "!", "*", "~", "%", "+", "&", "=", "#", "?", "/", "[", "]", "\\", "\"", "漢字", ".", "_", "-", "word ", "same same ", "0"];
const made = (most) => many(random(most) + 1, () => pick(bits)).join("");
const id = () => pick(["m1", "a/b", "../x", ".", "ü d", "x'(y)!*~", "run:1:item:2", "m".repeat(140), "msg_ok-1", "::", "日本"]);
// A selection cannot split a character here, so the cases do not either.
const places = (text) => { const all = [0]; for (const c of text) all.push(all.at(-1) + c.length); return all; };

const selectors = many(120, () => {
  const text = made(60), at = places(text);
  const [start, end] = [pick(at), pick(at)].sort((a, b) => a - b);
  const found = cite.createAssistantTextSelector(text, start, end);
  const ref = { version: 1, environmentId: id(), threadId: id(), messageId: id() };
  const comment = random(3) ? undefined : made(12);
  const whole = found && cite.withAssistantCitationComment({ ...ref, ...found }, comment ?? "");
  // The same quote in a text that has changed since.
  const later = pick([text, text + made(5), made(5) + text, text.replaceAll(" ", "\n "), text.slice(random(5)), text + " " + text]);
  const place = found && cite.findAssistantCitationText(later, found);
  const folded = later.replace(/\s+/g, " ");
  return {
    text, start, end, ref: [ref.environmentId, ref.threadId, ref.messageId], comment: comment ?? null, whole,
    href: whole && cite.formatAssistantCitationHref(whole), label: whole && cite.assistantCitationLabel(whole),
    later, place: place && [folded.slice(0, place.start), folded.slice(place.start, place.end)],
  };
});

const good = selectors.filter((one) => one.href).map((one) => one.href);
const hrefs = many(110, () => {
  let href = pick(good);
  for (let edits = random(3); edits > 0; edits--) {
    const at = random(href.length);
    href = pick([() => href.slice(0, at) + pick(["%", "&", "=", "/", "?", "+", "%zz", "%C3", "9", "#", "&text=x", "&more=1", ""]) + href.slice(at), () => href.slice(0, at) + href.slice(at + 1), () => href.replace("&start=", "&start=9"), () => href.replace("comment=", "note=")])();
  }
  return [href, /\s/.test(href) ? null : cite.parseAssistantCitationHref(href)];
}).filter(([href]) => !/\s/.test(href));

const messages = many(40, () => {
  const text = many(random(4) + 1, () => pick([() => made(6), () => `[Assistant quote](${pick(good)})`, () => "[Assistant quote](rs3-citation://v1/broken)", () => "[x](y)"])()).join(pick(["", " ", "\n"]));
  return [text, cite.collectAssistantCitations(text).map(({ citation, start, end }) => [text.slice(start, end), citation]), cite.assistantCitationsToPlainText(text)];
});

const encode = Schema.decodeUnknownSync(ComposerContextRecord);
const openings = many(40, () => {
  const text = random(2) ? made(30) : many(12, () => made(40)).join(" ");
  const opening = select.captureAssistantMessageOpening(null, text);
  if (!opening) return [text, null];
  const message = id();
  const subagents = many(random(3), () => ({ threadId: "t" + random(9), title: pick(["Subagent", "a [b]\\c\n d", "  "]), ...(random(2) ? {} : { environmentId: "e2" }) }));
  const citation = { version: 1, environmentId: "env", threadId: "th", messageId: message, ...opening };
  const record = records.responseContextRecord({ citation, itemId: "item", subagents });
  encode(record);
  return [text, message, subagents, record];
});
fs.writeFileSync(new URL("../core/src/cite.json", import.meta.url), JSON.stringify({ selectors, hrefs, messages, openings }).replaceAll("},{", "},\n{") + "\n");

// What the web reads of a response it has drawn, from its own Markdown pipeline and a stand-in for the page.
const processor = unified().use(remarkParse).use(pipeline.CHAT_MARKDOWN_REMARK_PLUGINS).use(remarkRehype, { allowDangerousHtml: true }).use(pipeline.CHAT_MARKDOWN_REHYPE_PLUGINS);
const page = (node) => {
  if (node.type === "text") return { nodeType: 3, length: node.value.length, data: node.value };
  if (node.type !== "element" && node.type !== "root") return { nodeType: 8 };
  const tag = node.tagName ?? "article";
  return {
    nodeType: 1, tagName: tag.toUpperCase(), childNodes: (node.children ?? []).map(page), getAttribute: () => null,
    matches: (selector) => selector.split(",").some((one) => one.trim() === tag),
  };
};
const words = ["alpha", "beta", "**bold words**", "*it*", "~~gone~~", "`let x = 1;`", "[a link](https://example.com)", "one & two", "x < y", "é😀", "https://example.com/a", "a\\*b", "&amp;"];
const line = () => many(random(5) + 1, () => pick(words)).join(" ");
const blocks = [
  () => line(), () => `${line()}\n${line()}`, () => `${line()}  \n${line()}`, () => `## ${line()}`, () => `- ${line()}\n- ${line()}\n  - ${line()}`, () => `1. ${line()}\n2. ${line()}\n\n   ${line()}`,
  () => `- [x] ${line()}\n- [ ] ${line()}`, () => `> ${line()}\n>\n> ${line()}`, () => "```rust\nfn main() {\n    let a = 1;\n\n}\n```", () => "    indented\n    code", () => `| a | b |\n| --- | ---: |\n| ${pick(words)} | ${pick(words)} |\n| | 2 |`, () => "---", () => "![picture](https://example.com/a.png)",
];
const readings = many(120, () => many(random(4) + 1, () => pick(blocks)()).join("\n\n")).flatMap((source) => {
  const read = select.captureAssistantMessageOpening(page(processor.runSync(processor.parse(source))), "");
  return !read || read.text.length > 295 ? [] : [[source, read.text.replace(/\s+/g, " ")]];
});
fs.writeFileSync(new URL("../app/src/timeline/cite.json", import.meta.url), JSON.stringify(readings).replaceAll("],[", "],\n[") + "\n");
console.log({ selectors: selectors.length, hrefs: hrefs.length, parsed: hrefs.filter(([, found]) => found).length, messages: messages.length, openings: openings.length, readings: readings.length });
