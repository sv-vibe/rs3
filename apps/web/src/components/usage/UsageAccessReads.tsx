import type { ProviderDriverKind } from "@rs3/contracts";
import { T } from "gt-react";

/** What turning on usage access lets rs3 read for this agent. Keep in step with its usage reader. */
export function UsageAccessReads({ driver }: { readonly driver: ProviderDriverKind }) {
  switch (driver) {
    case "opencode":
      return <T>Reads its usage database, and its Go key to ask OpenCode for your Go limits.</T>;
    default:
      return <T>Reads its session history.</T>;
  }
}
