import { expect } from "e2e";

import { pickFile } from "./pickFile.ts";
import { test, WEB } from "./t3.ts";

test("Semicolon CSV keeps commas in names", WEB, async ({ t3, app, browser, screen }) => {
  const project = await t3.project("demo", {
    "people.csv": "Last, first;Role\nDoe, Jane;Engineer\nRoe, Rick;Designer\nPrince;Artist\n",
  });
  const thread = await t3.thread({ project, title: "Check people", messages: ["Start"] });
  await t3.open(thread);
  await screen.getByText("fixture turn complete", { exact: false }).waitFor();
  await browser.keyboard.press("Control+p");
  await pickFile(browser, screen, "people.csv");

  const name = screen.getByText(/^Doe(?:, Jane)?$/);
  await name.waitFor();
  await app.screenshot("people-table");
  await expect(name).toHaveText("Doe, Jane");
});
