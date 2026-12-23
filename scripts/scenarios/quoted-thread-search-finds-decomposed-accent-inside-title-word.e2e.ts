import { expect } from "e2e";

import { test, WEB } from "./rs3.ts";

test(
  "Quoted thread search finds the same title with an accent inside a word",
  WEB,
  async ({ rs3, app, screen }) => {
    const project = await rs3.project("demo");
    await rs3.open("/");
    await screen.getByRole("button", "New thread in demo", { exact: true }).first().waitFor();
    const composed = "Open résumé";
    const decomposed = "Open re\u0301sume\u0301";
    await rs3.thread({ project, title: decomposed, messages: ["Start"] });
    const thread = await rs3.thread({ project, title: composed, messages: ["Start"] });
    await rs3.open(thread);

    await screen.getByRole("combobox", "Search threads").fill(`"${decomposed}"`);
    const results = screen.getByRole("listbox", "Thread search results");
    await results.getByText(composed, { exact: true }).waitFor();
    await app.screenshot("quoted-title-results");
    await expect(results.getByText(decomposed, { exact: true })).toBeVisible();
  },
);
