// Loads modules of the web app, bundled for node with the product repo's own esbuild.
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createRequire } from "node:module";
import { pathToFileURL } from "node:url";

/** `exports` is the text of a module whose imports resolve as if it were in `apps/web/src`. */
export async function loadWeb(product, exports) {
  const repo = path.resolve(product);
  const store = `${repo}/node_modules/.pnpm`;
  const found = fs.readdirSync(store).filter((name) => name.startsWith("esbuild@")).sort().at(-1);
  const esbuild = createRequire(`${store}/${found}/node_modules/esbuild/package.json`)("esbuild");
  const work = fs.mkdtempSync(path.join(os.tmpdir(), "rs3-web-"));
  try {
    const out = path.join(work, "web.mjs");
    await esbuild.build({
      stdin: { contents: `import "./i18n/initializeI18n";\n${exports}`, resolveDir: `${repo}/apps/web/src`, loader: "ts" },
      bundle: true, format: "esm", platform: "browser", outfile: out, logLevel: "error",
      alias: { "~": `${repo}/apps/web/src` }, jsx: "automatic",
      define: { "import.meta.env": '{"DEV":false,"PROD":true}', "import.meta.hot": "undefined" },
      loader: { ".css": "empty", ".svg": "empty", ".png": "empty", ".woff2": "empty", ".wasm": "empty" },
      plugins: [{ name: "assets", setup(build) {
        build.onResolve({ filter: /\?(url|raw|worker|inline)/ }, () => ({ path: "asset", namespace: "asset" }));
        build.onLoad({ filter: /.*/, namespace: "asset" }, () => ({ contents: "export default ''" }));
      } }],
    });
    const store = new Map();
    const storage = { getItem: (key) => store.get(key) ?? null, setItem: (key, value) => store.set(key, value), removeItem: (key) => store.delete(key) };
    globalThis.window ??= globalThis;
    globalThis.localStorage = storage;
    globalThis.addEventListener ??= () => {};
    globalThis.removeEventListener ??= () => {};
    globalThis.location ??= new URL("http://localhost/");
    globalThis.matchMedia ??= () => ({ matches: false, addEventListener() {}, removeEventListener() {} });
    const element = () => new Proxy(function () {}, { get: (_, key) => (key === Symbol.toPrimitive ? () => "" : element()), apply: () => element(), set: () => true });
    globalThis.document ??= element();
    return await import(pathToFileURL(out).href);
  } finally {
    fs.rmSync(work, { recursive: true, force: true });
  }
}
