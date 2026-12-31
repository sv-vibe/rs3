import * as Schema from "effect/Schema";
import * as HttpApi from "effect/http-api/HttpApi";
import * as HttpApiEndpoint from "effect/http-api/HttpApiEndpoint";
import * as HttpApiGroup from "effect/http-api/HttpApiGroup";
import * as HttpApiMiddleware from "effect/http-api/HttpApiMiddleware";
import * as HttpApiSchema from "effect/http-api/HttpApiSchema";

import { EnvironmentId, TrimmedNonEmptyString } from "./baseSchemas.ts";
import { NodeGroup, NodeGroupSelf } from "./nodeGroup.ts";
import { NodeLoad, NodeLoadRequest } from "./nodeLoad.ts";
import { LINK_ENVIRONMENT_HEADER, LinkCaller, PeerLinkState } from "./peerLink.ts";
import {
  SharedFolderFindRequest,
  SharedFolderFindResult,
  SharedProjectOffer,
  SharedProjectOfferResult,
  SharedProjectRemovals,
} from "./sharedProject.ts";
import {
  ThreadMoveFileName,
  ThreadMoveId,
  ThreadMoveImport,
  ThreadMoveImportResult,
  ThreadMoveStatus,
} from "./threadMove.ts";

/** The request carries no session of a link, or one of a node that is not in the group. */
export class LinkUnauthorizedError extends Schema.TaggedError<LinkUnauthorizedError>()(
  "LinkUnauthorizedError",
  {
    /** A new sign-in helps with `session` only. */
    reason: Schema.Literals(["session", "not_in_group", "disabled"]),
    message: Schema.String,
  },
  { httpApiStatus: 401 },
) {}

/** The node understood the request and refuses it, with a reason for the user or agent there. */
export class LinkRefusedError extends Schema.TaggedError<LinkRefusedError>()(
  "LinkRefusedError",
  {
    message: Schema.String,
    /** What was asked about does not exist there any more. */
    gone: Schema.optional(Schema.Literal(true)),
  },
  { httpApiStatus: 409 },
) {}

/** The node failed. Its own log has the details. */
export class LinkFailedError extends Schema.TaggedError<LinkFailedError>()(
  "LinkFailedError",
  { message: Schema.String },
  { httpApiStatus: 500 },
) {}

/** Admits the session of a link and nothing else: no client, browser or thread credential. */
export class LinkAuthenticated extends HttpApiMiddleware.Service<
  LinkAuthenticated,
  { provides: LinkCaller }
>()("LinkAuthenticated", { error: [LinkUnauthorizedError, LinkFailedError] }) {}

// Optional here: `PeerLinks.call` adds them, and `LinkAuthenticated` refuses a request without.
const headers = Schema.Struct({
  authorization: Schema.optionalKey(TrimmedNonEmptyString),
  [LINK_ENVIRONMENT_HEADER]: Schema.optionalKey(TrimmedNonEmptyString),
});
const error = [LinkRefusedError, LinkFailedError] as const;

/**
 * Proves which server answers, before it gets a credential. An environment ID is no secret, and once
 * rs3 stops, another account on that machine can listen on its port. Needs no session: the answer is
 * worth nothing without the key both sides hold.
 */
class LinkProofHttpApi extends HttpApiGroup.make("proof").add(
  HttpApiEndpoint.get("prove", "/api/links/proof", {
    query: Schema.Struct({
      environmentId: EnvironmentId,
      challenge: Schema.String.check(Schema.isMaxLength(128)),
    }),
    success: Schema.Struct({ proof: Schema.String }),
    error: LinkFailedError,
  }),
) {}

/** What a member answers about the group: what it holds, and how its own links are. */
export const LinkGroupReport = Schema.Struct({
  node: NodeGroupSelf,
  group: Schema.NullOr(NodeGroup),
  links: Schema.Array(PeerLinkState),
});
export type LinkGroupReport = typeof LinkGroupReport.Type;

class LinkGroupHttpApi extends HttpApiGroup.make("group")
  .add(
    HttpApiEndpoint.get("read", "/api/links/group", { headers, success: LinkGroupReport, error }),
  )
  .add(
    // Answers the group that counts after comparing the two, which can be the receiver's own.
    HttpApiEndpoint.put("update", "/api/links/group", {
      headers,
      // Set when a user adds the node. Without it, a node takes no group that it left or was removed from.
      query: Schema.Struct({ adding: Schema.optionalKey(Schema.Literal("yes")) }),
      payload: NodeGroup,
      success: LinkGroupReport,
      error,
    }),
  )
  .middleware(LinkAuthenticated) {}

class LinkProjectsHttpApi extends HttpApiGroup.make("projects")
  .add(
    HttpApiEndpoint.post("offer", "/api/links/projects/offer", {
      headers,
      payload: SharedProjectOffer,
      success: SharedProjectOfferResult,
      error,
    }),
  )
  .add(
    HttpApiEndpoint.post("remove", "/api/links/projects/remove", {
      headers,
      payload: SharedProjectRemovals,
      success: HttpApiSchema.NoContent,
      error,
    }),
  )
  .add(
    HttpApiEndpoint.post("findFolder", "/api/links/folders/find", {
      headers,
      payload: SharedFolderFindRequest,
      success: SharedFolderFindResult,
      error,
    }),
  )
  .middleware(LinkAuthenticated) {}

class LinkLoadHttpApi extends HttpApiGroup.make("load")
  .add(
    HttpApiEndpoint.post("read", "/api/links/load", {
      headers,
      payload: NodeLoadRequest,
      success: NodeLoad,
      error,
    }),
  )
  .middleware(LinkAuthenticated) {}

const moveParams = Schema.Struct({ handoffId: ThreadMoveId });

class LinkMovesHttpApi extends HttpApiGroup.make("moves")
  .add(
    // Raw bytes: a provider's session is passed on as it is, and can be large.
    HttpApiEndpoint.put("file", "/api/links/moves/:handoffId/files/:name", {
      headers,
      params: Schema.Struct({ handoffId: ThreadMoveId, name: ThreadMoveFileName }),
      payload: HttpApiSchema.StreamUint8Array(),
      success: HttpApiSchema.NoContent,
      error,
    }),
  )
  .add(
    HttpApiEndpoint.post("import", "/api/links/moves/import", {
      headers,
      payload: ThreadMoveImport,
      success: ThreadMoveImportResult,
      error,
    }),
  )
  .add(
    HttpApiEndpoint.get("status", "/api/links/moves/:handoffId", {
      headers,
      params: moveParams,
      success: ThreadMoveStatus,
      error,
    }),
  )
  .add(
    // The user of the caller takes the thread back. It is accepted here and arrives as an import.
    HttpApiEndpoint.post("giveBack", "/api/links/moves/:handoffId/give-back", {
      headers,
      params: moveParams,
      success: HttpApiSchema.NoContent,
      error,
    }),
  )
  .middleware(LinkAuthenticated) {}

/**
 * What the nodes of a group ask each other besides agent tools, which go to `/mcp`. Separate from
 * `EnvironmentHttpApi`, since no client of an environment calls it.
 */
export class LinkHttpApi extends HttpApi.make("links")
  .add(LinkProofHttpApi)
  .add(LinkGroupHttpApi)
  .add(LinkProjectsHttpApi)
  .add(LinkLoadHttpApi)
  .add(LinkMovesHttpApi) {}
