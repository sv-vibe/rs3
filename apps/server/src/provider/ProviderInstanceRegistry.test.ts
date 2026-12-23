import * as OpenCodeRuntime from "@t3tools/provider-opencode/server/OpenCodeRuntime";
import * as OpenCodeServerLedger from "@t3tools/provider-opencode/server/OpenCodeServerLedger";
import * as ServerSecretStore from "../auth/ServerSecretStore.ts";
import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
import { describe, expect, it } from "@effect/vitest";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import {
  ServerSettings as SettingsSchema,
  EnvironmentId,
  ProviderDriverKind,
  type ProviderInstanceConfig,
  type ProviderInstanceConfigMap,
  type ResolvedProviderInstanceEnvironment,
  ProviderInstanceId,
  ProviderSessionId,
  ThreadId,
  SettingsSecretValue,
  type SecretReference,
} from "@t3tools/contracts";
import * as ProviderLatestVersions from "@t3tools/provider-core/server/ProviderLatestVersions";
import * as McpProviderSessions from "@t3tools/provider-core/server/McpProviderSessions";
import * as HostProcess from "@t3tools/shared/HostProcess";
import * as DateTime from "effect/DateTime";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Scope from "effect/Scope";
import * as Fiber from "effect/Fiber";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Path from "effect/Path";
import * as PubSub from "effect/PubSub";
import * as Schema from "effect/Schema";
import * as TestClock from "effect/testing/TestClock";
import { HttpClient, HttpClientResponse } from "effect/http";

import * as BackgroundPolicy from "../background/BackgroundPolicy.ts";
import * as ServerConfig from "../config.ts";
import * as ServerSettings from "../serverSettings.ts";
import {OpenCodeDriver, type OpenCodeDriverEnv} from "@t3tools/provider-opencode/server/driver";
import * as ModelManifest from "./ModelManifest.ts";
import * as ResetCreditCoordinator from "./resetCreditCoordinator.ts";
import * as ProviderEventLoggers from "@t3tools/provider-core/server/ProviderEventLoggers";
import { makeProviderInstanceRegistry } from "./ProviderInstanceRegistry.ts";
import { ProviderDriverError } from "./Errors.ts";
import * as ProviderInstallationGate from "./ProviderInstallationGate.ts";
import * as ProviderOrchestrationAdapterInfrastructure from "./ProviderOrchestrationAdapterInfrastructure.ts";
import * as PortScanner from "../ports/PortScanner.ts";
import * as ProviderHostLive from "./ProviderHostLive.ts";
import * as SqlitePersistence from "../persistence/Sqlite.ts";
import type { AnyProviderDriver, ProviderInstance } from "@t3tools/provider-core/server/driver";

const layerTestHttpClient = Layer.succeed(
  HttpClient.HttpClient,
  HttpClient.make((request) =>
    Effect.succeed(HttpClientResponse.fromWeb(request, Response.json({ version: "0.0.0" }))),
  ),
);

// The mock CLIs from makeTildeProviderFixtures are scripts Windows cannot execute.
const windowsHost = HostProcess.Platform.defaultValue() === "win32";

const TEST_EPOCH = DateTime.makeUnsafe("1970-01-01T00:00:00.000Z");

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

const makeOpenCodeConfig = (overrides: Record<string, unknown>) => ({ enabled: false, ...overrides });
describe("ProviderInstanceRegistry — multi-instance opencode slice", () => {
  const layerBaseInfra = Layer.mergeAll(
    NodeServices.layer,
    NodeCrypto.layer,
    layerTestHttpClient,
    ModelManifest.layerTest,
    ServerSettings.layerTest({ enableProviderUpdateChecks: false }),
    Layer.succeed(ServerEnvironment.ServerEnvironmentIdentity, {
      getEnvironmentId: Effect.succeed(EnvironmentId.make("00000000-0000-4000-8000-000000000001")),
    }),
    layerBackgroundPolicyAlwaysRun,
    Layer.succeed(
      ProviderEventLoggers.ProviderEventLoggers,
      ProviderEventLoggers.NoOpProviderEventLoggers,
    ),
    ProviderLatestVersions.layer,
    McpProviderSessions.layer,
    ProviderInstallationGate.layer,
    ResetCreditCoordinator.layerTest,
  );
  const layerBaseDeps = ServerSecretStore.layer.pipe(
    Layer.provideMerge(
      ServerConfig.layerTest(process.cwd(), {
        prefix: "provider-instance-registry-test",
      }),
    ),
    Layer.provideMerge(layerBaseInfra),
  );
  const layerBase = ProviderHostLive.layer.pipe(Layer.provideMerge(layerBaseDeps));
  const layerTest = ProviderOrchestrationAdapterInfrastructure.layer.pipe(
    Layer.provideMerge(OpenCodeRuntime.layer.pipe(Layer.provide(OpenCodeServerLedger.layerTest))),
    Layer.provide(SqlitePersistence.layerMemory),
    Layer.provideMerge(PortScanner.layerTest),
    Layer.provideMerge(layerBase),
  );

  it.effect.each(["replacement", "removal", "creation failure"] as const)(
    "detaches retired provider scopes after repeated %s",
    (scenario) =>
      Effect.gen(function* () {
        const parent = yield* Scope.make();
        const fileSystem = yield* FileSystem.FileSystem;
        const homePath = yield* fileSystem.makeTempDirectoryScoped();
        let creates = 0;
        let closes = 0;
        const driver: typeof OpenCodeDriver = {
          ...OpenCodeDriver,
          create: Effect.fn("ProviderInstanceRegistry.test.create")(function* (
            input: Parameters<typeof OpenCodeDriver.create>[0],
          ) {
            creates++;
            yield* Effect.addFinalizer(() =>
              Effect.sync(() => {
                closes++;
              }),
            );
            if (input.config.binaryPath === "creation-failure") {
              return yield* new ProviderDriverError({
                driver: OpenCodeDriver.driverKind,
                instanceId: input.instanceId,
                detail: "fixture creation failed",
              });
            }
            return yield* OpenCodeDriver.create(input);
          }),
        };
        const siblingId = ProviderInstanceId.make("sibling");
        const retiredId = ProviderInstanceId.make("retired");
        const entry = {
          driver: OpenCodeDriver.driverKind,
          enabled: false,
          config: makeOpenCodeConfig({ homePath }),
        };
        yield* Effect.gen(function* () {
          const { registry, mutator } = yield* makeProviderInstanceRegistry({
            drivers: [driver],
            configMap: { [siblingId]: entry },
          });
          const sibling = yield* registry.getInstance(siblingId);
          const finalizerCount = () => {
            const state = parent.state;
            return state._tag === "Open" ? (state.finalizers?.size ?? 1) : 0;
          };
          const baseline = finalizerCount();
          for (let index = 0; index < 20; index++) {
            yield* mutator.reconcile({
              [siblingId]: entry,
              [retiredId]: {
                ...entry,
                config: makeOpenCodeConfig({
                  homePath,
                  binaryPath: scenario === "creation failure" ? "creation-failure" : "unused-opencode",
                  customModels: [`revision-${index}`],
                }),
              },
            });
            if (scenario === "removal") yield* mutator.reconcile({ [siblingId]: entry });
          }
          yield* mutator.reconcile({ [siblingId]: entry });
          expect(yield* registry.getInstance(siblingId)).toBe(sibling);
          expect(closes).toBe(creates - 1);
          expect(parent.state._tag).toBe("Open");
          expect(finalizerCount()).toBe(baseline);
        }).pipe(
          Effect.provideService(Scope.Scope, parent),
          Effect.ensuring(Scope.close(parent, Exit.void)),
        );
        expect(closes).toBe(creates);
      }).pipe(Effect.provide(layerTest)),
  );

  it.effect("keeps the live instance when only displayName changes", () =>
    Effect.gen(function* () {
      let closed = 0;
      const driver: typeof OpenCodeDriver = {
        ...OpenCodeDriver,
        create: (input) =>
          Effect.gen(function* () {
            const instance = yield* OpenCodeDriver.create(input);
            yield* Effect.addFinalizer(() => Effect.sync(() => closed++));
            return instance;
          }),
      };
      const instanceId = ProviderInstanceId.make("account-a");
      const entry = {
        driver: OpenCodeDriver.driverKind,
        enabled: false,
        displayName: "Account A",
        config: makeOpenCodeConfig({}),
      };
      const { registry, mutator } = yield* makeProviderInstanceRegistry({
        drivers: [driver],
        configMap: { [instanceId]: entry },
      });
      const instance = yield* registry.getInstance(instanceId);
      const changes = yield* registry.subscribeChanges;
      yield* mutator.reconcile({ [instanceId]: { ...entry, displayName: "Renamed" } });
      expect(closed).toBe(0);
      expect(yield* registry.getInstance(instanceId)).toBe(instance);
      yield* PubSub.take(changes);
      expect(yield* instance!.snapshot.getSnapshot).toMatchObject({ displayName: "Renamed" });
    }).pipe(Effect.provide(layerTest)),
  );

  it.effect("tells clients which instances can investigate a checkout", () =>
    Effect.gen(function* () {
      const reader = ProviderInstanceId.make("reader");
      const writer = ProviderInstanceId.make("writer");
      const readerDriver: typeof OpenCodeDriver = { ...OpenCodeDriver, create: input => OpenCodeDriver.create(input).pipe(Effect.map(instance => ({...instance, investigatesCheckout: true}))) };
      const writerDriver: typeof OpenCodeDriver = {
        ...OpenCodeDriver,
        driverKind: ProviderDriverKind.make("writerOnly"),
        create: (input) =>
          OpenCodeDriver.create(input).pipe(
            Effect.map(({ investigatesCheckout: _, ...instance }) => instance),
          ),
      };
      const { registry } = yield* makeProviderInstanceRegistry({
        drivers: [readerDriver, writerDriver],
        configMap: {
          [reader]: { driver: OpenCodeDriver.driverKind, enabled: false, config: makeOpenCodeConfig({}) },
          [writer]: {
            driver: writerDriver.driverKind,
            enabled: false,
            config: makeOpenCodeConfig({}),
          },
        },
      });
      const readerSnapshot = yield* (yield* registry.getInstance(reader))!.snapshot.getSnapshot;
      const writerSnapshot = yield* (yield* registry.getInstance(writer))!.snapshot.getSnapshot;
      expect(readerSnapshot.investigatesCheckout).toBe(true);
      expect(writerSnapshot.investigatesCheckout).toBe(false);
    }).pipe(Effect.provide(layerTest)),
  );

  const drainCases = ["last session", "removal", "failed swap", "access change"];
  it.effect.each(drainCases)("drains old catalogs on %s", (reason) =>
    Effect.gen(function* () {
      const instanceId = ProviderInstanceId.make("account-a");
      let failCreate = false;
      const driver: typeof OpenCodeDriver = {
        ...OpenCodeDriver,
        create: (input) => {
          if (failCreate) {
            return Effect.fail(
              new ProviderDriverError({
                driver: OpenCodeDriver.driverKind,
                instanceId,
                detail: "failed swap",
              }),
            );
          }
          return OpenCodeDriver.create(input).pipe(
            Effect.map((instance) => ({
              ...instance,
              orchestrationAdapter: {
                ...instance.orchestrationAdapter,
                openSession: () => Effect.never,
              },
            })),
          );
        },
      };
      const entry = {
        driver: driver.driverKind,
        enabled: false,
        ...(reason !== "last session" && { config: { customModels: ["old"] } }),
      };
      const { registry, mutator } = yield* makeProviderInstanceRegistry({
        drivers: [driver],
        configMap: {},
      });
      yield* mutator.reconcile({ [instanceId]: entry });
      const first = (yield* registry.getInstance(instanceId))!.orchestrationAdapter;
      const ended = yield* first.retired!.pipe(Effect.forkChild({ startImmediately: true }));
      const open = (id: string) =>
        first
          .openSession({
            threadId: ThreadId.make(id),
            providerSessionId: ProviderSessionId.make(id),
            modelSelection: { instanceId, model: "old" },
            runtimePolicy: { runtimeMode: "full-access", interactionMode: "default", cwd: null },
          })
          .pipe(Effect.scoped);
      const a = yield* open("a").pipe(Effect.forkChild({ startImmediately: true }));
      const b = yield* open("b").pipe(Effect.forkChild({ startImmediately: true }));
      const next = { ...entry, config: { customModels: ["new"] } };
      if (reason === "failed swap") {
        failCreate = true;
        yield* mutator.reconcile({ [instanceId]: next });
        expect(yield* registry.getInstance(instanceId)).toBeUndefined();
        failCreate = false;
      }
      yield* mutator.reconcile({ [instanceId]: next });
      expect((yield* registry.getInstance(instanceId))!.orchestrationAdapter).not.toBe(first);
      yield* first.superseded!;
      yield* Fiber.interrupt(a);
      expect(ended.pollUnsafe()).toBeUndefined();
      expect(yield* Effect.flip(open("stale"))).toMatchObject({
        _tag: "ProviderAdapterOpenSessionError",
        providerSessionId: "stale",
      });
      if (reason === "removal") yield* mutator.reconcile({});
      else if (reason === "access change") {
        yield* mutator.reconcile({ [instanceId]: { ...next, usageAccess: "allowed" } });
      } else yield* Fiber.interrupt(b);
      yield* Fiber.join(ended);
    }).pipe(Effect.provide(layerTest)),
  );

  it.effect("retires the adapter only when a runtime setting changes", () =>
    Effect.gen(function* () {
      const instanceId = ProviderInstanceId.make("account-a");
      const entry = {
        driver: OpenCodeDriver.driverKind,
        enabled: false,
        displayName: "Account A",
        config: makeOpenCodeConfig({}),
      };
      const { registry, mutator } = yield* makeProviderInstanceRegistry({
        drivers: [OpenCodeDriver],
        configMap: { [instanceId]: entry },
      });
      const retired = (yield* registry.getInstance(instanceId))!.orchestrationAdapter.retired!;
      const retiredFiber = yield* retired.pipe(Effect.forkChild({ startImmediately: true }));

      yield* mutator.reconcile({ [instanceId]: { ...entry, displayName: "Renamed" } });
      expect(retiredFiber.pollUnsafe()).toBeUndefined();

      yield* mutator.reconcile({
        [instanceId]: { ...entry, config: makeOpenCodeConfig({ customModels: ["next"] }) },
      });
      yield* Fiber.join(retiredFiber);
    }).pipe(Effect.provide(layerTest)),
  );

  it.effect("lists a blocked driver's instances as unavailable without running them", () =>
    Effect.gen(function* () {
      const instanceId = ProviderInstanceId.make("opencode");
      const reason = "Example Corp's policy does not allow the OpenCode provider.";
      const { registry } = yield* makeProviderInstanceRegistry({
        drivers: [OpenCodeDriver],
        configMap: { [instanceId]: { driver: ProviderDriverKind.make("opencode") } },
        blockedReason: (driver) => (driver === "opencode" ? reason : undefined),
      });

      expect(yield* registry.getInstance(instanceId)).toBeUndefined();
      const [unavailable] = yield* registry.listUnavailable;
      expect(unavailable?.instanceId).toBe(instanceId);
      expect(unavailable?.availability).toBe("unavailable");
      expect(unavailable?.unavailableReason).toBe(reason);
    }).pipe(Effect.provide(layerTest)),
  );

  it.effect(
    "shadows instances whose driver is not registered in this build without failing boot",
    () =>
      Effect.gen(function* () {
        const opencodeId = ProviderInstanceId.make("opencode_main");
        const ghostId = ProviderInstanceId.make("ghost_main");

        const configMap = Schema.decodeUnknownSync(SettingsSchema)({providerInstances:{
          [opencodeId]: {
            driver: ProviderDriverKind.make("opencode"),
            enabled: false,
            config: makeOpenCodeConfig({}),
          },
          [ghostId]: {
            driver: ProviderDriverKind.make("codex"),
            displayName: "Previous account",
            enabled: false,
            config: { arbitrary: "payload", preserved: true },
          },
        }}).providerInstances;

        const { registry } = yield* makeProviderInstanceRegistry<OpenCodeDriverEnv>({
          drivers: [OpenCodeDriver],
          configMap,
        });

        const instances = yield* registry.listInstances;
        expect(instances).toHaveLength(1);
        expect(instances[0]!.instanceId).toBe(opencodeId);

        const unavailable = yield* registry.listUnavailable;
        expect(unavailable).toHaveLength(1);
        const ghost = unavailable[0]!;
        expect(ghost.instanceId).toBe(ghostId);
        expect(ghost.driver).toBe("codex");
        expect(ghost.availability).toBe("unavailable");
        expect(ghost.unavailableReason).toMatch(/codex/);
      }).pipe(Effect.provide(layerTest)),
  );
});
