import * as NodeServices from "@effect/platform-node/NodeServices";
import { expect, it } from "@effect/vitest";
import * as HostProcess from "@rs3/shared/HostProcess";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Path from "effect/Path";

import packageJson from "../../package.json" with { type: "json" };
import { posixLauncherScript } from "../cloud/pinnedRuntime.ts";
import { resolveHostCliCommand } from "./invocation.ts";

it.layer(NodeServices.layer)("host CLI commands", (it) => {
  const hostCommand = (input: {
    readonly node: string;
    readonly entry: string;
    readonly path?: string;
    readonly env?: Record<string, string>;
    readonly executable?: boolean;
    readonly args?: ReadonlyArray<string>;
  }) =>
    resolveHostCliCommand("service restart", input.args).pipe(
      Effect.map(({ command }) => command),
      Effect.provideService(HostProcess.ExecutablePath, input.node),
      Effect.provideService(HostProcess.Arguments, [input.node, input.entry]),
      Effect.provideService(HostProcess.IsExecutable, input.executable ?? false),
      Effect.provideService(HostProcess.Platform, "linux"),
      Effect.provideService(HostProcess.Environment, { PATH: input.path ?? "", ...input.env }),
    );

  const pathWithRs3 = Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem;
    const path = yield* Path.Path;
    const bin = yield* fs.makeTempDirectoryScoped();
    yield* fs.writeFileString(path.join(bin, "rs3"), "#!/bin/sh\n", { mode: 0o755 });
    return bin;
  });

  it.effect("names this install's launcher when rs3 is not on PATH", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const path = yield* Path.Path;
      const home = yield* fs.makeTempDirectoryScoped();
      const shim = path.join(home, ".local bin", "rs3");
      yield* fs.makeDirectory(path.dirname(shim), { recursive: true });
      yield* fs.writeFileString(shim, "#!/bin/sh\n", { mode: 0o755 });
      const desktop = {
        node: "/tmp/.mount_T3abc/rs3",
        entry: "/tmp/.mount_T3abc/resources/app.asar/apps/server/dist/bin.mjs",
        env: { RS3_CLI_PATH: shim },
      };

      expect(yield* hostCommand(desktop)).toBe(`'${shim}' service restart`);

      // An unrelated `rs3` on PATH, such as an older npm global, is another install's CLI.
      expect(yield* hostCommand({ ...desktop, path: yield* pathWithRs3 })).toBe(
        `'${shim}' service restart`,
      );

      // The link the app installs onto PATH leads to its own launcher, so plain `rs3` is right.
      const linked = yield* fs.makeTempDirectoryScoped();
      yield* fs.symlink(shim, path.join(linked, "rs3"));
      expect(yield* hostCommand({ ...desktop, path: linked })).toBe("rs3 service restart");

      expect(
        yield* hostCommand({
          node: "/opt/rs3/rs3",
          entry: "/opt/rs3/rs3",
          executable: true,
        }),
      ).toBe("/opt/rs3/rs3 service restart");

      // A standalone executable started directly (systemd, no launcher) is still this install.
      expect(
        yield* hostCommand({
          node: "/opt/rs3/rs3",
          entry: "/opt/rs3/rs3",
          executable: true,
          path: yield* pathWithRs3,
        }),
      ).toBe("/opt/rs3/rs3 service restart");

      // The POSIX install script execs the versioned runtime instead of symlinking it.
      const runtime = path.join(home, "data/runtime/versions/1.0.0/rs3");
      const otherRuntime = path.join(home, "data/runtime/versions/0.9.0/rs3");
      const runtimeAlias = path.join(home, ".rs3/runtime/versions/1.0.0/rs3");
      const installBin = path.join(home, "install-bin");
      yield* fs.makeDirectory(path.dirname(runtime), { recursive: true });
      yield* fs.makeDirectory(path.dirname(otherRuntime), { recursive: true });
      yield* fs.makeDirectory(installBin, { recursive: true });
      yield* fs.writeFileString(runtime, "", { mode: 0o755 });
      yield* fs.writeFileString(otherRuntime, "", { mode: 0o755 });
      yield* fs.symlink(path.join(home, "data"), path.join(home, ".rs3"));
      const installLauncher = path.join(installBin, "rs3");
      const installed = { node: runtime, entry: runtime, executable: true, path: installBin };
      yield* fs.writeFileString(installLauncher, posixLauncherScript(runtimeAlias), {
        mode: 0o755,
      });
      expect(yield* hostCommand(installed)).toBe("rs3 service restart");
      const launcherAlias = path.join(home, "launcher-alias");
      yield* fs.makeDirectory(launcherAlias, { recursive: true });
      yield* fs.symlink(installLauncher, path.join(launcherAlias, "rs3"));
      expect(yield* hostCommand({ ...installed, path: launcherAlias })).toBe("rs3 service restart");
      yield* fs.writeFileString(installLauncher, posixLauncherScript(otherRuntime), {
        mode: 0o755,
      });
      expect(yield* hostCommand(installed)).toBe(`${runtime} service restart`);
      yield* fs.writeFileString(installLauncher, posixLauncherScript("./rs3"), { mode: 0o755 });
      expect(yield* hostCommand(installed)).toBe(`${runtime} service restart`);

      // A global npm launcher runs the downloaded executable; PATH's `rs3` is that launcher.
      const prefix = path.join(home, "npm");
      const npmLauncher = path.join(prefix, "lib/node_modules/rs3/bin/rs3.mjs");
      yield* fs.makeDirectory(path.dirname(npmLauncher), { recursive: true });
      yield* fs.makeDirectory(path.join(prefix, "bin"));
      yield* fs.writeFileString(npmLauncher, "", { mode: 0o755 });
      yield* fs.writeFileString(
        path.join(prefix, "lib/node_modules/rs3/package.json"),
        `{"name":"rs3","version":"${packageJson.version}"}`,
      );
      yield* fs.symlink(npmLauncher, path.join(prefix, "bin/rs3"));
      expect(
        yield* hostCommand({
          node: "/home/theo/.rs3/runtime/versions/1.0.0/rs3",
          entry: "/home/theo/.rs3/runtime/versions/1.0.0/rs3",
          executable: true,
          path: path.join(prefix, "bin"),
          env: { RS3_NPM_LAUNCHER_PATH: npmLauncher },
        }),
      ).toBe("rs3 service restart");

      expect(
        yield* hostCommand({ ...desktop, env: { RS3_CLI_PATH: path.join(home, "gone") } }),
      ).toBe("rs3 service restart");
    }),
  );
});
