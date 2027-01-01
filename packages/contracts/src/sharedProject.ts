import * as Schema from "effect/Schema";

import { NonBlankString, ProjectId, TrimmedNonEmptyString } from "./baseSchemas.ts";
import { SharedProjectId } from "./project.ts";

/** A file that proves two nodes see one folder. Its name is new for every attempt. */
export const SharedFolderProbe = Schema.Struct({
  /** The folder as the asking node sees it. Looked at first, under the same path. */
  path: NonBlankString,
  /**
   * The folder's path below the NFS mount that holds it, looked at next below each NFS mount of
   * the answering node. Null when the asking node has the folder on no NFS mount.
   */
  belowMount: Schema.NullOr(Schema.String),
  /**
   * The folder's path on the NFS server. The nodes can mount different parts of what it exports, and
   * then the path below the mount differs.
   */
  onServer: Schema.optionalKey(Schema.String),
  /** The file's path inside the folder, such as `.git/rs3-probe-…`. */
  marker: TrimmedNonEmptyString.check(
    Schema.isMaxLength(128),
    Schema.isPattern(/^(?:\.git\/)?\.?rs3-probe-[A-Za-z0-9]+$/),
  ),
});
export type SharedFolderProbe = typeof SharedFolderProbe.Type;

export const SharedFolderFindRequest = Schema.Struct({ probe: SharedFolderProbe });
export type SharedFolderFindRequest = typeof SharedFolderFindRequest.Type;

export const SharedFolderFindResult = Schema.Struct({
  /** Null when this node does not see the folder. */
  path: Schema.NullOr(NonBlankString),
  /** The project whose folder it is, or holds it. */
  projectId: Schema.NullOr(ProjectId),
});
export type SharedFolderFindResult = typeof SharedFolderFindResult.Type;

/** A project one node offers another, which looks for its folder. */
export const SharedProjectOffer = Schema.Struct({
  sharedId: SharedProjectId,
  title: TrimmedNonEmptyString,
  probe: SharedFolderProbe,
});
export type SharedProjectOffer = typeof SharedProjectOffer.Type;

export const SharedProjectOfferResult = Schema.Union([
  Schema.Struct({
    outcome: Schema.Literals(["matched", "created"]),
    projectId: ProjectId,
    /** The id both copies carry from now on: the lesser of the two when both had one. */
    sharedId: SharedProjectId,
  }),
  /** `not_found`: no such folder here. `removed`: the copy here was removed and stays away. */
  Schema.Struct({ outcome: Schema.Literals(["not_found", "removed"]) }),
]);
export type SharedProjectOfferResult = typeof SharedProjectOfferResult.Type;

/** Projects removed on all nodes. The answering node removes its copies; files stay. */
export const SharedProjectRemovals = Schema.Struct({
  sharedIds: Schema.Array(SharedProjectId).check(Schema.isMaxLength(1_000)),
});
export type SharedProjectRemovals = typeof SharedProjectRemovals.Type;
