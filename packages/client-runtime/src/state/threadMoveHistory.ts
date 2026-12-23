import type { OrchestrationV2ThreadShell } from "@t3tools/contracts";

import type { EnvironmentThreadShell } from "./models.ts";

type ThreadHandoff = NonNullable<OrchestrationV2ThreadShell["handoff"]>;

export const threadCanChangeProject = (
  thread: Pick<EnvironmentThreadShell, "lineage" | "handoff">,
): boolean =>
  thread.lineage.sideChat !== true &&
  thread.lineage.relationshipToParent !== "subagent" &&
  !threadHandoffClosesComposer(thread.handoff);

/** The copy left behind takes no messages once the move is under way. */
export const threadHandoffClosesComposer = (
  handoff: ThreadHandoff | null | undefined,
): handoff is Extract<ThreadHandoff, { state: "departing" | "departed" }> =>
  handoff?.state === "departing" || handoff?.state === "departed";
