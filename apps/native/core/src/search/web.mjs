// Writes what the product's search answers to generated input, which `cargo test` compares with this port.
// usage: node web.mjs <repo root> [cases, default 80] [file]
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chance, lines, load, messageMatches, names, now, phrase, pick, roll, subject, things, typed } from "./made.mjs";

const [repo, count = "80", file = path.join(path.dirname(fileURLToPath(import.meta.url)), "cases.json")] = process.argv.slice(2);
const search = await load(repo, "packages/shared", 'export * from "./src/paletteSearch.ts";');

const folders = ["/home/me/code/rs3", "/Users/me/Work", "C:\\Users\\me\\src\\app", "/mnt/c/Users/me/x", "/root/app", "/var/home/me/a/b", "/srv/www", "D:/games", "/home", "~/code"];
lines(file, Array.from({ length: Number(count) }, () => {
  const threads = Array.from({ length: roll(14) }, (_, index) => subject(index));
  const terms = Array.from({ length: roll(6) }, () => Array.from({ length: 1 + roll(3) }, () => phrase(3)));
  const query = typed([...things, ...threads.flatMap(names), ...terms.flat()]);
  const folded = search.foldSearchQuery(query);
  const [limit, picks] = [pick([3, 20]), chance(2)];
  const matches = messageMatches(threads.map((thread) => thread.id));
  const text = phrase(12);
  return {
    query, now, limit, picks, threads, terms, matches, text,
    ranked: search.rankSearchItems(threads, (thread, options) => search.scoreThreadSearch(folded, thread, now, { ...options, picks })).slice(0, limit).map(({ item, match }) => {
      const hint = match.explain?.();
      return [item.id, match.ranges.map(({ start, end }) => [start, end]), hint ? [hint.label, hint.text, hint.ranges.map(({ start, end }) => [start, end])] : null];
    }),
    named: search.rankSearchItems(terms, (words, options) => search.scoreSearchTerms(folded, words, options)).map(({ item }) => terms.indexOf(item)),
    messages: search.rankMessageMatches(matches, (match) => threads.find((thread) => thread.id === match.thread), folded, now, { withoutTitleMatches: true }).map((match) => match.thread),
    searches: search.messageSearchTokens(query).long.length > 0, picked: search.pickedQuery(query),
    lit: search.findSearchTokenRanges(text, query).map(({ start, end }) => [start, end]),
    folder: pick(folders),
  };
}).map((row) => ({ ...row, words: search.projectSearchPathTerm(row.folder) })));
