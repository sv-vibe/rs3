import {
  type EnvironmentId,
  type NodeGroupAuthorizedNode,
  type NodeGroupId,
  type NodeGroupKey,
  type NodeGroupMember,
  type NodeGroupNodeCheck,
  PeerLinkError,
  type PeerSshAddress,
  type SshPublicKey,
} from "@rs3/contracts";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import { constant } from "effect/Function";
import * as Layer from "effect/Layer";
import type * as Redacted from "effect/Redacted";

/** A node this one trusts already: its host keys are in this node's own known hosts. */
export interface PeerSshNode {
  readonly environmentId: EnvironmentId;
  readonly address: PeerSshAddress;
}

/** What `inspect` finds. The command to paste is the caller's, who knows the key to let in. */
export type PeerSshInspection = Omit<NodeGroupNodeCheck, "command">;

/**
 * Everything rs3 does with ssh between nodes: this node's own key, the few lines it owns in
 * `~/.ssh/authorized_keys`, its own known hosts, and the tunnels to other nodes. It knows nothing
 * of links or groups. Passwords, keys and pairing codes never reach a log, an error or argv.
 */
export class PeerSsh extends Context.Service<
  PeerSsh,
  {
    /** This node's public key. The key pair is made on first use. */
    readonly publicKey: Effect.Effect<SshPublicKey, PeerLinkError>;
    /** The keys this machine's SSH server answers with, read from the server itself. */
    readonly hostKeys: Effect.Effect<ReadonlyArray<SshPublicKey>, PeerLinkError>;
    /** The user this server runs as, whose `authorized_keys` it writes. */
    readonly username: Effect.Effect<string>;
    /** The host key at an address and how the server's user can sign in. Changes nothing there. */
    readonly inspect: (address: PeerSshAddress) => Effect.Effect<PeerSshInspection, PeerLinkError>;
    /** The line for `authorized_keys` that lets `key` in, and a command that adds it there. */
    readonly authorizedLine: (key: NodeGroupKey) => {
      readonly line: string;
      readonly command: string;
    };
    /**
     * First contact: adds this node's line there, as the server's user (or with the password, used
     * once), then signs in with this node's own key, starts rs3 there if it does not run and asks
     * it who it is. Only `hostKey` is accepted.
     */
    readonly enrol: (input: {
      readonly address: PeerSshAddress;
      readonly hostKey: SshPublicKey;
      readonly password?: Redacted.Redacted | undefined;
      readonly key: NodeGroupKey;
    }) => Effect.Effect<NodeGroupAuthorizedNode, PeerLinkError>;
    /** Adds one line to `authorized_keys` here, beside what the group already has. */
    readonly authorize: (key: NodeGroupKey) => Effect.Effect<void, PeerLinkError>;
    /**
     * Makes the group's lines in `authorized_keys` here, and this node's known hosts, match
     * `members` exactly. No members removes them all. Every other line stays as it is.
     */
    readonly syncMembers: (
      groupId: NodeGroupId,
      members: ReadonlyArray<NodeGroupMember>,
    ) => Effect.Effect<void, PeerLinkError>;
    /**
     * The open tunnel to rs3 on a node, as the base URL of its local end. Callers share one tunnel;
     * a call opens it when there is none, starting rs3 there if needed, and fails with the reason.
     * It does not check who answers: `PeerLinks` does, before any credential goes through.
     */
    readonly tunnel: (
      node: PeerSshNode,
    ) => Effect.Effect<{ readonly baseUrl: string }, PeerLinkError>;
    /** Completes when the node's tunnel ends, or at once when none is open. */
    readonly awaitClosed: (environmentId: EnvironmentId) => Effect.Effect<void>;
    readonly close: (environmentId: EnvironmentId) => Effect.Effect<void>;
    /** A one-time pairing code from rs3 on the node, made there over SSH, to sign the link in with. */
    readonly pairingCode: (node: PeerSshNode) => Effect.Effect<Redacted.Redacted, PeerLinkError>;
  }
>()("rs3/peer/PeerSsh") {}

const unavailable = Effect.fail(
  new PeerLinkError({ reason: "disabled", message: "Links between nodes are not available yet." }),
);

export const layer = Layer.succeed(
  PeerSsh,
  PeerSsh.of({
    publicKey: unavailable,
    hostKeys: unavailable,
    username: Effect.succeed(""),
    inspect: constant(unavailable),
    authorizedLine: constant({ line: "", command: "" }),
    enrol: constant(unavailable),
    authorize: constant(unavailable),
    syncMembers: constant(unavailable),
    tunnel: constant(unavailable),
    awaitClosed: constant(Effect.void),
    close: constant(Effect.void),
    pairingCode: constant(unavailable),
  }),
);
