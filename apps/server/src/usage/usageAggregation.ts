// oxlint-disable effecttsgo/global-date -- pure aggregation that formats record timestamps with Date and Intl; it never reads the current time
import type {
  UsageBucket,
  UsageDay,
  UsageModelFilter,
  UsageModelSelector,
  UsageResolution,
  UsageTokenTotals,
} from "@t3tools/contracts";

import { EMPTY_TOTALS, type UsageRecord } from "@t3tools/provider-core/server/usage";
import { formatUsageDay } from "@t3tools/shared/usageFormat";

function makeDayFormatter(timeZone: string): (timestampMs: number) => string | null {
  let format: Intl.DateTimeFormat;
  try {
    format = new Intl.DateTimeFormat("en-CA", {
      timeZone,
      year: "numeric",
      month: "2-digit",
      day: "2-digit",
    });
  } catch {
    format = new Intl.DateTimeFormat("en-CA", {
      timeZone: "UTC",
      year: "numeric",
      month: "2-digit",
      day: "2-digit",
    });
  }
  // Cache quarter-hour slots to avoid per-record Intl calls; fixed-offset midnight can split slots and needs exact formatting.
  // UTC midnight always aligns with whole epoch days.
  const slotMs = timeZone === "UTC" ? 24 * HOUR_MS : QUARTER_HOUR_MS;
  const days = new Map<number, string | null>();
  let wallClock: Intl.DateTimeFormat | undefined;
  const offsetAt = (timestampMs: number) => {
    wallClock ??= new Intl.DateTimeFormat("en-CA", {
      timeZone: format.resolvedOptions().timeZone,
      hourCycle: "h23",
      year: "numeric",
      month: "numeric",
      day: "numeric",
      hour: "numeric",
      minute: "numeric",
      second: "numeric",
    });
    const parts: Record<string, number> = {};
    for (const part of wallClock.formatToParts(new Date(timestampMs))) {
      parts[part.type] = Number(part.value);
    }
    const { year = NaN, month = NaN, day = NaN, hour = NaN, minute = NaN, second = NaN } = parts;
    // Callers pass whole seconds, which the wall clock reproduces exactly.
    const offsetMs = Date.UTC(year, month - 1, day, hour, minute, second) - timestampMs;
    return { year, month, day, offsetMs };
  };
  // Fills every slot of the local day containing the slot when the UTC offset is the same at the
  // day's first second, the slot and its last second. Any offset change (DST, a rollback that
  // re-enters the previous date) falls back to the exact slot check for that day.
  let unverifiedDay = { start: 0, end: 0 };
  const fillLocalDay = (slot: number): string | undefined => {
    const slotStart = slot * slotMs;
    if (unverifiedDay.start <= slotStart && slotStart < unverifiedDay.end) return undefined;
    const { year, month, day, offsetMs } = offsetAt(slotStart);
    const start = Date.UTC(year, month - 1, day) - offsetMs;
    const end = Date.UTC(year, month - 1, day + 1) - offsetMs;
    if (!(start >= -MAX_DATE_MS && end <= MAX_DATE_MS && slotStart + slotMs <= end))
      return undefined;
    if (offsetAt(start).offsetMs !== offsetMs || offsetAt(end - 1000).offsetMs !== offsetMs) {
      unverifiedDay = { start, end };
      return undefined;
    }
    const label = formatUsageDay(format, start);
    for (let s = Math.ceil(start / slotMs); (s + 1) * slotMs <= end; s++) days.set(s, label);
    return label;
  };
  return (timestampMs) => {
    if (!Number.isFinite(timestampMs) || Math.abs(timestampMs) > MAX_DATE_MS) {
      return null;
    }
    const slot = Math.floor(timestampMs / slotMs);
    let day = days.get(slot);
    if (day === undefined && slotMs === QUARTER_HOUR_MS) {
      day = fillLocalDay(slot);
    }
    if (day === undefined) {
      const first = formatUsageDay(format, Math.max(-MAX_DATE_MS, slot * slotMs));
      const last = formatUsageDay(format, Math.min(MAX_DATE_MS, (slot + 1) * slotMs - 1));
      day = first === last ? first : null;
      days.set(slot, day);
    }
    return day ?? formatUsageDay(format, timestampMs);
  };
}

const MAX_DATE_MS = 8_640_000_000_000_000;
const QUARTER_HOUR_MS = 15 * 60 * 1000;
const HOUR_MS = 60 * 60 * 1000;

interface MutableBucket {
  totals: { -readonly [K in keyof UsageTokenTotals]: number };
  records: number;
  sessions: Set<string>;
}

export interface AggregateOptions {
  readonly timeZone: string;
  readonly sinceDay: string;
  readonly untilDay: string;
  readonly modelAliases?: ReadonlyMap<string, string>;
  readonly modelFilter?: UsageModelFilter;
  readonly resolution?: UsageResolution;
  readonly sinceTimeMs?: number;
  readonly untilTimeMs?: number;
}

export function usageTimestampFilter(
  options: Pick<
    AggregateOptions,
    "timeZone" | "sinceDay" | "untilDay" | "sinceTimeMs" | "untilTimeMs"
  >,
) {
  const toDay = makeDayFormatter(options.timeZone);
  return (timestampMs: number) => {
    if (options.sinceTimeMs !== undefined && options.untilTimeMs !== undefined) {
      return timestampMs >= options.sinceTimeMs && timestampMs < options.untilTimeMs;
    }
    const day = toDay(timestampMs);
    return day !== null && day >= options.sinceDay && day <= options.untilDay;
  };
}

export function resolveModelAliases(
  aliases: Readonly<Record<string, string>>,
): ReadonlyMap<string, string> {
  const models = Object.keys(aliases);
  const memo = new Map<string, string | null>();
  for (const model of models) {
    if (memo.has(model)) continue;
    const path: string[] = [];
    let target = model;
    while (Object.hasOwn(aliases, target) && !memo.has(target)) {
      path.push(target);
      // Null marks both the active walk and paths that end in a cycle.
      memo.set(target, null);
      target = aliases[target]!;
    }
    const terminal = Object.hasOwn(aliases, target) ? (memo.get(target) ?? null) : target;
    for (const alias of path) memo.set(alias, terminal);
  }

  const resolved = new Map<string, string>();
  for (const model of models) {
    const target = memo.get(model);
    if (target !== null && target !== undefined) resolved.set(model, target);
  }
  return resolved;
}

/** Matches original IDs, so an alias cannot pull excluded usage into a kept model. */
function keepsUsageRecord(filter: UsageModelFilter | undefined, record: UsageRecord): boolean {
  if (filter === undefined) return true;
  const model = record.model.trim();
  const matches = (selector: UsageModelSelector) =>
    selector.model === model &&
    (selector.provider === undefined || selector.provider === record.provider);
  return (filter.include?.some(matches) ?? true) && !(filter.exclude?.some(matches) ?? false);
}

const selectorKey = (selector: UsageModelSelector) =>
  JSON.stringify([selector.provider ?? null, selector.model]);

const canonicalSelectors = (selectors: readonly UsageModelSelector[]) =>
  [...new Map(selectors.map((selector) => [selectorKey(selector), selector]))]
    // Code-unit order, so servers in different locales echo the same form.
    .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
    .map(([, selector]) => selector);

/** Equal filters get one form, so they share scans and clients can compare echoed filters. */
export function canonicalModelFilter(
  filter: UsageModelFilter | undefined,
): UsageModelFilter | undefined {
  if (filter === undefined) return undefined;
  const exclude = filter.exclude?.length ? canonicalSelectors(filter.exclude) : undefined;
  if (filter.include === undefined && exclude === undefined) return undefined;
  return {
    ...(filter.include === undefined ? {} : { include: canonicalSelectors(filter.include) }),
    ...(exclude === undefined ? {} : { exclude }),
  };
}

export interface PreAggregatedDayBucket {
  readonly day: UsageDay;
  readonly provider: UsageRecord["provider"];
  readonly model: string;
  readonly totals: UsageTokenTotals;
  readonly records: number;
  readonly sessionIds: readonly string[];
}

export interface PreAggregatedFileRollup {
  readonly buckets: readonly PreAggregatedDayBucket[];
  /** Distinct days of all raw records in the file, before modelFilter, for exact scannedFiles counts. */
  readonly rawDays: readonly string[];
}

export type PreAggregateOptions = Pick<
  AggregateOptions,
  "timeZone" | "modelAliases" | "modelFilter"
>;

/**
 * Pre-aggregates an isolated file's records into per-(day, provider, model) buckets independent of
 * the date window, so repeated scans across windows or unchanged historical files skip per-record work.
 */
export function preAggregateFileRecords(
  records: readonly UsageRecord[],
  options: PreAggregateOptions,
  toDay: (timestampMs: number) => string | null = makeDayFormatter(options.timeZone),
): PreAggregatedFileRollup {
  const buckets = new Map<
    string,
    {
      readonly day: UsageDay;
      readonly provider: UsageRecord["provider"];
      readonly model: string;
      readonly bucket: MutableBucket;
    }
  >();
  const rawDays = new Set<string>();
  let previous: ReturnType<typeof buckets.get>;
  for (const input of records) {
    const day = toDay(input.timestampMs);
    if (day === null) continue;
    rawDays.add(day);
    if (!keepsUsageRecord(options.modelFilter, input)) continue;
    const record = mapModel(input, options.modelAliases);
    let entry = previous;
    if (
      entry === undefined ||
      entry.day !== day ||
      entry.provider !== record.provider ||
      entry.model !== record.model
    ) {
      const key = `${day}\u0000${record.provider}\u0000${record.model}`;
      entry = buckets.get(key);
      if (entry === undefined) {
        entry = {
          day: day as UsageDay,
          provider: record.provider,
          model: record.model,
          bucket: {
            totals: { ...EMPTY_TOTALS },
            records: 0,
            sessions: new Set<string>(),
          },
        };
        buckets.set(key, entry);
      }
      previous = entry;
    }
    accumulateRecord(entry.bucket, record);
    if (record.sessionId.length > 0) entry.bucket.sessions.add(record.sessionId);
  }
  const result: PreAggregatedDayBucket[] = [];
  for (const { day, provider, model, bucket } of buckets.values()) {
    result.push({
      day,
      provider,
      model,
      totals: { ...bucket.totals },
      records: bucket.records,
      sessionIds: [...bucket.sessions],
    });
  }
  return { buckets: result, rawDays: [...rawDays] };
}

export function makeUsageDayFormatter(timeZone: string): (timestampMs: number) => string | null {
  return makeDayFormatter(timeZone);
}

function accumulateRecord(bucket: MutableBucket, record: UsageRecord): void {
  addTotals(bucket, record.totals);
  bucket.records += 1;
}

function addTotals(bucket: MutableBucket, add: UsageTokenTotals): void {
  const totals = bucket.totals;
  totals.uncachedInputTokens += add.uncachedInputTokens;
  totals.cachedInputTokens += add.cachedInputTokens;
  totals.cacheCreationTokens += add.cacheCreationTokens;
  totals.outputTokens += add.outputTokens;
  totals.reasoningTokens += add.reasoningTokens;
}

function mapModel(
  record: UsageRecord,
  aliases: ReadonlyMap<string, string> | undefined,
): UsageRecord {
  const model = aliases?.get(record.model);
  return model === undefined ? record : { ...record, model };
}

export interface AggregateResult {
  readonly buckets: readonly UsageBucket[];
}

/**
 * Partial copies share a message's key: keep each token channel's maximum, and the first copy's
 * time, model and session so it stays in its bucket.
 */
export function mergeUsageCopies(held: UsageRecord, copy: UsageRecord): UsageRecord {
  const a = held.totals;
  const b = copy.totals;
  if (
    b.uncachedInputTokens <= a.uncachedInputTokens &&
    b.cachedInputTokens <= a.cachedInputTokens &&
    b.cacheCreationTokens <= a.cacheCreationTokens &&
    b.outputTokens <= a.outputTokens &&
    b.reasoningTokens <= a.reasoningTokens
  ) {
    return held;
  }
  return {
    ...held,
    totals: {
      uncachedInputTokens: Math.max(a.uncachedInputTokens, b.uncachedInputTokens),
      cachedInputTokens: Math.max(a.cachedInputTokens, b.cachedInputTokens),
      cacheCreationTokens: Math.max(a.cacheCreationTokens, b.cacheCreationTokens),
      outputTokens: Math.max(a.outputTokens, b.outputTokens),
      reasoningTokens: Math.max(a.reasoningTokens, b.reasoningTokens),
    },
  };
}

/**
 * Grok reports each turn once, complete, so real copies are equal. A larger one is a deleted
 * transcript's pre-v17 maximum over turns that shared a prompt id, whichever source it came from.
 */
function smallestGrokCopy(held: UsageRecord, copy: UsageRecord): UsageRecord {
  const a = held.totals;
  const b = copy.totals;
  return {
    ...held,
    totals: {
      uncachedInputTokens: Math.min(a.uncachedInputTokens, b.uncachedInputTokens),
      cachedInputTokens: Math.min(a.cachedInputTokens, b.cachedInputTokens),
      cacheCreationTokens: Math.min(a.cacheCreationTokens, b.cacheCreationTokens),
      outputTokens: Math.min(a.outputTokens, b.outputTokens),
      reasoningTokens: Math.min(a.reasoningTokens, b.reasoningTokens),
    },
  };
}

interface Contribution {
  record: UsageRecord;
  /** Null when the first copy fell outside the window. */
  readonly bucket: MutableBucket | null;
}

/** Deduplicates across the whole scan; Claude copies records into resumed/forked transcripts. */
export class UsageAggregator {
  readonly #buckets = new Map<string, MutableBucket>();
  readonly #seen = new Map<string, Contribution>();
  readonly #toDay: (timestampMs: number) => string | null;
  readonly #hourlyWindow: { readonly sinceTimeMs: number; readonly untilTimeMs: number } | null;
  readonly #options: AggregateOptions;
  #lastBucket: {
    readonly day: string;
    readonly hourIndex: number;
    readonly provider: string;
    readonly model: string;
    readonly source: string;
    readonly bucket: MutableBucket;
  } | null = null;

  constructor(options: AggregateOptions) {
    this.#options = options;
    this.#toDay = makeDayFormatter(options.timeZone);
    if (options.resolution === "hour") {
      if (options.sinceTimeMs === undefined || options.untilTimeMs === undefined) {
        throw new Error("Hourly usage aggregation requires exact time bounds");
      }
      this.#hourlyWindow = {
        sinceTimeMs: options.sinceTimeMs,
        untilTimeMs: options.untilTimeMs,
      };
    } else {
      this.#hourlyWindow = null;
    }
  }

  add(input: UsageRecord, sourcePath?: string): boolean {
    if (!keepsUsageRecord(this.#options.modelFilter, input)) return false;
    const record = mapModel(input, this.#options.modelAliases);
    if (record.dedupeKey !== null) {
      const held = this.#seen.get(record.dedupeKey);
      if (held !== undefined) {
        if (held.bucket !== null) {
          held.record =
            record.provider === "grok"
              ? smallestGrokCopy(held.record, record)
              : mergeUsageCopies(held.record, record);
        }
        return false;
      }
    }

    const bucket = this.#placeInWindow(record, sourcePath ?? "");
    if (record.dedupeKey !== null) this.#seen.set(record.dedupeKey, { record, bucket });
    if (bucket === null) return false;
    // Keyed usage is counted in finish(), once all its copies are merged.
    if (record.dedupeKey === null) accumulateRecord(bucket, record);
    if (record.sessionId.length > 0) bucket.sessions.add(record.sessionId);
    return true;
  }

  addPreAggregated(entry: PreAggregatedDayBucket, sourcePath?: string): boolean {
    if (
      this.#hourlyWindow !== null ||
      entry.day < this.#options.sinceDay ||
      entry.day > this.#options.untilDay
    ) {
      return false;
    }
    const bucket = this.#bucketFor(entry.day, -1, entry.provider, entry.model, sourcePath ?? "");
    addTotals(bucket, entry.totals);
    bucket.records += entry.records;
    for (const sessionId of entry.sessionIds) bucket.sessions.add(sessionId);
    return true;
  }

  #placeInWindow(record: UsageRecord, source: string): MutableBucket | null {
    if (
      this.#hourlyWindow !== null &&
      (record.timestampMs < this.#hourlyWindow.sinceTimeMs ||
        record.timestampMs >= this.#hourlyWindow.untilTimeMs)
    ) {
      return null;
    }

    const day = this.#toDay(record.timestampMs);
    if (
      day === null ||
      (this.#hourlyWindow === null &&
        (day < this.#options.sinceDay || day > this.#options.untilDay))
    ) {
      return null;
    }

    const hourIndex =
      this.#hourlyWindow === null
        ? -1
        : Math.floor((record.timestampMs - this.#hourlyWindow.sinceTimeMs) / HOUR_MS);
    return this.#bucketFor(day, hourIndex, record.provider, record.model, source);
  }

  // Time-ordered records usually reuse the previous bucket; avoid rebuilding its key.
  #bucketFor(
    day: string,
    hourIndex: number,
    provider: string,
    model: string,
    source: string,
  ): MutableBucket {
    const last = this.#lastBucket;
    if (
      last !== null &&
      last.day === day &&
      last.hourIndex === hourIndex &&
      last.provider === provider &&
      last.model === model &&
      last.source === source
    ) {
      return last.bucket;
    }
    const window = this.#hourlyWindow;
    const hourStart =
      window === null ? "" : new Date(window.sinceTimeMs + hourIndex * HOUR_MS).toISOString();
    const key = `${day}\u0000${hourStart}\u0000${provider}\u0000${model}\u0000${source}`;
    let bucket = this.#buckets.get(key);
    if (bucket === undefined) {
      bucket = {
        totals: { ...EMPTY_TOTALS },
        records: 0,
        sessions: new Set<string>(),
      };
      this.#buckets.set(key, bucket);
    }
    this.#lastBucket = { day, hourIndex, provider, model, source, bucket };
    return bucket;
  }

  finish(): AggregateResult {
    for (const { record, bucket } of this.#seen.values()) {
      if (bucket !== null) accumulateRecord(bucket, record);
    }
    this.#seen.clear();
    const buckets: UsageBucket[] = [];
    for (const [key, bucket] of this.#buckets) {
      const [day = "", hourStart = "", provider = ""] = key.split("\u0000", 3);
      const modelStart = day.length + hourStart.length + provider.length + 3;
      const sourceSeparator = key.lastIndexOf("\u0000");
      const model = key.slice(modelStart, sourceSeparator);
      const sourcePath = key.slice(sourceSeparator + 1);
      buckets.push({
        day: day as UsageDay,
        ...(hourStart === "" ? {} : { hourStart }),
        provider: provider as UsageBucket["provider"],
        model,
        ...(sourcePath === "" ? {} : { sourcePath }),
        totals: { ...bucket.totals },
        records: bucket.records,
        sessions: bucket.sessions.size,
      });
    }
    buckets.sort(
      (a, b) =>
        a.day.localeCompare(b.day) ||
        (a.hourStart ?? "").localeCompare(b.hourStart ?? "") ||
        a.provider.localeCompare(b.provider) ||
        a.model.localeCompare(b.model),
    );

    return {
      buckets,
    };
  }
}
