import * as Context from "effect/Context";
import * as Schema from "effect/Schema";

import { EnvironmentId, TrimmedNonEmptyString } from "./baseSchemas.ts";

const SSH_ADDRESS =
  /^(?:([A-Za-z0-9._][A-Za-z0-9._-]*)@)?(?:\[([0-9A-Fa-f:.]+(?:%[A-Za-z0-9]+)?)\]|([A-Za-z0-9._][A-Za-z0-9._-]*))(?::(\d{1,5}))?$/;

export interface ParsedPeerSshAddress {
  readonly username: string | null;
  /** A host name, an IP address, or an alias from the server user's own SSH config. */
  readonly host: string;
  readonly port: number | null;
}

/** The parts of a node's SSH address. None can start with `-`, so none reads as an ssh option. */
export function parsePeerSshAddress(address: string): ParsedPeerSshAddress | null {
  const match = SSH_ADDRESS.exec(address.trim());
  if (match === null) return null;
  const [, username, ipv6, host, port] = match;
  const number = port === undefined ? null : Number(port);
  if (number !== null && (number < 1 || number > 65_535)) return null;
  return { username: username ?? null, host: (ipv6 ?? host)!, port: number };
}

/** Where a node is reached over SSH: `host`, `user@host` or `user@host:port`. */
export const PeerSshAddress = TrimmedNonEmptyString.check(
  Schema.isMaxLength(320),
  Schema.makeFilter((value: string) => parsePeerSshAddress(value) !== null, {
    expected: "an SSH address such as user@host or user@host:22",
  }),
);
export type PeerSshAddress = typeof PeerSshAddress.Type;

/** One line of OpenSSH key text without options: `ssh-ed25519 AAAA…`, with no comment. */
export const SshPublicKey = Schema.String.check(
  Schema.isMaxLength(4_096),
  Schema.isPattern(/^[a-z0-9@.-]+ [A-Za-z0-9+/]+={0,3}$/),
);
export type SshPublicKey = typeof SshPublicKey.Type;

/**
 * Why a link fails, as far as a user can act on it. The `ssh_` reasons happen before rs3 there
 * is reached.
 */
export const PeerLinkFailureReason = Schema.Literals([
  /** The machine does not answer at its address. */
  "ssh_unreachable",
  /** Another host key answers than the one this node trusts. */
  "ssh_host_key",
  /** The machine takes neither this node's key nor what was offered. */
  "ssh_auth",
  /** The machine's SSH server forbids the port forwarding a link needs. */
  "ssh_forwarding",
  /** rs3 is not installed there, or did not start. */
  "rs3_unavailable",
  /** rs3 there stopped answering after the link was up. */
  "unreachable",
  /** Another environment answers at that address. No credential was sent. */
  "wrong_environment",
  "incompatible",
  "self",
  /** rs3 there refuses the link's session. */
  "rejected",
  "unknown_link",
  "storage",
  /** A managed policy turns links off, here or there. */
  "disabled",
]);
export type PeerLinkFailureReason = typeof PeerLinkFailureReason.Type;

/** Why linking or calling a node failed, in words a user can act on. */
export class PeerLinkError extends Schema.TaggedError<PeerLinkError>()("PeerLinkError", {
  reason: PeerLinkFailureReason,
  message: Schema.String,
  cause: Schema.optionalKey(Schema.Defect()),
}) {}

/**
 * A link from this environment to another one (the peer), over SSH. Its agents work there with
 * full access. The peer holds each call to the calling thread's own modes.
 */
export const PeerLink = Schema.Struct({
  environmentId: EnvironmentId,
  label: Schema.String,
  address: PeerSshAddress,
  linkedAt: Schema.DateTimeUtc,
  /** When the link's session there ends unless it is used again. */
  expiresAt: Schema.DateTimeUtc,
  lastReachedAt: Schema.NullOr(Schema.DateTimeUtc),
});
export type PeerLink = typeof PeerLink.Type;

/** `connecting` is the first try or a retry; `failed` waits for the next one. */
export const PeerLinkStatus = Schema.Literals(["connected", "connecting", "failed"]);
export type PeerLinkStatus = typeof PeerLinkStatus.Type;

/** How one direction of a pair of nodes is doing, as the node it starts from sees it. */
export const PeerLinkState = Schema.Struct({
  environmentId: EnvironmentId,
  /** The address in use, which can differ from the group's for this pair alone. */
  address: PeerSshAddress,
  status: PeerLinkStatus,
  /** Set with `failed`, and kept while `connecting` again. */
  failure: Schema.NullOr(Schema.Struct({ reason: PeerLinkFailureReason, message: Schema.String })),
  since: Schema.DateTimeUtc,
});
export type PeerLinkState = typeof PeerLinkState.Type;

/** The `software_id` a node registers its link's sign-in with. */
export const MCP_PEER_LINK_SOFTWARE_ID = "rs3-peer-link";

/** Names the calling node on every `/api/links/` request. Checked against the link's session. */
export const LINK_ENVIRONMENT_HEADER = "rs3-link-environment";

/** The node behind a request on `/api/links/`, as its session proves it. */
export class LinkCaller extends Context.Service<
  LinkCaller,
  {
    readonly environmentId: EnvironmentId;
    readonly sessionId: string;
    readonly label: string;
  }
>()("@rs3/contracts/peerLink/LinkCaller") {}
