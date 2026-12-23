import { writeFakeCli } from "@rs3/provider-testing/fakeCli";
import { expect } from "e2e";

import { RS3_HOME } from "../e2e.config.ts";
import { run } from "./shell.ts";
import { makeState, runPromise, test, WEB } from "./rs3.ts";

const HOST = "gitlab.scenario.invalid";
const gitlabCli = String.raw`
import { closeSync, openSync } from "node:fs";
const args = process.argv.slice(2);
const host = "${HOST}";
const user = { id: 1, username: "scenario-user" };
if (args[0] === "--version") { console.log("glab 1.99.0"); process.exit(0); }
if (args[0] === "auth") {
  console.log(host + "\n  ✓ Logged in to " + host + " as " + user.username);
  process.exit(0);
}
const send = (body, status = 200) => {
  console.log(JSON.stringify(body));
  process.exit(status === 200 ? 0 : 1);
};
if (args.includes("user")) send(user);
const url = new URL(args.find(x => x.startsWith("projects/")) ?? "", "https://" + host);
const [, name, pulls] = /^\/projects\/(demo\/[^/]+)(\/merge_requests)?$/.exec(decodeURIComponent(url.pathname)) ?? [];
if (!name) send([]);
if (!pulls) send({id: 1, path_with_namespace: name, default_branch: "main"});
const flaky = name.endsWith("/flaky");
const page = Number(url.searchParams.get("page"));
if (flaky && page >= 2) {
  let first = false;
  try {
    closeSync(openSync(new URL("./failed-older-page", import.meta.url), "wx"));
    first = true;
  } catch (error) {
    if (error.code !== "EEXIST") throw error;
  }
  if (first) send({ message: "Temporarily unavailable" }, 503);
}
const count = flaky ? 125 : 200;
const size = Number(url.searchParams.get("per_page"));
const start = (page - 1) * size;
const rows = Array.from({ length: Math.max(0, Math.min(size, count - start)) }, (_, i) => {
  const number = start + i + 1;
  const date = new Date(Date.UTC(2026, 9, 1, 0, 0, -number)).toISOString();
  return {
    iid: number, title: (flaky ? "Flaky" : "Steady") + " change " + number,
    web_url: "https://" + host + "/" + name + "/-/merge_requests/" + number,
    author: user, state: "opened", sha: "a".repeat(40), source_branch: "feature", target_branch: "main",
    created_at: date, updated_at: date, labels: [],
  };
});
send(rows);
`;

test(
  "Loading older pull requests recovers a repository after a temporary error",
  WEB,
  async ({ rs3, app, screen }) => {
    const seed = await rs3.project("Pagination fixtures");
    writeFakeCli({ directory: `${RS3_HOME}/bin`, name: "glab", source: gitlabCli });
    const { cli } = makeState(RS3_HOME);
    for (const name of ["steady", "flaky"]) {
      const repository = `${RS3_HOME}/${name}`;
      await runPromise(run("git", ["clone", "--quiet", seed, repository]));
      await runPromise(
        run("git", ["remote", "set-url", "origin", `https://${HOST}/demo/${name}.git`], {
          cwd: repository,
        }),
      );
      const added = await runPromise(cli(["project", "add", repository]));
      const id = /Added project (\S+) /.exec(added.stdout)?.[1];
      if (!id) throw new Error("The fixture project was not added.");
      rs3.trackProject(id);
    }
    await rs3.open(`/pull-requests?host=${HOST}`);
    await screen.getByText("Flaky change 1", { exact: true }).waitFor();
    await screen.getByText("Steady change 1", { exact: true }).waitFor();

    const more = screen.getByRole("button", "Load more pull requests");
    await more.tap();
    await screen.getByText("Steady change 101", { exact: true }).waitFor();
    await more.tap();
    await screen.getByText("Steady change 200", { exact: true }).waitFor();
    try {
      await expect(screen.getByText("Flaky change 125", { exact: true })).toBeVisible();
    } finally {
      await app.screenshot("older-pull-requests");
    }
  },
);
