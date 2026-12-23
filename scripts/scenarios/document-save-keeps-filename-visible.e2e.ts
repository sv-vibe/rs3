/// <reference lib="dom" />
import { expect } from "e2e";
import JSZip from "jszip";

import { pickFile } from "./pickFile.ts";
import { test, WEB } from "./rs3.ts";

test(
  "Save appearing in the document toolbar keeps the filename visible",
  WEB,
  async ({ rs3, app, browser, screen }) => {
    const filename = "december-backup.zip";
    const path =
      "finance-and-operations/quarterly-reports/approved-for-publication/archived-deliverables/" +
      filename;
    const archive = await new JSZip()
      .file("notes.txt", "Backup notes")
      .generateAsync({ type: "uint8array" });
    await rs3.project("demo", { [path]: archive });
    await rs3.open();
    await screen.getByRole("button", "New thread in demo", { exact: true }).tap();

    await browser.keyboard.press("Control+p");
    await pickFile(browser, screen, filename);
    await screen.getByRole("button", "Save file", { exact: true }).waitFor();
    await screen.getByRole("table", "Archive entries").waitFor();

    const filenameInView = () =>
      browser.evaluate((filename) => {
        const crumb = document.querySelector('[data-current-file-crumb="true"]');
        const viewport = crumb?.closest('[data-slot="scroll-area-viewport"]');
        if (!crumb || !viewport || crumb.textContent !== filename) return false;
        const name = crumb.getBoundingClientRect();
        const bounds = viewport.getBoundingClientRect();
        return name.left >= bounds.left - 1 && name.right <= bounds.right + 1;
      }, filename);

    await app.screenshot("filename-beside-save");
    expect(await filenameInView()).toBe(true);
  },
);
