import { useAtomValue } from "@effect/atom-react";
import { createNodeGroupEnvironmentAtoms } from "@rs3/client-runtime/state/node-group";
import { AuthAccessReadScope, type EnvironmentId } from "@rs3/contracts";
import { AsyncResult } from "effect/reactivity";

import { connectionAtomRuntime } from "../connection/runtime";
import { environmentAtomList, environmentIdsKey } from "./environmentAtomList";
import {
  type EnvironmentPresentation,
  useEnvironments,
  usePrimaryEnvironmentId,
} from "./environments";
import { useEnvironmentsWithScope } from "./session";

export const nodeGroupEnvironment = createNodeGroupEnvironmentAtoms(connectionAtomRuntime);

const nodeGroupStatesAtom = environmentAtomList(
  "web-node-group-states",
  (environmentId: EnvironmentId) => nodeGroupEnvironment.state({ environmentId, input: {} }),
);

export const canBeNode = (environment: EnvironmentPresentation) =>
  environment.connection.phase === "connected" &&
  environment.serverConfig?.environment.capabilities.nodeGroups === true;

/**
 * The connected machines that can be in a group, and the one to show first: one that is in one,
 * this app's own if it is.
 */
export function useNodeGroupHosts() {
  const { environments } = useEnvironments();
  const capable = environments.filter(canBeNode);
  const readable = useEnvironmentsWithScope(capable, AuthAccessReadScope);
  const hosts = capable.filter(({ environmentId }) => readable.has(environmentId));
  const states = useAtomValue(
    nodeGroupStatesAtom(environmentIdsKey(hosts.map(({ environmentId }) => environmentId))),
  );
  const primaryId = usePrimaryEnvironmentId();
  const joined = hosts.filter(
    (_, index) => (AsyncResult.getOrElse(states[index]!, () => null)?.group ?? null) !== null,
  );
  const preferred = joined.find(({ environmentId }) => environmentId === primaryId) ?? joined[0];
  return { hosts, preferred: preferred ?? hosts[0] ?? null };
}
