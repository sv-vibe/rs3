// oxlint-disable effecttsgo/node-builtin-import -- the suite seeds and grows real
// transcript trees on disk, outside the service's Effect FileSystem.
import * as NodeFSP from "node:fs/promises";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeSqlite from "node:sqlite";
import * as NodeZlib from "node:zlib";

import { assert, describe, it } from "@effect/vitest";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as HostProcess from "@t3tools/shared/HostProcess";
import { mergeUsage } from "@t3tools/shared/usageMerge";
import {
  EnvironmentId,
  ProviderDriverKind,
  type ProviderInstanceConfig,
  ProviderInstanceId,
  UsageDay,
  type UsageSource,
  type UsageSummary,
  type UsageSummaryInput,
} from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as FileSystem from "effect/FileSystem";
import * as Context from "effect/Context";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Scheduler from "effect/Scheduler";
import * as Schema from "effect/Schema";
import * as TestClock from "effect/testing/TestClock";
import * as Tracer from "effect/Tracer";
import * as SqlClient from "effect/sql/SqlClient";
import * as Statement from "effect/sql/Statement";

import * as ServerConfig from "../config.ts";
import * as ServerSettings from "../serverSettings.ts";
import * as Sqlite from "../persistence/Sqlite.ts";
import * as ServerSecretStore from "../auth/ServerSecretStore.ts";
import * as BackgroundPolicy from "../background/BackgroundPolicy.ts";
import * as HostPowerMonitor from "../background/HostPowerMonitor.ts";
import * as ProviderHostLive from "../provider/ProviderHostLive.ts";
import * as ProviderHost from "@t3tools/provider-core/server/ProviderHost";
import { totalTokens, type UsageRecord } from "@t3tools/provider-core/server/usage";
import * as UsageService from "./UsageService.ts";
import { SCAN_CACHE_FILE_NAME } from "./usageScanCache.ts";

import { vi } from "vite-plus/test";
vi.mock(import("../provider/builtInDrivers.ts"), async (original) => {
  const drivers = await original();
  const { TEST_FORMATS } = await import("./usageTestFormats.ts");
  const schema = await import("effect/Schema");
  const effect = await import("effect/Effect");
  const path = await import("node:path");
  return {
    ...drivers,
    BUILT_IN_USAGE_DRIVERS: [
      ...drivers.BUILT_IN_USAGE_DRIVERS,
      {
        ...drivers.BUILT_IN_USAGE_DRIVERS[0]!,
        metadata: { ...drivers.BUILT_IN_USAGE_DRIVERS[0]!.metadata, hasDefaultInstance: false },
        driverKind: (await import("@t3tools/contracts")).ProviderDriverKind.make("fixture"),
        configSchema: schema.Struct({ homePath: schema.String }),
        usage: {
          kind: "transcripts",
          provider: "claude",
          format: TEST_FORMATS.simple,
          directories: ({ config }: { config?: { homePath: string } }) =>
            effect.succeed(config ? [{ dir: path.join(config.homePath, "projects") }] : []),
        },
      },
      {
        ...drivers.BUILT_IN_USAGE_DRIVERS[0]!,
        metadata: { ...drivers.BUILT_IN_USAGE_DRIVERS[0]!.metadata, hasDefaultInstance: false },
        driverKind: (await import("@t3tools/contracts")).ProviderDriverKind.make("secondary"),
        configSchema: schema.Struct({ homePath: schema.String }),
        usage: {
          kind: "transcripts",
          provider: "pi",
          format: TEST_FORMATS.secondary,
          directories: ({ config }: { config?: { homePath: string } }) =>
            effect.succeed(config ? [{ dir: config.homePath }] : []),
        },
      },
    ] as typeof drivers.BUILT_IN_USAGE_DRIVERS,
  };
});
const encodeUnknownJson = Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown));
const encodeUnknownJsonString = Schema.encodeSync(Schema.fromJsonString(Schema.Unknown));
const decodeUnknownJsonString = Schema.decodeSync(Schema.fromJsonString(Schema.Unknown));

function fixtureLine(
  id: number,
  outputTokens: number,
  model = "claude-fable-5",
  sessionId = "session-1",
): string {
  return `${JSON.stringify({
    type: "assistant",
    timestamp: "2026-08-01T10:00:00Z",
    requestId: `req_${id}`,
    sessionId,
    message: {
      id: `msg_${id}`,
      model,
      usage: { input_tokens: 10, output_tokens: outputTokens },
    },
  })}\n`;
}

/** One content-block line of message `msg_1`; Claude Code writes several per message. */
function fixtureCopy(usage: Readonly<Record<string, unknown>>): string {
  return `${JSON.stringify({
    type: "assistant",
    timestamp: "2026-08-01T10:00:00Z",
    requestId: "req_1",
    sessionId: "session-1",
    message: { id: "msg_1", model: "claude-fable-5", usage },
  })}\n`;
}

// A subagent message: its stream-start copy, then its final copy.
const PARTIAL_USAGE = {
  input_tokens: 2,
  cache_creation_input_tokens: 1097,
  cache_read_input_tokens: 67934,
  output_tokens: 3,
};
const COMPLETE_USAGE = {
  ...PARTIAL_USAGE,
  output_tokens: 264,
  output_tokens_details: { thinking_tokens: 120 },
};
const COMPLETE_TOTALS = {
  uncachedInputTokens: 2,
  cachedInputTokens: 67934,
  cacheCreationTokens: 1097,
  outputTokens: 264,
  reasoningTokens: 120,
};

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

const OLD_TRANSCRIPT_MTIME = Date.parse("2026-08-01T10:00:00Z") / 1000;

async function seedOldTranscript(file: string, id: number, tokens: number, model?: string) {
  await NodeFSP.writeFile(file, fixtureLine(id, tokens, model));
  await NodeFSP.utimes(file, OLD_TRANSCRIPT_MTIME, OLD_TRANSCRIPT_MTIME);
}

async function checkScanDelta(cachePath: string, base: { ino: number; size: number }) {
  const saved = await NodeFSP.stat(cachePath);
  assert.strictEqual(saved.ino, base.ino);
  assert.strictEqual(saved.size, base.size);
  assert.isBelow((await NodeFSP.stat(`${cachePath}.changes`)).size, base.size);
}

const setup = Effect.gen(function* () {
  const home = yield* Effect.promise(() =>
    NodeFSP.mkdtemp(NodePath.join(NodeOS.tmpdir(), "usage-service-test-")),
  );
  yield* Effect.addFinalizer(() =>
    Effect.promise(() => NodeFSP.rm(home, { recursive: true, force: true })),
  );
  const transcriptDir = NodePath.join(home, "claude", "projects", "proj");
  yield* Effect.promise(() => NodeFSP.mkdir(transcriptDir, { recursive: true }));
  return {
    home,
    transcript: NodePath.join(transcriptDir, "session.jsonl"),
    settings: {
      providerInstances: {
        [ProviderInstanceId.make("fixture")]: {
          driver: ProviderDriverKind.make("fixture"),
          config: { homePath: NodePath.join(home, "claude") },
        },
        [ProviderInstanceId.make("opencode")]: {
          driver: ProviderDriverKind.make("opencode"),
          enabled: false,
        },
      },
    },
  };
});

// One Antigravity step with 100 input and 7 output tokens on 2026-08-01T10:00Z.
// Usage reads only enabled instances the user allowed; most cases test reading, so they grant both.
const grantUsageAccess = (
  settings: Parameters<typeof ServerSettings.layerTest>[0],
): Parameters<typeof ServerSettings.layerTest>[0] =>
  settings?.providerInstances === undefined
    ? settings
    : {
        ...settings,
        providerInstances: Object.fromEntries(
          Object.entries(settings.providerInstances).map(([id, instance]) => [
            id,
            { enabled: true, usageAccess: "allowed", ...instance },
          ]),
        ),
      };

// Usage never reads an unconfigured default instance, so cases that read one add it explicitly.
const withDefaultInstances = <S extends { readonly providerInstances: object }>(
  settings: S,
  ...drivers: ReadonlyArray<string>
): S => ({
  ...settings,
  providerInstances: {
    ...Object.fromEntries(
      drivers.map((driver) => [
        ProviderInstanceId.make(driver),
        { driver: ProviderDriverKind.make(driver) },
      ]),
    ),
    ...settings.providerInstances,
  },
});

const layerService = (input: {
  readonly prefix: string;
  readonly home: string;
  readonly settings: Parameters<typeof ServerSettings.layerTest>[0];
  readonly environment?: NodeJS.ProcessEnv;
  readonly platform?: NodeJS.Platform;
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
    Layer.provideMerge(Layer.succeed(HostProcess.Platform, input.platform ?? "linux")),
    Layer.provideMerge(Layer.succeed(HostProcess.Hostname, "usage-test-host")),
    Layer.provideMerge(Layer.succeed(HostProcess.HomeDirectory, input.home)),
    Layer.provideMerge(ServerSettings.layerTest(grantUsageAccess(input.settings))),
    Layer.provideMerge(
      Layer.succeed(HostProcess.Environment, {
        HOME: input.home,
        OPENCODE_DATA_DIR: NodePath.join(input.home, "opencode"),
        XDG_CONFIG_HOME: NodePath.join(input.home, "config"),
        APPDATA: NodePath.join(input.home, "config"),
        ...input.environment,
      }),
    ),
  );

function totalOutputTokens(summary: { buckets: readonly { totals: { outputTokens: number } }[] }) {
  return summary.buckets.reduce((sum, bucket) => sum + bucket.totals.outputTokens, 0);
}

const CURSOR_NOW = Date.parse("2026-08-02T12:00:00Z");
const HOUR_MS = 60 * 60 * 1000;
describe("UsageService", () => {
  it.effect("includes OpenCode history", () =>
    Effect.gen(function* () {
      const { settings, home } = yield* setup;
      const root = NodePath.join(home, "opencode");
      const message = yield* encodeUnknownJson({
        id: "msg_1",
        sessionID: "session-1",
        role: "assistant",
        modelID: "example-model",
        time: { created: Date.parse("2026-08-01T10:00:00Z") },
        tokens: { input: 10, output: 5, reasoning: 2, cache: { read: 20, write: 3 } },
      });
      yield* Effect.promise(async () => {
        const directory = NodePath.join(root, "storage", "message", "session-1");
        await NodeFSP.mkdir(directory, { recursive: true });
        await NodeFSP.writeFile(NodePath.join(directory, "msg_1.json"), message);
      });
      const service = yield* UsageService.make.pipe(
        Effect.provide(
          layerService({
            prefix: "usage-service-opencode",
            home,
            settings: withDefaultInstances({ providerInstances: {} }, "opencode"),
          }),
        ),
      );
      const summary = yield* service.readSummary(WINDOW);
      assert.strictEqual(summary.buckets[0]?.provider, "opencode");
      assert.isFalse(summary.buckets.some((bucket) => bucket.provider === "cursor"));
      assert.isFalse(summary.sources.some((source) => source.fingerprint.provider === "cursor"));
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
      const { transcript, settings, home } = yield* setup;
      yield* Effect.promise(() => NodeFSP.writeFile(transcript, fixtureLine(1, 5)));
      const claude = {
        driver: ProviderDriverKind.make("fixture"),
        config: { homePath: NodePath.join(home, "claude") },
      };
      yield* Effect.gen(function* () {
        const settingsService = yield* ServerSettings.ServerSettingsService;
        const setFixture = (instance: ProviderInstanceConfig) =>
          Effect.flatMap(settingsService.getSettings, (current) =>
            settingsService.updateSettings({
              providerInstances: {
                ...current.providerInstances,
                [ProviderInstanceId.make("fixture")]: instance,
              },
            }),
          );
        // layerService grants every initial instance, so the grant is withdrawn here.
        yield* setFixture({ ...claude, enabled: true });
        const service = yield* UsageService.make;
        const asked = yield* service.readSummary(WINDOW);
        assert.isFalse(asked.buckets.some((bucket) => bucket.provider === "claude"));
        assert.isFalse(
          asked.sources.some((source) => source.fingerprint.resolvedHomePath.endsWith("projects")),
        );
        assert.deepStrictEqual(asked.accessRequests, [
          {
            instanceId: ProviderInstanceId.make("fixture"),
            driver: ProviderDriverKind.make("fixture"),
            provider: "claude",
            paths: [NodePath.join(home, "claude", "projects")],
          },
        ]);

        yield* setFixture({ ...claude, enabled: true, usageAccess: "allowed" });
        const allowed = yield* service.readSummary(WINDOW);
        assert.strictEqual(totalOutputTokens(allowed), 5);
        assert.deepStrictEqual(allowed.accessRequests, []);

        // Denying stops counting history already scanned, and a denied agent is not asked again.
        yield* setFixture({ ...claude, enabled: true, usageAccess: "denied" });
        const denied = yield* service.readSummary(WINDOW);
        assert.isFalse(denied.buckets.some((bucket) => bucket.provider === "claude"));
        assert.deepStrictEqual(denied.accessRequests, []);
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

  it.effect("asks without scanning when nothing is allowed, then reads once allowed", () =>
    Effect.gen(function* () {
      const { transcript, home } = yield* setup;
      yield* Effect.promise(() => NodeFSP.writeFile(transcript, fixtureLine(1, 5)));
      const claude = {
        driver: ProviderDriverKind.make("fixture"),
        config: { homePath: NodePath.join(home, "claude") },
        enabled: true,
      };
      const disabledAllowed = {
        driver: ProviderDriverKind.make("opencode"),
        enabled: false,
        usageAccess: "allowed" as const,
      };
      const provisional = { ...WINDOW, provisional: true };
      yield* Effect.gen(function* () {
        const settingsService = yield* ServerSettings.ServerSettingsService;
        const setInstances = (providerInstances: Record<string, ProviderInstanceConfig>) =>
          settingsService.updateSettings({ providerInstances });
        yield* setInstances({
          [ProviderInstanceId.make("fixture")]: claude,
          [ProviderInstanceId.make("opencode")]: disabledAllowed,
        });
        const service = yield* UsageService.make;
        const asked = yield* service.readSummary(provisional);
        assert.deepStrictEqual(asked.buckets, []);
        assert.isTrue(asked.accessRequests?.some((request) => request.instanceId === "fixture"));

        yield* setInstances({
          [ProviderInstanceId.make("fixture")]: { ...claude, usageAccess: "allowed" },
          [ProviderInstanceId.make("opencode")]: disabledAllowed,
        });
        const allowed = yield* service.readSummary(provisional);
        assert.strictEqual(totalOutputTokens(allowed), 5);
        assert.deepStrictEqual(allowed.buckets, (yield* service.readSummary(WINDOW)).buckets);
      }).pipe(
        Effect.scoped,
        Effect.provide(
          layerService({
            prefix: "usage-service-ungranted",
            home,
            settings: { providerInstances: {} },
          }),
        ),
      );
    }),
  );

  it.effect(
    "answers a provisional read from the last scan, then the exact read adds what changed",
    () =>
      Effect.gen(function* () {
        const { transcript, settings, home } = yield* setup;
        yield* Effect.promise(() => NodeFSP.writeFile(transcript, fixtureLine(1, 5)));
        const provisional = { ...WINDOW, provisional: true };
        const fixtureSource = (summary: UsageSummary) =>
          summary.sources.find(
            (source) =>
              source.fingerprint.provider === "claude" &&
              source.fingerprint.resolvedHomePath.endsWith("projects"),
          );
        yield* Effect.gen(function* () {
          // With nothing persisted, the first answer is a full scan.
          const service = yield* UsageService.make;
          const loop = NodePath.join(NodePath.dirname(transcript), "loop.jsonl");
          yield* Effect.promise(() => NodeFSP.symlink(loop, loop, "junction"));
          assert.strictEqual(
            fixtureSource(yield* service.readSummary(provisional))?.status,
            "partial",
          );
          yield* Effect.promise(() => NodeFSP.rm(loop));
          // A scan that missed a path covers nothing, so this is a full scan too.
          assert.isUndefined(fixtureSource(yield* service.readSummary(provisional))?.refreshing);
          yield* service.awaitPersisted;

          yield* Effect.promise(() => NodeFSP.appendFile(transcript, fixtureLine(2, 7)));
          const restarted = yield* UsageService.make;
          const saved = yield* restarted.readSummary(provisional);
          assert.strictEqual(totalOutputTokens(saved), 5);
          assert.isTrue(fixtureSource(saved)?.refreshing);
          // A window that starts before the saved scan could only show part of its usage.
          const wider = yield* restarted.readSummary({
            ...provisional,
            sinceDay: UsageDay.make("2026-07-01"),
          });
          assert.strictEqual(totalOutputTokens(wider), 12);
          assert.isUndefined(fixtureSource(wider)?.refreshing);
          const refreshed = yield* restarted.readSummary({ ...WINDOW, awaitRefresh: true });
          assert.strictEqual(totalOutputTokens(refreshed), 12);
          assert.isUndefined(fixtureSource(refreshed)?.refreshing);
          // Saved usage with nothing to show marks nothing refreshing, so it must not be the answer.
          yield* Effect.promise(() =>
            NodeFSP.appendFile(transcript, fixtureLine(3, 11, "fixture-other")),
          );
          const unseen = yield* restarted.readSummary({
            ...provisional,
            modelFilter: { include: [{ model: "fixture-other" }] },
          });
          assert.strictEqual(totalOutputTokens(unseen), 11);
          yield* restarted.awaitPersisted;

          // A saved scan with an entry this server cannot read covers nothing.
          const { stateDir } = yield* ServerConfig.ServerConfig;
          const cachePath = NodePath.join(stateDir, SCAN_CACHE_FILE_NAME);
          yield* Effect.promise(async () => {
            const document = decodeUnknownJsonString(await NodeFSP.readFile(cachePath, "utf8")) as {
              files: Record<string, Record<string, unknown>>;
            };
            const [entry] = Object.values(document.files);
            document.files[NodePath.join(NodePath.dirname(transcript), "broken.jsonl")] = {
              ...entry,
              r: "broken",
            };
            await NodeFSP.writeFile(cachePath, JSON.stringify(document));
          });
          const reloaded = yield* UsageService.make;
          assert.isUndefined(fixtureSource(yield* reloaded.readSummary(provisional))?.refreshing);
        }).pipe(
          Effect.scoped,
          Effect.provide(layerService({ prefix: "usage-service-provisional", home, settings })),
        );
      }),
  );

  it.effect("filters original model IDs before aliases, buckets and session counts", () =>
    Effect.gen(function* () {
      const { transcript, settings, home } = yield* setup;
      yield* Effect.promise(() =>
        NodeFSP.writeFile(
          transcript,
          fixtureLine(1, 3, "orbit-1", "mixed") +
            fixtureLine(2, 5, "orbit-2", "mixed") +
            fixtureLine(3, 7, "drift-9", "mixed") +
            fixtureLine(4, 11, "drift-9", "excluded-only"),
        ),
      );
      const include = {
        // The opencode selector must not match the Claude drift-9 records.
        include: [
          { provider: "claude", model: "orbit-1" },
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
            { provider: "claude", model: "orbit-1" },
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

  it.effect("preserves saved tokens and sessions after transcript cleanup and restart", () =>
    Effect.gen(function* () {
      const { transcript, settings, home } = yield* setup;
      const alias = NodePath.join(home, "claude-alias");
      yield* Effect.promise(() =>
        NodeFSP.symlink(NodePath.join(home, "claude"), alias, "junction"),
      );
      const content = fixtureLine(1, 5);
      yield* Effect.promise(() => NodeFSP.writeFile(transcript, content));
      yield* Effect.gen(function* () {
        const service = yield* UsageService.make;
        const first = yield* service.readSummary(WINDOW);
        assert.strictEqual(totalOutputTokens(first), 5);

        yield* Effect.promise(() => NodeFSP.rm(transcript));
        const deleted = yield* service.readSummary(WINDOW);
        assert.deepStrictEqual(deleted.buckets, first.buckets);
        assert.deepStrictEqual(deleted.sources, first.sources);

        yield* service.awaitPersisted;
        const restarted = yield* UsageService.make;
        const restored = yield* restarted.readSummary(WINDOW);
        assert.deepStrictEqual(restored.buckets, first.buckets);
        assert.deepStrictEqual(restored.sources, first.sources);

        yield* Effect.promise(() => NodeFSP.writeFile(transcript + ".jsonl", content));
        const moved = yield* restarted.readSummary(WINDOW);
        assert.deepStrictEqual(moved.buckets, first.buckets);
        assert.strictEqual(moved.sources[0]?.distinctSessions, 1);
        yield* restarted.awaitPersisted;

        const replacementProjects = NodePath.join(home, "replacement-projects");
        yield* Effect.promise(() => NodeFSP.mkdir(replacementProjects));
        yield* Effect.promise(() =>
          NodeFSP.rm(NodePath.join(home, "claude", "projects"), { recursive: true }),
        );
        const afterRootCleanup = yield* UsageService.make;
        const missingRoot = yield* afterRootCleanup.readSummary(WINDOW);
        assert.deepStrictEqual(missingRoot.buckets, first.buckets);
        assert.strictEqual(missingRoot.sources[0]?.distinctSessions, 1);
        assert.strictEqual(missingRoot.sources[0]?.status, "ok");
        assert.deepStrictEqual(missingRoot.sources[0]?.fingerprint, first.sources[0]?.fingerprint);
        yield* Effect.promise(async () => {
          const projects = NodePath.join(home, "claude", "projects");
          await NodeFSP.rename(replacementProjects, projects);
          await NodeFSP.writeFile(NodePath.join(projects, "new.jsonl"), fixtureLine(2, 7));
        });
        const recreated = yield* afterRootCleanup.readSummary(WINDOW);
        assert.strictEqual(totalOutputTokens(recreated), 12);
        assert.deepStrictEqual(recreated.sources[0]?.fingerprint, first.sources[0]?.fingerprint);

        const merged = mergeUsage(
          [
            {
              environmentId: EnvironmentId.make("cleanup-test"),
              label: "test",
              summary: recreated,
            },
            {
              environmentId: EnvironmentId.make("other-environment"),
              label: "before cleanup",
              summary: first,
            },
          ],
          missingRoot.contractVersion,
        );
        assert.strictEqual(merged.outputTokens, 12);
        assert.strictEqual(merged.sessions, 1);

        const outsideWindow = yield* restarted.readSummary({
          ...WINDOW,
          sinceDay: UsageDay.make("2026-08-02"),
        });
        assert.deepStrictEqual(outsideWindow.buckets, []);
        assert.strictEqual(outsideWindow.sources[0]?.distinctSessions, 0);
      }).pipe(
        Effect.scoped,
        Effect.provide(
          layerService({
            prefix: "usage-service-cleanup-test",
            home,
            settings: {
              providerInstances: {
                ...settings.providerInstances,
                [ProviderInstanceId.make("fixture")]: {
                  driver: ProviderDriverKind.make("fixture"),
                  config: { homePath: alias },
                },
              },
            },
          }),
        ),
      );
    }),
  );

  it.effect.each([
    { label: "the default 92 days", retention: undefined, expected: 1 },
    { label: "unlimited", retention: "unlimited" as const, expected: 15 },
  ])(
    "retains deleted transcripts according to $label across restart and settings changes",
    ({ retention, expected }) =>
      Effect.gen(function* () {
        const { transcript, settings, home } = yield* setup;
        const now = Date.parse("2026-08-02T12:00:00Z");
        yield* TestClock.setTime(now);
        const window = { ...WINDOW, sinceDay: UsageDay.make("2024-01-01") };
        const files = [92, 93, 180, 730].map((days, index) => ({
          path: `${transcript}-${index}.jsonl`,
          timestamp: now - days * 86400000,
          content: fixtureLine(index, 2 ** index).replace(
            "2026-08-01T10:00:00Z",
            DateTime.formatIso(DateTime.makeUnsafe(now - days * 86400000)),
          ),
        }));
        yield* Effect.promise(async () => {
          for (const file of files) {
            await NodeFSP.writeFile(file.path, file.content);
            await NodeFSP.utimes(file.path, file.timestamp / 1000, file.timestamp / 1000);
          }
        });
        yield* Effect.gen(function* () {
          const service = yield* UsageService.make;
          const first = yield* service.readSummary(window);
          assert.strictEqual(totalOutputTokens(first), 15);
          yield* service.awaitPersisted;
          yield* Effect.forEach(files, (file) => Effect.promise(() => NodeFSP.rm(file.path)), {
            concurrency: "unbounded",
            discard: true,
          });
          const restarted = yield* UsageService.make;
          const saved = yield* restarted.readSummary(window);
          assert.strictEqual(totalOutputTokens(saved), expected);
          assert.deepStrictEqual(saved.sources[0]?.fingerprint, first.sources[0]?.fingerprint);
          const narrow = yield* restarted.readSummary(WINDOW);
          assert.strictEqual(totalOutputTokens(narrow), 0);
          assert.strictEqual(narrow.sources[0]?.distinctSessions, 0);

          const config = yield* ServerSettings.ServerSettingsService;
          yield* config.updateSettings({ usageHistoryRetentionDays: 1 });
          assert.strictEqual(totalOutputTokens(yield* restarted.readSummary(window)), 0);
          yield* restarted.awaitPersisted;
          yield* config.updateSettings({ usageHistoryRetentionDays: "unlimited" });
          const afterPruning = yield* UsageService.make;
          assert.strictEqual(totalOutputTokens(yield* afterPruning.readSummary(window)), 0);
        }).pipe(
          Effect.provide(
            layerService({
              prefix: "usage-service-retention",
              home,
              settings: {
                ...settings,
                ...(retention === undefined ? {} : { usageHistoryRetentionDays: retention }),
              },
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
    "parses each cold transcript once across overlapping windows and keeps the settled summary cached",
    () =>
      Effect.gen(function* () {
        const { transcript, settings, home } = yield* setup;
        const paths = Array.from({ length: 12 }, (_, i) =>
          NodePath.join(NodePath.dirname(transcript), `session-${i}.jsonl`),
        );
        yield* Effect.forEach(paths, (file, i) =>
          Effect.promise(() =>
            NodeFSP.writeFile(file, fixtureLine(i, i + 1, "claude-fable-5", `session-${i % 5}`)),
          ),
        );
        const windows = ["2026-07-01", "2026-07-20", "2026-07-31"].map(
          (sinceDay): UsageSummaryInput => ({ ...WINDOW, sinceDay: UsageDay.make(sinceDay) }),
        );
        const serviceLayer = (prefix: string) => layerService({ prefix, home, settings });
        const sequential = yield* Effect.gen(function* () {
          const service = yield* UsageService.make;
          return yield* Effect.forEach(windows, (input) => service.readSummary(input));
        }).pipe(Effect.provide(serviceLayer("overlap-sequential")));

        const parsedFiles: unknown[] = [];
        let dirScans = 0;
        const parseTracer = Tracer.make({
          span(options) {
            const span = new Tracer.NativeSpan(options);
            const end = span.end.bind(span);
            span.end = (endTime, exit) => {
              end(endTime, exit);
              if (options.name === "UsageService.scanTranscriptDir") {
                dirScans += 1;
                const parsed = span.attributes.get("usage.files_parsed");
                if (parsed !== undefined) parsedFiles.push(parsed);
              }
            };
            return span;
          },
        });
        const { overlapping, followUpDirScans } = yield* Effect.gen(function* () {
          const service = yield* UsageService.make;
          const overlapping = yield* Effect.forEach(
            windows,
            (input) => service.readSummary(input),
            {
              concurrency: "unbounded",
            },
          );
          // Every overlapping window reused the settled cold cache entries, so a follow-up maxStaleMs read hits summaryCache.
          const scansBefore = dirScans;
          const cached = yield* Effect.forEach(windows, (input) =>
            service.readSummary({ ...input, maxStaleMs: 60_000 }),
          );
          for (const [index, summary] of cached.entries()) {
            assert.strictEqual(summary.revision, overlapping[index]!.revision);
          }
          return { overlapping, followUpDirScans: dirScans - scansBefore };
        }).pipe(Effect.withTracer(parseTracer), Effect.provide(serviceLayer("overlap-concurrent")));

        // Each window scans the same 12 cold transcripts; only one scan parses each.
        assert.strictEqual(
          parsedFiles.reduce((sum: number, count) => sum + Number(count), 0),
          paths.length,
        );
        assert.strictEqual(followUpDirScans, 0);
        for (const [index, summary] of overlapping.entries()) {
          assert.strictEqual(totalOutputTokens(summary), 78);
          assert.deepStrictEqual(summary.buckets, sequential[index]!.buckets);
          assert.deepStrictEqual(summary.sources, sequential[index]!.sources);
        }
      }).pipe(Effect.scoped),
  );

  it.effect("persists only changed transcripts and restores their usage after deletion", () =>
    Effect.gen(function* () {
      const { transcript, settings, home } = yield* setup;
      const paths = Array.from({ length: 16 }, (_, i) =>
        NodePath.join(NodePath.dirname(transcript), `session-${i}.jsonl`),
      );
      yield* Effect.forEach(paths, (file, i) =>
        Effect.promise(() => NodeFSP.writeFile(file, fixtureLine(i, 1))),
      );
      yield* Effect.gen(function* () {
        const { stateDir } = yield* ServerConfig.ServerConfig;
        const cachePath = NodePath.join(stateDir, SCAN_CACHE_FILE_NAME);
        const service = yield* UsageService.make;
        assert.strictEqual(totalOutputTokens(yield* service.readSummary(WINDOW)), 16);
        yield* service.awaitPersisted;
        const base = yield* Effect.promise(() => NodeFSP.stat(cachePath));
        for (const i of [0, 1]) {
          yield* Effect.promise(() => NodeFSP.appendFile(paths[i]!, fixtureLine(20 + i, 2)));
          const current = i === 0 ? service : yield* UsageService.make;
          assert.strictEqual(totalOutputTokens(yield* current.readSummary(WINDOW)), 18 + i * 2);
          yield* current.awaitPersisted;
          const saved = yield* Effect.promise(() => NodeFSP.stat(cachePath));
          assert.strictEqual(saved.ino, base.ino);
          assert.strictEqual(saved.size, base.size);
          const changes = yield* Effect.promise(() => NodeFSP.stat(`${cachePath}.changes`));
          assert.isBelow(changes.size, base.size);
        }
        yield* Effect.forEach(paths, (file) => Effect.promise(() => NodeFSP.rm(file)));
        const restored = yield* UsageService.make;
        assert.strictEqual(totalOutputTokens(yield* restored.readSummary(WINDOW)), 20);
        yield* restored.awaitPersisted;
      }).pipe(
        Effect.scoped,
        Effect.provide(layerService({ prefix: "usage-incremental", home, settings })),
      );
    }),
  );

  it.effect("persists walked files ahead of deleted copies without replacing the base", () =>
    Effect.gen(function* () {
      const { transcript, settings, home } = yield* setup;
      yield* TestClock.setTime(Date.parse("2026-08-03T12:00:00Z"));
      const expired = `${transcript}-old.jsonl`;
      yield* Effect.promise(() => seedOldTranscript(expired, 2, 11));
      const paths = Array.from({ length: 16 }, (_, i) => `${transcript}-${i}.jsonl`);
      yield* Effect.forEach(paths, (file, i) =>
        Effect.promise(() => NodeFSP.writeFile(file, fixtureLine(1, 5, `copy-${i}`))),
      );
      yield* Effect.gen(function* () {
        const { stateDir } = yield* ServerConfig.ServerConfig;
        const cachePath = NodePath.join(stateDir, SCAN_CACHE_FILE_NAME);
        const service = yield* UsageService.make;
        const first = yield* service.readSummary(HOURLY);
        yield* service.awaitPersisted;
        const base = yield* Effect.promise(() => NodeFSP.stat(cachePath));
        const firstPath = paths.find((_, i) => first.buckets.some((b) => b.model === `copy-${i}`));
        assert.ok(firstPath);
        yield* Effect.promise(() => NodeFSP.rm(firstPath));
        const reordered = yield* service.readSummary(HOURLY);
        assert.notDeepEqual(reordered.buckets, first.buckets);
        yield* service.awaitPersisted;
        const checkDelta = Effect.promise(() => checkScanDelta(cachePath, base));
        yield* checkDelta;
        yield* Effect.promise(async () => {
          for (const file of paths) if (file !== firstPath) await NodeFSP.rm(file);
          await NodeFSP.rm(expired);
          await seedOldTranscript(transcript, 1, 7, "new-owner");
        });
        const next = yield* UsageService.make;
        const exact = yield* next.readSummary(HOURLY);
        assert.strictEqual(totalOutputTokens(exact), 18);
        assert.isTrue(exact.buckets.some((bucket) => bucket.model === "new-owner"));
        yield* next.awaitPersisted;
        yield* checkDelta;
        const restarted = yield* UsageService.make;
        const restored = yield* restarted.readSummary({ ...HOURLY, provisional: true });
        assert.isTrue(restored.sources.some((source) => source.refreshing));
        assert.deepStrictEqual(restored.buckets, exact.buckets);
        assert.deepStrictEqual((yield* restarted.readSummary(HOURLY)).buckets, exact.buckets);
        const config = yield* ServerSettings.ServerSettingsService;
        yield* config.updateSettings({ usageHistoryRetentionDays: 1 });
        yield* Effect.promise(() => NodeFSP.rm(transcript));
        const pruned = yield* restarted.readSummary(HOURLY);
        assert.strictEqual(totalOutputTokens(pruned), 5);
        assert.deepStrictEqual(
          pruned.buckets,
          reordered.buckets.filter((b) => b.model.startsWith("copy-")),
        );
        yield* restarted.awaitPersisted;
        yield* checkDelta;
        yield* config.updateSettings({ usageHistoryRetentionDays: "unlimited" });
        const widened = yield* UsageService.make;
        assert.deepStrictEqual((yield* widened.readSummary(HOURLY)).buckets, pruned.buckets);
        yield* widened.awaitPersisted;
      }).pipe(
        Effect.scoped,
        Effect.provide(layerService({ prefix: "usage-delta-order", home, settings })),
      );
    }),
  );

  it.effect.each(["readable", "malformed", "unreadable"] as const)(
    "merges deleted history from v21 and v20 caches and their %s changes files",
    (changesFile) =>
      Effect.gen(function* () {
        const { transcript, settings, home } = yield* setup;
        const paths = Array.from({ length: 16 }, (_, i) =>
          NodePath.join(NodePath.dirname(transcript), `session-${i}.jsonl`),
        );
        yield* Effect.forEach(paths, (file, i) =>
          Effect.promise(() =>
            i === 0 ? seedOldTranscript(file, i, 100) : NodeFSP.writeFile(file, fixtureLine(i, 1)),
          ),
        );
        yield* Effect.gen(function* () {
          const { stateDir } = yield* ServerConfig.ServerConfig;
          const cachePath = NodePath.join(stateDir, SCAN_CACHE_FILE_NAME);
          const cacheFiles = Effect.promise(async () =>
            (await NodeFSP.readdir(stateDir))
              .filter((name) => /^usage-scan-cache-v2[01]\./.test(name))
              .toSorted(),
          );
          const service = yield* UsageService.make;
          yield* service.readSummary(WINDOW);
          yield* service.awaitPersisted;
          yield* Effect.promise(async () => {
            // The same mtime and a smaller size still replace the snapshot.
            await seedOldTranscript(paths[0]!, 0, 3);
            await NodeFSP.appendFile(paths[1]!, fixtureLine(21, 4));
          });
          assert.strictEqual(totalOutputTokens(yield* service.readSummary(WINDOW)), 22);
          yield* service.awaitPersisted;

          const readable = changesFile === "readable";
          const patches = yield* Effect.promise(async () => {
            const saved = new Map<string, string>();
            for (const suffix of ["", ".changes"]) {
              const document = decodeUnknownJsonString(
                await NodeFSP.readFile(`${cachePath}${suffix}`, "utf8"),
              ) as { files: Record<string, unknown> };
              for (const version of [21, 20]) {
                const files = Object.fromEntries(
                  Object.entries(document.files).filter(
                    ([path]) =>
                      (NodePath.basename(path) === "session-0.jsonl") === (version === 21),
                  ),
                );
                const text = encodeUnknownJsonString({
                  ...document,
                  files,
                  version,
                  baseId: String(version),
                });
                const target = NodePath.join(
                  stateDir,
                  `usage-scan-cache-v${version}.json${suffix}`,
                );
                if (suffix === ".changes" && !readable) {
                  saved.set(target, text);
                  if (changesFile === "malformed") await NodeFSP.writeFile(target, "{");
                  else await NodeFSP.mkdir(target);
                } else await NodeFSP.writeFile(target, text);
              }
              await NodeFSP.rm(`${cachePath}${suffix}`);
            }
            for (const file of paths) await NodeFSP.rm(file);
            return saved;
          });

          if (!readable) {
            const upgraded = yield* UsageService.make;
            assert.strictEqual(totalOutputTokens(yield* upgraded.readSummary(WINDOW)), 115);
            yield* upgraded.awaitPersisted;
            yield* Effect.promise(() => NodeFSP.stat(cachePath));
            assert.deepStrictEqual(yield* cacheFiles, [
              "usage-scan-cache-v20.json",
              "usage-scan-cache-v20.json.changes",
              "usage-scan-cache-v21.json",
              "usage-scan-cache-v21.json.changes",
            ]);
            yield* Effect.promise(async () => {
              for (const [path, text] of patches) {
                await NodeFSP.rm(path, { recursive: true });
                await NodeFSP.writeFile(path, text);
              }
            });
          }

          const merged = yield* UsageService.make;
          assert.strictEqual(totalOutputTokens(yield* merged.readSummary(WINDOW)), 22);
          yield* merged.awaitPersisted;
          assert.deepStrictEqual(yield* cacheFiles, []);
          const restarted = yield* UsageService.make;
          assert.strictEqual(totalOutputTokens(yield* restarted.readSummary(WINDOW)), 22);
        }).pipe(
          Effect.scoped,
          Effect.provide(layerService({ prefix: "usage-changes-upgrade", home, settings })),
        );
      }),
  );

  it.effect("keeps usage that only an older server's v20 snapshot holds", () =>
    Effect.gen(function* () {
      const { transcript, settings, home } = yield* setup;
      const deleted = NodePath.join(NodePath.dirname(transcript), "deleted.jsonl");
      yield* Effect.promise(async () => {
        await NodeFSP.writeFile(transcript, fixtureLine(1, 10));
        await NodeFSP.writeFile(deleted, fixtureLine(2, 5));
      });
      yield* Effect.gen(function* () {
        const { stateDir } = yield* ServerConfig.ServerConfig;
        const cachePath = NodePath.join(stateDir, SCAN_CACHE_FILE_NAME);
        const legacyPath = NodePath.join(stateDir, "usage-scan-cache-v20.json");
        const older = yield* UsageService.make;
        assert.strictEqual(totalOutputTokens(yield* older.readSummary(WINDOW)), 15);
        yield* older.awaitPersisted;
        const legacySnapshot = yield* Effect.promise(async () => {
          const document = decodeUnknownJsonString(
            await NodeFSP.readFile(cachePath, "utf8"),
          ) as object;
          await NodeFSP.rm(cachePath);
          await NodeFSP.rm(deleted);
          await NodeFSP.writeFile(legacyPath, "{");
          return encodeUnknownJsonString({ ...document, version: 20 });
        });

        const current = yield* UsageService.make;
        assert.strictEqual(totalOutputTokens(yield* current.readSummary(WINDOW)), 10);
        yield* current.awaitPersisted;
        yield* Effect.promise(async () => {
          assert.strictEqual(await NodeFSP.readFile(legacyPath, "utf8"), "{");
          await NodeFSP.writeFile(legacyPath, legacySnapshot);
        });

        const merged = yield* UsageService.make;
        assert.strictEqual(totalOutputTokens(yield* merged.readSummary(WINDOW)), 15);
        yield* merged.awaitPersisted;
        assert.notInclude(
          yield* Effect.promise(() => NodeFSP.readdir(stateDir)),
          "usage-scan-cache-v20.json",
        );
        const restarted = yield* UsageService.make;
        assert.strictEqual(totalOutputTokens(yield* restarted.readSummary(WINDOW)), 15);
      }).pipe(
        Effect.scoped,
        Effect.provide(layerService({ prefix: "usage-v20-snapshot-merge", home, settings })),
      );
    }),
  );

  it.effect(
    "reuses fresh superset scans and cached summaries under maxStaleMs while bypassing them on explicit refresh",
    () =>
      Effect.gen(function* () {
        yield* TestClock.setTime(Date.parse("2026-08-02T15:00:00Z"));
        const { transcript, settings, home } = yield* setup;
        const earlier = NodePath.join(NodePath.dirname(transcript), "earlier.jsonl");
        yield* Effect.promise(async () => {
          await NodeFSP.writeFile(earlier, fixtureLine(1, 5));
          await NodeFSP.writeFile(
            transcript,
            fixtureLine(2, 7).replace("2026-08-01T10:00:00Z", "2026-08-02T12:00:00Z"),
          );
        });
        const service = yield* UsageService.make.pipe(
          Effect.provide(layerService({ prefix: "usage-service-max-stale", home, settings })),
        );

        const wide = yield* service.readSummary(WINDOW);
        assert.strictEqual(totalOutputTokens(wide), 12);

        // Append new usage on disk; a maxStaleMs read reuses the fresh scan without walking disk.
        yield* Effect.promise(() =>
          NodeFSP.appendFile(
            transcript,
            fixtureLine(3, 9).replace("2026-08-01T10:00:00Z", "2026-08-02T13:00:00Z"),
          ),
        );
        yield* TestClock.adjust("10 seconds");
        const cachedWide = yield* service.readSummary({ ...WINDOW, maxStaleMs: 60_000 });
        assert.strictEqual(totalOutputTokens(cachedWide), 12);
        // A reused answer keeps its scan time, so a newer scan of the same directory still wins a merge.
        assert.strictEqual(cachedWide.readAt, wide.readAt);

        // Narrower window reuses the fresh wide scan's cached files and pre-aggregated rollups.
        const narrow = yield* service.readSummary({
          ...WINDOW,
          sinceDay: UsageDay.make("2026-08-02"),
          untilDay: UsageDay.make("2026-08-02"),
          maxStaleMs: 60_000,
        });
        assert.strictEqual(totalOutputTokens(narrow), 7);
        assert.strictEqual(Date.parse(narrow.readAt), Date.parse(wide.readAt));

        // Explicit refresh (no maxStaleMs) scans disk immediately and sees the new record.
        const refreshed = yield* service.readSummary(WINDOW);
        assert.strictEqual(totalOutputTokens(refreshed), 21);

        // Once maxStaleMs expires, stale reuse stops and a fresh scan runs again.
        yield* Effect.promise(() =>
          NodeFSP.appendFile(
            transcript,
            fixtureLine(4, 4).replace("2026-08-01T10:00:00Z", "2026-08-02T14:00:00Z"),
          ),
        );
        yield* TestClock.adjust("65 seconds");
        const expired = yield* service.readSummary({ ...WINDOW, maxStaleMs: 60_000 });
        assert.strictEqual(totalOutputTokens(expired), 25);
      }),
  );

  it.effect(
    "matches exact aggregation with pre-aggregated daily rollups across duplicates, aliases, filters, and malformed lines",
    () =>
      Effect.gen(function* () {
        yield* TestClock.setTime(Date.parse("2026-09-05T12:00:00Z"));
        const { transcript, settings, home } = yield* setup;
        const dir = NodePath.dirname(transcript);
        const dupFile = NodePath.join(dir, "dup.jsonl");
        const isolatedFile = NodePath.join(dir, "isolated.jsonl");
        const malformedFile = NodePath.join(dir, "malformed.jsonl");
        yield* Effect.promise(async () => {
          await NodeFSP.writeFile(transcript, fixtureLine(1, 5, "model-a"));
          await NodeFSP.writeFile(
            dupFile,
            fixtureLine(1, 8, "model-a") + fixtureLine(2, 3, "model-b"),
          );
          await NodeFSP.writeFile(
            isolatedFile,
            fixtureLine(10, 11, "model-alias") + fixtureLine(11, 4, "model-b"),
          );
          await NodeFSP.writeFile(malformedFile, "{bad json\n" + fixtureLine(12, 2, "model-a"));
        });
        const configuredSettings = {
          ...settings,
          usageModelAliases: { "model-alias": "model-a" },
        };
        const service = yield* UsageService.make.pipe(
          Effect.provide(
            layerService({
              prefix: "usage-service-rollup-equivalence",
              home,
              settings: configuredSettings,
            }),
          ),
        );

        const full = yield* service.readSummary(WINDOW);
        const filtered = yield* service.readSummary({
          ...WINDOW,
          modelFilter: { exclude: [{ model: "model-b" }] },
        });
        // Re-reading exercises the cached PreAggregatedFileRollup path on isolated files.
        const secondFull = yield* service.readSummary(WINDOW);
        assert.deepStrictEqual(secondFull.buckets, full.buckets);
        assert.deepStrictEqual(
          secondFull.sources.map((s) => [
            s.scannedFiles,
            s.skippedFiles,
            s.malformedRecords,
            s.distinctSessions,
          ]),
          full.sources.map((s) => [
            s.scannedFiles,
            s.skippedFiles,
            s.malformedRecords,
            s.distinctSessions,
          ]),
        );
        // Cross-file duplicate msg-1 merged max(5, 8) = 8; total = 8 + 3 + 11 + 4 + 2 = 28.
        assert.strictEqual(totalOutputTokens(full), 28);
        assert.strictEqual(
          full.sources.find(
            (source) =>
              source.fingerprint.provider === "claude" &&
              source.fingerprint.resolvedHomePath.endsWith("projects"),
          )?.distinctSessions,
          1,
        );
        // Filtered excludes model-b (3 + 4 = 7), keeping 8 + 11 + 2 = 21.
        assert.strictEqual(totalOutputTokens(filtered), 21);
      }),
  );

  it.effect(
    "answers cold provisional reads from the persisted summary snapshot, omits secrets from its cache key",
    () =>
      Effect.gen(function* () {
        const { transcript, settings, home } = yield* setup;
        yield* Effect.promise(() => NodeFSP.writeFile(transcript, fixtureLine(1, 5)));
        const secretToken = "sk-ant-super-secret-usage-test-token";
        const cursorSecret = "cur_live_secret_account_key_1";
        const mcpSecret = "mcp-header-super-secret-value";
        const secondarySessionDir = NodePath.join(home, "secondary-sessions");
        const settingsWithSecrets = {
          ...settings,
          providerInstances: {
            ...settings.providerInstances,
            [ProviderInstanceId.make("fixture")]: {
              ...settings.providerInstances[ProviderInstanceId.make("fixture")],
              environment: [
                { name: "ANTHROPIC_API_KEY", value: secretToken, sensitive: true },
                { name: "UNMARKED_SECRET_TOKEN", value: "unmarked-secret-token", sensitive: false },
                {
                  name: "XDG_DATA_HOME",
                  value: NodePath.join(home, "claude"),
                  sensitive: true,
                },
              ],
            },
            [ProviderInstanceId.make("secondary")]: {
              driver: ProviderDriverKind.make("secondary"),
              enabled: true,
              config: { homePath: secondarySessionDir },
            },
            [ProviderInstanceId.make("cursor")]: {
              driver: ProviderDriverKind.make("cursor"),
              enabled: false,
              environment: [{ name: "CURSOR_API_KEY", value: cursorSecret, sensitive: true }],
            },
          },
          mcpServers: {
            secretServer: {
              enabled: true,
              transport: {
                type: "stdio" as const,
                command: "node",
                args: [],
                env: [{ name: "MCP_SECRET_TOKEN", value: mcpSecret, sensitive: true }],
              },
            },
          },
        };
        const serviceLayer = layerService({
          prefix: "usage-service-persisted-summary",
          home,
          settings: settingsWithSecrets,
        });

        yield* Effect.gen(function* () {
          const service = yield* UsageService.make;
          const initial = yield* service.readSummary(WINDOW);
          assert.strictEqual(totalOutputTokens(initial), 5);
          yield* service.awaitPersisted;

          const { stateDir } = yield* ServerConfig.ServerConfig;
          const summaryPath = NodePath.join(stateDir, "usage-summary-cache-v1.json");
          const fileSystem = yield* FileSystem.FileSystem;
          assert.isTrue(yield* fileSystem.exists(summaryPath));
          const persistedText = yield* fileSystem.readFileString(summaryPath);
          assert.notInclude(persistedText, secretToken);
          assert.notInclude(persistedText, "unmarked-secret-token");
          assert.notInclude(persistedText, cursorSecret);
          assert.notInclude(persistedText, mcpSecret);
          assert.notInclude(persistedText, "--no-mcp");
          assert.include(persistedText, secondarySessionDir);
          assert.include(persistedText, "sha256:");

          // Restart serves provisional directly from usage-summary-cache-v1.json with refreshing: true.
          yield* Effect.promise(() => NodeFSP.appendFile(transcript, fixtureLine(2, 9)));
          const restarted = yield* UsageService.make;
          const fast = yield* restarted.readSummary({ ...WINDOW, provisional: true });
          assert.strictEqual(totalOutputTokens(fast), 5);
          assert.strictEqual(
            fast.sources.find(
              (source) =>
                source.fingerprint.provider === "claude" &&
                source.fingerprint.resolvedHomePath.endsWith("projects"),
            )?.refreshing,
            true,
          );
        }).pipe(Effect.scoped, Effect.provide(serviceLayer));
      }),
  );

  it.effect(
    "keeps distinct maxStaleMs bounds separate and preserves usage when two providers share a directory",
    () =>
      Effect.gen(function* () {
        yield* TestClock.setTime(Date.parse("2026-08-02T15:00:00Z"));
        const { transcript, settings, home } = yield* setup;
        const sharedDir = NodePath.join(home, "claude", "projects");
        const secondaryTranscript = NodePath.join(sharedDir, "proj", "secondary.jsonl");
        yield* Effect.promise(async () => {
          await NodeFSP.writeFile(transcript, fixtureLine(1, 5));
          await NodeFSP.writeFile(
            secondaryTranscript,
            fixtureLine(3, 11).replace('"message":', '"secondary":'),
          );
        });
        const sharedSettings = {
          ...withDefaultInstances(settings, "secondary"),
          providerInstances: {
            ...withDefaultInstances(settings, "secondary").providerInstances,
            [ProviderInstanceId.make("secondary")]: {
              driver: ProviderDriverKind.make("secondary"),
              enabled: true,
              config: { homePath: sharedDir },
            },
          },
        };
        const service = yield* UsageService.make.pipe(
          Effect.provide(
            layerService({
              prefix: "usage-service-max-stale-shared-dir",
              home,
              settings: sharedSettings,
            }),
          ),
        );

        const initial = yield* service.readSummary(WINDOW);
        assert.strictEqual(totalOutputTokens(initial), 16);

        // Append a new Claude record and advance 10s:
        // - maxStaleMs: 60_000 reuses the fresh scan for the wide summary (still includes both providers!)
        // - maxStaleMs: 1_000 is stricter than 10s and MUST NOT coalesce with the 60_000 scan.
        yield* Effect.promise(() => NodeFSP.appendFile(transcript, fixtureLine(2, 9)));
        yield* TestClock.adjust("10 seconds");
        const [relaxed, strict] = yield* Effect.all(
          [
            service.readSummary({ ...WINDOW, maxStaleMs: 60_000 }),
            service.readSummary({ ...WINDOW, maxStaleMs: 1_000 }),
          ],
          { concurrency: "unbounded" },
        );
        assert.strictEqual(totalOutputTokens(relaxed), 16);
        assert.strictEqual(totalOutputTokens(strict), 25);
        assert.isTrue(
          strict.buckets.some((bucket) => bucket.provider === "claude"),
          "Claude usage must remain present when sharing a directory with Pi",
        );
        assert.isTrue(
          strict.buckets.some((bucket) => bucket.provider === "pi"),
          "Pi usage must remain present when sharing a directory with Claude",
        );
      }),
  );

  it.effect(
    "returns a deterministic revision, omits buckets on matching ifRevision, coalesces conditional and plain scans, and works with maxStaleMs",
    () =>
      Effect.gen(function* () {
        yield* TestClock.setTime(Date.parse("2026-08-02T15:00:00Z"));
        const { transcript, home, settings } = yield* setup;
        yield* Effect.promise(() => NodeFSP.writeFile(transcript, fixtureLine(1, 5)));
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
          yield* Effect.promise(() => NodeFSP.appendFile(transcript, fixtureLine(2, 15)));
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
