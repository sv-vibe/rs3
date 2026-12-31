import {
  type EnvironmentId,
  type HostGpuSnapshot,
  NODE_LOAD_INTERVAL_MS,
  type NodeLoad,
  type NodeLoadReading,
  WS_METHODS,
} from "@rs3/contracts";
import * as Schedule from "effect/Schedule";
import * as Stream from "effect/Stream";
import type { Atom } from "effect/reactivity";

import type { EnvironmentRegistry } from "../connection/registry.ts";
import { subscribe } from "../rpc/client.ts";
import { createEnvironmentSubscriptionAtomFamily } from "./runtime.ts";

/** The latest answer of each node, by its environment. A node that has not answered yet is absent. */
export type NodeLoadReadings = ReadonlyMap<EnvironmentId, NodeLoadReading>;

export function createNodeLoadEnvironmentAtoms<R, E>(
  runtime: Atom.AtomRuntime<EnvironmentRegistry | R, E>,
) {
  return {
    /** The load of every node in the environment's group, asked again while something reads it. */
    now: createEnvironmentSubscriptionAtomFamily(runtime, {
      label: "environment-data:node-loads:now",
      idleTtlMs: 0,
      subscribe: (_input: Record<string, never>) =>
        subscribe(
          WS_METHODS.nodeLoadsRead,
          { history: false, after: {} },
          { resubscribe: Stream.fromSchedule(Schedule.spaced(NODE_LOAD_INTERVAL_MS)) },
        ).pipe(
          Stream.scan(
            (): NodeLoadReadings => new Map(),
            (readings, reading) => new Map(readings).set(reading.environmentId, reading),
          ),
        ),
    }),
  };
}

const GIB = 1024 ** 3;

const amount = (bytes: number, unit: number) => {
  const size = bytes / unit;
  return size >= 10 || size % 1 < 0.05 ? size.toFixed(0) : size.toFixed(1);
};

/** `61 of 80 GB`, or null when nothing is known. */
export function memoryInUse(usedBytes: number | null, totalBytes: number | null): string | null {
  const known = totalBytes ?? usedBytes;
  if (known === null) return null;
  // Between the two, whole gigabytes say more.
  const [unit, name] = known >= 10_240 * GIB ? [1024 * GIB, "TB"] : [GIB, "GB"];
  return usedBytes === null || totalBytes === null
    ? `${amount(known, unit)} ${name}`
    : `${amount(usedBytes, unit)} of ${amount(totalBytes, unit)} ${name}`;
}

/** `A100-SXM4-80GB`: the maker goes without saying. */
const gpuModel = (gpu: HostGpuSnapshot) =>
  gpu.name
    .trim()
    .replace(/^NVIDIA /, "")
    .replace(/^GeForce /, "");

/** `8 × A100-SXM4-80GB, 2 × RTX 4090`, in the order of the first of each. */
export function gpuModels(gpus: ReadonlyArray<HostGpuSnapshot>): string {
  const counts = new Map<string, number>();
  for (const gpu of gpus) {
    const model = gpuModel(gpu);
    counts.set(model, (counts.get(model) ?? 0) + 1);
  }
  return [...counts]
    .map(([model, count]) => (count === 1 ? model : `${count} × ${model}`))
    .join(", ");
}

/** `CPU 23%`, `Memory 41%`, `2 threads running`: a node's figures besides its GPUs. */
export function nodeLoadFigures({ now, runningThreads }: NodeLoad): ReadonlyArray<string> {
  const memory = now.totalMemoryBytes === 0 ? 0 : now.availableMemoryBytes / now.totalMemoryBytes;
  return [
    ...(now.cpuUtilization === null ? [] : [`CPU ${percent(now.cpuUtilization)}`]),
    `Memory ${percent(1 - memory)}`,
    runningThreads === 0
      ? "No threads running"
      : runningThreads === 1
        ? "1 thread running"
        : `${runningThreads} threads running`,
  ];
}

/** `43%` of a fraction, or a dash for what is not known. */
export const percent = (fraction: number | null): string =>
  fraction === null ? "–" : `${Math.round(Math.max(0, Math.min(1, fraction)) * 100)}%`;
