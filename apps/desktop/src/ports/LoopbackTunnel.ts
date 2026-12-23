// Forwards ports of another environment to this machine: each connection rides one WebSocket to
// the environment's /api/preview/tunnel.
import * as NodeSocket from "@effect/platform-node/NodeSocket";
import * as NodeSocketServer from "@effect/platform-node/NodeSocketServer";
import * as NodeWS from "@effect/platform-node/NodeWS";
import type {
  DesktopPortForward,
  DesktopPreviewTunnelAccessRequest,
  EnvironmentId,
} from "@t3tools/contracts";
import * as HostProcess from "@t3tools/shared/HostProcess";
import * as NetService from "@t3tools/shared/Net";
import type { NonEmptyReadonlyArray } from "effect/Array";
import * as Context from "effect/Context";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as NetAddress from "effect/net/NetAddress";
import * as Option from "effect/Option";
import * as Result from "effect/Result";
import * as Schema from "effect/Schema";
import * as SecureRandom from "effect/crypto/SecureRandom";
import * as Scope from "effect/Scope";
import * as Semaphore from "effect/Semaphore";
import { ChildProcess, ChildProcessSpawner } from "effect/process";
import * as Socket from "effect/socket/Socket";

import * as ElectronWindow from "../electron/ElectronWindow.ts";
import { PREVIEW_TUNNEL_ACCESS_REQUEST_CHANNEL } from "../ipc/channels.ts";

const ACCESS_TIMEOUT = "15 seconds";
const PROBE_TIMEOUT = "3 seconds";
const MAX_FORWARD_CONNECTIONS = 64;
const CONNECT_TIMEOUT = "10 seconds";
const OWNER_LOOKUP_TIMEOUT = "5 seconds";
const EPHEMERAL_BIND_ATTEMPTS = 8;

// A fully qualified `localhost.` keeps its trailing dot.
const isLoopbackName = (typed: string) => {
  const name = typed.replace(/\.$/, "");
  return (
    name === "localhost" ||
    name.endsWith(".localhost") ||
    Result.match(NetAddress.ipFromString(name), {
      onSuccess: NetAddress.isLoopback,
      onFailure: () => false,
    })
  );
};

// Over an SSH forward the environment's own origin is a loopback port here, and signed asset
// URLs point at it. That port is the environment, not one of its loopback servers.
const tunnelEndpoint = (tunnelUrl: string) => {
  const url = new URL(tunnelUrl);
  return {
    host: url.hostname.replace(/^\[|\]$/g, ""),
    port: Number(url.port || (url.protocol === "wss:" ? 443 : 80)),
  };
};

const isTunnelEndpoint = (tunnelUrl: string, port: number) => {
  const endpoint = tunnelEndpoint(tunnelUrl);
  return isLoopbackName(endpoint.host) && endpoint.port === port;
};

/** Opens a connection to the destination; `ws` pauses its socket, so a slow page slows the tunnel. */
/** Set by the environment's /api/preview/tunnel when it reached the port and nothing listens. */
const PORT_REFUSED_HEADER = "x-t3-tunnel-port-refused";

const dialDestination = Effect.fn("LoopbackTunnel.dialDestination")(function* (
  tunnelUrl: string,
  port: number,
  onPortRefused?: () => void,
) {
  if (isTunnelEndpoint(tunnelUrl, port)) {
    const endpoint = yield* NodeSocket.makeNet({
      ...tunnelEndpoint(tunnelUrl),
      openTimeout: CONNECT_TIMEOUT,
    });
    return { pull: yield* Socket.readerBytes(endpoint), writer: yield* endpoint.writer };
  }
  const url = new URL(tunnelUrl);
  url.searchParams.set("port", String(port));
  const tunnel = yield* Effect.acquireRelease(
    Effect.sync(() => {
      // Closing before the handshake finishes emits an error after Socket's listeners are gone.
      const tunnel = new NodeWS.WebSocket(url).on("error", () => undefined);
      if (onPortRefused) {
        tunnel.on("unexpected-response", (_request, response) => {
          if (response.headers[PORT_REFUSED_HEADER] !== undefined) onPortRefused();
          // Handled here, so `ws` leaves aborting the handshake to us.
          tunnel.terminate();
        });
      }
      return tunnel;
    }),
    (tunnel) => Effect.sync(() => tunnel.close()),
  );
  const socket = yield* Socket.fromWebSocket(Effect.succeed(tunnel), {
    openTimeout: CONNECT_TIMEOUT,
  });
  // Effect's WebSocket writer never waits for the send buffer; `ws` calls back once it is written.
  const sendAll = (chunks: NonEmptyReadonlyArray<Uint8Array>) =>
    Effect.callback<void>((resume) => {
      const last = chunks.length - 1;
      chunks.forEach((chunk, index) =>
        tunnel.send(chunk, index === last ? () => resume(Effect.void) : undefined),
      );
    });
  return {
    pull: yield* Socket.readerBytes(socket),
    writer: { write: (chunk: Uint8Array) => sendAll([chunk]), writeAll: sendAll },
  };
});

const TCP_TABLES = ["/proc/net/tcp", "/proc/net/tcp6"];

// Rows read `sl local_address rem_address st queues timer retransmits uid ...`, with addresses
// as HEXIP:HEXPORT and IPv4 bytes in little-endian order; tcp6 holds IPv4 as ::ffff:a.b.c.d.
const procAddresses = (ip: string, port: number) => {
  const octets = ip
    .replace(/^::ffff:/i, "")
    .split(".")
    .map(Number);
  const v4 = octets
    .reverse()
    .map((octet) => octet.toString(16).padStart(2, "0"))
    .join("")
    .toUpperCase();
  const hexPort = port.toString(16).padStart(4, "0").toUpperCase();
  return [`${v4}:${hexPort}`, `0000000000000000FFFF0000${v4}:${hexPort}`];
};

/** The owner of the row whose local end is the client and remote end is the listener. */
const connectionOwner = (
  tables: ReadonlyArray<string>,
  client: { readonly address: string; readonly port: number },
  listener: { readonly address: string; readonly port: number },
) => {
  const clientEnds = procAddresses(client.address, client.port);
  const listenerEnds = procAddresses(listener.address, listener.port);
  for (const line of tables.flatMap((table) => table.split("\n").slice(1))) {
    const [, local, remote, , , , , uid] = line.trim().split(/\s+/);
    if (
      local !== undefined &&
      remote !== undefined &&
      clientEnds.includes(local.toUpperCase()) &&
      listenerEnds.includes(remote.toUpperCase())
    ) {
      return Number(uid);
    }
  }
  return undefined;
};

interface ConnectionEnd {
  readonly address: string;
  readonly port: number;
}

/**
 * The owner of the client's socket in `lsof -F un`, which prints a process as `p<pid>` and
 * `u<uid>`, then each of its sockets as `n<local>-><remote>`. Without root it lists this user's
 * processes only, so another user's client has no row.
 */
const lsofConnectionOwner = (output: string, client: ConnectionEnd, listener: ConnectionEnd) => {
  const socket = `n${client.address}:${client.port}->${listener.address}:${listener.port}`;
  let owner: number | undefined;
  for (const line of output.split("\n").map((line) => line.trim())) {
    if (line.startsWith("p")) owner = undefined;
    else if (line.startsWith("u")) owner = Number(line.slice(1));
    else if (line === socket) return owner;
  }
  return undefined;
};

const pump =
  /* Runs for the life of the connection; a span per direction adds no diagnostic value. */
  Effect.fnUntraced(function* (
    pull: Effect.Effect<NonEmptyReadonlyArray<Uint8Array>, Socket.SocketError>,
    writeAll: (
      chunks: NonEmptyReadonlyArray<Uint8Array>,
    ) => Effect.Effect<void, Socket.SocketError>,
  ) {
    while (true) yield* writeAll(yield* pull);
  });

export class LoopbackTunnelForwardError extends Schema.TaggedError<LoopbackTunnelForwardError>()(
  "LoopbackTunnelForwardError",
  { environmentId: Schema.String, port: Schema.Number, cause: Schema.Defect() },
) {
  override get message(): string {
    return `Failed to forward port ${this.port} of environment "${this.environmentId}".`;
  }
}

export class LoopbackTunnelUnavailableError extends Schema.TaggedError<LoopbackTunnelUnavailableError>()(
  "LoopbackTunnelUnavailableError",
  { environmentId: Schema.String },
) {
  override get message(): string {
    return `Environment "${this.environmentId}" can't be reached through the tunnel right now.`;
  }
}

export class LoopbackTunnelSameMachineError extends Schema.TaggedError<LoopbackTunnelSameMachineError>()(
  "LoopbackTunnelSameMachineError",
  { environmentId: Schema.String, port: Schema.Number },
) {
  override get message(): string {
    return `This environment runs on this computer, so localhost:${this.port} already reaches it.`;
  }
}

export class LoopbackTunnel extends Context.Service<
  LoopbackTunnel,
  {
    readonly resolveAccess: (input: {
      readonly requestId: string;
      readonly url: string | null;
    }) => Effect.Effect<void>;
    /** Listens on this machine's loopback, on the same port when it is free. */
    readonly forward: (input: {
      readonly environmentId: EnvironmentId;
      readonly remotePort: number;
    }) => Effect.Effect<
      DesktopPortForward,
      LoopbackTunnelForwardError | LoopbackTunnelSameMachineError | LoopbackTunnelUnavailableError
    >;
    readonly stopForward: (input: {
      readonly environmentId: EnvironmentId;
      readonly remotePort: number;
    }) => Effect.Effect<void>;
    readonly forwards: Effect.Effect<ReadonlyArray<DesktopPortForward>>;
    /** Whether the environment's loopback is this machine's, so forwarding would only loop. */
    readonly sharesLoopback: (
      environmentId: EnvironmentId,
    ) => Effect.Effect<boolean, LoopbackTunnelUnavailableError>;
    readonly subscribeForwards: (
      listener: (forwards: ReadonlyArray<DesktopPortForward>) => Effect.Effect<void>,
    ) => Effect.Effect<void, never, Scope.Scope>;
  }
>()("@t3tools/desktop/ports/LoopbackTunnel") {}

const make = Effect.gen(function* () {
  const electronWindow = yield* ElectronWindow.ElectronWindow;
  const fileSystem = yield* FileSystem.FileSystem;
  const platform = yield* HostProcess.Platform;
  const userId = yield* HostProcess.UserId;
  const spawner = yield* ChildProcessSpawner.ChildProcessSpawner;
  const random = yield* SecureRandom.SecureRandom;
  const net = yield* NetService.NetService;
  const listenerScope = yield* Effect.scope;
  const forwarding = yield* Semaphore.make(1);
  const forwarded = new Map<
    string,
    { readonly forward: DesktopPortForward; readonly scope: Scope.Closeable }
  >();
  const forwardListeners = new Set<
    (forwards: ReadonlyArray<DesktopPortForward>) => Effect.Effect<void>
  >();
  const pending = new Map<string, Deferred.Deferred<string | null>>();
  let requestCount = 0;

  // The renderer owns environment credentials and the selected route, so it is asked per
  // connection; it decides how long a ticket is reused.
  const requestAccess = Effect.fn("LoopbackTunnel.requestAccess")(function* (
    environmentId: string,
  ) {
    const window = yield* electronWindow.currentMainOrFirst;
    if (Option.isNone(window) || window.value.isDestroyed()) return null;
    const requestId = `preview-tunnel-${requestCount++}`;
    const answer = yield* Deferred.make<string | null>();
    pending.set(requestId, answer);
    window.value.webContents.send(PREVIEW_TUNNEL_ACCESS_REQUEST_CHANNEL, {
      requestId,
      environmentId,
    } as DesktopPreviewTunnelAccessRequest);
    return yield* Deferred.await(answer).pipe(
      Effect.timeoutOption(ACCESS_TIMEOUT),
      Effect.map(Option.getOrNull),
      Effect.ensuring(Effect.sync(() => pending.delete(requestId))),
    );
  });

  /** What the command printed, or nothing when it could not run or took too long. */
  const commandOutput = (command: string, args: ReadonlyArray<string>) =>
    spawner.string(ChildProcess.make(command, args, { stdin: "ignore", stderr: "ignore" })).pipe(
      Effect.timeoutOption(OWNER_LOOKUP_TIMEOUT),
      Effect.map(Option.getOrElse(() => "")),
      Effect.orElseSucceed(() => ""),
    );

  const isOwnLinuxConnection = Effect.fn("LoopbackTunnel.isOwnLinuxConnection")(function* (
    client: ConnectionEnd,
    listener: ConnectionEnd,
  ) {
    const tables = yield* Effect.forEach(TCP_TABLES, (path) =>
      fileSystem.readFileString(path).pipe(Effect.orElseSucceed(() => "")),
    );
    const owner = connectionOwner(tables, client, listener);
    return owner !== undefined && owner === userId;
  });

  const isOwnMacConnection = Effect.fn("LoopbackTunnel.isOwnMacConnection")(function* (
    client: ConnectionEnd,
    listener: ConnectionEnd,
  ) {
    const sockets = yield* commandOutput("/usr/sbin/lsof", [
      "-nP",
      `-iTCP@${client.address}:${client.port}`,
      "-F",
      "un",
    ]);
    const owner = lsofConnectionOwner(sockets, client, listener);
    return owner !== undefined && owner === userId;
  });

  // A plain forwarded port cannot authenticate its clients, so on Linux and
  // macOS a listener serves only clients of this OS user, and a connection whose owner cannot be
  // read is refused. Windows and other platforms have no owner check.
  const isOwnConnection = Effect.fn("LoopbackTunnel.isOwnConnection")(function* () {
    if (platform !== "linux" && platform !== "darwin") return true;
    const connection = yield* Effect.serviceOption(NodeSocket.NetSocket);
    if (Option.isNone(connection)) return false;
    const { remoteAddress, remotePort, localAddress, localPort } = connection.value;
    if (!remoteAddress || !remotePort || !localAddress || !localPort) return false;
    // A dual-stack socket reports an IPv4 peer as ::ffff:a.b.c.d; the lookups print it plain.
    const plain = (address: string) => address.replace(/^::ffff:/i, "");
    const client = { address: plain(remoteAddress), port: remotePort };
    const listener = { address: plain(localAddress), port: localPort };
    return platform === "linux"
      ? yield* isOwnLinuxConnection(client, listener)
      : yield* isOwnMacConnection(client, listener);
  });

  /** Serves one connection to a forwarded port; closes it when the environment is out of reach. */
  const serveForward = (environmentId: string, port: number) => {
    let active = 0;
    return Effect.fn("LoopbackTunnel.serveForward")(
      function* (socket: Socket.Socket) {
        // Acquiring the socket ties it to this scope, so returning early closes it.
        const pull = yield* Socket.readerBytes(socket);
        const writer = yield* socket.writer;
        // Closed at once, so a page hammering the port can't queue tunnels and access requests.
        if (active >= MAX_FORWARD_CONNECTIONS) return;
        active++;
        yield* Effect.addFinalizer(() => Effect.sync(() => active--));
        if (!(yield* isOwnConnection())) return;
        const tunnelUrl = yield* requestAccess(environmentId);
        if (tunnelUrl === null) return;
        const destination = yield* dialDestination(tunnelUrl, port);
        return yield* Effect.raceFirst(
          pump(pull, destination.writer.writeAll),
          pump(destination.pull, writer.writeAll),
        );
      },
      Effect.scoped,
      (effect) => Effect.ignoreCause(effect),
    );
  };

  /**
   * Whether the environment's loopback is this machine's, by tunnelling a nonce to a local probe.
   * A forward there would accept the environment's own dials and loop through the tunnel.
   */
  const sharesLoopback = Effect.fn("LoopbackTunnel.sharesLoopback")(function* (
    environmentId: string,
  ) {
    const tunnelUrl = yield* requestAccess(environmentId);
    // Without access the answer is unknown, not "another machine": a forward could loop later.
    if (tunnelUrl === null) return yield* new LoopbackTunnelUnavailableError({ environmentId });
    return yield* probeLoopback(environmentId, tunnelUrl);
  });

  /**
   * True only when the nonce reaches this machine's probe; false only on proof the environment
   * was reached and nothing listens on the probe port there. Anything else is unknown.
   */
  const probeLoopback = Effect.fn("LoopbackTunnel.probeLoopback")(
    function* (environmentId: string, tunnelUrl: string) {
      const unavailable = new LoopbackTunnelUnavailableError({ environmentId });
      const nonce = new TextEncoder().encode(yield* random.uuidV4());
      const arrived = yield* Deferred.make<void>();
      const probe = yield* NodeSocketServer.make({ port: 0, host: "127.0.0.1" });
      yield* probe
        .run(
          Effect.fnUntraced(
            function* (socket: Socket.Socket) {
              const pull = yield* Socket.readerBytes(socket);
              let received = Buffer.alloc(0);
              while (received.length < nonce.length) {
                received = Buffer.concat([received, ...(yield* pull)]);
              }
              if (received.subarray(0, nonce.length).equals(nonce)) {
                yield* Deferred.succeed(arrived, undefined);
              }
            },
            Effect.scoped,
            (effect) => Effect.ignoreCause(effect),
          ),
        )
        .pipe(Effect.forkScoped);
      let portRefused = false;
      const destination = yield* dialDestination(
        tunnelUrl,
        (probe.address as NetAddress.InetAddress).port,
        () => {
          portRefused = true;
        },
      ).pipe(Effect.option);
      if (Option.isNone(destination)) {
        if (portRefused) return false;
        return yield* unavailable;
      }
      yield* destination.value.writer.write(nonce);
      // An answer or a close means a service on another machine took the connection.
      const answer = yield* Effect.raceFirst(
        Deferred.await(arrived).pipe(Effect.as(true)),
        destination.value.pull.pipe(Effect.as(false)),
      ).pipe(Effect.timeoutOption(PROBE_TIMEOUT));
      if (Option.isNone(answer)) return yield* unavailable;
      return answer.value;
    },
    Effect.scoped,
    (effect, environmentId) =>
      effect.pipe(
        Effect.mapError((error) =>
          error._tag === "LoopbackTunnelUnavailableError"
            ? error
            : new LoopbackTunnelUnavailableError({ environmentId }),
        ),
      ),
  );

  const forwardKey = (environmentId: string, port: number) => `${environmentId}:${port}`;
  const currentForwards = () => [...forwarded.values()].map(({ forward }) => forward);
  const announceForwards = Effect.suspend(() => {
    const forwards = currentForwards();
    return Effect.forEach([...forwardListeners], (listener) => listener(forwards), {
      discard: true,
    });
  });

  // `localhost` also names ::1, and a server here on ::1 or :: does not collide with the
  // forward's 127.0.0.1 bind, so it would keep answering `localhost` in place of the forward.
  const servedOverIpv6 = (port: number) =>
    Effect.forEach(["::1", "::"], (host) => net.canListenOnHost(port, host)).pipe(
      Effect.map((free) => free.includes(false)),
    );

  const forward: LoopbackTunnel["Service"]["forward"] = Effect.fn("LoopbackTunnel.forward")(
    function* ({ environmentId, remotePort }) {
      const existing = forwarded.get(forwardKey(environmentId, remotePort));
      if (existing) return existing.forward;
      if (yield* sharesLoopback(environmentId)) {
        return yield* new LoopbackTunnelSameMachineError({ environmentId, port: remotePort });
      }
      const scope = yield* Scope.fork(listenerScope);
      const bind = (port: number, target: Scope.Scope = scope) =>
        NodeSocketServer.make({ port, host: "127.0.0.1" }).pipe(Scope.provide(target));
      // An ephemeral 127.0.0.1 port can be one an IPv6 server here already answers `localhost`
      // on. Rejected binds stay open until one is kept so the kernel cannot hand them back.
      // Only ::1 is probed: a dual-stack :: probe collides with this very 127.0.0.1 bind.
      const bindEphemeral = Effect.gen(function* () {
        const rejected = yield* Scope.fork(scope);
        for (let attempt = 0; attempt < EPHEMERAL_BIND_ATTEMPTS; attempt++) {
          const kept = yield* Scope.fork(scope);
          const server = yield* bind(0, kept);
          const port = (server.address as NetAddress.InetAddress).port;
          if (yield* net.canListenOnHost(port, "::1")) {
            yield* Scope.close(rejected, Exit.void);
            return server;
          }
          yield* Scope.addFinalizer(rejected, Scope.close(kept, Exit.void));
        }
        return yield* new NetService.NetError({
          message: "Every ephemeral port tried is already served over IPv6 here.",
        });
      });
      const server = yield* (
        (yield* servedOverIpv6(remotePort)) ? bindEphemeral : bind(remotePort)
      ).pipe(
        // Taken here, or privileged: any free port still reaches the environment's.
        Effect.catch(() => bindEphemeral),
        Effect.onError(() => Scope.close(scope, Exit.void)),
        Effect.mapError(
          (cause) => new LoopbackTunnelForwardError({ environmentId, port: remotePort, cause }),
        ),
      );
      yield* server.run(serveForward(environmentId, remotePort)).pipe(Effect.forkIn(scope));
      const forward = {
        environmentId,
        remotePort,
        localPort: (server.address as NetAddress.InetAddress).port,
      };
      forwarded.set(forwardKey(environmentId, remotePort), { forward, scope });
      yield* announceForwards;
      return forward;
    },
    forwarding.withPermits(1),
  );

  const stopForward: LoopbackTunnel["Service"]["stopForward"] = Effect.fn(
    "LoopbackTunnel.stopForward",
  )(function* ({ environmentId, remotePort }) {
    const key = forwardKey(environmentId, remotePort);
    const existing = forwarded.get(key);
    if (!existing) return;
    forwarded.delete(key);
    // Closing the scope also ends the connections it carries.
    yield* Scope.close(existing.scope, Exit.void);
    yield* announceForwards;
  }, forwarding.withPermits(1));

  const subscribeForwards: LoopbackTunnel["Service"]["subscribeForwards"] = (listener) =>
    Effect.acquireRelease(
      Effect.sync(() => forwardListeners.add(listener)),
      () => Effect.sync(() => forwardListeners.delete(listener)),
    ).pipe(Effect.asVoid);

  const resolveAccess: LoopbackTunnel["Service"]["resolveAccess"] = ({ requestId, url }) => {
    const answer = pending.get(requestId);
    return answer ? Deferred.succeed(answer, url).pipe(Effect.asVoid) : Effect.void;
  };

  return LoopbackTunnel.of({
    resolveAccess,
    forward,
    stopForward,
    forwards: Effect.sync(currentForwards),
    sharesLoopback,
    subscribeForwards,
  });
});

export const layer = Layer.effect(LoopbackTunnel, make);
