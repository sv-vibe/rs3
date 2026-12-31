import { scopeThreadRef } from "@rs3/client-runtime/environment";
import type { SideThreadOpenIntent } from "@rs3/client-runtime/side-thread";
import type { EnvironmentId, ScopedThreadRef, ThreadId } from "@rs3/contracts";
import { useNavigate } from "@tanstack/react-router";

import { buildThreadRouteParams } from "../threadRoutes";
import { useEnvironmentLabel } from "./environments";

function useRelatedThreadOpener(
  parent: ScopedThreadRef,
  thread: { readonly environmentId: EnvironmentId; readonly threadId: ThreadId } | undefined,
): { readonly open: (intent?: SideThreadOpenIntent) => void } | null {
  const navigate = useNavigate();
  const environmentLabel = useEnvironmentLabel(thread?.environmentId ?? null);
  if (!thread || (thread.environmentId !== parent.environmentId && environmentLabel === null))
    return null;
  return {
    open: () =>
      void navigate({
        to: "/$environmentId/$threadId",
        params: buildThreadRouteParams(scopeThreadRef(thread.environmentId, thread.threadId)),
      }),
  };
}

/**
 * Opens a subagent's thread on another node, or the page where this app can be connected to that
 * node. Null for a subagent that works here.
 */
export function useRemoteSubagentOpener(
  parent: ScopedThreadRef,
  remoteChild: { readonly environmentId: EnvironmentId; readonly threadId: ThreadId } | undefined,
): { readonly open: () => void; readonly connected: boolean } | null {
  const navigate = useNavigate();
  const opener = useRelatedThreadOpener(parent, remoteChild);
  if (remoteChild === undefined) return null;
  return opener === null
    ? { open: () => void navigate({ to: "/settings/connections" }), connected: false }
    : { open: () => opener.open(), connected: true };
}
