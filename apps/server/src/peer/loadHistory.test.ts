import { describe, expect, it } from "@effect/vitest";
import type { HostGpuSnapshot, HostResourcesSnapshot } from "@rs3/contracts";

import * as LoadHistory from "./loadHistory.ts";

const gpu = (index: number, name: string, utilization: number | null): HostGpuSnapshot => ({
  index,
  name,
  utilization,
  usedMemoryBytes: 20,
  totalMemoryBytes: 40,
  users: [],
});
const snapshot = (
  cpuUtilization: number,
  gpus: ReadonlyArray<HostGpuSnapshot>,
): HostResourcesSnapshot => ({
  sampledAt: 0,
  cpuUtilization,
  cpuCount: 8,
  availableMemoryBytes: 24,
  totalMemoryBytes: 32,
  gpus,
});
/** One sample every 15 seconds, from `from` on. */
const sampled = (
  from: number,
  snapshots: ReadonlyArray<HostResourcesSnapshot>,
  before?: LoadHistory.LoadHistory,
) =>
  snapshots.reduce<LoadHistory.LoadHistory | undefined>(
    (history, next, index) => LoadHistory.append(history, next, from + index * 15_000),
    before,
  )!;

describe("loadHistory", () => {
  it("answers a cursor with what is new, and with everything when the cursor no longer fits", () => {
    const a = gpu(0, "A100", 0.9);
    const early = sampled(0, [snapshot(0.1, [a]), snapshot(0.2, [a]), snapshot(0.3, [a])]);
    const first = LoadHistory.answer(early, { history: true }, "era", 30_000);
    expect(first.samples.map(({ ageMs, cpu }) => [ageMs, cpu])).toEqual([
      [30_000, 10],
      [15_000, 20],
      [0, 30],
    ]);
    expect(first).toMatchObject({ continues: false, average: { minutes: 0.5, cpu: 20 } });

    const more = sampled(45_000, [snapshot(0.4, [a])], early);
    const after = { history: true, after: first.cursor };
    expect(LoadHistory.answer(more, after, "era", 45_000)).toMatchObject({
      continues: true,
      samples: [{ ageMs: 0, cpu: 40 }],
    });
    expect(LoadHistory.answer(more, after, "restarted", 45_000)).toMatchObject({
      continues: false,
      samples: { length: 4 },
    });

    // A GPU appears before the known one: what the asker holds is in another order.
    const changed = sampled(
      60_000,
      [snapshot(0.5, [gpu(0, "H100", null), gpu(1, "A100", 0.7)])],
      more,
    );
    const moved = LoadHistory.answer(changed, after, "era", 60_000);
    expect(moved.continues).toBe(false);
    expect(moved.samples.at(-1)?.gpus).toEqual([
      [null, 50],
      [70, 50],
    ]);

    const hours = sampled(
      0,
      Array.from({ length: 600 }, () => snapshot(0, [a])),
    );
    const now = 599 * 15_000;
    expect(LoadHistory.answer(hours, after, "era", now)).toMatchObject({
      continues: false,
      samples: { length: 241 },
      average: { minutes: 15 },
    });
  });
});
