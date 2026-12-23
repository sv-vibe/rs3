import * as Schema from "effect/Schema";

import { TrimmedNonEmptyString } from "./baseSchemas.ts";

// Decode saved credential settings without treating an old reference as a literal credential.
export const SecretReference = Schema.Struct({
  provider: TrimmedNonEmptyString.check(
    Schema.isMaxLength(64),
    Schema.isPattern(/^[a-zA-Z0-9][a-zA-Z0-9_-]*$/),
  ),
  reference: TrimmedNonEmptyString.check(Schema.isMaxLength(1024), Schema.isPattern(/^[^\r\n]+$/)),
});
export type SecretReference = typeof SecretReference.Type;
