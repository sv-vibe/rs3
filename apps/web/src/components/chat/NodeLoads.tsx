import { useAtomValue } from "@effect/atom-react";
import {
  gpuModels,
  memoryInUse,
  type NodeLoadReadings,
  nodeLoadFigures,
  percent,
} from "@rs3/client-runtime/state/node-loads";
import type { EnvironmentId, HostGpuSnapshot, NodeLoadReading } from "@rs3/contracts";
import { AsyncResult, Atom } from "effect/reactivity";
import { use, useState } from "react";

import { useDocumentVisible } from "~/hooks/useDocumentVisible";
import { nodeLoadEnvironment } from "~/state/threadHandoff";
import { HiddenThreadContext } from "./backgroundThread";

const NOT_READING_ATOM = Atom.make(AsyncResult.initial<NodeLoadReadings, never>()).pipe(
  Atom.withLabel("node-loads:not-reading"),
);
const NO_READINGS: NodeLoadReadings = new Map();

/** The load of the nodes in the environment's group, kept current while someone can see it. */
export function useNodeLoads(environmentId: EnvironmentId) {
  const hiddenThread = use(HiddenThreadContext);
  const documentVisible = useDocumentVisible();
  const result = useAtomValue(
    documentVisible && !hiddenThread
      ? nodeLoadEnvironment.now({ environmentId, input: {} })
      : NOT_READING_ATOM,
  );
  const current = AsyncResult.getOrElse(result, () => NO_READINGS);
  // Coming back to the page starts a new read. The last figures stay until its answers arrive.
  const [last, setLast] = useState(current);
  if (current.size > 0 && current !== last) setLast(current);
  return {
    readings: current.size > 0 ? current : last,
    /** The read itself failed, so no node will answer. */
    failed: AsyncResult.isFailure(result),
  };
}

/** One GPU: its load as a bar, its memory and whose processes use it. */
function Gpu({ gpu }: { readonly gpu: HostGpuSnapshot }) {
  const users = [...new Set(gpu.users.map(({ name }) => name))].join(", ");
  const memory = memoryInUse(gpu.usedMemoryBytes, gpu.totalMemoryBytes);
  return (
    <li className="flex min-w-0 flex-col gap-1">
      <span className="flex items-baseline justify-between gap-2">
        <span>GPU {gpu.index}</span>
        <span className="text-foreground tabular-nums">{percent(gpu.utilization)}</span>
      </span>
      <span
        aria-hidden
        className="h-[3px] overflow-hidden rounded-full bg-muted-foreground/25 forced-colors:outline"
      >
        <span
          className="block h-full rounded-full bg-foreground/70 forced-colors:bg-[Highlight]"
          style={{ width: gpu.utilization === null ? 0 : percent(gpu.utilization) }}
        />
      </span>
      {memory === null ? null : <span className="truncate tabular-nums">{memory}</span>}
      {users === "" ? null : (
        <span className="line-clamp-2 wrap-anywhere" dir="auto">
          {users}
        </span>
      )}
    </li>
  );
}

/** A node's load now. `detailed` lists every GPU; otherwise one line sums them up. */
export function NodeLoadSummary({
  reading,
  failed,
  detailed = false,
}: {
  readonly reading: NodeLoadReading | undefined;
  readonly failed: boolean;
  readonly detailed?: boolean;
}) {
  if (reading === undefined || reading.result.status !== "ok") {
    return (
      <span className="text-muted-foreground text-xs">
        {reading?.result.status === "unreachable"
          ? reading.result.message
          : failed
            ? "Its load could not be read."
            : "Reading its load…"}
      </span>
    );
  }
  const { load } = reading.result;
  const gpus = load.now.gpus ?? [];
  const known = gpus.flatMap(({ utilization }) => (utilization === null ? [] : [utilization]));
  const average =
    known.length === 0 ? null : known.reduce((sum, value) => sum + value, 0) / known.length;
  return (
    <span className="flex min-w-0 flex-col gap-2 text-muted-foreground text-xs">
      <span className="flex flex-wrap gap-x-3 gap-y-0.5 tabular-nums">
        {nodeLoadFigures(load).map((figure) => (
          <span key={figure}>{figure}</span>
        ))}
        <span>
          {gpus.length === 0
            ? "No GPUs"
            : detailed || average === null
              ? gpuModels(gpus)
              : `${gpuModels(gpus)} at ${percent(average)}${gpus.length === 1 ? "" : " on average"}`}
        </span>
      </span>
      {detailed && gpus.length > 0 ? (
        <ul className="grid grid-cols-[repeat(auto-fill,minmax(6.5rem,1fr))] gap-x-4 gap-y-2.5">
          {gpus.map((gpu) => (
            <Gpu key={gpu.index} gpu={gpu} />
          ))}
        </ul>
      ) : null}
    </span>
  );
}
