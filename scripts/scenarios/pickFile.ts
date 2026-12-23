import type { Browser } from "@e2e-dev/web";
import type { Screen } from "e2e";

/**
 * Filters the open file picker and picks `name`. The picker ignores rows kept from the previous
 * search, so this waits for the new results, which are the ones that highlight the match.
 */
export async function pickFile(browser: Browser, screen: Screen, name: string) {
  await screen.getByPlaceholder("Search files…").fill(name);
  await browser.locator('[role="option"]:has(strong)').filter({ hasText: name }).tap();
}
