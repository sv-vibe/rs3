import * as Schema from "effect/Schema";
import {
  ThreadIssueLink,
  ThreadPullRequestLink,
  EnvironmentId,
  ProjectId,
  SourceControlProviderKind,
} from "@t3tools/contracts";
import { describe, expect, it } from "vite-plus/test";

import { sourceControlClients } from "./sourceControlClients.ts";
import { resolveIssueLinkTarget } from "./issueLinks.ts";

const decodeIssueLink = Schema.decodeUnknownSync(ThreadIssueLink);
const decodeRequestLink = Schema.decodeUnknownSync(ThreadPullRequestLink);

const project = (id: string, repository: string, origin?: string) =>
  ({
    id: ProjectId.make(id),
    environmentId: EnvironmentId.make("env"),
    repositoryIdentity: {
      canonicalKey: `gitlab.com/${repository}`,
      provider: SourceControlProviderKind.make("gitlab"),
      displayName: repository,
      owner: repository.split("/")[0],
      name: repository.split("/")[1],
      ...(origin ? { origin: { canonicalKey: `gitlab.com/${origin}`, displayName: origin } } : {}),
    },
  }) as never;

describe("resolveIssueLinkTarget", () => {
  const projects = [project("p1", "acme/api"), project("p2", "acme/web")];

  it.each([
    {
      name: "reads an issue through the project bound to its repository",
      url: "https://gitlab.com/acme/web/-/issues/7",
      expected: { projectId: "p2", scope: "acme/web", key: "7" },
    },
    {
      name: "lends a project on the same host to a repository no project is bound to",
      url: "https://gitlab.com/other/repo/-/issues/9",
      expected: { projectId: "p1", scope: "other/repo", key: "9" },
    },
  ])("$name", ({ url, expected }) => {
    const target = resolveIssueLinkTarget({ url, projects });
    expect(target?.ref).toMatchObject({ tracker: "gitlab", host: "gitlab.com", ...expected });
  });

  it("keeps older thread links readable without assigning them to GitLab", () => {
    const linked = { source: "agent", linkedAt: "2026-07-01T00:00:00.000Z" };
    const issue = decodeIssueLink({
      ...linked,
      projectId: "p1",
      tracker: "linear",
      host: "linear.app",
      scope: "WEB",
      key: "WEB-17",
      displayKey: "WEB-17",
      title: "Existing issue",
      url: "https://linear.app/acme/issue/WEB-17",
    });
    const request = decodeRequestLink({
      ...linked,
      host: "github.com",
      repository: "acme/web",
      number: 7,
      url: "https://github.com/acme/web/pull/7",
      snapshot: null,
      stack: null,
    });
    expect(resolveIssueLinkTarget({ url: issue.url, projects })).toBeNull();
    expect(sourceControlClients.parseChangeRequestUrl(request.url)).toBeNull();
    expect(sourceControlClients.recognizeRemote("git@github.com:acme/web.git")?.kind).toBe(
      "unknown",
    );
  });

  it.each([
    "https://gitlab.com.evil.example/acme/web/-/issues/7",
    "https://gitlab.com/acme/web/-/merge_requests/7",
    "https://github.com/acme/web/issues/7",
    "https://linear.app/acme/issue/WEB-17",
  ])("leaves %s an ordinary link", (url) => {
    expect(resolveIssueLinkTarget({ url, projects })).toBeNull();
  });
});
