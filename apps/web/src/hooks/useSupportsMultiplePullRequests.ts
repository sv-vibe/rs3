import type { EnvironmentId } from "@rs3/contracts";
import { useServerConfigEnvironmentIds } from "~/state/entities";

export function useSupportsMultiplePullRequests(environmentId: EnvironmentId | null): boolean {
  const configuredEnvironmentIds = useServerConfigEnvironmentIds();
  return environmentId !== null && configuredEnvironmentIds.has(environmentId);
}
