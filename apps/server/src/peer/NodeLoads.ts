import {
  type EnvironmentId,
  LinkFailedError,
  NODE_LOAD_INTERVAL_MS,
  type NodeLoad,
  type NodeLoadReading,
  type NodeLoadRequest,
  NodeLoadsReadError,
  type NodeLoadsReadInput,
  type OrchestratorMcpEnvironmentLink,
  type OrchestratorMcpNodeLoad,
  PeerLinkError,
} from "@rs3/contracts";
import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import { constant } from "effect/Function";
import * as Latch from "effect/Latch";
import * as Layer from "effect/Layer";
import * as Ref from "effect/Ref";
import * as Schedule from "effect/Schedule";
import type * as Scope from "effect/Scope";
import * as Stream from "effect/Stream";

import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
import * as ProjectionStoreV2 from "../orchestration-v2/ProjectionStore.ts";
import * as HostGpus from "../resourceTelemetry/HostGpus.ts";
import * as HostResources from "../resourceTelemetry/HostResources.ts";
import { forkParked } from "../serverActivation.ts";
import * as LoadHistory from "./loadHistory.ts";
import * as NodeGroup from "./NodeGroup.ts";
import * as PeerLinks from "./PeerLinks.ts";

/**
 * Samples this node's CPU, memory and GPUs while it is in a group, keeps an hour of it in memory,
 * and reads the other nodes' over their links when someone asks. It reports facts: it never calls a
 * GPU free and reserves nothing. GPU users are names, never command lines.
 */
export class NodeLoads extends Context.Service<
  NodeLoads,
  {
    /**
     * This node and the asked peers, each as it answers. A peer gets 3 seconds and one that does not
     * answer is an item too, so the stream always ends.
     */
    readonly read: (
      input: NodeLoadsReadInput,
    ) => Stream.Stream<NodeLoadReading, NodeLoadsReadError>;
    /** This node's own load. Answers `POST /api/links/load`. */
    readonly own: (request: NodeLoadRequest) => Effect.Effect<NodeLoad, LinkFailedError>;
    /** Every node with its load in the shape agents read, for `rs3_environment_links`. */
    readonly forAgent: Effect.Effect<ReadonlyArray<OrchestratorMcpEnvironmentLink>>;
    /** Samples while this node is in a group. */
    readonly start: () => Effect.Effect<void, never, Scope.Scope>;
  }
>()("rs3/peer/NodeLoads") {}

const PEER_TIMEOUT = "3 seconds";
// Shorter than a peer waits, so it hears why there is no answer.
const FIRST_SAMPLE_TIMEOUT = "2 seconds";

const gigabytes = (bytes: number) => Math.round((bytes / 1024 ** 3) * 10) / 10;
const orNull = (bytes: number | null) => (bytes === null ? null : gigabytes(bytes));

function agentLoad({ now, nowAgeMs, runningThreads, average }: NodeLoad): OrchestratorMcpNodeLoad {
  return {
    ageSeconds: Math.round(nowAgeMs / 1_000),
    averageMinutes: average.minutes,
    cpuCount: now.cpuCount,
    cpuPercent: now.cpuUtilization === null ? null : LoadHistory.percent(now.cpuUtilization),
    cpuPercentAverage: average.cpu,
    memoryUsedGb: gigabytes(now.totalMemoryBytes - now.availableMemoryBytes),
    memoryTotalGb: gigabytes(now.totalMemoryBytes),
    runningThreads,
    gpus: (now.gpus ?? []).map((gpu, position) => ({
      index: gpu.index,
      model: gpu.name,
      percent: gpu.utilization === null ? null : LoadHistory.percent(gpu.utilization),
      percentAverage: average.gpus[position] ?? null,
      memoryUsedGb: orNull(gpu.usedMemoryBytes),
      memoryTotalGb: orNull(gpu.totalMemoryBytes),
      users: gpu.users.map(({ name }) => name),
    })),
  };
}

// Steps of the wall clock must not move the samples.
const monotonicMs = Effect.map(Clock.monotonicTimeNanos, (nanos) => Number(nanos / 1_000_000n));

const make = Effect.gen(function* () {
  const group = yield* NodeGroup.NodeGroup;
  const links = yield* PeerLinks.PeerLinks;
  const environment = yield* ServerEnvironment.ServerEnvironment;
  const resources = yield* HostResources.HostResources;
  const hostGpus = yield* HostGpus.HostGpus;
  const projections = yield* ProjectionStoreV2.ProjectionStoreV2;
  const environmentId = yield* environment.getEnvironmentId;
  const history = yield* Ref.make<LoadHistory.LoadHistory | undefined>(undefined);
  const sampled = yield* Latch.make();
  // A cursor from an earlier process, or from before this node left a group, must match nothing.
  const started = yield* Ref.make(yield* Clock.currentTimeMillis);

  // Untraced: it runs every 15 seconds for as long as this node is in a group.
  const sample = Effect.gen(function* () {
    const at = yield* monotonicMs;
    const [snapshot, gpus] = yield* Effect.all([resources.read, hostGpus.read], {
      concurrency: "unbounded",
    });
    yield* Ref.update(history, (previous) =>
      LoadHistory.append(previous, gpus === undefined ? snapshot : { ...snapshot, gpus }, at),
    );
    yield* sampled.open;
  });

  const forget = Effect.gen(function* () {
    yield* sampled.close;
    yield* Ref.set(history, undefined);
    yield* Ref.update(started, (last) => last + 1);
  });

  const own: NodeLoads["Service"]["own"] = Effect.fn("NodeLoads.own")(function* (request) {
    yield* sampled.await.pipe(Effect.timeoutOption(FIRST_SAMPLE_TIMEOUT));
    const kept = yield* Ref.get(history);
    if (kept === undefined) {
      return yield* new LinkFailedError({
        message: "This machine has not measured its load yet. Try again in a few seconds.",
      });
    }
    const runningThreads = yield* projections.countRunningThreads().pipe(
      Effect.tapError((error) => Effect.logWarning("Could not count the running threads.", error)),
      Effect.mapError(
        () => new LinkFailedError({ message: "This machine could not read its threads." }),
      ),
    );
    const era = yield* Ref.get(started);
    return {
      ...LoadHistory.answer(kept, request, `${era}`, yield* monotonicMs),
      runningThreads,
    };
  });

  const ofPeer = (peer: EnvironmentId, request: NodeLoadRequest) =>
    links
      .call(peer, (client) => client.load.read({ headers: {}, payload: request }))
      .pipe(
        Effect.timeoutOrElse({
          duration: PEER_TIMEOUT,
          orElse: () =>
            Effect.fail(
              new PeerLinkError({
                reason: "unreachable",
                message: "It did not answer within 3 seconds.",
              }),
            ),
        }),
      );

  const readNode = (
    node: { readonly environmentId: EnvironmentId; readonly label: string },
    input: NodeLoadsReadInput,
  ) => {
    const after = input.after[node.environmentId];
    const request: NodeLoadRequest = {
      history: input.history,
      ...(after === undefined ? {} : { after }),
    };
    const unreachable = (reason: PeerLinkError["reason"], message: string) =>
      Effect.succeed({ status: "unreachable", reason, message } as const);
    return (
      node.environmentId === environmentId ? own(request) : ofPeer(node.environmentId, request)
    ).pipe(
      Effect.map((load) => ({ status: "ok", load }) as const),
      Effect.catchTags({
        PeerLinkError: ({ reason, message }) => unreachable(reason, message),
        LinkRefusedError: ({ message }) => unreachable("rejected", message),
        LinkFailedError: ({ message }) => unreachable("unreachable", message),
      }),
    );
  };

  const nodes = Effect.gen(function* () {
    const { label } = yield* environment.getDescriptor;
    return [{ environmentId, label }, ...(yield* group.peers)];
  });

  const read: NodeLoads["Service"]["read"] = (input) =>
    Stream.unwrap(
      Effect.gen(function* () {
        if (!(yield* group.joined)) {
          return Stream.fail(
            new NodeLoadsReadError({
              reason: "no_group",
              message: "This machine is in no node group.",
            }),
          );
        }
        const asked = (yield* nodes).filter(
          (node) => input.environmentIds?.includes(node.environmentId) ?? true,
        );
        return Stream.fromIterable(asked).pipe(
          Stream.mapEffect(
            (node) =>
              Effect.map(readNode(node, input), (result): NodeLoadReading => ({
                environmentId: node.environmentId,
                label: node.label,
                nodeCount: asked.length,
                result,
              })),
            { concurrency: "unbounded", unordered: true },
          ),
        );
      }),
    );

  const forAgent = Effect.gen(function* () {
    if (!(yield* group.joined)) return [];
    return yield* Effect.forEach(
      yield* nodes,
      (node) =>
        Effect.map(
          readNode(node, { history: false, after: {} }),
          (result): OrchestratorMcpEnvironmentLink => ({
            environmentId: node.environmentId,
            label: node.label,
            status:
              node.environmentId === environmentId
                ? "here"
                : result.status === "ok"
                  ? "reachable"
                  : "unreachable",
            ...(result.status === "ok" ? {} : { problem: result.message }),
            load: result.status === "ok" ? agentLoad(result.load) : null,
          }),
        ),
      { concurrency: "unbounded" },
    );
  }).pipe(Effect.withSpan("NodeLoads.forAgent"));

  const sampling = group.joinedChanges.pipe(
    Stream.changes,
    Stream.switchMap((joined) =>
      joined
        ? Stream.fromEffect(
            sample.pipe(
              Effect.repeat(Schedule.fixed(NODE_LOAD_INTERVAL_MS)),
              Effect.ensuring(forget),
            ),
          )
        : Stream.empty,
    ),
    Stream.runDrain,
    forkParked,
  );

  return NodeLoads.of({ read, own, forAgent, start: constant(sampling) });
});

export const layer = Layer.effect(NodeLoads, make).pipe(Layer.provide(HostGpus.layer));
