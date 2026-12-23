import { expect } from "e2e";

import { keepTitleSeed } from "./keepTitleSeed.ts";
import { test, WEB } from "./rs3.ts";

test(
  "A new thread title does not split a joined emoji",
  WEB,
  async ({ rs3, app, browser, screen }) => {
    await rs3.project("demo");
    await browser.addInitScript(keepTitleSeed);
    await rs3.open();

    const prefix = "Please review the changes we made in this module";
    const composer = screen.getByRole("textbox");
    await composer.fill(`${prefix} 👩‍💻 before publishing the release notes`);
    await composer.press("Enter");

    const title = screen.getByRole("heading", new RegExp(`^${prefix}`));
    await title.waitFor();
    await app.screenshot("first-message-title");
    expect(await title.textContent()).toMatch(new RegExp(`^${prefix}(?: 👩‍💻)?\\.\\.\\.$`));
  },
);
