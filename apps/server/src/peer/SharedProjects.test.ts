import { assert, it } from "@effect/vitest";
import * as NodeServices from "@effect/platform-node/NodeServices";
import {
  CommandId,
  EnvironmentId,
  type LinkFailedError,
  type NodeGroupMember,
  PeerLinkError,
  ProjectId,
  type SharedProjectOffer,
  type SharedProjectRemovals,
} from "@rs3/contracts";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Stream from "effect/Stream";

import * as ProjectStore from "../orchestration-v2/ProjectStore.ts";
import * as OrchestrationEventStore from "../persistence/OrchestrationEventStore.ts";
import * as ProjectService from "../project/ProjectService.ts";
import * as NodeGroup from "./NodeGroup.ts";
import { layerNoNodeGroup, layerProjectNode } from "./nodeGroup.testkit.ts";
import * as PeerLinks from "./PeerLinks.ts";
import { pathsOnNfs, placeOnNfs } from "./SharedFolders.ts";
import * as SharedProjects from "./SharedProjects.ts";

/** Nodes on one machine, so they all see every folder at the same path. */
const makeNodes = Effect.fn(function* (names: ReadonlyArray<string>) {
  const ids = names.map((name) => EnvironmentId.make(name));
  // The nodes that reach each other now; no parts, no node reaches another.
  let parts: ReadonlyArray<ReadonlyArray<string>> = [names];
  const isApart = (left: string, right: string) =>
    !parts.some((part) => part.includes(left) && part.includes(right));
  const nodes = new Map<EnvironmentId, SharedProjects.SharedProjects["Service"]>();

  const makeNode = Effect.fnUntraced(function* (self: EnvironmentId) {
    const online = yield* Queue.unbounded<EnvironmentId>();
    const call: PeerLinks.PeerLinks["Service"]["call"] = (environmentId, use) => {
      const peer = nodes.get(environmentId)!;
      return isApart(self, environmentId)
        ? Effect.fail(new PeerLinkError({ reason: "unreachable", message: "Away." }))
        : use({
            projects: {
              offer: ({ payload }: { payload: SharedProjectOffer }) => peer.receiveOffer(payload),
              remove: ({ payload }: { payload: SharedProjectRemovals }) =>
                peer.receiveRemovals(payload),
            },
          } as never).pipe(Effect.mapError((error) => error as unknown as LinkFailedError));
    };
    const layer = SharedProjects.layer.pipe(
      // Shared projects reach other nodes through this one method.
      Layer.provide(
        Layer.succeed(PeerLinks.PeerLinks, {
          call,
        } as unknown as PeerLinks.PeerLinks["Service"]),
      ),
      Layer.provide(
        Layer.effect(
          NodeGroup.NodeGroup,
          Effect.map(NodeGroup.NodeGroup, (group) => ({
            ...group,
            peers: Effect.succeed(
              ids
                .filter((id) => id !== self)
                .map((environmentId) => ({ environmentId }) as NodeGroupMember),
            ),
            peerOnline: Stream.fromQueue(online),
          })),
        ).pipe(Layer.provide(layerNoNodeGroup)),
      ),
      Layer.provideMerge(layerProjectNode),
    );
    const context = yield* Layer.build(Layer.fresh(layer));
    const shared = Context.get(context, SharedProjects.SharedProjects);
    const projects = Context.get(context, ProjectService.ProjectService);
    const store = Context.get(context, ProjectStore.ProjectStoreV2);
    const events = Context.get(context, OrchestrationEventStore.OrchestrationEventStore);
    nodes.set(self, shared);
    yield* shared.start();
    return {
      shared,
      meets: (peer: EnvironmentId) => Queue.offer(online, peer),
      add: (workspaceRoot: string, id = "project") =>
        projects.create({
          commandId: CommandId.make(`add-${id}-${self}`),
          projectId: ProjectId.make(`${id}-${self}`),
          title: "Demo",
          workspaceRoot,
        }),
      remove: (projectId: ProjectId) =>
        projects.delete({ commandId: CommandId.make(`remove-${projectId}`), projectId }),
      list: store.list(),
      events: events.streamApplicationEvents(),
      /** The node's projects as soon as they meet `done`, looked at after each project event. */
      until: (done: (rows: ReadonlyArray<ProjectStore.ProjectRow>) => boolean) =>
        events.streamApplicationEvents().pipe(
          Stream.mapEffect(() => store.list()),
          Stream.filter(done),
          Stream.runHead,
          Effect.map(Option.getOrThrow),
        ),
    };
  });
  const [a, b, c, d] = yield* Effect.forEach(ids, makeNode);
  return {
    a: a!,
    b: b!,
    c: c!,
    d: d!,
    ids,
    connect: (...next: typeof parts) => {
      parts = next;
    },
  };
});

/** Waits until the project of every node carries the same id. */
const agree = (
  ...nodes: ReadonlyArray<{
    readonly list: ReturnType<ProjectStore.ProjectStoreV2["Service"]["list"]>;
    readonly events: ReturnType<
      OrchestrationEventStore.OrchestrationEventStore["Service"]["streamApplicationEvents"]
    >;
  }>
) =>
  Stream.mergeAll(
    nodes.map(({ events }) => events),
    { concurrency: "unbounded" },
  ).pipe(
    Stream.mapEffect(() => Effect.forEach(nodes, ({ list }) => list)),
    Stream.filter(
      (lists) => lists.every(isShared) && new Set(lists.map(([row]) => row!.sharedId)).size === 1,
    ),
    Stream.runHead,
  );

const isShared = (rows: ReadonlyArray<ProjectStore.ProjectRow>) => rows[0]?.sharedId != null;

it.layer(NodeServices.layer)("SharedProjects", (it) => {
  it.effect("a new project appears on every node under one id, and leaves no file behind", () =>
    Effect.gen(function* () {
      const fileSystem = yield* FileSystem.FileSystem;
      const folder = yield* fileSystem.makeTempDirectoryScoped();
      yield* fileSystem.makeDirectory(`${folder}/.git`);
      const { a, b, c } = yield* makeNodes(["a", "b", "c"]);

      yield* a.add(folder);
      const copies = [yield* a.until(isShared), yield* b.until(isShared), yield* c.until(isShared)];

      assert.deepEqual(
        copies.map((rows) => rows.map((row) => [row.workspaceRoot, row.title])),
        [[[folder, "Demo"]], [[folder, "Demo"]], [[folder, "Demo"]]],
      );
      assert.strictEqual(new Set(copies.map(([row]) => row!.sharedId)).size, 1);
      yield* a.shared.projectOnPeer(EnvironmentId.make("b"), ProjectId.make("project-a"));
      assert.deepEqual(yield* fileSystem.readDirectory(`${folder}/.git`), []);
    }),
  );

  it.effect("two groups of copies that meet end with one id on every node", () =>
    Effect.gen(function* () {
      const fileSystem = yield* FileSystem.FileSystem;
      const folder = yield* fileSystem.makeTempDirectoryScoped();
      const { a, b, c, d, ids, connect } = yield* makeNodes(["a", "b", "c", "d"]);
      connect();
      for (const node of [a, b, c, d]) yield* node.add(folder);
      connect(["a", "b"], ["c", "d"]);
      yield* a.meets(ids[1]!);
      yield* c.meets(ids[3]!);
      yield* agree(a, b);
      yield* agree(c, d);

      // Only B and C meet; A and D hear of the new id from them.
      connect(["a", "b", "c", "d"]);
      yield* b.meets(ids[2]!);
      yield* agree(a, b, c, d);
    }),
  );

  it.effect("a copy removed on one node stays away, until it is added there again", () =>
    Effect.gen(function* () {
      const fileSystem = yield* FileSystem.FileSystem;
      const folder = yield* fileSystem.makeTempDirectoryScoped();
      const { a, b, ids } = yield* makeNodes(["a", "b"]);
      const project = yield* a.add(folder);
      const [copy] = yield* b.until(isShared);

      yield* b.remove(copy!.projectId);
      assert.isTrue(Option.isNone(yield* a.shared.projectOnPeer(ids[1]!, project.id)));
      assert.deepEqual(yield* b.list, []);
      assert.strictEqual((yield* a.list).length, 1);

      // The same folder under an id that B has not seen.
      yield* a.remove(project.id);
      const anew = yield* a.add(folder, "anew");
      assert.isTrue(Option.isNone(yield* a.shared.projectOnPeer(ids[1]!, anew.id)));
      assert.deepEqual(yield* b.list, []);

      yield* b.add(folder, "again");
      const [again] = yield* b.until((rows) => isShared(rows) && rows[0]!.projectId === "again-b");
      assert.deepEqual(
        yield* a.shared.projectOnPeer(ids[1]!, anew.id),
        Option.some(again!.projectId),
      );
    }),
  );

  it.effect("removing on all nodes reaches one that was away, which does not bring it back", () =>
    Effect.gen(function* () {
      const fileSystem = yield* FileSystem.FileSystem;
      const folder = yield* fileSystem.makeTempDirectoryScoped();
      const { a, b, c, ids, connect } = yield* makeNodes(["a", "b", "c"]);
      const project = yield* a.add(folder);
      yield* b.until(isShared);
      const [last] = yield* c.until(isShared);
      const [{ sharedId } = { sharedId: null }] = yield* a.until(isShared);

      connect(["a", "b"]);
      yield* a.remove(project.id);
      yield* a.shared.removeOnAllNodes(sharedId!);
      yield* b.until((rows) => rows.length === 0);

      // C returns while A is away, and offers its copy before it hears of the removal.
      connect(["b", "c"]);
      assert.isTrue(Option.isNone(yield* c.shared.projectOnPeer(ids[1]!, last!.projectId)));
      yield* b.meets(ids[2]!);
      yield* c.until((rows) => rows.length === 0);
      assert.deepEqual(yield* b.list, []);
      assert.isTrue(yield* fileSystem.exists(folder));
    }),
  );
});

it("a folder on NFS is looked for where the server has it, and below every NFS mount", () => {
  const mounts = [
    "22 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw",
    "40 22 0:52 / /data rw,relatime shared:9 - nfs4 10.0.0.1:/share rw,vers=4.2",
    "41 40 8:2 / /data/local rw,relatime - xfs /dev/sdb1 rw",
    "42 22 0:53 / /mnt/my\\040team rw,relatime shared:10 - nfs4 files:/share/team rw,vers=4.1",
  ].join("\n");
  const [whole, part] = [
    { belowMount: "team/proj", onServer: "/share/team/proj" },
    { belowMount: "proj", onServer: "/share/team/proj" },
  ];
  assert.deepEqual(placeOnNfs(mounts, "/data/team/proj"), whole);
  assert.deepEqual(placeOnNfs(mounts, "/mnt/my team/proj"), part);
  assert.deepEqual(placeOnNfs(mounts, "/data"), { belowMount: "", onServer: "/share" });
  assert.deepEqual(placeOnNfs(mounts, "/data/local/proj"), { belowMount: null });
  assert.deepEqual(placeOnNfs(mounts, "/database/proj"), { belowMount: null });
  const places = ["/data/team/proj", "/mnt/my team/proj"];
  assert.deepEqual(pathsOnNfs(mounts, whole).slice(0, 2), places);
  assert.deepEqual(pathsOnNfs(mounts, part).slice(0, 2), places);
  assert.deepEqual(pathsOnNfs(mounts, { belowMount: "", onServer: "/share/team" }), [
    "/data/team",
    "/mnt/my team",
    "/data",
  ]);
  assert.deepEqual(pathsOnNfs(mounts, { belowMount: "", onServer: "/shared" }), [
    "/data",
    "/mnt/my team",
  ]);
  assert.deepEqual(pathsOnNfs(mounts, { belowMount: null }), []);
});
