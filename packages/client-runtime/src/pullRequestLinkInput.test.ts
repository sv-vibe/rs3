import { describe, expect, it } from "vite-plus/test";

import { sourceControlClients } from "./sourceControlClients.ts";

import { parsePullRequestReference, resolveLinkPullRequestInput } from "./pullRequestLinkInput.ts";

const changeRequestWebUrl = (kind: string, host: string, repository: string, number: number) =>
  sourceControlClients.get(kind).changeRequestUrl({ host, repository, number });

const project = {
  host: "gitlab.com",
  repository: "acme/web",
  terminology: sourceControlClients.get("gitlab").changeRequest,
  webUrl: (number: number) => changeRequestWebUrl("gitlab", "gitlab.com", "acme/web", number),
};

describe("resolveLinkPullRequestInput", () => {
  it.each([
    ["https://gitlab.acme.test/acme/web/-/merge_requests/42", "gitlab.acme.test"],
    ["https://git.acme.test/acme/web/-/merge_requests/42", "git.acme.test"],
  ])("links supported host URL %s without a thread project", (url, host) => {
    expect(
      resolveLinkPullRequestInput({
        reference: ` ${url} `,
        project: null,
        hasProject: (candidate) => candidate.host === host,
      }),
    ).toEqual({ link: { host, repository: "acme/web", number: 42, url } });
  });

  it("resolves a bare number against the thread's own repository", () => {
    expect(
      resolveLinkPullRequestInput({ reference: "#42", project, hasProject: () => true }),
    ).toEqual({
      link: {
        host: "gitlab.com",
        repository: "acme/web",
        number: 42,
        url: "https://gitlab.com/acme/web/-/merge_requests/42",
      },
    });
  });

  it("links a URL from another repository on a host with a project", () => {
    expect(
      resolveLinkPullRequestInput({
        reference: "https://gitlab.com/acme/api/-/merge_requests/7",
        project,
        hasProject: (reference) => reference.host === "gitlab.com",
      }),
    ).toEqual({
      link: {
        host: "gitlab.com",
        repository: "acme/api",
        number: 7,
        url: "https://gitlab.com/acme/api/-/merge_requests/7",
      },
    });
  });

  it("refuses a URL on a host nothing is checked out from", () => {
    const result = resolveLinkPullRequestInput({
      reference: "https://gitlab.other.test/acme/api/-/merge_requests/7",
      project,
      hasProject: () => false,
    });
    expect(result).toMatchObject({ error: expect.stringContaining("gitlab.other.test") });
  });
});

describe("parsePullRequestReference", () => {
  it("accepts glab mr checkout commands with raw numbers", () => {
    expect(parsePullRequestReference("glab mr checkout 42")).toBe("42");
  });

  it("rejects non-pull-request input", () => {
    expect(parsePullRequestReference("feature/my-branch")).toBeNull();
  });

  it.each([
    "#0",
    "glab mr checkout 0",
    "9007199254740992",
    "https://gitlab.com/acme/web/-/merge_requests/0",
  ])("rejects %s, which names no pull request", (input) => {
    expect(parsePullRequestReference(input)).toBeNull();
  });

  it("accepts the largest safe pull request number", () => {
    expect(parsePullRequestReference("9007199254740991")).toBe("9007199254740991");
  });
});
