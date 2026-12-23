// oxlint-disable effecttsgo/node-builtin-import -- Seed real OpenCode storage outside the service's Effect FileSystem.
import * as NodeFSP from "node:fs/promises";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import { assert, describe, it } from "@effect/vitest";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as HostProcess from "@t3tools/shared/HostProcess";
import {
  ProviderDriverKind,
  type ProviderInstanceConfig,
  ProviderInstanceId,
  UsageDay,
  type UsageSummary,
  type UsageSummaryInput,
} from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Scheduler from "effect/Scheduler";
import * as Schema from "effect/Schema";
import * as TestClock from "effect/testing/TestClock";

import * as ServerConfig from "../config.ts";
import * as ServerSettings from "../serverSettings.ts";
import * as ServerSecretStore from "../auth/ServerSecretStore.ts";
import * as BackgroundPolicy from "../background/BackgroundPolicy.ts";
import * as HostPowerMonitor from "../background/HostPowerMonitor.ts";
import * as ProviderHostLive from "../provider/ProviderHostLive.ts";
import * as UsageService from "./UsageService.ts";
const encodeUnknownJson = Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown));
const WINDOW: UsageSummaryInput = {
  timeZone: "UTC",
  sinceDay: UsageDay.make("2026-07-31"),
  untilDay: UsageDay.make("2026-08-02"),
};

const HOURLY: UsageSummaryInput = {
  ...WINDOW,
  resolution: "hour",
  sinceTime: "2026-08-01T09:00:00Z",
  untilTime: "2026-08-01T11:00:00Z",
};

const setup = Effect.gen(function* () {
  const home = yield* Effect.promise(() =>
    NodeFSP.mkdtemp(NodePath.join(NodeOS.tmpdir(), "usage-service-test-")),
  );
  yield* Effect.addFinalizer(() =>
    Effect.promise(() => NodeFSP.rm(home, { recursive: true, force: true })),
  );
  return {
    home,
    settings: {
      providerInstances: {
        [ProviderInstanceId.make("opencode")]: {
          driver: ProviderDriverKind.make("opencode"),
          enabled: true,
          usageAccess: "allowed" as const,
        },
      },
    },
  };
});

const writeMessage = Effect.fn("writeMessage")(function* (
  home: string,
  id: number,
  output: number,
  modelID = "example-model",
  sessionID = "session-1",
  created = "2026-08-01T10:00:00Z",
) {
  const message = yield* encodeUnknownJson({
    id: `msg_${id}`,
    sessionID,
    role: "assistant",
    modelID,
    time: { created: Date.parse(created) },
    tokens: { input: 10, output, reasoning: 0, cache: { read: 20, write: 3 } },
  });
  yield* Effect.promise(async () => {
    const directory = NodePath.join(home, "opencode", "storage", "message", sessionID);
    await NodeFSP.mkdir(directory, { recursive: true });
    await NodeFSP.writeFile(NodePath.join(directory, `msg_${id}.json`), message);
  });
});

const layerService = (input: {
  readonly prefix: string;
  readonly home: string;
  readonly settings: Parameters<typeof ServerSettings.layerTest>[0];
}) =>
  ProviderHostLive.layer.pipe(
    Layer.provideMerge(
      BackgroundPolicy.layer.pipe(
        Layer.provide(Layer.effect(HostPowerMonitor.HostPowerMonitor, HostPowerMonitor.make())),
      ),
    ),
    Layer.provideMerge(ServerSecretStore.layer),
    Layer.provideMerge(
      ServerConfig.layerTest(process.cwd(), NodePath.join(input.home, input.prefix)),
    ),
    Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
    Layer.provideMerge(Layer.succeed(HostProcess.Platform, "linux")),
    Layer.provideMerge(Layer.succeed(HostProcess.Hostname, "usage-test-host")),
    Layer.provideMerge(Layer.succeed(HostProcess.HomeDirectory, input.home)),
    Layer.provideMerge(ServerSettings.layerTest(input.settings)),
    Layer.provideMerge(
      Layer.succeed(HostProcess.Environment, {
        HOME: input.home,
        OPENCODE_DATA_DIR: NodePath.join(input.home, "opencode"),
        XDG_CONFIG_HOME: NodePath.join(input.home, "config"),
        APPDATA: NodePath.join(input.home, "config"),
      }),
    ),
  );

function totalOutputTokens(summary: { buckets: readonly { totals: { outputTokens: number } }[] }) {
  return summary.buckets.reduce((sum, bucket) => sum + bucket.totals.outputTokens, 0);
}

describe("UsageService", () => {
  it.effect("includes OpenCode history", () =>
    Effect.gen(function* () {
      const { home, settings } = yield* setup;
      const root = NodePath.join(home, "opencode");
      yield* writeMessage(home, 1, 7);
      const service = yield* UsageService.make.pipe(
        Effect.provide(
          layerService({
            prefix: "usage-service-opencode",
            home,
            settings,
          }),
        ),
      );
      const summary = yield* service.readSummary(WINDOW);
      assert.strictEqual(summary.buckets[0]?.provider, "opencode");
      assert.strictEqual(
        summary.buckets[0]?.sourcePath,
        yield* Effect.promise(() => NodeFSP.realpath(root)),
      );
      assert.strictEqual(summary.buckets[0]?.totals.outputTokens, 7);
      assert.strictEqual(
        summary.sources.find((source) => source.fingerprint.provider === "opencode")
          ?.distinctSessions,
        1,
      );
    }),
  );

  it.effect("asks before reading an enabled instance's history and reads it once allowed", () =>
    Effect.gen(function* () {
      const { home, settings } = yield* setup;
      yield* writeMessage(home, 1, 5);
      const opencode = { driver: ProviderDriverKind.make("opencode") };
      yield* Effect.gen(function* () {
        const settingsService = yield* ServerSettings.ServerSettingsService;
        const setInstance = (instance: ProviderInstanceConfig) =>
          Effect.flatMap(settingsService.getSettings, (current) =>
            settingsService.updateSettings({
              providerInstances: {
                ...current.providerInstances,
                [ProviderInstanceId.make("opencode")]: instance,
              },
            }),
          );
        yield* setInstance({ ...opencode, enabled: true });
        const service = yield* UsageService.make;
        const asked = yield* service.readSummary(WINDOW);
        assert.deepStrictEqual(asked.buckets, []);
        assert.deepStrictEqual(asked.sources, []);
        assert.deepStrictEqual(asked.accessRequests, [
          {
            instanceId: ProviderInstanceId.make("opencode"),
            driver: ProviderDriverKind.make("opencode"),
            provider: "opencode",
            paths: [],
          },
        ]);

        yield* setInstance({ ...opencode, enabled: true, usageAccess: "allowed" });
        const allowed = yield* service.readSummary(WINDOW);
        assert.strictEqual(totalOutputTokens(allowed), 5);
        assert.deepStrictEqual(allowed.accessRequests, []);

        yield* service.awaitPersisted;
        // Denying stops counting history already scanned, and a denied agent is not asked again.
        yield* setInstance({ ...opencode, enabled: true, usageAccess: "denied" });
        const denied = yield* service.readSummary(WINDOW);
        assert.isFalse(denied.buckets.some((bucket) => bucket.provider === "opencode"));
        assert.deepStrictEqual(denied.accessRequests, []);
        const restarted = yield* UsageService.make;
        const cold = yield* restarted.readSummary({ ...WINDOW, provisional: true });
        assert.deepStrictEqual(cold.buckets, []);
        assert.deepStrictEqual(cold.sources, []);
      }).pipe(
        Effect.scoped,
        Effect.provide(
          layerService({
            prefix: "usage-service-access-request-test",
            home,
            settings,
          }),
        ),
      );
    }),
  );

  it.effect("uses exact half-open hourly bounds and rejects windows longer than a day", () =>
    Effect.gen(function* () {
      const { home, settings } = yield* setup;
      yield* writeMessage(home, 1, 5, "example-model", "session-1", "2026-08-01T09:00:00Z");
      yield* writeMessage(home, 2, 7);
      yield* writeMessage(home, 3, 11, "example-model", "session-1", "2026-08-01T11:00:00Z");
      const service = yield* UsageService.make.pipe(
        Effect.provide(layerService({ home, settings, prefix: "hourly" })),
      );
      const summary = yield* service.readSummary(HOURLY);
      assert.deepStrictEqual(
        summary.buckets.map((b) => b.totals.outputTokens),
        [5, 7],
      );
      const error = yield* Effect.flip(
        service.readSummary({ ...HOURLY, untilTime: "2026-08-02T09:00:01Z" }),
      );
      assert.strictEqual(error.reason, "invalidWindow");
    }),
  );

  it.effect("serves a saved daily summary provisionally and refreshes it from storage", () =>
    Effect.gen(function* () {
      const { home, settings } = yield* setup;
      yield* writeMessage(home, 1, 5);
      yield* Effect.gen(function* () {
        const service = yield* UsageService.make;
        const first = yield* service.readSummary(WINDOW);
        yield* service.awaitPersisted;
        const { stateDir } = yield* ServerConfig.ServerConfig;
        const summaryPath = NodePath.join(stateDir, "usage-summary-cache-v1.json");
        yield* Effect.promise(async () => {
          const saved = await NodeFSP.readFile(summaryPath, "utf8");
          assert.isFalse(saved.includes("private-test-value"));
          await NodeFSP.writeFile(
            summaryPath,
            saved.replace(/^{/, '{"fingerprint":"123:456/0:0",'),
          );
          await NodeFSP.writeFile(NodePath.join(stateDir, "usage-scan-cache-v20.json"), "invalid");
        });
        yield* writeMessage(home, 2, 15);
        yield* TestClock.adjust("1 second");
        const restarted = yield* UsageService.make;
        const saved = yield* restarted.readSummary({ ...WINDOW, provisional: true });
        assert.deepStrictEqual(saved.buckets, first.buckets);
        assert.strictEqual(saved.sources[0]?.refreshing, true);
        assert.strictEqual(saved.readAt, first.readAt);
        assert.strictEqual(totalOutputTokens(yield* restarted.readSummary(WINDOW)), 20);
      }).pipe(
        Effect.scoped,
        Effect.provide(
          layerService({
            home,
            prefix: "saved",
            settings: {
              providerInstances: {
                [ProviderInstanceId.make("opencode")]: {
                  ...settings.providerInstances[ProviderInstanceId.make("opencode")]!,
                  environment: [{ name: "API_KEY", value: "private-test-value", sensitive: true }],
                },
              },
            },
          }),
        ),
      );
    }),
  );

  it.effect("filters original model IDs before aliases, buckets and session counts", () =>
    Effect.gen(function* () {
      const { home, settings } = yield* setup;
      yield* writeMessage(home, 1, 3, "orbit-1", "mixed");
      yield* writeMessage(home, 2, 5, "orbit-2", "mixed");
      yield* writeMessage(home, 3, 7, "drift-9", "mixed");
      yield* writeMessage(home, 4, 11, "drift-9", "excluded-only");
      const include = {
        include: [
          { provider: "opencode", model: "orbit-1" },
          { model: "orbit-2" },
          { provider: "pi", model: "drift-9" },
        ],
      };
      const exclude = { exclude: [{ model: "drift-9" }] };
      const cells = (summary: UsageSummary) =>
        summary.buckets.map(({ model, totals, records, sessions }) => ({
          model,
          outputTokens: totals.outputTokens,
          records,
          sessions,
        }));

      yield* Effect.gen(function* () {
        const service = yield* UsageService.make;
        // Same service, concurrent reads: the in-flight key must keep these scans apart.
        const [unfiltered, noOp, keepNothing, included, reordered, excluded, hourly] =
          yield* Effect.all(
            [
              service.readSummary(WINDOW),
              service.readSummary({ ...WINDOW, modelFilter: { exclude: [] } }),
              service.readSummary({ ...WINDOW, modelFilter: { include: [] } }),
              service.readSummary({ ...WINDOW, modelFilter: include }),
              service.readSummary({
                ...WINDOW,
                modelFilter: { include: [...include.include].reverse() },
              }),
              service.readSummary({ ...WINDOW, modelFilter: exclude }),
              service.readSummary({ ...HOURLY, modelFilter: include }),
            ],
            { concurrency: "unbounded" },
          );

        // Unfiltered keeps today's behavior: the alias folds drift-9 into orbit-1.
        assert.deepStrictEqual(cells(unfiltered), [
          { model: "orbit-1", outputTokens: 21, records: 3, sessions: 2 },
          { model: "orbit-2", outputTokens: 5, records: 1, sessions: 1 },
        ]);
        assert.strictEqual(unfiltered.sources[0]?.distinctSessions, 2);
        assert.strictEqual(unfiltered.modelFilter, undefined);
        assert.strictEqual(noOp, unfiltered);
        assert.deepStrictEqual(keepNothing.buckets, []);
        assert.strictEqual(keepNothing.sources[0]?.distinctSessions, 0);

        const kept = [
          { model: "orbit-1", outputTokens: 3, records: 1, sessions: 1 },
          { model: "orbit-2", outputTokens: 5, records: 1, sessions: 1 },
        ];
        assert.deepStrictEqual(cells(included), kept);
        assert.deepStrictEqual(cells(excluded), kept);
        assert.deepStrictEqual(cells(hourly), kept);
        assert.strictEqual(hourly.buckets[0]?.hourStart, "2026-08-01T10:00:00.000Z");
        for (const summary of [included, excluded, hourly]) {
          assert.strictEqual(summary.sources[0]?.distinctSessions, 1);
        }
        // Equal filters share one scan and echo one canonical form.
        assert.strictEqual(reordered, included);
        assert.deepStrictEqual(included.modelFilter, {
          include: [
            { provider: "opencode", model: "orbit-1" },
            { provider: "pi", model: "drift-9" },
            { model: "orbit-2" },
          ],
        });
      }).pipe(
        Effect.scoped,
        Effect.provide(
          layerService({
            prefix: "usage-service-model-filter-test",
            home,
            settings: { ...settings, usageModelAliases: { "drift-9": "orbit-1" } },
          }),
        ),
      );
    }),
  );

  it.effect("does not orphan an in-flight scan when its first caller is interrupted", () =>
    Effect.gen(function* () {
      const { settings, home } = yield* setup;
      const service = yield* UsageService.make.pipe(
        Effect.provide(layerService({ prefix: "usage-service-interruption-test", home, settings })),
      );

      let orphanedAt: number | undefined;
      // oxlint-disable-next-line t3code/no-polling-loop-in-tests -- Fixed-count scheduler interruption matrix; each iteration exercises a different interruption point.
      for (let interruptAt = 1; interruptAt <= 31; interruptAt += 1) {
        const tasks: Array<() => void> = [];
        const dispatcher: Scheduler.SchedulerDispatcher = {
          scheduleTask: (task) => tasks.push(task),
          flush: () => {
            let task: (() => void) | undefined;
            while ((task = tasks.shift()) !== undefined) task();
          },
        };

        let requestFiber: Fiber.Fiber<unknown, unknown> | undefined;
        let requestChecks = 0;
        const scheduler: Scheduler.Scheduler = {
          executionMode: "async",
          makeDispatcher: () => dispatcher,
          shouldYield: (fiber) => {
            if (fiber !== requestFiber) return false;
            requestChecks += 1;
            if (requestChecks !== interruptAt) return false;
            fiber.interruptUnsafe();
            return true;
          },
        };

        const input: UsageSummaryInput = {
          ...WINDOW,
          sinceDay: UsageDay.make("2026-09-01"),
          untilDay: UsageDay.make(`2026-08-${String(interruptAt).padStart(2, "0")}`),
        };
        const first = yield* service
          .readSummary(input)
          .pipe(
            Effect.exit,
            Effect.provideService(Scheduler.Scheduler, scheduler),
            Effect.forkChild,
          );
        requestFiber = first;
        yield* Effect.yieldNow;
        dispatcher.flush();

        const second = yield* service.readSummary(input).pipe(
          Effect.match({
            onFailure: (error) => error.reason,
            onSuccess: () => "success" as const,
          }),
          Effect.provideService(Scheduler.Scheduler, scheduler),
          Effect.forkChild,
        );
        yield* Effect.yieldNow;
        dispatcher.flush();
        const secondExit = second.pollUnsafe();
        if (secondExit === undefined) {
          second.interruptUnsafe();
          orphanedAt = interruptAt;
          break;
        }
        if (Exit.isFailure(secondExit)) {
          assert.fail("the matching request fiber was interrupted");
        }
        assert.strictEqual(secondExit.value, "invalidWindow");
      }

      assert.isUndefined(
        orphanedAt,
        `interruption left the next matching request pending at scheduler check ${orphanedAt}`,
      );
    }),
  );

  it.effect(
    "returns a deterministic revision, omits buckets on matching ifRevision, coalesces conditional and plain scans, and works with maxStaleMs",
    () =>
      Effect.gen(function* () {
        yield* TestClock.setTime(Date.parse("2026-08-02T15:00:00Z"));
        const { home, settings } = yield* setup;
        yield* writeMessage(home, 1, 5);
        yield* Effect.gen(function* () {
          const service = yield* UsageService.make;
          const first = yield* service.readSummary(WINDOW);
          assert.isString(first.revision);
          assert.isUndefined(first.notModified);
          assert.isAbove(first.buckets.length, 0);

          const unchanged = yield* service.readSummary({
            ...WINDOW,
            ifRevision: first.revision,
          });
          assert.strictEqual(unchanged.revision, first.revision);
          assert.strictEqual(unchanged.notModified, true);
          assert.deepStrictEqual(unchanged.buckets, []);
          assert.isAbove(unchanged.sources.length, 0);

          const [conditionalConcurrent, plainConcurrent] = yield* Effect.all(
            [
              service.readSummary({ ...WINDOW, ifRevision: first.revision }),
              service.readSummary(WINDOW),
            ],
            { concurrency: "unbounded" },
          );
          assert.strictEqual(conditionalConcurrent.notModified, true);
          assert.deepStrictEqual(conditionalConcurrent.buckets, []);
          assert.isUndefined(plainConcurrent.notModified);
          assert.deepStrictEqual(plainConcurrent.buckets, first.buckets);

          // Cached summary reuse under maxStaleMs preserves revision and honors ifRevision.
          yield* writeMessage(home, 2, 15);
          yield* TestClock.adjust("10 seconds");
          const staleNotModified = yield* service.readSummary({
            ...WINDOW,
            maxStaleMs: 60_000,
            ifRevision: first.revision,
          });
          assert.strictEqual(staleNotModified.revision, first.revision);
          assert.strictEqual(staleNotModified.notModified, true);
          assert.deepStrictEqual(staleNotModified.buckets, []);

          // Explicit fresh read (no maxStaleMs) sees the new disk record and returns full buckets.
          const changed = yield* service.readSummary({
            ...WINDOW,
            ifRevision: first.revision,
          });
          assert.isString(changed.revision);
          assert.notStrictEqual(changed.revision, first.revision);
          assert.isUndefined(changed.notModified);
          assert.isAbove(changed.buckets.length, 0);
          assert.strictEqual(totalOutputTokens(changed), 20);
        }).pipe(
          Effect.scoped,
          Effect.provide(layerService({ prefix: "usage-service-revision-test", home, settings })),
        );
      }),
  );
});
