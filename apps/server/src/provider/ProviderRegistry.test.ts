import * as ServerSecretStore from "../auth/ServerSecretStore.ts";
import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { describe, it, assert, expect } from "@effect/vitest";
import * as DateTime from "effect/DateTime";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Path from "effect/Path";
import * as PubSub from "effect/PubSub";
import * as Queue from "effect/Queue";
import * as Redacted from "effect/Redacted";
import * as Ref from "effect/Ref";
import * as Schema from "effect/Schema";
import * as Scope from "effect/Scope";
import * as Sink from "effect/Sink";
import * as Stream from "effect/Stream";
import * as TestClock from "effect/testing/TestClock";
import {
  EnvironmentId,
  DEFAULT_SERVER_SETTINGS,
  ProviderDriverKind,
  ProviderInstanceId,
  ServerSettings,
  ServerProvider,
  type ServerProviderSlashCommand,
  type ServerProviderUpdateState,
  type ServerSettings as ContractServerSettings,
} from "@t3tools/contracts";
import { HttpClient, HttpClientResponse } from "effect/http";
import { ChildProcessSpawner } from "effect/process";
import * as HostProcess from "@t3tools/shared/HostProcess";
import { WindowsShellEnvironment } from "@t3tools/shared/shell";
import { deepMerge } from "@t3tools/shared/Struct";
import { createModelCapabilities } from "@t3tools/shared/model";
import { applyServerSettingsPatch } from "@t3tools/shared/serverSettings";

import * as BackgroundPolicy from "../background/BackgroundPolicy.ts";
import * as ModelManifest from "./ModelManifest.ts";
import { applyProviderCompatibility } from "./providerCompatibility.ts";
import * as ResetCreditCoordinator from "./resetCreditCoordinator.ts";
import * as ProviderLatestVersions from "@t3tools/provider-core/server/ProviderLatestVersions";
import * as McpProviderSessions from "@t3tools/provider-core/server/McpProviderSessions";
import * as OpenCodeRuntime from "@t3tools/provider-opencode/server/OpenCodeRuntime";
import * as OpenCodeServerLedger from "@t3tools/provider-opencode/server/OpenCodeServerLedger";
import * as ProviderEventLoggers from "@t3tools/provider-core/server/ProviderEventLoggers";
import * as ProviderInstallationGate from "./ProviderInstallationGate.ts";
import * as ProviderInstanceRegistryHydration from "./ProviderInstanceRegistryHydration.ts";
import * as PortScanner from "../ports/PortScanner.ts";
import * as ServerConfig from "../config.ts";
import * as ServerSettingsModule from "../serverSettings.ts";
import * as SqlitePersistence from "../persistence/Sqlite.ts";
import {
  readProviderStatusCache,
  resolveProviderStatusCachePath,
  writeProviderStatusCache,
} from "./providerStatusCache.ts";
import { COMPACT_SLASH_COMMAND } from "@t3tools/provider-core/server/snapshotProbe";
import type {
  AnyProviderDriver,
  ProviderInstance,
  ProviderWorkspaceSnapshot,
} from "@t3tools/provider-core/server/driver";
import * as ProviderInstanceRegistry from "./ProviderInstanceRegistry.ts";
import * as ProviderInstanceRegistryMutator from "./ProviderInstanceRegistryMutator.ts";
import * as ProviderRegistry from "./ProviderRegistry.ts";
import { ProviderDriverError } from "@t3tools/provider-core/server/errors";
import { mergeProviderInstanceEnvironment } from "@t3tools/provider-core/server/instanceEnvironment";
import { makeManualOnlyProviderMaintenanceCapabilities } from "@t3tools/provider-core/server/maintenanceResolver";
import * as ProviderHostPathWatcher from "./ProviderHostPathWatcher.ts";
import * as DesktopTelemetryReceiver from "../resourceTelemetry/DesktopTelemetryReceiver.ts";
import { providerHostEnvironment } from "../policy/managedProviders.ts";

const decodeServerProvider = Schema.decodeSync(ServerProvider);
const encodeServerProvider = Schema.encodeSync(ServerProvider);
const decodeServerSettings = Schema.decodeSync(ServerSettings);
const encodeServerSettings = Schema.encodeSync(ServerSettings);
const encodedDefaultServerSettings = encodeServerSettings(DEFAULT_SERVER_SETTINGS);

const disabledDefaultSlots = (
  ...drivers: ReadonlyArray<string>
): ContractServerSettings["providerInstances"] =>
  Object.fromEntries(
    drivers.map((driver) => [
      ProviderInstanceId.make(driver),
      { driver: ProviderDriverKind.make(driver), enabled: false },
    ]),
  );

const encoder = new TextEncoder();
const TEST_EPOCH = DateTime.makeUnsafe("1970-01-01T00:00:00.000Z");
const withBundledCompatibility = (snapshot: ServerProvider) =>
  applyProviderCompatibility(
    snapshot,
    undefined,
    ModelManifest.BUNDLED_MODEL_MANIFEST.compatibility,
  );

const layerUnusedMutator = Layer.effect(
  ProviderInstanceRegistryMutator.ProviderInstanceRegistryMutator,
  ProviderInstanceRegistry.makeProviderInstanceRegistry<never>({
    drivers: [],
    configMap: {},
  }).pipe(Effect.map(({ mutator }) => mutator)),
);

const layerTestHttpClient = Layer.succeed(
  HttpClient.HttpClient,
  HttpClient.make((request) =>
    Effect.succeed(HttpClientResponse.fromWeb(request, Response.json({ version: "0.0.0" }))),
  ),
).pipe(Layer.provideMerge(ModelManifest.layerTest));

const layerBackgroundPolicyAlwaysRun = Layer.succeed(
  BackgroundPolicy.BackgroundPolicy,
  BackgroundPolicy.BackgroundPolicy.of({
    reportClientActivity: () => Effect.void,
    removeRpcClient: () => Effect.void,
    snapshot: Effect.succeed({
      hostPower: {
        source: "unknown",
        idle: "unknown",
        idleSeconds: null,
        locked: "unknown",
        suspended: false,
        onBattery: "unknown",
        lowPowerMode: "unknown",
        thermalState: "unknown",
        stale: true,
        updatedAt: TEST_EPOCH,
      },
      leases: [],
      activeForegroundLeaseCount: 0,
      activeScopeKeys: [],
      shouldRunOpportunisticWork: true,
      updatedAt: TEST_EPOCH,
    }),
    shouldRunScopeWork: () => Effect.succeed(true),
    shouldRunOpportunisticWork: Effect.succeed(true),
    shouldRunHostWork: Effect.succeed(true),
  }),
);

const makeWorkspaceRescanHarness = Effect.gen(function* () {
  const instanceId = ProviderInstanceId.make("opencode_rescan");
  const driver = ProviderDriverKind.make("opencode");
  const provider = {
    instanceId,
    driver,
    status: "ready",
    enabled: true,
    installed: true,
    auth: { status: "authenticated" },
    checkedAt: "1970-01-01T00:00:00.000Z",
    version: "1.0.0",
    models: [],
    slashCommands: [],
    skills: [],
  } as const satisfies ServerProvider;
  const scans = yield* Queue.unbounded<{
    readonly cwd: string;
    readonly result: Deferred.Deferred<ProviderWorkspaceSnapshot>;
  }>();
  const makeInstance = Effect.gen(function* () {
    const rescans = yield* Queue.unbounded<string>();
    const reports = yield* Queue.unbounded<string>();
    const instance: ProviderInstance = {
      instanceId,
      driverKind: driver,
      continuationIdentity: { driverKind: driver, continuationKey: "opencode:rescan-test" },
      displayName: undefined,
      enabled: true,
      snapshot: {
        resolveMaintenance: () =>
          Effect.succeed(
            makeManualOnlyProviderMaintenanceCapabilities({
              provider: driver,
              packageName: null,
            }),
          ),
        getSnapshot: Effect.succeed(provider),
        refresh: Effect.succeed(provider),
        streamChanges: Stream.empty,
        applyUsageLimits: () => Effect.void,
      },
      // A pull-based stream pulls the next report only after the registry queued the last.
      workspaceRescans: Stream.fromQueue(rescans).pipe(
        Stream.tap((cwd) => Queue.offer(reports, cwd)),
      ),
      snapshotForCwd: (cwd) =>
        Effect.gen(function* () {
          const result = yield* Deferred.make<ProviderWorkspaceSnapshot>();
          yield* Queue.offer(scans, { cwd, result });
          return yield* Deferred.await(result);
        }),
      orchestrationAdapter: {} as ProviderInstance["orchestrationAdapter"],
      textGeneration: {} as ProviderInstance["textGeneration"],
    };
    return { instance, rescans, reports };
  });
  const first = yield* makeInstance;
  const instances = yield* Ref.make([first.instance]);
  const changes = yield* PubSub.unbounded<void>();
  const scope = yield* Scope.make();
  yield* Effect.addFinalizer(() => Scope.close(scope, Exit.void));
  const services = yield* Layer.build(
    ProviderRegistry.layer.pipe(
      Layer.provide(layerUnusedMutator),
      Layer.provideMerge(
        Layer.succeed(ProviderInstanceRegistry.ProviderInstanceRegistry, {
          getInstance: (id) =>
            Ref.get(instances).pipe(Effect.map((all) => all.find((i) => i.instanceId === id))),
          listInstances: Ref.get(instances),
          listUnavailable: Effect.succeed([]),
          streamChanges: Stream.fromPubSub(changes),
          subscribeChanges: PubSub.subscribe(changes),
        }),
      ),
      Layer.provideMerge(ServerConfig.layerTest(process.cwd(), { prefix: "t3-workspace-rescan-" })),
      Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
    ),
  ).pipe(Scope.provide(scope));
  const registry = yield* ProviderRegistry.ProviderRegistry.pipe(Effect.provide(services));
  const snapshot = (name: string): ProviderWorkspaceSnapshot => ({
    ...provider,
    skills: [{ name, path: `/workspace/${name}/SKILL.md`, enabled: true }],
  });
  const nextScan = Effect.fnUntraced(function* (cwd: string) {
    const scan = yield* Queue.take(scans);
    assert.equal(scan.cwd, cwd);
    return (name: string, workspaceModels?: ProviderWorkspaceSnapshot["workspaceModels"]) =>
      Deferred.succeed(scan.result, {
        ...snapshot(name),
        ...(workspaceModels ? { workspaceModels } : {}),
      });
  });
  const refresh = (cwd: string, fresh = false) =>
    registry.refreshWorkspaceSnapshot({ instanceId, cwd, fresh });
  const seed = Effect.fnUntraced(function* (cwd: string) {
    const pending = yield* refresh(cwd).pipe(Effect.forkChild);
    const complete = yield* nextScan(cwd);
    yield* complete("initial");
    yield* Fiber.join(pending);
  });
  // A later requested cwd reaching the serial consumer proves the previous rescan settled,
  // including when that rescan correctly publishes no change. Seed "/barrier" first; it rescans
  // to the skills it was seeded with, so it never stamps workspaceRescannedAt.
  const drainRescans = Effect.gen(function* () {
    yield* Queue.offer(first.rescans, "/barrier");
    const complete = yield* nextScan("/barrier");
    yield* complete("initial");
  });
  const skillsOf = (cwd: string) =>
    Effect.map(registry.getProviders, (providers) =>
      providers[0]?.workspaceSnapshots?.find((s) => s.cwd === cwd)?.skills?.map((s) => s.name),
    );
  const rescannedAtOf = Effect.map(
    registry.getProviders,
    (providers) => providers[0]?.workspaceRescannedAt,
  );
  return {
    first,
    makeInstance,
    instances,
    changes,
    registry,
    scans,
    nextScan,
    refresh,
    seed,
    drainRescans,
    skillsOf,
    rescannedAtOf,
  };
});

function selectDescriptor(
  id: string,
  label: string,
  options: ReadonlyArray<{ id: string; label: string; isDefault?: boolean }>,
) {
  return {
    id,
    label,
    type: "select" as const,
    options: [...options],
    ...(options.find((option) => option.isDefault)?.id
      ? { currentValue: options.find((option) => option.isDefault)?.id }
      : {}),
  };
}

function booleanDescriptor(id: string, label: string) {
  return {
    id,
    label,
    type: "boolean" as const,
  };
}

const opencodeModelCapabilities = createModelCapabilities({
  optionDescriptors: [
    selectDescriptor("reasoningEffort", "Reasoning", [
      { id: "high", label: "High", isDefault: true },
      { id: "low", label: "Low" },
    ]),
    booleanDescriptor("fastMode", "Fast Mode"),
  ],
}) satisfies NonNullable<ServerProvider["models"][number]["capabilities"]>;

function makeMutableServerSettingsService(
  initial: ContractServerSettings = DEFAULT_SERVER_SETTINGS,
) {
  return Effect.gen(function* () {
    const settingsRef = yield* Ref.make(initial);
    const changes = yield* PubSub.unbounded<ContractServerSettings>();

    return {
      start: Effect.void,
      ready: Effect.void,
      getSettings: Ref.get(settingsRef),
      updateSettings: (patch) =>
        Effect.gen(function* () {
          const current = yield* Ref.get(settingsRef);
          const next = applyServerSettingsPatch(current, patch);
          encodeServerSettings(next);
          yield* Ref.set(settingsRef, next);
          yield* PubSub.publish(changes, next);
          return next;
        }),
      updateProviderInstance: (mutation, patch = {}) =>
        Effect.gen(function* () {
          const current = yield* Ref.get(settingsRef);
          const next = ServerSettingsModule.applyProviderInstanceMutation(
            applyServerSettingsPatch(current, patch),
            mutation,
          );
          encodeServerSettings(next);
          yield* Ref.set(settingsRef, next);
          yield* PubSub.publish(changes, next);
          return next;
        }),
      updateProjectMcpServer: () => Effect.die("Unexpected MCP server update"),
      updateProjectSettingsOverrides: () => Effect.die("Unexpected project settings update"),
      withSettingsSnapshot: (use) => Ref.get(settingsRef).pipe(Effect.flatMap(use)),
      get streamChanges() {
        return Stream.fromPubSub(changes);
      },
      get subscribeChanges() {
        return PubSub.subscribe(changes).pipe(
          Effect.map((subscription) => Stream.fromSubscription(subscription)),
        );
      },
    } satisfies ServerSettingsModule.ServerSettingsService["Service"];
  });
}

const awaitPersistedProvider = (
  registry: ProviderRegistry.ProviderRegistry["Service"],
  checkedAt: string,
) =>
  registry.streamChanges.pipe(
    Stream.filter((providers) => providers.some((provider) => provider.checkedAt === checkedAt)),
    Stream.take(1),
    Stream.runDrain,
    Effect.forkScoped,
  );

const opencodeUpdateSnapshot = (advisory: "current" | "behind_latest") =>
  ({
    instanceId: ProviderInstanceId.make("opencode"),
    driver: ProviderDriverKind.make("opencode"),
    status: "ready",
    enabled: true,
    installed: true,
    auth: { status: "authenticated" },
    checkedAt: "2026-06-10T00:00:00.000Z",
    version: "1.0.0",
    models: [],
    slashCommands: [],
    skills: [],
    versionAdvisory: {
      status: advisory,
      currentVersion: "1.0.0",
      latestVersion: advisory === "current" ? "1.0.0" : "2.0.0",
      updateCommand: null,
      canUpdate: true,
      checkedAt: "2026-06-10T00:00:00.000Z",
      message: null,
    },
  }) as const satisfies ServerProvider;

const makeUpdateState = (status: "unchanged" | "running") =>
  ({
    status,
    startedAt: "2026-06-10T00:00:00.000Z",
    finishedAt: status === "running" ? null : "2026-06-10T00:01:00.000Z",
    message: `update ${status}`,
    output: null,
  }) satisfies ServerProviderUpdateState;

// One OpenCode instance whose probe returns whatever `snapshot` currently holds.
const buildRegistryOverSnapshot = Effect.fn("buildRegistryOverSnapshot")(function* (
  snapshot: Ref.Ref<ServerProvider>,
) {
  const driver = ProviderDriverKind.make("opencode");
  const instance = {
    instanceId: ProviderInstanceId.make("opencode"),
    driverKind: driver,
    continuationIdentity: { driverKind: driver, continuationKey: "opencode:instance:opencode" },
    displayName: undefined,
    enabled: true,
    snapshot: {
      resolveMaintenance: () =>
        Effect.succeed(
          makeManualOnlyProviderMaintenanceCapabilities({ provider: driver, packageName: null }),
        ),
      getSnapshot: Ref.get(snapshot),
      refresh: Ref.get(snapshot),
      streamChanges: Stream.empty,
      applyUsageLimits: () => Effect.void,
    },
    orchestrationAdapter: {} as ProviderInstance["orchestrationAdapter"],
    textGeneration: {} as ProviderInstance["textGeneration"],
  } satisfies ProviderInstance;
  const layerInstanceRegistry = Layer.succeed(ProviderInstanceRegistry.ProviderInstanceRegistry, {
    getInstance: (instanceId) =>
      Effect.succeed(instanceId === instance.instanceId ? instance : undefined),
    listInstances: Effect.succeed([instance]),
    listUnavailable: Effect.succeed([]),
    streamChanges: Stream.empty,
    subscribeChanges: Effect.flatMap(PubSub.unbounded<void>(), PubSub.subscribe),
  });
  const scope = yield* Scope.make();
  yield* Effect.addFinalizer(() => Scope.close(scope, Exit.void));
  return yield* Layer.build(
    ProviderRegistry.layer.pipe(
      Layer.provide(layerUnusedMutator),
      Layer.provideMerge(layerInstanceRegistry),
      Layer.provideMerge(
        ServerConfig.layerTest(process.cwd(), { prefix: "t3-provider-registry-update-state-" }),
      ),
      Layer.provideMerge(layerBackgroundPolicyAlwaysRun),
      Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
    ),
  ).pipe(Scope.provide(scope));
});

const layerDefaultAndSecrets = ServerSecretStore.layer.pipe(
  Layer.provide(
    Layer.mergeAll(
      ServerConfig.layerTest(process.cwd(), { prefix: "t3-provider-registry-defaults-" }).pipe(
        Layer.provide(NodeServices.layer),
      ),
      layerTestHttpClient,
      NodeServices.layer,
      NodeCrypto.layer,
    ),
  ),
);

const layerTestNodeServices = Layer.mergeAll(
  ProviderLatestVersions.layer,
  NodeServices.layer,
  NodeCrypto.layer,
  layerDefaultAndSecrets,
  Layer.succeed(ServerEnvironment.ServerEnvironmentIdentity, {
    getEnvironmentId: Effect.succeed(EnvironmentId.make("00000000-0000-4000-8000-000000000001")),
  }),
  // A login shell that prints nothing, so refreshes never take PATH from the developer's profile.
  Layer.effect(
    HostProcess.Environment,
    Effect.sync(() => ({ ...process.env, SHELL: "/usr/bin/true" })),
  ),
  // An empty home, so the developer's own OpenCode settings never reach provider probes.
  Layer.effect(
    HostProcess.HomeDirectory,
    Effect.gen(function* () {
      return yield* (yield* FileSystem.FileSystem).makeTempDirectoryScoped();
    }),
  ).pipe(Layer.provide(NodeServices.layer)),
);

it.layer(
  Layer.mergeAll(layerTestNodeServices, ServerSettingsModule.layerTest(), layerTestHttpClient),
)("ProviderRegistry", (it) => {
  describe("ProviderRegistry.layer", () => {
    it("marks folder catalogs pending when a machine refresh changes the machine models", () => {
      const machineModel = {
        slug: "opencode/big-pickle",
        name: "Big Pickle",
        isCustom: false,
        capabilities: null,
      } satisfies ServerProvider["models"][number];
      const projectModel = { ...machineModel, slug: "uni/medium-gpt", name: "Medium GPT" };
      const addedModel = { ...machineModel, slug: "opencode/new", name: "New" };
      const provider = {
        instanceId: ProviderInstanceId.make("opencode"),
        driver: ProviderDriverKind.make("opencode"),
        status: "ready",
        enabled: true,
        installed: true,
        auth: { status: "authenticated" },
        checkedAt: "2026-03-25T00:00:00.000Z",
        version: "2.0.0",
        models: [machineModel],
        slashCommands: [],
        skills: [],
      } satisfies ServerProvider;
      const withCatalog = ProviderRegistry.upsertProviderWorkspaceSnapshot(
        ProviderRegistry.upsertProviderWorkspaceSnapshot(provider, "/project", {
          ...provider,
          workspaceModels: [machineModel, projectModel],
        }),
        "/plain",
        provider,
      );

      const unchanged = ProviderRegistry.mergeProviderSnapshot(withCatalog, provider);
      assert.deepStrictEqual(
        unchanged.workspaceSnapshots?.map((snapshot) => snapshot.cwd),
        ["/project", "/plain"],
      );
      // A machine health refresh must not read as a rescan, nor erase the last one.
      const rescanned = { ...withCatalog, workspaceRescannedAt: "2026-03-25T00:01:00.000Z" };
      assert.equal(
        ProviderRegistry.mergeProviderSnapshot(rescanned, provider).workspaceRescannedAt,
        "2026-03-25T00:01:00.000Z",
      );
      assert.equal(
        ProviderRegistry.mergeProviderSnapshot(rescanned, {
          ...provider,
          workspaceRescannedAt: "2026-03-25T00:02:00.000Z",
        }).workspaceRescannedAt,
        "2026-03-25T00:02:00.000Z",
      );
      assert.equal(unchanged.workspaceRescannedAt, undefined);
      const changed = ProviderRegistry.mergeProviderSnapshot(withCatalog, {
        ...provider,
        models: [machineModel, addedModel],
      });
      assert.deepStrictEqual(
        changed.workspaceSnapshots?.map(({ cwd, models, modelsPending }) => ({
          cwd,
          models,
          modelsPending,
        })),
        [
          { cwd: "/project", models: [machineModel, projectModel], modelsPending: true },
          // Its folder may define a model the machine catalog just dropped.
          { cwd: "/plain", models: undefined, modelsPending: true },
        ],
      );
    });

    it("stores workspace skills, commands and options without changing machine metadata", () => {
      const provider = {
        instanceId: ProviderInstanceId.make("opencode"),
        driver: ProviderDriverKind.make("opencode"),
        status: "ready",
        enabled: true,
        installed: true,
        auth: { status: "authenticated" },
        checkedAt: "2026-03-25T00:00:00.000Z",
        version: "1.0.0",
        models: [],
        slashCommands: [{ name: "global" }],
        skills: [{ name: "global", path: "/global/SKILL.md", enabled: true }],
      } satisfies ServerProvider;
      const projectModels = [
        { slug: "project-model", name: "Project Model", isCustom: false, capabilities: null },
      ] satisfies ServerProvider["models"];
      const scopedSnapshot = {
        ...provider,
        checkedAt: "2026-03-25T00:01:00.000Z",
        slashCommands: [{ name: "project" }],
        skills: [{ name: "project", path: "/project/SKILL.md", enabled: true }],
        workspaceModels: projectModels,
        optionDescriptors: [
          {
            id: "agent",
            label: "Agent",
            type: "select",
            options: [{ id: "readonly", label: "Readonly" }],
          },
        ],
      } satisfies ProviderWorkspaceSnapshot;

      const result = ProviderRegistry.upsertProviderWorkspaceSnapshot(
        provider,
        "/project",
        scopedSnapshot,
      );

      assert.deepStrictEqual(result.slashCommands, provider.slashCommands);
      assert.deepStrictEqual(result.skills, provider.skills);
      assert.strictEqual(result.models, provider.models);
      const decoded = decodeServerProvider(encodeServerProvider(result));
      assert.deepStrictEqual(decoded.workspaceSnapshots, [
        {
          cwd: "/project",
          checkedAt: scopedSnapshot.checkedAt,
          slashCommands: scopedSnapshot.slashCommands,
          skills: scopedSnapshot.skills,
          optionDescriptors: scopedSnapshot.optionDescriptors,
          models: projectModels,
        },
      ]);

      const pendingSnapshot = {
        ...scopedSnapshot,
        slashCommands: [COMPACT_SLASH_COMMAND],
        slashCommandsPending: true,
        workspaceModelsPending: true,
      } satisfies ProviderWorkspaceSnapshot;
      const partial = ProviderRegistry.upsertProviderWorkspaceSnapshot(
        result,
        "/project",
        pendingSnapshot,
      );
      assert.deepStrictEqual(partial.workspaceSnapshots?.[0]?.slashCommands, [{ name: "project" }]);
      assert.strictEqual(partial.workspaceSnapshots?.[0]?.slashCommandsPending, true);
      assert.deepStrictEqual(partial.workspaceSnapshots?.[0]?.models, projectModels);
      assert.strictEqual(partial.workspaceSnapshots?.[0]?.modelsPending, true);
      const otherProject = ProviderRegistry.upsertProviderWorkspaceSnapshot(
        partial,
        "/other-project",
        pendingSnapshot,
      );
      assert.deepStrictEqual(otherProject.workspaceSnapshots?.[1]?.slashCommands, [
        COMPACT_SLASH_COMMAND,
      ]);
      const recovered = ProviderRegistry.upsertProviderWorkspaceSnapshot(partial, "/project", {
        ...scopedSnapshot,
        slashCommands: [COMPACT_SLASH_COMMAND, { name: "replacement" }],
      });
      assert.deepStrictEqual(recovered.workspaceSnapshots?.[0]?.slashCommands, [
        COMPACT_SLASH_COMMAND,
        { name: "replacement" },
      ]);
      assert.strictEqual(recovered.workspaceSnapshots?.[0]?.slashCommandsPending, undefined);
      assert.deepStrictEqual(recovered.workspaceSnapshots?.[0]?.models, projectModels);
      assert.strictEqual(recovered.workspaceSnapshots?.[0]?.modelsPending, undefined);
      const withoutModels = ProviderRegistry.upsertProviderWorkspaceSnapshot(
        recovered,
        "/project",
        { ...scopedSnapshot, workspaceModels: undefined },
      );
      assert.strictEqual(withoutModels.workspaceSnapshots?.[0]?.models, undefined);

      const { optionDescriptors, ...failedSnapshot } = scopedSnapshot;
      const firstFailure = ProviderRegistry.upsertProviderWorkspaceSnapshot(
        provider,
        "/project",
        failedSnapshot,
      );
      assert.strictEqual(
        Object.hasOwn(firstFailure.workspaceSnapshots![0]!, "optionDescriptors"),
        false,
      );
      const failedOtherProject = ProviderRegistry.upsertProviderWorkspaceSnapshot(
        recovered,
        "/other-project",
        failedSnapshot,
      );
      assert.strictEqual(
        Object.hasOwn(failedOtherProject.workspaceSnapshots![1]!, "optionDescriptors"),
        false,
      );

      for (const clearedDescriptors of [[], [{ ...optionDescriptors[0]!, options: [] }]]) {
        const cleared = ProviderRegistry.upsertProviderWorkspaceSnapshot(recovered, "/project", {
          ...scopedSnapshot,
          optionDescriptors: clearedDescriptors,
        });
        assert.deepStrictEqual(
          cleared.workspaceSnapshots?.[0]?.optionDescriptors,
          clearedDescriptors,
        );
      }

      const failedRefresh = ProviderRegistry.upsertProviderWorkspaceSnapshot(
        failedOtherProject,
        "/project",
        failedSnapshot,
      );
      assert.deepStrictEqual(
        failedRefresh.workspaceSnapshots?.[1]?.optionDescriptors,
        optionDescriptors,
      );
    });

    it("preserves previously discovered provider models when a refresh returns none", () => {
      const previousProvider = {
        instanceId: ProviderInstanceId.make("cursor"),
        driver: ProviderDriverKind.make("cursor"),
        status: "ready",
        enabled: true,
        installed: true,
        auth: { status: "authenticated" },
        checkedAt: "2026-04-14T00:00:00.000Z",
        version: "2026.04.09-f2b0fcd",
        models: [
          {
            slug: "claude-opus-4-6",
            name: "Opus 4.6",
            isCustom: false,
            capabilities: createModelCapabilities({
              optionDescriptors: [
                selectDescriptor("reasoning", "Reasoning", [
                  { id: "high", label: "High", isDefault: true },
                ]),
                booleanDescriptor("fastMode", "Fast Mode"),
                booleanDescriptor("thinking", "Thinking"),
              ],
            }),
          },
        ],
        slashCommands: [{ name: "review", description: "Review changes" }],
        skills: [
          {
            name: "typescript",
            description: "TypeScript help",
            path: "/skills/typescript/SKILL.md",
            enabled: true,
          },
        ],
      } as const satisfies ServerProvider;
      const refreshedProvider = {
        ...previousProvider,
        status: "warning",
        checkedAt: "2026-04-14T00:01:00.000Z",
        models: [],
        slashCommands: [],
        skills: [],
      } satisfies ServerProvider;

      assert.deepStrictEqual(
        ProviderRegistry.mergeProviderSnapshot(previousProvider, refreshedProvider).models,
        [...previousProvider.models],
      );
      assert.deepStrictEqual(
        ProviderRegistry.mergeProviderSnapshot(previousProvider, refreshedProvider).slashCommands,
        [],
      );
      assert.deepStrictEqual(
        ProviderRegistry.mergeProviderSnapshot(previousProvider, refreshedProvider).skills,
        [],
      );
    });

    it("keeps a cached select default when a model reports the same choices without one", () => {
      const thoughtLevel = (currentValue?: string) => ({
        id: "thought_level",
        label: "Thinking Level",
        type: "select" as const,
        options: [
          { id: "low", label: "low" },
          { id: "high", label: "high" },
        ],
        ...(currentValue ? { currentValue } : {}),
      });
      const provider = (currentValue?: string) =>
        ({
          instanceId: ProviderInstanceId.make("opencode"),
          driver: ProviderDriverKind.make("opencode"),
          status: "ready",
          enabled: true,
          installed: true,
          auth: { status: "authenticated" },
          checkedAt: "2026-12-08T00:00:00.000Z",
          version: "1.0.0",
          models: [
            {
              slug: "gemini-b",
              name: "Gemini B",
              isCustom: false,
              capabilities: createModelCapabilities({
                optionDescriptors: [thoughtLevel(currentValue)],
              }),
            },
          ],
          slashCommands: [],
          skills: [],
        }) satisfies ServerProvider;

      const merged = ProviderRegistry.mergeProviderSnapshot(provider("high"), provider());

      assert.deepStrictEqual(merged.models[0]?.capabilities?.optionDescriptors, [
        thoughtLevel("high"),
      ]);
    });

    it("drops cursor models a completed listing no longer returns", () => {
      const previousProvider = {
        instanceId: ProviderInstanceId.make("cursor"),
        driver: ProviderDriverKind.make("cursor"),
        status: "ready",
        enabled: true,
        installed: true,
        auth: { status: "authenticated" },
        checkedAt: "2026-10-30T00:00:00.000Z",
        version: "1.0.0",
        models: [
          { slug: "current-model", name: "Current", isCustom: false, capabilities: null },
          { slug: "retired-model", name: "Retired", isCustom: false, capabilities: null },
        ],
        slashCommands: [],
        skills: [],
      } as const satisfies ServerProvider;
      const refreshedProvider = {
        ...previousProvider,
        checkedAt: "2026-10-30T00:01:00.000Z",
        models: [previousProvider.models[0]],
      } satisfies ServerProvider;
      const failedProvider = {
        ...refreshedProvider,
        status: "error",
      } satisfies ServerProvider;

      assert.deepStrictEqual(
        ProviderRegistry.mergeProviderSnapshot(previousProvider, refreshedProvider).models,
        [previousProvider.models[0]],
      );
      assert.deepStrictEqual(
        ProviderRegistry.mergeProviderSnapshot(previousProvider, failedProvider).models,
        [...previousProvider.models],
      );
    });

    it("marks a ready catalog retained for one failed check", () => {
      const readyProvider = {
        instanceId: ProviderInstanceId.make("opencode"),
        driver: ProviderDriverKind.make("opencode"),
        status: "ready",
        enabled: true,
        installed: true,
        auth: { status: "authenticated" },
        checkedAt: "2026-10-30T00:00:00.000Z",
        version: "1.0.0",
        models: [{ slug: "gpt-5.5", name: "GPT-5.5", isCustom: false, capabilities: null }],
        slashCommands: [],
        skills: [],
      } as const satisfies ServerProvider;
      const failedProvider = {
        ...readyProvider,
        status: "error",
        auth: { status: "unknown" },
        checkedAt: "2026-10-30T00:01:00.000Z",
        models: [],
      } as const satisfies ServerProvider;
      const merge = ProviderRegistry.mergeProviderSnapshot;

      const failedOnce = merge(readyProvider, failedProvider);
      assert.deepStrictEqual(failedOnce.models, [...readyProvider.models]);
      assert.strictEqual(failedOnce.modelsRetained, true);
      assert.strictEqual(merge(failedOnce, failedProvider).modelsRetained, true);
      assert.strictEqual(
        merge(failedOnce, { ...failedProvider, checkedAt: "2026-10-30T00:02:00.000Z" })
          .modelsRetained,
        undefined,
      );
      assert.strictEqual(merge(failedOnce, readyProvider).modelsRetained, undefined);
      const customOnly = {
        ...readyProvider,
        models: [{ slug: "bailian", name: "bailian", isCustom: true, capabilities: null }],
      } satisfies ServerProvider;
      assert.strictEqual(
        merge(customOnly, { ...failedProvider, models: customOnly.models }).modelsRetained,
        true,
      );
      assert.strictEqual(
        merge(readyProvider, { ...failedProvider, installed: false }).modelsRetained,
        undefined,
      );
      assert.strictEqual(
        merge(readyProvider, { ...failedProvider, auth: { status: "unauthenticated" } })
          .modelsRetained,
        undefined,
      );
    });

    it("retains stale OpenCode models when a refresh fails or lists none", () => {
      const previousProvider = {
        instanceId: ProviderInstanceId.make("opencode"),
        driver: ProviderDriverKind.make("opencode"),
        status: "ready",
        enabled: true,
        installed: true,
        auth: { status: "authenticated" },
        checkedAt: "2026-07-17T00:00:00.000Z",
        version: "1.0.0",
        models: [
          {
            slug: "github/gpt-5",
            name: "GPT-5",
            subProvider: "GitHub",
            isCustom: false,
            capabilities: null,
          },
        ],
        slashCommands: [{ name: "review", description: "Review changes" }],
        skills: [
          {
            name: "typescript",
            description: "TypeScript help",
            path: "/skills/typescript/SKILL.md",
            enabled: true,
          },
        ],
      } as const satisfies ServerProvider;
      const refreshedProvider = {
        ...previousProvider,
        status: "error",
        auth: { status: "unknown" },
        checkedAt: "2026-07-17T00:01:00.000Z",
        models: [],
        message: "Failed to refresh OpenCode models.",
      } satisfies ServerProvider;

      assert.deepStrictEqual(
        ProviderRegistry.mergeProviderSnapshot(previousProvider, refreshedProvider).models,
        [...previousProvider.models],
      );
      assert.deepStrictEqual(
        ProviderRegistry.mergeProviderSnapshot(previousProvider, refreshedProvider).slashCommands,
        previousProvider.slashCommands,
      );
      assert.deepStrictEqual(
        ProviderRegistry.mergeProviderSnapshot(previousProvider, refreshedProvider).skills,
        previousProvider.skills,
      );

      const emptyCatalogProvider = {
        ...refreshedProvider,
        status: "warning",
        message: "OpenCode 2 is running, but it did not list any models yet.",
        slashCommands: [],
        skills: [],
      } satisfies ServerProvider;
      const mergedEmptyCatalog = ProviderRegistry.mergeProviderSnapshot(
        previousProvider,
        emptyCatalogProvider,
      );
      assert.deepStrictEqual(mergedEmptyCatalog.models, [...previousProvider.models]);
      assert.deepStrictEqual(mergedEmptyCatalog.slashCommands, previousProvider.slashCommands);
      assert.deepStrictEqual(mergedEmptyCatalog.skills, previousProvider.skills);
    });

    it.effect("invalidates model caches only for an explicit model refresh", () =>
      Effect.gen(function* () {
        const updateEvents = yield* Ref.make<ReadonlyArray<string>>([]);
        const hookFails = yield* Ref.make(false);
        const installerRefreshes = yield* Ref.make(0);
        const settings = yield* ServerSettingsModule.ServerSettingsService;
        const makeInstance = (name: string) =>
          Effect.gen(function* () {
            const driver = ProviderDriverKind.make("opencode");
            const instanceId = ProviderInstanceId.make(name);
            const provider = {
              instanceId,
              driver,
              status: "ready",
              enabled: true,
              installed: true,
              auth: { status: "authenticated" },
              checkedAt: "2026-06-10T00:00:00.000Z",
              version: "1.0.0",
              models: [],
              slashCommands: [],
              skills: [],
            } as const satisfies ServerProvider;
            const snapshotRef = yield* Ref.make<ServerProvider>(provider);
            const invalidations = yield* Ref.make(0);
            const probes = yield* Ref.make(0);
            const maintenanceReads = yield* Ref.make<ReadonlyArray<boolean | "afterUpdate">>([]);
            const usageReads = yield* Ref.make<ReadonlyArray<boolean>>([]);
            const instance = {
              instanceId,
              driverKind: driver,
              continuationIdentity: {
                driverKind: driver,
                continuationKey: `opencode:instance:${name}`,
              },
              displayName: undefined,
              enabled: true,
              snapshot: {
                resolveMaintenance: (options) =>
                  Ref.update(maintenanceReads, (reads) => [...reads, options?.fresh === true]).pipe(
                    Effect.as({
                      ...makeManualOnlyProviderMaintenanceCapabilities({
                        provider: driver,
                        packageName: `${name}-package`,
                      }),
                      // Both instances sit on one installation.
                      refreshLatestVersionSource: {
                        key: "shared-installer",
                        run: Ref.update(installerRefreshes, (count) => count + 1),
                      },
                    }),
                  ),
                getSnapshot: Ref.get(snapshotRef),
                refresh: Ref.update(probes, (count) => count + 1).pipe(
                  Effect.andThen(Ref.get(snapshotRef)),
                ),
                refreshUsage: (options) =>
                  Ref.update(usageReads, (reads) => [...reads, options?.fresh === true]).pipe(
                    Effect.andThen(
                      Ref.update(snapshotRef, (current) => ({
                        ...current,
                        usageLimits: { checkedAt: "2026-06-10T00:05:00.000Z", windows: [] },
                      })),
                    ),
                  ),
                streamChanges: Stream.empty,
                applyUsageLimits: () => Effect.void,
              },
              invalidateCaches: Ref.update(invalidations, (count) => count + 1).pipe(
                Effect.andThen(
                  Ref.update(updateEvents, (events) => [...events, `invalidate:${name}`]),
                ),
              ),
              afterUpdate: Ref.update(maintenanceReads, (reads) => [
                ...reads,
                "afterUpdate" as const,
              ]).pipe(
                Effect.andThen(
                  Ref.update(updateEvents, (events) => [...events, `afterUpdate:${name}`]),
                ),
                Effect.andThen(Ref.get(hookFails)),
                Effect.flatMap((fails) =>
                  fails
                    ? Effect.fail(new ProviderDriverError({ driver, instanceId, detail: "hook" }))
                    : Effect.void,
                ),
              ),
              orchestrationAdapter: {} as ProviderInstance["orchestrationAdapter"],
              textGeneration: {} as ProviderInstance["textGeneration"],
            } satisfies ProviderInstance;
            const takeMaintenanceReads = Ref.getAndSet(maintenanceReads, []);
            const takeUsageReads = Ref.getAndSet(usageReads, []);
            return { instance, invalidations, probes, takeMaintenanceReads, takeUsageReads };
          });
        const first = yield* makeInstance("opencode_first");
        const second = yield* makeInstance("opencode_second");
        const instances = [first.instance, second.instance];
        const layerInstanceRegistry = Layer.succeed(
          ProviderInstanceRegistry.ProviderInstanceRegistry,
          {
            getInstance: (instanceId) =>
              Effect.succeed(instances.find((instance) => instance.instanceId === instanceId)),
            listInstances: Effect.succeed(instances),
            listUnavailable: Effect.succeed([]),
            streamChanges: Stream.empty,
            subscribeChanges: Effect.flatMap(PubSub.unbounded<void>(), PubSub.subscribe),
          },
        );
        const layerModelManifest = Layer.succeed(ModelManifest.ModelManifest, {
          current: Effect.succeed(ModelManifest.BUNDLED_MODEL_MANIFEST),
        });
        const layerLatestVersions = Layer.effect(
          ProviderLatestVersions.ProviderLatestVersions,
          ProviderLatestVersions.make([
            ["opencode_first-package", "1.0.0"],
            ["opencode_second-package", "1.0.0"],
          ]),
        );
        const readCachedVersion = (key: string, latest = "2.0.0") =>
          ProviderLatestVersions.ProviderLatestVersions.use((latestVersions) =>
            latestVersions.cached(key, Effect.succeed(latest)),
          );

        yield* Effect.gen(function* () {
          const registry = yield* ProviderRegistry.ProviderRegistry;

          yield* registry.refreshInstance(first.instance.instanceId);
          yield* registry.refresh();
          assert.strictEqual(yield* Ref.get(first.invalidations), 0);
          assert.strictEqual(yield* readCachedVersion("opencode_first-package"), "1.0.0");
          yield* first.takeMaintenanceReads;

          // With update checks off, an explicit refresh still drops caches but fetches nothing.
          yield* settings.updateSettings({ enableProviderUpdateChecks: false });
          yield* registry.invalidateModelCaches({ instanceId: first.instance.instanceId });
          assert.strictEqual(yield* Ref.get(installerRefreshes), 0);
          yield* settings.updateSettings({ enableProviderUpdateChecks: true });
          // The instance refresh that follows resolves installer metadata fresh itself.
          assert.deepStrictEqual(yield* first.takeMaintenanceReads, [false]);
          assert.strictEqual(yield* Ref.get(first.invalidations), 1);
          assert.strictEqual(yield* Ref.get(second.invalidations), 0);
          assert.strictEqual(yield* readCachedVersion("opencode_first-package"), "2.0.0");
          assert.strictEqual(yield* readCachedVersion("opencode_second-package"), "1.0.0");

          yield* registry.invalidateModelCaches({});
          // Only an explicit refresh fetches installer metadata, once per shared installation.
          assert.strictEqual(yield* Ref.get(installerRefreshes), 1);
          assert.strictEqual(yield* Ref.get(first.invalidations), 2);
          assert.strictEqual(yield* Ref.get(second.invalidations), 1);
          assert.strictEqual(yield* readCachedVersion("opencode_second-package"), "2.0.0");
          yield* first.takeMaintenanceReads;

          // Only a cached workspace refresh leaves the fresh resolution to this call.
          const workspace = { instanceId: first.instance.instanceId, cwd: process.cwd() };
          yield* registry.invalidateModelCaches(workspace);
          assert.deepStrictEqual(yield* first.takeMaintenanceReads, [true]);
          yield* registry.invalidateModelCaches({ ...workspace, fresh: true });
          assert.deepStrictEqual(yield* first.takeMaintenanceReads, [false]);

          // A limits refresh updates limits directly and skips full probes and maintenance checks.
          const probesBeforeLimits = yield* Ref.get(first.probes);
          yield* first.takeMaintenanceReads;
          yield* registry.refreshUsageLimits();
          assert.strictEqual(yield* Ref.get(first.probes), probesBeforeLimits);
          assert.deepStrictEqual(yield* first.takeMaintenanceReads, []);
          const refreshedFirst = (yield* registry.getProviders).find(
            (entry) => entry.instanceId === first.instance.instanceId,
          );
          assert.strictEqual(refreshedFirst?.usageLimits?.checkedAt, "2026-06-10T00:05:00.000Z");
          // Only a user's refresh lets providers skip their read interval.
          assert.deepStrictEqual(yield* first.takeUsageReads, [false]);
          yield* registry.refreshUsageLimits(undefined, { fresh: true });
          yield* registry.refreshUsageLimits(second.instance.instanceId, { fresh: true });
          assert.deepStrictEqual(yield* first.takeUsageReads, [true]);
          assert.deepStrictEqual(yield* second.takeUsageReads, [false, true, true]);

          yield* first.takeMaintenanceReads;
          yield* Ref.set(updateEvents, []);
          yield* registry.refreshAfterUpdate(first.instance.driverKind, first.instance.instanceId);
          assert.deepStrictEqual((yield* first.takeMaintenanceReads).slice(0, 2), [
            "afterUpdate",
            true,
          ]);
          assert.notInclude(yield* second.takeMaintenanceReads, "afterUpdate");
          // Instances sharing the replaced service must not cache its old version.
          assert.strictEqual((yield* Ref.get(updateEvents))[0], "afterUpdate:opencode_first");

          // A failed hook leaves the probe to report what is running.
          yield* Ref.set(hookFails, true);
          const probesBeforeFailedHook = yield* Ref.get(first.probes);
          const refreshed = yield* registry.refreshAfterUpdate(
            first.instance.driverKind,
            first.instance.instanceId,
          );
          assert.strictEqual(yield* Ref.get(first.probes), probesBeforeFailedHook + 1);
          assert.include(
            refreshed.map((provider) => provider.instanceId),
            first.instance.instanceId,
          );
        }).pipe(
          Effect.provide(
            ProviderRegistry.layer.pipe(
              Layer.provideMerge(layerInstanceRegistry),
              Layer.provideMerge(layerModelManifest),
              Layer.provideMerge(layerLatestVersions),
              Layer.provide(layerUnusedMutator),
              Layer.provideMerge(
                ServerConfig.layerTest(process.cwd(), {
                  prefix: "t3-provider-registry-model-cache-",
                }),
              ),
              Layer.provideMerge(NodeServices.layer),
            ),
          ),
        );
      }),
    );

    it.effect(
      "a second request for a cwd being scanned gets its result, even if the first leaves",
      () =>
        Effect.gen(function* () {
          const driver = ProviderDriverKind.make("opencode");
          const instanceId = ProviderInstanceId.make("opencode");
          const provider = {
            instanceId,
            driver,
            status: "ready",
            enabled: true,
            installed: true,
            auth: { status: "authenticated" },
            checkedAt: "2026-06-10T00:00:00.000Z",
            version: "1.0.0",
            models: [],
            slashCommands: [],
            skills: [],
          } as const satisfies ServerProvider;
          const scanStarted = yield* Deferred.make<void>();
          const releaseScan = yield* Deferred.make<void>();
          const scans = yield* Ref.make(0);
          const instance: ProviderInstance = {
            instanceId,
            driverKind: driver,
            continuationIdentity: { driverKind: driver, continuationKey: "opencode:instance:opencode" },
            displayName: undefined,
            enabled: true,
            snapshot: {
              resolveMaintenance: () =>
                Effect.succeed(
                  makeManualOnlyProviderMaintenanceCapabilities({
                    provider: driver,
                    packageName: null,
                  }),
                ),
              getSnapshot: Effect.succeed(provider),
              refresh: Effect.succeed(provider),
              streamChanges: Stream.empty,
              applyUsageLimits: () => Effect.void,
            },
            snapshotForCwd: () =>
              Ref.update(scans, (count) => count + 1).pipe(
                Effect.andThen(Deferred.succeed(scanStarted, undefined)),
                Effect.andThen(Deferred.await(releaseScan)),
                Effect.as(provider),
              ),
            orchestrationAdapter: {} as ProviderInstance["orchestrationAdapter"],
            textGeneration: {} as ProviderInstance["textGeneration"],
          };
          const layerInstanceRegistry = Layer.succeed(
            ProviderInstanceRegistry.ProviderInstanceRegistry,
            {
              getInstance: (requestedId) =>
                Effect.succeed(requestedId === instanceId ? instance : undefined),
              listInstances: Effect.succeed([instance]),
              listUnavailable: Effect.succeed([]),
              streamChanges: Stream.empty,
              subscribeChanges: Effect.flatMap(PubSub.unbounded<void>(), PubSub.subscribe),
            },
          );
          const scope = yield* Scope.make();
          yield* Effect.addFinalizer(() => Scope.close(scope, Exit.void));
          const runtimeServices = yield* Layer.build(
            ProviderRegistry.layer.pipe(
              Layer.provide(layerUnusedMutator),
              Layer.provideMerge(layerInstanceRegistry),
              Layer.provideMerge(
                ServerConfig.layerTest(process.cwd(), {
                  prefix: "t3-provider-registry-shared-workspace-scan-",
                }),
              ),
              Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
            ),
          ).pipe(Scope.provide(scope));

          yield* Effect.gen(function* () {
            const registry = yield* ProviderRegistry.ProviderRegistry;
            const refresh = registry.refreshWorkspaceSnapshot({ instanceId, cwd: "/workspace" });
            const first = yield* Effect.forkChild(refresh);
            yield* Deferred.await(scanStarted);
            const second = yield* Effect.forkChild(refresh, { startImmediately: true });
            yield* Fiber.interrupt(first);
            yield* Deferred.succeed(releaseScan, undefined);
            assert.deepStrictEqual(
              (yield* Fiber.join(second))[0]?.workspaceSnapshots?.map((snapshot) => snapshot.cwd),
              ["/workspace"],
            );
            assert.strictEqual(yield* Ref.get(scans), 1);
          }).pipe(Effect.provide(runtimeServices));
        }),
    );

    // A login shell stand-in that prints the capture with one more PATH entry, as a profile edited
    // after launch would.
    const withLateLoginShell = <A, E, R>(effect: (shell: string) => Effect.Effect<A, E, R>) =>
      Effect.gen(function* () {
        const fs = yield* FileSystem.FileSystem;
        const dir = yield* fs.makeTempDirectoryScoped({ prefix: "t3-login-shell-" });
        const shell = `${dir}/sh`;
        yield* fs.writeFileString(
          shell,
          '#!/bin/sh\nPATH=/opt/late:/usr/bin exec /bin/sh -c "$2"\n',
        );
        yield* fs.chmod(shell, 0o755);
        return yield* effect(shell);
      }).pipe(Effect.scoped, Effect.provide(NodeServices.layer));

    it.effect.each([
      {
        name: "Windows PATH",
        platform: "win32" as const,
        path: "C:\\Windows",
        expectedPath: "C:\\Windows;C:\\Tools",
      },
      {
        name: "login-shell PATH",
        platform: "linux" as const,
        path: "/usr/bin",
        expectedPath: "/opt/late:/usr/bin",
      },
    ])("rebuilds only instances missing their CLI when a refresh finds a new $name", (host) =>
      withLateLoginShell((shell) => {
        const env: NodeJS.ProcessEnv = { PATH: host.path, SHELL: shell };
        return Effect.gen(function* () {
          const driver = ProviderDriverKind.make("opencode");
          const makeInstance = (id: string, installed: boolean): ProviderInstance => {
            const instanceId = ProviderInstanceId.make(id);
            const provider = {
              instanceId,
              driver,
              status: installed ? "ready" : "error",
              enabled: true,
              installed,
              auth: { status: "unknown" },
              checkedAt: "1970-01-01T00:00:00.000Z",
              version: null,
              models: [],
              slashCommands: [],
              skills: [],
            } as const satisfies ServerProvider;
            return {
              instanceId,
              driverKind: driver,
              continuationIdentity: { driverKind: driver, continuationKey: `opencode:${id}` },
              displayName: undefined,
              enabled: true,
              snapshot: {
                resolveMaintenance: () =>
                  Effect.succeed(
                    makeManualOnlyProviderMaintenanceCapabilities({
                      provider: driver,
                      packageName: null,
                    }),
                  ),
                getSnapshot: Effect.succeed(provider),
                refresh: Effect.succeed(provider),
                streamChanges: Stream.empty,
                applyUsageLimits: () => Effect.void,
              },
              orchestrationAdapter: {} as ProviderInstance["orchestrationAdapter"],
              textGeneration: {} as ProviderInstance["textGeneration"],
            };
          };
          const instances = [makeInstance("present", true), makeInstance("missing", false)];
          const rebuilt: Array<ReadonlyArray<ProviderInstanceId>> = [];
          const changes = yield* PubSub.unbounded<void>();
          const registry = yield* ProviderRegistry.ProviderRegistry.pipe(
            Effect.provide(
              ProviderRegistry.layer.pipe(
                Layer.provide(
                  Layer.succeed(
                    ProviderInstanceRegistryMutator.ProviderInstanceRegistryMutator,
                    ProviderInstanceRegistryMutator.ProviderInstanceRegistryMutator.of({
                      reconcile: () => Effect.void,
                      rebuild: (ids) => Effect.sync(() => void rebuilt.push(ids)),
                    }),
                  ),
                ),
                Layer.provideMerge(
                  Layer.succeed(ProviderInstanceRegistry.ProviderInstanceRegistry, {
                    getInstance: (id) => Effect.succeed(instances.find((i) => i.instanceId === id)),
                    listInstances: Effect.succeed(instances),
                    listUnavailable: Effect.succeed([]),
                    streamChanges: Stream.fromPubSub(changes),
                    subscribeChanges: PubSub.subscribe(changes),
                  }),
                ),
                Layer.provideMerge(
                  ServerConfig.layerTest(process.cwd(), {
                    prefix: "t3-provider-registry-path-",
                  }),
                ),
                Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
              ),
            ),
          );

          yield* registry.refresh();

          assert.strictEqual(env.PATH, host.expectedPath);
          assert.deepStrictEqual(rebuilt, [[ProviderInstanceId.make("missing")]]);
        }).pipe(
          Effect.provideService(HostProcess.Platform, host.platform),
          Effect.provideService(HostProcess.Environment, env),
          Effect.provideService(WindowsShellEnvironment, () =>
            Effect.succeed({ PATH: "C:\\Windows;C:\\Tools" }),
          ),
        );
      }),
    );

    it.effect("scans a cwd whose folder came back while its fallback scan was running", () =>
      Effect.gen(function* () {
        const h = yield* makeWorkspaceRescanHarness;
        const instanceId = h.first.instance.instanceId;
        const fallback = yield* h.registry
          .refreshWorkspaceSnapshot({ instanceId, cwd: "/workspace", scanCwd: "/project" })
          .pipe(Effect.forkChild);
        const completeFallback = yield* h.nextScan("/project");
        const direct = yield* h
          .refresh("/workspace")
          .pipe(Effect.forkChild({ startImmediately: true }));
        yield* completeFallback("project");
        yield* Fiber.join(fallback);
        // A request that settles for the fallback returns here without scanning.
        const completeDirect = yield* Effect.raceFirst(
          h.nextScan("/workspace"),
          Fiber.join(direct).pipe(Effect.andThen(Effect.die("answered from the project scan"))),
        );
        yield* completeDirect("worktree");
        assert.deepEqual(
          (yield* Fiber.join(direct))[0]?.workspaceSnapshots
            ?.find((snapshot) => snapshot.cwd === "/workspace")
            ?.skills.map((skill) => skill.name),
          ["worktree"],
        );
      }),
    );

    it.effect(
      "skips the scan of a provider without workspace models for a models-only lookup",
      () =>
        Effect.gen(function* () {
          const h = yield* makeWorkspaceRescanHarness;
          const instanceId = h.first.instance.instanceId;
          yield* h.registry.refreshWorkspaceSnapshot({
            instanceId,
            cwd: "/workspace",
            modelsOnly: true,
          });
          assert.equal(yield* Queue.size(h.scans), 0);
          assert.isUndefined(yield* h.skillsOf("/workspace"));
        }),
    );

    it.effect("rescans a requested cwd whose snapshot is still current", () =>
      Effect.gen(function* () {
        const h = yield* makeWorkspaceRescanHarness;
        yield* h.seed("/barrier");
        yield* h.seed("/workspace");
        assert.deepEqual(yield* h.skillsOf("/workspace"), ["initial"]);
        yield* Queue.offer(h.first.rescans, "/workspace");
        const complete = yield* h.nextScan("/workspace");
        yield* complete("hook");
        yield* h.drainRescans;
        assert.deepEqual(yield* h.skillsOf("/workspace"), ["hook"]);
        // Clients that fetched the old skills are told to fetch again.
        const scannedAt = (yield* h.registry.getProviders)[0]?.workspaceSnapshots?.find(
          (snapshot) => snapshot.cwd === "/workspace",
        )?.checkedAt;
        assert.isString(scannedAt);
        assert.equal(yield* h.rescannedAtOf, scannedAt);
      }),
    );

    it.effect("rescans a current cwd when T3 changed its workspace", () =>
      Effect.gen(function* () {
        const h = yield* makeWorkspaceRescanHarness;
        yield* h.seed("/barrier");
        yield* h.seed("/workspace");
        yield* h.registry.rescanWorkspace("/workspace");
        const complete = yield* h.nextScan("/workspace");
        yield* complete("linked");
        yield* h.drainRescans;
        assert.deepEqual(yield* h.skillsOf("/workspace"), ["linked"]);
        assert.isString(yield* h.rescannedAtOf);
      }),
    );

    it.effect("scans scanCwd for a missing cwd, then the cwd once its folder is back", () =>
      Effect.gen(function* () {
        const driver = ProviderDriverKind.make("opencode");
        const instanceId = ProviderInstanceId.make("opencode");
        const provider = {
          instanceId,
          driver,
          status: "ready",
          enabled: true,
          installed: true,
          auth: { status: "authenticated" },
          checkedAt: "2026-06-10T00:00:00.000Z",
          version: "1.0.0",
          models: [],
          slashCommands: [],
          skills: [],
        } as const satisfies ServerProvider;
        const scannedDirectories = yield* Ref.make<ReadonlyArray<string>>([]);
        const instance: ProviderInstance = {
          instanceId,
          driverKind: driver,
          continuationIdentity: { driverKind: driver, continuationKey: "opencode:instance:opencode" },
          displayName: undefined,
          enabled: true,
          snapshot: {
            resolveMaintenance: () =>
              Effect.succeed(
                makeManualOnlyProviderMaintenanceCapabilities({
                  provider: driver,
                  packageName: null,
                }),
              ),
            getSnapshot: Effect.succeed(provider),
            refresh: Effect.succeed(provider),
            streamChanges: Stream.empty,
            applyUsageLimits: () => Effect.void,
          },
          snapshotForCwd: (directory) =>
            Ref.update(scannedDirectories, (directories) => [...directories, directory]).pipe(
              Effect.as({
                ...provider,
                skills: [{ name: "finalize", path: `${directory}/finalize`, enabled: true }],
              }),
            ),
          orchestrationAdapter: {} as ProviderInstance["orchestrationAdapter"],
          textGeneration: {} as ProviderInstance["textGeneration"],
        };
        const layerInstanceRegistry = Layer.succeed(
          ProviderInstanceRegistry.ProviderInstanceRegistry,
          {
            getInstance: (requestedId) =>
              Effect.succeed(requestedId === instanceId ? instance : undefined),
            listInstances: Effect.succeed([instance]),
            listUnavailable: Effect.succeed([]),
            streamChanges: Stream.empty,
            subscribeChanges: Effect.flatMap(PubSub.unbounded<void>(), PubSub.subscribe),
          },
        );
        const scope = yield* Scope.make();
        yield* Effect.addFinalizer(() => Scope.close(scope, Exit.void));
        const runtimeServices = yield* Layer.build(
          ProviderRegistry.layer.pipe(
            Layer.provide(layerUnusedMutator),
            Layer.provideMerge(layerInstanceRegistry),
            Layer.provideMerge(
              ServerConfig.layerTest(process.cwd(), {
                prefix: "t3-provider-registry-scan-cwd-",
              }),
            ),
            Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
          ),
        ).pipe(Scope.provide(scope));

        yield* Effect.gen(function* () {
          const registry = yield* ProviderRegistry.ProviderRegistry;
          const providers = yield* registry.refreshWorkspaceSnapshot({
            instanceId,
            cwd: "/worktree",
            scanCwd: "/project",
          });
          assert.deepStrictEqual(yield* Ref.get(scannedDirectories), ["/project"]);
          assert.deepStrictEqual(
            providers[0]?.workspaceSnapshots
              ?.find((snapshot) => snapshot.cwd === "/worktree")
              ?.skills?.map((skill) => skill.path),
            ["/project/finalize"],
          );

          // Still missing: the cached fallback answers.
          yield* registry.refreshWorkspaceSnapshot({
            instanceId,
            cwd: "/worktree",
            scanCwd: "/project",
          });
          assert.deepStrictEqual(yield* Ref.get(scannedDirectories), ["/project"]);

          const restored = (yield* registry.refreshWorkspaceSnapshot({
            instanceId,
            cwd: "/worktree",
            scanCwd: "/worktree",
          }))[0]?.workspaceSnapshots?.find((snapshot) => snapshot.cwd === "/worktree");
          assert.deepStrictEqual(yield* Ref.get(scannedDirectories), ["/project", "/worktree"]);
          assert.deepStrictEqual(
            restored?.skills.map((skill) => skill.path),
            ["/worktree/finalize"],
          );
          assert.isUndefined(restored?.fallbackCwd);
        }).pipe(Effect.provide(runtimeServices));
      }),
    );

    it.effect("shares one in-flight pass between concurrent untargeted refreshes", () =>
      Effect.gen(function* () {
        const driver = ProviderDriverKind.make("opencode");
        const instanceId = ProviderInstanceId.make("opencode");
        const provider = {
          instanceId,
          driver,
          status: "ready",
          enabled: true,
          installed: true,
          auth: { status: "authenticated" },
          checkedAt: "2026-06-10T00:00:00.000Z",
          version: "1.0.0",
          models: [],
          slashCommands: [],
          skills: [],
        } as const satisfies ServerProvider;
        const refreshCalls = yield* Ref.make(0);
        const latestSnapshot = yield* Ref.make<ServerProvider>(provider);
        const probeStarted = yield* Deferred.make<void>();
        const releaseProbe = yield* Deferred.make<void>();
        const stalePassStarted = yield* Deferred.make<void>();
        const releaseStalePass = yield* Deferred.make<void>();
        const instances = [
          {
            instanceId,
            driverKind: driver,
            continuationIdentity: { driverKind: driver, continuationKey: "opencode:instance:opencode" },
            displayName: undefined,
            enabled: true,
            snapshot: {
              resolveMaintenance: () =>
                Effect.succeed(
                  makeManualOnlyProviderMaintenanceCapabilities({
                    provider: driver,
                    packageName: null,
                  }),
                ),
              getSnapshot: Ref.get(latestSnapshot),
              refresh: Effect.gen(function* () {
                const call = yield* Ref.updateAndGet(refreshCalls, (count) => count + 1);
                if (call === 1) {
                  yield* Deferred.succeed(probeStarted, undefined);
                  yield* Deferred.await(releaseProbe);
                } else if (call === 3) {
                  yield* Deferred.succeed(stalePassStarted, undefined);
                  yield* Deferred.await(releaseStalePass);
                }
                const next = { ...provider, version: `1.0.${call}` };
                yield* Ref.set(latestSnapshot, next);
                return next;
              }),
              streamChanges: Stream.empty,
              applyUsageLimits: () => Effect.void,
            },
            orchestrationAdapter: {} as ProviderInstance["orchestrationAdapter"],
            textGeneration: {} as ProviderInstance["textGeneration"],
          },
        ] satisfies ReadonlyArray<ProviderInstance>;
        const instanceRegistryLayer = Layer.succeed(
          ProviderInstanceRegistry.ProviderInstanceRegistry,
          {
            getInstance: (requestedId) =>
              Effect.succeed(instances.find((instance) => instance.instanceId === requestedId)),
            listInstances: Effect.succeed(instances),
            listUnavailable: Effect.succeed([]),
            streamChanges: Stream.empty,
            subscribeChanges: Effect.flatMap(PubSub.unbounded<void>(), PubSub.subscribe),
          },
        );
        const layerModelManifest = Layer.succeed(ModelManifest.ModelManifest, {
          current: Effect.succeed(ModelManifest.BUNDLED_MODEL_MANIFEST),
        });
        const scope = yield* Scope.make();
        yield* Effect.addFinalizer(() => Scope.close(scope, Exit.void));
        const runtimeServices = yield* Layer.build(
          ProviderRegistry.layer.pipe(
            Layer.provide(layerUnusedMutator),
            Layer.provide(layerModelManifest),
            Layer.provideMerge(instanceRegistryLayer),
            Layer.provideMerge(
              ServerConfig.layerTest(process.cwd(), {
                prefix: "t3-provider-registry-shared-refresh-",
              }),
            ),
            Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
          ),
        ).pipe(Scope.provide(scope));

        yield* Effect.gen(function* () {
          const registry = yield* ProviderRegistry.ProviderRegistry;
          const first = yield* registry.refresh().pipe(Effect.forkChild);
          yield* Deferred.await(probeStarted);
          const second = yield* registry.refresh().pipe(Effect.forkChild);
          yield* Effect.yieldNow;
          assert.strictEqual(yield* Ref.get(refreshCalls), 1);
          yield* Deferred.succeed(releaseProbe, undefined);
          expect(yield* Fiber.join(first)).toEqual([
            expect.objectContaining({ ...provider, version: "1.0.1" }),
          ]);
          expect(yield* Fiber.join(second)).toEqual([
            expect.objectContaining({ ...provider, version: "1.0.1" }),
          ]);
          assert.strictEqual(yield* Ref.get(refreshCalls), 1);

          yield* registry.refresh();
          assert.strictEqual(yield* Ref.get(refreshCalls), 2);

          // A refresh requested after `invalidateModelCaches` must not return a pass started before invalidation.
          const preInvalidation = yield* registry.refresh().pipe(Effect.forkChild);
          yield* Deferred.await(stalePassStarted);
          yield* registry.invalidateModelCaches({});
          const postInvalidation = yield* registry.refresh().pipe(Effect.forkChild);
          yield* Effect.yieldNow;
          assert.strictEqual(yield* Ref.get(refreshCalls), 3);

          yield* Deferred.succeed(releaseStalePass, undefined);
          expect(yield* Fiber.join(preInvalidation)).toEqual([
            expect.objectContaining({ ...provider, version: "1.0.3" }),
          ]);
          expect(yield* Fiber.join(postInvalidation)).toEqual([
            expect.objectContaining({ ...provider, version: "1.0.4" }),
          ]);
          assert.strictEqual(yield* Ref.get(refreshCalls), 4);
        }).pipe(Effect.provide(runtimeServices));
      }),
    );

    it.effect("keeps an enriched snapshot that streams in before a manual refresh returns", () =>
      Effect.gen(function* () {
        const driver = ProviderDriverKind.make("opencode");
        const instanceId = ProviderInstanceId.make("gemini");
        const initialProvider = {
          instanceId,
          driver,
          status: "ready",
          enabled: true,
          installed: true,
          auth: { status: "authenticated" },
          checkedAt: "2026-06-10T00:00:00.000Z",
          version: "1.0.0",
          models: [],
          slashCommands: [],
          skills: [],
        } as const satisfies ServerProvider;
        const pendingProvider = {
          ...initialProvider,
          status: "warning",
          auth: { status: "unknown" },
          checkedAt: "2026-06-10T00:01:00.000Z",
          message: "Checking OpenCode authentication, models, and commands in the background...",
        } as const satisfies ServerProvider;
        const enrichedProvider = {
          ...initialProvider,
          status: "error",
          auth: { status: "unauthenticated" },
          checkedAt: "2026-06-10T00:01:01.000Z",
          message: "Sign in to Gemini to use this agent.",
        } as const satisfies ServerProvider;
        const snapshotRef = yield* Ref.make<ServerProvider>(initialProvider);
        const changes = yield* PubSub.unbounded<ServerProvider>();
        const publishSnapshot = (provider: ServerProvider) =>
          Ref.set(snapshotRef, provider).pipe(Effect.andThen(PubSub.publish(changes, provider)));
        const releaseRefresh = yield* Deferred.make<void>();
        const instance = {
          instanceId,
          driverKind: driver,
          continuationIdentity: { driverKind: driver, continuationKey: "opencode:gemini" },
          displayName: undefined,
          enabled: true,
          snapshot: {
            resolveMaintenance: () =>
              Effect.succeed(
                makeManualOnlyProviderMaintenanceCapabilities({
                  provider: driver,
                  packageName: null,
                }),
              ),
            getSnapshot: Ref.get(snapshotRef),
            // Like a managed provider: publish the probe, let enrichment publish its result,
            // then return the probe after a slow background refresh.
            refresh: Effect.gen(function* () {
              yield* publishSnapshot(pendingProvider);
              yield* publishSnapshot(enrichedProvider);
              yield* Deferred.await(releaseRefresh);
              return pendingProvider;
            }),
            streamChanges: Stream.fromPubSub(changes),
            applyUsageLimits: () => Effect.void,
          },
          orchestrationAdapter: {} as ProviderInstance["orchestrationAdapter"],
          textGeneration: {} as ProviderInstance["textGeneration"],
        } satisfies ProviderInstance;
        const instanceRegistryLayer = Layer.succeed(
          ProviderInstanceRegistry.ProviderInstanceRegistry,
          {
            getInstance: (requestedId) =>
              Effect.succeed(requestedId === instanceId ? instance : undefined),
            listInstances: Effect.succeed([instance]),
            listUnavailable: Effect.succeed([]),
            streamChanges: Stream.empty,
            subscribeChanges: Effect.flatMap(PubSub.unbounded<void>(), PubSub.subscribe),
          },
        );
        const scope = yield* Scope.make();
        yield* Effect.addFinalizer(() => Scope.close(scope, Exit.void));
        const runtimeServices = yield* Layer.build(
          ProviderRegistry.layer.pipe(
            Layer.provide(layerUnusedMutator),
            Layer.provideMerge(instanceRegistryLayer),
            Layer.provideMerge(
              ServerConfig.layerTest(process.cwd(), {
                prefix: "t3-provider-registry-enriched-refresh-",
              }),
            ),
            Layer.provideMerge(NodeServices.layer),
          ),
        ).pipe(Scope.provide(scope));

        yield* Effect.gen(function* () {
          const registry = yield* ProviderRegistry.ProviderRegistry;
          const config = yield* ServerConfig.ServerConfig;
          const filePath = yield* resolveProviderStatusCachePath({
            cacheDir: config.providerStatusCacheDir,
            instanceId,
          });
          expect(yield* registry.getProviders).toEqual([expect.objectContaining(initialProvider)]);

          const enrichedObserved = yield* awaitPersistedProvider(
            registry,
            enrichedProvider.checkedAt,
          );
          const refreshed = yield* registry.refreshInstance(instanceId).pipe(Effect.forkChild);
          yield* Fiber.join(enrichedObserved);
          yield* Deferred.succeed(releaseRefresh, undefined);
          const returned = yield* Fiber.join(refreshed);

          const enriched = {
            status: enrichedProvider.status,
            auth: enrichedProvider.auth,
            message: enrichedProvider.message,
            checkedAt: enrichedProvider.checkedAt,
          };
          expect(
            yield* registry.getProviders,
            "getProviders should hold the enriched snapshot, not the stale pending one refresh returned",
          ).toEqual([expect.objectContaining(enriched)]);
          expect(returned).toEqual([expect.objectContaining(enriched)]);
          expect(yield* readProviderStatusCache(filePath)).toEqual(
            expect.objectContaining(enriched),
          );
        }).pipe(Effect.provide(runtimeServices));
      }),
    );

    it.effect(
      "persists authoritative OpenCode removals without resurrecting them on a failed live refresh",
      () =>
        Effect.gen(function* () {
          const openCodeDriver = ProviderDriverKind.make("opencode");
          const openCodeInstanceId = ProviderInstanceId.make("opencode");
          const initialProvider = {
            instanceId: openCodeInstanceId,
            driver: openCodeDriver,
            status: "ready",
            enabled: true,
            installed: true,
            auth: { status: "authenticated" },
            checkedAt: "2026-07-17T00:00:00.000Z",
            version: "1.0.0",
            models: [
              {
                slug: "github/gpt-5",
                name: "GPT-5",
                subProvider: "GitHub",
                isCustom: false,
                capabilities: null,
              },
              {
                slug: "removed-plugin/model",
                name: "Removed Plugin Model",
                subProvider: "Removed Plugin",
                isCustom: false,
                capabilities: null,
              },
            ],
            slashCommands: [],
            skills: [],
          } as const satisfies ServerProvider;
          const authoritativeProvider = {
            ...initialProvider,
            checkedAt: "2026-07-17T00:01:00.000Z",
            models: [initialProvider.models[0]!],
          } satisfies ServerProvider;
          const failedProvider = {
            ...authoritativeProvider,
            status: "error",
            auth: { status: "unknown" },
            checkedAt: "2026-07-17T00:02:00.000Z",
            models: [],
            message: "Failed to refresh OpenCode models.",
          } satisfies ServerProvider;
          const changes = yield* PubSub.unbounded<ServerProvider>();
          const instance = {
            instanceId: openCodeInstanceId,
            driverKind: openCodeDriver,
            continuationIdentity: {
              driverKind: openCodeDriver,
              continuationKey: "opencode:instance:opencode",
            },
            displayName: undefined,
            enabled: true,
            snapshot: {
              resolveMaintenance: () =>
                Effect.succeed(
                  makeManualOnlyProviderMaintenanceCapabilities({
                    provider: openCodeDriver,
                    packageName: null,
                  }),
                ),
              getSnapshot: Effect.succeed(initialProvider),
              refresh: Effect.succeed(authoritativeProvider),
              streamChanges: Stream.fromPubSub(changes),
              applyUsageLimits: () => Effect.void,
            },
            orchestrationAdapter: {} as ProviderInstance["orchestrationAdapter"],
            textGeneration: {} as ProviderInstance["textGeneration"],
          } satisfies ProviderInstance;
          const layerInstanceRegistry = Layer.succeed(
            ProviderInstanceRegistry.ProviderInstanceRegistry,
            {
              getInstance: (instanceId) =>
                Effect.succeed(instanceId === openCodeInstanceId ? instance : undefined),
              listInstances: Effect.succeed([instance]),
              listUnavailable: Effect.succeed([]),
              streamChanges: Stream.empty,
              subscribeChanges: Effect.flatMap(PubSub.unbounded<void>(), (pubsub) =>
                PubSub.subscribe(pubsub),
              ),
            },
          );
          const scope = yield* Scope.make();
          yield* Effect.addFinalizer(() => Scope.close(scope, Exit.void));
          const runtimeServices = yield* Layer.build(
            ProviderRegistry.layer.pipe(
              Layer.provide(layerUnusedMutator),
              Layer.provideMerge(layerInstanceRegistry),
              Layer.provideMerge(
                ServerConfig.layerTest(process.cwd(), {
                  prefix: "t3-provider-registry-opencode-authoritative-persist-",
                }),
              ),
              Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
            ),
          ).pipe(Scope.provide(scope));

          yield* Effect.gen(function* () {
            const registry = yield* ProviderRegistry.ProviderRegistry;
            const config = yield* ServerConfig.ServerConfig;
            const filePath = yield* resolveProviderStatusCachePath({
              cacheDir: config.providerStatusCacheDir,
              instanceId: openCodeInstanceId,
            });

            const authoritativePersisted = yield* awaitPersistedProvider(
              registry,
              authoritativeProvider.checkedAt,
            );
            yield* PubSub.publish(changes, authoritativeProvider);
            yield* Fiber.join(authoritativePersisted);
            let cachedProvider = yield* readProviderStatusCache(filePath);

            assert.deepStrictEqual(cachedProvider?.models, [authoritativeProvider.models[0]!]);

            const failedPersisted = yield* awaitPersistedProvider(
              registry,
              failedProvider.checkedAt,
            );
            yield* PubSub.publish(changes, failedProvider);
            yield* Fiber.join(failedPersisted);
            cachedProvider = yield* readProviderStatusCache(filePath);

            assert.deepStrictEqual(cachedProvider?.models, [authoritativeProvider.models[0]!]);
            assert.deepStrictEqual((yield* registry.getProviders)[0]?.models, [
              authoritativeProvider.models[0]!,
            ]);
          }).pipe(Effect.provide(runtimeServices));
        }),
    );

    it.effect("returns the cached provider list when a manual refresh fails", () =>
      Effect.gen(function* () {
        const opencodeDriver = ProviderDriverKind.make("opencode");
        const opencodeInstanceId = ProviderInstanceId.make("opencode");
        const cachedProvider = {
          instanceId: opencodeInstanceId,
          driver: opencodeDriver,
          status: "ready",
          enabled: true,
          installed: true,
          auth: { status: "authenticated" },
          checkedAt: "2026-04-29T10:00:00.000Z",
          version: "1.0.0",
          models: [],
          slashCommands: [],
          skills: [],
        } as const satisfies ServerProvider;
        const instance = {
          instanceId: opencodeInstanceId,
          driverKind: opencodeDriver,
          continuationIdentity: {
            driverKind: opencodeDriver,
            continuationKey: "opencode:instance:opencode",
          },
          displayName: undefined,
          enabled: true,
          snapshot: {
            resolveMaintenance: () =>
              Effect.succeed(
                makeManualOnlyProviderMaintenanceCapabilities({
                  provider: opencodeDriver,
                  packageName: null,
                }),
              ),
            getSnapshot: Effect.succeed(cachedProvider),
            refresh: Effect.die(new Error("simulated refresh failure")),
            streamChanges: Stream.empty,
            applyUsageLimits: () => Effect.void,
          },
          orchestrationAdapter: {} as ProviderInstance["orchestrationAdapter"],
          textGeneration: {} as ProviderInstance["textGeneration"],
        } satisfies ProviderInstance;
        const layerInstanceRegistry = Layer.succeed(
          ProviderInstanceRegistry.ProviderInstanceRegistry,
          {
            getInstance: (instanceId) =>
              Effect.succeed(instanceId === opencodeInstanceId ? instance : undefined),
            listInstances: Effect.succeed([instance]),
            listUnavailable: Effect.succeed([]),
            streamChanges: Stream.empty,
            subscribeChanges: Effect.flatMap(PubSub.unbounded<void>(), (pubsub) =>
              PubSub.subscribe(pubsub),
            ),
          },
        );
        const scope = yield* Scope.make();
        yield* Effect.addFinalizer(() => Scope.close(scope, Exit.void));
        const runtimeServices = yield* Layer.build(
          ProviderRegistry.layer.pipe(
            Layer.provide(layerUnusedMutator),
            Layer.provideMerge(layerInstanceRegistry),
            Layer.provideMerge(
              ServerConfig.layerTest(process.cwd(), {
                prefix: "t3-provider-registry-refresh-failure-",
              }),
            ),
            Layer.provideMerge(layerBackgroundPolicyAlwaysRun),
            Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
          ),
        ).pipe(Scope.provide(scope));

        yield* Effect.gen(function* () {
          const registry = yield* ProviderRegistry.ProviderRegistry;

          assert.deepStrictEqual(yield* registry.getProviders, [
            withBundledCompatibility(cachedProvider),
          ]);
          assert.deepStrictEqual(yield* registry.refresh(opencodeDriver), [
            withBundledCompatibility(cachedProvider),
          ]);
          assert.deepStrictEqual(yield* registry.refreshInstance(opencodeInstanceId), [
            withBundledCompatibility(cachedProvider),
          ]);
        }).pipe(Effect.provide(runtimeServices));
      }),
    );

    describe("update results across refreshes", () => {
      const instanceId = ProviderInstanceId.make("opencode");

      it.effect.each([
        { status: "unchanged", advisory: "current", retired: true },
        { status: "unchanged", advisory: "behind_latest", retired: false },
        { status: "running", advisory: "current", retired: false },
      ] as const)(
        "a $status update result is retired: $retired when a refresh reports the provider $advisory",
        ({ status, advisory, retired }) =>
          Effect.gen(function* () {
            const snapshot = yield* Ref.make<ServerProvider>(opencodeUpdateSnapshot("behind_latest"));
            const runtimeServices = yield* buildRegistryOverSnapshot(snapshot);

            yield* Effect.gen(function* () {
              const registry = yield* ProviderRegistry.ProviderRegistry;
              const state = makeUpdateState(status);
              yield* registry.setProviderMaintenanceActionState({
                instanceIds: [instanceId],
                action: "update",
                state,
              });
              yield* Ref.set(snapshot, opencodeUpdateSnapshot(advisory));

              const [refreshed] = yield* registry.refresh(ProviderDriverKind.make("opencode"));

              expect(refreshed?.updateState).toEqual(retired ? undefined : state);
            }).pipe(Effect.provide(runtimeServices));
          }),
      );
    });

    it.effect("ignores streamChanges from a replaced instance draining an active session", () =>
      Effect.gen(function* () {
        const driver = ProviderDriverKind.make("opencode");
        const instanceId = ProviderInstanceId.make("opencode");
        const builtInModel = {
          slug: "claude-sonnet-5-5",
          name: "Sonnet 5.5",
          isCustom: false,
          capabilities: null,
        } as const;
        const customModel = {
          slug: "custom-model",
          name: "Custom Model",
          isCustom: true,
          capabilities: null,
        } as const;
        const firstSnapshot = {
          instanceId,
          driver,
          status: "ready",
          enabled: true,
          installed: true,
          auth: { status: "authenticated" },
          checkedAt: "2026-06-10T00:00:00.000Z",
          version: "2.1.332",
          models: [builtInModel],
          slashCommands: [],
          skills: [],
        } as const satisfies ServerProvider;
        const secondSnapshot = {
          ...firstSnapshot,
          checkedAt: "2026-06-10T00:01:00.000Z",
          models: [builtInModel, customModel],
        } satisfies ServerProvider;
        const staleUsageSnapshot = {
          ...firstSnapshot,
          usageLimits: {
            checkedAt: "2026-06-10T00:02:00.000Z",
            windows: [
              {
                id: "five_hour",
                kind: "session",
                label: "5h",
                usedPercent: 42,
              },
            ],
          },
        } satisfies ServerProvider;
        const staleSnapshotReady = yield* Deferred.make<void>();
        const staleSnapshotHandled = yield* Deferred.make<void>();
        // The consumer pulls again only after handling the stale snapshot, which ends this stream.
        const firstChanges = Stream.fromEffect(
          Deferred.await(staleSnapshotReady).pipe(Effect.as(staleUsageSnapshot)),
        ).pipe(Stream.onEnd(Deferred.succeed(staleSnapshotHandled, undefined)));
        const makeInstance = (
          snapshot: ServerProvider,
          changes: Stream.Stream<ServerProvider>,
        ): ProviderInstance => ({
          instanceId,
          driverKind: driver,
          continuationIdentity: { driverKind: driver, continuationKey: "opencode:draining-test" },
          displayName: undefined,
          enabled: true,
          snapshot: {
            resolveMaintenance: () =>
              Effect.succeed(
                makeManualOnlyProviderMaintenanceCapabilities({
                  provider: driver,
                  packageName: null,
                }),
              ),
            getSnapshot: Effect.succeed(snapshot),
            refresh: Effect.succeed(snapshot),
            streamChanges: changes,
            applyUsageLimits: () => Effect.void,
          },
          orchestrationAdapter: {} as ProviderInstance["orchestrationAdapter"],
          textGeneration: {} as ProviderInstance["textGeneration"],
        });
        const first = makeInstance(firstSnapshot, firstChanges);
        const second = makeInstance(secondSnapshot, Stream.never);
        const currentInstance = yield* Ref.make<ProviderInstance>(first);
        const instanceChanges = yield* PubSub.unbounded<void>();
        const layerInstanceRegistry = Layer.succeed(
          ProviderInstanceRegistry.ProviderInstanceRegistry,
          {
            getInstance: (requestedId) =>
              requestedId === instanceId ? Ref.get(currentInstance) : Effect.undefined,
            listInstances: Ref.get(currentInstance).pipe(Effect.map((instance) => [instance])),
            listUnavailable: Effect.succeed([]),
            streamChanges: Stream.fromPubSub(instanceChanges),
            subscribeChanges: PubSub.subscribe(instanceChanges),
          },
        );
        const scope = yield* Scope.make();
        yield* Effect.addFinalizer(() => Scope.close(scope, Exit.void));
        const runtimeServices = yield* Layer.build(
          ProviderRegistry.layer.pipe(
            Layer.provide(layerUnusedMutator),
            Layer.provideMerge(layerInstanceRegistry),
            Layer.provideMerge(
              ServerConfig.layerTest(process.cwd(), {
                prefix: "t3-provider-registry-stale-stream-",
              }),
            ),
            Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
          ),
        ).pipe(Scope.provide(scope));

        yield* Effect.gen(function* () {
          const registry = yield* ProviderRegistry.ProviderRegistry;
          const secondPersisted = yield* awaitPersistedProvider(registry, secondSnapshot.checkedAt);
          yield* Ref.set(currentInstance, second);
          yield* PubSub.publish(instanceChanges, undefined);
          yield* Fiber.join(secondPersisted);
          expect((yield* registry.getProviders)[0]?.models.map((m) => m.slug)).toEqual([
            builtInModel.slug,
            customModel.slug,
          ]);

          yield* Deferred.succeed(staleSnapshotReady, undefined);
          yield* Deferred.await(staleSnapshotHandled);

          expect((yield* registry.getProviders)[0]?.models.map((m) => m.slug)).toEqual([
            builtInModel.slug,
            customModel.slug,
          ]);
        }).pipe(Effect.provide(runtimeServices));
      }),
    );
  });

});
