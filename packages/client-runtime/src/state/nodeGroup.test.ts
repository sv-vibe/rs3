import { EnvironmentId, type NodeGroupNodeCheck } from "@rs3/contracts";
import * as Option from "effect/Option";
import { expect, it } from "vite-plus/test";

import { SshConnectionProfile } from "../connection/catalog.ts";
import { SshConnectionTarget } from "../connection/model.ts";
import { addNodeStep, environmentAtSshAddress } from "./nodeGroup.ts";

const check = (signIn: NodeGroupNodeCheck["signIn"], trusted: boolean): NodeGroupNodeCheck => ({
  address: "dev@node2",
  hostKey: { key: "ssh-ed25519 AAAA", fingerprint: "SHA256:abc", trusted },
  signIn,
  command: null,
});

it("asks for nothing on a machine whose host key nobody confirmed", () => {
  const asked = { viaApp: false, confirmed: false };
  expect(addNodeStep(check("password", false), asked)).toBe("confirm");
  expect(addNodeStep(check("command", false), asked)).toBe("confirm");
  expect(addNodeStep(check("ready", false), asked)).toBe("confirm");
  expect(addNodeStep(check("password", false), { viaApp: false, confirmed: true })).toBe(
    "password",
  );
  expect(addNodeStep(check("password", true), asked)).toBe("password");
  expect(addNodeStep(check("password", false), { viaApp: true, confirmed: false })).toBe("app");
  expect(addNodeStep(check("ready", true), { viaApp: true, confirmed: false })).toBe("ready");
});

it("lets a group's key in only on the machine the typed address names", () => {
  const environmentId = EnvironmentId.make("node2");
  const overSsh = (alias: string, hostname: string) => ({
    entry: {
      enabled: true,
      target: new SshConnectionTarget({ environmentId, label: "node2", connectionId: "ssh" }),
      profile: Option.some(
        new SshConnectionProfile({
          connectionId: "ssh",
          environmentId,
          label: "node2",
          target: { alias, hostname, username: "dev", port: null },
        }),
      ),
    },
  });
  const node = overSsh("gpu", "10.0.0.2");
  expect(environmentAtSshAddress("10.0.0.2", [node])).toBe(node);
  expect(environmentAtSshAddress("dev@10.0.0.2:22", [node])).toBe(node);
  expect(environmentAtSshAddress("root@10.0.0.2", [node])).toBeNull();
  // This device's alias can name another machine on the server, and so does its loopback.
  expect(environmentAtSshAddress("gpu", [node])).toBeNull();
  expect(environmentAtSshAddress("127.0.0.1", [overSsh("local", "127.0.0.1")])).toBeNull();
});
