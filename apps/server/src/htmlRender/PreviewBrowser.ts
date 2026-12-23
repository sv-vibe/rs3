import * as HostProcess from "@t3tools/shared/HostProcess";
import { resolveCommandPath } from "@t3tools/shared/shell";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Path from "effect/Path";
import * as Schema from "effect/Schema";

/** Names a Chromium-based browser outside the usual install locations. */
export const BROWSER_PATH_ENV = "T3CODE_BROWSER_PATH";

export class PreviewBrowserNotFoundError extends Schema.TaggedError<PreviewBrowserNotFoundError>()(
  "PreviewBrowserNotFoundError",
  { configuredPath: Schema.optional(Schema.String) },
) {
  override get message(): string {
    return this.configuredPath === undefined
      ? `No Chrome, Edge or Chromium was found on the T3 server's machine. Install one there, or set \`${BROWSER_PATH_ENV}\` to its executable in the server's environment and restart the server.`
      : `\`${BROWSER_PATH_ENV}\` names ${this.configuredPath}, which is not an executable file on the T3 server's machine. Correct it and restart the server.`;
  }
}

export class PreviewBrowser extends Context.Service<
  PreviewBrowser,
  {
    readonly executable: Effect.Effect<string, PreviewBrowserNotFoundError>;
    readonly installed: Effect.Effect<Option.Option<string>>;
  }
>()("t3/htmlRender/PreviewBrowser") {}

const LINUX_COMMANDS = [
  "google-chrome-stable",
  "google-chrome",
  "microsoft-edge-stable",
  "microsoft-edge",
  "chromium",
  "chromium-browser",
];
const MAC_APPS = ["Google Chrome", "Microsoft Edge", "Chromium"];
const WINDOWS_PROGRAMS = [
  ["Google", "Chrome", "Application", "chrome.exe"],
  ["Microsoft", "Edge", "Application", "msedge.exe"],
  ["Chromium", "Application", "chrome.exe"],
];

const make = Effect.gen(function* () {
  const fs = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const platform = yield* HostProcess.Platform;
  const env = yield* HostProcess.Environment;
  const services = yield* Effect.context<FileSystem.FileSystem | Path.Path>();
  const configuredPath = env[BROWSER_PATH_ENV]?.trim() || undefined;

  const isExecutable = (file: string) =>
    fs.stat(file).pipe(
      Effect.map(
        (info) => info.type === "File" && (platform === "win32" || (info.mode & 0o111) !== 0),
      ),
      Effect.orElseSucceed(() => false),
    );

  const knownFiles = (): ReadonlyArray<string> => {
    if (platform === "darwin") {
      const roots = ["/Applications", ...(env.HOME ? [path.join(env.HOME, "Applications")] : [])];
      return MAC_APPS.flatMap((app) =>
        roots.map((root) => path.join(root, `${app}.app`, "Contents", "MacOS", app)),
      );
    }
    if (platform === "win32") {
      const roots = [env.ProgramFiles, env["ProgramFiles(x86)"], env.LOCALAPPDATA].filter(
        (root): root is string => root !== undefined && root !== "",
      );
      return WINDOWS_PROGRAMS.flatMap((program) =>
        roots.map((root) => path.join(root, ...program)),
      );
    }
    return [];
  };

  // Looked up on every call, so a browser installed later works without a restart.
  const installed = Effect.gen(function* () {
    if (configuredPath !== undefined) {
      return (yield* isExecutable(configuredPath)) ? Option.some(configuredPath) : Option.none();
    }
    for (const file of knownFiles()) {
      if (yield* isExecutable(file)) return Option.some(file);
    }
    if (platform === "linux") {
      for (const command of LINUX_COMMANDS) {
        const found = yield* resolveCommandPath(command);
        if (found !== null) return Option.some(found);
      }
    }
    return Option.none<string>();
  }).pipe(
    Effect.provideContext(services),
    Effect.provideService(HostProcess.Platform, platform),
    Effect.provideService(HostProcess.Environment, env),
    Effect.withSpan("PreviewBrowser.installed"),
  );

  const executable = installed.pipe(
    Effect.flatMap(
      Option.match({
        onNone: () => Effect.fail(new PreviewBrowserNotFoundError({ configuredPath })),
        onSome: Effect.succeed,
      }),
    ),
  );

  return PreviewBrowser.of({ executable, installed });
});

export const layer = Layer.effect(PreviewBrowser, make);
