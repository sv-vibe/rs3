import { remoteSubagentStanding } from "@rs3/client-runtime/state/thread-subagents";
import type { OrchestrationV2Subagent } from "@rs3/contracts";
import { useGT } from "gt-react";

/** What a row says of an agent that works on another node; null for one that works here. */
export function useRemoteSubagentLabels(
  subagent: Pick<OrchestrationV2Subagent, "status" | "remoteChild"> | null | undefined,
  /** Whether this app is connected to that node, so the agent's thread opens there. */
  canOpen: boolean,
): { readonly place: string; readonly attention: string | null; readonly hint: string } | null {
  const gt = useGT();
  if (subagent?.remoteChild === undefined) return null;
  const { label: node } = subagent.remoteChild;
  const standing = remoteSubagentStanding(subagent);
  return {
    place: gt`on ${{ environment: node }}`,
    attention:
      standing === "away"
        ? gt`${{ node }} does not answer`
        : standing === "approval"
          ? gt`Waiting for you`
          : null,
    hint:
      standing === "away"
        ? gt`The agent may still be working there. Its result arrives when ${{ node }} answers again.`
        : canOpen
          ? gt`Open on ${{ label: node }}`
          : standing === "approval"
            ? gt`Connect this app to ${{ node }} to approve it there.`
            : gt`Connect this app to ${{ node }} to open the thread.`,
  };
}
