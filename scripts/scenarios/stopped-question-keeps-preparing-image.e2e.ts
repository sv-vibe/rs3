import { expect } from "e2e";
import {
  expectHeldImageCompressions,
  finishImageCompression,
  holdImageCompression,
  pasteWideScreenshot,
} from "./image-compression-hold.ts";
import { test, WEB } from "./rs3.ts";
test(
  "Stopping an unanswered question keeps a screenshot that is still preparing",
  WEB,
  async ({ rs3, app, browser }) => {
    await holdImageCompression(browser);
    const project = await rs3.project("demo");
    await rs3.open(
      await rs3.thread({
        project,
        title: "Question",
        messages: ["Ask for a screenshot."],
        model: "question",
      }),
    );
    const composer = browser.locator('[data-chat-composer-form="true"]');
    const question = browser.locator(
      '[data-chat-composer-form="true"] [data-pending-user-input-toggle]',
    );
    await question.waitFor({ timeout: 60_000 });
    await composer.getByRole("textbox").fill("Here is the screenshot.");
    await pasteWideScreenshot(browser);
    await expectHeldImageCompressions(browser, 1);
    await composer.getByRole("button", "Stop generation").tap();
    await question.waitFor({ state: "hidden" });

    await finishImageCompression(browser);
    await app.screenshot("draft-after-stopping-question");
    await expect(
      browser.locator(
        '[data-chat-composer-form="true"] button[aria-label="Preview screenshot.png"]:enabled',
      ),
    ).toBeVisible();
  },
);
