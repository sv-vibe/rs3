import type { EnvironmentId } from "@rs3/contracts";

import { useEnvironmentLabel } from "../../state/environments";

export function useWorkflowThreadOpen(
  hostEnvironmentId: EnvironmentId,
  environmentId: EnvironmentId,
): { readonly open: "direct" | "unavailable"; readonly label: string | null } {
  const label = useEnvironmentLabel(environmentId);
  return {
    open: environmentId === hostEnvironmentId || label !== null ? "direct" : "unavailable",
    label,
  };
}
