import type { ScopedThreadRef } from "@t3tools/contracts";

import { useRightPanelStore } from "../rightPanelStore";

/** Closes the thread's panel. */
export function closeRightPanel(threadRef: ScopedThreadRef): void {
  const panels = useRightPanelStore.getState();
  panels.setMaximized(threadRef, false);
  panels.close(threadRef);
}
