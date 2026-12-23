import { expect, it } from "vite-plus/test";
import {
  parsePullRequestAnchor,
  pullRequestAnchorMatchesUrl,
  pullRequestDiffPathMatches,
  pullRequestLinkCommit,
  resolvePullRequestAnchorRange,
} from "./pullRequestAnchor.ts";

const gitlab = "https://gitlab.com/group/repo/-/merge_requests/7";

it("matches a linked note by its id", () => {
  expect(pullRequestAnchorMatchesUrl("note_123", `${gitlab}#NOTE_123`)).toBe(true);
});

it.each([["src/hello world.ts", "f3f78c2026bd34f4ad36bf36e9c557dd9df528fb"]])(
  "matches GitLab path digests for %s",
  (path, gitLab) => {
    for (const digest of [gitLab, gitLab.slice(0, 9)]) {
      expect(pullRequestDiffPathMatches(digest, path)).toBe(true);
      expect(pullRequestDiffPathMatches(digest, "other.ts")).toBe(false);
    }
  },
);

it("keeps the commit scope of a PR diff permalink", () => {
  const sha = "a".repeat(40);
  const upperSha = sha.toUpperCase();
  expect(pullRequestLinkCommit(`${gitlab}/diffs?commit_id=${sha}#${"b".repeat(40)}`)).toBe(sha);
  expect(pullRequestLinkCommit(`${gitlab}/diffs?commit_id=${upperSha}#${"b".repeat(40)}`)).toBe(
    sha,
  );
  expect(pullRequestLinkCommit(`${gitlab}/diffs?commit_id=main`)).toBeNull();
  expect(pullRequestLinkCommit(`${gitlab}?commit_id=${sha}`)).toBeNull();
});

it("reads GitLab file and line anchors, letting a removed old line win", () => {
  const digest = "c".repeat(40);
  const diff = (range: object | null, at = digest) => ({ kind: "diff", digest: at, range });
  const line = (start: number, side: "left" | "right") => ({
    start,
    side,
    end: start,
    endSide: side,
  });
  expect(parsePullRequestAnchor(`${gitlab}/diffs#${digest}`)).toEqual(diff(null));
  expect(parsePullRequestAnchor(`${gitlab}/diffs#diff-content-${digest}`)).toEqual(diff(null));
  expect(parsePullRequestAnchor(`${gitlab}/diffs?file=${digest}`)).toEqual(diff(null));
  expect(parsePullRequestAnchor(`${gitlab}/diffs?file=${digest}#NOTE_5`)).toEqual({
    kind: "timeline",
    anchor: "note_5",
  });
  const code = parsePullRequestAnchor(`${gitlab}/diffs#${digest}_248_253`);
  expect(code).toEqual(diff({ ...line(253, "right"), oldLine: 248 }));
  const range = code?.kind === "diff" ? code.range : null;
  expect(resolvePullRequestAnchorRange(range!, () => false)).toBe(range);
  expect(resolvePullRequestAnchorRange(range!, (old) => old === 248)).toEqual(line(248, "left"));
  expect(parsePullRequestAnchor(`${gitlab}/diffs#${digest}_12_0`)).toEqual(diff(line(12, "left")));
  expect(parsePullRequestAnchor(`${gitlab}/diffs#line_${digest.slice(0, 9)}_A12`)).toEqual(
    diff(line(12, "right"), digest.slice(0, 9)),
  );
  expect(parsePullRequestAnchor(`${gitlab}/diffs#line_${digest.slice(0, 9)}_12`)).toEqual(
    diff(line(12, "left"), digest.slice(0, 9)),
  );
  expect(parsePullRequestAnchor(`${gitlab}#${digest}_248_253`)).toEqual(code);
  expect(parsePullRequestAnchor(`${gitlab}#${digest}`)).toEqual(diff(null));
  expect(parsePullRequestAnchor(`${gitlab}?file=${digest}`)).toBeNull();
});

it.each([
  [`${gitlab}/diffs`, "code"],
  [`${gitlab}/commits`, "commits"],
  [`${gitlab}/pipelines`, "checks"],
] as const)("keeps unknown and missing hashes in the tab %s names", (path, kind) => {
  for (const hash of [
    "",
    "#unknown",
    `#line_abcdef123_A0`,
    `#line_abcdef123_A9999999999999999999`,
    "#%ZZ",
  ]) {
    expect(parsePullRequestAnchor(`${path}${hash}`)).toEqual({ kind });
  }
  expect(parsePullRequestAnchor(`${path}#note_123`)).toEqual({
    kind: "timeline",
    anchor: "note_123",
  });
});
