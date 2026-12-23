import { expect } from "e2e";

import { pickFile } from "./pickFile.ts";
import { test, WEB } from "./rs3.ts";

test(
  "A long Markdown preview resolves a reference after an unclosed fence in a list item",
  WEB,
  async ({ rs3, app, screen, browser }) => {
    const markdown =
      "[Release notes][release]\n\n" +
      "Background for this release. ".repeat(180) +
      "\n\n## Appendix\n\n1. Example\n   ```text\n   sample\n[release]: https://example.com/releases\n";
    await rs3.project("documentation", { "release.md": markdown });
    await rs3.open();
    await screen.getByTestId("composer-editor").waitFor();
    await browser.keyboard.press("Control+p");
    await pickFile(browser, screen, "release.md");
    await screen.getByRole("button", "Show rendered markdown").tap();
    await screen.getByText("Background for this release.", { exact: false }).waitFor();
    await app.screenshot("list-fence-reference");
    expect(await screen.getByRole("link", "Release notes").count()).toBe(1);
  },
);
