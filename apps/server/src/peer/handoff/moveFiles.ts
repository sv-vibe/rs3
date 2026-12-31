// oxlint-disable effecttsgo/node-builtin-import -- Effect's Digest wants all bytes at once, and a session can be hundreds of MiB
import * as NodeCrypto from "node:crypto";

import type { EnvironmentId, ThreadMoveFileName, ThreadMoveId } from "@rs3/contracts";
import * as Clock from "effect/Clock";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Option from "effect/Option";
import * as Path from "effect/Path";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";

import * as ServerConfig from "../../config.ts";

/** A move that took longer than this is over: its sender gave up or was gone all the time. */
const KEPT_FOR = Duration.days(2);
/** As large as the largest attachment a client may send. */
const MAX_FILE_BYTES = 2 * 1024 * 1024 * 1024;

export class MoveFileTooLargeError extends Schema.TaggedError<MoveFileTooLargeError>()(
  "MoveFileTooLargeError",
  {},
) {
  override get message(): string {
    return "A file of this thread is larger than 2 GB, which is too large to move.";
  }
}

export interface MoveFile {
  readonly path: string;
  readonly byteLength: number;
  readonly sha256: string;
}

/** The files of moves on their way, in this node's own state folder. */
export const makeMoveFiles = Effect.gen(function* () {
  const fileSystem = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const { stateDir } = yield* ServerConfig.ServerConfig;
  const root = path.join(stateDir, "moves");

  /** Of a move from `source` to this node, or from this node when it is left out. */
  const folderOf = (handoffId: ThreadMoveId, source?: EnvironmentId) =>
    path.join(root, source === undefined ? "sent" : encodeURIComponent(source), handoffId);

  const describe = Effect.fn("moveFiles.describe")(function* (file: string) {
    const hash = NodeCrypto.createHash("sha256");
    let byteLength = 0;
    yield* fileSystem.stream(file).pipe(
      Stream.runForEach((chunk) =>
        Effect.sync(() => {
          hash.update(chunk);
          byteLength += chunk.byteLength;
        }),
      ),
    );
    return { path: file, byteLength, sha256: hash.digest("hex") } satisfies MoveFile;
  });

  const write = Effect.fn("moveFiles.write")(function* <E>(
    folder: string,
    name: ThreadMoveFileName,
    bytes: Stream.Stream<Uint8Array, E>,
  ) {
    yield* fileSystem.makeDirectory(folder, { recursive: true, mode: 0o700 });
    const file = path.join(folder, name);
    let written = 0;
    yield* bytes.pipe(
      Stream.mapEffect((chunk) => {
        written += chunk.byteLength;
        return written > MAX_FILE_BYTES
          ? Effect.fail(new MoveFileTooLargeError())
          : Effect.succeed(chunk);
      }),
      Stream.run(fileSystem.sink(file, { mode: 0o600 })),
      Effect.onError(() => Effect.ignore(fileSystem.remove(file, { force: true }))),
    );
    return file;
  });

  const remove = (folder: string) =>
    fileSystem.remove(folder, { recursive: true, force: true }).pipe(Effect.ignore);

  /** Removes what moves left behind that never came to an end. */
  const sweep = Effect.gen(function* () {
    const oldest = (yield* Clock.currentTimeMillis) - Duration.toMillis(KEPT_FOR);
    for (const source of yield* fileSystem.readDirectory(root)) {
      for (const move of yield* fileSystem.readDirectory(path.join(root, source))) {
        const folder = path.join(root, source, move);
        const { mtime } = yield* fileSystem.stat(folder);
        if (Option.isNone(mtime) || mtime.value.getTime() < oldest) yield* remove(folder);
      }
    }
  }).pipe(Effect.ignore);

  return { folderOf, describe, write, remove, sweep };
});
