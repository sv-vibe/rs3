import { assert, it } from "@effect/vitest";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { EnvironmentId, ProjectId, ThreadId, type ThreadMoveId } from "@rs3/contracts";
import * as Context from "effect/Context";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Path from "effect/Path";
import type * as Scope from "effect/Scope";

import * as ServerConfig from "../../config.ts";
import * as GitWorkflowService from "../../git/GitWorkflowService.ts";
import * as ProjectionStore from "../../orchestration-v2/ProjectionStore.ts";
import * as ProjectStore from "../../orchestration-v2/ProjectStore.ts";
import * as VcsDriverRegistry from "../../vcs/VcsDriverRegistry.ts";
import * as VcsProcess from "../../vcs/VcsProcess.ts";
import * as GitVcsDriver from "../../vcs/GitVcsDriver.ts";
import * as SharedWorktrees from "../../vcs/SharedWorktrees.ts";
import { ThreadWorktreeRestore } from "../../workspace/restoreMissingWorktree.ts";
import * as TaskFolders from "../../workspace/TaskFolders.ts";
import * as WorktreeMove from "./WorktreeMove.ts";

const layerPlatform = Layer.mergeAll(NodeServices.layer, NodeCrypto.layer);
const projectId = ProjectId.make("project");
const threadId = ThreadId.make("thread");

interface TestNode {
  readonly move: WorktreeMove.WorktreeMove["Service"];
  readonly git: GitVcsDriver.GitVcsDriver["Service"];
  /** The worktree of the thread on this node. */
  worktree: string | null;
  /** The same node, with `before` run ahead of the nth Git command of the move. */
  readonly stepping: (
    before: (command: number) => Effect.Effect<void>,
  ) => Effect.Effect<WorktreeMove.WorktreeMove["Service"], never, Scope.Scope>;
  readonly setupPending: Set<string>;
}

/** Two servers on one repository. Each has its own worktrees folder, as on two machines. */
const makeNodes = Effect.gen(function* () {
  const fs = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const root = yield* fs.realPath(yield* fs.makeTempDirectoryScoped({ prefix: "rs3-nodes-" }));
  const repository = path.join(root, "share", "shop");
  yield* fs.makeDirectory(repository, { recursive: true });

  const makeNode = Effect.fnUntraced(function* (name: string) {
    const node: SharedWorktrees.WorktreeNode = { id: EnvironmentId.make(`env-${name}`), name };
    const layerShared = Layer.succeed(SharedWorktrees.SharedWorktrees, {
      node,
      nodeSharing: () => Effect.succeed(node),
    });
    const layerGit = GitWorkflowService.layerGitOnly.pipe(
      Layer.provide(VcsDriverRegistry.layer),
      Layer.provide(VcsProcess.layer),
      Layer.provideMerge(GitVcsDriver.layer),
      Layer.provideMerge(ServerConfig.layerTest(root, path.join(root, name))),
      Layer.provideMerge(layerShared),
      Layer.provideMerge(layerPlatform),
    );
    const services = yield* Layer.build(Layer.fresh(layerGit));
    const setupPending = new Set<string>();
    const result: TestNode = {
      git: Context.get(services, GitVcsDriver.GitVcsDriver),
      move: null as never,
      worktree: null,
      setupPending,
      stepping: (before) => makeMove(before),
    };
    // The move reads the thread and its project here, and nothing else of these services.
    const layerThread = Layer.mergeAll(
      Layer.succeed(ProjectionStore.ProjectionStoreV2, {
        findThread: () => Effect.sync(() => ({ id: threadId, worktreePath: result.worktree })),
        getThreadWorktreePaths: () => Effect.succeed([]),
      } as unknown as ProjectionStore.ProjectionStoreV2["Service"]),
      Layer.succeed(ProjectStore.ProjectStoreV2, {
        get: () => Effect.succeedSome({ workspaceRoot: repository }),
      } as unknown as ProjectStore.ProjectStoreV2["Service"]),
      Layer.succeed(TaskFolders.TaskFolders, {
        find: () => Effect.succeed(null),
      } as unknown as TaskFolders.TaskFolders["Service"]),
      Layer.succeed(ThreadWorktreeRestore, {
        markSetupPending: (worktree: string) => Effect.sync(() => setupPending.add(worktree)),
      } as unknown as ThreadWorktreeRestore["Service"]),
    );
    const makeMove = Effect.fnUntraced(function* (
      before: (command: number) => Effect.Effect<void>,
    ) {
      let command = 0;
      const counted = <A, E, R>(effect: Effect.Effect<A, E, R>) =>
        Effect.suspend(() => before(command++)).pipe(Effect.andThen(effect));
      const git = Context.get(services, GitVcsDriver.GitVcsDriver);
      const workflow = Context.get(services, GitWorkflowService.GitWorkflowService);
      const context = yield* Layer.build(
        WorktreeMove.layer.pipe(
          Layer.provide(layerThread),
          Layer.provide(
            Layer.succeedContext(
              services.pipe(
                Context.add(GitVcsDriver.GitVcsDriver, {
                  ...git,
                  execute: (input) => counted(git.execute(input)),
                }),
                Context.add(GitWorkflowService.GitWorkflowService, {
                  ...workflow,
                  createWorktree: (...args) => counted(workflow.createWorktree(...args)),
                  removeWorktree: (...args) => counted(workflow.removeWorktree(...args)),
                }),
              ),
            ),
          ),
        ),
      );
      return Context.get(context, WorktreeMove.WorktreeMove);
    });
    return Object.assign(result, { move: yield* makeMove(() => Effect.void) });
  });

  const a = yield* makeNode("alpha");
  const b = yield* makeNode("beta");
  const git = (cwd: string, ...args: ReadonlyArray<string>) =>
    a.git
      .execute({ operation: "test", cwd, args })
      .pipe(Effect.map(({ stdout }) => stdout.replace(/\n$/, "")));
  const write = (file: string, text: string) => fs.writeFileString(file, text);

  yield* git(repository, "init", "--quiet", "--initial-branch=main");
  yield* git(repository, "config", "user.name", "Test");
  yield* git(repository, "config", "user.email", "test@example.com");
  yield* write(path.join(repository, ".gitignore"), "data/\n");
  for (const name of ["both", "deleted", "removed", "unstaged"])
    yield* write(path.join(repository, name), `${name}\n`);
  yield* git(repository, "add", ".");
  yield* git(repository, "commit", "--quiet", "-m", "first");

  /** What the user has in a worktree, as Git shows it, with every file Git does not ignore. */
  const look = Effect.fnUntraced(function* (worktree: string) {
    const files = (yield* git(
      worktree,
      "ls-files",
      "--cached",
      "--others",
      "--exclude-standard",
      "--deduplicate",
    )).split("\n");
    return {
      branch: yield* git(worktree, "branch", "--show-current"),
      head: yield* git(worktree, "rev-parse", "HEAD"),
      status: yield* git(worktree, "status", "--porcelain"),
      staged: yield* git(worktree, "diff", "--cached"),
      files: yield* Effect.forEach(files, (file) =>
        fs.readFileString(path.join(worktree, file)).pipe(
          Effect.orElseSucceed(() => null),
          Effect.map((text) => [file, text] as const),
        ),
      ),
    };
  });

  /** The thread's worktree on A, with a commit of its own and every kind of change. */
  const start = Effect.fnUntraced(function* (branch: string) {
    const { worktree } = yield* a.git.createWorktree({
      cwd: repository,
      refName: "main",
      newRefName: branch,
      path: null,
    });
    a.worktree = worktree.path;
    b.worktree = null;
    const at = (name: string) => path.join(worktree.path, name);
    yield* write(at("committed"), "committed\n");
    yield* git(worktree.path, "add", "committed");
    yield* git(worktree.path, "commit", "--quiet", "-m", "second");
    yield* write(at("both"), "staged\n");
    yield* git(worktree.path, "add", "both");
    yield* write(at("both"), "staged, then edited\n");
    yield* write(at("unstaged"), "edited\n");
    yield* git(worktree.path, "rm", "--quiet", "removed");
    yield* fs.remove(at("deleted"));
    yield* write(at("untracked"), "untracked\n");
    yield* fs.makeDirectory(at("data"));
    yield* write(at("data/large"), "ignored\n");
    return worktree.path;
  });
  return { a, b, fs, path, repository, git, write, look, start };
});

const handoff = (name: string) => name as ThreadMoveId;

// A dead server runs no cleanup either: from then on every command fails.
const diesAt = (last: number) => (command: number) =>
  command < last ? Effect.void : Effect.die("The server died.");

it.live("moves a worktree to another node and back", () =>
  Effect.gen(function* () {
    const { a, b, fs, path, look, write, git, start, repository } = yield* makeNodes;
    const old = yield* start("feature");
    const before = yield* look(old);
    assert.strictEqual(before.branch, "feature");

    assert.isNull(yield* a.move.check(threadId));
    const sent = yield* a.move.save({ threadId, handoffId: handoff("there") });
    const { path: moved } = yield* b.move.restore({
      handoffId: handoff("there"),
      projectId,
      workspace: sent,
      sourceLabel: "alpha",
    });
    b.worktree = moved;
    yield* a.move.finish({ threadId, handoffId: handoff("there") });

    assert.deepStrictEqual(yield* look(moved), before);
    assert.include(path.basename(moved), "beta");
    assert.isFalse(yield* fs.exists(path.join(moved, "data")), "ignored files stay behind");
    assert.isTrue(b.setupPending.has(moved));
    // The new node owns the branch: the old one can neither go on nor take the branch elsewhere.
    assert.strictEqual(yield* a.move.rollback({ threadId, handoffId: handoff("there") }), "moved");
    assert.strictEqual((yield* look(old)).branch, "");

    yield* git(moved, "commit", "--quiet", "--all", "-m", "third");
    yield* fs.remove(path.join(moved, "untracked"));
    yield* write(path.join(moved, "new"), "made on beta\n");
    const changed = yield* look(moved);
    const back = yield* b.move.save({ threadId, handoffId: handoff("back") });
    const returned = yield* a.move.comeBack({
      threadId,
      handoffId: handoff("back"),
      projectId,
      workspace: back,
      sourceLabel: "beta",
    });
    assert.deepStrictEqual(returned, { path: old, reused: true });
    assert.deepStrictEqual(yield* look(old), changed);
    assert.strictEqual(yield* fs.readFileString(path.join(old, "data/large")), "ignored\n");

    // It leaves again, and somebody edits the folder on beta meanwhile: that edit is not lost.
    yield* write(path.join(moved, "new"), "edited after it left\n");
    const again = yield* a.move.save({ threadId, handoffId: handoff("again") });
    const fresh = yield* b.move.comeBack({
      threadId,
      handoffId: handoff("again"),
      projectId,
      workspace: again,
      sourceLabel: "alpha",
    });
    assert.isFalse(fresh.reused);
    assert.deepStrictEqual(yield* look(fresh.path), changed);
    assert.strictEqual(yield* fs.readFileString(path.join(moved, "new")), "edited after it left\n");

    // Deleting the old copies takes their folders and nothing of the other node.
    yield* a.git.removeWorktree({ cwd: repository, path: old, force: true });
    yield* b.git.removeWorktree({ cwd: repository, path: moved, force: true });
    assert.deepStrictEqual(yield* look(fresh.path), changed);
    assert.strictEqual(yield* git(repository, "for-each-ref", "refs/rs3/moves"), "");
  }).pipe(Effect.scoped, Effect.provide(layerPlatform)),
);

it.live("goes on after a crash at any step, with one owner and nothing lost", () =>
  Effect.gen(function* () {
    const { a, b, look, start, git, write, repository } = yield* makeNodes;
    const old = yield* start("feature");
    const before = yield* look(old);
    const crash = <A, E>(effect: Effect.Effect<A, E>) =>
      Effect.exit(effect).pipe(Effect.map(Exit.isSuccess));

    // The old node: a move goes on, can be undone, or makes way for the next one.
    for (let calls = 0, done = false; !done; calls++) {
      const first = handoff(`save-${calls}`);
      done = yield* crash((yield* a.stepping(diesAt(calls))).save({ threadId, handoffId: first }));
      const next = handoff(`next-${calls}`);
      yield* a.move.save({ threadId, handoffId: next });
      assert.strictEqual(yield* a.move.rollback({ threadId, handoffId: next }), "rolled_back");
      assert.deepStrictEqual(yield* look(old), before, `replaced after ${calls} commands`);
      const handoffId = handoff(`again-${calls}`);
      yield* crash((yield* a.stepping(diesAt(calls))).save({ threadId, handoffId }));
      if (calls % 2 === 1) {
        const sent = yield* a.move.save({ threadId, handoffId });
        assert.strictEqual(yield* git(repository, "rev-parse", sent.stateRef), sent.stateCommit);
      }
      assert.strictEqual(yield* a.move.rollback({ threadId, handoffId }), "rolled_back");
      assert.deepStrictEqual(yield* look(old), before, `after ${calls} commands`);
    }

    // The new node: trying again gives the whole worktree, and undoing leaves it to the old one.
    for (let calls = 0, done = false; !done; calls++) {
      const handoffId = handoff(`restore-${calls}`);
      const workspace = yield* a.move.save({ threadId, handoffId });
      const input = { handoffId, projectId, workspace, sourceLabel: "alpha" };
      done = yield* crash((yield* b.stepping(diesAt(calls))).restore(input));
      if (calls % 2 === 0) {
        const { path } = yield* b.move.restore(input);
        assert.deepStrictEqual(yield* look(path), before, `after ${calls} commands`);
        assert.strictEqual(yield* a.move.rollback({ threadId, handoffId }), "moved");
      }
      const dying = yield* b.stepping(diesAt(calls % 7));
      yield* crash(dying.release({ handoffId, projectId, workspace }));
      yield* b.move.release({ handoffId, projectId, workspace });
      assert.strictEqual(yield* a.move.rollback({ threadId, handoffId }), "rolled_back");
      assert.deepStrictEqual(yield* look(old), before, `undone after ${calls} commands`);
      assert.lengthOf((yield* git(repository, "worktree", "list")).split("\n"), 2);
    }

    // The way back: the old folder, with its ignored files, is still the one that goes on.
    for (let calls = 0, done = false; !done; calls += 3) {
      const there = handoff(`there-${calls}`);
      const sent = yield* a.move.save({ threadId, handoffId: there });
      const source = { projectId, sourceLabel: "alpha" };
      const { path } = yield* b.move.restore({ handoffId: there, workspace: sent, ...source });
      b.worktree = path;
      yield* write(`${path}/unstaged`, `edited ${calls}\n`);
      yield* write(`${path}/new-${calls}`, "new\n");
      const changed = yield* look(path);
      const handoffId = handoff(`back-${calls}`);
      const workspace = yield* b.move.save({ threadId, handoffId });
      const input = { threadId, handoffId, workspace, projectId, sourceLabel: "beta" };
      done = yield* crash((yield* a.stepping(diesAt(calls))).comeBack(input));
      const back = yield* a.move.comeBack(input);
      assert.deepStrictEqual(back, { path: old, reused: true }, `after ${calls} commands`);
      assert.deepStrictEqual(yield* look(old), changed, `after ${calls} commands`);
      yield* b.git.removeWorktree({ cwd: repository, path, force: true });
    }
    assert.strictEqual(yield* git(repository, "for-each-ref", "refs/rs3/moves"), "");
  }).pipe(Effect.scoped, Effect.provide(layerPlatform)),
);

it.live("lets one of two nodes win when one takes a worktree and the other takes it back", () =>
  Effect.gen(function* () {
    const { a, b, look, start } = yield* makeNodes;
    const old = yield* start("feature");
    const before = yield* look(old);
    const outcomes = new Set<string>();
    for (let start = 1; outcomes.size < 2; start++) {
      const handoffId = handoff(`race-${start}`);
      const workspace = yield* a.move.save({ threadId, handoffId });
      const undoing = yield* Deferred.make<"rolled_back" | "moved">();
      const racing = yield* b.stepping((command) =>
        command === start
          ? a.move
              .rollback({ threadId, handoffId })
              .pipe(Effect.orDie, Deferred.into(undoing), Effect.forkDetach, Effect.asVoid)
          : Effect.void,
      );
      const input = { handoffId, projectId, workspace, sourceLabel: "alpha" };
      const restored = yield* Effect.exit(racing.restore(input));
      const undone = yield* Deferred.await(undoing);
      outcomes.add(undone);
      assert.strictEqual(undone === "moved", Exit.isSuccess(restored));
      if (Exit.isSuccess(restored)) {
        assert.deepStrictEqual(yield* look(restored.value.path), before);
        yield* b.move.release({ handoffId, projectId, workspace });
        assert.strictEqual(yield* a.move.rollback({ threadId, handoffId }), "rolled_back");
      }
      assert.deepStrictEqual(yield* look(old), before);
    }
    assert.strictEqual(outcomes.size, 2, "each node won at least once");
  }).pipe(Effect.scoped, Effect.provide(layerPlatform)),
);

it.live("lets the old folder go on by itself, or both nodes use one folder in turn", () =>
  Effect.gen(function* () {
    const { a, b, fs, path, look, start, git, repository } = yield* makeNodes;
    const old = yield* start("feature");
    const before = yield* look(old);
    const handoffId = handoff("gone");
    const workspace = yield* a.move.save({ threadId, handoffId });
    const input = { handoffId, projectId, workspace, sourceLabel: "alpha" };
    const { path: there } = yield* b.move.restore(input);
    // Beta is given up, though it still runs: alpha goes on with its files on a branch of its own.
    const { branch } = yield* a.move.abandon({ threadId, handoffId });
    assert.strictEqual(branch, "feature-alpha");
    assert.deepStrictEqual(yield* look(old), { ...before, branch: "feature-alpha" });
    assert.deepStrictEqual(yield* look(there), before);

    // Both see this folder: whoever has the thread is the one that can move and remove it.
    const same = { type: "same-worktree", path: old, branch: "feature-alpha" } as const;
    const adopt = (name: string) =>
      b.move.adopt({
        handoffId: handoff(name),
        projectId,
        workspace: same,
        sourceLabel: "alpha",
      });
    const movesOn = Effect.fnUntraced(function* (name: string) {
      const input = { threadId, handoffId: handoff(name) };
      yield* a.move.save(input);
      assert.strictEqual(yield* a.move.rollback(input), "rolled_back");
    });
    yield* adopt("failed");
    assert.strictEqual(
      yield* a.move.rollback({ threadId, handoffId: handoff("failed") }),
      "rolled_back",
    );
    yield* movesOn("after-failed");
    yield* adopt("given-up");
    // Beta sends it on, and is gone before anybody took it.
    b.worktree = old;
    yield* b.move.save({ threadId, handoffId: handoff("sent-on") });
    yield* a.move.abandon({ threadId, handoffId: handoff("given-up") });
    assert.deepStrictEqual(yield* look(old), { ...before, branch: "feature-alpha" });
    yield* movesOn("after-given-up");
    yield* adopt("arrives");
    const remove = { cwd: repository, path: old, force: true };
    yield* Effect.flip(a.git.removeWorktree(remove));
    assert.isTrue(yield* fs.exists(path.join(old, ".git")));
    yield* b.git.removeWorktree(remove);
    yield* b.git.removeWorktree({ cwd: repository, path: there, force: true });
    assert.strictEqual(yield* git(repository, "for-each-ref", "refs/rs3/branch-owners"), "");
  }).pipe(Effect.scoped, Effect.provide(layerPlatform)),
);

it.live("refuses a worktree whose work would not all move", () =>
  Effect.gen(function* () {
    const { a, fs, path, git, look, start, write } = yield* makeNodes;
    const worktree = yield* start("feature");
    const at = (name: string) => path.join(worktree, name);
    const refuses = Effect.fnUntraced(function* (part: string) {
      const before = yield* look(worktree);
      assert.include(yield* a.move.check(threadId), part);
      const error = yield* Effect.flip(a.move.save({ threadId, handoffId: handoff("no") }));
      assert.include(error.message, part);
      assert.deepStrictEqual(yield* look(worktree), before);
    });

    yield* fs.makeDirectory(at("inner"));
    yield* git(at("inner"), "init", "--quiet");
    yield* refuses("inner/ is a Git repository of its own");
    yield* fs.remove(at("inner"), { recursive: true });

    yield* git(worktree, "update-index", "--assume-unchanged", "committed");
    assert.isNull(yield* a.move.check(threadId), "marked but unchanged");
    yield* write(at("committed"), "hidden edit\n");
    yield* refuses("committed has changes that Git was told to ignore");
    yield* git(worktree, "update-index", "--no-assume-unchanged", "committed");

    yield* git(worktree, "commit", "--quiet", "--all", "-m", "mine");
    yield* git(worktree, "checkout", "--quiet", "-b", "other", "main");
    yield* write(at("both"), "theirs\n");
    yield* git(worktree, "commit", "--quiet", "--all", "-m", "theirs");
    yield* git(worktree, "merge", "--no-commit", "--strategy=ours", "feature");
    yield* refuses("in the middle of a merge");
  }).pipe(Effect.scoped, Effect.provide(layerPlatform)),
);
