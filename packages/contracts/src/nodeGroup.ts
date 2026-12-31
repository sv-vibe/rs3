import * as Schema from "effect/Schema";

import { EnvironmentId, NonNegativeInt, TrimmedNonEmptyString } from "./baseSchemas.ts";
import { PeerLinkState, PeerSshAddress, SshPublicKey } from "./peerLink.ts";

export const NodeGroupId = TrimmedNonEmptyString.check(
  Schema.isMaxLength(64),
  // It stands in the comment of an authorized_keys line.
  Schema.isPattern(/^[A-Za-z0-9-]+$/),
);
export type NodeGroupId = typeof NodeGroupId.Type;

export const NodeGroupName = TrimmedNonEmptyString.check(Schema.isMaxLength(64));

/** How the other members reach a node. Holds public keys only, never a secret. */
export const NodeGroupMemberSsh = Schema.Struct({
  address: PeerSshAddress,
  /** The node's own key, which every other member lets in. */
  publicKey: SshPublicKey,
  /** The keys its SSH server answers with, which every other member trusts and nothing else. */
  hostKeys: Schema.Array(SshPublicKey).check(Schema.isMinLength(1), Schema.isMaxLength(16)),
});
export type NodeGroupMemberSsh = typeof NodeGroupMemberSsh.Type;

export const NodeGroupMember = Schema.Struct({
  environmentId: EnvironmentId,
  label: Schema.String,
  ssh: NodeGroupMemberSsh,
  /** The revision that made it a member. It is out if it was removed at this one or later. */
  joined: NonNegativeInt,
});
export type NodeGroupMember = typeof NodeGroupMember.Type;

/** A node that left or was removed, and the revision that took it out. */
export const NodeGroupRemovedNode = Schema.Struct({
  environmentId: EnvironmentId,
  revision: NonNegativeInt,
});
export type NodeGroupRemovedNode = typeof NodeGroupRemovedNode.Type;

/** Another address for one pair: how `from` reaches `to`. */
export const NodeGroupPairAddress = Schema.Struct({
  from: EnvironmentId,
  to: EnvironmentId,
  address: PeerSshAddress,
});
export type NodeGroupPairAddress = typeof NodeGroupPairAddress.Type;

/**
 * A group of nodes, held in full by every member. A change raises `revision` and goes to all
 * members. Of two groups with one `id` the higher `revision` counts; at the same one, the
 * greater `changedBy`. Who is in and who is out is merged from both, so a node that was away
 * undoes nobody's change to that.
 */
export const NodeGroup = Schema.Struct({
  id: NodeGroupId,
  name: NodeGroupName,
  revision: NonNegativeInt,
  changedBy: EnvironmentId,
  members: Schema.Array(NodeGroupMember),
  /** So that one that was offline learns it, and no older group brings it back. */
  removed: Schema.Array(NodeGroupRemovedNode),
  pairAddresses: Schema.optionalKey(Schema.Array(NodeGroupPairAddress)),
});
export type NodeGroup = typeof NodeGroup.Type;

/** A member as the node a client is connected to sees it. */
export const NodeGroupMemberState = Schema.Struct({
  environmentId: EnvironmentId,
  label: Schema.String,
  address: PeerSshAddress,
  /** `here` is the node the client is connected to. */
  status: Schema.Literals(["here", "online", "connecting", "offline"]),
  /** False while the member has not confirmed the group's current revision. */
  upToDate: Schema.Boolean,
});
export type NodeGroupMemberState = typeof NodeGroupMemberState.Type;

/** One direction of a pair, as `from` last reported it. */
export const NodeGroupPairState = Schema.Struct({
  from: EnvironmentId,
  to: EnvironmentId,
  link: PeerLinkState,
});
export type NodeGroupPairState = typeof NodeGroupPairState.Type;

/** Everything Settings shows about the group. Sent whole at every change. */
export const NodeGroupState = Schema.Struct({
  environmentId: EnvironmentId,
  /** Why this node cannot be in a group: a managed policy, or its system. */
  unavailable: Schema.NullOr(Schema.String),
  group: Schema.NullOr(
    Schema.Struct({
      id: NodeGroupId,
      name: NodeGroupName,
      revision: NonNegativeInt,
      members: Schema.Array(NodeGroupMemberState),
      /** The pairs that do not work, from every member that answers. */
      failingPairs: Schema.Array(NodeGroupPairState),
      pairAddresses: Schema.Array(NodeGroupPairAddress),
    }),
  ),
});
export type NodeGroupState = typeof NodeGroupState.Type;

export const NodeGroupCreateInput = Schema.Struct({ name: NodeGroupName });
export type NodeGroupCreateInput = typeof NodeGroupCreateInput.Type;

export const NodeGroupCheckNodeInput = Schema.Struct({ address: PeerSshAddress });
export type NodeGroupCheckNodeInput = typeof NodeGroupCheckNodeInput.Type;

/** What the server finds at an address before anything is changed there. */
export const NodeGroupNodeCheck = Schema.Struct({
  address: PeerSshAddress,
  hostKey: Schema.Struct({
    key: SshPublicKey,
    /** As `ssh-keygen -l` prints it: `SHA256:…`. */
    fingerprint: Schema.String,
    /** The server's user already trusts it. Otherwise the user confirms the fingerprint. */
    trusted: Schema.Boolean,
  }),
  /**
   * How the server can sign in: `ready` without asking, `password` with the node's password, and
   * `command` once the user has run `command` there.
   */
  signIn: Schema.Literals(["ready", "password", "command"]),
  command: Schema.NullOr(Schema.String),
});
export type NodeGroupNodeCheck = typeof NodeGroupNodeCheck.Type;

/** What another node needs to let this one in. The app carries it between two servers. */
export const NodeGroupKey = Schema.Struct({
  groupId: NodeGroupId,
  environmentId: EnvironmentId,
  publicKey: SshPublicKey,
});
export type NodeGroupKey = typeof NodeGroupKey.Type;

/** What a node says of itself to the others. A member's entry in the group follows it. */
export const NodeGroupSelf = Schema.Struct({
  label: Schema.String,
  /** The user rs3 runs as there. */
  username: Schema.String,
  publicKey: SshPublicKey,
  /** Empty when no SSH server answers there. */
  hostKeys: Schema.Array(SshPublicKey).check(Schema.isMaxLength(16)),
});
export type NodeGroupSelf = typeof NodeGroupSelf.Type;

/** A node's answer once it let a key in. */
export const NodeGroupAuthorizedNode = Schema.Struct({
  environmentId: EnvironmentId,
  label: Schema.String,
  /** The user rs3 runs as there, for an address without one. */
  username: TrimmedNonEmptyString,
  hostKeys: NodeGroupMemberSsh.fields.hostKeys,
});
export type NodeGroupAuthorizedNode = typeof NodeGroupAuthorizedNode.Type;

/** The three ways in. In each, the server puts its own key there and signs in with that from then on. */
export const NodeGroupEnrolment = Schema.Union([
  /** Passwordless SSH from the server already works, or the user ran the shown command. */
  Schema.Struct({
    type: Schema.Literal("ssh"),
    /** The host key the user confirmed, or the trusted one. Any other is refused. */
    hostKey: SshPublicKey,
  }),
  /** The node's password, used once and never stored. */
  Schema.Struct({
    type: Schema.Literal("password"),
    hostKey: SshPublicKey,
    password: Schema.RedactedFromValue(Schema.String.check(Schema.isMaxLength(1_024))),
  }),
  /** The app is connected to the node and already had it let this one in (`nodeGroup.authorize`). */
  Schema.Struct({ type: Schema.Literal("app"), node: NodeGroupAuthorizedNode }),
]);
export type NodeGroupEnrolment = typeof NodeGroupEnrolment.Type;

export const NodeGroupAddNodeInput = Schema.Struct({
  address: PeerSshAddress,
  enrolment: NodeGroupEnrolment,
});
export type NodeGroupAddNodeInput = typeof NodeGroupAddNodeInput.Type;

export const NodeGroupSetAddressInput = Schema.Struct({
  /** Null sets the address every other member uses. */
  from: Schema.NullOr(EnvironmentId),
  to: EnvironmentId,
  /** Null goes back to the member's own address; only with `from`. */
  address: Schema.NullOr(PeerSshAddress),
});
export type NodeGroupSetAddressInput = typeof NodeGroupSetAddressInput.Type;

export const NodeGroupRemoveNodeInput = Schema.Struct({ environmentId: EnvironmentId });
export type NodeGroupRemoveNodeInput = typeof NodeGroupRemoveNodeInput.Type;

/** Why a change to the group was refused or failed. The message says what to do. */
export class NodeGroupError extends Schema.TaggedError<NodeGroupError>()("NodeGroupError", {
  reason: Schema.Literals([
    "unavailable",
    "no_group",
    /** This node, or the one being added, is in a group already. */
    "already_in_group",
    "already_member",
    "unknown_member",
    /** Another host key answered than the confirmed one. */
    "host_key_changed",
    "sign_in_failed",
    "unreachable",
    "incompatible",
    "failed",
  ]),
  message: Schema.String,
  cause: Schema.optionalKey(Schema.Defect()),
}) {}
