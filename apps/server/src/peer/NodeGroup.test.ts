import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import { assert, it } from "@effect/vitest";
import {
  EnvironmentId,
  type LinkFailedError,
  LinkUnauthorizedError,
  type NodeGroup as NodeGroupDocument,
  type NodeGroupError,
  type PeerLink,
  PeerLinkError,
  type PeerLinkState,
  type SshPublicKey,
} from "@rs3/contracts";
import * as HostProcess from "@rs3/shared/HostProcess";
import * as Context from "effect/Context";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as PubSub from "effect/PubSub";
import * as Scope from "effect/Scope";
import * as Stream from "effect/Stream";
import * as TestClock from "effect/testing/TestClock";

import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
import * as SqlitePersistence from "../persistence/Sqlite.ts";
import * as NodeGroup from "./NodeGroup.ts";
import * as PeerLinks from "./PeerLinks.ts";
import * as PeerSsh from "./PeerSsh.ts";

type Groups = NodeGroup.NodeGroup["Service"];
interface Machine {
  readonly id: EnvironmentId;
  label: string;
  /** Who `authorized_keys` lets in. It outlives the server. */
  readonly lets: Set<EnvironmentId>;
  readonly links: Map<EnvironmentId, PeerLinks.PeerLinkNode>;
  readonly kept: Map<EnvironmentId, PeerLinks.PeerLinkNode>;
  readonly changed: PubSub.PubSub<PeerLinkState>;
  admitted: NodeGroupDocument | null;
  /** The server, while it runs. */
  groups: Groups | undefined;
}

const publicKey = (id: string) => `ssh-ed25519 ${id}` as SshPublicKey;
const notInTest = Effect.die("Not part of what these tests cover.");

/** Runs the checks of the group service until all of `done` came true. */
const until = (...done: ReadonlyArray<Effect.Effect<unknown, NodeGroupError>>) =>
  Effect.gen(function* () {
    const waiting = yield* Effect.forkChild(Effect.all(done, { concurrency: "unbounded" }));
    yield* TestClock.adjust("2 minutes");
    yield* Fiber.join(waiting);
  });

/** Machines with a real group service each. SSH and links are in memory and work while both ends run. */
const makeLab = Effect.gen(function* () {
  const machines = new Map<EnvironmentId, Machine>();
  const now = yield* DateTime.now;

  const failure = (from: Machine, to: EnvironmentId) => {
    const peer = machines.get(to)!;
    if (peer.groups === undefined) return "ssh_unreachable" as const;
    return peer.lets.has(from.id) ? undefined : ("ssh_auth" as const);
  };
  const stateOf = (from: Machine, to: PeerLinks.PeerLinkNode): PeerLinkState => {
    const reason = failure(from, to.environmentId);
    return {
      environmentId: to.environmentId,
      address: to.address,
      status: reason === undefined ? "connected" : "failed",
      failure: reason === undefined ? null : { reason, message: "Away." },
      since: now,
    };
  };

  const layerLinks = (self: Machine) =>
    Layer.succeed(PeerLinks.PeerLinks, {
      disabled: undefined,
      link: (node: PeerLinks.PeerLinkNode) =>
        Effect.suspend(() => {
          self.links.set(node.environmentId, node);
          self.kept.set(node.environmentId, node);
          return PubSub.publish(self.changed, stateOf(self, node));
        }).pipe(Effect.andThen(Effect.sleep("1 second"))),
      unlink: (id: EnvironmentId) =>
        Effect.sync(() => {
          self.kept.delete(id);
          self.links.delete(id);
        }),
      keep: (nodes: ReadonlyArray<PeerLinks.PeerLinkNode>) =>
        Effect.sync(() => {
          self.kept.clear();
          for (const node of nodes) {
            self.kept.set(node.environmentId, node);
            if (failure(self, node.environmentId) === undefined) {
              self.links.set(node.environmentId, node);
            }
          }
        }),
      stored: Effect.sync(() => [...self.links.values()] as unknown as ReadonlyArray<PeerLink>),
      admit: (group: NodeGroupDocument | null) =>
        Effect.sync(() => {
          self.admitted = group;
        }),
      revokeCaller: () => Effect.void,
      states: Effect.sync(() => [...self.kept.values()].map((node) => stateOf(self, node))),
      changes: Stream.fromPubSub(self.changed),
      call: (id: EnvironmentId, use: (client: never) => Effect.Effect<unknown, LinkFailedError>) =>
        Effect.gen(function* () {
          const reason = self.kept.has(id) ? failure(self, id) : "unknown_link";
          if (reason !== undefined) return yield* new PeerLinkError({ reason, message: "Away." });
          const peer = machines.get(id)!;
          const caller = { environmentId: self.id, sessionId: "session", label: self.label };
          const { admitted } = peer;
          if (admitted?.members.every((member) => member.environmentId !== self.id) === true) {
            return yield* new LinkUnauthorizedError({ reason: "not_in_group", message: "Out." });
          }
          return yield* use({
            group: {
              read: () => peer.groups!.report,
              update: (input: { payload: NodeGroupDocument; query: { adding?: "yes" } }) =>
                peer.groups!.receive(caller, input.payload, {
                  adding: input.query.adding === "yes",
                }),
            },
          } as never);
        }),
    } as unknown as PeerLinks.PeerLinks["Service"]);

  const layerSsh = (self: Machine) =>
    Layer.succeed(PeerSsh.PeerSsh, {
      publicKey: Effect.succeed(publicKey(self.id)),
      hostKeys: Effect.succeed([publicKey(`host${self.id}`)]),
      username: "dev",
      enrol: ({ address }) => {
        const peer = machines.get(EnvironmentId.make(address.split("@").at(-1)!))!;
        return Effect.sync(() => {
          const added = !peer.lets.has(self.id);
          peer.lets.add(self.id);
          return {
            environmentId: peer.id,
            label: peer.label,
            username: "dev",
            hostKeys: [publicKey(`host${peer.id}`)],
            added,
          };
        });
      },
      withdraw: ({ environmentId }) =>
        Effect.sync(() => {
          machines.get(environmentId)!.lets.delete(self.id);
        }),
      authorize: (key) =>
        Effect.sync(() => {
          self.lets.add(key.environmentId);
        }),
      deauthorize: (key) =>
        Effect.sync(() => {
          self.lets.delete(key.environmentId);
        }),
      syncMembers: (_id, members) =>
        Effect.sync(() => {
          self.lets.clear();
          for (const { environmentId } of members) self.lets.add(environmentId);
        }),
      ownHostSeenFrom: () => Effect.undefined,
      resolveAddress: (address) =>
        Effect.succeed({ username: "dev", host: address.split("@").at(-1)!, port: null }),
      trust: () => Effect.void,
      inspect: () => notInTest,
      authorizedLine: () => ({ line: "", command: "" }),
      tunnel: () => notInTest,
      awaitClosed: () => notInTest,
      close: () => notInTest,
      pairingCode: () => notInTest,
    });

  return Effect.fn(function* (name: string) {
    const id = EnvironmentId.make(name);
    const self: Machine = {
      id,
      label: name,
      lets: new Set(),
      links: new Map(),
      kept: new Map(),
      changed: yield* PubSub.unbounded<PeerLinkState>(),
      admitted: null,
      groups: undefined,
    };
    machines.set(id, self);
    const database = yield* Layer.build(Layer.fresh(SqlitePersistence.layerMemory));
    let running: Scope.Closeable | undefined;
    const groups = () => self.groups!;
    /** The links of the others notice that this one came or went. */
    const notice = Effect.suspend(() =>
      Effect.forEach(
        [...machines.values()].filter((other) => other.kept.has(id)),
        (other) => PubSub.publish(other.changed, stateOf(other, other.kept.get(id)!)),
        { discard: true },
      ),
    );
    const on = Effect.gen(function* () {
      running = yield* Scope.make();
      const layer = NodeGroup.layer.pipe(
        Layer.provide([
          layerLinks(self),
          layerSsh(self),
          NodeCrypto.layer,
          Layer.succeed(HostProcess.Platform, "linux"),
          Layer.succeed(HostProcess.Hostname, name),
          Layer.succeed(ServerEnvironment.ServerEnvironment, {
            getEnvironmentId: Effect.succeed(id),
            getDescriptor: Effect.sync(
              () => ({ label: self.label }) as never,
            ) as ServerEnvironment.ServerEnvironment["Service"]["getDescriptor"],
          }),
        ]),
        Layer.provide(Layer.succeedContext(database)),
      );
      const context = yield* Layer.build(Layer.fresh(layer)).pipe(Scope.provide(running));
      self.groups = Context.get(context, NodeGroup.NodeGroup);
      yield* self.groups.start().pipe(Scope.provide(running));
      yield* notice;
    });
    yield* on;
    return {
      id,
      groups,
      on,
      off: Effect.suspend(() => {
        self.groups = undefined;
        return Effect.andThen(Scope.close(running!, Exit.void), notice);
      }),
      rename: (label: string) =>
        Effect.sync(() => {
          self.label = label;
        }),
      lets: () => [...self.lets].toSorted(),
      add: (other: string) =>
        until(
          Effect.suspend(() =>
            groups().addNode({
              address: other,
              enrolment: { type: "ssh", hostKey: publicKey(`host${other}`) },
            }),
          ),
        ),
      /** The labels of the members as soon as they are these. */
      sees: (...labels: ReadonlyArray<string>) =>
        Stream.unwrap(Effect.sync(() => groups().state)).pipe(
          Stream.filter(
            ({ group }) =>
              (group?.members ?? [])
                .map((member) => member.label)
                .toSorted()
                .join() === labels.join(),
          ),
          Stream.runHead,
        ),
    };
  });
});

it.effect("a node that was away hears who left, and does not bring that one back", () =>
  Effect.gen(function* () {
    const machine = yield* makeLab;
    const [a, b, c] = [yield* machine("a"), yield* machine("b"), yield* machine("c")];
    yield* a.groups().create({ name: "Lab" });
    yield* a.add("b");
    yield* a.add("c");
    yield* until(a.sees("a", "b", "c"), b.sees("a", "b", "c"), c.sees("a", "b", "c"));

    yield* a.off;
    const old = (yield* b.groups().report).group!;
    yield* c.groups().leave;
    yield* until(b.sees("a", "b"));
    assert.deepEqual([b.lets(), c.lets()], [["a", "b"], []]);

    const refused = yield* c
      .groups()
      .receive({ environmentId: a.id, sessionId: "session", label: "a" }, old, { adding: false })
      .pipe(Effect.flip);
    assert.strictEqual(refused._tag, "LinkRefusedError");

    yield* a.on;
    yield* until(a.sees("a", "b"));
    assert.deepEqual([a.lets(), c.lets()], [["a", "b"], []]);

    yield* a.add("c");
    yield* until(a.sees("a", "b", "c"), b.sees("a", "b", "c"), c.sees("a", "b", "c"));
  }).pipe(Effect.scoped),
);

it.effect("a node removed while it was off drops the group when it is back", () =>
  Effect.gen(function* () {
    const machine = yield* makeLab;
    const [a, b, c] = [yield* machine("a"), yield* machine("b"), yield* machine("c")];
    yield* a.groups().create({ name: "Lab" });
    yield* a.add("b");
    yield* a.add("c");
    yield* until(b.sees("a", "b", "c"), c.sees("a", "b", "c"));

    yield* c.off;
    yield* a.groups().removeNode(c.id);
    yield* until(a.sees("a", "b"), b.sees("a", "b"));
    assert.deepEqual(
      [a.lets(), b.lets()],
      [
        ["a", "b"],
        ["a", "b"],
      ],
    );

    yield* c.on;
    yield* until(c.sees());
    assert.deepEqual(c.lets(), []);
    assert.isFalse(yield* c.groups().joined);
  }).pipe(Effect.scoped),
);

it.effect("changes made apart at one revision all count, also a new name found at start", () =>
  Effect.gen(function* () {
    const machine = yield* makeLab;
    const [a, b, c] = [yield* machine("a"), yield* machine("b"), yield* machine("c")];
    yield* machine("d");
    const e = yield* machine("e");
    yield* a.groups().create({ name: "Lab" });
    yield* a.add("b");
    yield* a.add("c");
    yield* a.add("d");
    yield* until(b.sees("a", "b", "c", "d"), c.sees("a", "b", "c", "d"));

    // Each side makes one change: C, whose ID is the greater one, removes D; A adds E.
    yield* a.off;
    yield* b.off;
    yield* c.groups().removeNode(EnvironmentId.make("d"));
    yield* c.off;
    yield* a.on;
    yield* b.on;
    yield* a.add("e");
    yield* c.rename("new");
    yield* c.on;
    const all = ["a", "b", "e", "new"];
    yield* until(a.sees(...all), b.sees(...all), c.sees(...all), e.sees(...all));
    assert.deepEqual(a.lets(), ["a", "b", "c", "e"]);
  }).pipe(Effect.scoped),
);
