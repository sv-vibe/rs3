import type { HostGpuSnapshot, HostGpuUser } from "@rs3/contracts";
import * as Cache from "effect/Cache";
import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Ref from "effect/Ref";
import * as Semaphore from "effect/Semaphore";

import * as ProcessRunner from "../processRunner.ts";

/**
 * The host's NVIDIA GPUs, from `nvidia-smi`. Only a node of a group reads them, so this is apart
 * from `HostResources`, which every server reads.
 */
export class HostGpus extends Context.Service<
  HostGpus,
  {
    /**
     * Empty when the host has none. While `nvidia-smi` does not answer, the GPUs it last named
     * without figures, or undefined when it never named any.
     */
    readonly read: Effect.Effect<ReadonlyArray<HostGpuSnapshot> | undefined>;
  }
>()("rs3/resourceTelemetry/HostGpus") {}

const MiB = 1024 ** 2;
// Without persistence mode every run starts the driver first, which takes seconds on a big node.
const NVIDIA_SMI_TIMEOUT = "10 seconds";
const NO_GPU_MEMORY = Duration.minutes(10);
const HANG_MEMORY = Duration.minutes(2);
const USER_NAME_MEMORY = Duration.minutes(10);
// Exit code 9: the tool is installed, but no NVIDIA driver is loaded.
const NO_DRIVER_EXIT_CODE = 9;
const UNKNOWN_USER = "unknown";

const csvRows = (output: string) =>
  output.split("\n").map((line) => line.split(",").map((field) => field.trim()));

/** Null for `[N/A]`, `[Not Supported]`, `[Unknown Error]` and whatever else is not a number. */
const csvNumber = (field: string | undefined) =>
  field !== undefined && /^\d+(\.\d+)?$/.test(field) ? Number(field) : null;

const csvMebibytes = (field: string | undefined) => {
  const value = csvNumber(field);
  return value === null ? null : Math.round(value * MiB);
};

interface GpuRow extends Omit<HostGpuSnapshot, "users"> {
  readonly busId: string;
}

/** Skips the lines nvidia-smi prints between the rows, such as for a GPU that fell off the bus. */
function parseGpus(output: string): ReadonlyArray<GpuRow> {
  return csvRows(output)
    .flatMap(([index, busId, load, used, total, ...name]): ReadonlyArray<GpuRow> => {
      if (index === undefined || !/^\d+$/.test(index) || busId === undefined) return [];
      const percent = csvNumber(load);
      return [
        {
          index: Number(index),
          busId,
          name: name.join(", ") || "NVIDIA GPU",
          utilization: percent === null ? null : Math.min(1, percent / 100),
          usedMemoryBytes: csvMebibytes(used),
          totalMemoryBytes: csvMebibytes(total),
        },
      ];
    })
    .toSorted((left, right) => left.index - right.index);
}

interface GpuProcess {
  readonly busId: string;
  readonly pid: number;
  readonly memoryBytes: number | null;
}

function parseProcesses(output: string): ReadonlyArray<GpuProcess> {
  return csvRows(output).flatMap(([busId, pid, memory]) =>
    busId === undefined || pid === undefined || !/^\d+$/.test(pid)
      ? []
      : [{ busId, pid: Number(pid), memoryBytes: csvMebibytes(memory) }],
  );
}

const withoutFigures = (gpu: HostGpuSnapshot): HostGpuSnapshot => ({
  ...gpu,
  utilization: null,
  usedMemoryBytes: null,
  users: [],
});

const make = Effect.gen(function* () {
  const processes = yield* ProcessRunner.ProcessRunner;
  const fileSystem = yield* FileSystem.FileSystem;
  // The runner keeps the permit until the process is gone, so a stuck one never gets company.
  const running = yield* Semaphore.make(1);
  const known = yield* Ref.make<ReadonlyArray<HostGpuSnapshot> | undefined>(undefined);
  const pausedUntil = yield* Ref.make(0);

  const nvidiaSmi = (query: string) =>
    processes.run({
      command: "nvidia-smi",
      args: [query, "--format=csv,noheader,nounits"],
      timeout: NVIDIA_SMI_TIMEOUT,
      pollSemaphore: running,
    });

  // `id` asks every name service, so it also knows the users of a directory such as LDAP.
  const userNames = yield* Cache.make({
    capacity: 256,
    timeToLive: USER_NAME_MEMORY,
    lookup: (uid: number) =>
      processes.run({ command: "id", args: ["-nu", String(uid)], timeout: "2 seconds" }).pipe(
        Effect.map(({ stdout }) => stdout.trim()),
        Effect.orElseSucceed(() => ""),
        Effect.map((name) => name || `uid ${uid}`),
      ),
  });

  // The owner of /proc/<pid>. A process in another PID namespace, or one just ended, has none here.
  const ownerOf = (pid: number) =>
    fileSystem.stat(`/proc/${pid}`).pipe(
      Effect.flatMap((info) =>
        Option.match(info.uid, {
          onNone: () => Effect.succeed(UNKNOWN_USER),
          onSome: (uid) => Cache.get(userNames, uid),
        }),
      ),
      Effect.orElseSucceed(() => UNKNOWN_USER),
    );

  const readUsers = Effect.fnUntraced(function* () {
    const { stdout } = yield* nvidiaSmi("--query-compute-apps=gpu_bus_id,pid,used_memory");
    const byGpu = new Map<string, Map<string, HostGpuUser>>();
    for (const process of parseProcesses(stdout)) {
      const name = yield* ownerOf(process.pid);
      const users = byGpu.get(process.busId) ?? new Map<string, HostGpuUser>();
      const before = users.get(name);
      users.set(name, {
        name,
        memoryBytes:
          before === undefined
            ? process.memoryBytes
            : before.memoryBytes === null || process.memoryBytes === null
              ? null
              : before.memoryBytes + process.memoryBytes,
      });
      byGpu.set(process.busId, users);
    }
    return byGpu;
  });

  const pause = (duration: Duration.Duration) =>
    Effect.flatMap(Clock.currentTimeMillis, (now) =>
      Ref.set(pausedUntil, now + Duration.toMillis(duration)),
    );
  const noGpu = Effect.gen(function* () {
    yield* pause(NO_GPU_MEMORY);
    yield* Ref.set(known, []);
    return [];
  });
  const unreadable = Effect.map(Ref.get(known), (gpus) => gpus?.map(withoutFigures));

  // Untraced: it runs every few seconds for as long as this node is in a group.
  const read = Effect.gen(function* () {
    if ((yield* Clock.currentTimeMillis) < (yield* Ref.get(pausedUntil))) return yield* unreadable;
    const { stdout, stderr, code } = yield* nvidiaSmi(
      "--query-gpu=index,gpu_bus_id,utilization.gpu,memory.used,memory.total,name",
    );
    const rows = parseGpus(stdout);
    if (rows.length === 0) {
      return code === NO_DRIVER_EXIT_CODE || /No devices were found/i.test(stdout + stderr)
        ? yield* noGpu
        : yield* unreadable;
    }
    const users = yield* readUsers().pipe(
      Effect.orElseSucceed(() => new Map<string, Map<string, HostGpuUser>>()),
    );
    const gpus = rows.map(({ busId, ...gpu }): HostGpuSnapshot => ({
      ...gpu,
      users: [...(users.get(busId)?.values() ?? [])],
    }));
    yield* Ref.set(known, gpus);
    return gpus;
  }).pipe(
    Effect.catchTags({
      ProcessSpawnError: () => noGpu,
      ProcessTimeoutError: () => Effect.andThen(pause(HANG_MEMORY), unreadable),
    }),
    Effect.catch(() => unreadable),
  );

  return HostGpus.of({ read });
});

export const layer = Layer.effect(HostGpus, make).pipe(Layer.provide(ProcessRunner.layer));
