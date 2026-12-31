import * as NodeServices from "@effect/platform-node/NodeServices";
import { expect, it } from "@effect/vitest";
import {
  CheckpointId,
  CheckpointScopeId,
  CommandId,
  EnvironmentId,
  type ExecutionEnvironmentDescriptor,
  LinkRefusedError,
  MessageId,
  type NodeGroupMember,
  type OrchestrationV2ThreadProjection,
  PeerLinkError,
  type PeerLinkState,
  ProjectId,
  ProviderInstanceId,
  ThreadId,
  type ThreadMoveFileName,
  type ThreadMoveId,
  type ThreadMoveImport,
} from "@rs3/contracts";
import {
  ProviderSessionTransferError,
  type ProviderAdapter,
} from "@rs3/provider-core/server/ProviderAdapter";
import * as Context from "effect/Context";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import { constant } from "effect/Function";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Ref from "effect/Ref";
import * as Stream from "effect/Stream";

import {
  type CapturedTurn,
  makeCapturingTestAdapter,
} from "../../../testkit/CapturingTestAdapter.ts";
import * as ProviderReplayHarness from "../../../testkit/ProviderReplayHarness.ts";
import * as ServerConfig from "../../config.ts";
import * as ServerEnvironment from "../../environment/ServerEnvironment.ts";
import * as ProjectionStore from "../../orchestration-v2/ProjectionStore.ts";
import * as ProviderAdapterRegistry from "../../orchestration-v2/ProviderAdapterRegistry.ts";
import * as ThreadImportService from "../../orchestration-v2/ThreadImportService.ts";
import * as ThreadManagement from "../../orchestration-v2/ThreadManagementService.ts";
import * as SqlitePersistence from "../../persistence/Sqlite.ts";
import * as ProjectService from "../../project/ProjectService.ts";
import * as NodeGroup from "../NodeGroup.ts";
import { layerNoNodeGroup, layerProjectNode } from "../nodeGroup.testkit.ts";
import * as PeerLinks from "../PeerLinks.ts";
import * as SharedProjects from "../SharedProjects.ts";
import * as ThreadHandoff from "./ThreadHandoff.ts";
import * as WorktreeMove from "./WorktreeMove.ts";

// Two nodes, each a real orchestrator on its own database. Only the way between them and the agent's
// program are stand-ins. What counts: one copy is live, whatever is lost on the way.

const modelSelection = { instanceId: ProviderInstanceId.make("opencode"), model: "lab" };
const projectId = ProjectId.make("project:shared");
const notInTest = constant(Effect.die("Not part of what these tests cover."));

type ImportFault = "none" | "answer-lost" | "refused" | "offline";

type MoveFile = { readonly handoffId: ThreadMoveId; readonly name: ThreadMoveFileName };

interface Node extends Effect.Success<ReturnType<typeof makeNode>> {}

const makeNode = Effect.fnUntraced(function* (
  name: string,
  peer: { readonly name: string; readonly node: Deferred.Deferred<Node> },
  options: {
    readonly sessionRefused?: boolean;
    readonly whileAbandoning?: Effect.Effect<void>;
  } = {},
) {
  const environmentId = EnvironmentId.make(`environment:${name}`);
  const peerId = EnvironmentId.make(`environment:${peer.name}`);
  const turns = yield* Ref.make<ReadonlyArray<CapturedTurn>>([]);
  const fault = yield* Ref.make<ImportFault>("none");
  const sessions = new Map<string, string>();
  const adapter: ProviderAdapter["Service"] = {
    ...makeCapturingTestAdapter(turns, { response: (text) => `${name}: ${text}`, modelSelection }),
    sessionTransfer: {
      exportSession: (id) => Stream.make(sessions.get(id) ?? "", `|${name}`),
      importSession: ({ nativeThreadId, session }) =>
        options.sessionRefused === true
          ? Effect.fail(
              new ProviderSessionTransferError({ message: `OpenCode on ${name} is older.` }),
            )
          : Effect.map(Stream.mkString(session), (text) => void sessions.set(nativeThreadId, text)),
    },
  };
  /** The routes of the other node, without what is between them. */
  const clientOf = (there: Node) => {
    const caller = { environmentId, sessionId: `session:${name}`, label: name };
    return {
      moves: {
        file: (request: { params: MoveFile; payload: Stream.Stream<Uint8Array> }) =>
          there.moves.receiveFile(caller, request.params, request.payload),
        import: (request: { payload: ThreadMoveImport }) =>
          Effect.gen(function* () {
            const kind = yield* Ref.get(fault);
            if (kind === "refused")
              return yield* new LinkRefusedError({ message: `${peer.name} has no such project.` });
            const offline = new PeerLinkError({
              reason: "unreachable",
              message: `${peer.name} does not answer.`,
            });
            if (kind === "offline") return yield* offline;
            const answer = yield* there.moves.receiveImport(caller, request.payload);
            if (kind === "answer-lost") return yield* offline;
            return answer;
          }),
        status: (request: { params: MoveFile }) =>
          there.moves.receiveStatus(caller, request.params.handoffId),
        giveBack: (request: { params: MoveFile }) =>
          there.moves.receiveGiveBack(caller, request.params.handoffId),
      },
    } as unknown as PeerLinks.LinkClient;
  };
  const call: PeerLinks.PeerLinks["Service"]["call"] = (_id, use) =>
    Effect.flatMap(Deferred.await(peer.node), (there) => use(clientOf(there))) as never;
  const online = yield* Deferred.make<void>();
  const retried = yield* Deferred.make<void>();
  const layer = ThreadHandoff.layer.pipe(
    Layer.provideMerge(ThreadImportService.layer),
    Layer.provideMerge(
      ProviderReplayHarness.layerWithRegistry(
        { name: `thread-handoff-${name}` },
        ProviderAdapterRegistry.layerFromAdapters([adapter]),
        {
          databaseLayer: SqlitePersistence.layerMemory,
          settings: {
            providerInstances: {
              [modelSelection.instanceId]: { driver: adapter.driver, enabled: true },
            },
          },
        },
      ),
    ),
    Layer.provideMerge(
      Layer.mergeAll(
        SqlitePersistence.layerMemory,
        Layer.succeed(ServerEnvironment.ServerEnvironment, {
          getEnvironmentId: Effect.succeed(environmentId),
          getDescriptor: Effect.succeed({ label: name } as ExecutionEnvironmentDescriptor),
        }),
        Layer.effect(
          NodeGroup.NodeGroup,
          Effect.map(NodeGroup.NodeGroup, (group) => ({
            ...group,
            peers: Effect.succeed([{ environmentId: peerId, label: peer.name } as NodeGroupMember]),
            peerOnline: Stream.fromEffect(Effect.as(Deferred.await(online), peerId)).pipe(
              Stream.concat(Stream.fromEffectDrain(Deferred.succeed(retried, undefined))),
            ),
          })),
        ).pipe(Layer.provide(layerNoNodeGroup)),
        Layer.effect(
          SharedProjects.SharedProjects,
          Effect.map(SharedProjects.SharedProjects, (projects) => ({
            ...projects,
            projectOnPeer: () => Effect.succeedSome(projectId),
          })),
        ).pipe(Layer.provide(layerNoNodeGroup)),
        Layer.succeed(PeerLinks.PeerLinks, {
          disabled: undefined,
          link: notInTest,
          unlink: notInTest,
          keep: notInTest,
          stored: Effect.succeed([]),
          admit: notInTest,
          revokeCaller: notInTest,
          get: notInTest,
          states: Effect.succeed([
            { environmentId: peerId, status: "connected", failure: null } as PeerLinkState,
          ]),
          changes: Stream.never,
          resolve: notInTest,
          call,
          recordOutcome: notInTest,
          recordExpiry: notInTest,
          authenticate: notInTest,
        }),
        Layer.succeed(WorktreeMove.WorktreeMove, {
          check: () => Effect.succeed(null),
          save: notInTest,
          rollback: notInTest,
          finish: notInTest,
          restore: notInTest,
          comeBack: notInTest,
          adopt: notInTest,
          abandon: () => Effect.as(options.whileAbandoning ?? Effect.void, { branch: null }),
          release: notInTest,
        }),
        ServerConfig.layerTest(process.cwd(), { prefix: `thread-handoff-${name}-` }),
      ),
    ),
    Layer.provideMerge(layerProjectNode),
  );
  const context = yield* Layer.build(layer);
  yield* Context.get(context, ProjectService.ProjectService).create({
    commandId: CommandId.make("create-project"),
    projectId,
    title: "Shared",
    workspaceRoot: process.cwd(),
  });
  const threads = Context.get(context, ThreadManagement.ThreadManagementService);
  const projections = Context.get(context, ProjectionStore.ProjectionStoreV2);
  const node = {
    environmentId,
    turns,
    fault,
    sessions,
    threads,
    projections,
    moves: Context.get(context, ThreadHandoff.ThreadHandoff),
    /** The other node is reachable again. Waiting moves have started by then. */
    peerIsBack: Effect.andThen(Deferred.succeed(online, undefined), Deferred.await(retried)),
    say: (threadId: ThreadId, text: string) =>
      threads.dispatch({
        type: "message.dispatch",
        commandId: CommandId.make(`say:${threadId}:${text}`),
        threadId,
        messageId: MessageId.make(`message:${name}:${text}`),
        text,
        attachments: [],
        dispatchMode: { type: "start_immediately" },
        createdBy: "user",
        creationSource: "web",
      }),
    /** Waits for the thread to become so. */
    until: (threadId: ThreadId, right: (it: OrchestrationV2ThreadProjection) => boolean) =>
      threads.streamReactorEvents("lifecycle", 0).pipe(
        Stream.mapEffect(() => Effect.option(projections.getThreadProjection(threadId))),
        Stream.filter((it) => Option.isSome(it) && right(it.value)),
        Stream.runHead,
        Effect.map((it) => Option.getOrThrow(Option.flatten(it))),
      ),
  };
  return node;
});
const makeNodes = Effect.fnUntraced(function* (options?: Parameters<typeof makeNode>[2]) {
  const [first, second] = [yield* Deferred.make<Node>(), yield* Deferred.make<Node>()];
  const one = yield* makeNode("one", { name: "two", node: second }, options);
  const two = yield* makeNode("two", { name: "one", node: first }, options);
  yield* Deferred.succeed(first, one);
  yield* Deferred.succeed(second, two);
  const threadId = ThreadId.make("thread:moves");
  yield* one.threads.dispatch({
    type: "thread.create",
    commandId: CommandId.make("create"),
    threadId,
    projectId,
    title: "Moves",
    modelSelection,
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: null,
    worktreePath: null,
    createdBy: "user",
    creationSource: "web",
  });
  yield* one.say(threadId, "first question");
  yield* one.until(threadId, isIdle(1));
  return { one, two, threadId };
});

const isIdle =
  (runs: number) =>
  ({ runs: all }: OrchestrationV2ThreadProjection) =>
    all.length === runs && all.every(({ status }) => status === "completed");
const texts = ({ messages }: OrchestrationV2ThreadProjection) => messages.map(({ text }) => text);
const departedTo = ({ thread }: OrchestrationV2ThreadProjection) =>
  thread.handoff?.state === "departed" ? thread.handoff.threadId : null;

it.live("a thread moves with its session, works there, and comes back into its old copy", () =>
  Effect.gen(function* () {
    const { one, two, threadId } = yield* makeNodes();
    yield* one.moves.start({ threadId, environmentId: two.environmentId });
    const old = yield* one.until(threadId, (it) => departedTo(it) !== null);
    const there = departedTo(old)!;
    const moved = yield* two.until(there, isIdle(1));
    expect(texts(moved).slice(0, 2)).toEqual(["first question", "one: first question"]);
    expect([...two.sessions.values()]).toEqual(["|one"]);
    // The old copy never goes on by itself, nor when it is asked to.
    expect((yield* Effect.flip(one.say(threadId, "on the old copy"))).message).toContain("two");
    const rewind = one.threads.dispatch({
      type: "checkpoint.rollback",
      commandId: CommandId.make("rewind"),
      threadId,
      checkpointId: CheckpointId.make("any"),
      scopeId: CheckpointScopeId.make("any"),
      restoreFiles: false,
    });
    expect((yield* Effect.flip(rewind)).message).toContain("moved to two");

    yield* two.say(there, "second question");
    yield* two.until(there, isIdle(2));
    yield* one.moves.takeBack({ threadId });
    const home = yield* one.until(
      threadId,
      (it) => it.thread.handoff === undefined && isIdle(2)(it),
    );
    expect(texts(home).filter((text) => text.includes("question"))).toEqual([
      "first question",
      "one: first question",
      "second question",
      "two: second question",
    ]);
    expect([...one.sessions.values()]).toEqual(["|one|two"]);
    expect(departedTo(yield* two.projections.getThreadProjection(there))).toBe(threadId);
  }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
);

it.live("a move whose answer is lost neither starts a second copy nor goes on here", () =>
  Effect.gen(function* () {
    const { one, two, threadId } = yield* makeNodes({ sessionRefused: true });
    yield* one.moves.runMoves();
    yield* Ref.set(one.fault, "answer-lost");
    yield* one.moves.start({ threadId, environmentId: two.environmentId });
    const waits = yield* one.until(
      threadId,
      ({ thread }) => thread.handoff?.state === "departing" && thread.handoff.problem !== undefined,
    );
    expect(waits.runs).toHaveLength(1);
    expect((yield* Effect.flip(one.moves.cancel({ threadId }))).reason).toBe("refused");

    yield* Ref.set(one.fault, "none");
    yield* one.peerIsBack;
    const there = departedTo(yield* one.until(threadId, (it) => departedTo(it) !== null))!;
    const copy = yield* two.until(there, isIdle(1));
    expect((yield* two.threads.getShellSnapshot()).threads).toHaveLength(1);
    // Its session was refused there, so the first turn gets the conversation as text.
    expect(JSON.stringify(copy.turnItems)).toContain("OpenCode on two is older");
    expect((yield* Ref.get(two.turns))[0]?.text).toContain("one: first question");
  }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
);

it.live("a thread its user goes on with here is not sent any more", () =>
  Effect.gen(function* () {
    const takingBack = yield* Deferred.make<void>();
    const peerCame = yield* Deferred.make<void>();
    const { one, two, threadId } = yield* makeNodes({
      whileAbandoning: Deferred.succeed(takingBack, undefined).pipe(
        Effect.andThen(Deferred.await(peerCame)),
      ),
    });
    yield* one.moves.runMoves();
    yield* Ref.set(one.fault, "offline");
    yield* one.moves.start({ threadId, environmentId: two.environmentId });
    yield* one.until(
      threadId,
      ({ thread }) => thread.handoff?.state === "departing" && thread.handoff.problem !== undefined,
    );
    yield* Ref.set(one.fault, "none");
    const goesOn = yield* Effect.forkChild(
      // The first try can still be ending.
      one.moves.takeBack({ threadId, abandon: true }).pipe(Effect.eventually),
    );
    yield* Deferred.await(takingBack);
    yield* one.peerIsBack;
    // The retry that starts now finds the thread reserved, as a second click does.
    const again = yield* Effect.flip(one.moves.takeBack({ threadId, abandon: true }));
    expect(again.message).toContain("is being asked right now");
    yield* Deferred.succeed(peerCame, undefined);
    expect(yield* Fiber.join(goesOn)).toEqual({ handoff: null });
    yield* one.say(threadId, "goes on here");
    yield* one.until(threadId, isIdle(2));
    expect((yield* two.threads.getShellSnapshot()).threads).toHaveLength(0);
  }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
);

it.live("a move the other node refuses leaves the thread here", () =>
  Effect.gen(function* () {
    const { one, two, threadId } = yield* makeNodes();
    yield* Ref.set(one.fault, "refused");
    yield* one.moves.start({ threadId, environmentId: two.environmentId });
    const { thread } = yield* one.until(threadId, (it) => it.thread.handoff?.state === "failed");
    expect(thread.handoff).toMatchObject({ lastError: "two has no such project." });
    yield* one.say(threadId, "still here");
    yield* one.until(threadId, isIdle(2));
  }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
);
