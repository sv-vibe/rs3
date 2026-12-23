import { expect } from "e2e";

import { test, WEB } from "./rs3.ts";

test(
  "A seeded thread opens by its link and shows its history",
  WEB,
  async ({ rs3, app, screen }) => {
    const project = await rs3.project("demo");
    const thread = await rs3.thread({
      project,
      title: "Earlier work",
      messages: ["first", "second"],
    });
    await rs3.open(thread);

    await expect(screen.getByText("second fixture turn complete", { exact: false })).toBeVisible();
    await app.screenshot("thread");
  },
);
