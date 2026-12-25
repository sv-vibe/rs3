// Writes app/src/settings/themes.json from the product's built-in themes.
// usage: node themes.mjs <repo root> [--check]
import fs from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const args = process.argv.slice(2);
const check = args.includes("--check");
const repo = args.find((arg) => arg !== "--check");
if (!repo) {
  console.error("usage: node themes.mjs <repo root> [--check]");
  process.exit(2);
}
const web = `${repo}/apps/web`;
const { createServer } = await import(pathToFileURL(createRequire(`${web}/package.json`).resolve("vite")).href);
const server = await createServer({
  root: web, configFile: false, logLevel: "error", appType: "custom", server: { middlewareMode: true, ws: false, watch: null }, optimizeDeps: { noDiscovery: true },
});
const { BUILT_IN_THEMES } = await server.ssrLoadModule(`${repo}/packages/shared/src/themePalettes.ts`);

// Matches Palette::color in app/src/settings/palette.rs: what the client can read.
function readable(text) {
  if (typeof text !== "string") return false;
  const value = text.trim().toLowerCase();
  if (value.startsWith("#")) {
    const digits = value.slice(1);
    if (![3, 4, 6, 8].includes(digits.length)) return false;
    const full = [3, 4].includes(digits.length) ? [...digits].map((digit) => digit + digit).join("") : digits;
    if (!/^[0-9a-f]+$/.test(full)) return false;
    return full.length === 6 || full.length === 8;
  }
  const open = value.indexOf("(");
  if (open < 0 || !value.endsWith(")")) return false;
  const name = value.slice(0, open);
  if (!["rgb", "rgba", "oklch"].includes(name)) return false;
  const parts = value.slice(open + 1, -1).split(/[ ,/]+/).filter(Boolean);
  if (parts.length < 3 || parts.length > 4) return false;
  const number = (part) => {
    let text = part;
    let scale = 1;
    if (text.endsWith("%")) {
      scale = 1 / 100;
      text = text.slice(0, -1);
    } else if (text === "none") {
      return true;
    } else if (text.endsWith("deg")) {
      text = text.slice(0, -3);
    }
    if (text.length === 0) return false;
    const parsed = Number(text);
    return Number.isFinite(parsed * scale);
  };
  return parts.every((part) => (part === "none" ? true : number(part)));
}

function checkColors(theme, mode, colors) {
  if (colors === null || typeof colors !== "object" || Array.isArray(colors)) throw new Error(`${theme.id} ${mode}: colors is not an object`);
  for (const [role, color] of Object.entries(colors)) {
    if (!readable(color)) throw new Error(`${theme.id} ${mode}.${role}: "${color}" is not a colour this app can read`);
  }
}

const themes = BUILT_IN_THEMES.map((theme) => {
  const result = { id: theme.id, name: theme.label, appearance: theme.appearance };
  for (const [key, color] of Object.entries({ canvas: theme.canvas, accent: theme.accent })) {
    if (color === undefined) continue;
    if (!readable(color)) throw new Error(`${theme.id} ${key}: "${color}" is not a colour this app can read`);
    result[key] = color;
  }
  checkColors(theme, theme.appearance, theme.colors);
  result.colors = theme.colors;
  if (theme.variants) {
    result.variants = {};
    for (const [mode, colors] of Object.entries(theme.variants)) {
      checkColors(theme, mode, colors);
      result.variants[mode] = colors;
    }
  }
  return result;
});

const text = `${JSON.stringify({ themes }, null, 2)}\n`;
const out = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../app/src/settings/themes.json");
if (check) {
  let current = "";
  try {
    current = fs.readFileSync(out, "utf8");
  } catch {}
  if (current !== text) {
    console.error(`${path.relative(process.cwd(), out)} is out of date; run node conformance/themes.mjs ${repo}`);
    await server.close();
    process.exit(1);
  }
} else {
  fs.writeFileSync(out, text);
  console.log(`wrote ${path.relative(process.cwd(), out)} (${themes.length} themes)`);
}
await server.close();
process.exit(0);
