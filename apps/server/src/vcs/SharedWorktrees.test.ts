import { assert, it } from "@effect/vitest";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { EnvironmentId } from "@rs3/contracts";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Path from "effect/Path";
import * as SqlClient from "effect/sql/SqlClient";

import * as ServerConfig from "../config.ts";
import * as SqlitePersistence from "../persistence/Sqlite.ts";
import * as GitVcsDriver from "./GitVcsDriver.ts";
import * as SharedWorktrees from "./SharedWorktrees.ts";

const layerPlatform = Layer.mergeAll(NodeServices.layer, NodeCrypto.layer);

/** Two servers on one repository, both with the same home, so they would choose the same folders. */
const makeNodes = Effect.gen(function* () {
  const fs = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const root = yield* fs.realPath(yield* fs.makeTempDirectoryScoped({ prefix: "rs3-shared-" }));
  const repository = path.join(root, "shop");
  yield* fs.makeDirectory(repository);
  let shared = true;
  const makeNode = Effect.fnUntraced(function* (name: string) {
    const node = { id: EnvironmentId.make(`env-${name}`), name };
    const services = yield* Layer.build(
      Layer.fresh(
        GitVcsDriver.layer.pipe(
          Layer.provide(ServerConfig.layerTest(root, path.join(root, "home"))),
          Layer.provide(
            Layer.succeed(SharedWorktrees.SharedWorktrees, {
              node,
              nodeSharing: () => Effect.sync(() => (shared ? node : null)),
            }),
          ),
          Layer.provide(layerPlatform),
        ),
      ),
    );
    return Context.get(services, GitVcsDriver.GitVcsDriver);
  });
  const a = yield* makeNode("alpha");
  const b = yield* makeNode("beta");
  const git = (...args: ReadonlyArray<string>) =>
    a
      .execute({ operation: "test", cwd: repository, args })
      .pipe(Effect.map(({ stdout }) => stdout.trim()));
  yield* git("init", "--quiet", "--initial-branch=main");
  yield* git("config", "user.name", "Test");
  yield* git("config", "user.email", "test@example.com");
  yield* git("commit", "--quiet", "--allow-empty", "-m", "first");
  const add = (node: GitVcsDriver.GitVcsDriver["Service"], branch: string, path: string | null) =>
    node
      .createWorktree({ cwd: repository, refName: "main", newRefName: branch, path })
      .pipe(Effect.map(({ worktree }) => worktree.path));
  /** Runs `effect` as a node that does not see `folder`, which is on the other one's disk. */
  const without = <A, E, R>(folder: string, effect: Effect.Effect<A, E, R>) =>
    fs
      .rename(folder, `${folder}.elsewhere`)
      .pipe(
        Effect.andThen(effect),
        Effect.ensuring(fs.rename(`${folder}.elsewhere`, folder).pipe(Effect.orDie)),
      );
  const stopSharing = Effect.sync(() => {
    shared = false;
  });
  return { a, b, fs, path, repository, git, add, without, stopSharing };
});

it.live("keeps the worktrees of other nodes, whose folders are not visible here", () =>
  Effect.gen(function* () {
    const { a, b, fs, path, repository, git, add, without, stopSharing } = yield* makeNodes;
    const cwd = repository;
    const onA = yield* add(a, "feature/a", null);
    const list = git("worktree", "list", "--porcelain");
    const registered = yield* list;
    assert.include(registered, "locked rs3 on alpha");

    // A thread on B has the same path on its own disk, and its folder is gone.
    yield* without(
      onA,
      Effect.gen(function* () {
        yield* b.pruneWorktrees({ cwd, worktreePath: onA });
        yield* b.removeWorktree({ cwd, path: onA, force: true });
        yield* git("worktree", "prune", "--expire=now");
        const refused = yield* Effect.flip(
          b.createWorktree({ cwd, refName: "feature/a", path: null }),
        );
        assert.include(refused.detail, "in use on alpha");
      }),
    );
    // On a share B would even see the folder.
    const refused = yield* Effect.flip(b.removeWorktree({ cwd, path: onA, force: true }));
    assert.include(refused.message, "another node uses");
    assert.isTrue(yield* fs.exists(path.join(onA, ".git")));
    assert.strictEqual(yield* list, registered);

    // B restores its own lost worktree in place, next to one of A that was never locked.
    const onB = yield* add(b, "feature/b", null);
    const early = path.join(path.dirname(onA), "early");
    yield* git("worktree", "add", "--quiet", "-b", "early", early);
    yield* fs.remove(onB, { recursive: true });
    yield* without(
      early,
      b
        .pruneWorktrees({ cwd, worktreePath: onB })
        .pipe(Effect.andThen(b.createWorktree({ cwd, refName: "feature/b", path: onB }))),
    );
    assert.include(yield* list, early);

    // Each node still removes its own, also once the project is shared no more.
    yield* b.removeWorktree({ cwd, path: onB });
    yield* stopSharing;
    yield* a.removeWorktree({ cwd, path: onA });
    assert.notInclude(yield* list, "locked");
    assert.strictEqual(yield* git("for-each-ref", "refs/rs3"), "");
    yield* b.createWorktree({ cwd, refName: "feature/a", path: null });
  }).pipe(Effect.scoped, Effect.provide(layerPlatform)),
);

it.live("gives a branch to one of two nodes that take it at once", () =>
  Effect.gen(function* () {
    const { a, b, git, repository: cwd } = yield* makeNodes;
    for (let round = 0; round < 8; round++) {
      const branch = `race/${round}`;
      yield* git("branch", branch, "main");
      const exits = yield* Effect.forEach(
        [a, b],
        (node) => Effect.exit(node.createWorktree({ cwd, refName: branch, path: null })),
        { concurrency: 2 },
      );
      assert.lengthOf(exits.filter(Exit.isSuccess), 1);
      const holders = (yield* git("worktree", "list", "--porcelain"))
        .split("\n")
        .filter((line) => line === `branch refs/heads/${branch}`);
      assert.lengthOf(holders, 1);
    }
  }).pipe(Effect.scoped, Effect.provide(layerPlatform)),
);

it.effect("knows a repository as shared by the projects it belongs to", () =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem;
    const path = yield* Path.Path;
    const sql = yield* SqlClient.SqlClient;
    const { nodeSharing } = yield* SharedWorktrees.SharedWorktrees;
    const root = yield* fs.realPath(yield* fs.makeTempDirectoryScoped());
    const at = (...names: ReadonlyArray<string>) => path.join(root, ...names);
    yield* fs.makeDirectory(at("mono/.git"), { recursive: true });
    yield* fs.makeDirectory(at("mono/packages/web"), { recursive: true });
    yield* fs.makeDirectory(at("many/api/.git"), { recursive: true });
    yield* fs.symlink(at("many"), at("link"));
    yield* fs.makeDirectory(at("own/.git"), { recursive: true });
    const project = (id: string, folder: string, sharedId: string | null) => sql`
      INSERT INTO projection_projects
        (project_id, title, workspace_root, shared_id, created_at, updated_at, scripts_json)
      VALUES (${id}, ${id}, ${folder}, ${sharedId}, '', '', '[]')
    `;
    yield* project("web", at("mono/packages/web"), "shared-1");
    yield* project("many", at("link"), "shared-2");
    yield* project("own", at("own"), null);
    const isShared = (folder: string) =>
      nodeSharing(folder).pipe(Effect.map((node) => node !== null));
    assert.isTrue(yield* isShared(at("mono/.git")), "of a project in a subfolder");
    assert.isTrue(yield* isShared(at("many/api/.git")), "inside a project, through a link");
    assert.isFalse(yield* isShared(at("own/.git")));
  }).pipe(
    Effect.scoped,
    Effect.provide(
      SharedWorktrees.layer.pipe(
        Layer.provideMerge(SqlitePersistence.layerMemory),
        Layer.provide(ServerConfig.layerTest(process.cwd(), { prefix: "rs3-shared-worktrees-" })),
        Layer.provideMerge(layerPlatform),
      ),
    ),
  ),
);
