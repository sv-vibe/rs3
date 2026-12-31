import { createNodeLoadEnvironmentAtoms } from "@rs3/client-runtime/state/node-loads";
import { createThreadHandoffEnvironmentAtoms } from "@rs3/client-runtime/state/thread-handoff";
import type { EnvironmentId } from "@rs3/contracts";
import { AsyncResult, Atom } from "effect/reactivity";

import { createThreadDialog } from "../components/chat/threadOverlayRetention";
import { connectionAtomRuntime } from "../connection/runtime";
import { appAtomRegistry } from "../rpc/atomRegistry";
import { nodeGroupEnvironment } from "./nodeGroup";
import { environmentSummaries } from "./presentation";
import { serverEnvironment } from "./server";
import { environmentThreadShells } from "./threads";

export const threadHandoffEnvironment = createThreadHandoffEnvironmentAtoms(connectionAtomRuntime, {
  blockersAtom: (ref) =>
    Atom.map(environmentThreadShells.quietThreadShellAtom(ref), (shell) =>
      shell === null
        ? null
        : JSON.stringify([
            shell.runtime?.status,
            shell.pendingBackgroundTasks.length,
            shell.runningSubagentCount,
            shell.worktreePath,
          ]),
    ),
});

export const nodeLoadEnvironment = createNodeLoadEnvironmentAtoms(connectionAtomRuntime);

/** Whether `environmentId` has other nodes to go to and this client may move its threads. */
const canMoveThreadsAtom = Atom.family((environmentId: EnvironmentId) =>
  Atom.make((get) => {
    const config = get(serverEnvironment.configValueAtom(environmentId));
    if (config?.environment.capabilities.nodeGroups !== true) return false;
    if (!get(threadHandoffEnvironment.start.permissionAtom(environmentId))) return false;
    const state = AsyncResult.getOrElse(
      get(nodeGroupEnvironment.state({ environmentId, input: {} })),
      () => null,
    );
    return state?.unavailable === null && (state.group?.members.length ?? 0) > 1;
  }).pipe(Atom.withLabel(`thread-handoff:available:${environmentId}`)),
);

/** Menus ask synchronously, so the root keeps this mounted and with it the answer current. */
export const threadMoveAvailabilityAtom = Atom.make((get) =>
  get(environmentSummaries.connectedEnvironmentIdsAtom)
    .filter((environmentId) => get(canMoveThreadsAtom(environmentId)))
    .join("\n"),
).pipe(Atom.withLabel("thread-handoff:availability"));

export function readCanMoveThreads(environmentId: EnvironmentId): boolean {
  return appAtomRegistry.get(canMoveThreadsAtom(environmentId));
}

export const threadHandoffDialog = createThreadDialog("thread-handoff:dialog-thread");
export const openThreadHandoffDialog = threadHandoffDialog.open;

/** Failed moves this client closed, hidden until the environment clears them. */
export const dismissedThreadHandoffsAtom = Atom.make<ReadonlySet<string>>(new Set<string>()).pipe(
  Atom.keepAlive,
  Atom.withLabel("thread-handoff:dismissed"),
);
