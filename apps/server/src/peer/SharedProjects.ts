import {
  type EnvironmentId,
  LinkFailedError,
  type LinkRefusedError,
  type PeerLinkError,
  type ProjectId,
  type SharedFolderFindResult,
  type SharedFolderProbe,
  type SharedProjectId,
  type SharedProjectOffer,
  type SharedProjectOfferResult,
  type SharedProjectRemovals,
} from "@rs3/contracts";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import { constant } from "effect/Function";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import type * as Scope from "effect/Scope";

/** A folder of this node as a peer sees it. `projectId` is the peer's project that holds it. */
export interface PeerFolder {
  readonly path: string;
  readonly projectId: ProjectId | null;
}

/**
 * Keeps one project on every node that sees its folder. Only creating and removing are passed on;
 * a project's settings are each node's own. It watches this server's project events, so
 * `ProjectService` does not know it. The id lives on the project (`sharedId`); a deleted project
 * keeps it, which is how a removed copy stays away.
 */
export class SharedProjects extends Context.Service<
  SharedProjects,
  {
    /**
     * This node's folder on a peer, proven by a file with a new name (see `SharedFolderProbe`).
     * None when the peer does not see it. Works for worktrees and any other folder as well.
     */
    readonly findOnPeer: (
      environmentId: EnvironmentId,
      path: string,
    ) => Effect.Effect<
      Option.Option<PeerFolder>,
      PeerLinkError | LinkRefusedError | LinkFailedError
    >;
    /**
     * The peer's copy of a project here, found now if it was not matched before. None when the peer
     * does not see the folder, or removed its copy.
     */
    readonly projectOnPeer: (
      environmentId: EnvironmentId,
      projectId: ProjectId,
    ) => Effect.Effect<
      Option.Option<ProjectId>,
      PeerLinkError | LinkRefusedError | LinkFailedError
    >;
    /**
     * Tells every other node to remove its copy, and remembers it for those that are away. The copy
     * here is already removed. Never fails: what cannot be sent now is sent later.
     */
    readonly removeOnAllNodes: (sharedId: SharedProjectId) => Effect.Effect<void>;

    /** Answers `POST /api/links/projects/offer`. */
    readonly receiveOffer: (
      offer: SharedProjectOffer,
    ) => Effect.Effect<SharedProjectOfferResult, LinkRefusedError | LinkFailedError>;
    /** Answers `POST /api/links/projects/remove`. */
    readonly receiveRemovals: (
      removals: SharedProjectRemovals,
    ) => Effect.Effect<void, LinkFailedError>;
    /** Answers `POST /api/links/folders/find`. */
    readonly receiveFind: (
      probe: SharedFolderProbe,
    ) => Effect.Effect<SharedFolderFindResult, LinkFailedError>;
    /** Offers new projects as they appear, and all of them to a node that joins or comes back. */
    readonly start: () => Effect.Effect<void, never, Scope.Scope>;
  }
>()("rs3/peer/SharedProjects") {}

const notYet = Effect.fail(
  new LinkFailedError({ message: "Shared projects are not available yet." }),
);

export const layer = Layer.succeed(
  SharedProjects,
  SharedProjects.of({
    findOnPeer: constant(Effect.succeedNone),
    projectOnPeer: constant(Effect.succeedNone),
    removeOnAllNodes: constant(Effect.void),
    receiveOffer: constant(notYet),
    receiveRemovals: constant(notYet),
    receiveFind: constant(Effect.succeed({ path: null, projectId: null })),
    start: constant(Effect.void),
  }),
);
