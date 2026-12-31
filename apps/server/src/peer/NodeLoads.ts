import {
  LinkFailedError,
  type NodeLoad,
  type NodeLoadReading,
  type NodeLoadRequest,
  NodeLoadsReadError,
  type NodeLoadsReadInput,
  type OrchestratorMcpEnvironmentLink,
} from "@rs3/contracts";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import { constant } from "effect/Function";
import * as Layer from "effect/Layer";
import * as Stream from "effect/Stream";
import type * as Scope from "effect/Scope";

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

const MESSAGE = "This machine is in no node group.";

export const layer = Layer.succeed(
  NodeLoads,
  NodeLoads.of({
    read: () => Stream.fail(new NodeLoadsReadError({ reason: "no_group", message: MESSAGE })),
    own: constant(Effect.fail(new LinkFailedError({ message: MESSAGE }))),
    forAgent: Effect.succeed([]),
    start: constant(Effect.void),
  }),
);
