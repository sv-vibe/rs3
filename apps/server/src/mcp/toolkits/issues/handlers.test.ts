import {
  CommandId,
  EnvironmentId,
  EventId,
  IssueTrackerKind,
  MessageId,
  ProjectId,
  ProviderInstanceId,
  RunId,
  SourceControlProviderKind,
  ThreadId,
  type IssueDetail,
  type OrchestrationProjectShell,
  type OrchestrationV2DomainEvent,
  type ThreadIssueLink,
} from "@t3tools/contracts";
import { describe, expect, it } from "@effect/vitest";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Ref from "effect/Ref";
import * as Stream from "effect/Stream";
import type { Tool } from "effect/ai";

import * as McpToolkitSupport from "../../../../testkit/McpToolkitSupport.ts";
import * as IssueService from "../../../issue/IssueService.ts";
import * as IssueTrackerRegistry from "../../../issue/IssueTrackerRegistry.ts";
import * as EventSink from "../../../orchestration-v2/EventSink.ts";
import * as Orchestrator from "../../../orchestration-v2/Orchestrator.ts";
import * as ProjectStore from "../../../orchestration-v2/ProjectStore.ts";
import * as ThreadIssueService from "../../../orchestration-v2/ThreadIssueService.ts";
import * as ProjectService from "../../../project/ProjectService.ts";
import * as McpInvocationContext from "../../McpInvocationContext.ts";
import * as McpToolAccess from "../../McpToolAccess.ts";
import { idleThreadProjection, liveThreadShell } from "../../McpToolAccess.testkit.ts";
import * as IssuesHandlers from "./handlers.ts";
import { IssuesToolkit } from "./tools.ts";

const ENVIRONMENT_ID = EnvironmentId.make("environment-1");
const PROJECT_ID = ProjectId.make("project-1");
const THREAD_ID = ThreadId.make("thread-1");
const RUN_ID = RunId.make("run-1");
const GITLAB = IssueTrackerKind.make("gitlab");

const invocation = (
  capabilities: ReadonlyArray<McpInvocationContext.McpCapability>,
): McpInvocationContext.McpInvocationScope => ({
  environmentId: ENVIRONMENT_ID,
  requestNamespace: "provider-session-1",
  thread: {
    threadId: THREAD_ID,
    providerSessionId: "provider-session-1",
    providerInstanceId: ProviderInstanceId.make("opencode"),
  },
  client: undefined,
  capabilities: new Set(capabilities),
  issuedAt: 1,
});

const project: OrchestrationProjectShell = {
  id: PROJECT_ID,
  title: "Project",
  workspaceRoot: "/workspace/project",
  defaultModelSelection: null,
  scripts: [],
  repositoryIdentity: {
    canonicalKey: "gitlab.com/t3tools/t3code",
    locator: {
      source: "git-remote",
      remoteName: "origin",
      remoteUrl: "git@gitlab.com:T3Tools/T3Code.git",
    },
    provider: SourceControlProviderKind.make("gitlab"),
    displayName: "T3Tools/T3Code",
    owner: "T3Tools",
    name: "T3Code",
  },
  createdAt: "2026-08-01T00:00:00.000Z",
  updatedAt: "2026-08-01T00:00:00.000Z",
};

const detail: IssueDetail = {
  tracker: GITLAB,
  host: "gitlab.com",
  scope: "t3tools/t3code",
  key: "7",
  displayKey: "#7",
  title: "Seven",
  url: "https://gitlab.com/T3Tools/T3Code/-/issues/7",
  author: null,
  state: { category: "open", name: "open" },
  createdAt: "2026-08-01T00:00:00.000Z",
  updatedAt: "2026-08-02T00:00:00.000Z",
  closedAt: null,
  assignees: [],
  labels: [],
  commentCount: 0,
  projectId: PROJECT_ID,
  projectTitle: "Project",
  writable: true,
  capabilities: {
    create: true,
    edit: true,
    comment: true,
    labels: true,
    assignees: true,
    reactions: false,
    templates: false,
    linkedPullRequests: true,
    events: true,
    search: true,
  },
  states: [],
  viewerPermissions: { setState: true, comment: true, edit: true, labels: true, assignees: true },
  viewer: null,
  body: "",
  comments: [],
  commentsCursor: null,
  events: [],
  linkedPullRequests: [],
};

const defaultIssueOverrides: Partial<IssueService.IssueService["Service"]> = {
  detail: () => Effect.succeed(detail),
  linkMetadata: () => Effect.succeed(detail),
  projectScope: (projectId) =>
    Effect.succeed({
      projectId,
      tracker: GITLAB,
      host: "gitlab.com",
      scope: "t3tools/t3code",
    }),
  resolveUrl: (url) =>
    Effect.succeed({
      projectId: PROJECT_ID,
      tracker: GITLAB,
      host: "gitlab.com",
      scope: "t3tools/t3code",
      key: url.split("/").at(-1)!,
      writable: true,
    }),
};

interface HarnessOptions {
  readonly issues?: ReadonlyArray<ThreadIssueLink>;
  readonly issueOverrides?: Partial<IssueService.IssueService["Service"]> | null;
}

const makeHarness = Effect.fn("makeIssuesToolkitHarness")(function* (options: HarnessOptions = {}) {
  const links = yield* Ref.make<ReadonlyArray<ThreadIssueService.LinkThreadIssueInput>>([]);
  const layerBase = McpToolkitSupport.makeMcpTestBaseLayer({
    prefix: "t3-mcp-issues-",
    name: "mcp-issues",
    environmentDescriptor: {
      environmentId: ENVIRONMENT_ID,
      label: "Test",
      platform: { os: "linux", arch: "x64" },
      serverVersion: "0.0.0",
      capabilities: { repositoryIdentity: false },
    },
  });
  const layerSeed = Layer.effectDiscard(
    Effect.gen(function* () {
      const projectStore = yield* ProjectStore.ProjectStoreV2;
      yield* projectStore.apply({
        sequence: 1,
        eventId: EventId.make("seed:project:issues"),
        aggregateKind: "project",
        aggregateId: PROJECT_ID,
        occurredAt: project.createdAt,
        commandId: null,
        causationEventId: null,
        correlationId: null,
        metadata: {},
        type: "project.created",
        payload: {
          projectId: PROJECT_ID,
          title: project.title,
          workspaceRoot: project.workspaceRoot,
          defaultModelSelection: null,
          scripts: [],
          createdAt: project.createdAt,
          updatedAt: project.updatedAt,
        },
      });
      const eventSink = yield* EventSink.EventSinkV2;
      const shell = {
        ...liveThreadShell(THREAD_ID),
        projectId: PROJECT_ID,
      };
      const events: ReadonlyArray<OrchestrationV2DomainEvent> = [
        {
          id: EventId.make("seed:thread:issues"),
          type: "thread.created",
          threadId: THREAD_ID,
          occurredAt: DateTime.makeUnsafe(0),
          payload: idleThreadProjection(shell).thread,
        },
        {
          id: EventId.make("seed:run:issues"),
          type: "run.created",
          threadId: THREAD_ID,
          runId: RUN_ID,
          occurredAt: DateTime.makeUnsafe(0),
          payload: {
            id: RUN_ID,
            threadId: THREAD_ID,
            ordinal: 1,
            providerInstanceId: ProviderInstanceId.make("opencode"),
            modelSelection: { instanceId: ProviderInstanceId.make("opencode"), model: "gpt-5" },
            providerThreadId: null,
            userMessageId: MessageId.make("msg:issues:1"),
            rootNodeId: null,
            activeAttemptId: null,
            status: "running",
            requestedAt: DateTime.makeUnsafe(0),
            startedAt: null,
            completedAt: null,
            checkpointId: null,
            contextHandoffId: null,
          },
        },
      ];
      yield* eventSink.write({ events });
      const orchestrator = yield* Orchestrator.OrchestratorV2;
      for (const [index, issue] of (options.issues ?? []).entries()) {
        yield* orchestrator.dispatch({
          type: "thread.issue.link",
          commandId: CommandId.make(`seed:issue-link:${index}`),
          threadId: THREAD_ID,
          tracker: issue.tracker,
          host: issue.host,
          scope: issue.scope,
          key: issue.key,
          projectId: issue.projectId,
          url: issue.url,
          displayKey: issue.displayKey,
          title: issue.title,
          source: issue.source,
        });
      }
    }),
  );

  const layerSupport = layerSeed.pipe(Layer.provideMerge(layerBase));
  const layerProjects = Layer.merge(
    layerSupport,
    Layer.effect(
      ProjectService.ProjectService,
      Effect.map(ProjectService.ProjectService, (real) =>
        ProjectService.ProjectService.of({
          ...real,
          getShell: (id) =>
            Effect.succeed(id === PROJECT_ID ? Option.some(project) : Option.none()),
          listShells: () => Effect.succeed([project]),
        }),
      ),
    ).pipe(Layer.provide(layerSupport)),
  );
  const layerRealIssueService = IssueService.layer.pipe(
    Layer.provide(
      Layer.succeed(
        IssueTrackerRegistry.IssueTrackerRegistry,
        IssueTrackerRegistry.fromTrackers([]),
      ),
    ),
    Layer.provideMerge(layerProjects),
  );
  const overrides =
    options.issueOverrides === null ? undefined : (options.issueOverrides ?? defaultIssueOverrides);
  const layerIssueService =
    overrides === undefined
      ? layerRealIssueService
      : Layer.merge(
          layerRealIssueService,
          Layer.effect(
            IssueService.IssueService,
            Effect.map(IssueService.IssueService, (real) =>
              IssueService.IssueService.of({ ...real, ...overrides }),
            ),
          ).pipe(Layer.provide(layerRealIssueService)),
        );
  const layerThreadIssues = Layer.effect(
    ThreadIssueService.ThreadIssueService,
    Effect.map(ThreadIssueService.ThreadIssueService, (real) =>
      ThreadIssueService.ThreadIssueService.of({
        ...real,
        link: (input) =>
          Ref.update(links, (recorded) => [...recorded, input]).pipe(
            Effect.andThen(real.link(input)),
          ),
      }),
    ),
  ).pipe(Layer.provide(ThreadIssueService.layer), Layer.provideMerge(layerIssueService));

  const built = yield* Layer.build(
    McpToolAccess.HandlersLayer.layer(IssuesHandlers.layer).pipe(
      Layer.provideMerge(layerThreadIssues),
    ),
  );
  const toolkit = yield* IssuesToolkit.pipe(Effect.provideContext(built));
  const threadIssues = yield* ThreadIssueService.ThreadIssueService.pipe(
    Effect.provideContext(built),
  );
  const call = <Name extends keyof typeof IssuesToolkit.tools>(
    name: Name,
    params: Parameters<typeof toolkit.handle<Name>>[1],
    capabilities: ReadonlyArray<McpInvocationContext.McpCapability> = ["issues"],
  ) =>
    toolkit.handle(name, params).pipe(
      Stream.unwrap,
      Stream.runCollect,
      Effect.map(
        (chunk) => chunk.at(-1)!.result as Tool.Success<(typeof IssuesToolkit.tools)[Name]>,
      ),
      Effect.provideService(McpInvocationContext.McpInvocationContext, invocation(capabilities)),
      Effect.provideContext(built),
    );
  return { links, call, threadIssues };
});

describe("issue toolkit handlers", () => {
  it.effect("refuses a credential without the issues capability", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const harness = yield* makeHarness();
        const error = yield* harness
          .call("list_thread_issues", {}, ["pull-requests"])
          .pipe(Effect.flip);
        expect(error).toMatchObject({
          _tag: "McpCapabilityUnavailableError",
          capability: "issues",
        });
        // Naming the project or the issue outright must not skip the check.
        const refused = { _tag: "McpCapabilityUnavailableError", capability: "issues" };
        expect(
          yield* harness
            .call("list_issues", { projectId: PROJECT_ID }, ["pull-requests"])
            .pipe(Effect.flip),
        ).toMatchObject(refused);
        expect(
          yield* harness
            .call("read_issue", { projectId: PROJECT_ID, key: "7" }, ["pull-requests"])
            .pipe(Effect.flip),
        ).toMatchObject(refused);
        expect(
          yield* harness
            .call("read_issue", { projectId: PROJECT_ID, url: detail.url }, ["pull-requests"])
            .pipe(Effect.flip),
        ).toMatchObject(refused);
      }),
    ),
  );

  it.effect("links by URL with source agent on the token's thread", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const harness = yield* makeHarness();
        const result = yield* harness.call("link_issue", {
          url: "https://gitlab.com/T3Tools/T3Code/-/issues/7",
        });
        expect(result).toEqual({
          projectId: PROJECT_ID,
          tracker: "gitlab",
          host: "gitlab.com",
          scope: "t3tools/t3code",
          key: "7",
          url: "https://gitlab.com/T3Tools/T3Code/-/issues/7",
          alreadyLinked: false,
        });
        expect(yield* Ref.get(harness.links)).toEqual([
          {
            threadId: THREAD_ID,
            ref: {
              projectId: PROJECT_ID,
              tracker: "gitlab",
              host: "gitlab.com",
              scope: "t3tools/t3code",
              key: "7",
            },
            url: "https://gitlab.com/T3Tools/T3Code/-/issues/7",
            displayKey: detail.displayKey,
            title: detail.title,
            source: "agent",
          },
        ]);
      }),
    ),
  );

  it.effect("reads but refuses to link an issue another project only lends its tracker for", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const lent = { ...detail, projectId: ProjectId.make("other"), writable: false };
        const harness = yield* makeHarness({
          issueOverrides: {
            detail: () => Effect.succeed(lent),
            linkMetadata: () => Effect.succeed(lent),
            resolveUrl: (url) =>
              Effect.succeed({
                projectId: ProjectId.make("other"),
                tracker: GITLAB,
                host: "gitlab.com",
                scope: "acme/api",
                key: url.split("/").at(-1)!,
                writable: false,
              }),
          },
        });
        const url = "https://gitlab.com/acme/api/-/issues/5";
        expect(yield* harness.call("read_issue", { url })).toMatchObject({ key: "5" });
        for (const params of [{ url }, { url, projectId: PROJECT_ID }]) {
          expect(yield* harness.call("link_issue", params).pipe(Effect.flip)).toMatchObject({
            _tag: "IssueOperationError",
            operation: "link",
          });
        }
        expect(yield* Ref.get(harness.links)).toEqual([]);
      }),
    ),
  );

  it.effect("lists linked issues from the thread shell as they were named when linked", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const harness = yield* makeHarness({
          issues: [
            {
              tracker: GITLAB,
              host: "gitlab.com",
              scope: "t3tools/t3code",
              key: "7",
              projectId: PROJECT_ID,
              url: detail.url,
              source: "manual",
              linkedAt: "2026-08-10T00:00:00.000Z",
              displayKey: "#7",
              title: "Seven",
            },
          ],
        });
        const result = yield* harness.call("list_thread_issues", {});
        expect(result.issues).toMatchObject([{ key: "7", title: "Seven", displayKey: "#7" }]);
        const unlinked = yield* harness.call("unlink_issue", { url: detail.url });
        expect(unlinked.wasLinked).toBe(true);
      }),
    ),
  );
});
