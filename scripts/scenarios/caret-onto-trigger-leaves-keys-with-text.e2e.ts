/// <reference lib="dom" />
import { expect } from "e2e";
import { test, WEB } from "./rs3.ts";

test(
  "Moving the caret onto /mod leaves editing keys with the text",
  WEB,
  async ({ rs3, app, screen, browser }) => {
    const project = await rs3.project("demo");
    const thread = await rs3.thread({ project, title: "Caret control", messages: ["Hello"] });
    await rs3.open(thread);
    const composer = screen.getByRole("textbox");
    // Chrome reports caret moves asynchronously and merges quick ones, so the editor can miss a
    // move that is undone, or followed by an edit, within a frame.
    const caretReported = () =>
      browser.evaluate(async () => {
        for (let frame = 0; frame < 2; frame += 1) {
          await new Promise((resolve) => requestAnimationFrame(resolve));
        }
        return null;
      });

    await composer.pressSequentially("/mod ab");
    await composer.press("ArrowLeft");
    await composer.press("ArrowLeft");
    await composer.press("ArrowLeft");
    await caretReported();
    await app.screenshot("caret-on-command");
    await composer.press("ArrowDown");
    await composer.pressSequentially("!");
    await expect(composer).toHaveText("/mod ab!");

    await composer.press("ControlOrMeta+a");
    await composer.press("Backspace");
    await composer.pressSequentially("/mod ab");
    await composer.press("ArrowLeft");
    await composer.press("ArrowLeft");
    await composer.press("ArrowLeft");
    await caretReported();
    await expect(screen.getByRole("listbox")).toBeHidden();
    await composer.press("Shift+Enter");
    await composer.pressSequentially("next");
    await app.screenshot("shift-enter-with-closed-list");
    await expect(composer).toHaveText("/mod next ab");
    await expect(browser.locator('[role="textbox"] > p')).toHaveCount(2);

    // A typed trigger opens its list, but Shift+Enter still adds a line.
    await composer.press("ControlOrMeta+a");
    await composer.press("Backspace");
    await composer.pressSequentially("hi @READ");
    await expect(screen.getByRole("option").first()).toBeVisible();
    await composer.press("Shift+Enter");
    await composer.pressSequentially("next");
    await app.screenshot("shift-enter-with-open-list");
    await expect(composer).toHaveText("hi @READ next");
    await expect(browser.locator('[role="textbox"] > p')).toHaveCount(2);

    for (const key of ["Enter", "Tab"]) {
      await composer.press("ControlOrMeta+a");
      await composer.press("Backspace");
      await composer.pressSequentially("hi @READ");
      await expect(screen.getByRole("option").first()).toBeVisible();
      await composer.press(key);
      await expect(screen.getByRole("listbox")).toBeHidden();
      await expect(composer).not.toContainText("@READ");
    }

    await composer.press("ControlOrMeta+a");
    await composer.press("Backspace");
    await composer.pressSequentially("hi /m");
    await expect(screen.getByRole("option").first()).toBeVisible();
    await composer.press("Escape");
    await composer.pressSequentially("o");
    await expect(screen.getByRole("listbox")).toBeHidden();
    await composer.press("ArrowLeft");
    await caretReported();
    await composer.press("ArrowRight");
    await caretReported();
    await composer.pressSequentially("d");
    await expect(screen.getByRole("listbox")).toBeHidden();
    await composer.press("Home");
    await caretReported();
    await composer.press("End");
    await caretReported();
    await expect(screen.getByRole("listbox")).toBeHidden();
    await composer.pressSequentially("e");
    await app.screenshot("escape-leave-return-edit");
    await expect(screen.getByRole("option").first()).toBeVisible();
  },
);
