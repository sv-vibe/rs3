// node conformance/nodes.mjs ../.. > /tmp/nodes.json
// RS3_NODES_CASES=/tmp/nodes.json cargo test -p rs3-core match_web -- --ignored
import { mkdtemp, readdir, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const repo = resolve(process.argv[2]);
const pnpm = join(repo, "node_modules/.pnpm");
const esbuildDir = (await readdir(pnpm)).find((name) => name.startsWith("esbuild@"));
const { build } = await import(pathToFileURL(join(pnpm, esbuildDir, "node_modules/esbuild/lib/main.js")));
const tmp = await mkdtemp(join(tmpdir(), "rs3-nodes-"));
const original = join(tmp, "web.mjs");
let web;
try {
  await build({
    stdin: {
      resolveDir: join(repo, "packages/client-runtime"),
      contents: `
        export * from "./src/state/nodeGroup.ts";
        export * from "./src/state/threadHandoff.ts";
        export * from "./src/state/nodeLoads.ts";
        export * from "./src/handoffRequest.ts";
        export { isThreadMoveMessage, parsePeerSshAddress } from "@rs3/contracts";
        export * as Option from "effect/Option";
      `,
    },
    bundle: true, platform: "node", format: "esm", outfile: original,
    banner: { js: "import { createRequire } from 'node:module'; const require = createRequire(import.meta.url);" },
  });
  web = await import(pathToFileURL(original));
} finally {
  await rm(tmp, { recursive: true });
}

let seed = 814;
const next = (n) => (seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0) % n;
const pick = (items) => items[next(items.length)];
const list = (most, make) => Array.from({ length: next(most + 1) }, make);

const HOSTS = [
  "node1", "Node1", "node1.", "node2.lab", "NODE2.lab", "10.0.0.2", "127.0.0.1", "127.9.0.1", "localhost", "LocalHost.",
  "app.localhost", "0.0.0.0", "fe80::1", "::1", "2001:db8::2", "-bad", "gpu_1", "a.b-c",
];
const USERS = [null, null, "dev", "root", "Dev", "-x", "a.b"];
const PORTS = [null, null, 22, 2222, 0, 65535, 65536, 99999];
const bracketed = (host) => (host.includes(":") && next(5) > 0 ? `[${host}]` : host);
const typed = () => {
  const [user, port] = [pick(USERS), pick(PORTS)];
  const address = `${user === null ? "" : `${user}@`}${bracketed(pick(HOSTS))}${port === null ? "" : `:${port}`}`;
  return pick([address, address, address, ` ${address} `, `${address}/x`, `ssh://${address}`, address.replace("]", "%eth0]"), ""]);
};
const URLS = ["http://node1:3773/", "http://Node2.lab.:3773/", "https://node2.lab/", "http://[::1]:3773/", "http://[2001:db8::2]:3773/", "http://127.0.0.1:41000/", "http://localhost:3773/", "http://10.0.0.2:3773/", "not an address"];

const environment = () => ({
  ssh: next(2) === 0 ? null : { alias: "gpu", hostname: pick(HOSTS), username: pick(USERS), port: pick([null, 22, 2222]) },
  addresses: list(2, () => pick(URLS)),
});
/** As the web app keeps it: the SSH route first, then those with an address. */
const entry = ({ ssh, addresses }) => {
  const routes = [
    ...(ssh === null ? [] : [{ target: { _tag: "SshConnectionTarget" }, profile: web.Option.some({ _tag: "SshConnectionProfile", target: ssh }) }]),
    ...addresses.map((httpBaseUrl) => ({ target: { _tag: "BearerConnectionTarget" }, profile: web.Option.some({ _tag: "BearerConnectionProfile", httpBaseUrl }) })),
  ];
  const [first = { target: { _tag: "BearerConnectionTarget" }, profile: web.Option.none() }, ...rest] = routes;
  return { enabled: true, ...first, alternateRoutes: rest };
};

const addresses = Array.from({ length: 2000 }, () => {
  const address = typed();
  return { address, parsed: web.parsePeerSshAddress(address) };
});
const machines = Array.from({ length: 3000 }, () => {
  const [machine, address] = [environment(), typed()];
  const saved = { entry: entry(machine) };
  return { machine, address, suggested: web.suggestedSshAddress(saved.entry), isAt: web.environmentAtSshAddress(address, [saved]) !== null };
});
const steps = ["ready", "password", "command"].flatMap((signIn) => [true, false].flatMap((trusted) => [true, false].flatMap((viaApp) => [true, false].map((confirmed) => {
  const check = { address: "dev@node2", signIn, command: null, hostKey: { key: "ssh-ed25519 AAAA", fingerprint: "SHA256:abc", trusted } };
  return { check, viaApp, confirmed, step: web.addNodeStep(check, { viaApp, confirmed }) };
}))));
const fingerprints = ["ssh-ed25519 AAAA", "ssh-rsa AAAA", "ecdsa-sha2-nistp256 AAAA", "sk-ssh-ed25519@openssh.com AAAA", "ecdsa", ""].map((key) => ({ key, command: web.hostKeyFingerprintCommand(key) }));
const groups = Array.from({ length: 300 }, () => {
  const ids = ["a", "b", "c", "d"];
  const pair = () => ({ from: pick(ids), to: pick(ids) });
  const once = (pairs) => pairs.filter((held, at) => pairs.findIndex((other) => other.from === held.from && other.to === held.to) === at);
  const group = {
    id: "g", name: "Nodes", revision: 1, members: [],
    failingPairs: once(list(4, pair)).map(({ from, to }) => ({
      from, to,
      link: { environmentId: to, address: `dev@${to}`, status: "failed", failure: { reason: "ssh_auth", message: "No." }, since: "2026-12-31T10:00:00.000Z" },
    })),
    pairAddresses: once(list(4, pair)).map((held) => ({ ...held, address: "dev@10.0.0.9" })),
  };
  return { group, pairs: web.nodeGroupPairs(group) };
});

const flag = (key, value = true) => (next(2) === 0 ? {} : { [key]: value });
const [NODES, THREADS] = [["a", "b"], ["1", "2"]];
const handoff = () => {
  const place = { handoffId: "h", environmentId: pick(NODES), label: pick(["node2", "gpu 10"]) };
  return pick([
    null,
    { state: "pending", ...place, projectId: "p" },
    { state: "departing", ...place, projectId: "p", ...flag("confirmingImport"), ...flag("problem", "It is offline.") },
    { state: "failed", ...place, lastError: "The disk is full." },
    ...[1, 2, 3].map(() => ({ state: "departed", ...place, threadId: pick(THREADS), ...flag("progress", pick(["running", "waiting_for_user", "finished", "unreachable"])), ...flag("returning") })),
  ]);
};
const moves = Array.from({ length: 600 }, () => {
  const [held, back] = [handoff(), handoff()];
  const from = { environmentId: pick(NODES), threadId: pick(THREADS) };
  const there = web.threadContinuation(from, { handoff: held }, () => ({ handoff: back }));
  return { handoff: held, from, back, closed: web.threadHandoffClosedReason(held), notice: held && web.threadHandoffNotice(held), abandon: held !== null && web.threadHandoffNeedsAbandon(held), there: there && `${there.environmentId}/${there.threadId}` };
});
const arrivals = ["thread:import:0f9a:continue", "thread:import::continue", "thread:import:0g:continue", "thread:import:0f9a", "message:1"].flatMap((id) => [true, false].map((linked) => (
  { id, linked, arrival: web.isThreadMoveMessage({ id, ...(linked ? { linkedSender: {} } : {}) }) })));
const targets = Array.from({ length: 300 }, () => {
  const options = list(4, () => 0).map((_, at) => ({ environmentId: `n${at}`, label: `node${at}`, projectId: null, reason: pick([null, "It is offline."]) }));
  const preferred = pick([null, "n0", "n1", "n9"]);
  return { options, preferred, target: web.defaultHandoffTarget(options, preferred)?.environmentId ?? null };
});
const requests = ["pending", "accepted", "declined", "cancelled"].flatMap((handoffStatus) => [undefined, "node2"].flatMap((acceptedLabel) => [undefined, "It is offline."].flatMap((failure) => ["local", "inherited"].map((visibility) => {
  const request = { handoffStatus, acceptedLabel, failure };
  return { request, visibility, display: web.handoffRequestDisplay(request, visibility) };
}))));
const GIB = 1024 ** 3;
const loads = Array.from({ length: 1000 }, () => {
  const fraction = () => pick([null, 0, 1, 0.005, 0.125, next(1000) / 1000]);
  const bytes = () => pick([null, 0, next(200) * GIB, next(30_000) * GIB, Math.floor(next(4000) * (GIB / 10)), 10_240 * GIB]);
  const gpus = pick([null, list(3, () => 0).map((_, index) => ({ index, name: pick(["NVIDIA A100-SXM4-80GB", "NVIDIA GeForce RTX 4090", " Tesla T4 "]), utilization: fraction(), usedMemoryBytes: bytes(), totalMemoryBytes: bytes(), users: [] }))]);
  const total = pick([0, 64 * GIB, 1000 * GIB]);
  const load = { now: { cpuUtilization: fraction(), totalMemoryBytes: total, availableMemoryBytes: Math.floor((total * next(1000)) / 1000), gpus }, runningThreads: next(4) };
  return { load, figures: web.nodeLoadFigures(load), models: web.gpuModels(gpus ?? []), gpus: (gpus ?? []).map((gpu) => [web.percent(gpu.utilization), web.memoryInUse(gpu.usedMemoryBytes, gpu.totalMemoryBytes)]) };
});
process.stdout.write(JSON.stringify({ addresses, machines, steps, fingerprints, groups, moves, arrivals, targets, requests, loads }));
