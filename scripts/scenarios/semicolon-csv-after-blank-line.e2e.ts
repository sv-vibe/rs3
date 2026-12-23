import { expect } from "e2e";

import { pickFile } from "./pickFile.ts";
import { test, WEB } from "./rs3.ts";

test(
  "Semicolon CSV after a blank line uses the first nonblank line as the header",
  WEB,
  async ({ rs3, app, browser, screen }) => {
    const project = await rs3.project("demo", {
      "inventory.csv": "\r\nItem;Price\r\nBolt;3\r\n",
    });
    const thread = await rs3.thread({ project, title: "Check inventory", messages: ["Start"] });
    await rs3.open(thread);
    await screen.getByText("fixture turn complete", { exact: false }).waitFor();
    await browser.keyboard.press("Control+p");
    await pickFile(browser, screen, "inventory.csv");

    const bolt = screen.getByText(/^Bolt(?:;3)?$/);
    await bolt.waitFor();
    await app.screenshot("inventory-table");
    await expect(bolt).toHaveText("Bolt");
    await expect(screen.getByRole("columnheader", "Item", { exact: true })).toBeVisible();
    await expect(screen.getByRole("columnheader", "Price", { exact: true })).toBeVisible();
  },
);
