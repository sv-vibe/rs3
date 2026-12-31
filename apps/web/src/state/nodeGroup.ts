import { useAtomValue } from "@effect/atom-react";
import { createNodeGroupEnvironmentAtoms } from "@rs3/client-runtime/state/node-group";
import { AuthAccessReadScope, type EnvironmentId } from "@rs3/contracts";
import { AsyncResult } from "effect/reactivity";

import { connectionAtomRuntime } from "../connection/runtime";
import { environmentAtomList, environmentIdsKey } from "./environmentAtomList";
import { type EnvironmentPresentation, useEnvironments } from "./environments";
import { useEnvironmentsWithScope } from "./session";

export const nodeGroupEnvironment = createNodeGroupEnvironmentAtoms(connectionAtomRuntime);

const nodeGroupStatesAtom = environmentAtomList(
  "web-node-group-states",
  (environmentId: EnvironmentId) => nodeGroupEnvironment.state({ environmentId, input: {} }),
);

export const canBeNode = (environment: EnvironmentPresentation) =>
  environment.connection.phase === "connected" &&
  environment.serverConfig?.environment.capabilities.nodeGroups === true;

/** The connected machines that can be in a group, and the one to show first: one that is in one. */
export function useNodeGroupHosts() {
  const { environments } = useEnvironments();
  const capable = environments.filter(canBeNode);
  const readable = useEnvironmentsWithScope(capable, AuthAccessReadScope);
  const hosts = capable.filter(({ environmentId }) => readable.has(environmentId));
  const states = useAtomValue(
    nodeGroupStatesAtom(environmentIdsKey(hosts.map(({ environmentId }) => environmentId))),
  );
  const joined = states.findIndex(
    (state) => (AsyncResult.getOrElse(state, () => null)?.group ?? null) !== null,
  );
  return { hosts, preferred: hosts[joined] ?? hosts[0] ?? null };
}
