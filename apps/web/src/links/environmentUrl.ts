import type { EnvironmentId } from "@t3tools/contracts";
import {
  isLocalLoopbackHost,
  isLoopbackHost,
  isPrivateNetworkHost,
  isWildcardHost,
} from "@t3tools/shared/hostClassification";

import type { ConnectionTarget } from "@t3tools/client-runtime/connection";

import { isDesktopLocalConnectionTarget } from "~/connection/desktopLocal";
import { isElectron } from "~/env";
import { readPreparedConnection } from "~/state/session";

const readEnvironmentUrl = (environmentId: EnvironmentId): URL => {
  const connection = readPreparedConnection(environmentId);
  if (!connection) throw new Error(`Environment ${environmentId} is not connected.`);
  return new URL(connection.httpBaseUrl);
};

const onEnvironmentHost = (source: URL, environmentUrl: URL): string => {
  if (!isPrivateNetworkHost(environmentUrl.hostname)) {
    throw new Error("The environment's address is not directly reachable on a private network.");
  }
  const environmentHost = environmentUrl.hostname.replace(/^\[|\]$/g, "");
  const resolved = new URL(source);
  // Keep explicit loopback hosts on web; fall back to localhost so the browser reaches IPv4 or IPv6.
  if (!isLocalLoopbackHost(environmentHost)) {
    resolved.hostname = environmentHost.includes(":") ? `[${environmentHost}]` : environmentHost;
  } else if (isElectron || !isLocalLoopbackHost(source.hostname)) {
    resolved.hostname = "localhost";
  }
  return resolved.toString();
};

// Loopback servers on the desktop's own primary and WSL backends answer on this machine's localhost.
const reachesEnvironmentLoopback = (target: ConnectionTarget): boolean =>
  isElectron &&
  (target._tag === "PrimaryConnectionTarget" || isDesktopLocalConnectionTarget(target));

/** Whether the desktop needs a port forward to reach this environment's loopback. */
export const needsForwardForLoopback = (target: ConnectionTarget | undefined): boolean =>
  isElectron && !(target !== undefined && reachesEnvironmentLoopback(target));

/**
 * The URL the system browser can reach an environment's page at. Throws when this machine has no
 * route to the environment's loopback.
 */
export const resolveReachableUrl = (environmentId: EnvironmentId, rawUrl: string): string => {
  const url = new URL(rawUrl);
  if (!isLoopbackHost(url.hostname) && !isWildcardHost(url.hostname)) return url.href;
  const target = readPreparedConnection(environmentId)?.target;
  if (target && reachesEnvironmentLoopback(target)) return url.href;
  return onEnvironmentHost(url, readEnvironmentUrl(environmentId));
};
