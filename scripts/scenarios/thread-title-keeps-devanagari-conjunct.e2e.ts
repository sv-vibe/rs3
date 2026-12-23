import { expect } from "e2e";

import { keepTitleSeed } from "./keepTitleSeed.ts";
import { test, WEB } from "./rs3.ts";

test(
  "An automatic thread title keeps a Devanagari conjunct intact",
  WEB,
  async ({ rs3, app, browser, screen }) => {
    await rs3.project("demo");
    await browser.addInitScript(keepTitleSeed);
    await rs3.open();

    const prefix = "Please review the changes we made in the module";
    const composer = screen.getByRole("textbox");
    await composer.fill(`${prefix} क्षमा before publishing the release notes`);
    await composer.press("Enter");

    const title = screen.getByRole("heading", new RegExp(`^${prefix}`));
    await title.waitFor();
    await app.screenshot("first-message-title");
    expect(await title.textContent()).toBe(`${prefix}...`);
  },
);
