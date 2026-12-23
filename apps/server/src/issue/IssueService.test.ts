import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { describe, expect, it } from "@effect/vitest";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import {
  EventId,
  IssueTrackerKind,
  type RepositoryIdentity,
  SourceControlProviderKind,
  type OrchestrationProjectShell,
  type ProjectId,
} from "@t3tools/contracts";
import {
  IssueTrackerError,
  type IssueTrackerApi,
  type TrackerIssueDetail,
} from "@t3tools/source-control-core/server/IssueTracker";

import * as ServerConfig from "../config.ts";
import * as ProjectStore from "../orchestration-v2/ProjectStore.ts";
import * as RuntimeLayer from "../orchestration-v2/runtimeLayer.ts";
import * as SqlitePersistence from "../persistence/Sqlite.ts";
import { normalizeGitRemoteUrl } from "@t3tools/shared/git";

import * as ProjectEnrichmentService from "../project/ProjectEnrichmentService.ts";
import * as ProjectFaviconResolver from "../project/ProjectFaviconResolver.ts";
import * as RepositoryIdentityResolver from "../project/RepositoryIdentityResolver.ts";
import * as T3ProjectFileLoader from "../project/T3ProjectFileLoader.ts";
import * as ServerSettings from "../serverSettings.ts";
import * as WorkspacePaths from "../workspace/WorkspacePaths.ts";
import * as IssueService from "./IssueService.ts";
import * as IssueTrackerRegistry from "./IssueTrackerRegistry.ts";

const GITLAB = IssueTrackerKind.make("gitlab");
function project(input: {
  readonly id: string;
  readonly repository?: string;
  readonly provider?: string;
  readonly host?: string;
}): OrchestrationProjectShell {
  const host = input.host ?? "gitlab.com";
  return {
    id: input.id as ProjectId,
    title: input.id,
    workspaceRoot: `/w/${input.id}`,
    ...(input.repository
      ? {
          repositoryIdentity: {
            canonicalKey: normalizeGitRemoteUrl(`https://${host}/${input.repository}.git`),
            locator: {
              source: "git-remote" as const,
              remoteName: "origin",
              remoteUrl: `https://${host}/${input.repository}.git`,
            },
            provider: SourceControlProviderKind.make(input.provider ?? "gitlab"),
            displayName: input.repository,
          },
        }
      : {}),
    defaultModelSelection: null,
    scripts: [],
    createdAt: "2026-07-01T00:00:00Z",
    updatedAt: "2026-07-01T00:00:00Z",
  };
}

function issue(key: string, updatedAt = "2026-07-02T00:00:00Z"): TrackerIssueDetail {
  return {
    key,
    displayKey: `#${key}`,
    title: `Issue ${key}`,
    url: `https://gitlab.com/acme/web/-/issues/${key}`,
    author: null,
    state: { category: "open", name: "open" },
    createdAt: "2026-07-01T00:00:00Z",
    updatedAt,
    closedAt: null,
    assignees: [],
    labels: [],
    commentCount: 0,
    body: "",
    viewer: "julius",
    viewerPermissions: { setState: true, comment: true, edit: true, labels: true, assignees: true },
    states: [],
    comments: [],
    commentsCursor: null,
    events: [],
    linkedPullRequests: [],
  };
}

function fakeTracker(overrides: Partial<IssueTrackerApi> = {}): IssueTrackerApi {
  return {
    kind: GITLAB,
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
    getViewer: () => Effect.succeed("julius"),
    listIssues: () => Effect.succeed({ items: [], nextCursor: null }),
    getIssue: (input) => Effect.succeed(issue(input.key)),
    getComments: () => Effect.succeed({ comments: [], nextCursor: null }),
    comment: () => Effect.void,
    update: () => Effect.void,
    setState: () => Effect.void,
    ...overrides,
  };
}

function projectServiceLayer(projects: ReadonlyArray<OrchestrationProjectShell>) {
  const seededIdentities = new Map<string, RepositoryIdentity | null>();
  for (const project of projects) {
    if (project.repositoryIdentity != null) {
      seededIdentities.set(project.workspaceRoot, project.repositoryIdentity);
    }
  }
  const node = Layer.mergeAll(NodeServices.layer, NodeCrypto.layer);
  const database = SqlitePersistence.layerMemory;
  const workspacePaths = WorkspacePaths.layer.pipe(Layer.provide(NodeServices.layer));
  const identityResolver = Layer.succeed(
    RepositoryIdentityResolver.RepositoryIdentityResolver,
    RepositoryIdentityResolver.RepositoryIdentityResolver.of({
      resolve: (cwd) => Effect.succeed(seededIdentities.get(cwd) ?? null),
    }),
  );
  const enrichmentLayer = ProjectEnrichmentService.layer.pipe(
    Layer.provide(
      Layer.mergeAll(
        identityResolver,
        ProjectFaviconResolver.layer.pipe(
          Layer.provide(
            Layer.mergeAll(
              workspacePaths,
              T3ProjectFileLoader.layer.pipe(Layer.provide(NodeServices.layer)),
              NodeServices.layer,
            ),
          ),
        ),
      ),
    ),
  );
  const projectDeps = Layer.mergeAll(
    ProjectStore.layer,
    enrichmentLayer,
    ServerConfig.layerTest("/w", { prefix: "t3-issue-service-" }),
    ServerSettings.layerTest(),
    workspacePaths,
  ).pipe(Layer.provideMerge(database), Layer.provideMerge(node));
  const seeded = Layer.effectDiscard(
    Effect.gen(function* () {
      const store = yield* ProjectStore.ProjectStoreV2;
      const enrichment = yield* ProjectEnrichmentService.ProjectEnrichmentService;
      for (const [index, project] of projects.entries()) {
        yield* store
          .apply({
            sequence: index + 1,
            eventId: EventId.make(`issue-fixture-project:${index + 1}`),
            aggregateKind: "project",
            aggregateId: project.id,
            commandId: null,
            causationEventId: null,
            correlationId: null,
            metadata: {},
            type: "project.created",
            occurredAt: project.createdAt,
            payload: {
              projectId: project.id,
              title: project.title,
              workspaceRoot: project.workspaceRoot,
              defaultModelSelection: project.defaultModelSelection,
              scripts: project.scripts,
              createdAt: project.createdAt,
              updatedAt: project.updatedAt,
            },
          })
          .pipe(Effect.orDie);
        if (project.repositoryIdentity != null) {
          yield* enrichment.readRepositoryIdentity(project.workspaceRoot);
        }
      }
    }),
  );
  return RuntimeLayer.layerProjectService.pipe(Layer.provide(seeded), Layer.provide(projectDeps));
}

function makeService(input: {
  readonly projects: ReadonlyArray<OrchestrationProjectShell>;
  readonly trackers: ReadonlyArray<IssueTrackerApi>;
}) {
  return Effect.gen(function* () {
    const serviceLayer = IssueService.layer.pipe(
      Layer.provide(
        Layer.mergeAll(
          Layer.succeed(
            IssueTrackerRegistry.IssueTrackerRegistry,
            IssueTrackerRegistry.fromTrackers(input.trackers),
          ),
          projectServiceLayer(input.projects),
          Layer.succeed(
            RepositoryIdentityResolver.RepositoryIdentityResolver,
            RepositoryIdentityResolver.RepositoryIdentityResolver.of({
              resolve: () => Effect.succeed(null),
            }),
          ),
        ),
      ),
    );
    const services = yield* Layer.build(serviceLayer);
    return Context.get(services, IssueService.IssueService);
  });
}

describe("IssueService", () => {
  it.effect("reads another repository on the same host but refuses to write to it", () =>
    Effect.gen(function* () {
      const writes: string[] = [];
      const service = yield* makeService({
        projects: [project({ id: "web", repository: "acme/web" })],
        trackers: [
          fakeTracker({
            comment: (input) =>
              Effect.sync(() => {
                writes.push(`${input.scope}#${input.key}`);
              }),
          }),
        ],
      });
      const own = { projectId: "web" as ProjectId, tracker: GITLAB, scope: "acme/web", key: "1" };
      const external = { ...own, scope: "other/backend", key: "7" };

      expect((yield* service.detail(own)).writable).toBe(true);
      // The external issue is served by the project's checkout and credentials, read-only.
      const detail = yield* service.detail(external);
      expect(detail).toMatchObject({ writable: false, scope: "other/backend", key: "7" });

      yield* service.comment({ ...own, body: "ok" });
      const refused = yield* service.comment({ ...external, body: "no" }).pipe(Effect.result);
      expect(refused).toMatchObject({
        _tag: "Failure",
        failure: { _tag: "IssueOperationError", reason: "read-only" },
      });
      expect(writes).toEqual(["acme/web#1"]);

      // A link's port picks the server: the project bound with it, not a default-port namesake.
      const ported = yield* makeService({
        projects: [
          project({ id: "plain", repository: "acme/web", provider: "gitlab", host: "gitlab.test" }),
          project({
            id: "ported",
            repository: "acme/web",
            provider: "gitlab",
            host: "gitlab.test:8443",
          }),
        ],
        trackers: [fakeTracker({ kind: IssueTrackerKind.make("gitlab") })],
      });
      expect(
        yield* ported.resolveUrl("https://gitlab.test:8443/acme/web/-/issues/3"),
      ).toMatchObject({
        projectId: "ported",
        host: "gitlab.test:8443",
        key: "3",
        writable: true,
      });
      expect(yield* ported.resolveUrl("https://gitlab.test/acme/web/-/issues/3")).toMatchObject({
        projectId: "plain",
        host: "gitlab.test",
      });

      // A self-managed GitLab server's hostname need not say "gitlab"; its project vouches for it.
      const enterprise = yield* makeService({
        projects: [project({ id: "self-hosted", repository: "acme/web", host: "code.acme.test" })],
        trackers: [fakeTracker()],
      });
      expect(
        yield* enterprise.resolveUrl("https://code.acme.test/acme/web/-/issues/7"),
      ).toMatchObject({
        projectId: "self-hosted",
        host: "code.acme.test",
        key: "7",
        writable: true,
      });

      // A fork lists its upstream's issues and its own, counted once, and may write to both.
      const fork = project({ id: "fork", repository: "acme/web" });
      const forked = yield* makeService({
        projects: [
          {
            ...fork,
            repositoryIdentity: {
              ...fork.repositoryIdentity!,
              origin: { canonicalKey: "gitlab.com/me/web" },
            },
          },
        ],
        trackers: [
          fakeTracker({
            listIssues: (input) =>
              Effect.succeed({ items: [issue(input.scope)], nextCursor: null }),
            comment: (input) =>
              Effect.sync(() => {
                writes.push(`${input.scope}#${input.key}`);
              }),
          }),
        ],
      });
      const listed = yield* forked.list({ state: "open" });
      expect(listed.entries.map((entry) => entry.scope).sort()).toEqual(["acme/web", "me/web"]);
      expect(listed.trackers).toEqual([expect.objectContaining({ projectCount: 1 })]);
      yield* forked.comment({
        ...own,
        projectId: "fork" as ProjectId,
        scope: "me/web",
        body: "ok",
      });
      expect(writes).toEqual(["acme/web#1", "me/web#1"]);

      // Another host is not reachable through this project's credentials at all.
      const elsewhere = yield* Effect.flip(service.detail({ ...own, host: "ghe.example.test" }));
      expect(elsewhere).toMatchObject({
        _tag: "IssueUnavailableError",
        reason: "tracker-unsupported",
      });
    }).pipe(Effect.scoped),
  );

  it.effect("reads an unowned repository's issue URL through a same-host project, read-only", () =>
    Effect.gen(function* () {
      // `web` tracks acme/web; `group` is a plain folder with no repository identity of its own.
      const service = yield* makeService({
        projects: [project({ id: "web", repository: "acme/web" }), project({ id: "group" })],
        trackers: [fakeTracker()],
      });
      const resolved = yield* service.resolveUrl(
        "https://gitlab.com/acme/api/-/issues/5",
        "group" as ProjectId,
      );
      // `web` only lends its tracker; the MCP link tool refuses to store the link under it.
      expect(resolved).toMatchObject({ projectId: "web", scope: "acme/api", writable: false });
      expect(yield* service.detail(resolved)).toMatchObject({ key: "5", writable: false });
    }).pipe(Effect.scoped),
  );

  it.effect("shares one tracker read of an issue until a write or an explicit refresh", () =>
    Effect.gen(function* () {
      let reads = 0;
      const service = yield* makeService({
        projects: [
          project({ id: "web", repository: "acme/web" }),
          project({ id: "worktree", repository: "acme/web" }),
        ],
        trackers: [
          fakeTracker({
            getIssue: (input) => Effect.sync(() => (reads++, issue(input.key))),
          }),
        ],
      });
      const ref = { projectId: "web" as ProjectId, tracker: GITLAB, scope: "acme/web", key: "42" };
      // Every client and project polling one issue costs the tracker one read.
      yield* Effect.all(
        [
          service.detail(ref),
          service.detail(ref),
          service.detail({ ...ref, projectId: "worktree" as ProjectId }),
        ],
        { concurrency: "unbounded" },
      );
      expect((yield* service.detail(ref)).projectId).toBe("web");
      expect(reads).toBe(1);
      yield* service.detail({ ...ref, key: "43" });
      expect(reads).toBe(2);

      yield* service.comment({ ...ref, body: "Repro attached." });
      yield* service.detail(ref);
      expect(reads).toBe(3);

      // An explicit refresh sees what changed on the tracker itself.
      yield* service.detail({ ...ref, refresh: true });
      yield* service.detail(ref);
      expect(reads).toBe(4);
    }).pipe(Effect.scoped),
  );

  it.effect("deduplicates and pages repositories despite partial failures", () =>
    Effect.gen(function* () {
      const listed: string[] = [];
      let failContinuation = true;
      const service = yield* makeService({
        projects: [
          project({ id: "web", repository: "Acme/Web" }),
          project({ id: "web-worktree", repository: "acme/web" }),
          project({ id: "api", repository: "acme/api" }),
          project({ id: "docs", repository: "acme/docs" }),
          project({
            id: "other",
            repository: "acme/gl",
            provider: "other",
            host: "other.test",
          }),
          project({ id: "plain" }),
        ],
        trackers: [
          fakeTracker({
            listIssues: (input) =>
              Effect.gen(function* () {
                listed.push(input.scope);
                if (input.scope === "acme/api")
                  return yield* new IssueTrackerError({
                    tracker: GITLAB,
                    operation: "listIssues",
                    reason: "failed",
                    // A tracker may fail without a detail; the wire error still needs one.
                    detail: " ",
                  });
                if (input.scope === "acme/docs")
                  return { items: [issue("3", "2026-07-04T00:00:00Z")], nextCursor: null };
                if (input.cursor === "next" && failContinuation) {
                  failContinuation = false;
                  return yield* new IssueTrackerError({
                    tracker: GITLAB,
                    operation: "listIssues",
                    reason: "failed",
                    detail: "try again",
                  });
                }
                if (input.cursor === "next")
                  return { items: [issue("4", "2026-07-01T00:00:00Z")], nextCursor: null };
                return {
                  items: [issue("1"), issue("2", "2026-07-05T00:00:00Z")],
                  nextCursor: "next",
                };
              }),
          }),
        ],
      });
      const result = yield* service.list({ state: "open" });
      expect(listed.sort()).toEqual(["Acme/Web", "acme/api", "acme/docs"]);
      expect(result.entries.map((entry) => [entry.projectId, entry.key])).toEqual([
        ["web", "2"],
        ["docs", "3"],
        ["web", "1"],
      ]);
      expect(
        result.entries.filter((entry) => entry.projectId === "web").map((entry) => entry.scope),
      ).toEqual(["Acme/Web", "Acme/Web"]);
      expect(result.nextCursors).toEqual({ "gitlab.com acme/web": "next" });
      expect(result.errors).toEqual([
        { projectId: "api", projectTitle: "api", message: "The issue tracker request failed." },
      ]);
      expect(result.viewers).toEqual({});
      expect(result.trackers).toEqual([
        expect.objectContaining({ host: "gitlab.com", projectCount: 4, configured: true }),
        expect.objectContaining({
          host: "other.test",
          tracker: "other",
          projectCount: 1,
          configured: false,
          capabilities: null,
        }),
      ]);

      // Narrowing to one host still names every tracker, so the client can switch between them.
      // Narrowing by involvement reads the account it compares against.
      const narrowed = yield* service.list({
        state: "open",
        host: "gitlab.com",
        involvement: "assigned",
      });
      expect(narrowed.viewers).toEqual({ "gitlab.com": "julius" });
      expect(narrowed.entries.every((entry) => entry.host === "gitlab.com")).toBe(true);
      expect(narrowed.trackers.map((tracker) => tracker.host)).toEqual([
        "gitlab.com",
        "other.test",
      ]);

      // A continuation only reads the scopes it names.
      listed.length = 0;
      const failed = yield* service.list({
        state: "open",
        cursors: result.nextCursors,
      });
      expect(listed).toEqual(["Acme/Web"]);
      expect(failed.nextCursors).toEqual(result.nextCursors);
      expect(failed.errors).toEqual([
        { projectId: "web", projectTitle: "web", message: "try again" },
      ]);
      const next = yield* service.list({ state: "open", cursors: failed.nextCursors });
      expect(next.entries.map((entry) => [entry.projectId, entry.key])).toEqual([["web", "4"]]);
      expect(next.nextCursors).toEqual({});
      expect(next.errors).toEqual([]);

      // The cursor belongs to the scope, not to the project whose spelling first read it.
      listed.length = 0;
      const through = yield* service.list({
        state: "open",
        projectId: "web-worktree" as ProjectId,
        cursors: result.nextCursors,
      });
      expect(listed).toEqual(["acme/web"]);
      expect(through.entries.map((entry) => entry.key)).toEqual(["4"]);
    }).pipe(Effect.scoped),
  );
  it.effect("does not send a key its git host cannot hold to that host", () =>
    Effect.gen(function* () {
      const service = yield* makeService({
        projects: [project({ id: "web", repository: "acme/web" }), project({ id: "notes" })],
        trackers: [fakeTracker()],
      });

      // ENG-7 names a Linear team, not a GitLab issue number, so acme/web's GitLab is the wrong tracker.
      const scope = yield* service
        .projectScope("web" as ProjectId, { key: "ENG-7" })
        .pipe(Effect.result);
      expect(scope).not.toMatchObject({ _tag: "Success", success: { tracker: GITLAB } });
    }).pipe(Effect.scoped),
  );
});
