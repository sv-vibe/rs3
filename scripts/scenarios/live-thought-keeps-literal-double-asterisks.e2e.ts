import { expect } from "e2e";
import { test, WEB } from "./t3.ts";
test(
  "A live thought keeps the double asterisks of globs and exponents, and code in angle brackets",
  WEB,
  async ({ t3, app, screen }) => {
    const project = await t3.project("demo");
    await t3.open(
      await t3.thread({
        project,
        title: "Question",
        messages: ["Compare the globs."],
        model: "question",
      }),
    );
    await screen.getByText("Which glob should I use?").waitFor();
    await app.screenshot("live-thought");
    await expect(
      screen.getByText(
        "Compare **/*.ts, **/foo/**, and dist/**, then verify bold/path, <Button>, Promise<void> and (a+b)**2 = 4.",
        { exact: true },
      ),
    ).toBeVisible();
  },
);
