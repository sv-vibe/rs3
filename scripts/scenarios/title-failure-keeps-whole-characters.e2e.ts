import { expect } from "e2e";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Path from "effect/Path";

import { RS3_HOME } from "../e2e.config.ts";
import { runPromise, test, WEB } from "./rs3.ts";

const KEPT = "The title model refused this request. ".repeat(10).slice(0, 298);
// The emoji's two UTF-16 units straddle unit 299, where the server cuts the failure message.
const FAKE_OPENCODE = `#!/bin/sh
printf '%s\\n' '${KEPT}😀 and the rest of the error' >&2
exit 1
`;

test(
  "A long title regeneration failure ends without a broken character",
  WEB,
  async ({ rs3, app, browser, screen }) => {
    const { fakeOpenCode, settingsPath, originalSettings } = await runPromise(
      Effect.gen(function* () {
        const fs = yield* FileSystem.FileSystem;
        const path = yield* Path.Path;
        return {
          fakeOpenCode: path.join(RS3_HOME, "bin/fake-opencode"),
          settingsPath: path.join(RS3_HOME, "userdata/settings.json"),
          originalSettings: yield* fs.readFileString(path.join(RS3_HOME, "userdata/settings.json")),
        };
      }),
    );
    const project = await rs3.project("demo");
    const thread = await rs3.thread({ project, title: "Earlier work", messages: ["first"] });
    const settings = JSON.parse(originalSettings);
    settings.providerInstances.opencode = {
      driver: "opencode",
      enabled: true,
      config: { binaryPath: fakeOpenCode },
    };
    const nextSettings = JSON.stringify(settings);
    try {
      await runPromise(
        Effect.gen(function* () {
          const fs = yield* FileSystem.FileSystem;
          yield* fs.writeFileString(fakeOpenCode, FAKE_OPENCODE);
          yield* fs.chmod(fakeOpenCode, 0o755);
          yield* fs.writeFileString(settingsPath, nextSettings);
        }),
      );

      await rs3.open(thread);

      await screen.getByRole("button", "Thread actions for Earlier work").tap();
      await screen.getByRole("menuitem", "Regenerate title").tap();
      await expect(screen.getByText("Failed to regenerate thread title")).toBeVisible();
      // Read the toast once: it closes by itself, and its four-line clamp hides the cut.
      const message = await browser.locator('[data-slot="toast-description"]').textContent();
      await app.screenshot("regenerate-failed");
      expect(message).toBe(`${KEPT}…`);
    } finally {
      await runPromise(
        Effect.gen(function* () {
          const fs = yield* FileSystem.FileSystem;
          yield* fs.writeFileString(settingsPath, originalSettings);
          yield* fs.remove(fakeOpenCode, { force: true });
        }),
      );
    }
  },
);
