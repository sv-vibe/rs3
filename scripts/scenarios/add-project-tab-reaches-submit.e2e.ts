import { expect } from "e2e";

import { test, WEB } from "./rs3.ts";

test(
  "Tab moves from the add-project Git URL field to its submit button",
  WEB,
  async ({ rs3, app, screen, browser }) => {
    await rs3.project("demo");
    await rs3.open();

    await screen.getByRole("combobox", "Projects").tap();
    await screen.getByRole("option", "Add project").tap();
    await screen.getByText("Git URL").tap();
    await screen.getByRole("combobox").fill("https://gitlab.example.invalid/team/demo.git");
    const submit = screen.getByRole("button", "Continue (Enter)");
    await expect(submit).toBeEnabled();

    await browser.keyboard.press("Tab");
    await app.screenshot("after-tab");
    await expect(submit).toBeFocused();
  },
);
