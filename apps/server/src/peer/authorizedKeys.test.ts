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
  expect(joined).toBe(`${users}\n${lineOf("one")}\n${lineOf("two")}\n`);
  expect(withGroupMembers(joined, groupId, [node("one"), node("two")])).toBe(joined);

  // A line the user narrowed stays, unless its key is out.
  const narrowed = joined.replace(lineOf("two"), `from="10.0.0.2",${lineOf("two")}`);
  expect(withGroupMembers(narrowed, groupId, [node("two")])).toBe(
    `${users}\nfrom="10.0.0.2",${lineOf("two")}\n`,
  );
  const renewed = { ...node("two"), publicKey: "ssh-ed25519 AAAAC3NzaNEW" };
  expect(withGroupMembers(narrowed, groupId, [renewed])).toBe(
    `${users}\n${authorizedLine(renewed)}\n`,
  );
  expect(withGroupMembers(narrowed, groupId, [])).toBe(`${users}\n`);
});

it.live("the commands for another machine add a line once and take only that line out", () =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem;
    const spawner = yield* ChildProcessSpawner.ChildProcessSpawner;
    const home = yield* fs.makeTempDirectoryScoped();
    const file = `${home}/.ssh/authorized_keys`;
    const run = (command: string) =>
      spawner.string(
        ChildProcess.make("sh", ["-c", command], { env: { HOME: home }, extendEnv: true }),
      );

    yield* run(authorizeCommand(lineOf("one")));
    expect(yield* fs.readFileString(file)).toBe(`${lineOf("one")}\n`);
    expect((yield* fs.stat(file)).mode & 0o777).toBe(0o600);

    const bytes = Buffer.from(users, "latin1");
    yield* fs.writeFile(file, bytes);
    yield* run(authorizeCommand(lineOf("one")));
    yield* run(authorizeCommand(lineOf("one")));
    yield* run(authorizeCommand(lineOf("two")));
    yield* run(withdrawCommand(lineOf("one")));
    expect(Buffer.from(yield* fs.readFile(file)).toString("latin1")).toBe(
      `${users}\n${lineOf("two")}\n`,
    );
  }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
);
