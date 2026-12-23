import type { PreparedConnection } from "@t3tools/client-runtime/connection";
import type { EnvironmentId } from "@t3tools/contracts";
import { isLoopbackHost } from "@t3tools/shared/hostClassification";

import { readPreparedConnection } from "../../state/session";

/**
 * Whether the server runs on this client's machine. An SSH tunnel also gives a loopback URL, but
 * only for the forwarded API port, so the provider's callback port on the remote stays unreachable.
 */
export const isLocalConnection = (connection: PreparedConnection | null) =>
  connection !== null &&
  connection.target._tag !== "SshConnectionTarget" &&
  isLoopbackHost(new URL(connection.httpBaseUrl).hostname);

const isLocalEnvironment = (environmentId: EnvironmentId) =>
  isLocalConnection(readPreparedConnection(environmentId));

/**
 * Where a provider's sign-in should send its callback: `server` when this client runs on the
 * server's own machine, so the vendor's page can reach the server's localhost, and `client`
 * otherwise. Read when the sign-in starts, not at render, because a Set up can start a sign-in
 * minutes after the click once an install finishes.
 */
export function readProviderAuthCallbackMode(environmentId: EnvironmentId): "server" | "client" {
  return isLocalEnvironment(environmentId) ? "server" : "client";
}
