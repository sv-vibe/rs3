import { expect } from "e2e";

import { pickFile } from "./pickFile.ts";
import { test, WEB } from "./rs3.ts";

const CHAPTERS = String.raw`{\rtf1\ansi\pard\pagebb Chapter one\par
Chapter two\par
Chapter three\par
\pard Closing note\par}`;

test(
  "An RTF page break before applies to following paragraphs until reset",
  WEB,
  async ({ rs3, app, screen, browser }) => {
    const project = await rs3.project("demo", { "chapters.rtf": CHAPTERS });
    const thread = await rs3.thread({ project, title: "Review chapters", messages: ["Start"] });
    await rs3.open(thread);
    await expect(screen.getByText("fixture turn complete", { exact: false })).toBeVisible();

    await browser.keyboard.press("Control+p");
    await pickFile(browser, screen, "chapters.rtf");

    // The first document preview loads its worker, which a cold Vite cache optimizes on demand.
    const document = browser.frameLocator('iframe[title^="chapters.rtf"]');
    const body = document.locator("body");
    await expect(body).toContainText("Chapter one", { timeout: 120_000 });
    await app.screenshot("first-page");
    await expect(body).toHaveText("Chapter one");
    await expect(screen.getByText("Page 1 of 3", { exact: true })).toBeVisible();

    const next = screen.getByRole("button", "Next page", { exact: true });
    await next.tap();
    await expect(body).toHaveText("Chapter two");
    await next.tap();
    await expect(body).toHaveText("Chapter three Closing note");
  },
);
