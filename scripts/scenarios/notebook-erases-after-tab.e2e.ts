import { expect } from "e2e";

import { pickFile } from "./pickFile.ts";
import { test, WEB } from "./rs3.ts";

test(
  "A notebook stream erases the old status after a tab",
  WEB,
  async ({ rs3, app, screen, browser }) => {
    const notebook = {
      nbformat: 4,
      nbformat_minor: 5,
      metadata: { language_info: { name: "python" } },
      cells: [
        {
          id: "status",
          cell_type: "code",
          source: [],
          metadata: {},
          execution_count: 1,
          outputs: [
            {
              output_type: "stream",
              name: "stdout",
              text: "Step\twaiting\u001b[9G\u001b[Kdone",
            },
          ],
        },
      ],
    };
    await rs3.project("demo", { "results.ipynb": JSON.stringify(notebook) });
    await rs3.open();
    await screen.getByTestId("composer-editor").waitFor();
    await browser.keyboard.press("Control+p");
    await pickFile(browser, screen, "results.ipynb");

    const output = screen.getByText(/^Step.*done$/);
    await output.waitFor();
    await app.screenshot("saved-notebook-status");
    expect(await output.textContent()).toMatch(/^Step\s+done$/);
  },
);
