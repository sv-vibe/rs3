import {
  CommandId,
  type EnvironmentId,
  LinkFailedError,
  LinkRefusedError,
  type PeerLinkError,
  ProjectId,
  type SharedFolderFindResult,
  type SharedFolderProbe,
  SharedProjectId,
  type SharedProjectOffer,
  type SharedProjectOfferResult,
  type SharedProjectRemovals,
} from "@rs3/contracts";
import * as KeyedLock from "@rs3/shared/KeyedLock";
import * as Arr from "effect/Array";
import * as Context from "effect/Context";
import * as DateTime from "effect/DateTime";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as FiberMap from "effect/FiberMap";
import * as FiberSet from "effect/FiberSet";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Path from "effect/Path";
import * as Predicate from "effect/Predicate";
import * as Schedule from "effect/Schedule";
import type * as Scope from "effect/Scope";
import * as Semaphore from "effect/Semaphore";
import * as Stream from "effect/Stream";
import * as SecureRandom from "effect/crypto/SecureRandom";
import * as SqlClient from "effect/sql/SqlClient";

import * as ProjectStore from "../orchestration-v2/ProjectStore.ts";
import * as OrchestrationEventStore from "../persistence/OrchestrationEventStore.ts";
import * as ManagedProjectFolders from "../project/ManagedProjectFolders.ts";
import * as ProjectCloneTracker from "../project/ProjectCloneTracker.ts";
import * as ProjectService from "../project/ProjectService.ts";
import { forkParked } from "../serverActivation.ts";
import { isWithinRoot } from "../workspace/KnownWorkspaces.ts";
import * as NodeGroup from "./NodeGroup.ts";
import * as PeerLinks from "./PeerLinks.ts";
import * as SharedFolders from "./SharedFolders.ts";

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

/** A project's settings are read from its folder, which can stop answering at any time. */
const CHANGE_TIMEOUT = "20 seconds";
/** Longer than a peer looks for a folder before it gives up by itself. */
const PEER_TIMEOUT = "30 seconds";
/** For up to a minute NFS can show a node what was at a path before the folder was made. */
const SECOND_LOOK_AFTER = "65 seconds";
const REMOVALS_PER_REQUEST = 1_000;
const RETRY_AFTER = Duration.minutes(1);
const RETRY_AFTER_AT_MOST = Duration.minutes(30);

type OfferError = PeerLinkError | LinkRefusedError | LinkFailedError;

/** What a peer has yet to hear. */
interface Owed {
  removals: boolean;
  /** Every project, not read from the store yet. */
  everything: boolean;
  /** `isNew`: worth a second look when the peer does not find the folder. */
  readonly projects: Map<ProjectId, { readonly isNew: boolean }>;
}

interface News {
  readonly isNew?: boolean;
  readonly removals?: boolean;
  readonly everything?: boolean;
}

const lesser = (left: SharedProjectId, right: SharedProjectId) => (left < right ? left : right);

const make = Effect.gen(function* () {
  const projects = yield* ProjectService.ProjectService;
  const store = yield* ProjectStore.ProjectStoreV2;
  const clones = yield* ProjectCloneTracker.ProjectCloneTracker;
  const managedFolders = yield* ManagedProjectFolders.ManagedProjectFolders;
  const events = yield* OrchestrationEventStore.OrchestrationEventStore;
  const group = yield* NodeGroup.NodeGroup;
  const links = yield* PeerLinks.PeerLinks;
  const folders = yield* SharedFolders.SharedFolders;
  const sql = yield* SqlClient.SqlClient;
  const random = yield* SecureRandom.SecureRandom;
  const path = yield* Path.Path;
  const newId = random.uuidV4().pipe(Effect.orDie);
  const newCommandId = Effect.map(newId, (id) => CommandId.make(`shared-project:${id}`));

  // Held while a peer is asked, so the code that answers peers must never take it: two nodes that
  // offer each other one project would wait for each other.
  const offering = yield* KeyedLock.make<ProjectId>();
  // Held while an id is compared and set, or a copy is made or removed here.
  const settling = yield* Semaphore.make(1);
  const owed = new Map<EnvironmentId, Owed>();
  const tellers = yield* FiberMap.make<EnvironmentId>();
  const background = yield* FiberSet.make();

  const orFail =
    (message: string) =>
    <A, E, R>(effect: Effect.Effect<A, E, R>) =>
      effect.pipe(
        Effect.catch((cause) =>
          Effect.logWarning(message, { cause }).pipe(
            Effect.andThen(Effect.fail(new LinkFailedError({ message }))),
          ),
        ),
      );
  const listProjects = (options?: { readonly includeDeleted: boolean }) =>
    store.list(options).pipe(orFail("This node could not read its projects."));
  const removedIds = sql<{ readonly id: string }>`
    SELECT shared_id AS id FROM shared_project_removals
  `.pipe(
    Effect.map((rows) => new Set(rows.map(({ id }) => SharedProjectId.make(id)))),
    orFail("This node could not read which projects were removed."),
  );
  const recordRemovals = Effect.fnUntraced(function* (ids: ReadonlyArray<SharedProjectId>) {
    const removedAt = DateTime.formatIso(yield* DateTime.now);
    yield* Effect.forEach(
      ids,
      (id) => sql`
        INSERT OR IGNORE INTO shared_project_removals (shared_id, removed_at)
        VALUES (${id}, ${removedAt})
      `,
      { discard: true },
    ).pipe(sql.withTransaction);
  }, orFail("This node could not save which projects were removed."));

  /**
   * Gives a project the lesser of its own id and `offered`, so that all copies end with the same
   * one, whichever nodes meet first. Null when the project is gone.
   */
  const settle = Effect.fnUntraced(function* (projectId: ProjectId, offered: SharedProjectId) {
    const row = Option.getOrUndefined(yield* store.get(projectId));
    if (row === undefined) return null;
    const settled = row.sharedId === null ? offered : lesser(row.sharedId, offered);
    if (settled !== row.sharedId) {
      yield* projects
        .update({ commandId: yield* newCommandId, projectId, sharedId: settled })
        .pipe(Effect.timeout(CHANGE_TIMEOUT));
    }
    return { before: row.sharedId, settled };
  }, orFail("This node could not save that the project is shared."));

  const isKeptHere = Effect.fnUntraced(function* (projectId: ProjectId) {
    const clone = yield* clones.get(projectId);
    // Git clones into an empty folder only, so no file may be put there before it is done.
    if (clone !== null && clone.phase !== "done") return true;
    return yield* managedFolders.isScratchProject(projectId);
  });

  const askPeer = <A, E>(
    environmentId: EnvironmentId,
    use: (client: PeerLinks.LinkClient) => Effect.Effect<A, E>,
  ): Effect.Effect<A, OfferError> =>
    links.call(environmentId, use).pipe(
      Effect.timeoutOrElse({
        duration: PEER_TIMEOUT,
        orElse: () =>
          Effect.fail(new LinkFailedError({ message: "The other node took too long to answer." })),
      }),
    );

  /** The peer's answer; null when the project is not one to share. */
  const offer = Effect.fn("SharedProjects.offer")(
    function* (environmentId: EnvironmentId, projectId: ProjectId) {
      if (yield* isKeptHere(projectId)) return null;
      const row = Option.getOrUndefined(
        yield* store.get(projectId).pipe(orFail("This node could not read its projects.")),
      );
      if (row === undefined) return null;
      const sent = row.sharedId ?? SharedProjectId.make(yield* newId);
      const answer = yield* folders.withProbe(row.workspaceRoot, (probe) =>
        askPeer(environmentId, (client) =>
          client.projects.offer({
            headers: {},
            payload: { sharedId: sent, title: row.title, probe },
          }),
        ),
      );
      if (!("sharedId" in answer)) return answer;
      // The peer may not know yet that its project was removed on all nodes.
      if ((yield* removedIds).has(answer.sharedId)) return { outcome: "removed" as const };
      const own = yield* settling.withPermits(1)(settle(projectId, answer.sharedId));
      if (own !== null && own.settled !== sent) yield* retell(projectId);
      return answer;
    },
    (effect, _environmentId, projectId) => offering.withLock(projectId, effect),
  );

  /**
   * One pass over what a peer is owed. True when something is left to try again later. What it takes
   * it puts back unless the peer answered, so nothing is lost when the pass ends early.
   */
  const tellOnce = Effect.fnUntraced(function* (
    environmentId: EnvironmentId,
    due: Owed,
  ): Effect.fn.Return<boolean, OfferError> {
    // First, or the peer could offer a removed project back under its old id.
    if (due.removals) {
      due.removals = false;
      yield* removedIds.pipe(
        Effect.flatMap((ids) =>
          Effect.forEach(
            Arr.chunksOf(ids, REMOVALS_PER_REQUEST),
            (sharedIds) =>
              askPeer(environmentId, (client) =>
                client.projects.remove({ headers: {}, payload: { sharedIds } }),
              ),
            { discard: true },
          ),
        ),
        Effect.onError(() => Effect.sync(() => void (due.removals = true))),
      );
    }
    if (due.everything) {
      due.everything = false;
      const rows = yield* listProjects().pipe(
        Effect.onError(() => Effect.sync(() => void (due.everything = true))),
      );
      for (const { projectId } of rows) {
        if (!due.projects.has(projectId)) due.projects.set(projectId, { isNew: false });
      }
    }
    let failed = false;
    for (const [projectId, { isNew }] of Array.from(due.projects)) {
      due.projects.delete(projectId);
      const answer = yield* offer(environmentId, projectId).pipe(
        Effect.catchTags({
          LinkRefusedError: ({ message }) =>
            Effect.as(Effect.logDebug("A project is not shared.", { projectId, message }), null),
        }),
        Effect.onError(() =>
          Effect.sync(() => {
            if (!due.projects.has(projectId)) due.projects.set(projectId, { isNew });
          }),
        ),
        Effect.catchTags({
          LinkFailedError: ({ message }) =>
            Effect.as(
              Effect.logInfo("A project is offered again later.", { projectId, message }),
              "failed" as const,
            ),
        }),
      );
      if (answer === "failed") failed = true;
      else if (isNew && answer?.outcome === "not_found") {
        yield* FiberSet.run(
          background,
          Effect.delay(
            Effect.suspend(() => tell(environmentId, [projectId])),
            SECOND_LOOK_AFTER,
          ),
        );
      }
    }
    return failed;
  });

  // Untraced: a span would last as long as the peer keeps failing.
  const tellUntilDone = Effect.fnUntraced(
    function* (environmentId: EnvironmentId, due: Owed) {
      for (let wait = RETRY_AFTER; ; wait = Duration.times(wait, 2)) {
        const failed = yield* tellOnce(environmentId, due).pipe(
          Effect.catchTags({ LinkFailedError: () => Effect.succeed(true) }),
        );
        if (!failed) return;
        yield* Effect.sleep(Duration.min(wait, RETRY_AFTER_AT_MOST));
      }
    },
    // The link is down or refused. Once it is back, `peerOnline` starts this again.
    (effect) => Effect.ignore(effect),
  );

  /** Adds to what a peer is owed and starts telling it now, in the background. */
  const tell: (
    environmentId: EnvironmentId,
    projectIds: ReadonlyArray<ProjectId>,
    more?: News,
  ) => Effect.Effect<void> = (environmentId, projectIds, more = {}) =>
    Effect.suspend(() => {
      const due = owed.get(environmentId) ?? {
        removals: false,
        everything: false,
        projects: new Map(),
      };
      owed.set(environmentId, due);
      due.removals ||= more.removals === true;
      due.everything ||= more.everything === true;
      for (const projectId of projectIds) {
        due.projects.set(projectId, { isNew: more.isNew === true });
      }
      // Replaces a wait for the next try. A pass that is cut short still owes its project.
      return FiberMap.run(tellers, environmentId, tellUntilDone(environmentId, due));
    }).pipe(Effect.asVoid);

  const tellAll = (projectIds: ReadonlyArray<ProjectId>, more?: News) =>
    Effect.flatMap(group.peers, (peers) =>
      Effect.forEach(peers, ({ environmentId }) => tell(environmentId, projectIds, more), {
        discard: true,
      }),
    );

  /**
   * Passes a changed id on. In a fiber of its own: `tell` ends the one that tells the same peer,
   * which can be the one that asks for this.
   */
  const retell = (projectId: ProjectId) =>
    FiberSet.run(
      background,
      Effect.suspend(() => tellAll([projectId])),
    ).pipe(Effect.asVoid);

  /** What this node knows of a shared project without a look at its folder. */
  const knownCopy = Effect.fnUntraced(function* (
    sharedId: SharedProjectId,
  ): Effect.fn.Return<SharedProjectOfferResult | undefined, LinkFailedError> {
    if ((yield* removedIds).has(sharedId)) return { outcome: "removed" };
    const copies = (yield* listProjects({ includeDeleted: true })).filter(
      (row) => row.sharedId === sharedId,
    );
    // A project added again after it was removed here can carry the id of the deleted one.
    const copy = copies.find((row) => row.deletedAt === null);
    if (copy !== undefined) return { outcome: "matched", projectId: copy.projectId, sharedId };
    return copies.length > 0 ? { outcome: "removed" } : undefined;
  });

  const copyAt = Effect.fnUntraced(function* (
    folder: string,
    { sharedId, title }: SharedProjectOffer,
  ): Effect.fn.Return<SharedProjectOfferResult, LinkRefusedError | LinkFailedError> {
    const all = yield* listProjects({ includeDeleted: true });
    const rows = all.filter((row) => row.deletedAt === null);
    const root =
      rows.find((row) => row.workspaceRoot === folder)?.workspaceRoot ??
      (yield* folders.sameAs(
        folder,
        rows.map((row) => row.workspaceRoot),
      ));
    const existing = rows.find((row) => row.workspaceRoot === root);
    if (existing !== undefined) {
      const { projectId } = existing;
      const own = yield* settle(projectId, sharedId);
      // The nodes that share it with this one by the old id do not hear of the new one otherwise.
      if (own?.before != null && own.before !== own.settled) yield* retell(projectId);
      return { outcome: "matched", projectId, sharedId: own?.settled ?? sharedId };
    }
    // A node that left the group and came back offers the project under a new id, so the folder too
    // says whether the copy was removed here. One removed on all nodes may be made anew.
    const last = all
      .filter((row) => row.workspaceRoot === folder)
      .toSorted((left, right) => (left.deletedAt! < right.deletedAt! ? 1 : -1))[0];
    if (last != null && last.sharedId !== null && !(yield* removedIds).has(last.sharedId)) {
      return { outcome: "removed" };
    }
    const projectId = ProjectId.make(yield* newId);
    yield* projects
      .create({
        commandId: yield* newCommandId,
        projectId,
        title,
        workspaceRoot: folder,
        sharedId,
      })
      .pipe(
        Effect.catchTags({
          ProjectInvalidError: ({ detail }) =>
            Effect.fail(new LinkRefusedError({ message: detail })),
        }),
        Effect.timeout(CHANGE_TIMEOUT),
        Effect.catchIf(
          (error) => error._tag !== "LinkRefusedError",
          (cause) => Effect.fail(cause).pipe(orFail("This node could not add the project.")),
        ),
      );
    return { outcome: "created", projectId, sharedId };
  });

  const removeCopies = Effect.fnUntraced(function* (sharedIds: ReadonlySet<SharedProjectId>) {
    for (const row of yield* listProjects()) {
      if (row.sharedId === null || !sharedIds.has(row.sharedId)) continue;
      yield* projects
        .delete({ commandId: yield* newCommandId, projectId: row.projectId, force: true })
        .pipe(orFail("This node could not remove the project."));
    }
  });

  /** Without a group no other node has a copy, so nothing may offer to remove one there. */
  const forgetSharedIds = Effect.gen(function* () {
    for (const row of yield* listProjects()) {
      if (row.sharedId === null) continue;
      yield* projects.update({
        commandId: yield* newCommandId,
        projectId: row.projectId,
        sharedId: null,
      });
    }
  }).pipe(settling.withPermits(1), Effect.ignoreCause({ log: true }));

  // New projects without an id. One with an id came from a node that offers it to all others.
  const newProjects = Stream.unwrap(
    Effect.map(events.latestApplicationSequence, (afterSequence) =>
      events.streamProjectedApplicationEvents({
        afterSequence,
        filter: (stored) =>
          "aggregateKind" in stored &&
          ((stored.type === "project.created" && stored.payload.sharedId == null) ||
            (stored.type === "project.meta-updated" && stored.payload.workspaceRoot !== undefined)),
        project: ({ sequence, ...stored }) => ({
          sequence,
          projectId: "aggregateKind" in stored ? stored.aggregateId : null,
        }),
      }),
    ),
  ).pipe(
    Stream.tapCause((cause) => Effect.logWarning("New projects are not shared for now.", cause)),
    Stream.retry(Schedule.spaced(RETRY_AFTER)),
  );

  const newClones = clones.stream.pipe(
    Stream.mapAccum(
      () => new Set<ProjectId>(),
      (before, snapshots) => {
        const done = new Set(
          snapshots.flatMap(({ phase, projectId }) => (phase === "done" ? [projectId] : [])),
        );
        return [done, [...done].filter((projectId) => !before.has(projectId))] as const;
      },
    ),
  );

  return SharedProjects.of({
    findOnPeer: Effect.fn("SharedProjects.findOnPeer")((environmentId, folder) =>
      folders
        .withProbe(folder, (probe) =>
          askPeer(environmentId, (client) =>
            client.projects.findFolder({ headers: {}, payload: { probe } }),
          ),
        )
        .pipe(
          Effect.map(({ path, projectId }) =>
            path === null ? Option.none() : Option.some({ path, projectId }),
          ),
        ),
    ),
    projectOnPeer: Effect.fn("SharedProjects.projectOnPeer")((environmentId, projectId) =>
      offer(environmentId, projectId).pipe(
        Effect.map((answer) =>
          answer !== null && "projectId" in answer ? Option.some(answer.projectId) : Option.none(),
        ),
      ),
    ),
    removeOnAllNodes: Effect.fn("SharedProjects.removeOnAllNodes")((sharedId) =>
      recordRemovals([sharedId]).pipe(
        Effect.andThen(tellAll([], { removals: true })),
        Effect.ignore,
      ),
    ),
    receiveOffer: Effect.fn("SharedProjects.receiveOffer")(function* (received) {
      const known = yield* knownCopy(received.sharedId);
      if (known !== undefined) return known;
      const folder = yield* folders.find(received.probe);
      if (folder === null) return { outcome: "not_found" as const };
      return yield* knownCopy(received.sharedId).pipe(
        Effect.filterOrElse(Predicate.isNotUndefined, () => copyAt(folder, received)),
        settling.withPermits(1),
      );
    }),
    receiveRemovals: Effect.fn("SharedProjects.receiveRemovals")(({ sharedIds }) =>
      // Saved here too: this node may meet one that was away before the sender does.
      recordRemovals(sharedIds).pipe(
        Effect.andThen(removeCopies(new Set(sharedIds))),
        settling.withPermits(1),
      ),
    ),
    receiveFind: Effect.fn("SharedProjects.receiveFind")(function* (probe) {
      const folder = yield* folders.find(probe);
      if (folder === null) return { path: null, projectId: null };
      const holders = (yield* listProjects())
        .filter((row) => isWithinRoot(path, folder, row.workspaceRoot))
        .toSorted((left, right) => right.workspaceRoot.length - left.workspaceRoot.length);
      return { path: folder, projectId: holders[0]?.projectId ?? null };
    }),
    start: Effect.fn("SharedProjects.start")(function* () {
      yield* forkParked(
        Stream.runForEach(group.peerOnline, (environmentId) =>
          tell(environmentId, [], { removals: true, everything: true }),
        ),
      );
      yield* forkParked(
        Stream.runForEach(newProjects, ({ projectId }) =>
          tellAll(projectId === null ? [] : [projectId], { isNew: true }),
        ),
      );
      yield* forkParked(
        Stream.runForEach(newClones, (projectId) => tellAll([projectId], { isNew: true })),
      );
      yield* forkParked(
        group.joinedChanges.pipe(
          Stream.zipWithPrevious,
          Stream.filter(([before, joined]) => Option.getOrElse(before, () => false) && !joined),
          Stream.runForEach(() => forgetSharedIds),
        ),
      );
    }),
  });
});

export const layer = Layer.effect(SharedProjects, make).pipe(Layer.provide(SharedFolders.layer));
