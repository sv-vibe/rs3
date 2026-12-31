import {
  type EnvironmentId,
  type OrchestrationV2ThreadShell,
  type ScopedThreadRef,
  type ThreadHandoffOption,
  WS_METHODS,
} from "@rs3/contracts";
import { Atom, type AtomRegistry } from "effect/reactivity";

import type { EnvironmentRegistry } from "../connection/registry.ts";
import {
  lazyScopedThreadKeySet,
  parseScopedThreadKey,
  scopeThreadRef,
} from "../environment/scoped.ts";
import type { EnvironmentCatalogState } from "./connections.ts";
import type { EnvironmentThreadShell } from "./models.ts";
import { createEnvironmentRpcCommand, createEnvironmentRpcQueryAtomFamily } from "./runtime.ts";

export type ThreadHandoff = NonNullable<OrchestrationV2ThreadShell["handoff"]>;
type DepartedHandoff = Extract<ThreadHandoff, { readonly state: "departed" }>;
type HandoffShell = Pick<EnvironmentThreadShell, "handoff">;

/** Moving threads to other nodes of the group, as one environment's server does it. */
export function createThreadHandoffEnvironmentAtoms<R, E>(
  runtime: Atom.AtomRuntime<EnvironmentRegistry | R, E>,
  options: {
    /** Changes when what keeps the thread from moving may have, such as a background task's end. */
    readonly blockersAtom: (ref: ScopedThreadRef) => Atom.Atom<unknown>;
  },
) {
  const sameThread = {
    mode: "singleFlight" as const,
    key: (target: {
      readonly environmentId: EnvironmentId;
      readonly input: { readonly threadId: string };
    }) => JSON.stringify([target.environmentId, target.input.threadId]),
  };
  return {
    options: createEnvironmentRpcQueryAtomFamily(runtime, {
      label: "environment-data:thread-handoff:options",
      tag: WS_METHODS.threadHandoffOptions,
      // Each read asks every node for the thread's project.
      staleTimeMs: 15_000,
      refreshTrigger: ({ environmentId, input }) =>
        options.blockersAtom(scopeThreadRef(environmentId, input.threadId)),
    }),
    start: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:thread-handoff:start",
      tag: WS_METHODS.threadHandoffStart,
      concurrency: sameThread,
    }),
    cancel: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:thread-handoff:cancel",
      tag: WS_METHODS.threadHandoffCancel,
      concurrency: sameThread,
    }),
    takeBack: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:thread-handoff:take-back",
      tag: WS_METHODS.threadHandoffTakeBack,
      concurrency: sameThread,
    }),
  };
}

/** A thread can start a move unless one is waiting, under way or done. */
const threadCanStartHandoff = (handoff: ThreadHandoff | null | undefined): boolean =>
  handoff == null || handoff.state === "failed";

/** Whether a thread's menu offers a move. What stands in its way right now, the server says. */
export const threadOffersMove = (
  thread: Pick<EnvironmentThreadShell, "lineage" | "handoff" | "archivedAt" | "delegatedFrom">,
): boolean =>
  threadCanChangeProject(thread) && thread.archivedAt === null && thread.delegatedFrom === null;

export const threadCanChangeProject = (
  thread: Pick<EnvironmentThreadShell, "lineage" | "handoff">,
): boolean =>
  thread.lineage.sideChat !== true &&
  thread.lineage.relationshipToParent !== "subagent" &&
  threadCanStartHandoff(thread.handoff);

/** The copy left behind takes no messages once the move is under way. */
export const threadHandoffClosesComposer = (
  handoff: ThreadHandoff | null | undefined,
): handoff is Extract<ThreadHandoff, { state: "departing" | "departed" }> =>
  handoff?.state === "departing" || handoff?.state === "departed";

/** Why the composer is closed while a thread moves away, or null when it is open. */
export function threadHandoffClosedReason(
  handoff: ThreadHandoff | null | undefined,
): string | null {
  if (!threadHandoffClosesComposer(handoff)) return null;
  if (handoff.state === "departing") return `Moving to ${handoff.label}`;
  return handoff.returning === true
    ? `Coming back from ${handoff.label}`
    : `Continues on ${handoff.label}`;
}

/**
 * The node a move starts on before the user picks: `preferred`, also when it cannot take the
 * thread, so its reason shows; else the only one that can. Otherwise the choice stays blank.
 */
export function defaultHandoffTarget(
  options: ReadonlyArray<ThreadHandoffOption>,
  preferred: EnvironmentId | null | undefined,
): ThreadHandoffOption | undefined {
  const movable = options.filter((option) => option.reason === null);
  return (
    options.find((option) => option.environmentId === preferred) ??
    (movable.length === 1 ? movable[0] : undefined)
  );
}

export interface ThreadHandoffNotice {
  readonly tone: "info" | "warning" | "error";
  readonly title: string;
  readonly description: string | null;
}

function departedNotice(handoff: DepartedHandoff): ThreadHandoffNotice {
  const { label, progress } = handoff;
  const unreachable = progress === "unreachable";
  if (handoff.returning === true) {
    return {
      tone: unreachable ? "warning" : "info",
      title: `Coming back from ${label}`,
      description: unreachable
        ? `${label} does not answer. The thread returns once it does.`
        : "It returns when its turn there ends.",
    };
  }
  // The title says how the thread is doing: a narrow notice hides the description.
  const description = "The thread moved there.";
  switch (progress) {
    case "running":
      return { tone: "info", title: `Running on ${label}`, description };
    case "waiting_for_user":
      return { tone: "warning", title: `Waiting for you on ${label}`, description };
    case "finished":
      return { tone: "info", title: `Finished on ${label}`, description };
    case "unreachable":
      return {
        tone: "warning",
        title: `${label} does not answer`,
        description: "The thread moved there, so how it is doing is not known.",
      };
    default:
      return { tone: "info", title: `Continues on ${label}`, description };
  }
}

/**
 * Whether only giving up on the other node brings the thread back here: it does not answer, also
 * not to say whether the thread arrived. A move that goes well waits for that answer too.
 */
export const threadHandoffNeedsAbandon = (
  handoff: Extract<ThreadHandoff, { state: "departing" | "departed" }>,
): boolean =>
  handoff.state === "departing"
    ? handoff.confirmingImport === true && handoff.problem !== undefined
    : handoff.progress === "unreachable";

/** What the thread's own page says about its move. */
export function threadHandoffNotice(handoff: ThreadHandoff): ThreadHandoffNotice {
  const { label } = handoff;
  switch (handoff.state) {
    case "pending":
      return {
        tone: "info",
        title: `Moves to ${label} after this turn`,
        description: "Sending a message keeps it here instead.",
      };
    case "departing":
      return {
        tone: handoff.problem === undefined ? "info" : "warning",
        title: `Moving to ${label}…`,
        description:
          handoff.problem ??
          (handoff.confirmingImport === true
            ? `Waiting for ${label} to confirm that the thread arrived.`
            : null),
      };
    case "departed":
      return departedNotice(handoff);
    case "failed":
      return {
        tone: "error",
        title: `Could not move to ${label}`,
        description: handoff.lastError,
      };
  }
}

/**
 * Where the copy `from` continues, or null when it was not moved. While a thread is taken back
 * both copies can briefly say that they moved to each other: then neither one leads anywhere.
 */
export function threadContinuation(
  from: ScopedThreadRef,
  shell: HandoffShell | null | undefined,
  shellOf: (ref: ScopedThreadRef) => HandoffShell | null,
): ScopedThreadRef | null {
  const handoff = shell?.handoff;
  if (handoff?.state !== "departed") return null;
  const there = scopeThreadRef(handoff.environmentId, handoff.threadId);
  const back = shellOf(there)?.handoff;
  return back?.state === "departed" &&
    back.environmentId === from.environmentId &&
    back.threadId === from.threadId
    ? null
    : there;
}

/**
 * Takes unsent drafts along when their thread moves to a node this client can open. The copy left
 * behind leads there, so a draft that stayed could not be reached; without that node, it stays.
 */
export function subscribeMovedThreadDrafts(input: {
  readonly registry: AtomRegistry.AtomRegistry;
  /** Keys of drafts holding something the user wrote. */
  readonly draftKeysAtom: Atom.Atom<ReadonlyArray<string>>;
  readonly threadRefsAtom: Atom.Atom<ReadonlyArray<ScopedThreadRef>>;
  readonly threadShellAtom: (ref: ScopedThreadRef) => Atom.Atom<HandoffShell | null>;
  readonly catalogValueAtom: Atom.Atom<EnvironmentCatalogState>;
  /** Leaves both drafts alone when `to` already has one of its own. */
  readonly move: (from: ScopedThreadRef, to: ScopedThreadRef) => void;
}): () => void {
  const threadKeysAtom = Atom.map(input.threadRefsAtom, lazyScopedThreadKeySet);
  const movesAtom = Atom.make((get) => {
    const threadKeys = get(threadKeysAtom);
    const moves: Array<readonly [ScopedThreadRef, ScopedThreadRef]> = [];
    for (const key of get(input.draftKeysAtom)) {
      const ref = parseScopedThreadKey(key);
      if (!ref || !threadKeys.has(key)) continue;
      const shell = get(input.threadShellAtom(ref));
      const there = threadContinuation(ref, shell, (other) => get(input.threadShellAtom(other)));
      if (
        there !== null &&
        get(input.catalogValueAtom).entries.get(there.environmentId)?.enabled === true
      ) {
        moves.push([ref, there]);
      }
    }
    return moves;
  });
  return input.registry.subscribe(
    movesAtom,
    (moves) => {
      for (const [from, to] of moves) input.move(from, to);
    },
    { immediate: true },
  );
}
