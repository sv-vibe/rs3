import type { EnvironmentId } from "@rs3/contracts";
import * as HostProcess from "@rs3/shared/HostProcess";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Path from "effect/Path";
import * as Schema from "effect/Schema";
import * as SqlClient from "effect/sql/SqlClient";

import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
import { isOnNetworkMount } from "../networkMounts.ts";
import { parseGitfileTarget } from "../project/worktreeContainer.ts";
import { isWithinRoot } from "../workspace/KnownWorkspaces.ts";
import { branchNameFromHeadRef } from "./gitRefs.ts";

/** This server among the nodes that share its projects. */
export interface WorktreeNode {
  readonly id: EnvironmentId;
  /** The host's short name, for folder names and messages. */
  readonly name: string;
}

/**
 * Says whether other nodes use a repository too. Their worktrees are registered in the same `.git`
 * but their folders are not visible here, so Git takes them for deleted. A reference with a default,
 * as Git also runs without a server around it.
 */
export class SharedWorktrees extends Context.Reference<{
  /** Null where no other node can know this server. */
  readonly node: WorktreeNode | null;
  /** This node when the repository, or the project folder, belongs to a shared project, else null. */
  readonly nodeSharing: (gitCommonDir: string) => Effect.Effect<WorktreeNode | null>;
}>("rs3/vcs/SharedWorktrees", {
  defaultValue: () => ({ node: null, nodeSharing: () => Effect.succeed(null) }),
}) {}

export const layer = Layer.effect(
  SharedWorktrees,
  Effect.gen(function* () {
    const fileSystem = yield* FileSystem.FileSystem;
    const path = yield* Path.Path;
    const sql = yield* SqlClient.SqlClient;
    const id = yield* (yield* ServerEnvironment.ServerEnvironmentIdentity).getEnvironmentId;
    const name =
      (yield* HostProcess.Hostname)
        .split(".")[0]!
        .toLowerCase()
        .replace(/[^a-z0-9]+/g, "-")
        .slice(0, 16)
        .replace(/^-|-$/g, "") || "node";
    const node: WorktreeNode = { id, name };

    // Looked up once per project folder: a share that hangs later must not hold up other projects.
    const places = new Map<
      string,
      { readonly folder: string; readonly gitCommonDir: string | null }
    >();
    const placeOf = Effect.fnUntraced(function* (root: string) {
      const known = places.get(root);
      if (known !== undefined) return known;
      const folder = yield* fileSystem.realPath(root);
      let gitCommonDir: string | null = null;
      for (let parent = folder; ; parent = path.dirname(parent)) {
        const dotGit = path.join(parent, ".git");
        const info = yield* fileSystem.stat(dotGit).pipe(Effect.option);
        if (info._tag === "Some") {
          const target =
            info.value.type === "File"
              ? parseGitfileTarget(yield* fileSystem.readFileString(dotGit))
              : dotGit;
          if (target === undefined) break;
          const gitDir = path.resolve(parent, target);
          const commonDir = yield* fileSystem.readFileString(path.join(gitDir, "commondir")).pipe(
            Effect.map((relative) => path.resolve(gitDir, relative.trim())),
            Effect.orElseSucceed(() => gitDir),
          );
          gitCommonDir = yield* fileSystem.realPath(commonDir);
          break;
        }
        if (path.dirname(parent) === parent) break;
      }
      const place = { folder, gitCommonDir };
      // Without a repository now, one can still be made there.
      if (gitCommonDir !== null) places.set(root, place);
      return place;
    });

    return {
      node,
      nodeSharing: Effect.fn("SharedWorktrees.nodeSharing")(function* (gitCommonDir: string) {
        // Deleted projects count: the other nodes still have theirs.
        const roots = yield* sql<{ readonly root: string }>`
          SELECT DISTINCT workspace_root AS root FROM projection_projects
          WHERE shared_id IS NOT NULL
        `.pipe(
          Effect.map((rows) => rows.map(({ root }) => root)),
          // Taken for unshared, another node's worktrees would be pruned.
          Effect.orDie,
        );
        if (roots.some((root) => isWithinRoot(path, gitCommonDir, root))) return node;
        const onNetwork = isOnNetworkMount(gitCommonDir);
        for (const root of roots) {
          if (isOnNetworkMount(root) !== onNetwork) continue;
          const place = yield* placeOf(root).pipe(
            Effect.timeout("5 seconds"),
            Effect.orElseSucceed(() => null),
          );
          if (
            place !== null &&
            (place.gitCommonDir === gitCommonDir || isWithinRoot(path, gitCommonDir, place.folder))
          )
            return node;
        }
        return null;
      }),
    };
  }),
).pipe(Layer.provide(ServerEnvironment.layerIdentity));

const NODE_LOCK = /\(rs3-node:([A-Za-z0-9._-]+)\/([A-Za-z0-9-]+)\)$/;

/**
 * What Git shows for a worktree a node uses: `rs3 on gpu1 (rs3-node:<environment id>/<mark>)`. The
 * mark names one creation, so what it left behind can be told from older worktrees.
 */
export const nodeLockReason = (node: WorktreeNode, mark: string) =>
  `rs3 on ${node.name} (rs3-node:${node.id}/${mark})`;

export interface WorktreeLock {
  readonly reason: string;
  /** Both null for a lock the user or another program set. */
  readonly nodeId: string | null;
  readonly mark: string | null;
}

/** Where Git keeps a linked worktree's own state; null for any other folder. */
export const worktreeAdminDir = Effect.fnUntraced(function* (worktreePath: string) {
  const fileSystem = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const target = parseGitfileTarget(
    yield* fileSystem.readFileString(path.join(worktreePath, ".git")),
  );
  const adminDir = target === undefined ? null : path.resolve(worktreePath, target);
  return adminDir !== null && path.basename(path.dirname(adminDir)) === "worktrees"
    ? adminDir
    : null;
});

export const readWorktreeLock = Effect.fn("SharedWorktrees.readWorktreeLock")(function* (
  adminDir: string,
) {
  const fileSystem = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const reason = yield* fileSystem.readFileString(path.join(adminDir, "locked")).pipe(
    Effect.map((text) => text.trim()),
    Effect.catchReason("PlatformError", "NotFound", () => Effect.succeed(null)),
  );
  if (reason === null) return null;
  const [, nodeId = null, mark = null] = NODE_LOCK.exec(reason) ?? [];
  return { reason, nodeId, mark } satisfies WorktreeLock;
});

export interface WorktreeRegistration {
  readonly adminDir: string;
  /** The folder as Git recorded it, on whichever node that is. */
  readonly worktreePath: string;
  readonly lock: WorktreeLock | null;
}

/** What `git worktree list` reads, without asking Git: the reason tells whose worktree it is. */
export const listWorktreeRegistrations = Effect.fn("SharedWorktrees.listWorktreeRegistrations")(
  function* (gitCommonDir: string) {
    const fileSystem = yield* FileSystem.FileSystem;
    const path = yield* Path.Path;
    const folder = path.join(gitCommonDir, "worktrees");
    const names = yield* fileSystem
      .readDirectory(folder)
      .pipe(
        Effect.catchReason("PlatformError", "NotFound", () =>
          Effect.succeed<ReadonlyArray<string>>([]),
        ),
      );
    const registrations = yield* Effect.forEach(
      names,
      Effect.fnUntraced(function* (name) {
        const adminDir = path.join(folder, name);
        const gitdir = yield* (
          fileSystem
            .readFileString(path.join(adminDir, "gitdir"))
            // Another node may be removing it.
            .pipe(Effect.orElseSucceed(() => null))
        );
        if (gitdir === null) return [];
        const registration: WorktreeRegistration = {
          adminDir,
          worktreePath: path.dirname(path.resolve(adminDir, gitdir.replace(/\r?\n$/, ""))),
          lock: yield* readWorktreeLock(adminDir),
        };
        return [registration];
      }),
      { concurrency: 8 },
    );
    return registrations.flat();
  },
);

export const findWorktreeRegistration = Effect.fn("SharedWorktrees.findWorktreeRegistration")(
  function* (gitCommonDir: string, worktreePath: string) {
    const fileSystem = yield* FileSystem.FileSystem;
    const path = yield* Path.Path;
    // Git records the real path, and the folder itself may be gone.
    const parent = path.dirname(worktreePath);
    const real = path.join(
      yield* fileSystem.realPath(parent).pipe(Effect.orElseSucceed(() => parent)),
      path.basename(worktreePath),
    );
    return (yield* listWorktreeRegistrations(gitCommonDir)).find(
      (registration) =>
        registration.worktreePath === worktreePath || registration.worktreePath === real,
    );
  },
);

/** Replaces the lock in one step, so the worktree is never without one. */
export const writeWorktreeLock = Effect.fn("SharedWorktrees.writeWorktreeLock")(function* (
  adminDir: string,
  reason: string,
) {
  const fileSystem = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const next = path.join(adminDir, "locked.rs3");
  yield* fileSystem.writeFileString(next, reason);
  yield* fileSystem.rename(next, path.join(adminDir, "locked"));
});

/**
 * Locks a worktree whose folder is on this node, made without a lock: before its project was
 * shared, or by a command of the project. Any lock it has stays.
 */
export const lockExistingWorktree = Effect.fn("SharedWorktrees.lockExistingWorktree")(function* (
  worktreePath: string,
  node: WorktreeNode,
) {
  const fileSystem = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const adminDir = yield* worktreeAdminDir(worktreePath);
  if (adminDir === null) return false;
  const backlink = (yield* fileSystem.readFileString(path.join(adminDir, "gitdir"))).trim();
  const folder = path.dirname(path.resolve(adminDir, backlink));
  // A folder whose registration another worktree took over must not lock that one.
  if ((yield* fileSystem.realPath(folder)) !== (yield* fileSystem.realPath(worktreePath)))
    return false;
  if ((yield* readWorktreeLock(adminDir)) !== null) return false;
  yield* writeWorktreeLock(adminDir, nodeLockReason(node, "found"));
  return true;
});

/** The thread of this folder went on on another node, and the branch with it. */
export class WorktreeMovedAwayError extends Schema.TaggedError<WorktreeMovedAwayError>()(
  "WorktreeMovedAwayError",
  { worktreePath: Schema.String },
) {
  override get message(): string {
    return `The thread of the worktree ${this.worktreePath} moved to another node. Go on there, or take the thread back.`;
  }
}

/** Cheap enough for every turn: it reads two small files and starts no Git. */
export const requireWorktreeHere = Effect.fn("SharedWorktrees.requireWorktreeHere")(function* (
  worktreePath: string,
) {
  const moved = yield* worktreeAdminDir(worktreePath).pipe(
    Effect.flatMap((adminDir) =>
      adminDir === null ? Effect.succeed(null) : readMovedWorktree(adminDir),
    ),
    Effect.orElseSucceed(() => null),
  );
  if (moved !== null) return yield* new WorktreeMovedAwayError({ worktreePath });
});

/** The branch a registered worktree is on, read without its folder; null when detached. */
export const readHeadBranch = Effect.fnUntraced(function* (adminDir: string) {
  const fileSystem = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const head = yield* fileSystem
    .readFileString(path.join(adminDir, "HEAD"))
    .pipe(Effect.orElseSucceed(() => ""));
  return head.startsWith("ref: ") ? branchNameFromHeadRef(head.slice("ref: ".length)) : null;
});

/** Kept beside the registration of a worktree whose thread moved on: what its folder should hold. */
const MovedWorktree = Schema.Struct({
  handoffId: Schema.String,
  branch: Schema.NullOr(Schema.String),
  stateRef: Schema.String,
  stateCommit: Schema.String,
  /** The move that brings the thread back into this folder, from when its files change. */
  returning: Schema.optionalKey(Schema.String),
});
export type MovedWorktree = typeof MovedWorktree.Type;

const MovedWorktreeJson = Schema.fromJsonString(MovedWorktree);
const decodeMovedWorktree = Schema.decodeUnknownOption(MovedWorktreeJson);
const encodeMovedWorktree = Schema.encodeEffect(MovedWorktreeJson);
const MOVED_FILE = "rs3-moved";

export const readMovedWorktree = Effect.fnUntraced(function* (adminDir: string) {
  const fileSystem = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const text = yield* fileSystem
    .readFileString(path.join(adminDir, MOVED_FILE))
    .pipe(Effect.catchReason("PlatformError", "NotFound", () => Effect.succeed("")));
  return Option.getOrNull(decodeMovedWorktree(text));
});

export const writeMovedWorktree = Effect.fnUntraced(function* (
  adminDir: string,
  moved: MovedWorktree | null,
) {
  const fileSystem = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const file = path.join(adminDir, MOVED_FILE);
  if (moved === null) return yield* fileSystem.remove(file, { force: true });
  yield* fileSystem.writeFileString(
    `${file}.new`,
    yield* encodeMovedWorktree(moved).pipe(Effect.orDie),
  );
  yield* fileSystem.rename(`${file}.new`, file);
});
