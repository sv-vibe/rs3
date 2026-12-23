import { expect } from "e2e";

import { pickFile } from "./pickFile.ts";
import { test, WEB } from "./rs3.ts";

// Java's RTFEditorKit writing "Account<em space>Name<en space>Jean<nonbreaking hyphen>Luc".
const JDK_RTF = String.raw`{\rtf1\ansi
{\fonttbl\f0\fnil Monospaced;}

Account\emspace Name\enspace Jean\_ Luc\par
}
`;

test(
  "An RTF preview keeps the spaces and hyphens written as named control words",
  WEB,
  async ({ rs3, app, screen, browser }) => {
    const project = await rs3.project("demo", { "contacts.rtf": JDK_RTF });
    const thread = await rs3.thread({ project, title: "Review contacts", messages: ["Start"] });
    await rs3.open(thread);
    await expect(screen.getByText("fixture turn complete", { exact: false })).toBeVisible();

    await browser.keyboard.press("Control+p");
    await pickFile(browser, screen, "contacts.rtf");

    // The first document preview loads its worker, which a cold Vite cache optimizes on demand.
    await expect(screen.getByText("1 page", { exact: false })).toBeVisible({ timeout: 120_000 });
    const document = browser.frameLocator('iframe[title^="contacts.rtf"]');
    const body = document.locator("body");
    await expect(body).toContainText("Account");
    await app.screenshot("text");
    await expect(body).toHaveText("Account Name Jean‑ Luc");
  },
);
