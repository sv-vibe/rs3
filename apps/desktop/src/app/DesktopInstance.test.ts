import * as NodePathLayer from "@effect/platform-node/NodePath";
import { assert, describe, it } from "@effect/vitest";
import * as HostProcess from "@t3tools/shared/HostProcess";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as Ref from "effect/Ref";

import * as ElectronApp from "../electron/ElectronApp.ts";
import * as ElectronWindow from "../electron/ElectronWindow.ts";
import * as DesktopEnvironment from "./DesktopEnvironment.ts";
import * as DesktopInstance from "./DesktopInstance.ts";
import * as DesktopPreReadyFileSystem from "./DesktopPreReadyFileSystem.ts";
import * as DesktopState from "./DesktopState.ts";
import * as DesktopWebLinks from "./DesktopWebLinks.ts";

const PAIR_LINK = "t3code://pair?pairingUrl=https%3A%2F%2Fvps.example.com%2F%23token%3Dabc";

const harness = (options: { readonly hasLock?: boolean; readonly args?: string[] } = {}) => {
  const events: string[] = [];
  const received: string[] = [];
  const revealed: unknown[] = [];
  const relaunches: unknown[] = [];
  const listeners = new Map<string, (...args: unknown[]) => void>();
  const window = { id: 1 };
  const electronApp = {
    setPath: (name: string, value: string) =>
      Effect.sync(() => void events.push(`setPath:${name}:${value}`)),
    requestSingleInstanceLock: () =>
      Effect.sync(() => {
        events.push("requestSingleInstanceLock");
        return options.hasLock ?? true;
      }),
    quit: Effect.sync(() => void events.push("quit")),
    relaunch: (value: unknown) => Effect.sync(() => void relaunches.push(value)),
    on: (name: string, listener: (...args: unknown[]) => void) =>
      Effect.sync(() => {
        events.push(`on:${name}`);
        listeners.set(name, listener);
      }),
  } as unknown as ElectronApp.ElectronApp["Service"];
  const environment = {
    appDataDirectory: "/nonexistent/app-data",
    isDevelopment: false,
    platform: "darwin",
  } as unknown as DesktopEnvironment.DesktopEnvironment["Service"];
  const layer = DesktopInstance.layer.pipe(
    Layer.provide(
      Layer.mergeAll(
        NodePathLayer.layerPosix,
        DesktopPreReadyFileSystem.layer,
        Layer.succeed(DesktopEnvironment.DesktopEnvironment, environment),
        Layer.succeed(ElectronApp.ElectronApp, electronApp),
      ),
    ),
    Layer.provideMerge(
      Layer.mergeAll(
        DesktopState.layer,
        Layer.succeed(ElectronWindow.ElectronWindow, {
          currentMainOrFirst: Effect.succeedSome(window),
          reveal: (value: unknown) => Effect.sync(() => void revealed.push(value)),
        } as unknown as ElectronWindow.ElectronWindow["Service"]),
        Layer.succeed(DesktopWebLinks.DesktopWebLinks, {
          receive: (url) => Effect.sync(() => void received.push(url)),
          setRendererReady: () => Effect.void,
        }),
        Layer.succeed(HostProcess.Arguments, options.args ?? ["t3"]),
      ),
    ),
  );
  /** Returns whether the app claimed the event from macOS. */
  const open = (name: "open-url" | "open-file", value: string) => {
    let claimed = false;
    listeners.get(name)!({ preventDefault: () => (claimed = true) }, value);
    return claimed;
  };
  const launch = (argv: string[], execPath = "/opt/rs3") =>
    listeners.get("second-instance")!({}, argv, "/tmp", { execPath });
  return { events, received, revealed, relaunches, window, layer, open, launch };
};

describe("DesktopInstance", () => {
  it("takes the profile and the lock before startup can yield to the event loop", () => {
    const { events, layer } = harness();
    // oxlint-disable-next-line t3code/no-manual-effect-runtime-in-tests -- The assertion IS that the layer builds synchronously; it.effect would mask a regression to async.
    Effect.runSync(Effect.scoped(Layer.build(layer)));
    assert.deepEqual(events, [
      "setPath:userData:/nonexistent/app-data/t3code-v2",
      "requestSingleInstanceLock",
      "on:second-instance",
      "on:open-url",
      "on:open-file",
    ]);
  });

  it.effect("quits a second launch before the application runtime is built", () =>
    Effect.gen(function* () {
      const { events, layer } = harness({ hasLock: false });
      const runtime = layer.pipe(
        Layer.flatMap(() => Layer.effectDiscard(Effect.sync(() => void events.push("runtime")))),
      );
      const exit = yield* Effect.exit(Effect.scoped(Layer.build(runtime)));
      assert.isTrue(Exit.hasInterrupts(exit));
      assert.deepEqual(events.slice(1), ["requestSingleInstanceLock", "quit"]);
    }),
  );

  it.effect("delivers links that arrived before configure once, then later ones", () => {
    const test = harness({ args: ["t3", "t3code://new?prompt=launch"] });
    return Effect.gen(function* () {
      const instance = yield* DesktopInstance.DesktopInstance;
      test.launch(["t3", "t3code://threads/env-1/thread-1"]);
      assert.isTrue(test.open("open-url", PAIR_LINK));
      assert.isTrue(test.open("open-file", "/tmp/page.html"));
      assert.deepEqual(test.received, []);

      yield* instance.configure;
      test.launch(["t3", "t3code://new?prompt=later"]);
      assert.isTrue(test.open("open-url", "http://localhost:3000/"));
      yield* Effect.yieldNow;
      assert.deepEqual(test.received, [
        "t3code://new?prompt=launch",
        PAIR_LINK,
        "file:///tmp/page.html",
        "t3code://threads/env-1/thread-1",
        "t3code://new?prompt=later",
        "http://localhost:3000/",
      ]);
      assert.deepEqual(test.revealed, []);
    }).pipe(Effect.provide(test.layer));
  });

  it.effect("leaves other links and files to the system", () => {
    const test = harness();
    return Effect.gen(function* () {
      yield* (yield* DesktopInstance.DesktopInstance).configure;
      assert.isFalse(test.open("open-url", "t3code://pair"));
      assert.isFalse(test.open("open-url", "t3code://somewhere-else"));
      assert.isFalse(test.open("open-url", "mailto:hello@example.com"));
      assert.isFalse(test.open("open-file", "/tmp/notes.txt"));
      assert.deepEqual(test.received, []);
    }).pipe(Effect.provide(test.layer));
  });

  it.effect("reveals the running window, or reopens a launch that arrives during quit", () => {
    const test = harness();
    return Effect.gen(function* () {
      const instance = yield* DesktopInstance.DesktopInstance;
      test.launch(["t3"]);
      yield* instance.configure;
      test.launch(["t3"]);
      test.launch(["t3", "--t3code-dev-supervised"]);
      yield* Effect.yieldNow;
      assert.deepEqual(test.revealed, [test.window, test.window]);

      yield* Ref.set((yield* DesktopState.DesktopState).quitClosedWindows, true);
      test.launch(["t3", "--flag"]);
      test.launch(["t3", "--again"]);
      yield* Effect.yieldNow;
      assert.deepEqual(test.relaunches, [{ execPath: "/opt/rs3", args: ["--flag"] }]);
      assert.equal(test.revealed.length, 2);
    }).pipe(Effect.provide(test.layer));
  });
});
