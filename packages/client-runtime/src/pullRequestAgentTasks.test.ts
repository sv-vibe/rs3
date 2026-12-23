import { IsoDateTime, ProjectId, ThreadId } from "@t3tools/contracts";
import { describe, expect, it } from "vite-plus/test";

import {
  appendPullRequestAgentPrompt,
  pullRequestAgentPrompt,
  pullRequestAgentThread,
} from "./pullRequestAgentTasks.ts";
import { sourceControlClients } from "./sourceControlClients.ts";

const GITLAB = sourceControlClients.get("gitlab").changeRequest;

describe("PR agent tasks", () => {
  it("continues a single linked thread, but keeps an explicit new-thread choice separate", () => {
    const thread = {
      id: ThreadId.make("thread-one"),
      projectId: ProjectId.make("project-one"),
      title: "Existing work",
      archivedAt: null,
    };
    expect(pullRequestAgentThread([thread])).toBe(thread);
    expect(pullRequestAgentThread([thread], "new")).toBeUndefined();
    expect(pullRequestAgentThread([thread], "missing")).toBeUndefined();
    expect(pullRequestAgentThread([])).toBeUndefined();
    const archived = {
      ...thread,
      id: ThreadId.make("thread-two"),
      archivedAt: IsoDateTime.make("2026-10-09T10:00:00.000Z"),
    };
    expect(pullRequestAgentThread([thread, archived])).toBeUndefined();
    expect(pullRequestAgentThread([archived])).toBeUndefined();
    const settled = { ...thread, settled: true };
    expect(pullRequestAgentThread([settled])).toBeUndefined();
    expect(pullRequestAgentThread([settled], settled.id)).toBe(settled);
    expect(pullRequestAgentThread([thread, { ...settled, id: archived.id }])).toBeUndefined();
    expect(pullRequestAgentThread([thread, archived], archived.id)).toBe(archived);
  });
  it("replaces the helper's own text when switching tasks, keeping user edits", () => {
    const first = appendPullRequestAgentPrompt("My question", "explain", GITLAB);
    const next = appendPullRequestAgentPrompt(
      first,
      "feedback",
      GITLAB,
      pullRequestAgentPrompt("explain", GITLAB),
    );
    expect(next).toBe(`My question\n\n${pullRequestAgentPrompt("feedback", GITLAB)}`);
    expect(
      appendPullRequestAgentPrompt(next, "ask", GITLAB, pullRequestAgentPrompt("feedback", GITLAB)),
    ).toBe("My question");
    const edited = `${first} with my own edit`;
    expect(
      appendPullRequestAgentPrompt(
        edited,
        "ask",
        GITLAB,
        pullRequestAgentPrompt("explain", GITLAB),
      ),
    ).toBe(edited);
  });
  it("names the change request with its host's term", () => {
    expect(
      pullRequestAgentPrompt("conflicts", sourceControlClients.get("gitlab").changeRequest),
    ).toContain(
      "Resolve this merge request's conflicts with its base branch. First confirm this thread is on the MR's branch; if it isn't, prepare the MR in its own worktree.",
    );
  });
});
