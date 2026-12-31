// Which node may work on a branch of a repository that several nodes share. Git's own "already
// checked out" check does not hold when two nodes add a worktree at once, and says nothing while a
// thread moves. A ref per branch holds the answer, changed only by compare-and-swap, which Git makes
// atomic for all nodes with a lock file.
import { EnvironmentId, GitCommandError } from "@rs3/contracts";
import * as Clock from "effect/Clock";
import * as Digest from "effect/crypto/Digest";
import * as Hex from "effect/encoding/Hex";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

import type * as GitVcsDriver from "./GitVcsDriver.ts";
import {
  listWorktreeRegistrations,
  type MovedWorktree,
  readHeadBranch,
  readMovedWorktree,
  type WorktreeNode,
} from "./SharedWorktrees.ts";

const NodeRef = Schema.Struct({ id: EnvironmentId, name: Schema.String });

export const BranchOwner = Schema.Struct({
  /** The branch, or the move's own key for a detached worktree. */
  branch: Schema.String,
  /** Who owns it; during a move, the node it leaves. */
  node: NodeRef,
  /** Milliseconds since 1970, by the clock of the node that wrote it. */
  at: Schema.Number,
  /** Set while it moves: the new node takes it only with exactly this saved state. */
  moving: Schema.optionalKey(
    Schema.Struct({ handoffId: Schema.String, stateCommit: Schema.NullOr(Schema.String) }),
  ),
  /** The move that brought it to `node`, and where from, for undoing that. */
  arrived: Schema.optionalKey(
    Schema.Struct({ handoffId: Schema.String, stateCommit: Schema.String, from: NodeRef }),
  ),
  /** The move that handed `node` a worktree both nodes see. The old one takes it back by this. */
  adopted: Schema.optionalKey(Schema.String),
});
export type BranchOwner = typeof BranchOwner.Type;

const BranchOwnerJson = Schema.fromJsonString(BranchOwner);
const encodeOwner = Schema.encodeEffect(BranchOwnerJson);
const decodeOwner = Schema.decodeUnknownOption(BranchOwnerJson);

/** The state last read, which a change must still find. */
export interface ReadOwner {
  readonly ref: string;
  /** Null when nobody owns the branch. */
  readonly objectId: string | null;
  /** Null too for a record a newer rs3 wrote. */
  readonly owner: BranchOwner | null;
}

/** What a move is recorded under: its branch, or for a detached worktree a name of its own. */
export const moveKey = (move: Pick<MovedWorktree, "handoffId" | "branch">) =>
  move.branch ?? `detached/${move.handoffId}`;

type Git = Pick<GitVcsDriver.GitVcsDriver["Service"], "execute">;

const run = (
  git: Git,
  gitCommonDir: string,
  args: ReadonlyArray<string>,
  options: { readonly stdin?: string; readonly allowNonZeroExit?: boolean } = {},
) =>
  git.execute({
    operation: "GitVcsDriver.branchOwner",
    cwd: gitCommonDir,
    // Named, as `safe.bareRepository=explicit` refuses to find it. The repository's own hooks have
    // no part in rs3's refs.
    args: [`--git-dir=${gitCommonDir}`, "-c", "core.hooksPath=/dev/null", ...args],
    ...options,
  });

export const readBranchOwner = Effect.fn("branchOwner.read")(function* (
  git: Git,
  gitCommonDir: string,
  branch: string,
): Effect.fn.Return<ReadOwner, GitCommandError, Digest.Digest> {
  const digest = yield* Digest.Digest;
  // Hashed, as the refs of `a` and `a/b` cannot exist together, and one of the branches may be gone.
  const hash = Hex.encode(
    yield* digest.digest(Digest.sha256, new TextEncoder().encode(branch)).pipe(Effect.orDie),
  );
  const ref = `refs/rs3/branch-owners/${hash.slice(0, 40)}`;
  const found = yield* run(git, gitCommonDir, ["rev-parse", "--verify", "--quiet", ref], {
    allowNonZeroExit: true,
  });
  const objectId = found.stdout.trim();
  if (found.exitCode !== 0 || objectId === "") return { ref, objectId: null, owner: null };
  const record = yield* run(git, gitCommonDir, ["cat-file", "blob", objectId]);
  return { ref, objectId, owner: Option.getOrNull(decodeOwner(record.stdout)) };
});

/** False when somebody else changed the owner since `read`. */
export const changeBranchOwner = Effect.fn("branchOwner.change")(function* (
  git: Git,
  gitCommonDir: string,
  read: ReadOwner,
  next: Omit<BranchOwner, "at"> | null,
) {
  let objectId = "";
  if (next !== null) {
    const record = yield* encodeOwner({ ...next, at: yield* Clock.currentTimeMillis }).pipe(
      Effect.orDie,
    );
    objectId = (yield* run(git, gitCommonDir, ["hash-object", "-w", "--stdin"], {
      stdin: record,
    })).stdout.trim();
  }
  if (objectId === (read.objectId ?? "")) return true;
  const previous = read.objectId ?? "0".repeat(objectId.length);
  const result = yield* run(
    git,
    gitCommonDir,
    next === null
      ? ["update-ref", "-d", read.ref, previous]
      : ["update-ref", read.ref, objectId, previous],
    { allowNonZeroExit: true },
  );
  if (result.exitCode === 0) return true;
  const now = yield* run(git, gitCommonDir, ["rev-parse", "--verify", "--quiet", read.ref], {
    allowNonZeroExit: true,
  });
  if (now.stdout.trim() !== (read.objectId ?? "")) return false;
  return yield* new GitCommandError({
    operation: "GitVcsDriver.branchOwner",
    command: "git update-ref",
    cwd: gitCommonDir,
    detail: "Could not record which node uses the branch.",
    exitCode: result.exitCode,
    stderrLength: result.stderr.length,
  });
});

const notRead = <A, E, R>(effect: Effect.Effect<A, E, R>, gitCommonDir: string) =>
  effect.pipe(
    Effect.mapError(
      (cause) =>
        new GitCommandError({
          operation: "GitVcsDriver.branchOwner",
          command: "git worktree list",
          cwd: gitCommonDir,
          detail: "Could not read which worktrees use the branch.",
          cause,
        }),
    ),
  );

const isCheckedOut = Effect.fn("branchOwner.isCheckedOut")(function* (
  gitCommonDir: string,
  branch: string,
) {
  const registrations = yield* listWorktreeRegistrations(gitCommonDir);
  const heads = yield* Effect.forEach(registrations, ({ adminDir }) => readHeadBranch(adminDir), {
    concurrency: 8,
  });
  return heads.includes(branch);
}, notRead);

/**
 * Whether the branch is under way. A claim of this node that none of its worktrees stands behind is
 * what a move left that failed and whose folder was then deleted.
 */
export const isMovingBranch = Effect.fn("branchOwner.isMoving")(function* (
  gitCommonDir: string,
  { node, moving, branch }: BranchOwner,
  nodeId: string,
) {
  if (moving === undefined) return false;
  if (node.id !== nodeId) return true;
  for (const { adminDir } of yield* listWorktreeRegistrations(gitCommonDir)) {
    if ((yield* readMovedWorktree(adminDir))?.handoffId === moving.handoffId) return true;
    if ((yield* readHeadBranch(adminDir)) === branch) return true;
  }
  return false;
}, notRead);

// Between the claim and Git's registration of the worktree lies no more than starting Git.
const CLAIM_SETTLES_MS = 10 * 60_000;

/**
 * Takes `branch` for `node` before it gets a worktree there. Fails with a message for the user when
 * another node has it. An owner without a worktree on the branch is a leftover, as branches are also
 * renamed and worktrees deleted by hand. Returns whether the branch is newly this node's.
 */
export const claimBranch = Effect.fn("branchOwner.claim")(function* (
  git: Git,
  gitCommonDir: string,
  branch: string,
  node: WorktreeNode,
) {
  const refuse = (detail: string) =>
    new GitCommandError({
      operation: "GitVcsDriver.createWorktree",
      command: "git worktree add",
      cwd: gitCommonDir,
      detail,
    });
  const read = yield* readBranchOwner(git, gitCommonDir, branch);
  const { owner } = read;
  if (owner === null && read.objectId !== null) {
    return yield* refuse(
      `The branch ${branch} is in use on a node with a newer rs3. Update rs3 on this node.`,
    );
  }
  if (owner !== null) {
    if (yield* isMovingBranch(gitCommonDir, owner, node.id)) {
      return yield* refuse(
        `The branch ${branch} is moving from ${owner.node.name} to another node. Wait until that is done, or choose another branch.`,
      );
    }
    if (owner.node.id === node.id && owner.moving === undefined) return false;
    const age = (yield* Clock.currentTimeMillis) - owner.at;
    if (
      owner.node.id !== node.id &&
      (Math.abs(age) < CLAIM_SETTLES_MS || (yield* isCheckedOut(gitCommonDir, branch)))
    ) {
      return yield* refuse(
        `The branch ${branch} is in use on ${owner.node.name}. Choose another branch, or move that thread here.`,
      );
    }
  }
  if (!(yield* changeBranchOwner(git, gitCommonDir, read, { branch, node }))) {
    return yield* refuse(`Another node just took the branch ${branch}. Choose another branch.`);
  }
  return true;
});

/** Gives `branch` up when `node` owns it. A branch that moves keeps its record. */
export const releaseBranch = Effect.fn("branchOwner.release")(function* (
  git: Git,
  gitCommonDir: string,
  branch: string,
  nodeId: string,
) {
  const read = yield* readBranchOwner(git, gitCommonDir, branch);
  if (read.owner?.node.id !== nodeId) return;
  if (yield* isMovingBranch(gitCommonDir, read.owner, nodeId)) return;
  yield* changeBranchOwner(git, gitCommonDir, read, null);
});

/**
 * What a removed worktree of `nodeId` leaves in the shared repository: read before Git forgets it,
 * to be run once it is gone. It never fails, as the worktree is gone by then.
 */
export const prepareWorktreeRelease = Effect.fn("branchOwner.prepareWorktreeRelease")(function* (
  git: Git,
  gitCommonDir: string,
  adminDir: string,
  nodeId: string,
) {
  const branch = yield* readHeadBranch(adminDir);
  const moved = yield* readMovedWorktree(adminDir).pipe(Effect.orElseSucceed(() => null));
  return Effect.gen(function* () {
    if (branch !== null) yield* releaseBranch(git, gitCommonDir, branch, nodeId);
    if (moved === null) return;
    const { owner } = yield* readBranchOwner(git, gitCommonDir, moveKey(moved));
    // Until the thread arrived, the saved state is the only copy of its work.
    if (owner?.moving?.handoffId === moved.handoffId) return;
    yield* run(git, gitCommonDir, ["update-ref", "-d", moved.stateRef]);
  }).pipe(
    Effect.catch((cause) =>
      Effect.logWarning("could not release the branch of a removed worktree", { cause }),
    ),
  );
});
