// Lists what the app ships and its licences, from Cargo.lock and the crates' own files on this
// machine. Reads nothing from the network.
//   node app/licenses/generate.mjs           writes app/licenses/licenses.json
//   node app/licenses/generate.mjs --check   fails if that file is out of date
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const root = path.resolve(import.meta.dirname, "../..");
const TARGETS = ["x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc"];
const texts = [];
const places = new Map();
const add = (text) => {
  const clean = text.replaceAll("\r\n", "\n").trim();
  if (!places.has(clean)) places.set(clean, texts.push(clean) - 1);
  return places.get(clean);
};
const read = (file) => add(fs.readFileSync(file, "utf8"));

const packages = new Map();
for (const target of TARGETS) {
  const metadata = JSON.parse(
    execFileSync("cargo", ["metadata", "--offline", "--locked", "--format-version", "1", "--filter-platform", target], { cwd: root, maxBuffer: 1 << 28, stdio: ["ignore", "pipe", "ignore"] }),
  );
  const known = new Map(metadata.packages.map((held) => [held.id, held]));
  const nodes = new Map(metadata.resolve.nodes.map((node) => [node.id, node]));
  const seen = new Set();
  const queue = metadata.packages.filter((held) => held.source === null && ["rs3", "rs3-webhost"].includes(held.name)).map((held) => held.id);
  while (queue.length > 0) {
    const id = queue.pop();
    if (seen.has(id)) continue;
    seen.add(id);
    const held = known.get(id);
    if (held.source !== null) packages.set(`${held.name} ${held.version}`, held);
    for (const dep of nodes.get(id).deps) if (dep.dep_kinds.some((kind) => kind.kind === null)) queue.push(dep.pkg);
  }
}

const entries = [...packages.values()].map((held) => {
  const folder = path.dirname(held.manifest_path);
  const files = fs.readdirSync(folder).filter((name) => /^(licen[sc]e|copying|notice|unlicense)/i.test(name) && fs.statSync(path.join(folder, name)).isFile());
  if (held.license_file) files.push(held.license_file);
  return { name: held.name, version: held.version, license: held.license ?? "See the text", home: held.repository ?? held.homepage ?? "", texts: [...new Set(files.sort().map((name) => read(path.join(folder, name))))] };
});
const icons = [...packages.values()].find((held) => held.name === "gpui-kit-assets");
entries.push(
  { name: "Ghostty", version: fs.readFileSync(path.join(root, "ghostty/VERSION"), "utf8").trim().slice(0, 12), license: "MIT", home: "https://ghostty.org", texts: [read(path.join(root, "ghostty/LICENSE"))] },
  { name: "Inter", version: "", license: "OFL-1.1", home: "https://rsms.me/inter/", texts: [read(path.join(root, "app/fonts/Inter-OFL.txt"))] },
  { name: "Lucide icons", version: "", license: "ISC", home: "https://lucide.dev", texts: [read(path.join(path.dirname(icons.manifest_path), "LICENSE-LUCIDE"))] },
  { name: "Pierre file icons", version: "", license: "Apache-2.0", home: "https://www.npmjs.com/package/@pierre/trees", texts: [read(path.join(root, "app/licenses/pierre-trees-LICENSE.txt"))] },
);
entries.sort((a, b) => a.name.toLowerCase().localeCompare(b.name.toLowerCase(), "en") || a.version.localeCompare(b.version, "en"));

const bare = entries.filter((entry) => entry.texts.length === 0);
if (bare.length > 0) console.error(`${bare.length} crates ship no licence text and are listed by name: ${bare.map((entry) => entry.name).join(", ")}`);
const output = `${JSON.stringify({ entries, texts })}\n`;
const file = path.join(root, "app/licenses/licenses.json");
if (process.argv.includes("--check")) {
  if (!fs.existsSync(file) || fs.readFileSync(file, "utf8") !== output) {
    console.error("licenses.json is out of date. Run node app/licenses/generate.mjs");
    process.exit(1);
  }
} else {
  fs.writeFileSync(file, output);
  console.log(`${entries.length} entries, ${texts.length} texts, ${output.length} bytes`);
}
