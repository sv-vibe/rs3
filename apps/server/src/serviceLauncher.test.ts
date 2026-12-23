// oxlint-disable-next-line effecttsgo/node-builtin-import -- The fake task manager runs inside a Promise callback.
import * as NodeFSP from "node:fs/promises";
import * as NodeSqlite from "node:sqlite";

import * as NodeServices from "@effect/platform-node/NodeServices";
import { assert, expect, it } from "@effect/vitest";
import { SERVER_EXIT_CODE_STATE_DIR_OWNED } from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Path from "effect/Path";
import { vi } from "vite-plus/test";

import { renderBootServicePlist, renderBootServiceTask } from "./cloud/bootService.ts";
import {
  Launcher,
  main,
  readServiceEnvironment,
  readServiceState,
  registerServiceTask,
  serviceLauncherIsRunning,
  serviceLauncherIsServing,
  serviceLauncherLockPath,
  writeServiceState,
} from "./serviceLauncher.ts";
import {
  compareExactServiceVersions,
  decodeServiceUnit,
  disabledServiceTask,
  SERVICE_ENV_FILE,
  SERVICE_LAUNCHER_PROTOCOL,
  SERVICE_STOP_MARKER_FILE,
} from "./cloud/serviceProtocol.ts";

it("orders exact semantic versions without treating build metadata as precedence", () => {
  assert.equal(compareExactServiceVersions("1.2.3", "1.2.3"), 0);
  assert.equal(compareExactServiceVersions("1.2.4", "1.2.3"), 1);
  assert.equal(compareExactServiceVersions("2.0.0-alpha.1", "2.0.0-alpha.2"), -1);
  assert.equal(compareExactServiceVersions("2.0.0-alpha.2", "2.0.0-alpha.beta"), -1);
  assert.equal(compareExactServiceVersions("2.0.0-alpha-beta", "2.0.0-alpha-alpha"), 1);
  assert.equal(compareExactServiceVersions("2.0.0", "2.0.0-rc.1"), 1);
  assert.equal(compareExactServiceVersions("2.0.0+one", "2.0.0+two"), 0);
});

const unitPlan = (root: string, version: string) => ({
  program: [`${root}/runtime/versions/${version}/t3`, "__service-launcher"],
  baseDir: root,
  logPath: `${root}/logs/boot-service.log`,
  unitPath: `${root}/unit/t3code.service`,
});

const writeFakeRuntime = (
  fs: FileSystem.FileSystem,
  path: Path.Path,
  versionDir: string,
  childSource: string,
) =>
  Effect.gen(function* () {
    const entryPath = path.join(versionDir, "t3");
    yield* fs.makeDirectory(versionDir, { recursive: true });
    yield* fs.writeFileString(entryPath, `#!${process.execPath}\n${childSource}`);
    yield* fs.chmod(entryPath, 0o755);
    yield* fs.writeFileString(
      path.join(versionDir, ".install-complete"),
      `${path.basename(versionDir)}\n`,
    );
    return entryPath;
  });

const runLauncher = async (root: string) => {
  vi.stubEnv("T3CODE_HOME", root);
  try {
    await main();
  } finally {
    vi.unstubAllEnvs();
  }
};

it.layer(NodeServices.layer)("service state persistence", (it) => {
  it.effect.each([
    "startup",
    "log write fails",
    "home probe error",
    "database probe error",
    "stop",
  ] as const)(
    "waits for disk recovery during %s before starting the selected runtime",
    (scenario) =>
      Effect.gen(function* () {
        const fs = yield* FileSystem.FileSystem;
        const path = yield* Path.Path;
        const root = yield* fs.makeTempDirectoryScoped({ prefix: "t3-service-disk-" });
        const statePath = path.join(root, "runtime", "service-state.json");
        const databasePath = path.join(root, "userdata", "statev2.sqlite");
        yield* fs.makeDirectory(path.dirname(databasePath), { recursive: true });
        yield* fs.writeFileString(databasePath, "existing data");
        yield* writeFakeRuntime(
          fs,
          path,
          path.join(root, "runtime", "versions", "1.0.0"),
          'process.send("ready"); setInterval(() => {}, 1_000);',
        );
        yield* Effect.promise(() =>
          writeServiceState(statePath, {
            protocol: SERVICE_LAUNCHER_PROTOCOL,
            activeVersion: "1.0.0",
          }),
        );
        let low = true;
        const blocked = Promise.withResolvers<void>();
        const ready = Promise.withResolvers<void>();
        const probing = Promise.withResolvers<void>();
        const capacityResult = Promise.withResolvers<void>();
        yield* Effect.acquireRelease(
          Effect.sync(() => {
            vi.useFakeTimers({
              toFake: ["setInterval", "clearInterval", "setTimeout", "clearTimeout"],
            });
          }),
          () => Effect.sync(() => vi.useRealTimers()),
        );
        let spawnCount = 0;
        const launcher = new Launcher(
          root,
          yield* Effect.promise(() => readServiceState(statePath)),
          {
            readStartFreeBytes: async (directory) => {
              if (scenario === "stop" && directory === root) {
                probing.resolve();
                await capacityResult.promise;
              }
              if (
                (scenario === "home probe error" && directory === root) ||
                (scenario === "database probe error" && directory === path.dirname(databasePath))
              ) {
                throw new Error("statfs unavailable");
              }
              return low ? 0 : 1024 ** 4;
            },
            writeLog: (line) => {
              if (line.includes("Waiting for free space")) {
                blocked.resolve();
                if (scenario === "log write fails") {
                  throw Object.assign(new Error("no space left"), { code: "ENOSPC" });
                }
              }
            },
            onChildSpawn: (child) => {
              spawnCount += 1;
              child.on("message", (message) => {
                if (message === "ready") ready.resolve();
              });
            },
          },
        );
        const running = launcher.run();
        yield* Effect.addFinalizer(() =>
          Effect.promise(async () => {
            await launcher.stop("SIGTERM");
            await running;
          }),
        );
        if (scenario === "stop") {
          yield* Effect.promise(() => probing.promise);
          const stopping = launcher.stop("SIGTERM");
          capacityResult.resolve();
          yield* Effect.promise(() => stopping);
          yield* Effect.promise(() => running);
          assert.equal(spawnCount, 0);
          assert.equal(vi.getTimerCount(), 0);
          return;
        }
        yield* Effect.promise(() => Promise.race([blocked.promise, ready.promise, running]));
        assert.equal(spawnCount, 0);
        low = false;
        yield* Effect.promise(() => vi.advanceTimersByTimeAsync(30_000));
        yield* Effect.promise(() => Promise.race([ready.promise, running]));
        yield* Effect.promise(() => launcher.stop("SIGTERM"));
        const state = yield* Effect.promise(() => readServiceState(statePath));
        assert.equal(state.activeVersion, "1.0.0");
        assert.equal(yield* fs.readFileString(databasePath), "existing data");
      }),
  );

  it.effect(
    "loads optional service.env literally without changing inherited or managed variables",
    () =>
      Effect.gen(function* () {
        const fs = yield* FileSystem.FileSystem;
        const path = yield* Path.Path;
        const root = yield* fs.makeTempDirectoryScoped({ prefix: "t3-service-env-" });
        const inherited = Object.freeze({
          PATH: "inherited-path",
          T3CODE_HOME: root,
          T3_BOOT_SERVICE_UNIT: "managed-unit",
          T3_SERVICE_LAUNCHER_CONTEXT: "managed-context",
          T3CODE_PORT: "ambient",
        });
        assert.deepEqual(
          yield* Effect.promise(() => readServiceEnvironment(root, inherited)),
          inherited,
        );
        yield* fs.writeFileString(
          path.join(root, SERVICE_ENV_FILE),
          [
            "# service configuration",
            "export T3CODE_PORT=1234 # inline comment",
            'T3CODE_TOKEN="literal $HOME ${USER} $(whoami) # token"',
            'MULTILINE="first\nsecond"',
            "EMPTY=",
            "PATH=/bad",
            "Path=/bad",
            "T3CODE_HOME=/bad",
            "t3code_home=/bad",
            "T3_BOOT_SERVICE_UNIT=bad",
            "t3_boot_service_unit=bad",
            "T3_SERVICE_LAUNCHER_CONTEXT=bad",
            "t3_service_launcher_context=bad",
          ].join("\n"),
        );
        assert.deepEqual(yield* Effect.promise(() => readServiceEnvironment(root, inherited)), {
          ...inherited,
          T3CODE_PORT: "1234",
          T3CODE_TOKEN: "literal $HOME ${USER} $(whoami) # token",
          MULTILINE: "first\nsecond",
          EMPTY: "",
        });
      }),
  );

  it.effect("registers its task again without enabling one the CLI disabled", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const path = yield* Path.Path;
      const root = yield* fs.makeTempDirectoryScoped({ prefix: "t3-service-launcher-task-" });
      const unitPath = path.join(root, "t3code-task.xml");
      const unit = renderBootServiceTask(unitPlan(root, "1.1.0"), {
        userId: "PC\\theo",
        homeDir: "C:\\Users\\theo",
        conhostPath: "conhost.exe",
      });
      yield* fs.writeFileString(unitPath, unit);
      // Task Scheduler's copy: `t3 doctor` disabled it to keep the service stopped.
      let task = disabledServiceTask(unit.replace("1.1.0", "1.0.0"));
      const schtasks = async (...args: ReadonlyArray<string>) => {
        if (args[0] === "/Create") task = decodeServiceUnit(await NodeFSP.readFile(args[2] ?? ""));
        return { stdout: task };
      };

      yield* Effect.promise(() => registerServiceTask(unitPath, "t3code-PC-theo", schtasks));
      assert.equal(task, disabledServiceTask(unit));
      assert.deepEqual(yield* fs.readDirectory(root), ["t3code-task.xml"]);

      task = unit.replace("1.1.0", "1.0.0");
      yield* Effect.promise(() => registerServiceTask(unitPath, "t3code-PC-theo", schtasks));
      assert.equal(task, unit);
    }),
  );

  it.effect("adopts a legacy install record without rewriting it", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const path = yield* Path.Path;
      const root = yield* fs.makeTempDirectoryScoped({ prefix: "t3-service-launcher-migrate-" });
      const statePath = path.join(root, "runtime", "service-state.json");
      const activeVersion = "0.0.43-nightly.20260919.1962+build.1";
      const versionDir = path.join(root, "runtime", "versions", activeVersion);
      yield* writeFakeRuntime(
        fs,
        path,
        versionDir,
        `
import { writeFileSync } from "node:fs";
writeFileSync(new URL("./started", import.meta.url), "");
process.exit(0);
`,
      );
      const legacyContents = `{ "protocol": 2, "activeVersion": "${activeVersion}" }`;
      yield* fs.writeFileString(statePath, legacyContents);
      const restartPending = path.join(root, "runtime", ".restart-pending");
      yield* fs.writeFileString(restartPending, `${activeVersion}\n`);

      yield* Effect.promise(() =>
        expect(runLauncher(root)).rejects.toThrow("Active child exited unexpectedly (0)."),
      );

      assert.isTrue(yield* fs.exists(path.join(versionDir, "started")));
      assert.isFalse(yield* fs.exists(restartPending));
      assert.equal(yield* fs.readFileString(statePath), legacyContents);
    }),
  );

  it.effect("starts the installed runtime when the service state file is missing", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const path = yield* Path.Path;
      const root = yield* fs.makeTempDirectoryScoped({ prefix: "t3-service-launcher-no-state-" });
      const versionDir = (version: string) => path.join(root, "runtime", "versions", version);
      for (const version of ["1.0.0", "1.1.0"]) {
        yield* writeFakeRuntime(
          fs,
          path,
          versionDir(version),
          `
import { writeFileSync } from "node:fs";
writeFileSync(new URL("./started", import.meta.url), "");
process.exit(0);
`,
        );
      }
      // The launch agent runs the fixed launcher copy; 1.1.0 is only staged.
      const plistPath = path.join(root, "Library", "LaunchAgents", "t3code.plist");
      yield* fs.makeDirectory(path.dirname(plistPath), { recursive: true });
      yield* fs.writeFileString(
        plistPath,
        renderBootServicePlist(
          {
            ...unitPlan(root, "1.0.0"),
            program: [`${root}/runtime/launcher/t3`, "__service-launcher"],
          },
          { homeDir: root, environmentPath: "/usr/bin" },
        ),
      );
      yield* fs.makeDirectory(path.join(root, "runtime", "launcher"), { recursive: true });
      yield* fs.writeFileString(
        path.join(root, "runtime", "launcher", ".install-complete"),
        "1.0.0\n",
      );
      vi.stubEnv("HOME", root);
      vi.stubEnv("T3_BOOT_SERVICE_UNIT", "t3code.plist");

      yield* Effect.promise(() =>
        expect(runLauncher(root)).rejects.toThrow("Active child exited unexpectedly (0)."),
      );

      assert.isTrue(yield* fs.exists(path.join(versionDir("1.0.0"), "started")));
      assert.isFalse(yield* fs.exists(path.join(versionDir("1.1.0"), "started")));
    }),
  );

  it.effect("refuses non-install legacy documents without rewriting or spawning", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const path = yield* Path.Path;
      const root = yield* fs.makeTempDirectoryScoped({ prefix: "t3-service-launcher-reject-" });
      const statePath = path.join(root, "runtime", "service-state.json");
      const versionDir = path.join(root, "runtime", "versions", "1.0.0");
      yield* writeFakeRuntime(
        fs,
        path,
        versionDir,
        `
import { writeFileSync } from "node:fs";
writeFileSync(new URL("./started", import.meta.url), "");
process.exit(0);
`,
      );
      const legacy = { protocol: 2, activeVersion: "1.0.0" };
      for (const contents of [
        JSON.stringify({
          ...legacy,
          update: {
            id: "u",
            fromVersion: "1.0.0",
            targetVersion: "1.1.0",
            dbPath: "/tmp/state.sqlite",
            status: "pending",
          },
        }),
        JSON.stringify({ ...legacy, update: null }),
        JSON.stringify({ ...legacy, extra: true }),
        JSON.stringify({ ...legacy, protocol: 1 }),
        JSON.stringify({ ...legacy, protocol: 5 }),
        JSON.stringify({ ...legacy, activeVersion: "latest" }),
        "{ invalid JSON",
      ]) {
        yield* fs.writeFileString(statePath, contents);
        yield* Effect.promise(() =>
          expect(runLauncher(root)).rejects.toThrow("Service state is invalid or unsupported."),
        );
        assert.equal(yield* fs.readFileString(statePath), contents);
        assert.isFalse(yield* fs.exists(path.join(versionDir, "started")));
      }
    }),
  );

  it.effect("waits without exiting and restarts once the other owner releases the T3 home", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const path = yield* Path.Path;
      const root = yield* fs.makeTempDirectoryScoped({ prefix: "t3-service-reclaim-" });
      const statePath = path.join(root, "runtime", "service-state.json");
      const ownerPath = path.join(root, "userdata", "server-owner.sqlite");
      yield* fs.makeDirectory(path.dirname(ownerPath), { recursive: true });
      yield* writeFakeRuntime(
        fs,
        path,
        path.join(root, "runtime", "versions", "1.0.0"),
        [
          `const db = new (require("node:sqlite").DatabaseSync)(${JSON.stringify(ownerPath)});`,
          `try { db.exec("PRAGMA busy_timeout = 0; BEGIN EXCLUSIVE;"); }`,
          `catch { process.exit(${SERVER_EXIT_CODE_STATE_DIR_OWNED}); }`,
          'process.send("owner");',
          "setInterval(() => {}, 1_000);",
        ].join("\n"),
      );
      yield* Effect.promise(() =>
        writeServiceState(statePath, {
          protocol: SERVICE_LAUNCHER_PROTOCOL,
          activeVersion: "1.0.0",
        }),
      );
      using otherOwner = new NodeSqlite.DatabaseSync(ownerPath);
      otherOwner.exec("BEGIN EXCLUSIVE;");
      const refused = Promise.withResolvers<void>();
      const owned = Promise.withResolvers<void>();
      let spawnCount = 0;
      const launcher = new Launcher(
        root,
        yield* Effect.promise(() => readServiceState(statePath)),
        {
          stateDirOwnerPollMs: 10,
          writeLog: (line) => {
            if (line.includes("owns this T3 home")) refused.resolve();
          },
          onChildSpawn: (child) => {
            spawnCount += 1;
            child.once("message", () => owned.resolve());
          },
        },
      );
      let completed = false;
      const running = launcher.run().finally(() => {
        completed = true;
      });
      yield* Effect.promise(() => refused.promise);
      assert.isFalse(completed);
      // An idle launcher must not make an SSH launch wait for a server it is not starting.
      assert.isFalse(yield* Effect.promise(() => serviceLauncherIsServing(root)));
      otherOwner.close();
      yield* Effect.promise(() => owned.promise);
      assert.isTrue(yield* Effect.promise(() => serviceLauncherIsServing(root)));
      yield* Effect.promise(() => launcher.stop("SIGTERM"));
      yield* Effect.promise(() => running);
      assert.strictEqual(spawnCount, 2);
    }),
  );

  it.effect("holds its lock while it serves and stops the server over IPC, marker set", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const path = yield* Path.Path;
      const root = yield* fs.makeTempDirectoryScoped({ prefix: "t3-service-control-" });
      const statePath = path.join(root, "runtime", "service-state.json");
      const databasePath = path.join(root, "userdata", "state.sqlite");
      const reportPath = path.join(root, "stopped-with-marker");
      yield* fs.makeDirectory(path.dirname(databasePath), { recursive: true });
      yield* fs.writeFileString(databasePath, "database");
      const encoded = JSON.stringify({
        databasePath,
        reportPath,
        markerPath: path.join(root, "runtime", SERVICE_STOP_MARKER_FILE),
      });
      const childSource = `
const fs = require("node:fs");
const paths = ${encoded};
process.on("message", (message) => {
  if (message.type !== "stop") return;
  fs.writeFileSync(paths.reportPath, String(fs.existsSync(paths.markerPath)));
  process.exit(0);
});
process.send("ready");
`;
      for (const version of ["1.0.0", "1.1.0"]) {
        yield* writeFakeRuntime(
          fs,
          path,
          path.join(root, "runtime", "versions", version),
          childSource,
        );
      }
      yield* Effect.promise(() =>
        writeServiceState(statePath, {
          protocol: SERVICE_LAUNCHER_PROTOCOL,
          activeVersion: "1.0.0",
        }),
      );
      const lockPath = serviceLauncherLockPath(root);
      const serving = Promise.withResolvers<void>();
      const launcher = new Launcher(
        root,
        yield* Effect.promise(() => readServiceState(statePath)),
        {
          lockPath,
          stopChildOverIpc: true,
          onChildSpawn: (child) => {
            child.once("message", () => serving.resolve());
          },
        },
      );
      const running = launcher.run();
      yield* Effect.promise(() => Promise.race([serving.promise, running]));

      assert.isTrue(yield* Effect.promise(() => serviceLauncherIsRunning(lockPath)));
      // What losing the task's console does.
      yield* Effect.promise(() => launcher.stop("SIGTERM"));
      yield* Effect.promise(() => running);
      assert.equal(yield* fs.readFileString(reportPath), "true");
      assert.isFalse(yield* Effect.promise(() => serviceLauncherIsRunning(lockPath)));
    }),
  );
});
