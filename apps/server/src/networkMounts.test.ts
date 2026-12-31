import * as NodeServices from "@effect/platform-node/NodeServices";
import { assert, it } from "@effect/vitest";
import * as HostProcess from "@rs3/shared/HostProcess";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as FileSystem from "effect/FileSystem";

import { limitNetworkCall, makeNetworkLookup, parseNetworkMounts } from "./networkMounts.ts";

it.effect.skipIf(HostProcess.Platform.defaultValue() === "win32")(
  "finds network folders by mount and through symlinks, and leaves local ones alone",
  () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const root = yield* fs.realPath(yield* fs.makeTempDirectoryScoped());
      yield* fs.makeDirectory(`${root}/local/deep`, { recursive: true });
      yield* fs.symlink(`${root}/team share/project`, `${root}/local/direct`);
      yield* fs.symlink("../local/direct/sub", `${root}/local/chained`);
      yield* fs.symlink("loop", `${root}/local/loop`);
      const networks = parseNetworkMounts(
        [
          "22 1 0:20 / / rw,relatime shared:1 - nfs4 server:/root rw",
          "23 22 259:2 / /home rw,relatime shared:2 - ext4 /dev/sda1 rw",
          `40 22 0:52 / ${root}/team\\040share rw,relatime shared:3 master:1 - nfs4 server:/srv rw`,
        ].join("\n"),
      );
      assert.deepEqual([...networks], [`${root}/team share`]);
      const onNetwork = makeNetworkLookup(networks);
      const answers = (paths: ReadonlyArray<string>) =>
        paths.filter((path) => onNetwork(`${root}/${path}`));
      const remote = ["team share", "team share/project", "local/direct/a", "local/chained/a/b"];
      assert.deepEqual(answers(remote), remote);
      assert.deepEqual(answers(["", "local/deep", "team", "local/loop/a", "missing/a"]), []);
    }).pipe(Effect.provide(NodeServices.layer)),
);

it.effect("a network call its caller gave up on keeps its permit until it returns", () =>
  Effect.gen(function* () {
    const answered = yield* Deferred.make<void>();
    const hanging = yield* Effect.forEach([1, 2], () =>
      Effect.gen(function* () {
        const started = yield* Deferred.make<void>();
        const fiber = yield* Deferred.succeed(started, undefined).pipe(
          Effect.andThen(Deferred.await(answered)),
          limitNetworkCall,
          Effect.forkChild,
        );
        yield* Deferred.await(started);
        return fiber;
      }),
    );
    yield* Effect.forEach(hanging, Fiber.interrupt);
    let ran = false;
    const next = yield* Effect.sync(() => {
      ran = true;
    }).pipe(limitNetworkCall, Effect.forkChild({ startImmediately: true }));
    assert.isFalse(ran);
    yield* Deferred.succeed(answered, undefined);
    yield* Fiber.join(next);
    assert.isTrue(ran);
  }),
);
