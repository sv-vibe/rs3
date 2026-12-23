import { EnvironmentId, ProjectId, ThreadId } from "@t3tools/contracts";
import { expect, it } from "vite-plus/test";

import {
  matchComposerProjectItems,
  matchComposerThreadItems,
  type ComposerProjectCandidate,
  type ComposerThreadCandidate,
} from "./composerThreadItems.ts";
import { makeThreadOpenLedger } from "./state/threadSearch.ts";

const environmentId = EnvironmentId.make("env-composer");

it("references projects by their host folder, leaving out other machines, archives and scratch", () => {
  const project: ComposerProjectCandidate = {
    id: ProjectId.make("common"),
    environmentId,
    title: "Common library",
    workspaceRoot: "/work/Shared code",
  };
  const projects = [
    project,
    { ...project, id: ProjectId.make("remote"), environmentId: EnvironmentId.make("other") },
    { ...project, id: ProjectId.make("archived"), archivedAt: "2026-10-01T00:00:00.000Z" },
    { ...project, id: ProjectId.make("scratch"), isScratch: true as const },
  ];
  const expected = [
    {
      id: "project:env-composer:common",
      type: "path",
      path: "/work/Shared code",
      label: "Common library",
      description: "/work/Shared code",
    },
  ];
  expect(matchComposerProjectItems({ projects, environmentId, query: " COMMON " })).toEqual(
    expected,
  );
  expect(matchComposerProjectItems({ projects, environmentId, query: "shared" })).toEqual(expected);
  expect(matchComposerProjectItems({ projects, environmentId, query: "" })).toEqual([]);
  expect(matchComposerProjectItems({ projects, environmentId, query: "missing" })).toEqual([]);

  const crowded = [
    ...["web-a", "web-b", "web-c", "web-d", "web-e"].map((name) => ({
      ...project,
      id: ProjectId.make(name),
      title: name,
      workspaceRoot: `/work/${name}`,
    })),
    { ...project, id: ProjectId.make("web"), title: "Web", workspaceRoot: "/work/site" },
    { ...project, id: ProjectId.make("folder"), title: "Site", workspaceRoot: "/work/web" },
  ];
  expect(
    matchComposerProjectItems({ projects: crowded, environmentId, query: "web" }).map(
      (item) => item.label,
    ),
  ).toEqual(["Web", "Site", "web-a", "web-b", "web-c"]);
});

function shell(
  id: string,
  title: string,
  overrides: Partial<ComposerThreadCandidate> = {},
): ComposerThreadCandidate {
  return {
    environmentId,
    id: ThreadId.make(id),
    title,
    branch: null,
    createdAt: "2026-10-01T00:00:00.000Z",
    updatedAt: "2026-10-01T00:00:00.000Z",
    latestUserMessageAt: null,
    opens: null,
    archivedAt: null,
    lineage: { rootThreadId: ThreadId.make(id), parentThreadId: null, relationshipToParent: null },
    ...overrides,
  };
}

it("ranks thread mentions like the palette and leaves out subagent, remote-delegate, and departed threads", () => {
  const items = matchComposerThreadItems({
    threadOpens: makeThreadOpenLedger(),
    shells: [
      shell("newer-mid-word", "Remodel the settings page", {
        updatedAt: "2026-10-20T00:00:00.000Z",
      }),
      shell("word", "Fix model picker"),
      shell("subagent", "Model review", {
        lineage: {
          rootThreadId: ThreadId.make("word"),
          parentThreadId: ThreadId.make("word"),
          relationshipToParent: "subagent",
        },
      }),
      shell("remote-delegate", "Model task", {
        delegatedFrom: {
          environmentId: EnvironmentId.make("env-parent"),
          threadId: ThreadId.make("parent"),
          title: "Model task",
        },
      }),
      shell("departed", "Model handoff", {
        handoff: {
          handoffId: "h-1",
          state: "departed",
          environmentId: EnvironmentId.make("env-dest"),
          label: "Dest",
          threadId: ThreadId.make("dest"),
        },
      }),
      shell("other-environment", "Model docs", { environmentId: EnvironmentId.make("env-other") }),
    ],
    environmentId,
    excludeThreadId: null,
    query: "model",
    now: Date.parse("2026-10-23T00:00:00.000Z"),
  });
  expect(items.map((item) => item.thread.threadId)).toEqual(["word", "newer-mid-word"]);
});

it("also offers threads on linked machines, naming the machine, but no other machine's", () => {
  const vps = EnvironmentId.make("env-vps");
  const items = matchComposerThreadItems({
    threadOpens: makeThreadOpenLedger(),
    shells: [
      shell("here", "Deploy script"),
      shell("there", "Deploy script", { environmentId: vps }),
      shell("unlinked", "Deploy notes", { environmentId: EnvironmentId.make("env-unlinked") }),
    ],
    environmentId,
    excludeThreadId: null,
    query: "deploy",
    now: Date.parse("2026-10-23T00:00:00.000Z"),
  });
  expect(items.map(({ thread, label, description }) => ({ thread, label, description }))).toEqual([
    { thread: { environmentId, threadId: "here" }, label: "Deploy script", description: "Thread" },
  ]);

  const sameIdItems = matchComposerThreadItems({
    threadOpens: makeThreadOpenLedger(),
    shells: [
      shell("same", "Deploy script"),
      shell("same", "Deploy script", { environmentId: vps }),
    ],
    environmentId,
    excludeThreadId: ThreadId.make("same"),
    query: "deploy",
    now: Date.parse("2026-10-23T00:00:00.000Z"),
  });
  expect(sameIdItems).toEqual([]);
});
