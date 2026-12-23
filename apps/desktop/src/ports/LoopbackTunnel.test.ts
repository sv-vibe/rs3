import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as NodeWS from "@effect/platform-node/NodeWS";
import { EnvironmentId } from "@t3tools/contracts";
import * as NetService from "@t3tools/shared/Net";
import { expect, it } from "@effect/vitest";
import * as NodeNet from "node:net";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Queue from "effect/Queue";
import * as Result from "effect/Result";
import * as ChildProcessSpawner from "effect/process/ChildProcessSpawner";

import * as ElectronWindow from "../electron/ElectronWindow.ts";
import * as LoopbackTunnel from "./LoopbackTunnel.ts";

const addressPort = (server: NodeNet.Server | NodeWS.WebSocketServer) =>
  (server.address() as NodeNet.AddressInfo).port;

const closeServer = (server: NodeNet.Server | NodeWS.WebSocketServer) =>
  Effect.promise(
    () =>
      new Promise<void>((resolve) => {
        if (server instanceof NodeWS.WebSocketServer) {
          for (const client of server.clients) client.terminate();
        }
        server.close(() => resolve());
      }),
  );

/** A local listener that must never see a connection: the reviewer's own localhost server. */
const listenDecoyOn = (host: string) =>
  Effect.acquireRelease(
    Effect.promise(
      () =>
        new Promise<{ server: NodeNet.Server; connections: () => number }>((resolve, reject) => {
          let connections = 0;
          const server = NodeNet.createServer((socket) => {
            connections++;
            socket.destroy();
          });
          server.once("error", reject);
          server.listen(0, host, () => resolve({ server, connections: () => connections }));
        }),
    ),
    ({ server }) => closeServer(server),
  );

/** Stands in for the environment's /api/preview/tunnel: echoes each frame behind a 0xee byte. */
const listenEndpoint = Effect.acquireRelease(
  Effect.promise(
    () =>
      new Promise<{ server: NodeWS.WebSocketServer; requests: string[] }>((resolve) => {
        const requests: string[] = [];
        const server: NodeWS.WebSocketServer = new NodeWS.WebSocketServer(
          { port: 0, host: "127.0.0.1" },
          () => resolve({ server, requests }),
        );
        server.on("connection", (socket: NodeWS.WebSocket, request: { url?: string }) => {
          requests.push(request.url ?? "");
          socket.on("message", (data: Buffer) =>
            socket.send(Buffer.concat([Uint8Array.of(0xee), data])),
          );
        });
      }),
  ),
  ({ server }) => closeServer(server),
);

const unusedPort = Effect.promise(
  () =>
    new Promise<number>((resolve) => {
      const server = NodeNet.createServer();
      server.listen(0, "127.0.0.1", () => {
        const port = addressPort(server);
        server.close(() => resolve(port));
      });
    }),
);

type HostLayer =
  | Layer.Layer<FileSystem.FileSystem>
  | Layer.Layer<ChildProcessSpawner.ChildProcessSpawner>
  | Layer.Layer<never>;

/** The tunnel service, with every access request answered with `tunnelUrl`. */
const makeTunnel = (
  /** A function answers each access request with its current value. */
  tunnelUrl: string | null | (() => string | null),
  host?: HostLayer,
) =>
  Effect.gen(function* () {
    const accessRequests = yield* Queue.unbounded<string>();
    const window = {
      isDestroyed: () => false,
      webContents: {
        send: (_channel: string, request: { readonly requestId: string }) =>
          Queue.offerUnsafe(accessRequests, request.requestId),
      },
    };
    const services = yield* Layer.build(
      LoopbackTunnel.layer.pipe(
        Layer.provide(
          Layer.mergeAll(
            Layer.mock(ElectronWindow.ElectronWindow, {
              currentMainOrFirst: Effect.succeedSome(window as unknown as Electron.BrowserWindow),
            }),
            host ?? Layer.empty,
            NodeCrypto.layerSecureRandom,
            NetService.layer,
          ),
        ),
        Layer.provide(NodeServices.layer),
      ),
    );
    const tunnel = Context.get(services, LoopbackTunnel.LoopbackTunnel);
    yield* Queue.take(accessRequests).pipe(
      Effect.flatMap((requestId) =>
        tunnel.resolveAccess({
          requestId,
          url: typeof tunnelUrl === "function" ? tunnelUrl() : tunnelUrl,
        }),
      ),
      Effect.forever,
      Effect.forkScoped,
    );
    return tunnel;
  });

/** Connects to a local port, sends `bytes`, and resolves with the first chunk back. */
const exchange = (port: number, bytes: Uint8Array) =>
  Effect.promise(
    () =>
      new Promise<number[]>((resolve, reject) => {
        const socket = NodeNet.connect(port, "127.0.0.1", () => socket.write(bytes));
        socket.once("data", (chunk) => {
          resolve([...chunk]);
          socket.destroy();
        });
        socket.on("error", reject);
      }),
  );

const refusesConnections = (port: number) =>
  Effect.promise(
    () =>
      new Promise<boolean>((resolve) => {
        const socket = NodeNet.connect(port, "127.0.0.1", () => {
          socket.destroy();
          resolve(false);
        });
        socket.on("error", () => resolve(true));
      }),
  );

it.effect("forwards a port over the tunnel on the same local port until stopped", () =>
  Effect.gen(function* () {
    const endpoint = yield* listenEndpoint;
    const remotePort = yield* unusedPort;
    const tunnel = yield* makeTunnel(
      `ws://127.0.0.1:${addressPort(endpoint.server)}/api/preview/tunnel?wsTicket=t`,
    );
    const announced: number[][] = [];
    yield* tunnel.subscribeForwards((forwards) =>
      Effect.sync(() => announced.push(forwards.map((forward) => forward.localPort))),
    );
    const environmentId = EnvironmentId.make("remote");
    const forward = yield* tunnel.forward({ environmentId, remotePort });
    expect(forward).toEqual({ environmentId, remotePort, localPort: remotePort });

    expect(yield* exchange(remotePort, Uint8Array.of(4, 5))).toEqual([0xee, 4, 5]);
    // The first request is the same-machine probe.
    expect(endpoint.requests.at(-1)).toBe(`/api/preview/tunnel?wsTicket=t&port=${remotePort}`);

    yield* tunnel.stopForward({ environmentId, remotePort });
    expect(yield* refusesConnections(remotePort)).toBe(true);
    expect(yield* tunnel.forwards).toEqual([]);
    expect(announced).toEqual([[remotePort], []]);
  }),
);

const hasIpv6Loopback = await new Promise<boolean>((resolve) => {
  const probe = NodeNet.createServer();
  probe.once("error", () => resolve(false));
  probe.listen(0, "::1", () => probe.close(() => resolve(true)));
});

/** Holds 127.0.0.1:`port` when it is free; does nothing when something already has it. */
const holdIpv4Port = (port: number) =>
  Effect.acquireRelease(
    Effect.promise(
      () =>
        new Promise<NodeNet.Server>((resolve) => {
          const server = NodeNet.createServer();
          server.once("error", () => resolve(server));
          server.listen(port, "127.0.0.1", () => resolve(server));
        }),
    ),
    closeServer,
  );

// Vite listens on ::1 by default on macOS, and Node's default listen is ::.
it.effect.each(hasIpv6Loopback ? ["127.0.0.1", "::1", "::"] : ["127.0.0.1"])(
  "moves a forward to a free port when its own is taken here on %s",
  (host) =>
    Effect.gen(function* () {
      const decoy = yield* listenDecoyOn(host);
      // A ::1 port is free again on 127.0.0.1, and the endpoint taking it would make the forward
      // dial the endpoint itself. Holding it keeps the endpoint off it.
      yield* holdIpv4Port(addressPort(decoy.server));
      const endpoint = yield* listenEndpoint;
      const remotePort = addressPort(decoy.server);
      const tunnel = yield* makeTunnel(
        `ws://127.0.0.1:${addressPort(endpoint.server)}/api/preview/tunnel`,
      );
      const forward = yield* tunnel.forward({
        environmentId: EnvironmentId.make("remote"),
        remotePort,
      });
      expect(forward.localPort).not.toBe(remotePort);

      expect(yield* exchange(forward.localPort, Uint8Array.of(6))).toEqual([0xee, 6]);
      expect(endpoint.requests.at(-1)).toBe(`/api/preview/tunnel?port=${remotePort}`);
      expect(decoy.connections()).toBe(0);
    }),
);

/** An environment on this machine: each tunnel connection dials the requested local port. */
const listenSameMachineEndpoint = Effect.acquireRelease(
  Effect.promise(
    () =>
      new Promise<NodeWS.WebSocketServer>((resolve) => {
        const server: NodeWS.WebSocketServer = new NodeWS.WebSocketServer(
          { port: 0, host: "127.0.0.1" },
          () => resolve(server),
        );
        server.on("connection", (socket: NodeWS.WebSocket, request: { url?: string }) => {
          const port = Number(new URL(request.url ?? "", "ws://x").searchParams.get("port"));
          const local = NodeNet.connect(port, "127.0.0.1");
          local.on("data", (chunk) => socket.send(chunk));
          local.on("error", () => socket.close());
          socket.on("message", (data: Buffer) => local.write(data));
          socket.on("close", () => local.destroy());
        });
      }),
  ),
  closeServer,
);

it.effect("refuses to forward from an environment that shares this machine's loopback", () =>
  Effect.gen(function* () {
    const endpoint = yield* listenSameMachineEndpoint;
    const remotePort = yield* unusedPort;
    const tunnel = yield* makeTunnel(`ws://127.0.0.1:${addressPort(endpoint)}/api/preview/tunnel`);
    const error = yield* tunnel
      .forward({ environmentId: EnvironmentId.make("remote"), remotePort })
      .pipe(Effect.flip);
    expect(error._tag).toBe("LoopbackTunnelSameMachineError");
    expect(yield* refusesConnections(remotePort)).toBe(true);
    expect(yield* tunnel.forwards).toEqual([]);
  }),
);

it.effect(
  "forwards nothing while the environment is out of reach, then forwards once it is back",
  () =>
    Effect.gen(function* () {
      const endpoint = yield* listenEndpoint;
      const remotePort = yield* unusedPort;
      let access: string | null = null;
      const tunnel = yield* makeTunnel(() => access);
      const environmentId = EnvironmentId.make("remote");

      const unavailable = yield* tunnel.forward({ environmentId, remotePort }).pipe(Effect.flip);
      expect(unavailable._tag).toBe("LoopbackTunnelUnavailableError");
      expect(yield* refusesConnections(remotePort)).toBe(true);
      expect(yield* tunnel.forwards).toEqual([]);

      access = `ws://127.0.0.1:${addressPort(endpoint.server)}/api/preview/tunnel`;
      const forward = yield* tunnel.forward({ environmentId, remotePort });
      expect(yield* exchange(forward.localPort, Uint8Array.of(9))).toEqual([0xee, 9]);
    }),
);

/** The environment's tunnel route refusing every port with a 502, as for a port nothing listens on. */
const listenRefusingEndpoint = (headers: Record<string, string>) =>
  Effect.acquireRelease(
    Effect.promise(
      () =>
        new Promise<NodeWS.WebSocketServer>((resolve) => {
          const server: NodeWS.WebSocketServer = new NodeWS.WebSocketServer(
            {
              port: 0,
              host: "127.0.0.1",
              verifyClient: (_info, done) => done(false, 502, "Bad Gateway", headers),
            },
            () => resolve(server),
          );
        }),
    ),
    closeServer,
  );

it.effect.each([{ case: "the environment reports nothing on the probe port", refused: true }])(
  "decides a forward's machine only on proof: $case",
  ({ refused }) =>
    Effect.gen(function* () {
      const endpoint = yield* listenRefusingEndpoint(
        refused ? { "x-t3-tunnel-port-refused": "1" } : {},
      );
      const remotePort = yield* unusedPort;
      const tunnel = yield* makeTunnel(
        `ws://127.0.0.1:${addressPort(endpoint)}/api/preview/tunnel`,
      );
      const result = yield* tunnel
        .forward({ environmentId: EnvironmentId.make("remote"), remotePort })
        .pipe(Effect.result);
      if (refused) {
        expect(Result.isSuccess(result)).toBe(true);
      } else {
        expect(Result.isFailure(result) && result.failure._tag).toBe(
          "LoopbackTunnelUnavailableError",
        );
        expect(yield* refusesConnections(remotePort)).toBe(true);
      }
    }),
);
