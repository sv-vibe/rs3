import type {
  ProviderInstanceId,
  ServerSettings,
  UsageProviderKind,
  UsageReadError,
  UsageSource,
  UsageTokenTotals,
} from "@t3tools/contracts";
import type * as Effect from "effect/Effect";

export interface UsageRecord {
  readonly provider: UsageProviderKind;
  readonly timestampMs: number;
  readonly model: string;
  readonly sessionId: string;
  readonly totals: UsageTokenTotals;
  readonly dedupeKey: string | null;
}

export const EMPTY_TOTALS: UsageTokenTotals = {
  uncachedInputTokens: 0,
  cachedInputTokens: 0,
  cacheCreationTokens: 0,
  outputTokens: 0,
  reasoningTokens: 0,
};

export function totalTokens(totals: UsageTokenTotals): number {
  // reasoningTokens is a subset of outputTokens and must not be added again.
  return (
    totals.uncachedInputTokens +
    totals.cachedInputTokens +
    totals.cacheCreationTokens +
    totals.outputTokens
  );
}

export interface ProviderUsageInstance<Config> {
  readonly instanceId: ProviderInstanceId;
  /** Undefined for invalid stored config; config-independent readers should still read history. */
  readonly config: Config | undefined;
  readonly environment: NodeJS.ProcessEnv;
  readonly configured: boolean;
}

export interface ProviderUsageScan {
  readonly dir: string;
  readonly volumeId?: string;
  readonly hostId?: string;
  readonly status?: UsageSource["status"];
  readonly message?: string;
  readonly files:
    | readonly { readonly path: string; readonly records: readonly UsageRecord[] }[]
    | null;
  readonly refreshing?: true;
}

export interface ProviderUsageScanInput<Config> {
  readonly instances: ReadonlyArray<ProviderUsageInstance<Config>>;
  readonly settings: ServerSettings;
  readonly windowStartMs: number;
  readonly retentionCutoffMs: number;
  readonly awaitRefresh: boolean;
  /** Answer from loaded cache without walking disk or querying databases when available. */
  readonly fromMemory?: boolean;
  /** Reuse a completed scan covering `windowStartMs` if finished within this many milliseconds. */
  readonly maxStaleMs?: number;
  /** Server state directory where scan readers may persist their own incremental caches. */
  readonly stateDir?: string;
}

export interface ProviderUsageReader<Config, R> {
  readonly kind: "scan";
  readonly provider: UsageProviderKind;
  /** Fails only when the whole usage read cannot go on; an unreadable source is a status. */
  readonly scan: (
    input: ProviderUsageScanInput<Config>,
  ) => Effect.Effect<ReadonlyArray<ProviderUsageScan>, UsageReadError, R>;
  /** Flushes any debounced disk cache associated with this scan reader. */
  readonly awaitPersisted?: (stateDir: string) => Effect.Effect<void, never, R>;
}
