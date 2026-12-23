import * as NodeURL from "node:url";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Path from "effect/Path";
import * as Ref from "effect/Ref";
import * as Schema from "effect/Schema";

import * as HostProcess from "@t3tools/shared/HostProcess";
import { promptLinkAppPath } from "@t3tools/shared/promptLinks";
import { readPairingAppLink } from "@t3tools/shared/remote";
import * as ElectronApp from "../electron/ElectronApp.ts";
import * as ElectronWindow from "../electron/ElectronWindow.ts";
import * as DesktopEnvironment from "./DesktopEnvironment.ts";
import * as DesktopState from "./DesktopState.ts";
import * as DesktopUserData from "./DesktopUserData.ts";
import * as DesktopWebLinks from "./DesktopWebLinks.ts";

/** Holds the single-instance lock, and receives what later launches and the OS open in this app. */
export class DesktopInstance extends Context.Service<
  DesktopInstance,
  {
    readonly configure: Effect.Effect<
      void,
      never,
      ElectronWindow.ElectronWindow | DesktopState.DesktopState | DesktopWebLinks.DesktopWebLinks
    >;
  }
>()("@t3tools/desktop/app/DesktopInstance") {}

const decodeLaunchMetadata = Schema.decodeUnknownOption(Schema.Struct({ execPath: Schema.String }));

// Matches devSupervisedLaunchFlag in apps/desktop/scripts/dev-electron.mjs.
const DEV_SUPERVISED_LAUNCH_FLAG = "--t3code-dev-supervised";

const isWebLink = (value: string) => {
  if (!URL.canParse(value)) return false;
  const { protocol } = new URL(value);
  return protocol === "http:" || protocol === "https:";
};

const isWebPageFile = (path: string) => /\.x?html?$/i.test(path);

const isAppLink = (value: string) =>
  promptLinkAppPath(value) !== null || readPairingAppLink(value) !== null;

/** @public */
export const make = Effect.gen(function* () {
  const environment = yield* DesktopEnvironment.DesktopEnvironment;
  const electronApp = yield* ElectronApp.ElectronApp;
  const path = yield* Path.Path;

  // Must not yield: Chromium opens the profile at the first event-loop turn, before ready.
  const userDataPath = yield* DesktopUserData.resolveUserDataPath(environment);
  yield* electronApp.setPath("userData", userDataPath);

  const env = yield* HostProcess.Environment;
  const execPath =
    (environment.platform === "linux" ? env.APPIMAGE?.trim() : undefined) ||
    (yield* HostProcess.ExecutablePath);
  // Interrupt before runtime construction because quit is asynchronous.
  if (!(yield* electronApp.requestSingleInstanceLock({ execPath }))) {
    yield* electronApp.quit;
    return yield* Effect.interrupt;
  }
  yield* DesktopUserData.clearStaleGpuCaches({
    userDataPath,
    electronVersion: process.versions.electron,
  });

  const pendingSecondInstances: Array<readonly [readonly string[], unknown]> = [];
  let handleSecondInstance = (argv: readonly string[], additionalData?: unknown) => {
    pendingSecondInstances.push([argv, additionalData]);
  };
  yield* electronApp.on(
    "second-instance",
    (_event: unknown, argv: readonly string[], _cwd?: string, additionalData?: unknown) => {
      handleSecondInstance(argv, additionalData);
    },
  );
  // macOS hands launch links and files to these events, which can fire before configure runs.
  const pendingOpenUrls: Array<string> = [];
  let handleOpenUrl = (url: string) => {
    pendingOpenUrls.push(url);
  };
  yield* electronApp.on("open-url", (event: { preventDefault: () => void }, url: string) => {
    if (!isWebLink(url) && !isAppLink(url)) return;
    event.preventDefault();
    handleOpenUrl(url);
  });
  yield* electronApp.on("open-file", (event: { preventDefault: () => void }, file: string) => {
    if (!isWebPageFile(file)) return;
    event.preventDefault();
    handleOpenUrl(NodeURL.pathToFileURL(file).href);
  });

  return DesktopInstance.of({
    configure: Effect.gen(function* () {
      const electronWindow = yield* ElectronWindow.ElectronWindow;
      const webLinks = yield* DesktopWebLinks.DesktopWebLinks;
      const { quitClosedWindows } = yield* DesktopState.DesktopState;
      const runPromise = Effect.runPromiseWith(yield* Effect.context<never>());

      handleOpenUrl = (url) => void runPromise(webLinks.receive(url));
      const launchLink = (yield* HostProcess.Arguments).find(isAppLink);
      if (launchLink !== undefined) handleOpenUrl(launchLink);
      for (const url of pendingOpenUrls.splice(0)) handleOpenUrl(url);

      let relaunchAfterQuit = false;
      handleSecondInstance = (argv, additionalData) => {
        // dev-electron.mjs tags its launches. One that lost the single-instance lock to a
        // window still running must not pull that window forward.
        if (argv.includes(DEV_SUPERVISED_LAUNCH_FLAG)) return;
        // Quit has closed every window but still holds the lock, so this launch already quit.
        // Electron starts it again once this process exits.
        if (Ref.getUnsafe(quitClosedWindows)) {
          if (relaunchAfterQuit) return;
          relaunchAfterQuit = true;
          const incoming = decodeLaunchMetadata(additionalData);
          void runPromise(
            electronApp.relaunch({
              execPath:
                Option.isSome(incoming) && path.isAbsolute(incoming.value.execPath)
                  ? incoming.value.execPath
                  : execPath,
              args: argv.slice(1),
            }),
          );
          return;
        }
        const link = argv.find(isAppLink);
        if (link !== undefined) return handleOpenUrl(link);
        void runPromise(
          Effect.gen(function* () {
            const mainWindow = yield* electronWindow.currentMainOrFirst;
            if (Option.isSome(mainWindow)) yield* electronWindow.reveal(mainWindow.value);
          }),
        );
      };
      for (const [argv, additionalData] of pendingSecondInstances.splice(0)) {
        handleSecondInstance(argv, additionalData);
      }
    }).pipe(Effect.withSpan("desktop.instance.configure")),
  });
});

export const layer = Layer.effect(DesktopInstance, make);
