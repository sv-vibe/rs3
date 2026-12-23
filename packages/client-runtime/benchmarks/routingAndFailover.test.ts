import { describe, expect, it } from "@effect/vitest";
import * as Clock from "effect/Clock";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as TestClock from "effect/testing/TestClock";

import { FakeWebSocket } from "../testkit/FakeHost.ts";
import * as Story from "../testkit/story/Story.ts";

interface RoutingBenchmarkMetric {
  readonly id: string;
  readonly label: string;
  readonly unit: "ms" | "count";
  readonly observed: number;
  readonly ceiling: number;
}

const ROUTING_CEILINGS = {
  "mobile-long-resume-dead-socket-ms": 1_500,
  "mobile-long-resume-open-sockets": 1,
  "reconnect-silent-lan-answering-vpn-ms": 500,
  "disposal-open-sockets-after-disable": 0,
  "disposal-idle-requests-in-5m": 0,
} as const;

function formatValue(value: number, unit: "ms" | "count"): string {
  return unit === "ms" ? `${value.toLocaleString("en-US")} ms` : value.toLocaleString("en-US");
}

function renderMarkdownReport(metrics: ReadonlyArray<RoutingBenchmarkMetric>): string {
  const lines = [
    "### Client multi-route failover, anti-flapping & connection hygiene",
    "",
    "| Metric | Observed | Ceiling | Headroom | Status |",
    "| --- | ---: | ---: | ---: | --- |",
  ];
  for (const m of metrics) {
    const headroom = m.ceiling - m.observed;
    const headroomText =
      headroom >= 0 ? `+${formatValue(headroom, m.unit)}` : `-${formatValue(-headroom, m.unit)}`;
    const status = m.observed <= m.ceiling ? "PASS" : "FAIL";
    lines.push(
      `| ${m.label} | ${formatValue(m.observed, m.unit)} | ${formatValue(m.ceiling, m.unit)} | ${headroomText} | ${status} |`,
    );
  }
  lines.push("");
  return lines.join("\n");
}

const countOpenSockets = (sockets: ReadonlyArray<FakeWebSocket>) =>
  sockets.filter(
    (s) => s.readyState === FakeWebSocket.OPEN || s.readyState === FakeWebSocket.CONNECTING,
  ).length;

const measureTimeUntil = <E>(waiter: Effect.Effect<void, E>, stepMs: number, maxSteps: number) =>
  Effect.gen(function* () {
    const start = yield* Clock.currentTimeMillis;
    const fiber = yield* waiter.pipe(
      Effect.andThen(Clock.currentTimeMillis),
      Effect.forkScoped({ startImmediately: true }),
    );
    for (let i = 0; i < maxSteps && fiber.pollUnsafe() === undefined; i += 1) {
      yield* TestClock.adjust(`${stepMs} millis`);
    }
    if (fiber.pollUnsafe() === undefined) {
      yield* Fiber.interrupt(fiber);
      return yield* Effect.die(
        new Error(`measureTimeUntil exceeded virtual budget of ${stepMs * maxSteps} ms`),
      );
    }
    const doneAt = yield* Fiber.join(fiber);
    return doneAt - start;
  });

const measureMobileLongResumeDeadSocket = Effect.fn("routingBenchmark.mobileLongResume")(
  function* () {
    const lanOrigin = "http://192.168.1.75:4773";
    const box = Story.Host.define("bench-mobile-resume", {
      label: "Mobile Resume Box",
      httpBaseUrl: lanOrigin,
    });

    let resumeMs = 0;
    let openSocketsAfter = 0;

    yield* Story.make({ name: "bench-mobile-long-resume", hosts: [box] })(
      Story.Client.registerBearer(box, { httpBaseUrl: lanOrigin }),
      Story.Client.awaitConnected(box, { minGeneration: 1 }),
      Story.do(
        "kill live socket silently, fire application-active-long, measure recovery ms + socket disposal",
        (state) =>
          Effect.gen(function* () {
            const host = state.host(box);
            // Simulate OS killing the suspended socket silently while the host itself is reachable.
            host.setProbeBehavior({ mode: "silent" });
            host.endpointBehavior(lanOrigin).suppressPong = true;
            yield* state.platform.emitWakeup("application-active-long");
            resumeMs = yield* measureTimeUntil(
              state
                .awaitState(box.environmentId, (s) => s.phase === "connected" && s.generation >= 2)
                .pipe(Effect.asVoid),
              50,
              100,
            );
            yield* TestClock.adjust("500 millis");
            openSocketsAfter = countOpenSockets(host.sockets);
          }),
      ),
    );

    return { resumeMs, openSocketsAfter };
  },
);

const measureDisposalHygiene = Effect.fn("routingBenchmark.disposalHygiene")(function* () {
  const lanOrigin = "http://192.168.1.76:4773";
  const box = Story.Host.define("bench-dispose", {
    label: "Disposal Hygiene Box",
    httpBaseUrl: lanOrigin,
  });

  let openSocketsAfterDisable = 0;
  let idleRequestsIn5m = 0;

  yield* Story.make({
    name: "bench-disposal-hygiene",
    hosts: [box],
  })(
    Story.Client.registerBearer(box, { httpBaseUrl: lanOrigin, connectionId: "bearer:lan-disp" }),
    Story.Client.awaitConnected(box, { minGeneration: 1 }),
    Story.do(
      "toggle enable/disable 3x, disable permanently, verify 0 sockets and 0 idle requests over 5m",
      (state) =>
        Effect.gen(function* () {
          const host = state.host(box);
          for (let i = 0; i < 3; i += 1) {
            yield* state.registry().setEnabled(box.environmentId, false);
            yield* state.awaitState(box.environmentId, (s) => s.phase === "available");
            yield* state.registry().setEnabled(box.environmentId, true);
            yield* state.awaitState(box.environmentId, (s) => s.phase === "connected");
          }
          yield* state.registry().setEnabled(box.environmentId, false);
          yield* state.awaitState(box.environmentId, (s) => s.phase === "available");
          yield* TestClock.adjust("1 second");

          openSocketsAfterDisable = countOpenSockets(host.sockets);
          const httpBefore = host.httpRequests.length;
          const socketsBefore = host.sockets.length;
          for (let m = 0; m < 5; m += 1) {
            yield* TestClock.adjust("1 minute");
          }
          idleRequestsIn5m =
            host.httpRequests.length - httpBefore + (host.sockets.length - socketsBefore);
        }),
    ),
  );

  return { openSocketsAfterDisable, idleRequestsIn5m };
});

const measureReconnectPastSilentLan = Effect.fn("routingBenchmark.reconnectPastSilentLan")(
  function* () {
    const lanOrigin = "http://192.168.1.60:4773";
    const vpnOrigin = "http://100.101.102.60:4773";
    const box = Story.Host.define("bench-silent-lan", {
      label: "Firewalled Box",
      httpBaseUrl: lanOrigin,
      aliasOrigins: [vpnOrigin],
    });

    let silentLanMs = 0;

    yield* Story.make({ name: "bench-reconnect-past-silent-lan", hosts: [box] })(
      Story.Client.registerBearer(box, {
        httpBaseUrl: lanOrigin,
        connectionId: "bearer:lan-60",
      }),
      Story.Client.registerBearer(box, {
        httpBaseUrl: vpnOrigin,
        connectionId: "bearer:vpn-60",
      }),
      Story.Client.awaitConnected(box, { minGeneration: 1 }),
      Story.do("keep a LAN just behind the vpn, then reconnect once it is silent", (state) =>
        Effect.gen(function* () {
          const host = state.host(box);
          const lan = host.endpointBehavior(lanOrigin);
          const reconnect = Effect.fnUntraced(function* (generation: number) {
            // An older session is stable, so losing it does not cool its route down.
            yield* TestClock.adjust("31 seconds");
            for (const socket of host.sockets) {
              if (socket.readyState === FakeWebSocket.OPEN) socket.close(1012);
            }
            yield* state.platform.emitWakeup("application-active-long");
            return yield* measureTimeUntil(
              state
                .awaitState(
                  box.environmentId,
                  (s) => s.phase === "connected" && s.generation >= generation,
                )
                .pipe(Effect.asVoid),
              10,
              200,
            );
          });
          host.endpointBehavior(vpnOrigin).httpDelay = "100 millis";
          lan.httpDelay = "160 millis";
          yield* reconnect(2);
          expect((yield* state.currentPrepared(box.environmentId))?.httpBaseUrl).toContain(
            lanOrigin,
          );

          lan.httpSilent = true;
          silentLanMs = yield* reconnect(3);
          expect((yield* state.currentPrepared(box.environmentId))?.httpBaseUrl).toContain(
            vpnOrigin,
          );
        }),
      ),
    );

    return silentLanMs;
  },
);

describe("client multi-route failover, anti-flapping & connection hygiene benchmark", () => {
  it.effect("measures routing failover, anti-flapping, resume, and disposal ceilings", () =>
    Effect.gen(function* () {
      const mobileResume = yield* measureMobileLongResumeDeadSocket();
      const silentLanMs = yield* measureReconnectPastSilentLan();
      const disposal = yield* measureDisposalHygiene();

      const metrics: ReadonlyArray<RoutingBenchmarkMetric> = [
        {
          id: "mobile-long-resume-dead-socket-ms",
          label: "Mobile long-resume recovery time against silently dead socket",
          unit: "ms",
          observed: mobileResume.resumeMs,
          ceiling: ROUTING_CEILINGS["mobile-long-resume-dead-socket-ms"],
        },
        {
          id: "mobile-long-resume-open-sockets",
          label: "Open sockets remaining after mobile long-resume replacement",
          unit: "count",
          observed: mobileResume.openSocketsAfter,
          ceiling: ROUTING_CEILINGS["mobile-long-resume-open-sockets"],
        },
        {
          id: "reconnect-silent-lan-answering-vpn-ms",
          label: "Reconnect latency with [silent LAN, vpn answering in 100 ms]",
          unit: "ms",
          observed: silentLanMs,
          ceiling: ROUTING_CEILINGS["reconnect-silent-lan-answering-vpn-ms"],
        },
        {
          id: "disposal-open-sockets-after-disable",
          label: "Open sockets remaining after 3x toggle + disable",
          unit: "count",
          observed: disposal.openSocketsAfterDisable,
          ceiling: ROUTING_CEILINGS["disposal-open-sockets-after-disable"],
        },
        {
          id: "disposal-idle-requests-in-5m",
          label: "HTTP/WS requests sent over 5m while disabled",
          unit: "count",
          observed: disposal.idleRequestsIn5m,
          ceiling: ROUTING_CEILINGS["disposal-idle-requests-in-5m"],
        },
      ];

      process.stdout.write(`${renderMarkdownReport(metrics)}\n`);

      const violations = metrics
        .filter((m) => m.observed > m.ceiling)
        .map(
          (m) =>
            `${m.id}: observed ${formatValue(m.observed, m.unit)} > ceiling ${formatValue(m.ceiling, m.unit)}`,
        );
      expect(violations).toEqual([]);
    }),
  );
});
