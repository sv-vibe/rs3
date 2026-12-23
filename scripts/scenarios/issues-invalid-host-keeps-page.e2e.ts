import { expect } from "e2e";

import { test, WEB } from "./rs3.ts";

test("An invalid host filter keeps the Issues page open", WEB, async ({ rs3, app, browser }) => {
  await rs3.project("demo");
  await rs3.open("/issues?host=true");

  await app.screenshot("issues-invalid-host");
  await expect(browser.locator("h1")).toHaveText("Issues");
});
