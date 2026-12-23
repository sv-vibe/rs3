import * as NodeServices from "@effect/platform-node/NodeServices";
import { expect, it } from "@effect/vitest";
import * as HostProcess from "@t3tools/shared/HostProcess";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Path from "effect/Path";

import * as PreviewBrowser from "./PreviewBrowser.ts";

const lookup = (platform: NodeJS.Platform, env: Record<string, string>) =>
  PreviewBrowser.PreviewBrowser.pipe(
    Effect.flatMap((browser) =>
      Effect.all({ installed: browser.installed, executable: Effect.exit(browser.executable) }),
    ),
    Effect.provide(Layer.fresh(PreviewBrowser.layer)),
    Effect.provideService(HostProcess.Platform, platform),
    Effect.provideService(HostProcess.Environment, env),
  );

const makeBrowsers = Effect.fn("test.makeBrowsers")(function* (files: ReadonlyArray<string>) {
  const fs = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const root = yield* fs.makeTempDirectoryScoped({ prefix: "t3-preview-browser-" });
  for (const file of files) {
    const target = path.join(root, file);
    yield* fs.makeDirectory(path.dirname(target), { recursive: true });
    yield* fs.writeFileString(target, "#!/bin/sh\n", { mode: 0o755 });
  }
  return (file: string) => path.join(root, file);
});

it.layer(NodeServices.layer)("PreviewBrowser", (it) => {
  it.effect("finds Edge where the Windows installer puts it", () =>
    Effect.gen(function* () {
      const edge = "Microsoft/Edge/Application/msedge.exe";
      const at = yield* makeBrowsers([edge]);
      const { installed } = yield* lookup("win32", {
        ProgramFiles: at("missing"),
        "ProgramFiles(x86)": at(""),
      });
      expect(installed).toEqual(Option.some(at(edge)));
    }),
  );

  it.effect("never replaces a wrong configured browser with another one", () =>
    Effect.gen(function* () {
      const at = yield* makeBrowsers(["google-chrome", "custom"]);
      const PATH = at("");
      expect(
        (yield* lookup("linux", { PATH, [PreviewBrowser.BROWSER_PATH_ENV]: at("custom") }))
          .installed,
      ).toEqual(Option.some(at("custom")));

      const wrong = yield* lookup("linux", { PATH, [PreviewBrowser.BROWSER_PATH_ENV]: at("gone") });
      expect(wrong.installed).toEqual(Option.none());
      expect(String(wrong.executable)).toContain("PreviewBrowserNotFoundError");
    }),
  );
});
