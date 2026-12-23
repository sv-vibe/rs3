import {
  PROVIDER_DISPLAY_NAMES,
  providerInstanceConfigEnabledFlag,
  ProviderInstanceId,
  type ProviderInstanceConfig,
  type ProviderInstanceConfigMap,
  type ProviderDriverKind,
  secretReferencesInSettings,
  type ServerProvider,
} from "@t3tools/contracts";
import * as Context from "effect/Context";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Equal from "effect/Equal";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as PubSub from "effect/PubSub";
import * as Ref from "effect/Ref";
import * as Schema from "effect/Schema";
import * as Scope from "effect/Scope";
import * as Semaphore from "effect/Semaphore";
import * as Stream from "effect/Stream";


import { buildUnavailableProviderSnapshot } from "./unavailableProviderSnapshot.ts";
import * as ProviderInstanceRegistryMutator from "./ProviderInstanceRegistryMutator.ts";
import type { AnyProviderDriver, ProviderInstance } from "@t3tools/provider-core/server/driver";
import { ProviderAdapterOpenSessionError } from "@t3tools/provider-core/server/ProviderAdapter";

export class ProviderInstanceRegistry extends Context.Service<
  ProviderInstanceRegistry,
  {
    readonly getInstance: (
      instanceId: ProviderInstanceId,
    ) => Effect.Effect<ProviderInstance | undefined>;
    readonly listInstances: Effect.Effect<ReadonlyArray<ProviderInstance>>;
    readonly listUnavailable: Effect.Effect<ReadonlyArray<ServerProvider>>;
    /** streamChanges subscribes on consumption; use subscribeChanges before forking to avoid missing the next publish. */
    readonly streamChanges: Stream.Stream<void>;
    readonly subscribeChanges: Effect.Effect<PubSub.Subscription<void>, never, Scope.Scope>;
  }
>()("t3/provider/ProviderInstanceRegistry") {}

interface LiveEntry {
  readonly instance: ProviderInstance;
  readonly scope: Scope.Closeable;
  readonly entry: ProviderInstanceConfig;
  readonly drain: (onClosed: () => void) => Effect.Effect<boolean>;
  readonly setPresentation: (entry: ProviderInstanceConfig) => void;
}

interface RegistryState {
  readonly entries: Ref.Ref<ReadonlyMap<ProviderInstanceId, LiveEntry>>;
  readonly unavailable: Ref.Ref<ReadonlyMap<ProviderInstanceId, ServerProvider>>;
  readonly changes: PubSub.PubSub<void>;
}

const entryEqual = (a: ProviderInstanceConfig, b: ProviderInstanceConfig): boolean =>
  Equal.equals(a, b);

const withoutPresentation = ({
  displayName: _displayName,
  accentColor: _accentColor,
  usageAccess: _usageAccess,
  ...runtime
}: ProviderInstanceConfig) => runtime;

// Labels and the usage access grant must not stop the instance's sessions; drivers read the grant live.
const runtimeEqual = (a: ProviderInstanceConfig, b: ProviderInstanceConfig): boolean =>
  Equal.equals(withoutPresentation(a), withoutPresentation(b));

// Only a catalog edit can leave an old provider alive. Never delay a credential,
// permission, executable, environment, disable or removal change.
function catalogOnly(a: ProviderInstanceConfig, b: ProviderInstanceConfig): boolean {
  const omitModels = (config: unknown) => {
    // The first custom model turns an implicit default instance into an explicit config.
    if (config == null) return {};
    if (typeof config !== "object" || Array.isArray(config)) return config;
    const { customModels: _models, ...rest } = config as Record<string, unknown>;
    return rest;
  };
  return (
    a.usageAccess === b.usageAccess &&
    runtimeEqual({ ...a, config: omitModels(a.config) }, { ...b, config: omitModels(b.config) })
  );
}

// Drivers stamp the presentation they were created with into every snapshot, so a renamed
// instance kept live restamps what it reports. Clients learn `investigatesCheckout` here too.
const withLivePresentation = (
  instance: ProviderInstance,
  created: ProviderInstanceConfig,
  defaultSnapshotDisplayName: string | undefined,
) => {
  let current = created;
  const restamp = <S extends ServerProvider>(snapshot: S): S => {
    const next: { -readonly [K in keyof S]: S[K] } = {
      ...snapshot,
      investigatesCheckout: instance.investigatesCheckout === true,
    };
    for (const key of ["displayName", "accentColor"] as const) {
      const value = current[key];
      if (value === created[key]) continue;
      const stamped = value || (key === "displayName" ? defaultSnapshotDisplayName : undefined);
      if (stamped) next[key] = stamped;
      else delete next[key];
    }
    return next;
  };
  const { snapshot, snapshotForCwd } = instance;
  const wrapped: ProviderInstance = {
    ...instance,
    get displayName() {
      return current.displayName;
    },
    get accentColor() {
      return current.accentColor;
    },
    snapshot: {
      ...snapshot,
      getSnapshot: Effect.suspend(() => snapshot.getSnapshot).pipe(Effect.map(restamp)),
      refresh: Effect.suspend(() => snapshot.refresh).pipe(Effect.map(restamp)),
      streamChanges: Stream.suspend(() => snapshot.streamChanges).pipe(Stream.map(restamp)),
    },
    ...(snapshotForCwd
      ? { snapshotForCwd: (cwd: string) => snapshotForCwd(cwd).pipe(Effect.map(restamp)) }
      : {}),
  };
  const setPresentation = (entry: ProviderInstanceConfig) => {
    current = entry;
  };
  return { instance: wrapped, setPresentation };
};

/** Conflicting saved flags must preserve any explicit disable. */
const resolveEntryEnabled = (entry: ProviderInstanceConfig, typedConfig: unknown): boolean => {
  const rawConfigEnabled = providerInstanceConfigEnabledFlag(entry.config);
  if (entry.enabled === false || rawConfigEnabled === false) {
    return false;
  }
  return entry.enabled ?? providerInstanceConfigEnabledFlag(typedConfig) ?? true;
};

type BlockedReason = (driver: ProviderDriverKind) => string | undefined;

const buildEntry = Effect.fn("ProviderInstanceRegistry.buildEntry")(function* <R>(input: {
  readonly driversById: ReadonlyMap<ProviderDriverKind, AnyProviderDriver<R>>;
  readonly blockedReason: BlockedReason;
  readonly parentScope: Scope.Scope;
  readonly instanceId: ProviderInstanceId;
  readonly rawInstanceId: string;
  readonly entry: ProviderInstanceConfig;
}): Effect.fn.Return<
  | { readonly kind: "live"; readonly live: LiveEntry }
  | {
      readonly kind: "unavailable";
      readonly snapshot: ServerProvider;
    },
  never,
  R
> {
  const {
    driversById,
    parentScope,
    instanceId,
    rawInstanceId,
    entry,
  } = input;
  const blocked = input.blockedReason(entry.driver);
  if (blocked !== undefined) {
    return {
      kind: "unavailable" as const,
      snapshot: yield* buildUnavailableProviderSnapshot({
        driverKind: entry.driver,
        instanceId,
        displayName: entry.displayName,
        accentColor: entry.accentColor,
        reason: blocked,
      }),
    };
  }
  const driver = driversById.get(entry.driver);
  if (!driver) {
    return {
      kind: "unavailable" as const,
      snapshot: yield* buildUnavailableProviderSnapshot({
        driverKind: entry.driver,
        instanceId,
        displayName: entry.displayName ?? PROVIDER_DISPLAY_NAMES[entry.driver],
        accentColor: entry.accentColor,
        reason: `Driver '${entry.driver}' is not registered in this build.`,
      }),
    };
  }

  const decoder = Schema.decodeUnknownEffect(driver.configSchema);
  const decodeResult = yield* decoder(entry.config ?? driver.defaultConfig()).pipe(Effect.result);
  if (decodeResult._tag === "Failure") {
    const issue = decodeResult.failure;
    const detail = issue.message ?? String(issue);
    yield* Effect.logError("Failed to decode provider instance config", {
      instanceId: rawInstanceId,
      driver: entry.driver,
      detail,
    });
    return {
      kind: "unavailable" as const,
      snapshot: yield* buildUnavailableProviderSnapshot({
        driverKind: entry.driver,
        instanceId,
        displayName: entry.displayName,
        accentColor: entry.accentColor,
        reason: `Invalid config for instance '${rawInstanceId}': ${detail}`,
      }),
    };
  }

  const typedConfig = decodeResult.success;
  const enabled = resolveEntryEnabled(entry, typedConfig);
  const environment = (entry.environment ?? []).flatMap((variable) =>
    typeof variable.value === "string" ? [{ ...variable, value: variable.value }] : [],
  );
  if (enabled && (
    environment.length !== (entry.environment?.length ?? 0) ||
    secretReferencesInSettings(driver.configSchema, entry.config).length > 0
  )) {
    return {
      kind: "unavailable" as const,
      snapshot: yield* buildUnavailableProviderSnapshot({
        driverKind: entry.driver,
        instanceId,
        displayName: entry.displayName,
        accentColor: entry.accentColor,
        reason: "Replace the saved credential reference with a credential to start this instance.",
      }),
    };
  }

  const childScope = yield* Scope.fork(parentScope);
  let usageAccess = entry.usageAccess === "allowed";

  const createResult = yield* driver
    .create({
      instanceId,
      displayName: entry.displayName,
      accentColor: entry.accentColor,
      environment,
      enabled,
      usageAccess: Effect.sync(() => usageAccess),
      config: typedConfig,
    })
    .pipe(Effect.provideService(Scope.Scope, childScope), Effect.result);
  if (createResult._tag === "Failure") {
    yield* Effect.logError("Failed to create provider instance", {
      instanceId: rawInstanceId,
      driver: entry.driver,
      detail: createResult.failure.detail,
    });
    yield* Scope.close(childScope, Exit.void).pipe(Effect.ignore);
    return {
      kind: "unavailable" as const,
      snapshot: yield* buildUnavailableProviderSnapshot({
        driverKind: entry.driver,
        instanceId,
        displayName: entry.displayName,
        accentColor: entry.accentColor,
        reason: `Driver '${entry.driver}' failed to create instance: ${createResult.failure.detail}`,
      }),
    };
  }

  // Added after the driver's finalizers so it runs first: sessions learn of teardown before
  // their processes are stopped.
  const retired = yield* Deferred.make<void>();
  yield* Scope.addFinalizer(childScope, Deferred.done(retired, Exit.void));
  const created = createResult.success;
  const superseded = yield* Deferred.make<void>();
  let sessions = 0;
  let onDrained: (() => void) | undefined;
  const lease = Effect.acquireRelease(
    Effect.sync(() => {
      if (onDrained) return false;
      sessions++;
      return true;
    }),
    (acquired) =>
      Effect.suspend(() => {
        if (!acquired) return Effect.void;
        sessions--;
        if (sessions !== 0 || !onDrained) return Effect.void;
        onDrained();
        return Scope.close(childScope, Exit.void);
      }),
  );
  const { instance, setPresentation } = withLivePresentation(
    {
      ...created,
      orchestrationAdapter: {
        ...created.orchestrationAdapter,
        retired: Deferred.await(retired),
        superseded: Deferred.await(superseded),
        openSession: Effect.fn("ProviderInstanceRegistry.openSession")(function* (
          input: Parameters<typeof created.orchestrationAdapter.openSession>[0],
        ) {
          if (!(yield* lease) || (yield* Deferred.isDone(retired))) {
            return yield* new ProviderAdapterOpenSessionError({
              driver: entry.driver,
              providerSessionId: input.providerSessionId,
              cause: "Provider configuration changed before session start.",
            });
          }
          return yield* created.orchestrationAdapter.openSession(input);
        }),
      },
    },
    entry,
    driver.metadata.snapshotOmitsDisplayName ? undefined : driver.metadata.displayName,
  );
  const setLiveEntry = (next: ProviderInstanceConfig) => {
    setPresentation(next);
    usageAccess = next.usageAccess === "allowed";
  };
  return {
    kind: "live" as const,
    live: {
      instance,
      scope: childScope,
      entry,
      setPresentation: setLiveEntry,
      drain: (onClosed) =>
        Effect.suspend(() => {
          onDrained = onClosed;
          return Deferred.succeed(superseded, undefined).pipe(Effect.as(sessions !== 0));
        }),
    },
  };
});

const makeReconcile = <R>(input: {
  readonly state: RegistryState;
  readonly driversById: ReadonlyMap<ProviderDriverKind, AnyProviderDriver<R>>;
  readonly blockedReason: BlockedReason;
  readonly parentScope: Scope.Scope;
}): ((
  configMap: ProviderInstanceConfigMap,
  rebuild?: ReadonlySet<ProviderInstanceId>,
) => Effect.Effect<void, never, R>) => {
  const { state, driversById, blockedReason, parentScope } = input;
  const draining = new Set<LiveEntry>();
  return (configMap, rebuild = new Set()) =>
    Effect.gen(function* () {
      const previousEntries = yield* Ref.get(state.entries);
      const previousUnavailable = yield* Ref.get(state.unavailable);
      const nextRaw = Object.entries(configMap);
      const nextKeys = new Set<ProviderInstanceId>(
        nextRaw.map(([raw]) => ProviderInstanceId.make(raw)),
      );

      // A failed replacement has no current entry. Compare each lease against its own config.
      for (const live of draining) {
        const id = live.instance.instanceId;
        const next = configMap[id];
        if (next && !rebuild.has(id) && catalogOnly(live.entry, next)) continue;
        draining.delete(live);
        yield* Scope.close(live.scope, Exit.void);
      }

      // New sessions see the replacement while open sessions finish on the old catalog.
      const removedIds: Array<ProviderInstanceId> = [];
      const replacedIds = new Set<ProviderInstanceId>();
      const catalogChanges = new Map<ProviderInstanceId, LiveEntry>();
      for (const [instanceId, live] of previousEntries) {
        if (!nextKeys.has(instanceId)) {
          removedIds.push(instanceId);
          continue;
        }
        const nextEntry = configMap[instanceId];
        if (
          rebuild.has(instanceId) ||
          (nextEntry !== undefined && !runtimeEqual(live.entry, nextEntry))
        ) {
          replacedIds.add(instanceId);
          if (nextEntry && !rebuild.has(instanceId) && catalogOnly(live.entry, nextEntry)) {
            catalogChanges.set(instanceId, live);
          }
        }
      }
      // Keep the published catalog available until its replacement is ready.
      const retiredIds = [...removedIds, ...replacedIds].filter((id) => !catalogChanges.has(id));
      if (retiredIds.length > 0) {
        const remaining = new Map(previousEntries);
        for (const id of retiredIds) remaining.delete(id);
        yield* Ref.set(state.entries, remaining);
      }
      for (const id of retiredIds) {
        const live = previousEntries.get(id);
        if (live) {
          yield* Scope.close(live.scope, Exit.void).pipe(Effect.ignore);
        }
      }

      const builtEntries = new Map<ProviderInstanceId, LiveEntry>();
      const builtUnavailable = new Map<ProviderInstanceId, ServerProvider>();
      let orderChanged = false;
      let presentationChanged = false;
      const previousOrder = [...previousEntries.keys()];
      const nextOrder: Array<ProviderInstanceId> = [];

      for (const [rawInstanceId, entry] of nextRaw) {
        const instanceId = ProviderInstanceId.make(rawInstanceId);
        nextOrder.push(instanceId);

        const existing = previousEntries.get(instanceId);
        if (existing !== undefined && !replacedIds.has(instanceId)) {
          if (entryEqual(existing.entry, entry)) {
            builtEntries.set(instanceId, existing);
          } else {
            existing.setPresentation(entry);
            builtEntries.set(instanceId, { ...existing, entry });
            presentationChanged = true;
            if (existing.entry.usageAccess !== entry.usageAccess) {
              const { snapshot } = existing.instance;
              // The user changed access, so read now instead of waiting out a provider's interval.
              yield* (snapshot.refreshUsage?.({ fresh: true }) ?? snapshot.refresh).pipe(
                Effect.ignore,
                Effect.forkIn(existing.scope),
              );
            }
          }
          continue;
        }
        const result = yield* buildEntry({
          driversById,
          blockedReason,
          parentScope,
          instanceId,
          rawInstanceId,
          entry,
        });
        if (result.kind === "live") {
          builtEntries.set(instanceId, result.live);
        } else {
          builtUnavailable.set(instanceId, result.snapshot);
        }
      }

      if (previousOrder.length === nextOrder.length) {
        for (let i = 0; i < previousOrder.length; i++) {
          if (previousOrder[i] !== nextOrder[i]) {
            orderChanged = true;
            break;
          }
        }
      } else {
        orderChanged = true;
      }

      const entriesChanged =
        presentationChanged ||
        orderChanged ||
        removedIds.length > 0 ||
        replacedIds.size > 0 ||
        builtEntries.size !== previousEntries.size;
      const unavailableChanged =
        builtUnavailable.size !== previousUnavailable.size ||
        [...builtUnavailable].some(([id, snapshot]) => {
          const prev = previousUnavailable.get(id);
          return prev === undefined || !Equal.equals(prev, snapshot);
        }) ||
        [...previousUnavailable].some(([id]) => !builtUnavailable.has(id));

      yield* Effect.gen(function* () {
        yield* Ref.set(state.entries, builtEntries);
        // Stop admission on every old adapter before waiting for any driver's finalizers.
        const closing: Array<Scope.Closeable> = [];
        for (const live of catalogChanges.values()) {
          if (yield* live.drain(() => draining.delete(live))) draining.add(live);
          else closing.push(live.scope);
        }
        for (const scope of closing) yield* Scope.close(scope, Exit.void);
      }).pipe(Effect.uninterruptible);
      yield* Ref.set(state.unavailable, builtUnavailable);

      if (entriesChanged || unavailableChanged) {
        yield* PubSub.publish(state.changes, undefined);
      }
    });
};

export const makeProviderInstanceRegistry = Effect.fn(
  "ProviderInstanceRegistry.makeProviderInstanceRegistry",
)(function* <R>(input: {
  readonly drivers: ReadonlyArray<AnyProviderDriver<R>>;
  readonly configMap: ProviderInstanceConfigMap;
  /** A reason to show instead of running a driver, such as an administrator's policy. */
  readonly blockedReason?: BlockedReason | undefined;
}): Effect.fn.Return<
  {
    readonly registry: ProviderInstanceRegistry["Service"];
    readonly mutator: ProviderInstanceRegistryMutator.ProviderInstanceRegistryMutatorShape;
  },
  never,
  R | Scope.Scope
> {
  const driversById = new Map<ProviderDriverKind, AnyProviderDriver<R>>(
    input.drivers.map((driver) => [driver.driverKind, driver]),
  );

  // Capture the enclosing scope so per-instance child scopes can be
  // attached to it at `reconcile` time. Without this, `reconcile`
  // called later (e.g. from the hydration layer) would attach child
  // scopes to the *caller's* scope instead of the registry's.
  const parentScope = yield* Scope.Scope;

  const driverContext = yield* Effect.context<R>();

  const entries = yield* Ref.make<ReadonlyMap<ProviderInstanceId, LiveEntry>>(new Map());
  const unavailable = yield* Ref.make<ReadonlyMap<ProviderInstanceId, ServerProvider>>(new Map());
  const changes = yield* PubSub.unbounded<void>();
  yield* Effect.addFinalizer(() => PubSub.shutdown(changes));

  const state: RegistryState = { entries, unavailable, changes };
  const reconcileWithR = makeReconcile({
    state,
    driversById,
    blockedReason: input.blockedReason ?? (() => undefined),
    parentScope,
  });
  const configMapRef = yield* Ref.make(input.configMap);
  const semaphore = yield* Semaphore.make(1);
  const reconcile: ProviderInstanceRegistryMutator.ProviderInstanceRegistryMutatorShape["reconcile"] =
    (configMap) =>
      semaphore.withPermits(1)(
        Ref.set(configMapRef, configMap).pipe(
          Effect.andThen(reconcileWithR(configMap)),
          Effect.provideContext(driverContext),
        ),
      );

  const rebuild: ProviderInstanceRegistryMutator.ProviderInstanceRegistryMutatorShape["rebuild"] = (
    instanceIds,
  ) =>
    semaphore.withPermits(1)(
      Ref.get(configMapRef).pipe(
        Effect.flatMap((configMap) => reconcileWithR(configMap, new Set(instanceIds))),
        Effect.provideContext(driverContext),
      ),
    );
  yield* reconcile(input.configMap);

  const registry: ProviderInstanceRegistry["Service"] = {
    getInstance: (id) => Ref.get(entries).pipe(Effect.map((map) => map.get(id)?.instance)),
    listInstances: Ref.get(entries).pipe(
      Effect.map(
        (map) =>
          Array.from(map.values(), (live) => live.instance) as ReadonlyArray<ProviderInstance>,
      ),
    ),
    listUnavailable: Ref.get(unavailable).pipe(
      Effect.map((map) => Array.from(map.values()) as ReadonlyArray<ServerProvider>),
    ),
    get streamChanges() {
      return Stream.fromPubSub(changes);
    },
    get subscribeChanges() {
      return PubSub.subscribe(changes);
    },
  };

  const mutator: ProviderInstanceRegistryMutator.ProviderInstanceRegistryMutatorShape = {
    reconcile,
    rebuild,
  };

  return { registry, mutator };
});

export const layerEmpty: Layer.Layer<ProviderInstanceRegistry> = Layer.effect(
  ProviderInstanceRegistry,
  Effect.map(PubSub.unbounded<void>(), (changes) =>
    ProviderInstanceRegistry.of({
      getInstance: Effect.fn("ProviderInstanceRegistry.getInstance")(() => Effect.undefined),
      listInstances: Effect.succeed([]),
      listUnavailable: Effect.succeed([]),
      streamChanges: Stream.fromPubSub(changes),
      subscribeChanges: PubSub.subscribe(changes),
    }),
  ),
);

export const layer = <R>(input: {
  readonly drivers: ReadonlyArray<AnyProviderDriver<R>>;
  readonly configMap: ProviderInstanceConfigMap;
  readonly blockedReason?: BlockedReason | undefined;
}): Layer.Layer<
  ProviderInstanceRegistry | ProviderInstanceRegistryMutator.ProviderInstanceRegistryMutator,
  never,
  R
> =>
  Layer.effectContext(
    makeProviderInstanceRegistry(input).pipe(
      Effect.map(({ registry, mutator }) =>
        Context.make(ProviderInstanceRegistry, registry).pipe(
          Context.add(ProviderInstanceRegistryMutator.ProviderInstanceRegistryMutator, mutator),
        ),
      ),
    ),
  ) as Layer.Layer<
    ProviderInstanceRegistry | ProviderInstanceRegistryMutator.ProviderInstanceRegistryMutator,
    never,
    R
  >;
