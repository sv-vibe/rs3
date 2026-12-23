import { scopeThreadRef } from "@t3tools/client-runtime/environment";
import type { SideThreadOpenIntent } from "@t3tools/client-runtime/side-thread";
import type { EnvironmentId, ScopedThreadRef, ThreadId } from "@t3tools/contracts";
import { useNavigate } from "@tanstack/react-router";

import { buildThreadRouteParams } from "../threadRoutes";
import { useEnvironmentLabel } from "./environments";

export function useRelatedThreadOpener(
  parent: ScopedThreadRef,
  thread: { readonly environmentId: EnvironmentId; readonly threadId: ThreadId } | undefined,
): { readonly open: (intent: SideThreadOpenIntent) => void } | null {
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
