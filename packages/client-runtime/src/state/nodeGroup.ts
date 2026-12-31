import {
  type EnvironmentId,
  type NodeGroupNodeCheck,
  type NodeGroupState,
  parsePeerSshAddress,
  type PeerLinkState,
  type PeerSshAddress,
  WS_METHODS,
} from "@rs3/contracts";
import { isLocalLoopbackHost, normalizeHostname } from "@rs3/shared/hostClassification";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import type { Atom, AtomRegistry } from "effect/reactivity";

import type { ConnectionCatalogEntry } from "../connection/catalog.ts";
import type { EnvironmentRegistry } from "../connection/registry.ts";
import { connectionRoutes, routeHostname } from "../connection/routes.ts";
import {
  createEnvironmentRpcCommand,
  createEnvironmentRpcSubscriptionAtomFamily,
} from "./runtime.ts";

type Group = NonNullable<NodeGroupState["group"]>;

export function createNodeGroupEnvironmentAtoms<R, E>(
  runtime: Atom.AtomRuntime<EnvironmentRegistry | R, E>,
) {
  const addNode = createEnvironmentRpcCommand(runtime, {
    label: "environment-data:node-group:add-node",
    tag: WS_METHODS.nodeGroupAddNode,
  });
  const key = createEnvironmentRpcCommand(runtime, {
    label: "environment-data:node-group:key",
    tag: WS_METHODS.nodeGroupKey,
  });
  const authorize = createEnvironmentRpcCommand(runtime, {
    label: "environment-data:node-group:authorize",
    tag: WS_METHODS.nodeGroupAuthorize,
  });
  return {
    state: createEnvironmentRpcSubscriptionAtomFamily(runtime, {
      label: "environment-data:node-group:state",
      tag: WS_METHODS.nodeGroupSubscribe,
    }),
    create: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:node-group:create",
      tag: WS_METHODS.nodeGroupCreate,
    }),
    checkNode: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:node-group:check-node",
      tag: WS_METHODS.nodeGroupCheckNode,
    }),
    addNode,
    authorize,
    /**
     * Adds a node this client is connected to as well: its server lets the group's node in, so
     * nobody types a password or compares a fingerprint.
     */
    addConnectedNode: {
      label: "environment-data:node-group:add-connected-node",
      run: Effect.fn("NodeGroup.addConnectedNode")(function* (
        registry: AtomRegistry.AtomRegistry,
        target: {
          readonly environmentId: EnvironmentId;
          readonly nodeEnvironmentId: EnvironmentId;
          readonly address: PeerSshAddress;
        },
      ) {
        const { environmentId, nodeEnvironmentId, address } = target;
        const input = yield* key.run(registry, { environmentId, input: {} });
        const node = yield* authorize.run(registry, { environmentId: nodeEnvironmentId, input });
        return yield* addNode.run(registry, {
          environmentId,
          input: { address, enrolment: { type: "app", node } },
        });
      }),
    },
    setAddress: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:node-group:set-address",
      tag: WS_METHODS.nodeGroupSetAddress,
    }),
    removeNode: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:node-group:remove-node",
      tag: WS_METHODS.nodeGroupRemoveNode,
    }),
    leave: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:node-group:leave",
      tag: WS_METHODS.nodeGroupLeave,
    }),
  };
}

/**
 * What adding a node needs next. `ready` adds it over the SSH that already works, `app` through
 * this client's connection to it. The user confirms an unknown host key before anything is typed
 * or run for that machine.
 */
export type AddNodeStep = "ready" | "app" | "confirm" | "password" | "command";

export function addNodeStep(
  check: NodeGroupNodeCheck,
  options: { readonly viaApp: boolean; readonly confirmed: boolean },
): AddNodeStep {
  if (check.signIn === "ready" && check.hostKey.trusted) return "ready";
  if (options.viaApp) return "app";
  if (!check.hostKey.trusted && !options.confirmed) return "confirm";
  return check.signIn;
}

/** The command that prints a machine's own fingerprint, to compare with the one shown. */
export function hostKeyFingerprintCommand(hostKey: string): string {
  const type = hostKey.split(" ", 1)[0]!;
  const name = type.includes("ecdsa") ? "ecdsa" : type.includes("rsa") ? "rsa" : "ed25519";
  return `ssh-keygen -lf /etc/ssh/ssh_host_${name}_key.pub`;
}

interface SshHost {
  readonly username: string | null;
  readonly host: string;
  readonly port: number | null;
}

/** The machine's SSH routes first, then the hosts of its other addresses, never loopback. */
function sshHosts(entry: ConnectionCatalogEntry): ReadonlyArray<SshHost> {
  const ssh: SshHost[] = [];
  const direct: SshHost[] = [];
  for (const route of connectionRoutes(entry)) {
    const profile = Option.getOrNull(route.profile);
    if (profile?._tag === "SshConnectionProfile") {
      const { username, hostname, port } = profile.target;
      ssh.push({ username, host: normalizeHostname(hostname), port });
    } else {
      const hostname = routeHostname(route);
      if (hostname !== null) {
        direct.push({ username: null, host: normalizeHostname(hostname), port: null });
      }
    }
  }
  return [...ssh, ...direct].filter(({ host }) => !isLocalLoopbackHost(host));
}

/** The SSH address another machine can try for this one, or null when this client knows none. */
export function suggestedSshAddress(entry: ConnectionCatalogEntry): string | null {
  const [first] = sshHosts(entry);
  if (first === undefined) return null;
  const host = first.host.includes(":") ? `[${first.host}]` : first.host;
  const address = `${first.username === null ? "" : `${first.username}@`}${host}${first.port === null ? "" : `:${first.port}`}`;
  return parsePeerSshAddress(address) === null ? null : address;
}

/** The connected machine a typed SSH address names, if any. An alias proves nothing and is not one. */
export function environmentAtSshAddress<T extends { readonly entry: ConnectionCatalogEntry }>(
  address: string,
  environments: ReadonlyArray<T>,
): T | null {
  const typed = parsePeerSshAddress(address);
  if (typed === null) return null;
  const typedHost = normalizeHostname(typed.host);
  return (
    environments.find(({ entry }) =>
      sshHosts(entry).some(
        ({ host, username }) =>
          host === typedHost &&
          (username === null || typed.username === null || username === typed.username),
      ),
    ) ?? null
  );
}

/** One direction between two members that fails, or that has its own address. */
export interface NodeGroupPair {
  readonly from: EnvironmentId;
  readonly to: EnvironmentId;
  readonly address: PeerSshAddress;
  /** `address` was set for this pair alone. */
  readonly ownAddress: boolean;
  readonly failing: PeerLinkState | null;
}

/** The pairs a user can act on: failing ones first, then working ones with their own address. */
export function nodeGroupPairs(group: Group): ReadonlyArray<NodeGroupPair> {
  const own = (from: EnvironmentId, to: EnvironmentId) =>
    group.pairAddresses.some((pair) => pair.from === from && pair.to === to);
  return [
    ...group.failingPairs.map(({ from, to, link }) => ({
      from,
      to,
      address: link.address,
      ownAddress: own(from, to),
      failing: link,
    })),
    ...group.pairAddresses
      .filter(
        ({ from, to }) => !group.failingPairs.some((pair) => pair.from === from && pair.to === to),
      )
      .map(({ from, to, address }) => ({ from, to, address, ownAddress: true, failing: null })),
  ];
}
