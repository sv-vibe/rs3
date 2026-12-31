import * as NodeServices from "@effect/platform-node/NodeServices";
import { expect, it } from "@effect/vitest";
import { EnvironmentId, NodeGroupId } from "@rs3/contracts";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import { ChildProcess, ChildProcessSpawner } from "effect/process";

import {
  authorizeCommand,
  authorizedLine,
  withdrawCommand,
  withGroupMembers,
} from "./authorizedKeys.ts";

const groupId = NodeGroupId.make("group-a");
const node = (name: string) => ({
  groupId,
  environmentId: EnvironmentId.make(name),
  publicKey: `ssh-ed25519 AAAAC3Nza${name.toUpperCase()}`,
});
const lineOf = (name: string) => authorizedLine(node(name));

// Latin-1 bytes, a comment that names the group, another group's line, and no newline at the end.
const users = [
  "# rs3-group:group-a:gone was here",
  "ssh-rsa AAAAB3Nza user@j\xf6rg",
  "",
  "restrict,port-forwarding ssh-ed25519 AAAAC3NzaOTHER rs3-group:group-ab:one",
  'from="10.0.0.1" ssh-ed25519 AAAAC3NzaMINE rs3-group:group-a',
].join("\n");

it("lets exactly the group's members in and leaves the user's own lines alone", () => {
  const joined = withGroupMembers(users, groupId, [node("one"), node("two")]);
  expect(joined).toBe(`${users}\n${lineOf("one")}\n${lineOf("two")}`);
  expect(withGroupMembers(joined, groupId, [node("one"), node("two")])).toBe(joined);

  // A line the user narrowed stays, unless its key is out.
  const narrowed = joined.replace(lineOf("two"), `from="10.0.0.2",${lineOf("two")}`);
  expect(withGroupMembers(narrowed, groupId, [node("two")])).toBe(
    `${users}\nfrom="10.0.0.2",${lineOf("two")}`,
  );
  const renewed = { ...node("two"), publicKey: "ssh-ed25519 AAAAC3NzaNEW" };
  expect(withGroupMembers(narrowed, groupId, [renewed])).toBe(
    `${users}\n${authorizedLine(renewed)}`,
  );
  expect(withGroupMembers(narrowed, groupId, [])).toBe(users);
});

it.live("the commands for another machine add a line once and take only that line out", () =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem;
    const spawner = yield* ChildProcessSpawner.ChildProcessSpawner;
    const home = yield* fs.makeTempDirectoryScoped();
    const file = `${home}/.ssh/authorized_keys`;
    const run = (command: string, path = "") =>
      spawner.exitCode(
        ChildProcess.make("sh", ["-c", `PATH=${path}$PATH; ${command}`], {
          env: { HOME: home },
          extendEnv: true,
        }),
      );
    const write = (contents: string) => fs.writeFile(file, Buffer.from(contents, "latin1"));
    const read = Effect.map(fs.readFile(file), (bytes) => Buffer.from(bytes).toString("latin1"));

    yield* run(authorizeCommand(lineOf("one")));
    expect(yield* read).toBe(`${lineOf("one")}\n`);
    expect((yield* fs.stat(file)).mode & 0o777).toBe(0o600);
    yield* run(withdrawCommand(lineOf("one")));
    expect(yield* read).toBe("");

    // A crash can leave NUL bytes, which make grep take the file for a binary one.
    for (const own of [users, `${users}\n`, `${users}\0\n\0`]) {
      yield* write(own);
      yield* run(authorizeCommand(lineOf("one")));
      yield* run(authorizeCommand(lineOf("one")));
      yield* run(authorizeCommand(lineOf("two")));
      expect((yield* read).split(lineOf("one")).length).toBe(2);
      yield* run(withdrawCommand(lineOf("one")));
      yield* run(withdrawCommand(lineOf("two")));
      expect(yield* read).toBe(own);
    }

    // Tools that fail halfway, as at the process limit or on a stale NFS handle.
    const held = `${users}\n${lineOf("one")}\n`;
    yield* write(held);
    yield* fs.makeDirectory(`${home}/bin`);
    for (const [tool, body] of [
      ["grep", "case $1 in *v*) exit 2;; *) echo 1;; esac"],
      ["grep", "case $1 in *v*) echo user;; *) echo 1;; esac"],
      ["mktemp", "exit 1"],
    ] as const) {
      yield* fs.writeFileString(`${home}/bin/${tool}`, `#!/bin/sh\n${body}\n`, { mode: 0o755 });
      expect(yield* run(withdrawCommand(lineOf("one")), `${home}/bin:`)).not.toBe(0);
      expect(yield* read).toBe(held);
      yield* fs.remove(`${home}/bin/${tool}`);
    }
  }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
);
