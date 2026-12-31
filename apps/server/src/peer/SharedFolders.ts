import { LinkFailedError, LinkRefusedError, type SharedFolderProbe } from "@rs3/contracts";
import * as Context from "effect/Context";
import * as SecureRandom from "effect/crypto/SecureRandom";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Semaphore from "effect/Semaphore";

import * as ProcessRunner from "../processRunner.ts";
import { unescapeMountField } from "../resourceTelemetry/HostResources.ts";

// A call on a frozen NFS mount blocks its thread until the mount answers, and the server has only a
// few threads for files. So every look at a folder that may be on NFS runs in a process of its own,
// which can be killed.
const FILE_TIMEOUT = "5 seconds";
const PROCESS_LIMIT = 4;

/** Every mount point with its type; of several mounts at one point the last is the visible one. */
const parseMounts = (mountInfo: string): ReadonlyMap<string, string> => {
  const mounts = new Map<string, string>();
  for (const line of mountInfo.split("\n")) {
    const fields = line.split(" ");
    const separator = fields.indexOf("-", 6);
    if (separator === -1) continue;
    mounts.set(unescapeMountField(fields[4] ?? ""), fields[separator + 1] ?? "");
  }
  return mounts;
};

const isNfs = (type: string | undefined) => type === "nfs" || type === "nfs4";

/** `path` below the NFS mount that holds it; null when another kind of mount holds it. */
export const pathBelowNfsMount = (mountInfo: string, path: string): string | null => {
  const mounts = parseMounts(mountInfo);
  for (let mount = path; ; mount = mount.slice(0, mount.lastIndexOf("/")) || "/") {
    const type = mounts.get(mount);
    if (type !== undefined) {
      return isNfs(type) ? path.slice(mount.length).replace(/^\//, "") : null;
    }
    if (mount === "/" || !mount.startsWith("/")) return null;
  }
};

export const pathsBelowNfsMounts = (mountInfo: string, belowMount: string): ReadonlyArray<string> =>
  [...parseMounts(mountInfo)]
    .filter(([, type]) => isNfs(type))
    .map(([mount]) => (belowMount === "" ? mount : `${mount.replace(/\/$/, "")}/${belowMount}`));

// Prints the file's name, then the folder without symbolic links.
const PLACE = `cd -P -- "$1" || exit 1
if [ -d .git ]; then m=.git/rs3-probe-$2; else m=.rs3-probe-$2; fi
: >"$m" && printf '%s\\n%s' "$m" "$(pwd -P)"`;

// Also clears files left behind by a server that ended in between.
const REMOVE = `cd -- "$1" || exit 1
rm -f -- "$2"
case $2 in .git/*) d=.git;; *) d=.;; esac
find "$d" -maxdepth 1 -type f -empty '(' -name 'rs3-probe-*' -o -name '.rs3-probe-*' ')' -mmin +60 -delete`;

// Looks at all candidates at once, so a frozen one does not hide the others.
const whichOf = (test: string) => `x=$1; shift; i=0
for c; do { ${test} && echo "$i"; } & i=$((i+1)); done; wait`;
const HOLDS_FILE = whichOf('[ -e "$c/$x" ]');
const IS_FOLDER = whichOf('[ "$c" -ef "$x" ]');

/** Finds one folder on two nodes, by a file one puts there and the other looks for. */
export class SharedFolders extends Context.Service<
  SharedFolders,
  {
    /**
     * Runs `use` while a file with a new name is in `folder`. NFS can hide a name for half a minute
     * once it was looked up too early, so a name is used for one question only.
     */
    readonly withProbe: <A, E, R>(
      folder: string,
      use: (probe: SharedFolderProbe) => Effect.Effect<A, E, R>,
    ) => Effect.Effect<A, E | LinkRefusedError | LinkFailedError, R>;
    /** Where this node sees the folder that holds the probe's file: the same path is tried first. */
    readonly find: (probe: SharedFolderProbe) => Effect.Effect<string | null, LinkFailedError>;
    /** Which of `folders` is `folder` under another name, such as a symbolic link. */
    readonly sameAs: (
      folder: string,
      folders: ReadonlyArray<string>,
    ) => Effect.Effect<string | undefined>;
  }
>()("rs3/peer/SharedFolders") {}

const make = Effect.gen(function* () {
  const processes = yield* ProcessRunner.ProcessRunner;
  const fileSystem = yield* FileSystem.FileSystem;
  const random = yield* SecureRandom.SecureRandom;
  const permits = yield* Semaphore.make(PROCESS_LIMIT);

  const failed = (message: string) => (cause: unknown) =>
    Effect.logWarning(message, { cause }).pipe(
      Effect.andThen(Effect.fail(new LinkFailedError({ message }))),
    );
  const mountInfo = fileSystem
    .readFileString("/proc/self/mountinfo")
    .pipe(Effect.catch(failed("This node could not read its mounts.")));
  const sh = (
    script: string,
    args: ReadonlyArray<string>,
    onStdoutChunk?: (chunk: Uint8Array) => void,
  ) =>
    processes
      .run({
        command: "sh",
        args: ["-c", script, "sh", ...args],
        timeout: FILE_TIMEOUT,
        timeoutBehavior: "timedOutResult",
        onStdoutChunk,
      })
      .pipe(permits.withPermits(1));

  /** The first candidate that answers yes, without waiting for the rest. */
  const which = Effect.fnUntraced(function* (
    script: string,
    subject: string,
    candidates: ReadonlyArray<string>,
  ) {
    if (candidates.length === 0) return { found: undefined, timedOut: false };
    const first = yield* Deferred.make<number>();
    let output = "";
    const all = sh(script, [subject, ...candidates], (chunk) => {
      output += Buffer.from(chunk).toString("latin1");
      const line = output.indexOf("\n");
      if (line !== -1) Deferred.doneUnsafe(first, Effect.succeed(Number(output.slice(0, line))));
    }).pipe(Effect.map(({ timedOut }) => timedOut));
    const outcome = yield* Effect.raceFirst(all, Deferred.await(first));
    const index =
      typeof outcome === "number" ? outcome : output === "" ? undefined : Number.parseInt(output);
    return {
      found: index === undefined ? undefined : candidates[index],
      timedOut: outcome === true,
    };
  });

  return SharedFolders.of({
    withProbe: Effect.fn("SharedFolders.withProbe")((folder, use) =>
      Effect.acquireUseRelease(
        Effect.gen(function* () {
          const id = (yield* random.uuidV4().pipe(Effect.orDie)).replaceAll("-", "");
          const placed = yield* sh(PLACE, [folder, id]).pipe(
            Effect.catch(failed("A process that looks at the folder did not start.")),
          );
          if (placed.timedOut) {
            return yield* new LinkFailedError({
              message: `${folder} does not answer. Its file server may be away.`,
            });
          }
          if (placed.code !== 0) {
            return yield* new LinkRefusedError({
              message: `rs3 cannot write to ${folder}, so other nodes cannot find it.`,
            });
          }
          const line = placed.stdout.indexOf("\n");
          return { marker: placed.stdout.slice(0, line), real: placed.stdout.slice(line + 1) };
        }),
        ({ marker, real }) =>
          mountInfo.pipe(
            Effect.flatMap((mounts) =>
              use({ path: folder, belowMount: pathBelowNfsMount(mounts, real), marker }),
            ),
          ),
        ({ marker }) => sh(REMOVE, [folder, marker]).pipe(Effect.ignore({ log: true })),
      ),
    ),
    find: Effect.fn("SharedFolders.find")(function* (probe) {
      const notStarted = failed("This node could not look for the folder.");
      const same = yield* which(HOLDS_FILE, probe.marker, [probe.path]).pipe(
        Effect.catch(notStarted),
      );
      if (same.found !== undefined) return same.found;
      const elsewhere =
        probe.belowMount === null
          ? undefined
          : yield* which(
              HOLDS_FILE,
              probe.marker,
              pathsBelowNfsMounts(yield* mountInfo, probe.belowMount).filter(
                (path) => path !== probe.path,
              ),
            ).pipe(Effect.catch(notStarted));
      if (elsewhere?.found !== undefined) return elsewhere.found;
      if (same.timedOut || elsewhere?.timedOut === true) {
        return yield* new LinkFailedError({
          message: "A shared folder does not answer there. Its file server may be away.",
        });
      }
      return null;
    }),
    // A folder that does not answer is not this one, which just did.
    sameAs: Effect.fn("SharedFolders.sameAs")((folder, folders) =>
      which(IS_FOLDER, folder, folders).pipe(
        Effect.map(({ found }) => found),
        Effect.orElseSucceed(() => undefined),
      ),
    ),
  });
});

export const layer = Layer.effect(SharedFolders, make).pipe(Layer.provide(ProcessRunner.layer));
