import { writeFakeCli } from "@rs3/provider-testing/fakeCli";
import { expect } from "e2e";

import { RS3_HOME } from "../e2e.config.ts";
import { run } from "./shell.ts";
import { makeState, runPromise, test, WEB } from "./rs3.ts";

const HOST = "gitlab.scenario.invalid";
const REPOSITORY = "demo/release";
const gitlabCli = String.raw`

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
const count = 2, start = 0, size = 2;
const rows = Array.from({ length: Math.max(0, Math.min(size, count - start)) }, (_, i) => {
  const number = start + i + 1;
  const date = new Date(Date.UTC(2026, 9, 1, 0, 0, -number)).toISOString();
  return {
    iid: number, title: number === 1 ? "Document the release" : "Fix the parser",
    web_url: "https://" + host + "/" + name + "/-/merge_requests/" + number,
    author: user, state: "opened", sha: "a".repeat(40), source_branch: "feature", target_branch: "main",
    created_at: date, updated_at: date, labels: [],
  };
});
send(rows);
`;

test(
  "Pasted -status:pending keeps matching pull requests on hosts with local search",
  WEB,
  async ({ rs3, app, screen }) => {
    const seed = await rs3.project("Search fixture");
    const repository = `${seed}/../release`;
    writeFakeCli({ directory: `${RS3_HOME}/bin`, name: "glab", source: gitlabCli });
    await runPromise(run("git", ["clone", "--quiet", seed, repository]));
    await runPromise(
      run("git", ["remote", "set-url", "origin", `https://${HOST}/${REPOSITORY}.git`], {
        cwd: repository,
      }),
    );
    const added = await runPromise(makeState(RS3_HOME).cli(["project", "add", repository]));
    const id = /Added project (\S+) /.exec(added.stdout)?.[1];
    if (!id) throw new Error("The fixture project was not added.");
    rs3.trackProject(id);

    await rs3.open(`/pull-requests?host=${HOST}`);
    const pull = screen.getByText("Document the release", { exact: true });
    const other = screen.getByText("Fix the parser", { exact: true });
    await pull.waitFor();
    await other.waitFor();
    const search = screen.getByRole("searchbox", "Search pull requests");
    await search.fill("Document -status:pending");
    await search.press("Enter");
    await expect(other).toBeHidden();
    try {
      await expect(pull).toBeVisible();
    } finally {
      await app.screenshot("pull-requests-after-pasting-status");
    }
  },
);
