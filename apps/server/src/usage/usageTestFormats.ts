import type { UsageProviderKind } from "@t3tools/contracts";
import type { TranscriptUsageFormat, UsageRecord } from "@t3tools/provider-core/server/usage";
import * as Schema from "effect/Schema";

const State = Schema.Struct({
  model: Schema.String,
  session: Schema.String,
  last: Schema.String,
  malformed: Schema.Array(Schema.Number),
});
type State = { -readonly [K in keyof typeof State.Type]: (typeof State.Type)[K] };
const initial = (): State => ({ model: "", session: "", last: "", malformed: [] });
const parseProjected = (value: unknown, context: unknown): UsageRecord[] => {
  const state = (context ?? initial()) as State;
  const entry = value as {
    type?: string;
    timestamp: string;
    requestId?: string;
    sessionId?: string;
    message?: { id: string; model: string; usage?: Record<string, number> };
    payload?: { id?: string; model?: string; info?: { last_token_usage?: Record<string, number> } };
  };
  if (!entry) return [];
  const payload = entry.payload;
  if (payload?.id) state.session = payload.id;
  if (payload?.model) state.model = payload.model;
  const usage = entry.message?.usage ?? payload?.info?.last_token_usage;
  if (!usage || (state.last === entry.timestamp && payload)) return [];
  const timestampMs = Date.parse(entry.timestamp);
  if (typeof usage.output_tokens !== "number") {
    state.malformed = [...state.malformed, timestampMs];
    return [];
  }
  state.last = entry.timestamp;
  return [
    {
      provider: "opencode",
      model: entry.message?.model ?? state.model,
      sessionId: entry.sessionId ?? state.session,
      timestampMs,
      totals: {
        uncachedInputTokens: usage.input_tokens ?? 0,
        outputTokens: usage.output_tokens,
        cachedInputTokens: usage.cache_read_input_tokens ?? 0,
        cacheCreationTokens: usage.cache_creation_input_tokens ?? 0,
        reasoningTokens:
          (usage.output_tokens_details as unknown as { thinking_tokens: number } | undefined)
            ?.thinking_tokens ?? 0,
      },
      dedupeKey: entry.message ? `${entry.message.id}:${entry.requestId}` : null,
    },
  ];
};
const format: TranscriptUsageFormat<unknown> = {
  usageMarkers: ['"usage"', '"token_count"', '"session_meta"', '"turn_context"'],
  selectFields: {
    type: true,
    timestamp: true,
    sessionId: true,
    requestId: true,
    message: { id: true, model: true, usage: true },
    payload: true,
  },
  parseProjected,
  parseLine(line, state) {
    try {
      return parseProjected(JSON.parse(line), state);
    } catch {
      return [];
    }
  },
};
export const TEST_FORMATS = {
  simple: {
    ...format,
    parseProjected: (value: unknown, state: unknown) =>
      parseProjected(value, state).map((r) => ({ ...r, provider: "claude" as const })),
    parseLine(line: string, state: unknown) {
      try {
        return this.parseProjected(JSON.parse(line), state);
      } catch {
        return [];
      }
    },
  },
  secondary: {
    ...format,
    parseLine(line, state) {
      try {
        return this.parseProjected(JSON.parse(line), state);
      } catch {
        return [];
      }
    },
    selectFields: { timestamp: true, sessionId: true, requestId: true, secondary: true },
    parseProjected: (value: unknown, state: unknown) => {
      const entry = value as { secondary?: unknown };
      return entry?.secondary
        ? parseProjected({ ...entry, message: entry.secondary }, state).map((record) => ({
            ...record,
            provider: "pi" as const,
          }))
        : [];
    },
  } satisfies TranscriptUsageFormat<unknown>,
  stateful: {
    ...format,
    state: { initial, schema: State },
    readMalformedRecords: (state: unknown) => (state as State).malformed,
  },
};
export const TEST_FORMAT_MAP = new Map<UsageProviderKind, TranscriptUsageFormat<unknown>>([
  ["opencode", format],
]);
