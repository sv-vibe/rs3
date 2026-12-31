import * as HostProcess from "@rs3/shared/HostProcess";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Path from "effect/Path";
import * as Schedule from "effect/Schedule";
import * as Stream from "effect/Stream";

import * as ServerConfig from "../config.ts";
import * as ProjectionStore from "../orchestration-v2/ProjectionStore.ts";
import * as OrchestrationEventStore from "../persistence/OrchestrationEventStore.ts";
import { forkParked } from "../serverActivation.ts";
import * as ServerSettings from "../serverSettings.ts";
import * as SharedWorktrees from "../vcs/SharedWorktrees.ts";
import { managedWorktreesDirectories } from "../worktreesDirectory.ts";

/**
 * Locks the worktrees this node made before their project was shared. To Git on another node they
 * look deleted, so a `git worktree prune` there would drop them. Each node locks its own, as only it
 * sees the folders.
 */
export const start = Effect.fn("worktreeLocks.start")(function* () {
  const { node, nodeSharing } = yield* SharedWorktrees.SharedWorktrees;
  if (node === null) return;
  const fileSystem = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const config = yield* ServerConfig.ServerConfig;
  const settings = yield* ServerSettings.ServerSettingsService;
  const projections = yield* ProjectionStore.ProjectionStoreV2;
  const events = yield* OrchestrationEventStore.OrchestrationEventStore;

  const lock = Effect.fnUntraced(function* (worktreePath: string) {
    const adminDir = yield* SharedWorktrees.worktreeAdminDir(worktreePath);
    if (adminDir === null) return;
    const gitCommonDir = yield* fileSystem.realPath(path.dirname(path.dirname(adminDir)));
    if ((yield* nodeSharing(gitCommonDir)) === null) return;
    if (yield* SharedWorktrees.lockExistingWorktree(worktreePath, node))
      yield* Effect.logInfo("locked a worktree for other nodes", { worktreePath });
  });

  const subfolders = (folder: string) =>
    fileSystem.readDirectoryEntries(folder).pipe(
      Effect.map((entries) =>
        entries.flatMap(({ name, type }) =>
          type === "Directory" || type === "Unknown" ? [path.join(folder, name)] : [],
        ),
      ),
      Effect.orElseSucceed((): ReadonlyArray<string> => []),
    );

  const lockAll = Effect.gen(function* () {
    const threads = yield* projections.getThreadWorktreePaths({ includeArchived: true });
    const roots = managedWorktreesDirectories(
      yield* settings.getSettings,
      config.worktreesDir,
      path,
      yield* HostProcess.HomeDirectory,
    );
    // <root>/<repository>/<worktree>, or a task folder there with a worktree per repository in it.
    let folders: ReadonlyArray<string> = roots;
    for (let depth = 0; depth < 2; depth++)
      folders = (yield* Effect.forEach(folders, subfolders, { concurrency: 4 })).flat();
    const taskFolders = yield* Effect.filter(
      folders,
      (folder) =>
        fileSystem.exists(path.join(folder, ".git")).pipe(
          Effect.map((linked) => !linked),
          Effect.orElseSucceed(() => false),
        ),
      { concurrency: 4 },
    );
    const inTaskFolders = (yield* Effect.forEach(taskFolders, subfolders, {
      concurrency: 4,
    })).flat();
    yield* Effect.forEach(
      new Set([...threads.map(({ worktreePath }) => worktreePath), ...folders, ...inTaskFolders]),
      (folder) => lock(folder).pipe(Effect.ignore),
      { concurrency: 4, discard: true },
    );
  }).pipe(
    Effect.withSpan("worktreeLocks.lockAll"),
    Effect.catch((cause) => Effect.logWarning("could not lock existing worktrees", { cause })),
  );

  const newlyShared = Stream.unwrap(
    Effect.map(events.latestApplicationSequence, (afterSequence) =>
      events.streamProjectedApplicationEvents({
        afterSequence,
        filter: (stored) =>
          "aggregateKind" in stored &&
          (stored.type === "project.created" || stored.type === "project.meta-updated") &&
          stored.payload.sharedId != null,
        project: ({ sequence }) => ({ sequence }),
      }),
    ),
  ).pipe(
    // A new group shares many projects at once.
    Stream.debounce("1 second"),
    Stream.tapCause((cause) => Effect.logWarning("Worktrees are not locked for now.", cause)),
    Stream.retry(Schedule.spaced("1 minute")),
  );

  yield* forkParked(
    Stream.runForEach(Stream.merge(Stream.succeed(undefined), newlyShared), () => lockAll),
  );
});
