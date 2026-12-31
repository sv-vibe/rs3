import {
  type HostResourcesSnapshot,
  NODE_LOAD_HISTORY_MS,
  type NodeLoad,
  type NodeLoadRequest,
  type NodeLoadSample,
} from "@rs3/contracts";

const AVERAGE_MS = 15 * 60 * 1_000;

interface KeptSample extends Omit<NodeLoadSample, "ageMs"> {
  readonly at: number;
}

/** An hour of samples. The last of them is `now` in full. */
export interface LoadHistory {
  /** New whenever the GPUs change, since what a client holds is by their order. */
  readonly generation: number;
  /** The number of `samples[0]`; they count on for as long as the generation lasts. */
  readonly first: number;
  readonly samples: ReadonlyArray<KeptSample>;
  readonly now: HostResourcesSnapshot;
}

export const percent = (share: number) => Math.min(100, Math.max(0, Math.round(share * 100)));
const memoryPercent = (used: number | null, total: number | null) =>
  used === null || total === null || total === 0 ? null : percent(used / total);

const gpusOf = (snapshot: HostResourcesSnapshot) => snapshot.gpus ?? [];
const gpuKey = (gpu: ReturnType<typeof gpusOf>[number]) => `${gpu.index} ${gpu.name}`;

/** Adds a sample and drops those older than an hour. */
export function append(
  previous: LoadHistory | undefined,
  snapshot: HostResourcesSnapshot,
  at: number,
): LoadHistory {
  const gpus = gpusOf(snapshot);
  const sample: KeptSample = {
    at,
    cpu: snapshot.cpuUtilization === null ? null : percent(snapshot.cpuUtilization),
    memory:
      memoryPercent(
        snapshot.totalMemoryBytes - snapshot.availableMemoryBytes,
        snapshot.totalMemoryBytes,
      ) ?? 0,
    gpus: gpus.map((gpu) => [
      gpu.utilization === null ? null : percent(gpu.utilization),
      memoryPercent(gpu.usedMemoryBytes, gpu.totalMemoryBytes),
    ]),
  };
  if (previous === undefined) return { generation: 0, first: 0, samples: [sample], now: snapshot };
  const kept = previous.samples.filter((earlier) => at - earlier.at <= NODE_LOAD_HISTORY_MS);
  const before = gpusOf(previous.now).map(gpuKey);
  const keys = gpus.map(gpuKey);
  if (keys.length === before.length && keys.every((key, index) => key === before[index])) {
    return {
      generation: previous.generation,
      first: previous.first + previous.samples.length - kept.length,
      samples: [...kept, sample],
      now: snapshot,
    };
  }
  const places = keys.map((key) => before.indexOf(key));
  return {
    generation: previous.generation + 1,
    first: 0,
    samples: [
      ...kept.map((earlier) => ({
        ...earlier,
        gpus: places.map((place) => earlier.gpus[place] ?? ([null, null] as const)),
      })),
      sample,
    ],
    now: snapshot,
  };
}

function average(values: ReadonlyArray<number | null>): number | null {
  const known = values.filter((value) => value !== null);
  return known.length === 0
    ? null
    : Math.round(known.reduce((sum, value) => sum + value, 0) / known.length);
}

/**
 * The latest sample, the averages, and what is new after the asker's cursor. `era` names this run of
 * sampling, so a cursor from another one matches nothing.
 */
export function answer(
  { generation, first, samples, now: latest }: LoadHistory,
  request: NodeLoadRequest,
  era: string,
  now: number,
): Omit<NodeLoad, "runningThreads"> {
  const last = first + samples.length - 1;
  const prefix = `${era}-${generation}-`;
  const held = request.after?.startsWith(prefix)
    ? Number(request.after.slice(prefix.length))
    : Number.NaN;
  // One before the first kept sample still follows on without a gap.
  const continues = request.history && held >= first - 1 && held <= last;
  const recent = samples.filter(({ at }) => now - at <= AVERAGE_MS);
  const averaged = recent.length === 0 ? samples.slice(-1) : recent;
  const ageOf = (at: number) => Math.max(0, Math.round(now - at));
  return {
    now: latest,
    nowAgeMs: ageOf(samples.at(-1)?.at ?? now),
    average: {
      minutes: Math.round(ageOf(averaged[0]?.at ?? now) / 6_000) / 10,
      cpu: average(averaged.map(({ cpu }) => cpu)),
      memory: average(averaged.map(({ memory }) => memory)) ?? 0,
      gpus: gpusOf(latest).map((_, position) =>
        average(averaged.map(({ gpus }) => gpus[position]?.[0] ?? null)),
      ),
    },
    samples: request.history
      ? samples
          .slice(continues ? held + 1 - first : 0)
          .map(({ at, ...values }) => ({ ageMs: ageOf(at), ...values }))
      : [],
    continues,
    cursor: `${prefix}${last}`,
  };
}
