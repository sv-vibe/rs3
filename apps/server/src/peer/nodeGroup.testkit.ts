import * as Effect from "effect/Effect";
import { constant } from "effect/Function";
import * as Layer from "effect/Layer";
import * as Stream from "effect/Stream";

import * as ThreadHandoff from "./handoff/ThreadHandoff.ts";
import * as NodeGroup from "./NodeGroup.ts";
import * as NodeLoads from "./NodeLoads.ts";
import * as PeerForwarding from "./PeerForwarding.ts";
import * as RemoteDelegation from "./RemoteDelegation.ts";
import * as SharedProjects from "./SharedProjects.ts";

const outsideGroup = Effect.die("The node of this test is in no group.");
const unreachable = constant(outsideGroup);

/** What the rest of the server sees of a node in no group. Reaching for another node is a defect. */
export const layerNoNodeGroup = Layer.mergeAll(
  Layer.succeed(NodeGroup.NodeGroup, {
    state: Stream.never,
    joined: Effect.succeed(false),
    joinedChanges: Stream.succeed(false),
    peers: Effect.succeed([]),
    peerOnline: Stream.never,
    create: unreachable,
    checkNode: unreachable,
    addNode: unreachable,
    key: outsideGroup,
    authorize: unreachable,
    setAddress: unreachable,
    removeNode: unreachable,
    leave: outsideGroup,
    report: outsideGroup,
    receive: unreachable,
    start: constant(Effect.void),
  }),
  Layer.succeed(NodeLoads.NodeLoads, {
    read: constant(Stream.empty),
    own: unreachable,
    forAgent: outsideGroup,
    start: constant(Effect.void),
  }),
  Layer.succeed(PeerForwarding.PeerForwarding, {
    call: unreachable,
    readThread: unreachable,
    interruptThread: unreachable,
    waitForThread: unreachable,
    links: unreachable,
  }),
  Layer.succeed(RemoteDelegation.RemoteDelegation, {
    delegate: unreachable,
    followUp: unreachable,
    cancel: unreachable,
    runStatus: unreachable,
    start: constant(Effect.void),
  }),
  Layer.succeed(SharedProjects.SharedProjects, {
    findOnPeer: unreachable,
    projectOnPeer: unreachable,
    removeOnAllNodes: unreachable,
    receiveOffer: unreachable,
    receiveRemovals: unreachable,
    receiveFind: unreachable,
    start: constant(Effect.void),
  }),
  Layer.succeed(ThreadHandoff.ThreadHandoff, {
    options: unreachable,
    propose: unreachable,
    start: unreachable,
    cancel: unreachable,
    takeBack: unreachable,
    receiveFile: unreachable,
    receiveImport: unreachable,
    receiveStatus: unreachable,
    receiveGiveBack: unreachable,
    runMoves: constant(Effect.void),
  }),
);
