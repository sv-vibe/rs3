import { expect } from "e2e";

import { pickFile } from "./pickFile.ts";
import { test, WEB } from "./rs3.ts";

const notebook = JSON.stringify({
  nbformat: 4,
  nbformat_minor: 5,
  metadata: { language_info: { name: "python" } },
  cells: [
    {
      id: "status",
      cell_type: "code",
      metadata: {},
      execution_count: 1,
      source: ['display({"text/plain": "\\x1b]0;Analysis\\x07Finished"}, raw=True)'],
      outputs: [
        {
          output_type: "display_data",
          metadata: {},
          data: { "text/plain": "\u001b]0;Analysis\u0007Finished" },
        },
      ],
    },
  ],
});

test(
  "A notebook preview shows saved display text without terminal title controls",
  WEB,
  async ({ rs3, app, browser, screen }) => {
    await rs3.project("demo", { "analysis.ipynb": notebook });
    await rs3.open();
    await screen.getByRole("button", "New thread in demo", { exact: true }).tap();

    await browser.keyboard.press("Control+p");
    await pickFile(browser, screen, "analysis.ipynb");
    const result = browser
      .locator("pre")
      .filter({ hasText: "Finished", hasNotText: "display(" })
      .last();
    await result.waitFor();
    await app.screenshot("saved-output");
    expect(await result.textContent()).toBe("Finished");
  },
);
