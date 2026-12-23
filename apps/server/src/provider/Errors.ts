import { missingWorkspaceMessage } from "@rs3/contracts";
import * as Schema from "effect/Schema";

export { ProviderDriverError } from "@rs3/provider-core/server/errors";

export class ProviderWorkspaceMissingError extends Schema.TaggedError<ProviderWorkspaceMissingError>()(
  "ProviderWorkspaceMissingError",
  {
    threadId: Schema.String,
    cwd: Schema.String,
  },
) {
  override get message(): string {
    return missingWorkspaceMessage(this.cwd);
  }
}
