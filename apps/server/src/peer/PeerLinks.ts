import {
  AuthMcpRegistrationError,
  AuthMcpTokenError,
  EnvironmentHttpApi,
  EnvironmentId,
  type ExecutionEnvironmentCapabilities,
  LINK_ENVIRONMENT_HEADER,
  type LinkCaller,
  LinkFailedError,
  LinkHttpApi,
  LinkRefusedError,
  LinkUnauthorizedError,
  managedCapabilityDenial,
  MCP_PEER_LINK_SOFTWARE_ID,
  type NodeGroup,
  type PeerLink,
  PeerLinkError,
  type PeerLinkFailureReason,
  type PeerLinkState,
  type PeerSshAddress,
} from "@rs3/contracts";
import * as KeyedLock from "@rs3/shared/KeyedLock";
import * as NodeSqliteClient from "@rs3/shared/nodeSqliteClient";
import * as Context from "effect/Context";
import * as Digest from "effect/crypto/Digest";
import * as Mac from "effect/crypto/Mac";
import * as SecureRandom from "effect/crypto/SecureRandom";
import * as DateTime from "effect/DateTime";
import * as Deferred from "effect/Deferred";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Base64Url from "effect/encoding/Base64Url";
import * as FiberMap from "effect/FiberMap";
import * as FetchHttpClient from "effect/http/FetchHttpClient";
import * as HttpClient from "effect/http/HttpClient";
import * as HttpClientRequest from "effect/http/HttpClientRequest";
import * as HttpEffect from "effect/http/HttpEffect";
import * as HttpServerRequest from "effect/http/HttpServerRequest";
import * as HttpServerResponse from "effect/http/HttpServerResponse";
import * as HttpApi from "effect/http-api/HttpApi";
import * as HttpApiClient from "effect/http-api/HttpApiClient";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as PubSub from "effect/PubSub";
import * as Queue from "effect/Queue";
import * as Redacted from "effect/Redacted";
import * as Ref from "effect/Ref";
import * as Schedule from "effect/Schedule";
import * as Schema from "effect/Schema";
import * as SqlClient from "effect/sql/SqlClient";
import * as Stream from "effect/Stream";

import * as EnvironmentAuth from "../auth/EnvironmentAuth.ts";
import { nodeLinkProof } from "../auth/nodeLinkProof.ts";
import * as ServerSecretStore from "../auth/ServerSecretStore.ts";
import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
import { LINK_EXPIRES_AT_HEADER } from "../mcp/McpInvocationContext.ts";
import { withoutParentSpan } from "../serverActivation.ts";
import * as ServerSettings from "../serverSettings.ts";
import * as PeerSsh from "./PeerSsh.ts";

export interface PeerLinkNode {
  readonly environmentId: EnvironmentId;
  readonly label: string;
  readonly address: PeerSshAddress;
}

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
const LINK_CLIENT_NAME_PREFIX = "rs3 · ";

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
    readonly link: (node: PeerLinkNode) => Effect.Effect<PeerLink, PeerLinkError>;
    /** Forgets the link here, then asks the peer to end its session. */
    readonly unlink: (
      environmentId: EnvironmentId,
    ) => Effect.Effect<{ readonly removed: boolean; readonly endedThere: boolean }, PeerLinkError>;
    /**
     * Keeps links to exactly these nodes, in the background: made when missing, moved when an
     * address changed, dropped from memory when a node is no longer named. `unlink` ends one for good.
     */
    readonly keep: (nodes: ReadonlyArray<PeerLinkNode>) => Effect.Effect<void>;
    /** The nodes with a stored link, whatever the group says. */
    readonly stored: Effect.Effect<ReadonlyArray<PeerLink>, PeerLinkError>;
    /** The group whose nodes may call this one. `NodeGroup` says so before the server takes requests. */
    readonly admit: (group: NodeGroup | null) => Effect.Effect<void>;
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

interface NodeLinkRow {
  readonly environment_id: string;
  readonly label: string;
  readonly ssh_address: string;
  readonly secret_name: string;
  readonly linked_at: string;
  readonly expires_at: string;
  readonly last_reached_at: string | null;
}

/** What the secret store holds of a link: its session, and the key its peer proves itself with. */
const LinkSecret = Schema.fromJsonString(
  Schema.Struct({ token: Schema.String, proofKey: Schema.String }),
);
const decodeSecret = Schema.decodeUnknownEffect(LinkSecret);
const encodeSecret = Schema.encodeEffect(LinkSecret);

const failStorage = (cause: unknown) =>
  Effect.logWarning("Link storage failed", { cause }).pipe(
    Effect.andThen(
      Effect.fail(
        new PeerLinkError({
          reason: "storage",
          message:
            "This node could not read or save its links to other nodes. Its log has the details.",
        }),
      ),
    ),
  );

const McpOAuthApi = HttpApi.make(EnvironmentHttpApi.identifier)
  .add(EnvironmentHttpApi.groups.mcpOAuth)
  .annotateMerge(EnvironmentHttpApi.annotations);

/** The redirect registered for a link. Nothing ever listens there: the code comes back in the response. */
const LINK_REDIRECT_URI = "http://127.0.0.1/rs3-peer-link";
/** What rs3 there gets to answer a short question once the tunnel is up. */
const ANSWER_TIMEOUT = Duration.seconds(10);
/** How often a link that nothing uses is checked, so its state says how the node is now. */
const CHECK_INTERVAL = Duration.seconds(30);
/** A server that restarts comes back on its port. Starting another one meanwhile would take its place. */
const RESTART_GRACE = Duration.seconds(20);

// Many machines ban an address for a while after a few refused sign-ins, and with it the user's own
// ssh from here. A refusal needs somebody to change something, so it can wait.
const RETRY_SLOWLY: ReadonlySet<PeerLinkFailureReason> = new Set(["ssh_auth", "ssh_host_key"]);
const retryDelay = (reason: PeerLinkFailureReason, failures: number) =>
  RETRY_SLOWLY.has(reason)
    ? Duration.seconds(Math.min(600, 10 * 4 ** (failures - 1)))
    : Duration.seconds(Math.min(60, 2 * 2 ** (failures - 1)));

interface LiveLink {
  readonly tunnel: PeerSsh.PeerTunnel;
  readonly link: PeerLink;
  readonly token: string;
  readonly proofKey: string;
  readonly capabilities: ExecutionEnvironmentCapabilities;
}

/** One node this one keeps a link to. */
interface Kept {
  readonly node: PeerLinkNode;
  readonly state: PeerLinkState;
  readonly live: LiveLink | undefined;
  /** Done when the try that runs now has ended, either way. */
  readonly settled: Deferred.Deferred<void>;
  /** Asks the background work to look at once: to try again, or to check a link that seems lost. */
  readonly wake: Queue.Queue<void>;
}

const make = Effect.gen(function* () {
  const { managedPolicy } = yield* ServerSettings.ServerSettingsService;
  const disabled = managedCapabilityDenial(managedPolicy, "linkedEnvironments");
  const sql = yield* SqlClient.SqlClient;
  const secrets = yield* ServerSecretStore.ServerSecretStore;
  const auth = yield* EnvironmentAuth.EnvironmentAuth;
  const environment = yield* ServerEnvironment.ServerEnvironment;
  const ssh = yield* PeerSsh.PeerSsh;
  const random = yield* SecureRandom.SecureRandom;
  const digest = yield* Digest.Digest;
  const mac = yield* Mac.Mac;
  // A redirect could carry a code or token out of the tunnel.
  const httpClient = HttpClient.transform(yield* HttpClient.HttpClient, (response) =>
    Effect.provideService(response, FetchHttpClient.RequestInit, { redirect: "manual" }),
  );
  const ownId = yield* environment.getEnvironmentId;

  const kept = new Map<EnvironmentId, Kept>();
  /** Nodes that called while the link to them failed, which is worth one early try. */
  const heardFrom = new Set<EnvironmentId>();
  const changes = yield* PubSub.unbounded<PeerLinkState>();
  const admitted = yield* Ref.make<NodeGroup | null>(null);
  const loops = yield* FiberMap.make<EnvironmentId>();
  const connecting = yield* KeyedLock.make<EnvironmentId>();

  const randomText = random.randomBytes(32).pipe(Effect.map(Base64Url.encode), Effect.orDie);

  const readRows = sql<NodeLinkRow>`SELECT * FROM node_links ORDER BY label, environment_id`.pipe(
    NodeSqliteClient.readOnly,
    Effect.catch(failStorage),
  );
  const readRow = (environmentId: EnvironmentId) =>
    sql<NodeLinkRow>`SELECT * FROM node_links WHERE environment_id = ${environmentId}`.pipe(
      NodeSqliteClient.readOnly,
      Effect.catch(failStorage),
      Effect.map((rows) => Option.fromNullishOr(rows[0])),
    );
  const toLink = (row: NodeLinkRow): PeerLink => ({
    environmentId: EnvironmentId.make(row.environment_id),
    label: row.label,
    address: row.ssh_address,
    linkedAt: DateTime.makeUnsafe(row.linked_at),
    expiresAt: DateTime.makeUnsafe(row.expires_at),
    lastReachedAt: row.last_reached_at === null ? null : DateTime.makeUnsafe(row.last_reached_at),
  });
  const readSecret = (secretName: string) =>
    secrets.get(secretName).pipe(
      Effect.catch(failStorage),
      Effect.flatMap(
        Option.match({
          onNone: () => Effect.succeedNone,
          onSome: (bytes) => decodeSecret(new TextDecoder().decode(bytes)).pipe(Effect.option),
        }),
      ),
    );

  /** Signs in to the peer's `/mcp` with a code made there: register, decide, exchange. */
  const signIn = Effect.fn("PeerLinks.signIn")(
    function* (baseUrl: string, code: Redacted.Redacted) {
      const client = yield* HttpApiClient.makeWith(McpOAuthApi, { httpClient, baseUrl });
      const refused = (message: string) =>
        new PeerLinkError({ reason: "rejected", message: `rs3 there refused: ${message}` });
      const self = yield* environment.getDescriptor;
      const registered = yield* client.mcpOAuth
        .register({
          payload: {
            client_name: `${LINK_CLIENT_NAME_PREFIX}${self.label}`,
            redirect_uris: [LINK_REDIRECT_URI],
            software_id: MCP_PEER_LINK_SOFTWARE_ID,
            rs3_environment_id: ownId,
          },
        })
        .pipe(
          Effect.catchIf(Schema.is(AuthMcpRegistrationError), (error) =>
            Effect.fail(refused(error.message)),
          ),
        );
      const verifier = yield* randomText;
      const challenge = Base64Url.encode(
        yield* digest.digest(Digest.sha256, new TextEncoder().encode(verifier)).pipe(Effect.orDie),
      );
      const state = yield* randomText;
      const resource = `${baseUrl}/mcp`;
      const decided = yield* client.mcpOAuth
        .decision({
          headers: {},
          payload: {
            authorization: {
              response_type: "code",
              client_id: registered.client_id,
              redirect_uri: LINK_REDIRECT_URI,
              code_challenge: challenge,
              code_challenge_method: "S256",
              state: Redacted.make(state),
              resource,
            },
            decision: { _tag: "pairing-code", access: "full-access", code: Redacted.value(code) },
          },
        })
        .pipe(
          Effect.catchTags({
            AuthMcpApprovalError: (error) => Effect.fail(refused(error.message)),
          }),
        );
      const redirect = URL.parse(decided.redirectTo)?.searchParams;
      const granted = redirect?.get("code");
      if (!granted || redirect?.get("state") !== state) {
        return yield* refused(redirect?.get("error_description") ?? "it did not approve the link.");
      }
      return yield* client.mcpOAuth
        .token({
          payload: {
            grant_type: "authorization_code",
            code: Redacted.make(granted),
            redirect_uri: LINK_REDIRECT_URI,
            client_id: registered.client_id,
            code_verifier: Redacted.make(verifier),
            resource,
          },
        })
        .pipe(
          Effect.catchIf(Schema.is(AuthMcpTokenError), (error) =>
            Effect.fail(refused(error.message)),
          ),
        );
    },
    Effect.timeout(ANSWER_TIMEOUT),
    // No cause: it can hold the code or the token.
    Effect.mapError((error) =>
      error._tag === "PeerLinkError"
        ? error
        : error._tag === "SchemaError"
          ? new PeerLinkError({
              reason: "incompatible",
              message: "rs3 there answers in a way this version does not understand. Update both.",
            })
          : new PeerLinkError({
              reason: "unreachable",
              message: "rs3 there stopped answering during the sign-in.",
            }),
    ),
  );

  const linkClient = (
    baseUrl: string,
    transformClient?: (client: HttpClient.HttpClient) => HttpClient.HttpClient,
  ) =>
    HttpApiClient.makeWith(LinkHttpApi, {
      baseUrl,
      httpClient: transformClient === undefined ? httpClient : transformClient(httpClient),
    });

  /**
   * Fails unless the server this node linked to answers. Its environment ID alone does not show
   * that: anybody can read it, and another account there can listen on the port once rs3 stops.
   */
  const verifyPeer = Effect.fn("PeerLinks.verifyPeer")(function* (
    tunnel: PeerSsh.PeerTunnel,
    proofKey: string,
  ) {
    const challenge = yield* randomText;
    const expected = yield* nodeLinkProof(proofKey, { port: tunnel.remotePort, challenge }).pipe(
      Effect.provideService(Mac.Mac, mac),
    );
    const client = yield* linkClient(tunnel.baseUrl);
    const { proof } = yield* client.proof
      .prove({ query: { environmentId: ownId, challenge } })
      .pipe(
        Effect.timeout(ANSWER_TIMEOUT),
        Effect.mapError(
          () =>
            // oxlint-disable-next-line rs3/require-error-cause -- a decode error can carry the response body, and this reaches clients
            new PeerLinkError({ reason: "unreachable", message: "rs3 there does not answer." }),
        ),
      );
    if (!Mac.timingSafeEqual(new TextEncoder().encode(proof), new TextEncoder().encode(expected))) {
      return yield* new PeerLinkError({
        reason: "wrong_environment",
        message: "Another program answers on the port of rs3 there. Nothing was sent to it.",
      });
    }
  });

  const recordExpiry: PeerLinks["Service"]["recordExpiry"] = (environmentId, expiresAt) =>
    sql`
      UPDATE node_links SET expires_at = ${DateTime.formatIso(expiresAt)}
      WHERE environment_id = ${environmentId} AND expires_at < ${DateTime.formatIso(expiresAt)}
    `.pipe(Effect.asVoid, Effect.ignoreCause({ log: true }));

  const authorized = (live: Pick<LiveLink, "tunnel" | "token" | "link">) =>
    linkClient(live.tunnel.baseUrl, (client) =>
      client.pipe(
        HttpClient.mapRequest(
          HttpClientRequest.setHeaders({
            authorization: `Bearer ${live.token}`,
            [LINK_ENVIRONMENT_HEADER]: ownId,
          }),
        ),
        // A used link is renewed there, which the answer tells.
        HttpClient.tap((response) =>
          Option.match(
            Option.filter(
              Option.flatMap(
                Option.fromNullishOr(response.headers[LINK_EXPIRES_AT_HEADER]),
                DateTime.make,
              ),
              (expiresAt) => !DateTime.Equivalence(expiresAt, live.link.expiresAt),
            ),
            {
              onNone: () => Effect.void,
              onSome: (expiresAt) =>
                recordExpiry(live.link.environmentId, DateTime.toUtc(expiresAt)),
            },
          ),
        ),
      ),
    );

  const store = Effect.fn("PeerLinks.store")(function* (
    link: PeerLink,
    secret: { readonly token: string; readonly proofKey: string },
  ) {
    // The secret goes under a name of its own before the row points at it, so both change together.
    const secretName = `node-link-${yield* randomText}`;
    yield* secrets
      .set(secretName, new TextEncoder().encode(yield* encodeSecret(secret).pipe(Effect.orDie)))
      .pipe(Effect.catch(failStorage));
    const previous = yield* readRow(link.environmentId).pipe(
      Effect.tap(
        () => sql`
          INSERT INTO node_links (
            environment_id, label, ssh_address, secret_name, linked_at, expires_at, last_reached_at
          ) VALUES (
            ${link.environmentId}, ${link.label}, ${link.address}, ${secretName},
            ${DateTime.formatIso(link.linkedAt)}, ${DateTime.formatIso(link.expiresAt)},
            ${DateTime.formatIso(link.linkedAt)}
          )
          ON CONFLICT (environment_id) DO UPDATE SET
            label = excluded.label,
            ssh_address = excluded.ssh_address,
            secret_name = excluded.secret_name,
            linked_at = excluded.linked_at,
            expires_at = excluded.expires_at,
            last_reached_at = excluded.last_reached_at,
            last_error = NULL
        `,
      ),
      Effect.catch(failStorage),
      Effect.onError(() => secrets.remove(secretName).pipe(Effect.ignore)),
    );
    // The peer ended the old session when it issued the new one.
    if (Option.isSome(previous)) {
      yield* secrets.remove(previous.value.secret_name).pipe(Effect.ignore);
    }
  });

  /** Whether the peer takes this session. Not being in its group yet is a failure, not a no. */
  const sessionWorks = Effect.fnUntraced(function* (
    live: Pick<LiveLink, "tunnel" | "token" | "link">,
  ) {
    const client = yield* authorized(live);
    return yield* client.group.read({ headers: {} }).pipe(
      Effect.timeout(ANSWER_TIMEOUT),
      Effect.as(true),
      Effect.catch((error) =>
        error._tag === "LinkUnauthorizedError" && error.reason === "session"
          ? Effect.succeed(false)
          : Effect.fail(fromCallError(error)),
      ),
    );
  });

  const fromCallError = (error: { readonly _tag: string; readonly message: string }) => {
    switch (error._tag) {
      case "PeerLinkError":
        return error as PeerLinkError;
      case "LinkUnauthorizedError":
        return new PeerLinkError({
          reason: (error as LinkUnauthorizedError).reason === "disabled" ? "disabled" : "rejected",
          message: error.message,
        });
      case "SchemaError":
        return new PeerLinkError({
          reason: "incompatible",
          message: "rs3 there answers in a way this version does not understand. Update both.",
        });
      default:
        return new PeerLinkError({
          reason: "unreachable",
          message: "The connection to rs3 there was lost.",
        });
    }
  };

  /** Everything from nothing to a link that works: tunnel, identity, session. */
  const connect = Effect.fn("PeerLinks.connect")(function* (node: PeerLinkNode) {
    const { environmentId, address } = node;
    if (environmentId === ownId) {
      return yield* new PeerLinkError({ reason: "self", message: "That is this node itself." });
    }
    const tunnel = yield* ssh.tunnel({ environmentId, address });
    const peer = yield* PeerSsh.describePeer(httpClient, tunnel.baseUrl);
    if (peer.environmentId !== environmentId) {
      yield* ssh.close(environmentId);
      return yield* new PeerLinkError({
        reason: "wrong_environment",
        message: `${address} is another node, ${peer.label}.`,
      });
    }
    if (peer.capabilities.nodeGroups !== true) {
      return yield* new PeerLinkError({
        reason: "incompatible",
        message: `rs3 on ${peer.label} is a version without node groups. Update it.`,
      });
    }
    const now = yield* DateTime.now;
    const row = Option.getOrUndefined(yield* readRow(environmentId));
    const secret =
      row === undefined || DateTime.isLessThanOrEqualTo(DateTime.makeUnsafe(row.expires_at), now)
        ? undefined
        : Option.getOrUndefined(yield* readSecret(row.secret_name));
    if (row !== undefined && secret !== undefined) {
      yield* verifyPeer(tunnel, secret.proofKey);
      const link: PeerLink = {
        ...toLink(row),
        label: peer.label,
        address,
        lastReachedAt: now,
      };
      const live = { tunnel, link, ...secret, capabilities: peer.capabilities };
      if (yield* sessionWorks(live)) {
        yield* sql`
          UPDATE node_links SET
            label = ${link.label}, ssh_address = ${address},
            last_reached_at = ${DateTime.formatIso(now)}, last_error = NULL
          WHERE environment_id = ${environmentId}
        `.pipe(Effect.catch(failStorage));
        return live;
      }
    }
    // Being let in over SSH as a member of the group is what counts. The session follows from it.
    const { code, proofKey } = yield* ssh.pairingCode({ environmentId, address }, ownId);
    yield* verifyPeer(tunnel, Redacted.value(proofKey));
    const issued = yield* signIn(tunnel.baseUrl, code);
    const link: PeerLink = {
      environmentId,
      label: peer.label,
      address,
      linkedAt: now,
      expiresAt: DateTime.add(now, { seconds: issued.expires_in }),
      lastReachedAt: now,
    };
    const fresh = { token: issued.access_token, proofKey: Redacted.value(proofKey) };
    yield* store(link, fresh);
    return { tunnel, link, ...fresh, capabilities: peer.capabilities } satisfies LiveLink;
  });

  const update = (environmentId: EnvironmentId, change: (entry: Kept) => Kept) =>
    Effect.suspend(() => {
      const entry = kept.get(environmentId);
      if (entry === undefined) return Effect.void;
      const next = change(entry);
      kept.set(environmentId, next);
      return next.state === entry.state ? Effect.void : PubSub.publish(changes, next.state);
    });

  const attempt = Effect.fn("PeerLinks.attempt")(
    function* (node: PeerLinkNode) {
      const { environmentId } = node;
      yield* update(environmentId, (entry) => ({
        ...entry,
        live: undefined,
        settled: Deferred.isDoneUnsafe(entry.settled) ? Deferred.makeUnsafe<void>() : entry.settled,
        state:
          entry.state.status === "connecting"
            ? entry.state
            : { ...entry.state, status: "connecting" },
      }));
      const result = yield* connect(node).pipe(Effect.result);
      const since = yield* DateTime.now;
      const before = kept.get(environmentId)?.state;
      if (result._tag === "Success") {
        heardFrom.delete(environmentId);
        yield* update(environmentId, (entry) => ({
          ...entry,
          live: result.success,
          state: {
            environmentId,
            address: node.address,
            status: "connected",
            failure: null,
            since,
          },
        }));
        yield* Effect.logInfo("Linked to a node", {
          environmentId,
          label: result.success.link.label,
        });
      } else {
        const { reason, message } = result.failure;
        const same = before?.failure?.reason === reason;
        yield* update(environmentId, (entry) => ({
          ...entry,
          state: {
            environmentId,
            address: node.address,
            status: "failed",
            failure: { reason, message },
            since: same ? entry.state.since : since,
          },
        }));
        if (!same)
          yield* Effect.logWarning("A node cannot be reached", { environmentId, reason, message });
      }
      const settled = kept.get(environmentId)?.settled;
      if (settled !== undefined) yield* Deferred.succeed(settled, undefined);
      return result;
    },
    (effect, node) => connecting.withLock(node.environmentId, effect),
  );

  /** Until the link is lost. A server that restarts gets time to come back first. */
  const watch = Effect.fnUntraced(function* (environmentId: EnvironmentId) {
    const check = Effect.gen(function* () {
      const live = kept.get(environmentId)?.live;
      if (live === undefined) return yield* Effect.fail("lost" as const);
      yield* verifyPeer(live.tunnel, live.proofKey);
    });
    const wake = kept.get(environmentId)?.wake;
    if (wake === undefined) return;
    yield* Effect.raceFirst(
      ssh.awaitClosed(environmentId),
      Queue.take(wake).pipe(
        Effect.timeoutOption(CHECK_INTERVAL),
        Effect.andThen(
          check.pipe(
            Effect.retry({
              while: (error) => error !== "lost" && error.reason === "unreachable",
              schedule: Schedule.spaced("2 seconds"),
            }),
            // In all, so a node that stopped answering is not waited for longer than one that refuses.
            Effect.timeout(RESTART_GRACE),
          ),
        ),
        Effect.forever,
        Effect.ignore,
      ),
    );
    yield* ssh.close(environmentId);
  });

  // Untraced: it runs for as long as the node is kept, and each try has a span of its own.
  const run = Effect.fnUntraced(function* (node: PeerLinkNode) {
    let failures = 0;
    while (true) {
      // `link` may have connected it already.
      const current = kept.get(node.environmentId);
      if (current === undefined) return;
      const reason =
        current.live !== undefined
          ? undefined
          : yield* attempt(node).pipe(
              Effect.map((result) =>
                result._tag === "Success" ? undefined : result.failure.reason,
              ),
            );
      if (reason === undefined) {
        failures = 0;
        yield* watch(node.environmentId);
        yield* update(node.environmentId, (entry) => ({ ...entry, live: undefined }));
        continue;
      }
      failures += 1;
      yield* Queue.take(current.wake).pipe(Effect.timeoutOption(retryDelay(reason, failures)));
    }
  });

  const add = Effect.fnUntraced(function* (node: PeerLinkNode) {
    const since = yield* DateTime.now;
    kept.set(node.environmentId, {
      node,
      live: undefined,
      settled: Deferred.makeUnsafe<void>(),
      wake: yield* Queue.sliding<void>(1),
      state: {
        environmentId: node.environmentId,
        address: node.address,
        status: "connecting",
        failure: null,
        since,
      },
    });
  });
  const drop = Effect.fnUntraced(function* (environmentId: EnvironmentId) {
    kept.delete(environmentId);
    yield* FiberMap.remove(loops, environmentId);
    yield* ssh.close(environmentId);
  });
  const start = (node: PeerLinkNode) =>
    FiberMap.run(loops, node.environmentId, withoutParentSpan(run(node))).pipe(Effect.asVoid);

  const keep: PeerLinks["Service"]["keep"] = Effect.fn("PeerLinks.keep")(function* (nodes) {
    if (disabled !== undefined) return;
    const wanted = new Map(nodes.map((node) => [node.environmentId, node]));
    for (const environmentId of kept.keys()) {
      if (!wanted.has(environmentId)) yield* drop(environmentId);
    }
    for (const node of wanted.values()) {
      const entry = kept.get(node.environmentId);
      if (entry?.node.address === node.address) {
        // The group changed, and with it perhaps what the node refused this one for.
        if (entry.state.status === "failed") yield* Queue.offer(entry.wake, undefined);
        continue;
      }
      if (entry !== undefined) yield* drop(node.environmentId);
      yield* add(node);
      yield* start(node);
    }
  }, Effect.uninterruptible);

  const link: PeerLinks["Service"]["link"] = Effect.fn("PeerLinks.link")(function* (node) {
    if (disabled !== undefined) {
      return yield* new PeerLinkError({ reason: "disabled", message: disabled });
    }
    yield* drop(node.environmentId);
    yield* add(node);
    return yield* attempt(node).pipe(
      Effect.flatMap(Effect.fromResult),
      Effect.map(({ link }) => link),
      Effect.tap(() => start(node)),
      Effect.onError(() => drop(node.environmentId)),
    );
  });

  const revokeAtPeer = Effect.fn("PeerLinks.revokeAtPeer")(
    function* (live: LiveLink) {
      yield* verifyPeer(live.tunnel, live.proofKey);
      const client = yield* HttpApiClient.makeWith(McpOAuthApi, {
        httpClient,
        baseUrl: live.tunnel.baseUrl,
      });
      yield* client.mcpOAuth.revoke({ payload: { token: Redacted.make(live.token) } });
      return true;
    },
    Effect.timeout(ANSWER_TIMEOUT),
    Effect.catchCause((cause) =>
      Effect.logDebug("The node did not end the link's session", { cause }).pipe(Effect.as(false)),
    ),
  );

  const unlink: PeerLinks["Service"]["unlink"] = Effect.fn("PeerLinks.unlink")(
    function* (environmentId) {
      const live = kept.get(environmentId)?.live;
      const deleted = yield* sql<{ secret_name: string }>`
        DELETE FROM node_links WHERE environment_id = ${environmentId} RETURNING secret_name
      `.pipe(Effect.catch(failStorage));
      for (const row of deleted) {
        yield* secrets.remove(row.secret_name).pipe(Effect.catch(failStorage));
      }
      const endedThere = live === undefined ? false : yield* revokeAtPeer(live);
      yield* drop(environmentId);
      return { removed: deleted.length > 0, endedThere };
    },
  );

  const failureOf = (entry: Kept, failure: NonNullable<PeerLinkState["failure"]>) =>
    new PeerLinkError({
      reason: failure.reason,
      message: `${entry.node.label}: ${failure.message}`,
    });

  /** The link ready to use, waiting for a first try or a reconnection that runs now. */
  const liveLink = Effect.fnUntraced(function* (environmentId: EnvironmentId) {
    if (disabled !== undefined) {
      return yield* new PeerLinkError({ reason: "disabled", message: disabled });
    }
    let entry = kept.get(environmentId);
    if (entry !== undefined && entry.live === undefined && entry.state.status === "connecting") {
      yield* Deferred.await(entry.settled).pipe(Effect.timeoutOption("20 seconds"));
      entry = kept.get(environmentId);
    }
    if (entry === undefined) {
      return yield* new PeerLinkError({
        reason: "unknown_link",
        message: `${environmentId} is no node of this one's group. rs3_environment_links lists them.`,
      });
    }
    if (entry.live === undefined) {
      return yield* failureOf(
        entry,
        entry.state.failure ?? {
          reason: "ssh_unreachable",
          message: "It is still being connected.",
        },
      );
    }
    const { live } = entry;
    yield* verifyPeer(live.tunnel, live.proofKey).pipe(
      Effect.tapError(() => Queue.offer(entry.wake, undefined)),
      Effect.mapError((error) => failureOf(entry, error)),
    );
    return { live, entry };
  });

  const resolve: PeerLinks["Service"]["resolve"] = Effect.fn("PeerLinks.resolve")(
    function* (environmentId) {
      const { live } = yield* liveLink(environmentId);
      return {
        link: live.link,
        url: live.tunnel.baseUrl,
        token: live.token,
        capabilities: live.capabilities,
      };
    },
  );

  const isAnswer = Schema.is(Schema.Union([LinkRefusedError, LinkFailedError]));

  const call: PeerLinks["Service"]["call"] = Effect.fn("PeerLinks.call")(
    function* (environmentId, use) {
      const { live, entry } = yield* liveLink(environmentId);
      const client = yield* authorized(live);
      return yield* use(client).pipe(
        Effect.mapError((error) =>
          isAnswer(error)
            ? error
            : failureOf(entry, fromCallError(error as { _tag: string; message: string })),
        ),
        Effect.tapError((error) =>
          recordOutcome(environmentId, { error: error._tag === "PeerLinkError" ? error : null }),
        ),
      );
    },
    // Once: a refused session ran nothing there, and is replaced meanwhile.
    Effect.retry({
      times: 1,
      while: (error) => error._tag === "PeerLinkError" && error.reason === "rejected",
    }),
    // Callers give up on a silent node by interrupting. That says as much as a lost connection.
    (effect, environmentId) =>
      Effect.onInterrupt(effect, () =>
        Effect.suspend(() => {
          const entry = kept.get(environmentId);
          return entry?.live === undefined ? Effect.void : Queue.offer(entry.wake, undefined);
        }),
      ),
  );

  const recordOutcome: PeerLinks["Service"]["recordOutcome"] = (environmentId, { error }) =>
    Effect.suspend(() => {
      const entry = kept.get(environmentId);
      if (error === null || entry === undefined) return Effect.void;
      // A session it no longer takes: whoever calls next waits until it is signed in again.
      const lost =
        error.reason === "rejected" && entry.live !== undefined
          ? update(environmentId, (current) => ({
              ...current,
              live: undefined,
              settled: Deferred.makeUnsafe<void>(),
              state: { ...current.state, status: "connecting" },
            }))
          : Effect.void;
      return Effect.andThen(lost, Queue.offer(entry.wake, undefined)).pipe(Effect.asVoid);
    });

  const revokeCaller: PeerLinks["Service"]["revokeCaller"] = Effect.fn("PeerLinks.revokeCaller")(
    function* (environmentId) {
      yield* auth.revokeNodeLink(environmentId).pipe(Effect.catch(failStorage));
    },
  );

  const authenticate: PeerLinks["Service"]["authenticate"] = Effect.fn("PeerLinks.authenticate")(
    function* (request) {
      if (disabled !== undefined) {
        return yield* new LinkUnauthorizedError({ reason: "disabled", message: disabled });
      }
      const noSession = new LinkUnauthorizedError({
        reason: "session",
        message: "This node does not take that session.",
      });
      const session = yield* auth
        .authenticateMcpClient(request)
        .pipe(
          Effect.catch((error): Effect.Effect<never, LinkUnauthorizedError | LinkFailedError> =>
            EnvironmentAuth.isServerAuthCredentialError(error)
              ? Effect.fail(noSession)
              : Effect.logError("Could not check a link's session.", { cause: error }).pipe(
                  Effect.andThen(
                    Effect.fail(
                      new LinkFailedError({ message: "The session could not be checked." }),
                    ),
                  ),
                ),
          ),
        );
      const environmentId = session.linkedEnvironmentId;
      if (
        environmentId === undefined ||
        request.headers[LINK_ENVIRONMENT_HEADER] !== environmentId
      ) {
        return yield* noSession;
      }
      const group = yield* Ref.get(admitted);
      const member = group?.members.find((node) => node.environmentId === environmentId);
      // A node in no group hears of its first one from whoever signed in over SSH. Nothing else.
      const joining = group === null && request.url.split("?")[0] === "/api/links/group";
      if (member === undefined && !joining) {
        return yield* new LinkUnauthorizedError({
          reason: "not_in_group",
          message: "This node is in no group with the one that calls.",
        });
      }
      if (session.linkExpiresAt !== undefined) {
        const expiresAt = DateTime.formatIso(session.linkExpiresAt);
        yield* HttpEffect.appendPreResponseHandler((_request, response) =>
          Effect.succeed(HttpServerResponse.setHeader(response, LINK_EXPIRES_AT_HEADER, expiresAt)),
        ).pipe(Effect.provideService(HttpServerRequest.HttpServerRequest, request));
      }
      // It is there and lets this node talk to it, so a link the other way is worth a try now.
      const entry = kept.get(environmentId);
      if (entry?.state.status === "failed" && !heardFrom.has(environmentId)) {
        heardFrom.add(environmentId);
        yield* Queue.offer(entry.wake, undefined);
      }
      return {
        environmentId,
        sessionId: session.sessionId,
        label: member?.label ?? session.label,
      };
    },
  );

  const admit: PeerLinks["Service"]["admit"] = Effect.fn("PeerLinks.admit")(function* (group) {
    yield* Ref.set(admitted, group);
  });
  const get: PeerLinks["Service"]["get"] = Effect.fn("PeerLinks.get")(function* (environmentId) {
    return Option.map(yield* readRow(environmentId), toLink);
  });

  return PeerLinks.of({
    disabled,
    link,
    keep,
    stored: Effect.map(readRows, (rows) => rows.map(toLink)),
    admit,
    unlink,
    revokeCaller,
    get,
    states: Effect.sync(() => [...kept.values()].map((entry) => entry.state)),
    changes: Stream.fromPubSub(changes),
    resolve,
    call,
    recordOutcome,
    recordExpiry,
    authenticate,
  });
});

export const layer = Layer.effect(PeerLinks, make);
