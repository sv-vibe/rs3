import { assert, it } from "@effect/vitest";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import {
  CommandId,
  EnvironmentId,
  type NodeGroupMember,
  OrchestratorMcpFailure,
  type OrchestratorMcpThreadWaitResult,
  type OrchestrationV2DomainEvent,
  type OrchestrationV2Subagent,
  ProjectId,
  ProviderDriverKind,
  RunId,
  RuntimeRequestId,
  ThreadId,
} from "@rs3/contracts";
import * as ProviderContinuationRequests from "@rs3/provider-core/server/ProviderContinuationRequests";
import * as Context from "effect/Context";
import type * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Schedule from "effect/Schedule";
import * as Stream from "effect/Stream";
import * as TestClock from "effect/testing/TestClock";

import * as ProviderReplayHarness from "../../testkit/ProviderReplayHarness.ts";
import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
import type * as McpInvocationContext from "../mcp/McpInvocationContext.ts";
import * as CommandReceiptStore from "../orchestration-v2/CommandReceiptStore.ts";
import {
  adapter,
  instanceId,
  modelSelection,
  seedLiveThread,
} from "../orchestration-v2/liveThread.testkit.ts";
import * as ProjectionStore from "../orchestration-v2/ProjectionStore.ts";
import * as ProviderAdapterRegistry from "../orchestration-v2/ProviderAdapterRegistry.ts";
import * as ThreadManagement from "../orchestration-v2/ThreadManagementService.ts";
import * as SqlitePersistence from "../persistence/Sqlite.ts";
import * as ProjectService from "../project/ProjectService.ts";
import * as ProviderRegistryMock from "../provider/testUtils/providerRegistryMock.ts";
import * as ServerSettings from "../serverSettings.ts";
import * as GitVcsDriver from "../vcs/GitVcsDriver.ts";
import * as NodeGroup from "./NodeGroup.ts";
import { layerNoNodeGroup } from "./nodeGroup.testkit.ts";
import * as PeerForwarding from "./PeerForwarding.ts";
import * as PeerLinks from "./PeerLinks.ts";
import * as RemoteDelegation from "./RemoteDelegation.ts";
import * as SharedProjects from "./SharedProjects.ts";

/** The part of a service that delegation to the box uses. */
const only =
  <Id, S>(service: Context.Service<Id, S>) =>
  (part: Partial<S>) =>
    Layer.succeed(service, part as S);

const box = EnvironmentId.make("box");
const childThreadId = ThreadId.make("thread:on-the-box");
const childRunId = RunId.make("run:on-the-box");
type Waited = Effect.Effect<Partial<OrchestratorMcpThreadWaitResult>, OrchestratorMcpFailure>;

const away: Waited = Effect.fail(
  new OrchestratorMcpFailure({ code: "orchestration_error", message: "Box does not answer." }),
);

/** This node with its real orchestrator. The other one, the box, answers as the test says. */
const makeNode = Effect.gen(function* () {
  const peer = { wait: away, isAway: false, stops: 0 };
  const offered: Array<ThreadId> = [];
  const failed = yield* Queue.unbounded<void>();
  const retry = yield* Queue.unbounded<void>();
  const layerDatabase = SqlitePersistence.layerMemory;
  const layerThreads = ThreadManagement.layer.pipe(
    Layer.provideMerge(CommandReceiptStore.layer.pipe(Layer.provide(layerDatabase))),
    Layer.provideMerge(ServerSettings.layerTest()),
    Layer.provideMerge(
      ProjectionStore.layer.pipe(
        Layer.provide(NodeCrypto.layerDigest),
        Layer.provide(layerDatabase),
      ),
    ),
    Layer.provideMerge(
      ProviderReplayHarness.layerWithRegistry(
        { name: "remote-delegation" },
        ProviderAdapterRegistry.layerFromAdapters([adapter]),
        {
          databaseLayer: layerDatabase,
          runEffectWorker: false,
          continuationRequests: Layer.succeed(
            ProviderContinuationRequests.ProviderContinuationRequests,
            {
              offer: ({ threadId }) => Effect.sync(() => void offered.push(threadId)),
              take: Effect.never,
            },
          ),
        },
      ),
    ),
  );
  const layerOther = Layer.mergeAll(
    NodeCrypto.layer,
    ProviderRegistryMock.layer(),
    only(GitVcsDriver.GitVcsDriver)({}),
    only(ProjectService.ProjectService)({
      getById: () => Effect.succeedSome({ workspaceRoot: "/data/app" } as never),
    }),
    only(ServerEnvironment.ServerEnvironment)({
      getEnvironmentId: Effect.succeed(EnvironmentId.make("laptop")),
    }),
    only(PeerLinks.PeerLinks)({ recordOutcome: () => Effect.void }),
    only(SharedProjects.SharedProjects)({
      projectOnPeer: () => Effect.succeedSome(ProjectId.make("project:box")),
    }),
    Layer.effect(
      NodeGroup.NodeGroup,
      Effect.map(NodeGroup.NodeGroup, (group) => ({
        ...group,
        peers: Effect.succeed([{ environmentId: box, label: "Box" } as NodeGroupMember]),
      })),
    ).pipe(Layer.provide(layerNoNodeGroup)),
    only(PeerForwarding.PeerForwarding)({
      call: () =>
        Effect.succeed({
          threadId: childThreadId,
          runId: childRunId,
          projectId: ProjectId.make("project:box"),
          modelSelection,
          status: "running",
        } as never),
      waitForThread: () =>
        Effect.suspend(() => peer.wait).pipe(
          Effect.map((waited) => ({
            threadId: childThreadId,
            runId: childRunId,
            status: "running" as const,
            timedOut: true,
            ...waited,
          })),
        ),
      readThread: () =>
        Effect.succeed({
          thread: { activeRunId: childRunId, itemCount: 2 },
          recentRuns: [{ runId: childRunId, status: "completed", model: modelSelection.model }],
          items: [{ type: "assistant_message", runId: childRunId, text: "All tests pass." }],
          hasMore: false,
          nextPosition: null,
        } as never),
      interruptThread: () =>
        Effect.suspend(() => {
          if (peer.isAway) return away as Effect.Effect<never, OrchestratorMcpFailure>;
          peer.stops += 1;
          return Effect.succeed({} as never);
        }),
    }),
  );
  const context = yield* Layer.build(
    RemoteDelegation.layer.pipe(Layer.provide(layerOther), Layer.provideMerge(layerThreads)),
  ).pipe(
    Effect.provideService(
      RemoteDelegation.FollowRetrySchedule,
      Schedule.forever.pipe(
        Schedule.tap(() => Queue.offer(failed, undefined).pipe(Effect.andThen(Queue.take(retry)))),
      ),
    ),
  );
  const threads = Context.get(context, ThreadManagement.ThreadManagementService);
  const remote = Context.get(context, RemoteDelegation.RemoteDelegation);
  const parent = yield* seedLiveThread("parent").pipe(Effect.provide(context));
  const scope: McpInvocationContext.McpThreadInvocationScope = {
    environmentId: EnvironmentId.make("laptop"),
    requestNamespace: "session",
    thread: {
      threadId: parent.threadId,
      providerSessionId: "session",
      providerInstanceId: instanceId,
    },
    client: undefined,
    capabilities: new Set(["orchestration"]),
    issuedAt: 0,
  };
  const event = <A>(
    eventType: OrchestrationV2DomainEvent["type"],
    pick: (event: OrchestrationV2DomainEvent) => A | undefined,
  ) =>
    threads.streamStoredEventsFrom({ threadId: parent.threadId, afterSequence: 0, eventType }).pipe(
      Stream.map((stored) => pick(stored.event)),
      Stream.filter((picked) => picked !== undefined),
      Stream.runHead,
      Effect.map(Option.getOrThrow),
    );
  return {
    peer,
    offered,
    parent,
    threads,
    remote,
    delegate: remote.delegate(scope, { task: "Run the tests.", target: { environmentId: box } }),
    /** The first state of the parent's one task that fits. */
    task: (fits: (task: OrchestrationV2Subagent) => boolean) =>
      event("subagent.updated", ({ type, payload }) =>
        type === "subagent.updated" && fits(payload as OrchestrationV2Subagent)
          ? (payload as OrchestrationV2Subagent)
          : undefined,
      ),
    event,
    /** Waits until a try to follow failed, and lets the next one start `later`, with the box as `meanwhile` left it. */
    nextTry: (later: Duration.Input, meanwhile: () => void = () => {}) =>
      Queue.take(failed).pipe(
        Effect.andThen(TestClock.adjust(later)),
        Effect.andThen(Effect.sync(meanwhile)),
        Effect.andThen(Queue.offer(retry, undefined)),
      ),
    /** The box answers once with `waited`, and then that the thread there has ended. */
    thenEnds: (waited: Partial<OrchestratorMcpThreadWaitResult>): Waited =>
      Effect.sync(() => {
        peer.wait = Effect.succeed({ status: "completed", timedOut: false });
        return waited;
      }),
  };
});

it.effect(
  "a node that goes away shows at once, the parent hears of it once, and the result still arrives",
  () =>
    Effect.gen(function* () {
      const { peer, parent, threads, delegate, task, event, nextTry, thenEnds } = yield* makeNode;
      peer.wait = away;
      yield* delegate;
      yield* task(({ remoteChild }) => remoteChild?.unreachableSince !== undefined);

      yield* nextTry("6 minutes");
      const notice = yield* event("message.updated", (it) =>
        it.type === "message.updated" && it.payload.text.includes("Box has not answered")
          ? it.payload
          : undefined,
      );
      yield* nextTry("10 minutes");
      yield* nextTry(0, () => {
        peer.wait = thenEnds({ pendingQuestionRequestIds: [], pendingApprovalRequestIds: [] });
      });
      const done = yield* task(({ result }) => result !== null);
      assert.equal(done.result, "All tests pass.");
      assert.equal(done.status, "completed");
      assert.isUndefined(done.remoteChild?.unreachableSince);

      // The parent was busy all along: the notice it had not read yet is withdrawn.
      const { runs } = yield* threads.getThreadProjection(parent.threadId);
      const notices = runs.filter((run) => run.userMessageId !== null && run.ordinal > 1);
      assert.deepEqual(
        notices.map((run) => [run.userMessageId, run.status]),
        [[notice.id, "cancelled"]],
      );
    }).pipe(Effect.scoped),
);

it.effect("an approval there shows on the row until it is given", () =>
  Effect.gen(function* () {
    const { peer, delegate, task, thenEnds } = yield* makeNode;
    const approval = RuntimeRequestId.make("request:approval");
    peer.wait = thenEnds({ pendingQuestionRequestIds: [], pendingApprovalRequestIds: [approval] });
    yield* delegate;
    const waiting = yield* task(({ remoteChild }) => remoteChild?.awaitingApproval === true);
    assert.equal(waiting.status, "running");
    const done = yield* task(({ result }) => result !== null);
    assert.isUndefined(done.remoteChild?.awaitingApproval);
  }).pipe(Effect.scoped),
);

it.effect("a stop while the node is away reaches it once it is back", () =>
  Effect.gen(function* () {
    const { peer, parent, threads, delegate, task, nextTry } = yield* makeNode;
    peer.wait = away;
    peer.isAway = true;
    const { taskId } = yield* delegate;
    yield* threads.dispatch({
      type: "subagent.stop",
      commandId: CommandId.make("command:stop"),
      threadId: parent.threadId,
      runId: parent.runId,
      subagentId: taskId,
    });
    const stopped = yield* task(({ result }) => result !== null);
    assert.equal(stopped.status, "cancelled");
    yield* nextTry(0, () => {
      assert.equal(peer.stops, 0);
      peer.isAway = false;
    });
    yield* task(({ remoteChild }) => remoteChild?.stoppedThere === true);
    assert.equal(peer.stops, 1);
  }).pipe(Effect.scoped),
);

it.effect("a task whose node is in no group with this one is closed at start, without a wake", () =>
  Effect.gen(function* () {
    const { offered, parent, threads, remote, task } = yield* makeNode;
    yield* threads.dispatch({
      type: "delegated_task.remote.request",
      commandId: CommandId.make("command:old-task"),
      parentThreadId: parent.threadId,
      parentRunId: parent.runId,
      parentNodeId: parent.rootNodeId,
      task: "From before node groups.",
      driver: ProviderDriverKind.make("remote"),
      modelSelection,
      remoteChild: {
        environmentId: EnvironmentId.make("old-link"),
        threadId: childThreadId,
        label: "Old link",
      },
      completionWake: "always",
    });
    yield* remote.start();
    const closed = yield* task(({ result }) => result !== null);
    assert.equal(closed.status, "interrupted");
    assert.equal(closed.remoteChild?.stoppedThere, true);
    assert.equal(closed.completionDelivery?.state, "disposed");
    assert.deepEqual(offered, []);
  }).pipe(Effect.scoped),
);
