import type { EnvironmentId, ServerConfig } from "@t3tools/contracts";

import type { NetworkStatus } from "../connection/model.ts";
import { type EnvironmentConnectionPhase } from "../connection/presentation.ts";
import type { MarkedText } from "../errors/translatable.ts";
import { type EnvironmentConnectionSummary as WorkspaceEnvironment } from "./presentation.ts";

export type { EnvironmentConnectionSummary as WorkspaceEnvironment } from "./presentation.ts";

export interface WorkspaceConnectionState {
  readonly isLoadingConnections: boolean;
  readonly hasConnections: boolean;
  readonly hasReadyEnvironment: boolean;
  readonly hasConnectingEnvironment: boolean;
  readonly connectingEnvironments: ReadonlyArray<WorkspaceEnvironment>;
  readonly connectionState: EnvironmentConnectionPhase;
  readonly connectionError: string | null;
  readonly i18nConnectionError?: MarkedText;
  readonly networkStatus: NetworkStatus;
}

export interface WorkspaceState extends WorkspaceConnectionState {
  readonly hasLoadedShellSnapshot: boolean;
  readonly hasPendingShellSnapshot: boolean;
  readonly hasSyncingConnectedEnvironment: boolean;
  readonly shellSnapshotError: string | null;
}

/**
 * The enabled machines a workspace does not wait for or report: those that are often offline
 * and do not answer, while another machine is connected or can connect. Next to blocked
 * machines alone, such a machine is still the user's workspace.
 */
export function leftOutEnvironmentIds(
  environments: ReadonlyArray<WorkspaceEnvironment>,
): ReadonlySet<EnvironmentId> {
  const active = environments.filter((environment) => environment.isEnabled);
  const hasAlternative = active.some(
    (environment) =>
      !environment.isExpectedOffline &&
      (environment.connectionState === "connected" ||
        environment.connectionState === "connecting" ||
        environment.connectionState === "reconnecting"),
  );
  return new Set(
    hasAlternative
      ? active
          .filter((environment) => environment.isExpectedOffline)
          .map((environment) => environment.environmentId)
      : [],
  );
}

export type ServerConfigByEnvironmentId = ReadonlyMap<EnvironmentId, ServerConfig>;

export interface WorkspaceConnectionStatusPresentation {
  readonly label: string;
  readonly showsProgress: boolean;
  /** Listed rows are checking in: a static accent status with a sync symbol, not a spinner. */
  readonly syncing: boolean;
}

export interface HomeEmptyState {
  readonly title: string;
  readonly detail: string;
  readonly loading: boolean;
  readonly showsAddEnvironment: boolean;
}
