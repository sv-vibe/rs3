import {
  ProviderDriverKind,
  ProviderInstanceId,
  type RepositoryIdentity,
  type ThreadPullRequestLink,
} from "@t3tools/contracts";
import { describe, expect, it } from "vite-plus/test";

import {
  findPromptLinkProjects,
  findPromptLinkPullRequestThread,
  parseNewThreadLink,
  resolvePromptLinkModelSelection,
} from "./promptLinks.ts";

const gitlab = (path: string) => ({
  host: "gitlab.com",
  path,
  url: `https://gitlab.com/${path}`,
});

describe("parseNewThreadLink", () => {
  const parse = (params: Record<string, string>) =>
    parseNewThreadLink(new URLSearchParams(params).toString());

  it("reads a repository by GitLab short form or by any known host's URL", () => {
    expect(
      parseNewThreadLink(
        "?prompt=Rate+me&repo=https://gitlab.com/pingdotgg/t3code.git&provider=OpenCode&model=gpt-5",
      ),
    ).toEqual({
      ok: true,
      value: {
        kind: "new",
        prompt: { text: "Rate me", hiddenCharacters: 0 },
        repository: gitlab("pingdotgg/t3code"),
        provider: "opencode",
        model: "gpt-5",
      },
    });
    for (const [repo, repository] of [
      ["octocat/Hello-World", gitlab("octocat/Hello-World")],
      ["http://gitlab.com/octocat/Hello-World", gitlab("octocat/Hello-World")],
      ["https://gitlab.com/octocat/Hello-World?tab=readme-ov-file", gitlab("octocat/Hello-World")],
      ["https://gitlab.com/octocat/Hello-World/#readme", gitlab("octocat/Hello-World")],
      ["https://gitlab.com/octocat/Hello-World/-/tree/main", gitlab("octocat/Hello-World")],
      [
        "https://gitlab.com/octocat/Hello-World/-/merge_requests/3/files",
        gitlab("octocat/Hello-World"),
      ],
      [
        "https://gitlab.com/octocat/Hello-World/-/commit/0123456789abcdef0123456789abcdef01234567",
        gitlab("octocat/Hello-World"),
      ],
      [
        "https://gitlab.com/group/sub/project/-/merge_requests/4",
        {
          host: "gitlab.com",
          path: "group/sub/project",
          url: "https://gitlab.com/group/sub/project",
        },
      ],
      [
        "https://gitlab.com/group/sub/project",
        {
          host: "gitlab.com",
          path: "group/sub/project",
          url: "https://gitlab.com/group/sub/project",
        },
      ],
    ] as const) {
      const link = parse({ prompt: "x", repo });
      expect(link.ok && link.value.kind === "new" && link.value.repository).toEqual(repository);
    }
  });

  it("reads a pull request by GitLab short form or by any known host's URL", () => {
    const t3code = { repository: gitlab("pingdotgg/t3code"), number: 42 };
    for (const [pr, pullRequest] of [
      ["pingdotgg/t3code/42", t3code],
      ["pingdotgg/t3code#42", t3code],
      ["https://gitlab.com/pingdotgg/t3code/-/merge_requests/42/files", t3code],
    ] as const) {
      const expected = {
        ...pullRequest,
        url: `${pullRequest.repository.url}/-/merge_requests/${pullRequest.number}`,
      };
      expect(parse({ pr })).toEqual({
        ok: true,
        value: { kind: "pull-request", pullRequest: expected, prompt: null },
      });
    }
  });

  it("refuses repositories and pull requests it cannot read", () => {
    for (const repo of ["../etc", "https://example.test/a/b", "file:///etc/passwd", "a"]) {
      expect(parse({ prompt: "x", repo }).ok).toBe(false);
    }
    // Pages that are not a repository, and GitLab Data Center routes no definition reads.
    for (const repo of [
      "https://gitlab.com/a/b/-/issues/9",
      "https://gitlab.com/group/project/-/issues/9",
      "https://gitlab.com/groups/gitlab-org",
    ]) {
      expect(parse({ prompt: "x", repo }).ok, repo).toBe(false);
    }
    for (const pr of [
      "a/b",
      "https://example.test/a/b/pulls/1",
      "https://gitlab.com/a/b/-/merge_requests/0",
    ]) {
      expect(parse({ pr }).ok).toBe(false);
    }
  });
});

const identity = (canonicalKey: string, origin?: string): RepositoryIdentity => ({
  canonicalKey,
  locator: { source: "git-remote", remoteName: "origin", remoteUrl: `https://${canonicalKey}` },
  ...(origin ? { origin: { canonicalKey: origin } } : {}),
});

describe("findPromptLinkProjects", () => {
  it("keeps exact matches in order, never a fork of the repository or an archived project", () => {
    const projects = [
      {
        id: "fork",
        repositoryIdentity: identity("gitlab.com/pingdotgg/t3code", "gitlab.com/me/t3code"),
      },
      { id: "none", repositoryIdentity: null },
      {
        id: "archived",
        archivedAt: "2026-12-01T00:00:00.000Z",
        repositoryIdentity: identity("gitlab.com/pingdotgg/t3code"),
      },
      { id: "recent", repositoryIdentity: identity("gitlab.com/PingDotGG/T3Code") },
      { id: "older", repositoryIdentity: identity("gitlab.com/pingdotgg/t3code") },
    ];
    const ids = (path: string) =>
      findPromptLinkProjects(projects, gitlab(path)).map((project) => project.id);
    expect(ids("pingdotgg/t3code")).toEqual(["recent", "older"]);
    expect(ids("me/t3code")).toEqual(["fork"]);
    expect(ids("gitlab/x")).toEqual([]);

    expect(
      findPromptLinkProjects(
        [
          {
            id: "archived-only",
            archivedAt: "2026-12-01T00:00:00.000Z",
            repositoryIdentity: identity("gitlab.com/pingdotgg/t3code"),
          },
        ],
        gitlab("pingdotgg/t3code"),
      ),
    ).toEqual([]);
  });

  it("matches a GitLab checkout cloned over its SSH host", () => {
    const projects = [
      { id: "ssh", repositoryIdentity: identity("altssh.gitlab.com/acme/web") },
      { id: "gitlab", repositoryIdentity: identity("other.test/acme/web") },
    ];
    const repository = {
      host: "gitlab.com",
      path: "Acme/Web",
      url: "https://gitlab.com/Acme/Web",
    };
    expect(findPromptLinkProjects(projects, repository).map((project) => project.id)).toEqual([
      "ssh",
    ]);
  });
});

describe("findPromptLinkPullRequestThread", () => {
  it("takes the newest linked thread, never a side chat that inherited the link", () => {
    const link: ThreadPullRequestLink = {
      host: "gitlab.com",
      repository: "acme/web",
      number: 7,
      url: "https://gitlab.com/acme/web/-/merge_requests/7",
      source: "manual",
      linkedAt: "2026-01-01T00:00:00.000Z",
      snapshot: null,
      stack: null,
    };
    const thread = (id: string, updatedAt: string, sideChat?: boolean) => ({
      id,
      updatedAt,
      pullRequests: [link],
      ...(sideChat === undefined ? {} : { lineage: { sideChat } }),
    });
    const found = findPromptLinkPullRequestThread(
      [
        thread("old", "2026-01-01T00:00:00.000Z"),
        thread("parent", "2026-01-02T00:00:00.000Z", false),
        thread("side-chat", "2026-01-03T00:00:00.000Z", true),
      ],
      {
        repository: gitlab("acme/web"),
        number: 7,
        url: "https://gitlab.com/acme/web/-/merge_requests/7",
      },
    );
    expect(found?.id).toBe("parent");
  });

  it("matches a pull request on a non-default port only to links on that port", () => {
    const thread = (id: string, updatedAt: string, origin: string) => ({
      id,
      updatedAt,
      pullRequests: [
        {
          host: "gitlab.example.com",
          repository: "owner/repo",
          number: 1,
          url: `${origin}/owner/repo/-/merge_requests/1`,
          source: "manual",
          linkedAt: "2026-01-01T00:00:00.000Z",
          snapshot: null,
          stack: null,
        } satisfies ThreadPullRequestLink,
      ],
    });
    const parsed = parseNewThreadLink(
      new URLSearchParams({
        pr: "https://gitlab.example.com:3000/owner/repo/-/merge_requests/1",
      }).toString(),
    );
    if (!parsed.ok || parsed.value.kind !== "pull-request") throw new Error("unparsed link");
    const found = findPromptLinkPullRequestThread(
      [
        thread("port-3000", "2026-01-01T00:00:00.000Z", "https://gitlab.example.com:3000"),
        thread("port-3001", "2026-01-02T00:00:00.000Z", "https://gitlab.example.com:3001"),
        thread("default-port", "2026-01-03T00:00:00.000Z", "https://gitlab.example.com"),
      ],
      parsed.value.pullRequest,
    );
    expect(found?.id).toBe("port-3000");
  });
});

describe("resolvePromptLinkModelSelection", () => {
  const provider = (
    instanceId: string,
    driver: string,
    status: "ready" | "warning" | "error" | "disabled" = "ready",
    models: ReadonlyArray<{
      readonly slug: string;
      readonly name: string;
      readonly aliases?: ReadonlyArray<string>;
      readonly isDefault?: boolean;
    }> = [
      { slug: "small", name: "Small" },
      { slug: "big", name: "Big", aliases: ["opus"], isDefault: true },
    ],
  ) => ({
    instanceId: ProviderInstanceId.make(instanceId),
    driver: ProviderDriverKind.make(driver),
    enabled: true,
    status,
    models,
  });

  it("maps the requested provider and model onto a usable instance", () => {
    const providers = [provider("broken", "opencode", "error"), provider("work", "opencode")];
    expect(
      resolvePromptLinkModelSelection(providers, { provider: "opencode", model: "small" }),
    ).toEqual({
      selection: { instanceId: "work", model: "small" },
      exact: true,
    });
    expect(
      resolvePromptLinkModelSelection(providers, { provider: "opencode", model: "opus" }),
    ).toEqual({
      selection: { instanceId: "work", model: "big" },
      exact: true,
    });
  });

  it("uses the instance default for an unknown model, and nothing for a missing provider", () => {
    const providers = [provider("opencode", "opencode")];
    expect(
      resolvePromptLinkModelSelection(providers, { provider: "opencode", model: "nope" }),
    ).toEqual({
      selection: { instanceId: "opencode", model: "big" },
      exact: false,
    });
    expect(
      resolvePromptLinkModelSelection(providers, { provider: "cursor", model: null }),
    ).toBeNull();
  });
});
