// Serves a private copy of the seeded data with a scriptable model. usage: env -i ... node host.mjs <base> <port> <modelPort>
// A user message starting with "SCRIPT:" holds one step list per model call of that turn.
import { spawn, execFileSync } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
const app = path.resolve(import.meta.dirname, "../../server");
const [base, port, modelPort] = process.argv.slice(2);
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
const textOf = (m) => (typeof m.content === "string" ? m.content : (m.content ?? []).map((p) => p.text ?? "").join("\n"));

http.createServer(async (req, res) => {
  if (req.url === "/v1/models") return res.end(JSON.stringify({ data: [{ id: "script" }] }));
  let body = "";
  for await (const part of req.setEncoding("utf8")) body += part;
  const chat = JSON.parse(body);
  res.writeHead(200, { "content-type": "text/event-stream" });
  const chunk = (delta, finish_reason = null) =>
    res.write(`data: ${JSON.stringify({ id: "c1", object: "chat.completion.chunk", created: 1, model: chat.model, choices: [{ index: 0, delta, finish_reason }] })}\n\n`);
  const end = (reason) => { chunk({}, reason); res.end("data: [DONE]\n\n"); };
  const users = chat.messages.filter((m) => m.role === "user");
  if (!chat.tools?.length) { chunk({ role: "assistant", content: JSON.stringify({ title: `Titled ${users.length}` }) }); return end("stop"); }
  const at = chat.messages.findLastIndex((m) => m.role === "user" && textOf(m).includes("SCRIPT:"));
  const later = chat.messages.slice(at + 1);
  const source = at < 0 || later.some((m) => m.role === "user") ? "[]" : textOf(chat.messages[at]).split("SCRIPT:")[1].split("\n")[0];
  const round = later.filter((m) => m.role === "assistant").length;
  const steps = JSON.parse(source)[round] ?? [{ say: "Reply to: " + textOf(users.at(-1) ?? {}).slice(0, 40) }];
  let closed = false;
  res.once("close", () => { closed = true; });
  let calls = 0;
  for (const step of steps) {
    const field = step.reason === undefined ? "content" : "reasoning_content";
    const text = (step.reason ?? step.say ?? "").repeat(step.times ?? 1);
    const size = step.chunk ?? text.length;
    for (let i = 0; i < text.length && !closed; i += size) {
      chunk({ role: "assistant", [field]: text.slice(i, i + size) });
      if (step.delay) await wait(step.delay);
    }
    if (step.tool) {
      chunk({ role: "assistant", tool_calls: [{ index: calls, id: `call_${chat.messages.length}_${calls}`, type: "function", function: { name: step.tool, arguments: JSON.stringify(step.args) } }] });
      calls += 1;
    }
    if (step.wait) await wait(step.wait);
  }
  if (!closed) end(calls ? "tool_calls" : "stop");
}).listen(Number(modelPort), "127.0.0.1");

const config = `${base}/.config/opencode/opencode.json`;
const settings = JSON.parse(fs.readFileSync(config));
const local = settings.provider.local;
local.options.baseURL = `http://127.0.0.1:${modelPort}/v1`;
local.models.script = { ...local.models.question, name: "Script", limit: { context: 640000, output: 40000 } };
fs.writeFileSync(config, JSON.stringify(settings));
const env = {
  ...process.env, HOME: base, XDG_CONFIG_HOME: `${base}/.config`, XDG_DATA_HOME: `${base}/.local/share`, XDG_STATE_HOME: `${base}/.local/state`, XDG_CACHE_HOME: `${base}/.cache`,
  PATH: `${base}/bin:${process.env.PATH}`, OPENCODE_CONFIG: config, OPENCODE_DISABLE_FREE_MODELS: "1", OPENCODE_DISABLE_MODELS_FETCH: "true",
  npm_config_offline: "true", OTEL_SDK_DISABLED: "true", RS3_AUTO_BOOTSTRAP_PROJECT_FROM_CWD: "0", RS3_ENVIRONMENT_LABEL: "Scenario", RS3_ENVIRONMENT_MACHINE_KIND: "laptop",
};
const server = spawn(process.execPath, ["dist/bin.mjs", "serve", "--base-dir", base, "--port", port, "--host", "127.0.0.1"], { cwd: app, env, stdio: ["ignore", "ignore", "inherit"] });
for (const signal of ["SIGTERM", "SIGINT"]) process.once(signal, () => server.kill("SIGTERM"));
server.once("exit", (code) => { console.error("server exited", code); process.exit(); });
while (!(await fetch(`http://127.0.0.1:${port}/`).then((r) => r.ok, () => false))) await wait(200);
const pair = execFileSync(process.execPath, ["dist/bin.mjs", "pair", "--label", "conformance", "--base-dir", base], { cwd: app, env, encoding: "utf8" });
fs.writeFileSync(`${base}/pair.txt`, /https?:\/\/\S+\/pair#token=\S+/.exec(pair)[0], { mode: 0o600 });
console.error("READY", process.pid, server.pid);
