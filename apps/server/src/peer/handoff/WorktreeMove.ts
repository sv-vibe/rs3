import {
  type EnvironmentId,
  type OrchestrationV2ThreadShell,
  type ProjectId,
  type ThreadId,
  type ThreadMoveId,
  type ThreadMoveWorkspace,
} from "@rs3/contracts";
import * as KeyedLock from "@rs3/shared/KeyedLock";
import * as Context from "effect/Context";
import * as Digest from "effect/crypto/Digest";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Path from "effect/Path";
import * as Schedule from "effect/Schedule";
import * as Schema from "effect/Schema";

import * as GitWorkflowService from "../../git/GitWorkflowService.ts";
import * as ProjectionStore from "../../orchestration-v2/ProjectionStore.ts";
import * as ProjectStore from "../../orchestration-v2/ProjectStore.ts";
import {
  type BranchOwner,
  changeBranchOwner,
  moveKey,
  type ReadOwner,
  readBranchOwner,
} from "../../vcs/branchOwner.ts";
import * as GitVcsDriver from "../../vcs/GitVcsDriver.ts";
import { branchNameFromHeadRef } from "../../vcs/gitRefs.ts";
import * as SharedWorktrees from "../../vcs/SharedWorktrees.ts";
import { ThreadWorktreeRestore } from "../../workspace/restoreMissingWorktree.ts";
import * as TaskFolders from "../../workspace/TaskFolders.ts";
import { withWorkspaceLease } from "../../workspace/workspaceLease.ts";

/** `message` says why and what to do, for display as it is. */
export class WorktreeMoveError extends Schema.TaggedError<WorktreeMoveError>()(
  "WorktreeMoveError",
  {
    /**
     * `refused`: the worktree cannot move as it is now. `taken`: the other node owns the worktree by
     * now, or no longer does. `failed`: Git or the disk failed, and the same call may work later.
     */
    reason: Schema.Literals(["refused", "taken", "failed"]),
    message: Schema.String,
    cause: Schema.optionalKey(Schema.Defect()),
  },
) {}

export type RestoredWorktree = Extract<ThreadMoveWorkspace, { type: "restored-worktree" }>;
export type SameWorktree = Extract<ThreadMoveWorkspace, { type: "same-worktree" }>;

/**
 * Moves the worktree of a thread between nodes that share its repository's `.git`. The shared
 * repository holds everything a move needs, so each step can be repeated after a crash, and one
 * compare-and-swap there decides which of the two nodes goes on.
 */
export class WorktreeMove extends Context.Service<
  WorktreeMove,
  {
    /**
     * Null, or why the thread's worktree cannot move now. Null too for a thread that has no worktree
     * of its own. It changes nothing, and `save` checks again.
     */
    readonly check: (threadId: ThreadId) => Effect.Effect<string | null, WorktreeMoveError>;

    /**
     * On the old node, once nothing of the thread runs: saves index and files in the shared `.git`
     * and frees the branch. Fails with the worktree as it was. The caller waits for it to end or
     * calls `rollback`.
     */
    readonly save: (input: {
      readonly threadId: ThreadId;
      readonly handoffId: ThreadMoveId;
    }) => Effect.Effect<RestoredWorktree, WorktreeMoveError>;

    /**
     * On the old node: ends a move that did not arrive and gives the worktree its branch back, also
     * one the other node adopted. `moved` means the other node has it already, and this node must
     * not go on. After `failed` it must not go on either before the same call worked; `refused`
     * says that there is no worktree to give back.
     */
    readonly rollback: (input: {
      readonly threadId: ThreadId;
      readonly handoffId: ThreadMoveId;
    }) => Effect.Effect<"rolled_back" | "moved", WorktreeMoveError>;

    /** On the old node, once the thread arrived. The old folder stays until its thread is deleted. */
    readonly finish: (input: {
      readonly threadId: ThreadId;
      readonly handoffId: ThreadMoveId;
    }) => Effect.Effect<void, WorktreeMoveError>;

    /**
     * On the new node: makes its own worktree with the saved state. When it succeeds this node owns
     * the branch, and the setup script is due before the next turn.
     */
    readonly restore: (input: {
      readonly handoffId: ThreadMoveId;
      readonly projectId: ProjectId;
      readonly workspace: RestoredWorktree;
      /** The old node's name, for messages. */
      readonly sourceLabel: string;
    }) => Effect.Effect<{ readonly path: string }, WorktreeMoveError>;

    /**
     * `restore` for a thread that returns to its old copy `threadId` here. Goes on in the old folder
     * when nothing changed there since it left, with its ignored files; otherwise makes a new one
     * and leaves the old one alone.
     */
    readonly comeBack: (input: {
      readonly threadId: ThreadId;
      readonly handoffId: ThreadMoveId;
      readonly projectId: ProjectId;
      readonly workspace: RestoredWorktree;
      readonly sourceLabel: string;
    }) => Effect.Effect<{ readonly path: string; readonly reused: boolean }, WorktreeMoveError>;

    /**
     * On the new node instead of `restore`, for a worktree both nodes see: this node owns the
     * worktree from now on. The old node does not call `save`.
     */
    readonly adopt: (input: {
      readonly handoffId: ThreadMoveId;
      readonly projectId: ProjectId;
      readonly workspace: SameWorktree;
      readonly sourceLabel: string;
    }) => Effect.Effect<void, WorktreeMoveError>;

    /**
     * On the old node, for a user who gives the other node up: the old folder goes on with what it
     * holds. The other node may still use the branch, so this one continues on a new one, except in
     * a folder both nodes see.
     */
    readonly abandon: (input: {
      readonly threadId: ThreadId;
      readonly handoffId: ThreadMoveId;
    }) => Effect.Effect<{ readonly branch: string | null }, WorktreeMoveError>;

    /**
     * On the new node, when the thread could not be made after `restore` or `comeBack`: removes the
     * new worktree and lets the old node roll back. Does nothing when nothing was restored.
     */
    readonly release: (input: {
      readonly handoffId: ThreadMoveId;
      readonly projectId: ProjectId;
      readonly workspace: RestoredWorktree;
    }) => Effect.Effect<void, WorktreeMoveError>;
  }
>()("rs3/peer/handoff/WorktreeMove") {}

const stateRefOf = (handoffId: string) => `refs/rs3/moves/${handoffId}`;

const isWorktreeMoveError = Schema.is(WorktreeMoveError);

/** Not readable yet: NFS shows another node's changes with a delay of up to a minute. */
class StateNotVisibleError extends Schema.TaggedError<StateNotVisibleError>()(
  "StateNotVisibleError",
  { owner: Schema.NullOr(Schema.String) },
) {}
const VISIBLE_AFTER_ATTEMPTS = 75;

const SAVE_ATTEMPTS = 3;

const IDENTITY = {
  GIT_AUTHOR_NAME: "rs3",
  GIT_AUTHOR_EMAIL: "rs3@localhost",
  GIT_COMMITTER_NAME: "rs3",
  GIT_COMMITTER_EMAIL: "rs3@localhost",
};

const UNFINISHED = [
  ["MERGE_HEAD", "a merge"],
  ["rebase-merge", "a rebase"],
  ["rebase-apply", "a rebase"],
  ["CHERRY_PICK_HEAD", "a cherry-pick"],
  ["REVERT_HEAD", "a revert"],
  ["sequencer", "a cherry-pick or revert"],
  ["BISECT_LOG", "a bisect"],
] as const;

/** A linked worktree on this node. */
interface Worktree {
  readonly path: string;
  readonly adminDir: string;
  readonly gitCommonDir: string;
}

/** Everything of a worktree that Git does not ignore, as object ids. */
interface Contents {
  readonly head: string;
  readonly indexTree: string;
  readonly filesTree: string;
}

const sameContents = (left: Contents, right: Contents) =>
  left.head === right.head &&
  left.indexTree === right.indexTree &&
  left.filesTree === right.filesTree;

const listed = (names: ReadonlyArray<string>) =>
  names.length > 3
    ? `${names.slice(0, 3).join(", ")} and ${names.length - 3} more`
    : names.join(", ");

const make = Effect.gen(function* () {
  const git = yield* GitVcsDriver.GitVcsDriver;
  const workflow = yield* GitWorkflowService.GitWorkflowService;
  const projections = yield* ProjectionStore.ProjectionStoreV2;
  const projects = yield* ProjectStore.ProjectStoreV2;
  const taskFolders = yield* TaskFolders.TaskFolders;
  const worktreeRestore = yield* ThreadWorktreeRestore;
  const { node: self, nodeSharing } = yield* SharedWorktrees.SharedWorktrees;
  const fileSystem = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const digest = yield* Digest.Digest;
  // The other node repeats a request whose answer it lost, also while the first still runs.
  const moves = yield* KeyedLock.make<string>();

  const provided = <A, E, R>(effect: Effect.Effect<A, E, R>) =>
    effect.pipe(
      Effect.provideService(FileSystem.FileSystem, fileSystem),
      Effect.provideService(Path.Path, path),
      Effect.provideService(Digest.Digest, digest),
    );

  const failing =
    (message: string) =>
    <A, E, R>(effect: Effect.Effect<A, E, R>) =>
      effect.pipe(
        provided,
        Effect.mapError((cause) =>
          isWorktreeMoveError(cause)
            ? cause
            : new WorktreeMoveError({ reason: "failed", message, cause }),
        ),
      );
  const refused = (message: string) => new WorktreeMoveError({ reason: "refused", message });

  const run = (
    cwd: string,
    args: ReadonlyArray<string>,
    options: Pick<GitVcsDriver.ExecuteGitInput, "env" | "stdin" | "allowNonZeroExit"> = {},
  ) =>
    git.execute({
      operation: "WorktreeMove",
      cwd,
      args: [
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "submodule.recurse=false",
        ...args,
      ],
      // Hashing and writing many or large files to a share takes as long as it takes.
      timeoutMs: null,
      maxOutputBytes: 64 * 1024 * 1024,
      ...options,
    });
  const out = (cwd: string, args: ReadonlyArray<string>, options?: Parameters<typeof run>[2]) =>
    run(cwd, args, options).pipe(Effect.map(({ stdout }) => stdout.trim()));
  const names = (cwd: string, args: ReadonlyArray<string>, options?: Parameters<typeof run>[2]) =>
    run(cwd, args, options).pipe(
      Effect.map(({ stdout }) => stdout.split("\0").filter((name) => name !== "")),
    );

  /** Runs `use` with a copy of the worktree's index, so the real one is never touched. */
  const withIndexCopy = <A, E, R>(
    worktree: Worktree,
    use: (env: NodeJS.ProcessEnv) => Effect.Effect<A, E, R>,
  ) =>
    Effect.scoped(
      Effect.gen(function* () {
        const folder = yield* fileSystem.makeTempDirectoryScoped({ prefix: "rs3-worktree-move-" });
        const copy = path.join(folder, "index");
        const index = path.join(worktree.adminDir, "index");
        const { mtime } = yield* fileSystem.stat(index);
        yield* fileSystem.copyFile(index, copy);
        // Git trusts a file's stamp only when it is older than the index, so a copy that looks
        // newer would hide an edit made right after the last `git add`.
        if (Option.isSome(mtime)) {
          const seconds = (mtime.value.getTime() - 1) / 1000;
          yield* fileSystem.utimes(copy, seconds, seconds);
        }
        return yield* use({ ...IDENTITY, GIT_INDEX_FILE: copy });
      }),
    );

  const readContents = Effect.fn("WorktreeMove.readContents")((worktree: Worktree) =>
    withIndexCopy(
      worktree,
      Effect.fnUntraced(function* (env) {
        const head = yield* out(worktree.path, ["rev-parse", "--verify", "HEAD^{commit}"]);
        const indexTree = yield* out(worktree.path, ["write-tree"], { env });
        const sparse = yield* out(
          worktree.path,
          ["config", "--type=bool", "--get", "core.sparseCheckout"],
          { allowNonZeroExit: true },
        );
        yield* run(
          worktree.path,
          ["add", "--all", ...(sparse === "true" ? ["--sparse"] : []), "--", ":/"],
          { env },
        );
        const filesTree = yield* out(worktree.path, ["write-tree"], { env });
        return { head, indexTree, filesTree } satisfies Contents;
      }),
    ),
  );

  /** The contents a saved state stands for: its files, on the branch's tip and the index. */
  const readState = Effect.fnUntraced(function* (cwd: string, stateCommit: string) {
    const [filesTree, head, indexTree] = (yield* out(cwd, [
      "rev-parse",
      "--verify",
      `${stateCommit}^{tree}`,
    ]).pipe(
      Effect.zipWith(
        out(cwd, ["rev-parse", `${stateCommit}^1`, `${stateCommit}^2^{tree}`]),
        (files, rest) => [files, ...rest.split("\n")],
      ),
    )) as [string, string, string];
    return { head, indexTree, filesTree } satisfies Contents;
  });

  const worktreeAt = Effect.fn("WorktreeMove.worktreeAt")(function* (folder: string) {
    const adminDir = yield* SharedWorktrees.worktreeAdminDir(folder).pipe(
      Effect.orElseSucceed(() => null),
    );
    if (adminDir === null) return null;
    return {
      path: folder,
      adminDir,
      gitCommonDir: yield* fileSystem.realPath(path.dirname(path.dirname(adminDir))),
    } satisfies Worktree;
  });

  // Not `requireSharing`: a node that left its group still owes the others an end to its moves.
  const requireSelf =
    self === null ? refused("This server is in no group of nodes.") : Effect.succeed(self);

  const requireSharing = Effect.fnUntraced(function* (gitCommonDir: string) {
    const node = yield* nodeSharing(gitCommonDir);
    if (node === null) {
      return yield* refused(
        "The Git repository of this worktree is not in a folder that the nodes share.",
      );
    }
    return node;
  });

  /** The worktree of a thread, or why it has none that can move. */
  const threadWorktree = Effect.fnUntraced(function* (threadId: ThreadId) {
    const thread = yield* projections.findThread(threadId);
    if (thread === null) return yield* refused("The thread was not found.");
    if (thread.worktreePath === null) return null;
    if ((yield* taskFolders.find(thread.worktreePath)) !== null) {
      return yield* refused(
        "This thread works in a folder with worktrees of several repositories. rs3 can only move one repository.",
      );
    }
    const worktree = yield* worktreeAt(path.resolve(thread.worktreePath));
    if (worktree === null) {
      return yield* refused(
        `${thread.worktreePath} is not a Git worktree, or it was deleted. Send a message to restore it, then move the thread.`,
      );
    }
    return worktree;
  });
  const requireThreadWorktree = (threadId: ThreadId) =>
    threadWorktree(threadId).pipe(
      Effect.filterOrFail(
        (worktree) => worktree !== null,
        () => refused("This thread has no worktree."),
      ),
    );

  const headBranch = (worktree: Worktree) =>
    run(worktree.path, ["symbolic-ref", "--quiet", "HEAD"], { allowNonZeroExit: true }).pipe(
      Effect.map(({ stdout }) => branchNameFromHeadRef(stdout)),
    );

  // Moves only HEAD, so nothing in the folder or the index changes and no hook runs.
  const detach = (worktree: Worktree, commit: string) =>
    run(worktree.path, ["update-ref", "--no-deref", "-m", "rs3: moved", "HEAD", commit, commit]);
  const attach = Effect.fnUntraced(function* (worktree: Worktree, branch: string) {
    const ref = `refs/heads/${branch}`;
    const head = yield* out(worktree.path, ["rev-parse", "--verify", "HEAD"]);
    const tip = yield* out(worktree.path, ["rev-parse", "--verify", "--quiet", ref], {
      allowNonZeroExit: true,
    });
    // A commit made while the branch was away belongs to it; anything else stays detached.
    if (tip !== head) {
      const forward =
        tip !== "" &&
        (yield* run(worktree.path, ["merge-base", "--is-ancestor", tip, head], {
          allowNonZeroExit: true,
        })).exitCode === 0;
      if (!forward) {
        return yield* refused(
          `The branch ${branch} changed in the meantime, so ${worktree.path} stays on commit ${head.slice(0, 12)}.`,
        );
      }
      yield* run(worktree.path, ["update-ref", "-m", "rs3: moved", ref, head, tip]);
    }
    yield* run(worktree.path, ["symbolic-ref", "-m", "rs3: moved", "HEAD", ref]);
  });

  /** Fills index and files with a saved state, from a folder that holds `from` in index and files. */
  const fill = Effect.fnUntraced(function* (worktree: Worktree, from: string | null, to: string) {
    // With `from` Git refuses to overwrite files it does not know, such as ignored ones.
    yield* run(
      worktree.path,
      from === null
        ? ["read-tree", "--reset", "-u", to]
        : ["read-tree", "-m", "-u", `${from}^{tree}`, `${to}^{tree}`],
    );
    yield* run(worktree.path, ["read-tree", "--reset", `${to}^2^{tree}`]);
    // Exits 1 for every file that differs from the index, which is the point of a saved state.
    yield* run(worktree.path, ["update-index", "-q", "--refresh"], { allowNonZeroExit: true });
  });

  const invalidate = (worktree: Worktree) =>
    git
      .invalidateRefs(worktree.gitCommonDir)
      .pipe(Effect.andThen(workflow.invalidateLocalStatus(worktree.path)), Effect.ignore);

  const otherThread = Effect.fn("WorktreeMove.otherThread")(function* (
    threadId: ThreadId,
    folder: string,
  ) {
    const real = (target: string) =>
      fileSystem.realPath(target).pipe(Effect.orElseSucceed(() => path.resolve(target)));
    const here = yield* real(folder);
    const bindings = yield* projections.getThreadWorktreePaths();
    const shells = new Map<ThreadId, OrchestrationV2ThreadShell>();
    for (const binding of bindings) {
      if (binding.threadId === threadId) continue;
      if (binding.worktreePath !== folder && (yield* real(binding.worktreePath)) !== here) continue;
      const shell = yield* projections.getThreadShell(binding.threadId);
      if (shell !== null) shells.set(shell.id, shell);
    }
    // Finished helpers and side chats stay behind with the old copy.
    const belongs = (shell: OrchestrationV2ThreadShell): boolean => {
      const parent = shell.lineage.parentThreadId;
      if (shell.lineage.relationshipToParent !== "subagent" && shell.lineage.sideChat !== true)
        return false;
      const parentShell = parent === null ? undefined : shells.get(parent);
      return parent === threadId || (parentShell !== undefined && belongs(parentShell));
    };
    const settled = new Set(["idle", "completed", "failed", "cancelled", "interrupted"]);
    return [...shells.values()].find((shell) => !belongs(shell) || !settled.has(shell.status));
  });

  /** Null when saving would lose nothing. */
  const blockedReason = Effect.fn("WorktreeMove.blockedReason")(function* (
    threadId: ThreadId,
    worktree: Worktree,
  ) {
    const { path: cwd, adminDir } = worktree;
    const other = yield* otherThread(threadId, cwd);
    if (other !== undefined) {
      return `The thread "${other.title}" uses the same worktree. Archive it, or let it finish, then move this thread.`;
    }
    for (const [file, name] of UNFINISHED) {
      if (yield* fileSystem.exists(path.join(adminDir, file)))
        return `The worktree is in the middle of ${name}. Finish or abort it, then move the thread.`;
    }
    const born = yield* run(cwd, ["rev-parse", "--verify", "--quiet", "HEAD^{commit}"], {
      allowNonZeroExit: true,
    });
    if (born.exitCode !== 0)
      return "The worktree has no commit yet. Make one, then move the thread.";
    const conflicts = yield* names(cwd, ["diff", "--name-only", "--diff-filter=U", "-z"]);
    if (conflicts.length > 0)
      return `Resolve the conflicts in ${listed(conflicts)}, then move the thread.`;
    // Git lists a repository inside the worktree as one entry, and would save only its commit id.
    const nested = (yield* names(cwd, [
      "ls-files",
      "--others",
      "--exclude-standard",
      "-z",
      "--",
      ":/",
    ])).filter((name) => name.endsWith("/"));
    if (nested.length > 0) {
      return `${listed(nested)} is a Git repository of its own inside the worktree and would not move along. Move it out of the worktree or add it to .gitignore, then move the thread.`;
    }
    const entries = yield* names(cwd, ["ls-files", "-v", "-s", "-z", "--", ":/"]);
    const hidden: Array<string> = [];
    let gitlinks = false;
    for (const entry of entries) {
      const tab = entry.indexOf("\t");
      const [tag, mode] = entry.slice(0, tab).split(" ");
      if (mode === "160000") gitlinks = true;
      if (tag !== undefined && /^(?:S|[a-z])$/.test(tag)) {
        const file = entry.slice(tab + 1);
        // A sparse checkout marks the files it leaves out the same way.
        if (yield* fileSystem.exists(path.join(cwd, file))) hidden.push(file);
      }
    }
    if (hidden.length > 0) {
      const changed = yield* withIndexCopy(worktree, (env) => {
        const stdin = `${hidden.join("\0")}\0`;
        const unmark = (flag: string) =>
          run(cwd, ["update-index", flag, "-z", "--stdin"], { env, stdin });
        return unmark("--no-assume-unchanged").pipe(
          Effect.andThen(unmark("--no-skip-worktree")),
          Effect.andThen(names(cwd, ["diff-files", "--name-only", "-z"], { env })),
        );
      });
      const edited = changed.filter((name) => hidden.includes(name));
      if (edited.length > 0) {
        return `${listed(edited)} has changes that Git was told to ignore (assume-unchanged or skip-worktree). Clear that with git update-index, then move the thread.`;
      }
    }
    if (gitlinks) {
      const changed = (yield* names(cwd, [
        "status",
        "--porcelain=v2",
        "-z",
        "--ignore-submodules=none",
      ])).flatMap((line) => {
        const [kind, , sub, ...rest] = line.split(" ");
        return kind === "1" && sub !== undefined && /^S.*[MU]/.test(sub)
          ? [rest.slice(5).join(" ")]
          : [];
      });
      if (changed.length > 0) {
        return `The submodule ${listed(changed)} has uncommitted changes. Commit and push them, then move the thread.`;
      }
      // Its objects lie with this worktree's registration, where another worktree does not look.
      const unpushed = yield* out(cwd, [
        "submodule",
        "--quiet",
        "foreach",
        "--recursive",
        'test -z "$(git rev-list -n 1 HEAD --not --remotes)" || echo "$displaypath"',
      ]);
      if (unpushed !== "") {
        return `The submodule ${listed(unpushed.split("\n"))} has commits that are not pushed. Push them, then move the thread.`;
      }
    }
    return null;
  });

  const claimError = (branch: string | null) =>
    new WorktreeMoveError({
      reason: "taken",
      message: `Another node took ${branch === null ? "the worktree" : `the branch ${branch}`} in the meantime.`,
    });

  const changeOwner = (
    gitCommonDir: string,
    read: ReadOwner,
    next: Omit<BranchOwner, "at"> | null,
  ) => changeBranchOwner(git, gitCommonDir, read, next);

  const adoptedMark = (handoffId: string) => `adopted-${handoffId}`;

  /** Ends a move on the old node after this node won it: the branch back, the record gone. */
  const takeBack = Effect.fnUntraced(function* (worktree: Worktree, handoffId: string) {
    const moved = yield* SharedWorktrees.readMovedWorktree(worktree.adminDir);
    if (moved === null || moved.handoffId !== handoffId) {
      // Saving can end between the ref and the record of it.
      yield* run(worktree.path, ["update-ref", "-d", stateRefOf(handoffId)], {
        allowNonZeroExit: true,
      });
      return;
    }
    if (moved.branch !== null && (yield* headBranch(worktree)) === null) {
      yield* attach(worktree, moved.branch).pipe(
        // The folder goes on without a branch then; the next try would find the same.
        Effect.catchIf(isWorktreeMoveError, ({ message }) => Effect.logWarning(message)),
      );
    }
    yield* SharedWorktrees.writeMovedWorktree(worktree.adminDir, null);
    yield* run(worktree.path, ["update-ref", "-d", moved.stateRef]);
    yield* invalidate(worktree);
  });

  /** Locks a worktree both nodes see for this one. A lock the user set protects it on either node. */
  const lockHere = Effect.fnUntraced(function* (
    worktree: Worktree,
    node: SharedWorktrees.WorktreeNode,
    mark: string,
  ) {
    const lock = yield* SharedWorktrees.readWorktreeLock(worktree.adminDir);
    if (lock === null || (lock.nodeId !== null && lock.nodeId !== node.id)) {
      yield* SharedWorktrees.writeWorktreeLock(
        worktree.adminDir,
        SharedWorktrees.nodeLockReason(node, mark),
      );
    }
  });

  /** `givesUp` ends a move another node began in this folder too, which only its user can decide. */
  const rollback = Effect.fnUntraced(function* (
    worktree: Worktree,
    handoffId: string,
    givesUp = false,
  ) {
    const node = yield* requireSelf;
    const moved = yield* SharedWorktrees.readMovedWorktree(worktree.adminDir);
    // Without the record the branch was never let go.
    const branch = moved?.handoffId === handoffId ? moved.branch : yield* headBranch(worktree);
    const key = moveKey({ handoffId, branch });
    const read = yield* readBranchOwner(git, worktree.gitCommonDir, key);
    const { owner } = read;
    if (owner?.moving?.handoffId === handoffId && (givesUp || owner.node.id === node.id)) {
      if (
        !(yield* changeOwner(
          worktree.gitCommonDir,
          read,
          branch === null ? null : { branch: key, node },
        ))
      )
        return "moved" as const;
    } else if (
      moved?.handoffId === handoffId &&
      // For a detached worktree this node's own claim is no record at all.
      !(owner?.node.id === node.id || (branch === null && read.objectId === null))
    ) {
      return "moved" as const;
    } else if (moved === null) {
      if (owner?.adopted === handoffId && owner.node.id !== node.id) {
        if (!(yield* changeOwner(worktree.gitCommonDir, read, { branch: key, node })))
          return yield* claimError(branch);
      }
      const lock = yield* SharedWorktrees.readWorktreeLock(worktree.adminDir);
      if (lock?.mark === adoptedMark(handoffId)) yield* lockHere(worktree, node, "back");
    }
    yield* takeBack(worktree, handoffId);
    return "rolled_back" as const;
  });

  const saveOnce = Effect.fnUntraced(function* (
    worktree: Worktree,
    handoffId: ThreadMoveId,
    node: SharedWorktrees.WorktreeNode,
  ) {
    const { path: cwd, gitCommonDir, adminDir } = worktree;
    const branch = yield* headBranch(worktree);
    const key = moveKey({ handoffId, branch });
    const before = yield* readBranchOwner(git, gitCommonDir, key);
    if (
      before.objectId !== null &&
      (before.owner?.node.id !== node.id ||
        (before.owner.moving !== undefined && before.owner.moving.handoffId !== handoffId))
    )
      return yield* claimError(branch);
    const preparing = { branch: key, node, moving: { handoffId, stateCommit: null } };
    if (!(yield* changeOwner(gitCommonDir, before, preparing))) return yield* claimError(branch);

    const contents = yield* readContents(worktree);
    const commit = (tree: string, parents: ReadonlyArray<string>, message: string) =>
      out(
        cwd,
        ["commit-tree", tree, ...parents.flatMap((parent) => ["-p", parent]), "-m", message],
        { env: IDENTITY },
      );
    const index = yield* commit(contents.indexTree, [contents.head], "rs3: staged changes");
    const stateCommit = yield* commit(
      contents.filesTree,
      [contents.head, index],
      `rs3: worktree of ${branch ?? contents.head} on ${node.name}`,
    );
    const stateRef = stateRefOf(handoffId);
    yield* run(cwd, ["update-ref", stateRef, stateCommit]);
    // Before anything is let go: all of it is there and can be read.
    yield* run(cwd, ["rev-list", "--objects", "--quiet", stateRef, "--not", contents.head]);
    if (!sameContents(yield* readState(cwd, stateCommit), contents))
      return yield* new WorktreeMoveError({
        reason: "failed",
        message: "The saved worktree does not match the folder. Nothing was moved.",
      });

    yield* SharedWorktrees.writeMovedWorktree(adminDir, {
      handoffId,
      branch,
      stateRef,
      stateCommit,
    });
    if (branch !== null) yield* detach(worktree, contents.head);
    // A server or shell that still runs may have written since.
    if (!sameContents(yield* readContents(worktree), contents)) return null;
    const ready = yield* readBranchOwner(git, gitCommonDir, key);
    if (
      ready.owner?.moving?.handoffId !== handoffId ||
      !(yield* changeOwner(gitCommonDir, ready, {
        branch: key,
        node,
        moving: { handoffId, stateCommit },
      }))
    )
      return yield* claimError(branch);
    yield* invalidate(worktree);
    return { type: "restored-worktree", branch, stateRef, stateCommit } satisfies RestoredWorktree;
  });

  const save = Effect.fnUntraced(function* (threadId: ThreadId, handoffId: ThreadMoveId) {
    const worktree = yield* requireThreadWorktree(threadId);
    const node = yield* requireSharing(worktree.gitCommonDir);
    const saved = yield* SharedWorktrees.readMovedWorktree(worktree.adminDir);
    if (saved?.handoffId === handoffId) {
      const { branch, stateRef, stateCommit } = saved;
      const { owner } = yield* readBranchOwner(git, worktree.gitCommonDir, moveKey(saved));
      const state = { type: "restored-worktree", branch, stateRef, stateCommit } as const;
      if (owner?.node.id !== node.id) return state;
      // Asked again after a crash: the same state, unless the folder changed or saving was cut short.
      if (
        owner.moving?.stateCommit === stateCommit &&
        (yield* headBranch(worktree)) === null &&
        sameContents(yield* readContents(worktree), yield* readState(worktree.path, stateCommit))
      )
        return state;
      yield* rollback(worktree, handoffId);
    }
    const reason = yield* blockedReason(threadId, worktree);
    if (reason !== null) return yield* refused(reason);
    // A thread has one move at a time, so another one of this folder ended without its rollback.
    const branch = saved?.branch ?? (yield* headBranch(worktree));
    const { owner } = yield* readBranchOwner(
      git,
      worktree.gitCommonDir,
      moveKey(saved ?? { handoffId, branch }),
    );
    const left = saved?.handoffId ?? (owner?.node.id === node.id ? owner.moving?.handoffId : null);
    if (left != null && left !== handoffId && (yield* rollback(worktree, left)) === "moved")
      return yield* claimError(branch);
    yield* SharedWorktrees.lockExistingWorktree(worktree.path, node);
    return yield* Effect.gen(function* () {
      for (let attempt = 1; attempt <= SAVE_ATTEMPTS; attempt++) {
        const state = yield* saveOnce(worktree, handoffId, node);
        if (state !== null) return state;
        yield* rollback(worktree, handoffId);
      }
      return yield* refused(
        "Files in the worktree keep changing. Stop what still writes there, then move the thread.",
      );
    }).pipe(
      Effect.onError(() =>
        rollback(worktree, handoffId).pipe(
          provided,
          Effect.catch((cause) =>
            Effect.logWarning("could not undo a worktree move that failed", { handoffId, cause }),
          ),
        ),
      ),
    );
  });

  const projectRoot = Effect.fnUntraced(function* (projectId: ProjectId) {
    const project = yield* projects.get(projectId);
    if (Option.isNone(project)) return yield* refused("The project was not found on this node.");
    const root = project.value.workspaceRoot;
    const gitCommonDir = yield* fileSystem.realPath(
      yield* out(root, ["rev-parse", "--path-format=absolute", "--git-common-dir"]),
    );
    return { root, gitCommonDir, node: yield* requireSharing(gitCommonDir) };
  });

  const markOf = (handoffId: string) => `move-${handoffId}`;

  /** The worktree an earlier try of the same move made here. */
  const restoredEarlier = Effect.fnUntraced(function* (
    gitCommonDir: string,
    handoffId: string,
    node: SharedWorktrees.WorktreeNode,
  ) {
    const registrations = yield* SharedWorktrees.listWorktreeRegistrations(gitCommonDir);
    const found = registrations.find(
      ({ lock }) => lock?.nodeId === node.id && lock.mark === markOf(handoffId),
    );
    return found === undefined
      ? null
      : { path: found.worktreePath, adminDir: found.adminDir, gitCommonDir };
  });

  /** Waits until this node reads exactly what the other one saved. Null when it is here already. */
  const awaitState = Effect.fn("WorktreeMove.awaitState")(function* (
    gitCommonDir: string,
    handoffId: string,
    workspace: RestoredWorktree,
    node: SharedWorktrees.WorktreeNode,
  ) {
    const { branch, stateRef, stateCommit } = workspace;
    const cwd = gitCommonDir;
    const gitDir = `--git-dir=${gitCommonDir}`;
    const look = Effect.gen(function* () {
      const read = yield* readBranchOwner(git, gitCommonDir, moveKey({ handoffId, branch }));
      const { owner } = read;
      if (owner?.node.id === node.id && owner.arrived?.handoffId === handoffId) return null;
      const notVisible = new StateNotVisibleError({
        owner: owner === null || owner.moving?.handoffId === handoffId ? null : owner.node.name,
      });
      if (owner?.moving?.handoffId !== handoffId || owner.moving.stateCommit !== stateCommit)
        return yield* notVisible;
      const resolve = (revision: string) =>
        out(cwd, [gitDir, "rev-parse", "--verify", "--quiet", revision], {
          allowNonZeroExit: true,
        });
      if ((yield* resolve(`${stateRef}^{commit}`)) !== stateCommit) return yield* notVisible;
      const tip = yield* resolve(`${stateCommit}^1`);
      if (branch !== null && (yield* resolve(`refs/heads/${branch}`)) !== tip)
        return yield* notVisible;
      const complete = yield* run(
        cwd,
        [gitDir, "rev-list", "--objects", "--quiet", stateCommit, "--not", tip],
        { allowNonZeroExit: true },
      );
      if (complete.exitCode !== 0) return yield* notVisible;
      return { read, from: owner.node };
    });
    return yield* look.pipe(
      Effect.retry({
        while: (error) => error._tag === "StateNotVisibleError",
        times: VISIBLE_AFTER_ATTEMPTS,
        schedule: Schedule.spaced("1 second"),
      }),
    );
  });

  const claimArrived = Effect.fnUntraced(function* (
    gitCommonDir: string,
    handoffId: string,
    workspace: RestoredWorktree,
    node: SharedWorktrees.WorktreeNode,
    waited: { readonly read: ReadOwner; readonly from: { id: EnvironmentId; name: string } },
  ) {
    const claimed = yield* changeOwner(gitCommonDir, waited.read, {
      branch: moveKey({ handoffId, branch: workspace.branch }),
      node,
      arrived: { handoffId, stateCommit: workspace.stateCommit, from: waited.from },
    });
    if (!claimed) {
      return yield* new WorktreeMoveError({
        reason: "taken",
        message: `The move was cancelled on ${waited.from.name}.`,
      });
    }
  });

  const awaitForUser = (sourceLabel: string, ...args: Parameters<typeof awaitState>) =>
    awaitState(...args).pipe(
      Effect.mapError((error) =>
        error._tag !== "StateNotVisibleError"
          ? error
          : error.owner === null
            ? new WorktreeMoveError({
                reason: "failed",
                message: `This node cannot read the worktree that ${sourceLabel} saved in the shared repository. Check that both nodes see the same folder.`,
              })
            : new WorktreeMoveError({
                reason: "taken",
                message: `The branch ${args[2].branch ?? "of the worktree"} is in use on ${error.owner}, so the move was cancelled.`,
              }),
      ),
    );

  const removeRestored = Effect.fnUntraced(function* (root: string, worktree: Worktree) {
    // Detached, its removal cannot touch the record of a branch the other node has again.
    yield* workflow.removeWorktree({ cwd: root, path: worktree.path, force: true });
  });

  const restore = Effect.fnUntraced(function* (
    input: Parameters<WorktreeMove["Service"]["restore"]>[0],
  ) {
    const { handoffId, workspace, sourceLabel } = input;
    const { branch, stateCommit } = workspace;
    const { root, gitCommonDir, node } = yield* projectRoot(input.projectId);
    const waited = yield* awaitForUser(sourceLabel, gitCommonDir, handoffId, workspace, node);
    const earlier = yield* restoredEarlier(gitCommonDir, handoffId, node);
    if (waited === null) {
      if (earlier === null || !(yield* fileSystem.exists(path.join(earlier.path, ".git")))) {
        return yield* refused("The worktree arrived here before, but its folder is gone.");
      }
      if (branch !== null && (yield* headBranch(earlier)) === null) yield* attach(earlier, branch);
      return { path: earlier.path };
    }
    // Nobody used it yet: this node only owns the branch once the folder is complete.
    if (earlier !== null) yield* removeRestored(root, earlier);
    const state = yield* readState(gitCommonDir, stateCommit);
    const created = yield* workflow.createWorktree(
      { cwd: root, refName: state.head, path: null },
      {
        folderForBranch: branch ?? "moved",
        lockMark: markOf(handoffId),
        leavesIndex: true,
      },
    );
    const worktree = yield* worktreeAt(created.worktree.path);
    if (worktree === null) return yield* refused("Git made no worktree for the thread.");
    yield* Effect.gen(function* () {
      // What a checkout hook of the project left.
      yield* run(worktree.path, ["clean", "-fdq"]);
      yield* fill(worktree, null, stateCommit);
      const links = yield* out(worktree.path, [
        "diff",
        "--raw",
        "--no-abbrev",
        state.head,
        stateCommit,
      ]);
      if (/^:(?:160000|\d+ 160000)/m.test(links))
        yield* workflow.updateWorktreeSubmodules({ cwd: root, worktreePath: worktree.path });
      if (!sameContents(yield* readContents(worktree), state)) {
        return yield* new WorktreeMoveError({
          reason: "failed",
          message: `The files on this node do not match what ${sourceLabel} saved. Check that both nodes have the same Git filters, such as Git LFS.`,
        });
      }
      yield* worktreeRestore.markSetupPending(worktree.path);
      yield* claimArrived(gitCommonDir, handoffId, workspace, node, waited);
    }).pipe(
      Effect.onError(() =>
        removeRestored(root, worktree).pipe(provided, Effect.ignore({ log: true })),
      ),
    );
    if (branch !== null) yield* attach(worktree, branch);
    yield* invalidate(worktree);
    return { path: worktree.path };
  });

  /** Brings the old folder to the returning state. False when it no longer holds what it was left with. */
  const reuse = Effect.fnUntraced(function* (
    worktree: Worktree,
    input: Parameters<WorktreeMove["Service"]["comeBack"]>[0],
    node: SharedWorktrees.WorktreeNode,
  ) {
    const { handoffId, workspace, sourceLabel } = input;
    const { gitCommonDir, adminDir } = worktree;
    const moved = yield* SharedWorktrees.readMovedWorktree(adminDir);
    const waited = yield* awaitForUser(sourceLabel, gitCommonDir, handoffId, workspace, node);
    if (waited === null) {
      // An earlier try got as far as owning the branch, here or in a new worktree.
      if ((yield* restoredEarlier(gitCommonDir, handoffId, node)) !== null) return false;
      if (moved?.handoffId !== handoffId) return moved === null;
    } else {
      if (moved === null || (yield* headBranch(worktree)) !== null) return false;
      const lock = yield* SharedWorktrees.readWorktreeLock(adminDir);
      if (lock !== null && lock.nodeId !== node.id) return false;
      const { stateCommit } = workspace;
      const state = yield* readState(worktree.path, stateCommit);
      // The state in the folder: the one it was left with, or already the returning one when an
      // earlier try of this very return ended while it filled the folder.
      const holds = yield* Effect.gen(function* () {
        for (const [file] of UNFINISHED)
          if (yield* fileSystem.exists(path.join(adminDir, file))) return null;
        const left = yield* readState(worktree.path, moved.stateCommit);
        const contents = yield* readContents(worktree);
        if (sameContents(contents, left)) return moved.stateCommit;
        if (moved.returning !== handoffId) return null;
        if (contents.filesTree === state.filesTree) return stateCommit;
        return contents.filesTree === left.filesTree ? moved.stateCommit : null;
      }).pipe(
        // The state it was left with may be gone, or the index in conflict.
        Effect.orElseSucceed(() => null),
      );
      if (holds === null) return false;
      yield* SharedWorktrees.writeMovedWorktree(adminDir, { ...moved, returning: handoffId });
      // As if everything were committed: then Git can tell an edited file from an unknown one.
      yield* run(worktree.path, ["read-tree", "--reset", `${holds}^{tree}`]);
      yield* run(worktree.path, ["update-index", "-q", "--refresh"], { allowNonZeroExit: true });
      const filled = yield* fill(worktree, holds, stateCommit).pipe(
        Effect.as(true),
        Effect.catchTags({ GitCommandError: () => Effect.succeed(false) }),
      );
      if (!filled) {
        yield* run(worktree.path, ["read-tree", "--reset", `${moved.stateCommit}^2^{tree}`]);
        yield* SharedWorktrees.writeMovedWorktree(adminDir, moved);
        return false;
      }
      yield* run(worktree.path, [
        "update-ref",
        "--no-deref",
        "-m",
        "rs3: moved",
        "HEAD",
        state.head,
      ]);
      if (!sameContents(yield* readContents(worktree), state)) return false;
      yield* SharedWorktrees.writeMovedWorktree(adminDir, {
        handoffId,
        branch: workspace.branch,
        stateRef: workspace.stateRef,
        stateCommit,
      });
      if (moved.stateRef !== workspace.stateRef)
        yield* run(worktree.path, ["update-ref", "-d", moved.stateRef]);
      yield* claimArrived(gitCommonDir, handoffId, workspace, node, waited);
    }
    if (workspace.branch !== null && (yield* headBranch(worktree)) === null)
      yield* attach(worktree, workspace.branch);
    // The other node's folder still refers to the saved state, so the ref stays.
    yield* SharedWorktrees.writeMovedWorktree(adminDir, null);
    yield* invalidate(worktree);
    return true;
  });

  const release = Effect.fnUntraced(function* (
    input: Parameters<WorktreeMove["Service"]["release"]>[0],
  ) {
    const { handoffId, workspace } = input;
    const { branch, stateRef, stateCommit } = workspace;
    const { root, gitCommonDir, node } = yield* projectRoot(input.projectId);
    const fresh = yield* restoredEarlier(gitCommonDir, handoffId, node);
    const key = moveKey({ handoffId, branch });
    const read = yield* readBranchOwner(git, gitCommonDir, key);
    const { owner } = read;
    if (owner?.node.id === node.id && owner.arrived?.handoffId === handoffId) {
      const state = yield* readState(gitCommonDir, stateCommit);
      let used = fresh;
      if (used === null) {
        // `comeBack` went on in the old folder, which stays, as if the thread had just left it.
        for (const registration of yield* SharedWorktrees.listWorktreeRegistrations(gitCommonDir)) {
          if (registration.lock?.nodeId !== node.id) continue;
          const moved = yield* SharedWorktrees.readMovedWorktree(registration.adminDir);
          const on = yield* SharedWorktrees.readHeadBranch(registration.adminDir);
          if (moved?.handoffId === handoffId || (branch !== null && on === branch)) {
            used = {
              path: registration.worktreePath,
              adminDir: registration.adminDir,
              gitCommonDir,
            };
          }
        }
        if (used !== null)
          yield* SharedWorktrees.writeMovedWorktree(used.adminDir, {
            handoffId,
            branch,
            stateRef,
            stateCommit,
          });
      }
      if (used !== null && branch !== null && (yield* headBranch(used)) !== null)
        yield* detach(used, state.head);
      const undone = yield* changeOwner(gitCommonDir, read, {
        branch: key,
        node: owner.arrived.from,
        moving: { handoffId, stateCommit },
      });
      if (!undone) return yield* claimError(branch);
    }
    if (fresh !== null) yield* removeRestored(root, fresh);
  });

  const adopt = Effect.fnUntraced(function* (
    input: Parameters<WorktreeMove["Service"]["adopt"]>[0],
  ) {
    const { handoffId, workspace, sourceLabel } = input;
    const { node } = yield* projectRoot(input.projectId);
    const worktree = yield* worktreeAt(workspace.path);
    if (worktree === null) return yield* refused(`${workspace.path} is not a Git worktree here.`);
    const branch = yield* headBranch(worktree);
    if (branch !== workspace.branch) {
      return yield* refused(
        `The worktree is on ${branch ?? "no branch"} here, but ${sourceLabel} says ${workspace.branch ?? "no branch"}.`,
      );
    }
    if (branch !== null) {
      const read = yield* readBranchOwner(git, worktree.gitCommonDir, branch);
      if (read.owner?.moving !== undefined) return yield* claimError(branch);
      const next = { branch, node, adopted: handoffId };
      if (!(yield* changeOwner(worktree.gitCommonDir, read, next)))
        return yield* claimError(branch);
    }
    yield* lockHere(worktree, node, adoptedMark(handoffId));
  });

  const abandon = Effect.fnUntraced(function* (threadId: ThreadId, handoffId: ThreadMoveId) {
    const worktree = yield* threadWorktree(threadId);
    if (worktree === null) return { branch: null };
    const node = yield* requireSelf;
    const moved = yield* SharedWorktrees.readMovedWorktree(worktree.adminDir);
    // In a folder both nodes see, the other one can have sent the thread on with a move of its own.
    const outcome = yield* rollback(worktree, moved?.handoffId ?? handoffId, true);
    yield* lockHere(worktree, node, "back");
    let branch = yield* headBranch(worktree);
    if (moved === null || outcome === "rolled_back") {
      if (branch !== null) {
        const read = yield* readBranchOwner(git, worktree.gitCommonDir, branch);
        if (!(yield* changeOwner(worktree.gitCommonDir, read, { branch, node })))
          return yield* claimError(branch);
      }
      return { branch };
    }
    if (branch === null && moved.branch !== null) {
      const base = `${moved.branch}-${node.name}`;
      const taken = new Set(yield* git.listLocalBranchNames(worktree.path));
      branch = base;
      for (let suffix = 2; taken.has(branch); suffix++) branch = `${base}-${suffix}`;
      // Made only when no other node just made it.
      yield* run(worktree.path, [
        "update-ref",
        `refs/heads/${branch}`,
        "HEAD",
        "0".repeat(moved.stateCommit.length),
      ]);
      yield* attach(worktree, branch);
      const read = yield* readBranchOwner(git, worktree.gitCommonDir, branch);
      yield* changeOwner(worktree.gitCommonDir, read, { branch, node });
    }
    yield* SharedWorktrees.writeMovedWorktree(worktree.adminDir, null);
    yield* run(worktree.path, ["update-ref", "-d", moved.stateRef]);
    yield* invalidate(worktree);
    return { branch };
  });

  const inFolderOf = <A, E, R>(threadId: ThreadId, effect: Effect.Effect<A, E, R>) =>
    projections
      .findThread(threadId)
      .pipe(
        Effect.flatMap((thread) =>
          thread?.worktreePath == null
            ? effect
            : withWorkspaceLease(path.resolve(thread.worktreePath), effect),
        ),
      );

  return WorktreeMove.of({
    check: Effect.fn("WorktreeMove.check")((threadId) =>
      Effect.gen(function* () {
        if (self === null) return "This server is in no group of nodes.";
        const worktree = yield* threadWorktree(threadId);
        if (worktree === null) return null;
        yield* requireSharing(worktree.gitCommonDir);
        return yield* blockedReason(threadId, worktree);
      }).pipe(
        Effect.catchIf(isWorktreeMoveError, (error) =>
          error.reason === "refused" ? Effect.succeed(error.message) : Effect.fail(error),
        ),
        failing("rs3 could not look at the thread's worktree."),
      ),
    ),
    save: Effect.fn("WorktreeMove.save")(({ threadId, handoffId }) =>
      moves
        .withLock(handoffId, inFolderOf(threadId, save(threadId, handoffId)))
        .pipe(failing("The worktree could not be saved in the shared repository.")),
    ),
    rollback: Effect.fn("WorktreeMove.rollback")(({ threadId, handoffId }) =>
      moves
        .withLock(
          handoffId,
          inFolderOf(
            threadId,
            requireThreadWorktree(threadId).pipe(
              Effect.flatMap((worktree) => rollback(worktree, handoffId)),
            ),
          ),
        )
        .pipe(failing("The worktree could not be given its branch back.")),
    ),
    finish: Effect.fn("WorktreeMove.finish")(({ threadId, handoffId }) =>
      Effect.gen(function* () {
        const worktree = yield* requireThreadWorktree(threadId);
        const moved = yield* SharedWorktrees.readMovedWorktree(worktree.adminDir);
        if (moved === null || moved.handoffId !== handoffId) return;
        const { owner } = yield* readBranchOwner(git, worktree.gitCommonDir, moveKey(moved));
        if (owner?.moving?.handoffId === handoffId) {
          return yield* new WorktreeMoveError({
            reason: "failed",
            message: "The other node has not taken the worktree yet.",
          });
        }
      }).pipe(failing("rs3 could not check who owns the worktree.")),
    ),
    restore: Effect.fn("WorktreeMove.restore")((input) =>
      moves
        .withLock(input.handoffId, restore(input))
        .pipe(failing("The worktree could not be restored on this node.")),
    ),
    comeBack: Effect.fn("WorktreeMove.comeBack")((input) =>
      moves
        .withLock(
          input.handoffId,
          Effect.gen(function* () {
            const { node } = yield* projectRoot(input.projectId);
            const worktree = yield* threadWorktree(input.threadId).pipe(
              Effect.catchIf(isWorktreeMoveError, () => Effect.succeed(null)),
            );
            if (
              worktree !== null &&
              (yield* inFolderOf(input.threadId, reuse(worktree, input, node)))
            )
              return { path: worktree.path, reused: true };
            return { ...(yield* restore(input)), reused: false };
          }),
        )
        .pipe(failing("The worktree could not be restored on this node.")),
    ),
    adopt: Effect.fn("WorktreeMove.adopt")((input) =>
      adopt(input).pipe(failing("The worktree could not be taken over.")),
    ),
    abandon: Effect.fn("WorktreeMove.abandon")(({ threadId, handoffId }) =>
      moves
        .withLock(handoffId, inFolderOf(threadId, abandon(threadId, handoffId)))
        .pipe(failing("The old worktree could not be given a branch.")),
    ),
    release: Effect.fn("WorktreeMove.release")((input) =>
      moves
        .withLock(input.handoffId, release(input))
        .pipe(failing("The worktree could not be handed back.")),
    ),
  });
});

export const layer = Layer.effect(WorktreeMove, make);
