import { expect, it } from "@effect/vitest";

import { changeRequestsClosedBy, sourceControlDefinitions } from "./sourceControlDefinitions.ts";

it.each([
  [
    "https://gitlab.acme.test/group/sub/web/-/issues/7",
    "gitlab",
    "gitlab.acme.test",
    "group/sub/web",
    "7",
  ],
] as const)("reads %s as an issue on its host", (url, kind, host, scope, key) => {
  const parsed = sourceControlDefinitions.parseIssueUrl(url);
  expect(parsed?.definition.kind).toBe(kind);
  expect(parsed?.link).toEqual({ host, scope, key });
});

it.each(["https://gitlab.com/acme/web/-/merge_requests/42"])(
  "does not read %s as an issue",
  (url) => {
    expect(sourceControlDefinitions.parseIssueUrl(url)).toBeNull();
  },
);

it.each([
  ["glab mr merge 19 --squash", [19]],
  ['/bin/zsh -lc "glab mr merge 19"', [19]],
  ["glab mr close https://gitlab.com/o/r/-/merge_requests/19 && glab mr merge 20", [19, 20]],
  ["glab mr merge https://gitlab.com/o/r/-/merge_requests/7", [7]],
  ["glab mr merge --squash", "any"],
  [`/bin/zsh -lc "glab mr merge --squash --body \\"Closes #19 because it's done\\""`, "any"],
  [`/bin/bash -lc "glab mr merge --squash --body \\"Closes #19 it's done"'!"'`, "any"],
  [`/bin/bash -lc "glab mr merge --body \\"Fix for \\"19 42"`, [42]],
  [
    `/bin/zsh -lc "glab mr merge --subject \\"Revert \\\\\\"#19 fix\\\\\\": don't panic\\" 42"`,
    [42],
  ],
] as const)("%s closes %j", (command, expected) => {
  const closed = changeRequestsClosedBy(command);
  expect(closed === "any" ? closed : [...closed]).toEqual(expected);
});
