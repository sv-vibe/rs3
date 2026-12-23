import * as NodeServices from "@effect/platform-node/NodeServices";
import * as FileSystem from "effect/FileSystem";
import * as Path from "effect/Path";
import { assert, expect, it } from "@effect/vitest";
import * as HostProcess from "@t3tools/shared/HostProcess";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";

import * as ProcessRunner from "../processRunner.ts";
import { SERVICE_LOG_MAX_BYTES } from "../serviceLauncher.ts";
import { BOOT_SERVICE_PLIST_FILE } from "./bootService.ts";
import {
  SERVICE_LAUNCHER_CONTEXT_ENV,
  SERVICE_LAUNCHER_PROTOCOL,
  SERVICE_UNIT_ENV,
  type ServiceLauncherParentMessage,
} from "./serviceProtocol.ts";
import * as ServiceLauncherClient from "./serviceLauncherClient.ts";

class FakeLauncherProcess {
  readonly connected: boolean;
  readonly env: Record<string, string | undefined>;
  readonly #listeners = new Map<string, Set<(...args: ReadonlyArray<unknown>) => void>>();

  constructor(context: unknown, connected = true) {
    this.connected = connected;
    this.env = { [SERVICE_LAUNCHER_CONTEXT_ENV]: JSON.stringify(context) };
  }

  on = (event: "message" | "disconnect", listener: (...args: ReadonlyArray<unknown>) => void) => {
    const listeners = this.#listeners.get(event) ?? new Set();
    listeners.add(listener);
    this.#listeners.set(event, listeners);
  };

  off = (event: "message" | "disconnect", listener: (...args: ReadonlyArray<unknown>) => void) => {
    this.#listeners.get(event)?.delete(listener);
  };

  emit(message: ServiceLauncherParentMessage) {
    for (const listener of this.#listeners.get("message") ?? []) listener(message);
  }
}

const makeClient = (host: FakeLauncherProcess, currentVersion: string) =>
  ServiceLauncherClient.make({ currentVersion }).pipe(
    Effect.provideService(ServiceLauncherClient.ServiceLauncherHostProcess, host),
    Effect.provideService(HostProcess.Environment, host.env),
    Effect.provide(ProcessRunner.layer.pipe(Layer.provideMerge(NodeServices.layer))),
  );

it.effect("stops the server when the launcher asks over IPC", () =>
  Effect.gen(function* () {
    const host = new FakeLauncherProcess({
      protocol: SERVICE_LAUNCHER_PROTOCOL,
      childVersion: "1.0.0",
    });
    const stopped = yield* Effect.forkChild(
      ServiceLauncherClient.awaitServiceLauncherStop({ currentVersion: "1.0.0" }).pipe(
        Effect.provideService(ServiceLauncherClient.ServiceLauncherHostProcess, host),
        Effect.provideService(HostProcess.Environment, host.env),
      ),
      { startImmediately: true },
    );
    host.emit({ type: "stop" });
    yield* Fiber.join(stopped);
  }),
);

it.effect("ignores launcher context inherited without an IPC channel", () =>
  Effect.gen(function* () {
    const host = new FakeLauncherProcess(
      { protocol: SERVICE_LAUNCHER_PROTOCOL, childVersion: "1.0.0" },
      false,
    );
    const client = yield* makeClient(host, "1.1.0");
    expect(client.managed).toBe(false);
  }),
);

// regression: #37705 a protocol-3 launcher predates the 10 MiB cap on the log launchd appends to
it.layer(NodeServices.layer)("legacy launcher log", (it) => {
  it.effect("caps the log a launchd unit appends to, and only for a server the unit started", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const path = yield* Path.Path;
      const root = yield* fs.makeTempDirectoryScoped({ prefix: "t3-legacy-log-" });
      const log = path.join(root, "logs/boot-service.log");
      const plist = path.join(root, "Library/LaunchAgents", BOOT_SERVICE_PLIST_FILE);
      yield* fs.makeDirectory(path.dirname(log), { recursive: true });
      yield* fs.makeDirectory(path.dirname(plist), { recursive: true });
      yield* fs.writeFileString(
        plist,
        `<plist><dict>\n<key>StandardOutPath</key>\n<string>${log}</string>\n</dict></plist>\n`,
      );
      const oversized = "x".repeat(SERVICE_LOG_MAX_BYTES + 1);
      yield* fs.writeFileString(log, oversized);
      const cap = (environment: Record<string, string>) =>
        ServiceLauncherClient.capLegacyLauncherLog().pipe(
          Effect.provideService(HostProcess.Environment, environment),
          Effect.provideService(HostProcess.HomeDirectory, root),
          Effect.provideService(HostProcess.Platform, "darwin"),
          Effect.provide(ProcessRunner.layer),
        );

      yield* cap({});
      assert.equal((yield* fs.stat(log)).size, BigInt(oversized.length));

      yield* cap({ [SERVICE_UNIT_ENV]: BOOT_SERVICE_PLIST_FILE });
      assert.equal((yield* fs.stat(log)).size, 0n);
      assert.equal(yield* fs.readFileString(`${log}.1`), oversized);
    }),
  );
});
