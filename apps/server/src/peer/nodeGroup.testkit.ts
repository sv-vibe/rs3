import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as Effect from "effect/Effect";
import { constant } from "effect/Function";
import * as Layer from "effect/Layer";
import * as Stream from "effect/Stream";

import * as ServerConfig from "../config.ts";
import * as ProjectStore from "../orchestration-v2/ProjectStore.ts";
import * as RuntimeLayer from "../orchestration-v2/runtimeLayer.ts";
import * as SqlitePersistence from "../persistence/Sqlite.ts";
import * as ManagedProjectFolders from "../project/ManagedProjectFolders.ts";
import * as ProjectCloneTracker from "../project/ProjectCloneTracker.ts";
import * as ProjectEnrichmentService from "../project/ProjectEnrichmentService.ts";
import * as ProjectFaviconResolver from "../project/ProjectFaviconResolver.ts";
import * as RepositoryIdentityResolver from "../project/RepositoryIdentityResolver.ts";
import * as ServerSettings from "../serverSettings.ts";
import * as WorkspacePaths from "../workspace/WorkspacePaths.ts";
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

const outsideTest = Effect.die("Not part of what these tests cover.");
const notInTest = constant(outsideTest);

/** The projects of one node in memory, with real folders. Nothing is cloned and none is scratch. */
export const layerProjectNode = Layer.mergeAll(
  RuntimeLayer.layerProjectService,
  RuntimeLayer.layerEventInfrastructure,
  ProjectStore.layer,
).pipe(
  Layer.provideMerge(ProjectEnrichmentService.layer),
  Layer.provideMerge(WorkspacePaths.layer),
  Layer.provideMerge(
    Layer.mergeAll(
      Layer.succeed(RepositoryIdentityResolver.RepositoryIdentityResolver, {
        resolve: () => Effect.succeed(null),
      }),
      Layer.succeed(ProjectFaviconResolver.ProjectFaviconResolver, {
        invalidate: () => Effect.void,
        resolvePath: () => Effect.succeed(null),
      }),
      Layer.succeed(ManagedProjectFolders.ManagedProjectFolders, {
        namedProjectsRoot: "",
        scratchRoot: Effect.succeedNone,
        settledScratchRoot: Effect.succeedNone,
        ensureScratchProject: outsideTest,
        isScratchProject: () => Effect.succeed(false),
        folderForThread: notInTest,
        createNamedProject: notInTest,
      }),
      Layer.succeed(ProjectCloneTracker.ProjectCloneTracker, {
        start: notInTest,
        cancel: notInTest,
        retry: notInTest,
        discard: notInTest,
        get: () => Effect.succeed(null),
        stream: Stream.never,
      }),
    ),
  ),
  Layer.provideMerge(SqlitePersistence.layerMemory),
  Layer.provideMerge(ServerSettings.layerTest()),
  Layer.provide(ServerConfig.layerTest(process.cwd(), { prefix: "shared-projects-test-" })),
  Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
);
