import type { ProjectId, ThreadId, ThreadMoveId, ThreadMoveWorkspace } from "@rs3/contracts";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import { constant } from "effect/Function";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";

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
     * On the old node: ends a move that did not arrive and gives the worktree its branch back.
     * `moved` means the other node has it already, and this node must not go on.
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
     * worktree from now on. The old node calls neither `save` nor `finish`.
     */
    readonly adopt: (input: {
      readonly projectId: ProjectId;
      readonly workspace: SameWorktree;
      readonly sourceLabel: string;
    }) => Effect.Effect<void, WorktreeMoveError>;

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

const notYet = constant(
  Effect.fail(
    new WorktreeMoveError({
      reason: "refused",
      message: "Moving worktrees between nodes is not available yet.",
    }),
  ),
);

export const layer = Layer.succeed(
  WorktreeMove,
  WorktreeMove.of({
    check: constant(Effect.succeed("Moving worktrees between nodes is not available yet.")),
    save: notYet,
    rollback: notYet,
    finish: notYet,
    restore: notYet,
    comeBack: notYet,
    adopt: notYet,
    release: notYet,
  }),
);
