import { expect } from "e2e";

import { test, WEB } from "./rs3.ts";

test(
  "A Markdown footnote resolves a definition in a later numbered list item",
  WEB,
  async ({ rs3, app, browser, screen }) => {
    const markdown = [
      "See the source[^source].",
      "",
      "Background paragraph. ".repeat(220),
      "",
      "## Sources",
      "",
      "100. Source details",
      "",
      "     [^source]: Numbered source note.",
      "",
    ].join("\n");
    const project = await rs3.project("documentation", { "sources.md": markdown });
    const thread = await rs3.thread({
      project,
      title: "Source notes",
      messages: ['See :codex-file-citation{path="sources.md"}'],
    });
    await rs3.open(thread);

    await screen.getByRole("button", /^Agent See/).tap();
    await screen.getByRole("link", /^sources\.md/).tap();
    await screen.getByText("Background paragraph.", { exact: false }).waitFor();
    await app.screenshot("numbered-footnote-definition");
    expect(await browser.locator("a[data-footnote-ref]").count()).toBe(1);
    await expect(browser.locator("section[data-footnotes]")).toContainText("Numbered source note.");
  },
);
