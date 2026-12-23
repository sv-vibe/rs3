import { SourceControlProviderKind } from "@t3tools/contracts";
import { describe, expect, it } from "vite-plus/test";

import { sourceControlClients } from "./sourceControlClients.ts";

const parse = (url: string) => {
  const parsed = sourceControlClients.parseChangeRequestUrl(url);
  if (parsed === null) return null;
  const { repositoryUrl: _repositoryUrl, ...link } = parsed.link;
  return link;
};
const kindOf = (url: string) => sourceControlClients.parseChangeRequestUrl(url)?.definition.kind;

describe("sourceControlClients.parseChangeRequestUrl", () => {
  it("reads a GitLab merge request on any host, nested groups and all", () => {
    expect(parse("https://gitlab.com/t3tools/platform/t3code/-/merge_requests/42")).toEqual({
      host: "gitlab.com",
      repository: "t3tools/platform/t3code",
      number: 42,
    });
    expect(parse("https://code.acme.test/team/project/-/merge_requests/9")).toEqual({
      host: "code.acme.test",
      repository: "team/project",
      number: 9,
    });
    const nested = "https://forge.example/acme/team/pull/123/-/merge_requests/7";
    expect(parse(nested)).toEqual({
      host: "forge.example",
      repository: "acme/team/pull/123",
      number: 7,
    });
    expect(kindOf(nested)).toBe("gitlab");
    expect(
      sourceControlClients.changeRequestUrlFromReferenceAutolink(
        "https://gitlab.com/team/apps/web/-/merge_requests/42",
      ),
    ).toBe("https://gitlab.com/team/apps/web/-/merge_requests/42");
  });

  it("survives trailing segments, a trailing slash and a query string", () => {
    expect(parse("https://gitlab.com/t3tools/t3code/-/merge_requests/123/files?w=1")).toEqual({
      host: "gitlab.com",
      repository: "t3tools/t3code",
      number: 123,
    });
    expect(parse("https://gitlab.com/t3tools/t3code/-/merge_requests/123/")).toEqual({
      host: "gitlab.com",
      repository: "t3tools/t3code",
      number: 123,
    });
  });

  it("claims nothing it cannot be sure of", () => {
    for (const link of [
      "https://gitlab.com/t3tools/t3code/-/issues/123",
      "https://gitlab.com/t3tools/t3code/commit/0a1b2c3",
      "https://gitlab.com/t3tools/t3code",
      "https://gitlab.com/t3tools/t3code/-/merge_requests/abc",
      "https://gitlab.com/t3tools/t3code/-/issues/12",
      "https://blog.example.test/2026/updates/archive/pull/3",
      "https://scm.example.test/tfs/Collection/Project/_git/Repo",
      "not a url",
    ]) {
      expect(parse(link), link).toBeNull();
    }
  });
});

describe("sourceControlClients.parseCommitUrl", () => {
  it("leaves a GitLab group page to no host, not even an any-host route", () => {
    expect(
      sourceControlClients.parseCommitUrl(
        "https://gitlab.com/groups/gitlab-org/-/commit/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
      ),
    ).toBeNull();
  });
});

describe("sourceControlClients.isSameChangeRequest", () => {
  const linked = "https://gitlab.com/pingdotgg/t3code/-/merge_requests/42";

  it("matches the same pull request whatever its case or trailing path", () => {
    expect(
      sourceControlClients.isSameChangeRequest(
        linked,
        "https://gitlab.com/PingDotGG/T3Code/-/merge_requests/42/files",
      ),
    ).toBe(true);
  });
});

describe("sourceControlClients.recognizeRemote", () => {
  it("reads a remote no host claims as an unknown host, and a local path as no host", () => {
    expect(
      sourceControlClients.recognizeRemote("https://self-hosted.example.test:8443/group/repo.git"),
    ).toEqual({
      kind: "unknown",
      name: "self-hosted.example.test:8443",
      baseUrl: "https://self-hosted.example.test:8443",
    });
    expect(sourceControlClients.recognizeRemote("git@gitlab-work:owner/repo.git")).toEqual({
      kind: "unknown",
      name: "gitlab-work",
      baseUrl: "https://gitlab-work",
    });
    for (const local of ["/srv/git/repo.git", "C:/repos/project", "file:///srv/git/repo.git", ""]) {
      expect(sourceControlClients.recognizeRemote(local), local).toBeNull();
    }
  });
});

describe("sourceControlClients repository keys", () => {
  // Persisted as `repositoryIdentity.canonicalKey` and in thread pull request keys.
  it.each([
    ["git@gitlab.com:T3Tools/T3Code.git", "gitlab.com/t3tools/t3code"],
    ["ssh://git@gitlab.company.com:2222/team/project.git", "gitlab.company.com/team/project"],
  ])("keys %s as %s", (remote, key) => {
    expect(sourceControlClients.repositoryKeyFromRemote(remote)).toBe(key);
  });
});

describe("sourceControlClients project hosts", () => {
  it.each([
    ["https://gitlab.com/acme/web.git", "https://gitlab.com/me/web.git", true],
    ["https://gitlab.com/acme/web.git", "https://gitlab.other.test/me/web.git", false],
  ] as const)(
    "reads a fork's issues beside upstream %s's only when origin %s is on its server",
    (remoteUrl, originUrl, both) => {
      const identity = {
        canonicalKey: "gitlab.com/acme/web",
        locator: { source: "git-remote" as const, remoteName: "upstream", remoteUrl },
        provider: SourceControlProviderKind.make("gitlab"),
        displayName: "acme/web",
        origin: { canonicalKey: `${new URL(originUrl).hostname}/me/web`, remoteUrl: originUrl },
      };
      expect(sourceControlClients.issueBindings(identity).map((binding) => binding.scope)).toEqual(
        both ? ["acme/web", "me/web"] : ["acme/web"],
      );
    },
  );
});
