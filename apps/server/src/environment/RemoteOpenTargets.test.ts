import * as NodeModule from "node:module";
import { it } from "@effect/vitest";
import * as HostProcess from "@rs3/shared/HostProcess";
import * as NetService from "@rs3/shared/Net";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Sink from "effect/Sink";
import * as Stream from "effect/Stream";
import * as ChildProcess from "effect/process/ChildProcess";
import * as ChildProcessSpawner from "effect/process/ChildProcessSpawner";
import { afterEach, describe, expect, vi } from "vite-plus/test";

import * as ProcessRunner from "../processRunner.ts";
import * as RemoteOpenTargets from "./RemoteOpenTargets.ts";

afterEach(() => {
  vi.restoreAllMocks();
  NodeModule.syncBuiltinESMExports();
});

const encoder = new TextEncoder();
const LAN_ADDRESS = "192.168.10.20";
const LINK_LOCAL_ADDRESS = "fe80::1";
// Zscaler Client Connector's tunnel address on macOS.
const VPN_TUNNEL_ADDRESS = "fc00::6440:1";

const layerSpawner = Layer.succeed(
  ChildProcessSpawner.ChildProcessSpawner,
  ChildProcessSpawner.make((command) => {
    const args = ChildProcess.isStandardCommand(command) ? command.args : [];
    const result =
      args[0] === "--get" && args[1] === "LocalHostName"
        ? { exitCode: 0, stdout: "studio\n" }
        : { exitCode: 1, stdout: "" };
    return Effect.succeed(
      ChildProcessSpawner.makeHandle({
        pid: ChildProcessSpawner.ProcessId(1),
        exitCode: Effect.succeed(ChildProcessSpawner.ExitCode(result.exitCode)),
        exitStatus: Effect.succeed({
          _tag: "Exited",
          code: ChildProcessSpawner.ExitCode(result.exitCode),
        }),
        isRunning: Effect.succeed(false),
        kill: () => Effect.void,
        unref: Effect.succeed(Effect.void),
        stdin: Sink.drain,
        stdout: Stream.make(encoder.encode(result.stdout)),
        stderr: Stream.empty,
        all: Stream.empty,
        getInputFd: () => Sink.drain,
        getOutputFd: () => Stream.empty,
      }),
    );
  }),
);

const layerNet = (input: {
  readonly ipv4: boolean;
  readonly ipv6: boolean;
  readonly lan?: boolean;
  readonly dial?: (host: string) => Effect.Effect<boolean>;
}) =>
  Layer.succeed(NetService.NetService, {
    canListenOnHost: () => Effect.succeed(true),
    probeListenOnHost: () => Effect.succeed(true),
    hasForeignLoopbackListener: () => Effect.succeed(false),
    isPortAvailableOnLoopback: () => Effect.succeed(true),
    hasListenerOnHost: (_port, host) =>
      input.dial !== undefined
        ? input.dial(host)
        : host === LINK_LOCAL_ADDRESS
          ? Effect.die(new Error("Dialed a link-local address without its zone"))
          : host === VPN_TUNNEL_ADDRESS
            ? Effect.die(new Error("Dialed SSH on a VPN tunnel address"))
            : Effect.succeed(
                (host === "127.0.0.1" && input.ipv4) ||
                  (host === "::1" && input.ipv6) ||
                  ((host === LAN_ADDRESS || host === "bb-1.local") && input.lan === true),
              ),
    reserveLoopbackPort: () => Effect.succeed(40_000),
    findAvailablePort: (preferred) => Effect.succeed(preferred),
  });

const resolveTargets = (input: {
  readonly sshd: Parameters<typeof layerNet>[0];
  readonly hostname: string;
  readonly username?: string | null;
  readonly tunnelAddresses?: ReadonlyArray<string>;
  readonly extraAddresses?: ReadonlyArray<string>;
  readonly platform?: NodeJS.Platform;
}) => {
  const resolve = Effect.flatMap(RemoteOpenTargets.RemoteOpenTargets, (service) =>
    service.resolveTargets(),
  ).pipe(
    Effect.provideService(HostProcess.Platform, input.platform ?? "linux"),
    Effect.provideService(HostProcess.Hostname, input.hostname),
    Effect.provideService(
      HostProcess.Addresses,
      Effect.succeed(
        new Set([
          "127.0.0.1",
          "::1",
          LAN_ADDRESS,
          LINK_LOCAL_ADDRESS,
          ...(input.tunnelAddresses ?? []),
          ...(input.extraAddresses ?? []),
        ]),
      ),
    ),
    Effect.provideService(
      HostProcess.TunnelAddresses,
      Effect.succeed(new Set(input.tunnelAddresses ?? [])),
    ),
    Effect.provide(
      RemoteOpenTargets.layer.pipe(
        Layer.provide(Layer.mergeAll(layerNet(input.sshd), ProcessRunner.layer)),
        Layer.provide(layerSpawner),
      ),
    ),
  );

  return input.username === undefined
    ? resolve
    : resolve.pipe(Effect.provideService(HostProcess.Username, input.username));
};

describe("RemoteOpenTargets", () => {
  it.effect.each([
    { binding: "LAN address only", ipv4: false, lan: true },
    { binding: "loopback only", ipv4: true, lan: false },
  ])(
    "advertises the Mac's Bonjour name only if sshd accepts LAN connections ($binding)",
    ({ ipv4, lan }) =>
      Effect.gen(function* () {
        const targets = yield* resolveTargets({
          sshd: { ipv4, ipv6: false, lan },
          platform: "darwin",
          hostname: "buildbox",
          username: "rs3-user",
        });
        expect(targets).toEqual(
          lan ? [{ kind: "mdns", host: "studio.local", username: "rs3-user" }] : [],
        );
      }),
  );

  it.effect("advertises nothing when no sshd accepts", () =>
    Effect.gen(function* () {
      const targets = yield* resolveTargets({
        sshd: { ipv4: false, ipv6: false },
        hostname: "bb-1",
        username: "rs3-user",
      });
      expect(targets).toEqual([]);
    }),
  );

  it.effect("does not dial SSH on a VPN tunnel address", () =>
    Effect.gen(function* () {
      const targets = yield* resolveTargets({
        sshd: { ipv4: false, ipv6: false, lan: true },
        hostname: "bb-1",
        username: "rs3-user",
        tunnelAddresses: [VPN_TUNNEL_ADDRESS],
      });
      expect(targets).toEqual([{ kind: "mdns", host: "bb-1.local", username: "rs3-user" }]);
    }),
  );

  it.effect(
    "dials only a few addresses on a host with many Docker bridges when sshd listens on all",
    () =>
      Effect.gen(function* () {
        // sshd's default MaxStartups 10:30:100 drops connections once 10 are unauthenticated.
        const bridgeGateways = Array.from({ length: 30 }, (_, index) => `172.18.${index}.1`);
        let dials = 0;
        let inFlight = 0;
        let peakInFlight = 0;
        const targets = yield* resolveTargets({
          sshd: {
            ipv4: true,
            ipv6: true,
            dial: () =>
              Effect.gen(function* () {
                dials += 1;
                inFlight += 1;
                peakInFlight = Math.max(peakInFlight, inFlight);
                yield* Effect.yieldNow;
                inFlight -= 1;
                return true;
              }),
          },
          hostname: "bb-1",
          username: "rs3-user",
          extraAddresses: bridgeGateways,
        });
        expect(targets).toEqual([{ kind: "mdns", host: "bb-1.local", username: "rs3-user" }]);
        expect(peakInFlight).toBeLessThanOrEqual(4);
        expect(dials).toBeLessThanOrEqual(4);
      }),
  );
});
