import { expect } from "e2e";

import { test, WEB } from "./rs3.ts";

test(
  "Regenerate title on a fresh fork reaches the title model with the inherited history",
  WEB,
  async ({ rs3, app, screen }) => {
    const project = await rs3.project("demo");
    const thread = await rs3.thread({
      project,
      title: "Earlier work",
      messages: ["Review storage options"],
    });
    await rs3.open(thread);

    await expect(screen.getByText("first fixture turn complete", { exact: false })).toBeVisible();
    await screen.getByRole("button", "Fork from this response").first().tap();
    const forkActions = screen.getByRole("button", "Thread actions for Earlier work fork");
    await expect(forkActions).toBeVisible();

    await forkActions.tap();
    await screen.getByRole("menuitem", "Regenerate title").tap();
    await expect(
      screen.getByRole("button", "Thread actions for Review storage options"),
    ).toBeVisible();
    await app.screenshot("regenerate-result");
  },
);
