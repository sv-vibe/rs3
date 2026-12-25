// oxlint-disable-next-line effecttsgo/node-builtin-import -- this service is built from node:net alone, and hosts provide it before they have a FileSystem
import * as NodeFSP from "node:fs/promises";
import * as NodeNet from "node:net";

import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Context from "effect/Context";
import * as Predicate from "effect/Predicate";
import * as Schema from "effect/Schema";

import * as HostProcess from "./HostProcess.ts";
import { isWildcardHost, listensOnLoopback, normalizeHostname } from "./hostClassification.ts";

const WILDCARD_PORT_ATTEMPTS = 8;

export class NetError extends Schema.TaggedError<NetError>()("NetError", {
  message: Schema.String,
  cause: Schema.optional(Schema.Defect()),
}) {}

export class NetListenError extends Schema.TaggedError<NetListenError>()("NetListenError", {
  host: Schema.String,
  port: Schema.Number,
  code: Schema.String,
  cause: Schema.Defect(),
}) {
  override get message(): string {
    return `Cannot listen on ${this.host}:${this.port} (${this.code}).`;
  }
}

const isErrnoExceptionWithCode = (
  cause: unknown,
): cause is {
  readonly code: string;
} =>
  Predicate.isObject(cause) &&
  Predicate.hasProperty(cause, "code") &&
  Predicate.isString(cause.code);

const isOptionalIpv6ProbeHost = (host: string): boolean => {
  const normalized = normalizeHostname(host);
  return normalized === "::1" || normalized === "::";
};

// Node resolves a bracketed literal like "[::1]" through DNS and fails, so unwrap it before binding.
/** @public */
export const unwrapBracketedIpv6Host = (host: string): string => {
  const inner = /^\s*\[(.*)\]\s*$/u.exec(host)?.[1];
  return inner !== undefined && NodeNet.isIPv6(inner) ? inner : host;
};

const closeServer = (server: NodeNet.Server) => {
  try {
    server.close();
  } catch {}
};

const TCP_LISTEN = "0A";
// Local ends that take connections to 127.0.0.1, as /proc/net/tcp and tcp6 write them.
const LOOPBACK_LISTENERS = new Set([
  "0100007F",
  "00000000",
  "0000000000000000FFFF00000100007F",
  "00000000000000000000000000000000",
]);

export interface NetServiceShape {
  readonly canListenOnHost: (port: number, host: string) => Effect.Effect<boolean>;

  /** Like `canListenOnHost`, but only EADDRINUSE yields `false`; other bind errors fail. */
  readonly probeListenOnHost: (
    port: number,
    host: string,
  ) => Effect.Effect<boolean, NetListenError>;

  readonly isPortAvailableOnLoopback: (port: number) => Effect.Effect<boolean>;

  readonly hasListenerOnHost: (port: number, host: string) => Effect.Effect<boolean>;

  /**
   * Whether another OS account listens where connections to 127.0.0.1 on this port go. Only Linux
   * names the owner here; elsewhere this is false.
   */
  readonly hasForeignLoopbackListener: (port: number) => Effect.Effect<boolean>;

  readonly reserveLoopbackPort: (host?: string) => Effect.Effect<number, NetError>;

  readonly findAvailablePort: (preferred: number, host?: string) => Effect.Effect<number, NetError>;
}

export class NetService extends Context.Service<NetService, NetServiceShape>()(
  "@rs3/shared/Net/NetService",
) {}

/** @public */
export const make = () => {
  const probeListenOnHost = (
    port: number,
    rawHost: string,
  ): Effect.Effect<boolean, NetListenError> =>
    Effect.callback<boolean, NetListenError>((resume) => {
      const host = unwrapBracketedIpv6Host(rawHost);
      const server = NodeNet.createServer();
      let settled = false;

      const settle = (effect: Effect.Effect<boolean, NetListenError>) => {
        if (settled) return;
        settled = true;
        resume(effect);
      };

      server.unref();

      server.once("error", (cause) => {
        const code = isErrnoExceptionWithCode(cause) ? cause.code : "UNKNOWN";
        // Missing IPv6 addresses or kernel support do not mean the port is occupied.
        if (
          (code === "EADDRNOTAVAIL" || code === "EAFNOSUPPORT") &&
          isOptionalIpv6ProbeHost(host)
        ) {
          settle(Effect.succeed(true));
          return;
        }
        if (code === "EADDRINUSE") {
          settle(Effect.succeed(false));
          return;
        }
        settle(Effect.fail(new NetListenError({ host, port, code, cause })));
      });

      server.once("listening", () => {
        server.close(() => {
          settle(Effect.succeed(true));
        });
      });

      server.listen({ host, port });

      return Effect.sync(() => {
        closeServer(server);
      });
    });

  const canListenOnHost = (port: number, host: string): Effect.Effect<boolean> =>
    probeListenOnHost(port, host).pipe(
      Effect.catchTags({ NetListenError: () => Effect.succeed(false) }),
    );

  const hasListenerOnHost = (port: number, rawHost: string): Effect.Effect<boolean> =>
    Effect.callback<boolean>((resume) => {
      const host = unwrapBracketedIpv6Host(rawHost);
      const socket = NodeNet.createConnection({ host, port });
      let settled = false;

      const settle = (value: boolean) => {
        if (settled) return;
        settled = true;
        socket.destroy();
        resume(Effect.succeed(value));
      };

      socket.unref();
      socket.setTimeout(250);
      socket.once("connect", () => {
        settle(true);
      });
      socket.once("error", () => {
        settle(false);
      });
      socket.once("timeout", () => {
        settle(false);
      });

      return Effect.sync(() => {
        socket.destroy();
      });
    });

  const hasForeignLoopbackListener = Effect.fn("Net.hasForeignLoopbackListener")(function* (
    port: number,
  ): Effect.fn.Return<boolean> {
    const userId = yield* HostProcess.UserId;
    if ((yield* HostProcess.Platform) !== "linux" || userId === undefined) return false;
    const tables = yield* Effect.forEach(["/proc/net/tcp", "/proc/net/tcp6"], (table) =>
      Effect.promise(() => NodeFSP.readFile(table, "utf8").catch(() => "")),
    );
    const hexPort = port.toString(16).padStart(4, "0").toUpperCase();
    return tables
      .flatMap((table) => table.split("\n").slice(1))
      .some((line) => {
        // Rows read `sl local_address rem_address st queues timer retransmits uid ...`.
        const [, local = "", , state, , , , uid] = line.trim().split(/\s+/);
        const [address = "", localPort] = local.split(":");
        return (
          state === TCP_LISTEN &&
          localPort === hexPort &&
          LOOPBACK_LISTENERS.has(address) &&
          Number(uid) !== userId
        );
      });
  });

  const isPortAvailableOnLoopback = Effect.fn("Net.isPortAvailableOnLoopback")(function* (
    port: number,
  ): Effect.fn.Return<boolean> {
    const hasListener = yield* Effect.zipWith(
      hasListenerOnHost(port, "127.0.0.1"),
      hasListenerOnHost(port, "::1"),
      (ipv4, ipv6) => ipv4 || ipv6,
    );
    if (hasListener) {
      return false;
    }

    return yield* Effect.zipWith(
      canListenOnHost(port, "127.0.0.1"),
      canListenOnHost(port, "::1"),
      (ipv4, ipv6) => ipv4 && ipv6,
    );
  });

  const isPortAvailableForHost = Effect.fn("Net.isPortAvailableForHost")(function* (
    port: number,
    host: string | undefined,
  ): Effect.fn.Return<boolean> {
    if (host === undefined || isWildcardHost(host) || host === "") {
      return yield* isPortAvailableOnLoopback(port);
    }
    if (listensOnLoopback(host) && !(yield* isPortAvailableOnLoopback(port))) {
      return false;
    }
    if (yield* hasListenerOnHost(port, host)) {
      return false;
    }
    return yield* canListenOnHost(port, host);
  });

  const reserveLoopbackPort = (rawHost = "127.0.0.1"): Effect.Effect<number, NetError> =>
    Effect.callback<number, NetError>((resume) => {
      const host = unwrapBracketedIpv6Host(rawHost);
      const probe = NodeNet.createServer();
      let settled = false;

      const settle = (effect: Effect.Effect<number, NetError>) => {
        if (settled) return;
        settled = true;
        resume(effect);
      };

      probe.once("error", (cause) => {
        settle(Effect.fail(new NetError({ message: "Failed to reserve loopback port", cause })));
      });

      probe.listen(0, host, () => {
        const address = probe.address();
        const port = typeof address === "object" && address !== null ? address.port : 0;
        probe.close(() => {
          if (port > 0) {
            settle(Effect.succeed(port));
            return;
          }
          settle(Effect.fail(new NetError({ message: "Failed to reserve loopback port" })));
        });
      });

      return Effect.sync(() => {
        closeServer(probe);
      });
    });

  return {
    canListenOnHost,
    probeListenOnHost,
    isPortAvailableOnLoopback,
    hasListenerOnHost,
    hasForeignLoopbackListener,
    reserveLoopbackPort,
    findAvailablePort: Effect.fn("Net.findAvailablePort")(function* (preferred, rawHost) {
      const host = rawHost === undefined ? undefined : unwrapBracketedIpv6Host(rawHost);
      const wildcardHost =
        host !== undefined && (host === "" || isWildcardHost(host)) ? host : undefined;
      if (
        preferred > 0 &&
        (yield* isPortAvailableForHost(preferred, host)) &&
        (wildcardHost === undefined || (yield* canListenOnHost(preferred, wildcardHost)))
      ) {
        return preferred;
      }
      if (wildcardHost === undefined) {
        return yield* reserveLoopbackPort(host);
      }

      // A wildcard bind can succeed while another address family owns the localhost port.
      for (let attempt = 0; attempt < WILDCARD_PORT_ATTEMPTS; attempt += 1) {
        const port = yield* reserveLoopbackPort(wildcardHost);
        if (yield* isPortAvailableOnLoopback(port)) return port;
      }
      return yield* new NetError({ message: "Failed to find an available wildcard port" });
    }),
  } satisfies NetServiceShape;
};

export const layer = Layer.sync(NetService, make);
