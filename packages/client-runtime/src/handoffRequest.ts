import type { OrchestrationV2TurnItem } from "@rs3/contracts";

export type HandoffRequestItem = Extract<
  OrchestrationV2TurnItem,
  { readonly type: "handoff_request" }
>;

export type HandoffRequestDisplay =
  | { readonly kind: "pending" }
  /** Inherited by a fork: only the thread that asked can move. */
  | { readonly kind: "pending-elsewhere"; readonly label: string }
  | {
      readonly kind: "answered";
      readonly outcome: "accepted" | "failed" | "declined";
      readonly label: string;
      /** Why the accepted move failed. */
      readonly detail: string | null;
    };

export function handoffRequestDisplay(
  item: Pick<HandoffRequestItem, "handoffStatus" | "acceptedLabel" | "failure">,
  visibility: "local" | "inherited" | "synthetic",
): HandoffRequestDisplay {
  const node = item.acceptedLabel ?? "another node";
  switch (item.handoffStatus) {
    case "pending":
      return visibility === "local"
        ? { kind: "pending" }
        : { kind: "pending-elsewhere", label: "Waiting in the original thread" };
    case "accepted":
      return item.failure === undefined
        ? { kind: "answered", outcome: "accepted", label: `Accepted for ${node}`, detail: null }
        : {
            kind: "answered",
            outcome: "failed",
            label: `Could not move to ${node}`,
            detail: item.failure,
          };
    case "declined":
      return { kind: "answered", outcome: "declined", label: "Declined", detail: null };
    case "cancelled":
      return { kind: "answered", outcome: "declined", label: "Closed", detail: null };
  }
}
