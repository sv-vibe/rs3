import {
  type EnvironmentId,
  type LinkCaller,
  LinkFailedError,
  type LinkGroupReport,
  LinkRefusedError,
  NodeGroup as NodeGroupDocument,
  type NodeGroupAddNodeInput,
  type NodeGroupAuthorizedNode,
  type NodeGroupCheckNodeInput,
  type NodeGroupCreateInput,
  NodeGroupError,
  NodeGroupId,
  type NodeGroupKey,
  type NodeGroupMember,
  type NodeGroupMemberState,
  type NodeGroupNodeCheck,
  type NodeGroupPairState,
  type NodeGroupSelf,
  type NodeGroupSetAddressInput,
  type NodeGroupState,
  type ParsedPeerSshAddress,
  parsePeerSshAddress,
  type PeerLinkError,
  type PeerLinkFailureReason,
  type PeerLinkState,
  PeerSshAddress,
} from "@rs3/contracts";
import * as HostProcess from "@rs3/shared/HostProcess";
import * as Context from "effect/Context";
import * as SecureRandom from "effect/crypto/SecureRandom";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as FiberMap from "effect/FiberMap";
import * as Layer from "effect/Layer";
import * as PubSub from "effect/PubSub";
import * as Schema from "effect/Schema";
import * as Scope from "effect/Scope";
import * as Semaphore from "effect/Semaphore";
import * as SqlClient from "effect/sql/SqlClient";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";

import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
import { forkParked, withoutParentSpan } from "../serverActivation.ts";
import * as PeerLinks from "./PeerLinks.ts";
import * as PeerSsh from "./PeerSsh.ts";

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
    readonly report: Effect.Effect<LinkGroupReport, LinkFailedError>;
    /** Answers `PUT /api/links/group`: takes the group if it is newer than the one held. */
    readonly receive: (
      caller: LinkCaller["Service"],
      group: NodeGroupDocument,
    ) => Effect.Effect<LinkGroupReport, LinkRefusedError | LinkFailedError>;
    /** Keeps members, links and group in step for as long as the scope lives. */
    readonly start: () => Effect.Effect<void, never, Scope.Scope>;
  }
>()("rs3/peer/NodeGroup") {}

const decodeGroup = Schema.decodeUnknownEffect(Schema.fromJsonString(NodeGroupDocument));
const encodeGroup = Schema.encodeEffect(Schema.fromJsonString(NodeGroupDocument));
const isAddress = Schema.is(PeerSshAddress);

const PEER_TIMEOUT = "10 seconds";
/** How often members compare what they hold. It also brings the pairs that fail between others. */
const EXCHANGE_INTERVAL = "30 seconds";
/** Lines in `authorized_keys` can be lost to an editor or a tool that rewrites the file. */
const EXCHANGES_PER_SSH_CHECK = 10;
/** After this a key that an app brought here is no use any more, unless its group was joined. */
const AUTHORIZED_KEY_LIFETIME = "15 minutes";

const isNewer = (group: NodeGroupDocument, than: NodeGroupDocument) =>
  group.revision > than.revision ||
  (group.revision === than.revision && group.changedBy > than.changedBy);
const isSame = (left: NodeGroupDocument | null | undefined, right: NodeGroupDocument) =>
  left?.id === right.id && left.revision === right.revision && left.changedBy === right.changedBy;

const formatAddress = ({ username, host, port }: ParsedPeerSshAddress): PeerSshAddress =>
  `${username === null ? "" : `${username}@`}${host.includes(":") ? `[${host}]` : host}${port === null ? "" : `:${port}`}`;

/** Where `from` reaches a member: an address of this pair alone, or the member's own. */
const addressFor = (group: NodeGroupDocument, from: EnvironmentId, to: NodeGroupMember) =>
  group.pairAddresses?.find((pair) => pair.from === from && pair.to === to.environmentId)
    ?.address ?? to.ssh.address;

const without = (group: NodeGroupDocument, environmentId: EnvironmentId) => ({
  members: group.members.filter((member) => member.environmentId !== environmentId),
  removed: [...group.removed.filter((id) => id !== environmentId), environmentId],
  pairAddresses: (group.pairAddresses ?? []).filter(
    (pair) => pair.from !== environmentId && pair.to !== environmentId,
  ),
});

const REASONS: Partial<Record<PeerLinkFailureReason, NodeGroupError["reason"]>> = {
  ssh_unreachable: "unreachable",
  unreachable: "unreachable",
  rs3_unavailable: "unreachable",
  ssh_host_key: "host_key_changed",
  ssh_auth: "sign_in_failed",
  rejected: "sign_in_failed",
  incompatible: "incompatible",
  disabled: "unavailable",
};
/** A failure of the machine an app user works with now, who confirmed its host key a moment ago. */
const fromLinkError = (error: PeerLinkError | LinkRefusedError | LinkFailedError) =>
  new NodeGroupError({
    reason: error._tag === "PeerLinkError" ? (REASONS[error.reason] ?? "failed") : "failed",
    message:
      error._tag === "PeerLinkError" && error.reason === "ssh_host_key"
        ? "The machine answered with another SSH host key than the one that was confirmed. Check its address and start again."
        : error.message,
  });

const make = Effect.gen(function* () {
  const links = yield* PeerLinks.PeerLinks;
  const ssh = yield* PeerSsh.PeerSsh;
  const environment = yield* ServerEnvironment.ServerEnvironment;
  const sql = yield* SqlClient.SqlClient;
  const random = yield* SecureRandom.SecureRandom;
  const hostname = yield* HostProcess.Hostname;
  const layerScope = yield* Scope.Scope;
  const ownId = yield* environment.getEnvironmentId;
  const unavailable =
    links.disabled ??
    ((yield* HostProcess.Platform) === "linux"
      ? null
      : "Node groups are for servers that run on Linux.");

  const rows = yield* sql<{ group_json: string }>`SELECT group_json FROM node_group`;
  const loaded =
    rows[0] === undefined
      ? null
      : yield* decodeGroup(rows[0].group_json).pipe(
          Effect.catch((cause) =>
            Effect.logError("The saved node group cannot be read, so this node is in none.", {
              cause,
            }).pipe(Effect.as(null)),
          ),
        );
  const held = yield* SubscriptionRef.make<NodeGroupDocument | null>(loaded);
  yield* links.admit(loaded);

  /** What each member last answered, for as long as its link is up. */
  const reports = new Map<EnvironmentId, LinkGroupReport>();
  /** The members others were told are online. */
  const online = new Set<EnvironmentId>();
  const moved = yield* PubSub.unbounded<void>();
  const peerOnline = yield* PubSub.unbounded<EnvironmentId>();
  const background = yield* FiberMap.make<string>();
  // One change by a user at a time. `changing` is held only while a new revision is taken, never
  // while another machine is asked, since that one may be taking a revision from here.
  const working = yield* Semaphore.make(1);
  const changing = yield* Semaphore.make(1);

  const failed = (message: string) => (cause: unknown) =>
    Effect.logError(message, { cause }).pipe(
      Effect.andThen(Effect.fail(new NodeGroupError({ reason: "failed", message }))),
    );
  const requireAvailable =
    unavailable === null
      ? Effect.void
      : Effect.fail(new NodeGroupError({ reason: "unavailable", message: unavailable }));
  const requireGroup = SubscriptionRef.get(held).pipe(
    Effect.flatMap(Effect.fromNullishOr),
    Effect.mapError(
      // oxlint-disable-next-line rs3/require-error-cause -- there is nothing underneath: no group is held
      () => new NodeGroupError({ reason: "no_group", message: "This node is in no group." }),
    ),
  );

  const self: Effect.Effect<NodeGroupSelf, PeerLinkError> = Effect.gen(function* () {
    const { label } = yield* environment.getDescriptor;
    return {
      label,
      username: ssh.username,
      publicKey: yield* ssh.publicKey,
      hostKeys: yield* ssh.hostKeys.pipe(Effect.orElseSucceed(() => [])),
    };
  });

  const snapshot = Effect.gen(function* () {
    const group = yield* SubscriptionRef.get(held);
    if (group === null) return { environmentId: ownId, unavailable, group: null };
    const own = new Map((yield* links.states).map((state) => [state.environmentId, state]));
    const statusOf = (environmentId: EnvironmentId): NodeGroupMemberState["status"] => {
      if (environmentId === ownId) return "here";
      const state = own.get(environmentId);
      if (state?.status === "connected") return "online";
      return state?.status === "connecting" && state.failure === null ? "connecting" : "offline";
    };
    const inGroup = new Set(group.members.map((member) => member.environmentId));
    const failing = (from: EnvironmentId, states: Iterable<PeerLinkState>) =>
      [...states].flatMap((link): ReadonlyArray<NodeGroupPairState> =>
        link.failure !== null && link.status !== "connected" && inGroup.has(link.environmentId)
          ? [{ from, to: link.environmentId, link }]
          : [],
      );
    return {
      environmentId: ownId,
      unavailable,
      group: {
        id: group.id,
        name: group.name,
        revision: group.revision,
        members: group.members.map(({ environmentId, label, ssh }) => ({
          environmentId,
          label,
          address: ssh.address,
          status: statusOf(environmentId),
          upToDate: environmentId === ownId || isSame(reports.get(environmentId)?.group, group),
        })),
        failingPairs: [
          ...failing(ownId, own.values()),
          ...group.members.flatMap(({ environmentId }) =>
            statusOf(environmentId) === "online"
              ? failing(environmentId, reports.get(environmentId)?.links ?? [])
              : [],
          ),
        ],
        pairAddresses: group.pairAddresses ?? [],
      },
    } satisfies NodeGroupState;
  });

  const state = Stream.unwrap(
    Effect.map(PubSub.subscribe(moved), (subscription) =>
      Stream.concat(
        Stream.succeed(undefined),
        Stream.merge(
          Stream.fromSubscription(subscription),
          Stream.map(links.changes, () => undefined),
        ),
      ).pipe(
        Stream.mapEffect(() => snapshot),
        Stream.changesWith((left, right) => JSON.stringify(left) === JSON.stringify(right)),
      ),
    ),
  );

  /** Links to every member, and to nodes that are out but have not been told yet. */
  const keepLinks = Effect.fnUntraced(function* (group: NodeGroupDocument) {
    const departing = (yield* links.stored.pipe(Effect.orElseSucceed(() => []))).filter((link) =>
      group.removed.includes(link.environmentId),
    );
    yield* links.keep([
      ...group.members
        .filter((member) => member.environmentId !== ownId)
        .map((member) => ({
          environmentId: member.environmentId,
          label: member.label,
          address: addressFor(group, ownId, member),
        })),
      ...departing,
    ]);
    return departing.map((link) => link.environmentId);
  });

  const syncSsh = Effect.fnUntraced(function* (group: NodeGroupDocument) {
    const departing = (yield* links.stored).filter((link) =>
      group.removed.includes(link.environmentId),
    );
    yield* ssh.syncMembers(
      group.id,
      group.members,
      departing.map((link) => link.environmentId),
    );
  });

  /** Takes a revision: saves it, brings SSH and links in step, and passes it on. Needs `changing`. */
  const commit = Effect.fn("NodeGroup.commit")(function* (
    next: NodeGroupDocument,
  ): Effect.fn.Return<void, NodeGroupError> {
    const before = yield* SubscriptionRef.get(held);
    const updated_at = DateTime.formatIso(yield* DateTime.now);
    yield* encodeGroup(next).pipe(
      Effect.flatMap(
        (group_json) => sql`
          INSERT INTO node_group (singleton, group_json, updated_at)
          VALUES (1, ${group_json}, ${updated_at})
          ON CONFLICT (singleton) DO UPDATE SET
            group_json = excluded.group_json, updated_at = excluded.updated_at
        `,
      ),
      Effect.catch(failed("This node could not save the group.")),
    );
    yield* links.admit(next);
    yield* SubscriptionRef.set(held, next);
    yield* PubSub.publish(moved, undefined);
    const out = next.removed.filter((id) => before?.removed.includes(id) !== true);
    yield* Effect.forEach(out, (id) => links.revokeCaller(id).pipe(Effect.ignore), {
      discard: true,
    });
    // Tried again by the regular check. Until then the pairs that fail show it.
    yield* syncSsh(next).pipe(Effect.ignore);
    yield* keepLinks(next);
    yield* exchangeSoon;
  }, Effect.uninterruptible);

  /** Takes everything of the group off this node. Needs `changing`. */
  const drop = Effect.fn("NodeGroup.drop")(function* (group: NodeGroupDocument) {
    yield* sql`DELETE FROM node_group`.pipe(
      Effect.catch(failed("This node could not forget the group.")),
    );
    // Before others can be let in as if this were a node in no group yet.
    const others = new Set([...group.members.map((node) => node.environmentId), ...group.removed]);
    others.delete(ownId);
    yield* Effect.forEach(others, (id) => links.revokeCaller(id).pipe(Effect.ignore), {
      discard: true,
    });
    yield* links.admit(null);
    yield* SubscriptionRef.set(held, null);
    reports.clear();
    online.clear();
    yield* PubSub.publish(moved, undefined);
    // An exchange that hears this node is out gets here itself, and would wait for its own end.
    const here = Fiber.getCurrent();
    yield* Fiber.interruptAll(
      Array.from(background, ([, fiber]) => fiber).filter((fiber) => fiber !== here),
    );
    const swept = yield* ssh.syncMembers(group.id, []).pipe(Effect.result);
    // Not awaited: a node that asked this one to go waits for the answer meanwhile.
    yield* runInBackground(
      "unlink",
      links.stored.pipe(
        Effect.flatMap(
          Effect.forEach((link) => links.unlink(link.environmentId).pipe(Effect.ignore), {
            concurrency: "unbounded",
            discard: true,
          }),
        ),
        Effect.andThen(links.keep([])),
        Effect.ignore,
      ),
    );
    if (swept._tag === "Failure") {
      return yield* new NodeGroupError({
        reason: "failed",
        message: `This node left the group, but its keys are still in ~/.ssh/authorized_keys. Delete the lines that end with rs3-group:${group.id}:… there.`,
      });
    }
  }, Effect.uninterruptible);

  const runInBackground = (key: string, effect: Effect.Effect<void>) =>
    FiberMap.run(background, key, withoutParentSpan(effect)).pipe(Effect.asVoid);

  /** Takes a group from another member if it counts more than the one held. */
  const adopt = Effect.fn("NodeGroup.adopt")(function* (group: NodeGroupDocument) {
    const current = yield* SubscriptionRef.get(held);
    if (current !== null && (current.id !== group.id || !isNewer(group, current))) return;
    if (group.members.some((member) => member.environmentId === ownId)) return yield* commit(group);
    if (current !== null) {
      yield* Effect.logInfo("This node was removed from its group", { group: group.name });
      yield* drop(current);
    }
  }, changing.withPermits(1));

  const deliver = (environmentId: EnvironmentId, group: NodeGroupDocument) =>
    links.call(environmentId, (client) =>
      client.group.update({ headers: {}, payload: group }).pipe(
        Effect.timeoutOrElse({
          duration: PEER_TIMEOUT,
          orElse: () => Effect.fail(new LinkFailedError({ message: "The node did not answer." })),
        }),
      ),
    );

  /** Compares groups with one node, and tells a node that is out that it is. */
  const exchange = Effect.fn("NodeGroup.exchange")(
    function* (environmentId: EnvironmentId) {
      const group = yield* SubscriptionRef.get(held);
      if (group === null) return;
      const report = yield* deliver(environmentId, group);
      if (group.removed.includes(environmentId)) {
        yield* links.unlink(environmentId);
        return yield* syncSsh(group);
      }
      reports.set(environmentId, report);
      yield* PubSub.publish(moved, undefined);
      if (report.group !== null) yield* adopt(report.group);
      if ((yield* SubscriptionRef.get(held)) === null) return;
      if (!online.has(environmentId)) {
        online.add(environmentId);
        yield* PubSub.publish(peerOnline, environmentId);
      }
    },
    Effect.catch((error) =>
      Effect.logDebug("Could not compare the group with a node", { message: error.message }),
    ),
  );

  /** Compares with every node whose link is up, and lets go of nodes that are out and know it. */
  const exchangeAll: Effect.Effect<void> = Effect.gen(function* () {
    const group = yield* SubscriptionRef.get(held);
    if (group === null) return;
    for (const { environmentId, status, failure } of yield* links.states) {
      if (status === "connected") {
        yield* FiberMap.run(
          background,
          `exchange ${environmentId}`,
          withoutParentSpan(exchange(environmentId)),
          { onlyIfMissing: true },
        );
        continue;
      }
      online.delete(environmentId);
      reports.delete(environmentId);
      // It took this node's key and session back, as a node that left does.
      const letGo = failure?.reason === "ssh_auth" || failure?.reason === "rejected";
      if (group.removed.includes(environmentId) && letGo) {
        yield* links.unlink(environmentId).pipe(Effect.ignore);
      }
    }
  });
  // Now, and twice more for what the change sets in motion between the others.
  const exchangeSoon: Effect.Effect<void> = Effect.suspend(() =>
    runInBackground(
      "soon",
      exchangeAll.pipe(
        Effect.andThen(Effect.sleep("3 seconds")),
        Effect.andThen(exchangeAll),
        Effect.andThen(Effect.sleep("10 seconds")),
        Effect.andThen(exchangeAll),
      ),
    ),
  );

  const change = Effect.fn("NodeGroup.change")(function* (
    edit: (group: NodeGroupDocument) => Effect.Effect<Partial<NodeGroupDocument>, NodeGroupError>,
  ) {
    const group = yield* requireGroup;
    const next = {
      ...group,
      ...(yield* edit(group)),
      revision: group.revision + 1,
      changedBy: ownId,
    };
    yield* commit(next);
  }, changing.withPermits(1));

  // Untraced: it only puts an address together.
  const ownAddress = Effect.fnUntraced(function* (host: string) {
    const address = formatAddress({ username: ssh.username, host, port: null });
    if (!isAddress(address)) {
      return yield* new NodeGroupError({
        reason: "failed",
        message: `The other nodes cannot reach this one as ${address}.`,
      });
    }
    return address;
  });

  const create: NodeGroup["Service"]["create"] = Effect.fn("NodeGroup.create")(function* ({
    name,
  }) {
    yield* requireAvailable;
    const me = yield* self.pipe(Effect.mapError(fromLinkError));
    if (me.hostKeys.length === 0) {
      yield* ssh.hostKeys.pipe(Effect.mapError(fromLinkError));
    }
    const address = yield* ownAddress(hostname);
    const id = NodeGroupId.make(yield* random.uuidV4().pipe(Effect.orDie));
    yield* Effect.gen(function* () {
      if ((yield* SubscriptionRef.get(held)) !== null) {
        return yield* new NodeGroupError({
          reason: "already_in_group",
          message: "This node is in a group already.",
        });
      }
      yield* commit({
        id,
        name,
        revision: 1,
        changedBy: ownId,
        members: [
          {
            environmentId: ownId,
            label: me.label,
            ssh: { address, publicKey: me.publicKey, hostKeys: me.hostKeys },
          },
        ],
        removed: [],
      });
    }).pipe(changing.withPermits(1));
    return yield* snapshot;
  }, working.withPermits(1));

  const key = Effect.gen(function* () {
    yield* requireAvailable;
    const group = yield* requireGroup;
    return {
      groupId: group.id,
      environmentId: ownId,
      publicKey: yield* ssh.publicKey.pipe(Effect.mapError(fromLinkError)),
    };
  });

  const checkNode: NodeGroup["Service"]["checkNode"] = Effect.fn("NodeGroup.checkNode")(function* ({
    address,
  }) {
    const own = yield* key;
    const found = yield* ssh.inspect(address).pipe(Effect.mapError(fromLinkError));
    return {
      ...found,
      command: found.signIn === "ready" ? null : ssh.authorizedLine(own).command,
    };
  });

  const authorize: NodeGroup["Service"]["authorize"] = Effect.fn("NodeGroup.authorize")(
    function* (brought) {
      yield* requireAvailable;
      const group = yield* SubscriptionRef.get(held);
      if (group !== null && group.id !== brought.groupId) {
        return yield* new NodeGroupError({
          reason: "already_in_group",
          message: `This node is in the group ${group.name}. It has to leave that one first.`,
        });
      }
      const me = yield* self.pipe(Effect.mapError(fromLinkError));
      const hostKeys = yield* ssh.hostKeys.pipe(Effect.mapError(fromLinkError));
      yield* ssh.authorize(brought).pipe(Effect.mapError(fromLinkError));
      yield* Effect.sleep(AUTHORIZED_KEY_LIFETIME).pipe(
        Effect.andThen(SubscriptionRef.get(held)),
        Effect.flatMap((now) =>
          now?.id === brought.groupId ? Effect.void : Effect.ignore(ssh.deauthorize(brought)),
        ),
        withoutParentSpan,
        Effect.forkIn(layerScope),
      );
      return { environmentId: ownId, label: me.label, username: me.username, hostKeys };
    },
  );

  const addNode: NodeGroup["Service"]["addNode"] = Effect.fn("NodeGroup.addNode")(function* ({
    address,
    enrolment,
  }) {
    const own = yield* key;
    const group = yield* requireGroup;
    const enrolled: PeerSsh.PeerSshEnrolled =
      enrolment.type === "app"
        ? { ...enrolment.node, added: false }
        : yield* ssh
            .enrol({
              address,
              hostKey: enrolment.hostKey,
              password: enrolment.type === "password" ? enrolment.password : undefined,
              key: own,
            })
            .pipe(Effect.mapError(fromLinkError));
    const { environmentId, username } = enrolled;
    const typed = { ...parsePeerSshAddress(address)!, username };
    // As it was typed here, where an alias of this user's ssh config works. The others get what
    // it stands for.
    const here = { environmentId, address: formatAddress(typed) };
    let linked = false;
    return yield* Effect.gen(function* () {
      if (environmentId === ownId) {
        return yield* new NodeGroupError({
          reason: "already_member",
          message: "That is this node itself.",
        });
      }
      if (group.members.some((member) => member.environmentId === environmentId)) {
        return yield* new NodeGroupError({
          reason: "already_member",
          message: `${enrolled.label} is in this group already.`,
        });
      }
      if (enrolment.type === "app") yield* ssh.trust(environmentId, enrolled.hostKeys);
      linked = true;
      yield* links.link({ ...here, label: enrolled.label });
      const { node, group: other } = yield* links.call(environmentId, (client) =>
        client.group.read({ headers: {} }),
      );
      if (other !== null && other.id !== group.id) {
        return yield* new NodeGroupError({
          reason: "already_in_group",
          message: `${node.label} is in the group ${other.name}. It has to leave that one first.`,
        });
      }
      const found = yield* ssh.resolveAddress(address);
      const forOthers = formatAddress({ ...found, username });
      const alias = found.host.toLowerCase() !== typed.host.toLowerCase();
      const mine = group.members.find((member) => member.environmentId === ownId);
      const guessed = yield* ownAddress(hostname);
      const seenAs =
        mine?.ssh.address === guessed
          ? yield* ssh.ownHostSeenFrom(here, hostname).pipe(Effect.orElseSucceed(() => undefined))
          : undefined;
      const shownAs = seenAs === undefined ? guessed : yield* ownAddress(seenAs);
      const member: NodeGroupMember = {
        environmentId,
        label: node.label,
        ssh: {
          address: isAddress(forOthers) ? forOthers : here.address,
          publicKey: node.publicKey,
          hostKeys: [...new Set([...enrolled.hostKeys, ...node.hostKeys])].slice(0, 16),
        },
      };
      yield* change((current) =>
        Effect.gen(function* () {
          const next = {
            members: [
              ...current.members
                .filter((other) => other.environmentId !== environmentId)
                .map((other) =>
                  other.environmentId === ownId && other.ssh.address === guessed
                    ? { ...other, ssh: { ...other.ssh, address: shownAs } }
                    : other,
                ),
              member,
            ],
            removed: current.removed.filter((id) => id !== environmentId),
            pairAddresses: [
              ...(current.pairAddresses ?? []).filter((pair) => pair.to !== environmentId),
              ...(alias ? [{ from: ownId, to: environmentId, address: here.address }] : []),
            ],
          };
          // It has to know the group before anybody counts it in. It is not asked under a lock of
          // its own, so this cannot wait on itself.
          const answer = yield* deliver(environmentId, {
            ...current,
            ...next,
            revision: current.revision + 1,
            changedBy: ownId,
          }).pipe(Effect.mapError(fromLinkError));
          if (answer.group?.revision !== current.revision + 1) {
            return yield* new NodeGroupError({
              reason: "failed",
              message: `${node.label} holds a newer version of this group. Try again in a moment.`,
            });
          }
          reports.set(environmentId, answer);
          return next;
        }),
      );
      return yield* snapshot;
    }).pipe(
      Effect.mapError((error) => (error._tag === "NodeGroupError" ? error : fromLinkError(error))),
      Effect.onError(() =>
        Effect.gen(function* () {
          if (enrolled.added) yield* Effect.ignore(ssh.withdraw(here, own));
          if (linked) yield* Effect.ignore(links.unlink(environmentId));
          const current = yield* SubscriptionRef.get(held);
          if (current !== null) yield* Effect.ignore(syncSsh(current));
        }),
      ),
    );
  }, working.withPermits(1));

  const setAddress: NodeGroup["Service"]["setAddress"] = Effect.fn("NodeGroup.setAddress")(
    function* ({ from, to, address }) {
      yield* requireAvailable;
      const known = (group: NodeGroupDocument, id: EnvironmentId) =>
        group.members.some((member) => member.environmentId === id);
      yield* change((group) => {
        if (!known(group, to) || (from !== null && !known(group, from))) {
          return Effect.fail(
            new NodeGroupError({
              reason: "unknown_member",
              message: "That node is not in the group.",
            }),
          );
        }
        if (from === null) {
          return address === null
            ? Effect.fail(
                new NodeGroupError({ reason: "failed", message: "A node needs an address." }),
              )
            : Effect.succeed({
                members: group.members.map((member) =>
                  member.environmentId === to
                    ? { ...member, ssh: { ...member.ssh, address } }
                    : member,
                ),
              });
        }
        const others = (group.pairAddresses ?? []).filter(
          (pair) => pair.from !== from || pair.to !== to,
        );
        return Effect.succeed({
          pairAddresses: address === null ? others : [...others, { from, to, address }],
        });
      });
      return yield* snapshot;
    },
    working.withPermits(1),
  );

  const leaveGroup = Effect.gen(function* () {
    const group = yield* requireGroup;
    const next = {
      ...group,
      ...without(group, ownId),
      revision: group.revision + 1,
      changedBy: ownId,
    };
    const connected = (yield* links.states).filter(({ status }) => status === "connected");
    // One that hears it is enough: the members tell each other.
    yield* Effect.forEach(
      connected,
      ({ environmentId }) => deliver(environmentId, next).pipe(Effect.ignore),
      { concurrency: "unbounded", discard: true },
    );
    yield* drop(group).pipe(changing.withPermits(1));
    return yield* snapshot;
  });
  const leave = leaveGroup.pipe(working.withPermits(1), Effect.withSpan("NodeGroup.leave"));

  const removeNode: NodeGroup["Service"]["removeNode"] = Effect.fn("NodeGroup.removeNode")(
    function* (environmentId) {
      if (environmentId === ownId) return yield* leaveGroup;
      yield* requireAvailable;
      yield* change((group) =>
        group.members.some((member) => member.environmentId === environmentId)
          ? Effect.succeed(without(group, environmentId))
          : Effect.fail(
              new NodeGroupError({
                reason: "unknown_member",
                message: "That node is not in the group.",
              }),
            ),
      );
      return yield* snapshot;
    },
    working.withPermits(1),
  );

  const report = Effect.gen(function* () {
    const node = yield* self.pipe(
      Effect.mapError((error) => new LinkFailedError({ message: error.message })),
    );
    const states = yield* links.states;
    return { node, group: yield* SubscriptionRef.get(held), links: states };
  });

  const receive: NodeGroup["Service"]["receive"] = Effect.fn("NodeGroup.receive")(
    function* (caller, group) {
      if (unavailable !== null) return yield* new LinkRefusedError({ message: unavailable });
      const current = yield* SubscriptionRef.get(held);
      if (current !== null && current.id !== group.id) {
        return yield* new LinkRefusedError({
          message: `This node is in another group, ${current.name}.`,
        });
      }
      const names = (id: EnvironmentId) =>
        group.members.some((member) => member.environmentId === id);
      if (current === null && !(names(ownId) && names(caller.environmentId))) {
        return yield* new LinkRefusedError({ message: "This node is in no group." });
      }
      yield* adopt(group).pipe(
        Effect.mapError((error) => new LinkFailedError({ message: error.message })),
      );
      return yield* report;
    },
  );

  /** Follows a new name, or keys that were made again, in this node's own entry. */
  const refreshSelf = Effect.gen(function* () {
    const group = yield* SubscriptionRef.get(held);
    const mine = group?.members.find((member) => member.environmentId === ownId);
    if (mine === undefined) return;
    const me = yield* self;
    const hostKeys = me.hostKeys.every((hostKey) => mine.ssh.hostKeys.includes(hostKey))
      ? mine.ssh.hostKeys
      : me.hostKeys;
    if (
      mine.label === me.label &&
      mine.ssh.publicKey === me.publicKey &&
      mine.ssh.hostKeys === hostKeys
    )
      return;
    yield* change((current) =>
      Effect.succeed({
        members: current.members.map((member) =>
          member.environmentId === ownId
            ? {
                ...member,
                label: me.label,
                ssh: { ...member.ssh, publicKey: me.publicKey, hostKeys },
              }
            : member,
        ),
      }),
    );
  });

  const work = Effect.gen(function* () {
    const group = yield* SubscriptionRef.get(held);
    if (unavailable !== null) {
      // The lines let the others sign in over SSH, so they go with the links they are for.
      if (group !== null) yield* ssh.syncMembers(group.id, []);
      return;
    }
    yield* Effect.forkScoped(Stream.runForEach(links.changes, () => exchangeAll));
    if (group !== null) {
      yield* Effect.ignore(syncSsh(group));
      yield* keepLinks(group);
      yield* refreshSelf.pipe(Effect.ignore);
    }
    for (let round = 1; ; round += 1) {
      yield* Effect.sleep(EXCHANGE_INTERVAL);
      yield* exchangeAll;
      const current = yield* SubscriptionRef.get(held);
      if (current !== null && round % EXCHANGES_PER_SSH_CHECK === 0) {
        yield* Effect.ignore(syncSsh(current));
      }
    }
  }).pipe(
    Effect.catch((error) =>
      Effect.logError("The node group could not be brought in step", { message: error.message }),
    ),
  );

  const isJoined = (group: NodeGroupDocument | null) => group !== null && unavailable === null;
  const start: NodeGroup["Service"]["start"] = Effect.fn("NodeGroup.start")(() => forkParked(work));
  return NodeGroup.of({
    state,
    joined: Effect.map(SubscriptionRef.get(held), isJoined),
    joinedChanges: SubscriptionRef.changes(held).pipe(Stream.map(isJoined), Stream.changes),
    peers: Effect.map(SubscriptionRef.get(held), (group) =>
      group !== null && isJoined(group)
        ? group.members.filter((member) => member.environmentId !== ownId)
        : [],
    ),
    peerOnline: Stream.fromPubSub(peerOnline),
    create,
    checkNode,
    addNode,
    key,
    authorize,
    setAddress,
    removeNode,
    leave,
    report,
    receive,
    start,
  });
});

export const layer = Layer.effect(NodeGroup, make);
