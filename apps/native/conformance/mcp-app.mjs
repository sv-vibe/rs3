// Sends made messages to the web's own MCP app host, for the test in core/src/mcp_app.rs.
// usage: node mcp-app.mjs <absolute path of the repo root> > ../core/src/mcp_app.json
import { createRequire } from "node:module";
import { pathToFileURL } from "node:url";

const repo = process.argv[2];
const web = `${repo}/apps/web`;
const { createServer } = await import(pathToFileURL(createRequire(`${web}/package.json`).resolve("vite")).href);
const server = await createServer({ root: web, configFile: false, logLevel: "error", appType: "custom", server: { middlewareMode: true, ws: false, watch: null }, optimizeDeps: { noDiscovery: true } });
const { makeMcpAppHost, McpAppHostRefusal } = await server.ssrLoadModule(`${repo}/packages/client-runtime/src/mcpApps/host.ts`);

let seed = 11;
const random = (below) => { seed = (seed * 1103515245 + 12345) % 2147483648; return Math.floor((seed / 2147483648) * below); };
const pick = (list) => list[random(list.length)];
const settle = async () => { for (let i = 0; i < 8; i += 1) await null; };

const blocks = [{ type: "text", text: " hi " }, { type: "text" }, { type: "image", data: "aa", mimeType: "image/png" }, { type: "resource", resource: { uri: "ui://a", text: "x" } }, { type: "resource", resource: {} }, { type: "resource_link", uri: "u", name: "n" }, { type: "odd" }, null, 3];
const params = [
  ["ui/initialize", {}], ["ui/initialize", { protocolVersion: "1", appCapabilities: { availableDisplayModes: ["inline", 2] } }], ["ping", undefined], ["ping", null],
  ["tools/call", { name: "t", arguments: { a: 1 } }], ["tools/call", { name: "t" }], ["tools/call", { name: " " }], ["tools/call", { name: "t", arguments: "x" }], ["tools/call", { name: "t", arguments: null }], ["tools/call", { name: "t", arguments: [1] }],
  ["resources/read", { uri: "ui://a" }], ["resources/read", { uri: "" }], ["resources/read", []],
  ["ui/open-link", { url: "https://a.b/c" }], ["ui/open-link", { url: "HTTP://a" }], ["ui/open-link", { url: "file:///etc" }], ["ui/open-link", { url: "javascript:1" }], ["ui/open-link", {}],
  ["ui/message", { role: "user", content: [blocks[0], blocks[0]] }], ["ui/message", { role: "user", content: blocks[0] }], ["ui/message", { role: "assistant", content: [blocks[0]] }], ["ui/message", { role: "user", content: [] }], ["ui/message", { role: "user", content: [blocks[0], blocks[2]] }], ["ui/message", { role: "user", content: [{ type: "text", text: " " }] }], ["ui/message", { role: "user" }],
  ["ui/request-display-mode", { mode: "fullscreen" }], ["ui/request-display-mode", { mode: 1 }],
  ["ui/update-model-context", { content: [blocks[0]] }], ["ui/update-model-context", { structuredContent: { a: [1] } }], ["ui/update-model-context", {}], ["ui/update-model-context", { content: "x" }], ["ui/update-model-context", { structuredContent: 1 }], ["ui/update-model-context", { structuredContent: [1] }],
  ["ui/download-file", { contents: [{ type: "resource", resource: { uri: "file:///a/b.txt?x#y", text: "é" } }] }], ["ui/download-file", { contents: [{ type: "resource", resource: { uri: "a", name: "../x\u0001:|y", blob: "aGk=" } }, { type: "resource_link", uri: "ui://z/k.bin" }] }],
  ["ui/download-file", { contents: [{ type: "resource", resource: { blob: "%%%" } }] }], ["ui/download-file", { contents: [] }], ["ui/download-file", { contents: [{ type: "text" }] }], ["ui/download-file", { contents: [{ type: "resource_link", uri: "//", name: "😀".repeat(150) }] }],
  ["sampling/createMessage", {}],
];
const notices = [["ui/notifications/initialized", {}], ["ui/notifications/initialized", {}], ["ui/notifications/size-changed", { width: 10.5, height: 20.5 }], ["ui/notifications/size-changed", { height: "x" }], ["ui/notifications/request-teardown", {}], ["other", {}]];
const result = () => pick([{ content: [pick(blocks), pick(blocks), pick(blocks)] }, { content: null, structuredContent: { a: 1 }, isError: true, _meta: null }, { content: [], structuredContent: pick([1, [1]]), isError: false, _meta: { b: 2 } }]);
const context = () => ({ theme: pick(["light", "dark"]), displayMode: "inline", availableDisplayModes: ["inline"], containerDimensions: { width: pick([1, 2]), height: 3 } });

const run = async (steps, app, first) => {
  const posted = [];
  const asked = [];
  const waiting = [];
  let now = first;
  const ask = (...entry) => { asked.push(entry); return new Promise((resolve, reject) => waiting.push({ resolve, reject })); };
  const host = makeMcpAppHost({
    app, hostVersion: "1.0", post: (message) => posted.push(JSON.parse(JSON.stringify(message))), hostContext: () => now,
    callTool: (input) => ask("tool", input.name, input.arguments), readResource: ({ uri }) => ask("read", uri), openLink: (url) => ask("link", url), sendMessage: (text) => ask("message", text), updateModelContext: (value) => ask("context", value),
    requestDisplayMode: async (mode) => mode, downloadFile: (files) => ask("download", files.map((file) => [file.name, file._tag === "embedded" ? Buffer.from(file.bytes).toString("base64") : { uri: file.uri }])),
    onRequestTeardown: () => asked.push(["close"]), onSizeChanged: (size) => asked.push(["size", size.width ?? null, size.height ?? null]),
  });
  for (const [name, value, extra] of steps) {
    if (name === "receive") { let data; try { data = JSON.parse(value); } catch { data = undefined; } host.receive(data); }
    if (name === "call") host.setToolCall({ arguments: value.arguments, result: value.result });
    if (name === "context") { now = value; host.updateHostContext(); }
    if (name === "answer") { const next = waiting.shift(); if (next) value ? next.resolve(extra) : next.reject(new McpAppHostRefusal({ message: extra })); }
    await settle();
  }
  return { app, context: first, steps, posted, asked: JSON.parse(JSON.stringify(asked)) };
};

const cases = [];
for (let at = 0; at < 120; at += 1) {
  const app = { attachmentId: "a", server: "s", tool: "t", resourceUri: "ui://x", ...pick([{}, { csp: { connectDomains: ["https://a.b"] } }, { permissions: { camera: {} } }]) };
  let id = 0;
  const steps = Array.from({ length: 4 + random(24) }, () => pick([
    () => { const [method, value] = pick(params); return ["receive", JSON.stringify({ jsonrpc: "2.0", id: pick([id++, `s${id}`]), method, params: value })]; },
    () => { const [method, value] = pick(params); return ["receive", JSON.stringify({ jsonrpc: "2.0", id: id++, method, params: value })]; },
    () => { const [method, value] = pick(notices); return ["receive", JSON.stringify({ jsonrpc: "2.0", method, params: value })]; },
    () => ["receive", pick(["{", "[]", "3", '{"jsonrpc":"1.0","id":1,"method":"ping"}', '{"jsonrpc":"2.0","id":9,"result":{}}', '{"jsonrpc":"2.0","id":null,"method":"ping"}', '{"jsonrpc":"2.0","id":true,"method":"ping"}'])],
    () => ["call", { arguments: pick([{ q: 1 }, null, "x", [1]]), ...pick([{}, { result: result() }]) }],
    () => ["context", context()],
    () => pick([["answer", true, result()], ["answer", false, "Declined by the user."]]),
  ])());
  cases.push(await run(steps, app, context()));
}
const app = { attachmentId: "a", server: "s", tool: "t", resourceUri: "ui://x" };
cases.push(await run(Array.from({ length: 18 }, (_, at) => ["receive", JSON.stringify({ jsonrpc: "2.0", id: at, method: "resources/read", params: { uri: "u" } })]), app, context()));
const { mcpAppFromToolItem } = await server.ssrLoadModule(`${repo}/packages/shared/src/toolOutput.ts`);
const good = { attachmentId: "a", server: "my server", tool: "draw it", resourceUri: "ui://x" };
const references = [
  ["my server.draw it", good], ["mcp__my_server__draw_it", good], ["other.draw it", good], ["draw it", good], [null, good], ["mcp__other__draw_it", good],
  ["mcp__claude_ai_Big_Map__é", { ...good, server: "claude.ai Big  Map", tool: "é" }], ["mcp__claude_ai_Big_Map____", { ...good, server: "claude.ai Big  Map", tool: "😀" }],
  ["my server.draw it", { ...good, resourceUri: "https://x" }], ["my server.draw it", { ...good, attachmentId: " " }], ["my server.draw it", { ...good, prefersBorder: true, permissions: { camera: {}, microphone: true, other: {} } }],
  ["my server.draw it", { ...good, csp: { connectDomains: ["https://a.b", "https://*.a.b:80", "*.a.b", "https://a.b/x", "https://*", "javascript://a", "https://a b", "WSS://A", "https://a.b;x", "https://a:123456", 3], frameDomains: [], other: ["https://a"] } }],
].map(([toolName, app]) => [toolName, app, mcpAppFromToolItem({ toolName, output: { rs3McpApp: app } }) ?? null]);
console.log(JSON.stringify({ cases, references }));
await server.close();
process.exit(0);
