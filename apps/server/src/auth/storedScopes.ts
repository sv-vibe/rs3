import { AuthEnvironmentScope, AuthEnvironmentScopes } from "@t3tools/contracts";
import * as Schema from "effect/Schema";
import * as SchemaTransformation from "effect/SchemaTransformation";

// Signed claims and persisted grants can still contain the retired permissions. Never grant a replacement.
export const StoredScopes = Schema.Array(
  Schema.Union([
    AuthEnvironmentScope,
    Schema.Literals(["relay:read", "relay:write", "relay:configure"]),
  ]),
).pipe(
  Schema.decodeTo(
    AuthEnvironmentScopes,
    SchemaTransformation.transform({
      decode: (scopes): AuthEnvironmentScopes => scopes.filter(Schema.is(AuthEnvironmentScope)),
      encode: (scopes) => scopes,
    }),
  ),
);
