import { expect } from "e2e";

import { pickFile } from "./pickFile.ts";
import { test, WEB } from "./rs3.ts";

const CHAPTERS = String.raw`{\rtf1\ansi\pard Introduction\par
{\pagebb Chapter opening\par}
Closing note\par}`;

test(
  "An RTF page break stays inside the paragraph formatting group",
  WEB,
  async ({ rs3, app, screen, browser }) => {
    await rs3.project("demo", { "chapters.rtf": CHAPTERS });
    await rs3.open();
    await screen.getByRole("button", "New thread in demo", { exact: true }).tap();
    await browser.keyboard.press("Control+p");
    await pickFile(browser, screen, "chapters.rtf");

    const document = browser.frameLocator('iframe[title^="chapters.rtf"]');
    const body = document.locator("body");
    await body.getByText("Introduction").waitFor({ timeout: 120_000 });
    await screen.getByRole("button", "Next page", { exact: true }).tap();
    await body.getByText("Chapter opening", { exact: false }).waitFor();
    await app.screenshot("second-page-of-chapters");
    await expect(body).toHaveText("Chapter opening Closing note");
  },
);
