import {
  type EnvironmentId,
  type ExecutionEnvironmentCapabilities,
  type LinkCaller,
  LinkFailedError,
  type LinkHttpApi,
  type LinkRefusedError,
  LinkUnauthorizedError,
  managedCapabilityDenial,
  type PeerLink,
  PeerLinkError,
  type PeerLinkState,
  type PeerSshAddress,
} from "@rs3/contracts";
import * as Context from "effect/Context";
import type * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import { constant } from "effect/Function";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import type * as HttpServerRequest from "effect/http/HttpServerRequest";
import type * as HttpApiClient from "effect/http-api/HttpApiClient";

import * as ServerSettings from "../serverSettings.ts";

/** A usable link: where to reach the peer and the token to send there. */
export interface ResolvedPeerLink {
  readonly link: PeerLink;
  /** The local end of the tunnel, which answered as this peer just now. */
  readonly url: string;
  readonly token: string;
  /** What the peer said it can do when it answered. */
  readonly capabilities: ExecutionEnvironmentCapabilities;
}

export type LinkClient = HttpApiClient.ForApi<typeof LinkHttpApi>;

/** What a link's session is called in the peer's Sharing & access list, before this node's label. */
export const LINK_CLIENT_NAME_PREFIX = "rs3 · ";

/**
 * Links from this node to the others of its group, one each: a tunnel (`PeerSsh`) and a session on
 * the peer, signed in as an outside agent with full access. Kept up in the background, with backoff.
 * `NodeGroup` makes and ends them. Tokens are in the server's secret store, the rest in `node_links`.
 */
export class PeerLinks extends Context.Service<
  PeerLinks,
  {
    /** Why links are off here, when a managed policy switches them off. */
    readonly disabled: string | undefined;
    /**
     * Links a node, or moves its link to another address. Checks that the environment at the address
     * is the expected one before any credential goes there, and keeps a session that still works.
     */
    readonly link: (node: {
      readonly environmentId: EnvironmentId;
      readonly label: string;
      readonly address: PeerSshAddress;
    }) => Effect.Effect<PeerLink, PeerLinkError>;
    /** Forgets the link here, then asks the peer to end its session. */
    readonly unlink: (
      environmentId: EnvironmentId,
    ) => Effect.Effect<{ readonly removed: boolean; readonly endedThere: boolean }, PeerLinkError>;
    /** Ends the sessions here that `environmentId` signed its link in with. */
    readonly revokeCaller: (environmentId: EnvironmentId) => Effect.Effect<void, PeerLinkError>;
    /** The stored link, without asking the peer whether it answers. */
    readonly get: (
      environmentId: EnvironmentId,
    ) => Effect.Effect<Option.Option<PeerLink>, PeerLinkError>;
    /** How every link is doing, from memory. */
    readonly states: Effect.Effect<ReadonlyArray<PeerLinkState>>;
    /** The state of a link whenever it changes. */
    readonly changes: Stream.Stream<PeerLinkState>;
    /**
     * The peer ready to call, for `/mcp`. Fails at once with the known reason while the link waits
     * for its next try. Everything else uses `call`.
     */
    readonly resolve: (
      environmentId: EnvironmentId,
    ) => Effect.Effect<ResolvedPeerLink, PeerLinkError>;
    /**
     * Calls a peer's `/api/links/` routes with its link's session. The peer's own refusal and
     * failure pass through; a lost connection or a session it no longer takes is a `PeerLinkError`.
     */
    readonly call: <A, E>(
      environmentId: EnvironmentId,
      use: (client: LinkClient) => Effect.Effect<A, E>,
    ) => Effect.Effect<A, PeerLinkError | LinkRefusedError | LinkFailedError>;
    /** Records what a call to `/mcp` showed: null when the peer answered it. */
    readonly recordOutcome: (
      environmentId: EnvironmentId,
      outcome: { readonly error: PeerLinkError | null },
    ) => Effect.Effect<void>;
    /** Records a later end the peer gives the link's session: using a link renews it there. */
    readonly recordExpiry: (
      environmentId: EnvironmentId,
      expiresAt: DateTime.Utc,
    ) => Effect.Effect<void>;
    /** The receiving side: the node a request comes from, by its link's session. */
    readonly authenticate: (
      request: HttpServerRequest.HttpServerRequest,
    ) => Effect.Effect<LinkCaller["Service"], LinkUnauthorizedError | LinkFailedError>;
  }
>()("rs3/peer/PeerLinks") {}

const make = Effect.gen(function* () {
  const { managedPolicy } = yield* ServerSettings.ServerSettingsService;
  const disabled = managedCapabilityDenial(managedPolicy, "linkedEnvironments");
  const unavailable = Effect.fail(
    new PeerLinkError({
      reason: "disabled",
      message: disabled ?? "Links between nodes are not available yet.",
    }),
  );
  return PeerLinks.of({
    disabled,
    link: constant(unavailable),
    unlink: constant(Effect.succeed({ removed: false, endedThere: false })),
    revokeCaller: constant(Effect.void),
    get: constant(Effect.succeedNone),
    states: Effect.succeed([]),
    changes: Stream.empty,
    resolve: constant(unavailable),
    call: constant(unavailable),
    recordOutcome: constant(Effect.void),
    recordExpiry: constant(Effect.void),
    authenticate: constant(
      Effect.fail(
        new LinkUnauthorizedError({
          message: disabled ?? "This environment takes no links between nodes yet.",
        }),
      ),
    ),
  });
});

export const layer = Layer.effect(PeerLinks, make);
