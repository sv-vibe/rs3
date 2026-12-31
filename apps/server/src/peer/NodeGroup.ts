import {
  type EnvironmentId,
  type LinkCaller,
  type LinkGroupReport,
  LinkRefusedError,
  type NodeGroup as NodeGroupDocument,
  type NodeGroupAddNodeInput,
  type NodeGroupAuthorizedNode,
  type NodeGroupCheckNodeInput,
  type NodeGroupCreateInput,
  NodeGroupError,
  type NodeGroupKey,
  type NodeGroupMember,
  type NodeGroupNodeCheck,
  type NodeGroupSetAddressInput,
  type NodeGroupState,
} from "@rs3/contracts";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import { constant } from "effect/Function";
import * as Layer from "effect/Layer";
import * as Stream from "effect/Stream";
import type * as Scope from "effect/Scope";

import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
import * as PeerLinks from "./PeerLinks.ts";

/**
 * The one group this node can be in. Every member holds the whole group in `node_group`; a change
 * raises its revision and goes to all members over their links, and to one that was offline when its
 * link comes up. On every new revision a node brings its SSH lines (`PeerSsh.syncMembers`) and its
 * links (`PeerLinks`) in step with the members, so each pair links by itself.
 */
export class NodeGroup extends Context.Service<
  NodeGroup,
  {
    /** The group with every member, its state and the failing pairs: now, then at every change. */
    readonly state: Stream.Stream<NodeGroupState, NodeGroupError>;
    /** Whether this node is in a group and links are on. From memory: `/mcp` asks per request. */
    readonly joined: Effect.Effect<boolean>;
    /** `joined` now, then whenever it changes. */
    readonly joinedChanges: Stream.Stream<boolean>;
    /** The other members, reachable or not. Empty without a group or while links are off. */
    readonly peers: Effect.Effect<ReadonlyArray<NodeGroupMember>>;
    /**
     * A member whose link came up, the first time or again after being away. Work that waited for it
     * goes on then.
     */
    readonly peerOnline: Stream.Stream<EnvironmentId>;

    readonly create: (input: NodeGroupCreateInput) => Effect.Effect<NodeGroupState, NodeGroupError>;
    readonly checkNode: (
      input: NodeGroupCheckNodeInput,
    ) => Effect.Effect<NodeGroupNodeCheck, NodeGroupError>;
    /** Lets this node in there, links it, and makes it a member. Undoes its own steps on failure. */
    readonly addNode: (
      input: NodeGroupAddNodeInput,
    ) => Effect.Effect<NodeGroupState, NodeGroupError>;
    /** This node's key, for an app to carry to a node that is to be added. */
    readonly key: Effect.Effect<NodeGroupKey, NodeGroupError>;
    /** On the node to be added: lets the key in. Refused while this node is in another group. */
    readonly authorize: (
      key: NodeGroupKey,
    ) => Effect.Effect<NodeGroupAuthorizedNode, NodeGroupError>;
    readonly setAddress: (
      input: NodeGroupSetAddressInput,
    ) => Effect.Effect<NodeGroupState, NodeGroupError>;
    /** The removed node drops the group when it hears of it; until then its links are refused. */
    readonly removeNode: (
      environmentId: EnvironmentId,
    ) => Effect.Effect<NodeGroupState, NodeGroupError>;
    /** Also clears what this node holds when no other member answers. */
    readonly leave: Effect.Effect<NodeGroupState, NodeGroupError>;

    /** Answers `GET /api/links/group`. */
    readonly report: Effect.Effect<LinkGroupReport>;
    /** Answers `PUT /api/links/group`: takes the group if it is newer than the one held. */
    readonly receive: (
      caller: LinkCaller["Service"],
      group: NodeGroupDocument,
    ) => Effect.Effect<LinkGroupReport, LinkRefusedError>;
    /** Keeps members, links and group in step for as long as the scope lives. */
    readonly start: () => Effect.Effect<void, never, Scope.Scope>;
  }
>()("rs3/peer/NodeGroup") {}

const make = Effect.gen(function* () {
  const links = yield* PeerLinks.PeerLinks;
  const environment = yield* ServerEnvironment.ServerEnvironment;
  const reason = links.disabled ?? "Node groups are not available yet.";
  const unavailable = Effect.fail(new NodeGroupError({ reason: "unavailable", message: reason }));
  return NodeGroup.of({
    state: Stream.fromEffect(
      Effect.map(environment.getEnvironmentId, (environmentId) => ({
        environmentId,
        unavailable: reason,
        group: null,
      })),
    ),
    joined: Effect.succeed(false),
    joinedChanges: Stream.succeed(false),
    peers: Effect.succeed([]),
    peerOnline: Stream.empty,
    create: constant(unavailable),
    checkNode: constant(unavailable),
    addNode: constant(unavailable),
    key: unavailable,
    authorize: constant(unavailable),
    setAddress: constant(unavailable),
    removeNode: constant(unavailable),
    leave: unavailable,
    report: Effect.succeed({ group: null, links: [] }),
    receive: constant(Effect.fail(new LinkRefusedError({ message: reason }))),
    start: constant(Effect.void),
  });
});

export const layer = Layer.effect(NodeGroup, make);
