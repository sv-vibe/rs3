// oxlint-disable effecttsgo/node-builtin-import -- reads /proc synchronously to identify a process
import * as NodeFS from "node:fs";

import * as Schema from "effect/Schema";

class ProcessGroupTerminationError extends Schema.TaggedError<ProcessGroupTerminationError>()(
  "ProcessGroupTerminationError",
  { detail: Schema.String },
) {
  override get message(): string {
    return this.detail;
  }
}

interface PosixProcessIdentity {
  readonly pgid: number;
  readonly pid: number;
  readonly ppid: number;
  readonly state?: string;
  readonly startTime: string;
}

interface PosixProcessTreeController {
  readonly identity: (pid: number) => PosixProcessIdentity | undefined;
  readonly signalProcess: (pid: number, signal: NodeJS.Signals) => void;
}

function readLinuxProcessIdentity(pid: number): PosixProcessIdentity | undefined {
  try {
    const stat = NodeFS.readFileSync(`/proc/${pid}/stat`, "utf8");
    const commandEnd = stat.lastIndexOf(")");
    if (commandEnd < 0) return undefined;
    const fields = stat
      .slice(commandEnd + 2)
      .trim()
      .split(/\s+/);
    // After comm: state, ppid, pgrp, … starttime (field 22 / index 19).
    const state = fields[0];
    const ppid = Number(fields[1]);
    const pgid = Number(fields[2]);
    const startTime = fields[19];
    if (
      state === undefined ||
      !Number.isSafeInteger(ppid) ||
      !Number.isSafeInteger(pgid) ||
      startTime === undefined
    ) {
      return undefined;
    }
    return { pgid, pid, ppid, startTime, state };
  } catch {
    return undefined;
  }
}

/** Linux zombies keep pid/starttime until reaped; they are not live survivors. */
export function posixProcessIsZombie(process: PosixProcessIdentity): boolean {
  return process.state === "Z";
}

function makeLinuxProcessTreeController(): PosixProcessTreeController {
  return {
    identity: readLinuxProcessIdentity,
    signalProcess: (pid, signal) => process.kill(pid, signal),
  };
}

export function makePosixProcessTreeController(
  platform: NodeJS.Platform,
): PosixProcessTreeController {
  if (platform === "linux") return makeLinuxProcessTreeController();
  throw new ProcessGroupTerminationError({
    detail: `Detached ACP descendant ownership is unsupported on ${platform}`,
  });
}
