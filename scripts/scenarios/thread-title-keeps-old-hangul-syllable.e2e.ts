import { expect } from "e2e";

import { keepTitleSeed } from "./keepTitleSeed.ts";
import { test, WEB } from "./rs3.ts";

test(
  "An automatic thread title keeps an Old Hangul syllable intact",
  WEB,
  async ({ rs3, app, browser, screen }) => {
    await rs3.project("demo");
    await browser.addInitScript(keepTitleSeed);
    await rs3.open();
    const prefix = "a".repeat(48);
    const composer = screen.getByRole("textbox");
    await composer.waitFor({ timeout: 120_000 });
    await composer.fill(`${prefix} ᄒᆞᆫ글 follows`);
    await composer.press("Enter");

    const title = screen.getByRole("heading", new RegExp(`^${prefix}`));
    await title.waitFor();
    await app.screenshot("first-message-title");
    expect(await title.textContent()).toBe(`${prefix}...`);
  },
);
