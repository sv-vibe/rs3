import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as PlatformError from "effect/PlatformError";
import * as Sink from "effect/Sink";
import * as Stream from "effect/Stream";
import { ChildProcessSpawner } from "effect/process";
import * as TestClock from "effect/testing/TestClock";

import * as HostGpus from "./HostGpus.ts";

/** A host whose `nvidia-smi` prints `output`, and where processes 11 and 12 are alice's. */
const host = (nvidiaSmi: () => { readonly output: string; readonly code: number }) => {
  const processes =
    "00000000:21:00.0, 11, 100\n00000000:21:00.0, 12, 28\n00000000:21:00.0, 99, [N/A]";
  const spawner = ChildProcessSpawner.make((command) => {
    if (command._tag !== "StandardCommand") return Effect.die("unexpected pipe");
    const { output, code } =
      command.command === "id"
        ? { output: "alice\n", code: 0 }
        : String(command.args[0]).startsWith("--query-gpu")
          ? nvidiaSmi()
          : { output: processes, code: 0 };
    return Effect.succeed(
      ChildProcessSpawner.makeHandle({
        pid: ChildProcessSpawner.ProcessId(1),
        exitCode: Effect.succeed(ChildProcessSpawner.ExitCode(code)),
        exitStatus: Effect.succeed({ _tag: "Exited", code: ChildProcessSpawner.ExitCode(code) }),
        isRunning: Effect.succeed(false),
        kill: () => Effect.void,
        unref: Effect.succeed(Effect.void),
        stdin: Sink.drain,
        stdout: Stream.encodeText(Stream.make(output)),
        stderr: Stream.empty,
        all: Stream.empty,
        getInputFd: () => Sink.drain,
        getOutputFd: () => Stream.empty,
      }),
    );
  });
  return HostGpus.layer.pipe(
    Layer.provide([
      Layer.succeed(ChildProcessSpawner.ChildProcessSpawner, spawner),
      FileSystem.layerNoop({
        stat: (path) =>
          path === "/proc/99"
            ? Effect.fail(
                PlatformError.systemError({
                  _tag: "NotFound",
                  module: "FileSystem",
                  method: "stat",
                }),
              )
            : Effect.succeed({ uid: Option.some(1000) } as FileSystem.File.Info),
      }),
    ]),
  );
};

describe("HostGpus", () => {
  it.effect("reads several GPUs, unknown figures and a GPU that is gone", () => {
    let fails = false;
    const nvidiaSmi = () =>
      fails
        ? { output: "Failed to initialize NVML: Driver/library version mismatch", code: 18 }
        : {
            output: `1, 00000000:21:00.0, 97, 128, 1024, NVIDIA H100
Unable to determine the device handle for GPU0000:41:00.0: GPU is lost.
0, 00000000:01:00.0, [N/A], 512, [N/A], NVIDIA A100`,
            code: 15,
          };
    return Effect.gen(function* () {
      const gpus = yield* HostGpus.HostGpus;
      const [first, second] = (yield* gpus.read)!;
      expect(first).toEqual({
        index: 0,
        name: "NVIDIA A100",
        utilization: null,
        usedMemoryBytes: 512 * 1024 ** 2,
        totalMemoryBytes: null,
        users: [],
      });
      expect(second).toMatchObject({
        index: 1,
        utilization: 0.97,
        users: [
          { name: "alice", memoryBytes: 128 * 1024 ** 2 },
          { name: "unknown", memoryBytes: null },
        ],
      });

      // The GPUs are still there, but nothing is known of them: never the old figures.
      fails = true;
      expect(yield* gpus.read).toMatchObject([
        { index: 0, usedMemoryBytes: null, users: [] },
        { index: 1, utilization: null, usedMemoryBytes: null, users: [] },
      ]);
    }).pipe(Effect.provide(host(nvidiaSmi)));
  });

  it.effect("remembers for a while that a host has no GPU", () => {
    let runs = 0;
    const nvidiaSmi = () => {
      runs += 1;
      return { output: "No devices were found", code: 6 };
    };
    return Effect.gen(function* () {
      const gpus = yield* HostGpus.HostGpus;
      expect(yield* gpus.read).toEqual([]);
      expect(yield* gpus.read).toEqual([]);
      expect(runs).toBe(1);
      yield* TestClock.adjust("10 minutes");
      yield* gpus.read;
      expect(runs).toBe(2);
    }).pipe(Effect.provide(host(nvidiaSmi)));
  });
});
