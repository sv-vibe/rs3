import * as NodeServices from "@effect/platform-node/NodeServices";
import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Path from "effect/Path";
import * as ChildProcess from "effect/process/ChildProcess";
import * as ChildProcessSpawner from "effect/process/ChildProcessSpawner";
import * as HostProcess from "@rs3/shared/HostProcess";

import { mergeProviderInstanceEnvironment } from "./instanceEnvironment.ts";

// Effect's spawner extends the real process.env, so these cases set it and return what was there.
function replaceServerEnv(values: Record<string, string | undefined>) {
  const previous = Object.fromEntries(Object.keys(values).map((key) => [key, process.env[key]]));
  for (const [key, value] of Object.entries(values)) {
    if (value === undefined) delete process.env[key];
    else process.env[key] = value;
  }
  return previous;
}

describe("mergeProviderInstanceEnvironment", () => {
  it.effect.each([{ value: "~/.account", tail: ".account" }])(
    "expands configured provider homes set to $value",
    ({ value, tail }) =>
      Effect.gen(function* () {
        const path = yield* Path.Path;
        const baseEnv = {
          OPENCODE_CONFIG: "~/.inherited-config",
          OPENCODE_CONFIG_DIR: "~/.inherited-directory",
          OPENCODE_DATA_DIR: "~/.inherited-data",
        };
        const environment = yield* mergeProviderInstanceEnvironment(
          [
            { name: "OPENCODE_CONFIG", value, sensitive: false },
            { name: "OPENCODE_CONFIG_DIR", value, sensitive: false },
            { name: "OPENCODE_DATA_DIR", value, sensitive: false },
            { name: "CUSTOM_VALUE", value, sensitive: false },
          ],
          baseEnv,
        );

        expect(environment).toEqual({
          OPENCODE_CONFIG: path.join("/home/ada", tail),
          OPENCODE_CONFIG_DIR: path.join("/home/ada", tail),
          OPENCODE_DATA_DIR: path.join("/home/ada", tail),
          CUSTOM_VALUE: value,
        });
        expect(baseEnv).toEqual({
          OPENCODE_CONFIG: "~/.inherited-config",
          OPENCODE_CONFIG_DIR: "~/.inherited-directory",
          OPENCODE_DATA_DIR: "~/.inherited-data",
        });
      }).pipe(
        Effect.provideService(HostProcess.HomeDirectory, "/home/ada"),
        Effect.provide(NodeServices.layer),
      ),
  );

  it.effect(
    "overrides inherited environment values, preserves empty strings and drops unresolved secrets",
    () =>
      Effect.gen(function* () {
        expect(
          yield* mergeProviderInstanceEnvironment(
            [
              { name: "OPENROUTER_API_KEY", value: "sk-or-test", sensitive: true },
              { name: "ANTHROPIC_API_KEY", value: "", sensitive: false },
              {
                name: "OPENAI_API_KEY",
                value: {
                  provider: "personal",
                  reference: "legacy/reference",
                },
                sensitive: true,
              },
            ],
            { ANTHROPIC_API_KEY: "inherited", OPENAI_API_KEY: "inherited", PATH: "/bin" },
          ),
        ).toEqual({
          OPENROUTER_API_KEY: "sk-or-test",
          ANTHROPIC_API_KEY: "",
          PATH: "/bin",
        });
      }),
  );

  const appDir = "/tmp/.mount_Rs3-CodXXXX";
  const systemLibraryPath = "/home/ada/lib:/home/ada/.local/lib";
  it.effect.each([
    {
      label: "without configured variables",
      environment: undefined,
      libraryPath: `${appDir}/usr/lib;${systemLibraryPath}`,
      keptLibraryPath: systemLibraryPath,
    },
    {
      label: "alongside configured variables",
      environment: [{ name: "CUSTOM_VALUE", value: "set", sensitive: false }],
      libraryPath: `${appDir}/usr/lib;${systemLibraryPath}`,
      keptLibraryPath: systemLibraryPath,
    },
  ])(
    "drops the AppImage runtime from the inherited environment $label",
    ({ environment, libraryPath, keptLibraryPath }) =>
      Effect.gen(function* () {
        const merged = yield* mergeProviderInstanceEnvironment(environment, {
          APPIMAGE: "/home/ada/rs3-Code.AppImage",
          APPDIR: appDir,
          ARGV0: "/home/ada/rs3-Code.AppImage",
          OWD: "/home/ada",
          PATH: `${appDir}:${appDir}/usr/sbin::/usr/bin`,
          LD_LIBRARY_PATH: libraryPath,
          XDG_DATA_DIRS: `${appDir}/usr/share/:/usr/share`,
          GSETTINGS_SCHEMA_DIR: `${appDir}/usr/share/glib-2.0/schemas`,
        });

        expect(merged).toEqual({
          PATH: ":/usr/bin",
          LD_LIBRARY_PATH: keptLibraryPath,
          XDG_DATA_DIRS: "/usr/share",
          ...(environment ? { CUSTOM_VALUE: "set" } : {}),
        });
      }),
  );

  it.live("keeps the AppImage runtime out of a spawn that extends the server's environment", () =>
    Effect.gen(function* () {
      const runtime = {
        APPIMAGE: "/home/ada/rs3-Code.AppImage",
        APPDIR: appDir,
        ARGV0: "/home/ada/rs3-Code.AppImage",
        OWD: "/home/ada",
        LD_LIBRARY_PATH: `${appDir}/usr/lib`,
      };
      const keys = Object.keys(runtime);
      yield* Effect.acquireRelease(
        Effect.sync(() => replaceServerEnv(runtime)),
        (previous) => Effect.sync(() => replaceServerEnv(previous)),
      );
      const spawner = yield* ChildProcessSpawner.ChildProcessSpawner;
      const seen = yield* spawner.string(
        ChildProcess.make(
          process.execPath,
          [
            "-e",
            `process.stdout.write(JSON.stringify(${JSON.stringify(keys)}.filter((key) => key in process.env)))`,
          ],
          { env: yield* mergeProviderInstanceEnvironment(undefined), extendEnv: true },
        ),
      );

      expect(JSON.parse(seen)).toEqual([]);
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  );

  it.effect("replaces every inherited spelling of a name on Windows, and only there", () =>
    Effect.gen(function* () {
      const merge = (platform: NodeJS.Platform) =>
        mergeProviderInstanceEnvironment(
          [{ name: "Https_Proxy", value: "http://gateway", sensitive: false }],
          { HTTPS_PROXY: "http://mine", PATH: "/bin" },
        ).pipe(Effect.provideService(HostProcess.Platform, platform));
      // A home variable in another spelling is still expanded.
      expect(
        yield* mergeProviderInstanceEnvironment(
          [{ name: "OpenCode_Config", value: "~/corp", sensitive: false }],
          {},
        ).pipe(
          Effect.provideService(HostProcess.Platform, "win32"),
          Effect.provideService(HostProcess.HomeDirectory, "/home/ada"),
        ),
      ).toEqual({ OPENCODE_CONFIG: "/home/ada/corp" });
      // Upper case sorts first, so it also wins where a spawn merges the parent environment back.
      expect(yield* merge("win32")).toEqual({ HTTPS_PROXY: "http://gateway", PATH: "/bin" });
      expect(yield* merge("linux")).toEqual({
        HTTPS_PROXY: "http://mine",
        Https_Proxy: "http://gateway",
        PATH: "/bin",
      });
    }),
  );
});
