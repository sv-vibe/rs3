// Runs the web's own panel store, table reader and file names on made input, for core/src/files/web_tests.rs.
// usage: node files.mjs <repo root> > ../core/src/files/web.json
import { createRequire } from "node:module";
import { pathToFileURL } from "node:url";

const repo = process.argv[2];
const web = `${repo}/apps/web`;
const { createServer } = await import(pathToFileURL(createRequire(`${web}/package.json`).resolve("vite")).href);
const server = await createServer({
  root: web, configFile: false, logLevel: "error", appType: "custom", server: { middlewareMode: true, ws: false, watch: null }, optimizeDeps: { noDiscovery: true },
  resolve: { alias: { "~": `${web}/src` } },
});
const load = (path) => server.ssrLoadModule(path);
const { filePreviewKind } = await load(`${repo}/packages/shared/src/filePreview.ts`);
const { parseDelimitedPreview } = await load(`${repo}/packages/shared/src/delimitedPreview.ts`);
const { fileContentRevision } = await load(`${repo}/packages/shared/src/fileContentRevision.ts`);
const { inferReviewCommentFenceLanguage } = await load(`${repo}/packages/shared/src/reviewCommentFormat.ts`);
const { buildFileReviewComment } = await load(`${web}/src/reviewCommentContext.ts`);
const { useRightPanelStore } = await load(`${web}/src/rightPanelStore.ts`);
const { useClosedViewStore } = await load(`${web}/src/closedViewStore.ts`);

let seed = 7;
const random = (below) => { seed = (seed * 1103515245 + 12345) % 2147483648; return Math.floor((seed / 2147483648) * below); };
const pick = (list) => list[random(list.length)];

const names = ["a.png", "A.JPG", "x.svg", "v.mp4", "v.m2ts", "v.ts", "s.mp3", "s.opus", "d.pdf", "p.html", "p.HTM", "r.md", "r.mdx", "g.mmd", "f.woff2", "f.ttf", "z.zip", "z.tar.gz", "d.sqlite", "d.db", "o.docx", "o.xlsx", "o.pptx", "o.odt", "o.rtf", "n.ipynb", "c.csv", "src/main.rs", "Makefile", ".gitignore", "a/.env.local", "x.", "go.mod", "w.x y"];
const kinds = names.map((name) => [name, filePreviewKind({ name }), inferReviewCommentFenceLanguage(name)]);
const revisions = ["", "abc", "é😀\r\n"].map((text) => [text, fileContentRevision(text)]);

const pieces = ["a", "bc", " ", ",", ",", ",", ";", ";", '"', '"', '""', "\n", "\n", "\r\n", "\r", "é", "😀", "1.5"];
const texts = ["", "a,b\n1,2\n", "a;b\n1;2", "sep=;\na;b", '"sep=;"\r\na;b\r\n', "\ufeffa,b\n", "a,b\n\n1,2\n\n", '"a;b",c\n"1;2",3', 'x"y,z\n', '"open', ...Array.from({ length: 300 }, () => Array.from({ length: random(24) }, () => pick(pieces)).join(""))];
const tables = texts.flatMap((text) => [",", "\t"].map((delimiter) => [text, delimiter, parseDelimitedPreview(text, delimiter, { maxRows: 100, maxColumns: 1024 })]));

const excerpts = [["src/a.rs", "one\ntwo\r\nthree\rfour\n", 2, 3, ""], ["a.md", "x", 1, 1, " hi "], ["b", "1\n2\n3", 3, 1, "back"], ["b.ts", "1\n2", 2, 9, ""]]
  .map(([filePath, contents, startLine, endLine, text]) => [filePath, contents, startLine, endLine, text, buildFileReviewComment({ id: "c", filePath, startLine, endLine, text, contents })]);

const paths = ["a.rs", "b.rs", "dir/c.rs", "dir/", "d.md", "."];
const panels = Array.from({ length: 24 }, (_, index) => {
  const ref = { environmentId: `e${index}`, threadId: "t" };
  const key = `e${index}:t`;
  useClosedViewStore.setState({ entries: [] });
  return Array.from({ length: 30 }, () => {
    const store = useRightPanelStore.getState();
    const ids = (store.byThreadKey[key]?.surfaces ?? []).map((surface) => surface.id);
    const id = () => pick(ids) ?? "none";
    const steps = {
      open: () => ["open", pick(["diff", "files", "subagents"])], file: () => ["file", pick(paths), pick([null, 0, 7]), pick(["preview", "kept"])], keep: () => ["keep", pick(paths)],
      activate: () => ["activate", id()], close: () => ["close", [id(), id()].slice(random(2))], others: () => ["others", id()], right: () => ["right", id()], all: () => ["all"],
      move: () => ["move", [id(), id()].slice(random(2)), id()], toggle: () => ["toggle"], maximize: () => ["maximize", random(2) === 0],
    };
    const step = steps[pick(["open", "open", "file", "file", "file", "file", "file", "keep", "activate", "close", "close", "others", "right", "all", "move", "move", "toggle", "maximize"])]();
    const [name, first, second, third] = step;
    ({
      open: () => store.open(ref, first), file: () => store.openFile(ref, first, second ?? undefined, third), keep: () => store.keepFile(ref, first), activate: () => store.activateSurface(ref, first),
      close: () => store.closeSurfaces(ref, first), others: () => store.closeOtherSurfaces(ref, first), right: () => store.closeSurfacesToRight(ref, first), all: () => store.closeAllSurfaces(ref),
      move: () => store.moveSurfaces(ref, first, second), toggle: () => store.toggleVisibility(ref), maximize: () => store.setMaximized(ref, first),
    })[name]();
    const panel = structuredClone(useRightPanelStore.getState().byThreadKey[key] ?? { isOpen: false, activeSurfaceId: null, surfaces: [] });
    panel.surfaces.forEach((surface) => delete surface.revealRequestId);
    return { do: step, panel, closed: useClosedViewStore.getState().entries.map((entry) => entry.surface.id) };
  });
});
process.stdout.write(`${JSON.stringify({ kinds, revisions, tables, excerpts, panels })}\n`);
await server.close();
process.exit(0);
