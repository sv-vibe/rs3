import {
  type OrchestrationV2RuntimeRequest,
  type ProviderApprovalDecision,
  type ProviderDriverKind,
  type ProviderUserInputAnswers,
} from "@t3tools/contracts";
import * as ProviderAdapter from "@t3tools/provider-core/server/ProviderAdapter";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Scope from "effect/Scope";

import * as AdapterHarness from "./adapterHarness.ts";

export interface ContractContext {
  /** Workspace directory for the test (a real temp dir, or a symlinked dir in the symlink test). */
  readonly cwd: string;
  readonly model: string;
}

export interface ContractFixture {
  readonly adapter: ProviderAdapter.ProviderAdapter["Service"];
  readonly openOptions?: AdapterHarness.OpenHarnessOptions;
  /** Optional prompt override (defaults to `"Hello"`). */
  readonly prompt?: string;
  /** Optional second prompt override for `multiTurn`. */
  readonly secondPrompt?: string;
  /** Optional post-turn assertion hook (e.g. verify script completeness or outbound wire calls). */
  readonly verify?: (harness: AdapterHarness.AdapterHarness) => Effect.Effect<void>;
}

export interface InterruptibleFixture extends ContractFixture {
  /** Resolves once the provider runtime has registered the active turn and is ready to be stopped. */
  readonly awaitTurnStarted?: Effect.Effect<void>;
  /** Optional hook called right after `turn.interrupt()` (e.g. if a scripted fake waits to emit cancelled). */
  readonly afterInterrupt?: Effect.Effect<void>;
}

export interface RuntimeRequestFixture extends ContractFixture {
  /** Response to send when the pending runtime request arrives. Defaults to `{ decision: "accept" }`. */
  readonly responseFor?: (request: OrchestrationV2RuntimeRequest) => {
    readonly decision?: ProviderApprovalDecision;
    readonly feedback?: string;
    readonly answers?: ProviderUserInputAnswers;
  };
  /** Optional assertion run after the turn settles to verify the provider received the exact response. */
  readonly assertResponse?: (request: OrchestrationV2RuntimeRequest) => Effect.Effect<void>;
}

export interface CrashFixture extends ContractFixture {
  /** Resolves once the turn is active and ready for the transport to fail. */
  readonly awaitTurnStarted?: Effect.Effect<void>;
  /** Triggers the mid-turn transport crash / EOF. */
  readonly triggerCrash: Effect.Effect<void>;
}

export interface HungOpenFixture {
  readonly adapter: ProviderAdapter.ProviderAdapter["Service"];
  readonly openOptions?: AdapterHarness.OpenHarnessOptions;
  /** Which lifecycle step triggers the handshake (defaults to `"openSession"`). */
  readonly phase?: "openSession" | "ensureThread";
  /** Resolves once the handshake is suspended inside the hung request. */
  readonly awaitHanging?: Effect.Effect<void>;
  /** Virtual clock duration to advance so the adapter's handshake timeout fires. */
  readonly timeoutAdvance: Duration.Input;
}

export interface SteerFixture extends ContractFixture {
  /** Resolves once the turn is active and ready to receive a steer. */
  readonly awaitTurnStarted?: Effect.Effect<void>;
  readonly steerText?: string;
  /** Optional hook invoked after `turn.steer(...)` to complete the turn if needed. */
  readonly afterSteer?: Effect.Effect<void>;
}

export type ContractScenario<Fixture, R, E = never> =
  | ((
      ctx: ContractContext,
    ) => Effect.Effect<Fixture, E, R | AdapterHarness.TestServices | Scope.Scope>)
  | { readonly unsupported: string };

export interface AdapterContractDriver<R = never, E = never, LE = never> {
  readonly driver: ProviderDriverKind;
  readonly defaultModel: string;
  /**
   * Optional extra services required by this adapter beyond `AdapterHarness.testLayer()`
   * (automatically merged with `AdapterHarness.testLayer()`).
   */
  readonly layer?: Layer.Layer<R, LE, AdapterHarness.TestServices>;
  /** Use `it.live` instead of `it.effect` when the driver spawns real subprocesses needing wall clock. */
  readonly liveClock?: boolean;
  /** Run `basicTurn` against a symlinked workspace directory (default `true`). */
  readonly symlinkedWorkspace?: boolean;
  /** Open session + basic single-turn completion. */
  readonly basicTurn: (
    ctx: ContractContext,
  ) => Effect.Effect<ContractFixture, E, R | AdapterHarness.TestServices | Scope.Scope>;
  /** Two sequential turns on one thread. */
  readonly multiTurn: (
    ctx: ContractContext,
  ) => Effect.Effect<ContractFixture, E, R | AdapterHarness.TestServices | Scope.Scope>;
  /** Idle session used for capabilities, metadata, and unsupported-operation rejection checks. */
  readonly idle: (
    ctx: ContractContext,
  ) => Effect.Effect<ContractFixture, E, R | AdapterHarness.TestServices | Scope.Scope>;
  /** Active turn interrupted via `interruptTurn` (also exercises active-turn scope teardown). */
  readonly interruptTurn: ContractScenario<InterruptibleFixture, R, E>;
  /** Runtime approval / user-input request round-trip. */
  readonly runtimeRequest: ContractScenario<RuntimeRequestFixture, R, E>;
  /** Provider turn failure -> `turn.terminal` with `status: "failed"` and non-null `failure`. */
  readonly turnFailure: ContractScenario<ContractFixture, R, E>;
  /** Quota / rate-limit failure -> `turn.terminal` with `failure.class === "usage_limit"`. */
  readonly usageLimitFailure: ContractScenario<ContractFixture, R, E>;
  /** Underlying transport/process dies mid-turn -> settles cleanly without hanging. */
  readonly transportCrashMidTurn: ContractScenario<CrashFixture, R, E>;
  /** Hung handshake during `openSession` -> fails with `ProviderAdapterOpenSessionError` under `TestClock`. */
  readonly hungOpen: ContractScenario<HungOpenFixture, R, E>;
  /** Optional live steering test when the driver supports steering. */
  readonly steerTurn?: ContractScenario<SteerFixture, R, E>;
  /** Optional native thread fork test when the driver supports `canForkThread`. */
  readonly forkThread?: ContractScenario<ContractFixture, R, E>;
  /** Optional native thread rollback test when the driver supports `canRollbackThread`. */
  readonly rollbackThread?: ContractScenario<ContractFixture, R, E>;
}
