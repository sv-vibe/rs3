import { useAtomValue } from "@effect/atom-react";
import { scopeThreadRef } from "@rs3/client-runtime/environment";
import type { EnvironmentThreadShell } from "@rs3/client-runtime/state/models";
import {
  atomCommandFailureMessage,
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "@rs3/client-runtime/state/runtime";
import {
  type ThreadHandoff,
  threadContinuation,
  threadHandoffNeedsAbandon,
  threadHandoffNotice,
} from "@rs3/client-runtime/state/thread-handoff";
import { ThreadHandoffError } from "@rs3/contracts";
import { Navigate, useNavigate } from "@tanstack/react-router";
import * as Schema from "effect/Schema";
import { ArrowUpRightIcon, MonitorUpIcon, TriangleAlertIcon } from "lucide-react";
import { useState } from "react";

import { requestConfirmDialog } from "~/confirmDialog";
import { environmentCatalog } from "~/connection/catalog";
import { useThreadShell } from "~/state/entities";
import { useConnectedEnvironmentIds } from "~/state/environments";
import {
  dismissedThreadHandoffsAtom,
  openThreadHandoffDialog,
  threadHandoffEnvironment,
} from "~/state/threadHandoff";
import { useAtomCommand } from "~/state/use-atom-command";
import { appAtomRegistry } from "~/rpc/atomRegistry";
import { buildThreadRouteParams } from "../../threadRoutes";
import { Button } from "../ui/button";
import { stackedThreadToast, toastManager } from "../ui/toast";
import type { ComposerBannerStackItem } from "./ComposerBannerStack";

type HandoffShell = Pick<EnvironmentThreadShell, "environmentId" | "id" | "handoff">;
type Departed = Extract<ThreadHandoff, { readonly state: "departed" }>;

const isHandoffError = Schema.is(ThreadHandoffError);

/**
 * Takes the client to where a moved thread continues, so the conversation reads as one thread.
 * It stays on this copy while the app is not connected to that node or does not see the thread
 * there, and while this node cannot reach it: then this copy has something to say.
 */
export function ThreadHandoffFollower({ shell }: { readonly shell: HandoffShell | null }) {
  const handoff = shell?.handoff;
  return shell !== null && handoff?.state === "departed" && handoff.progress !== "unreachable" ? (
    <FollowDeparted shell={shell} handoff={handoff} />
  ) : null;
}

function FollowDeparted({
  shell,
  handoff,
}: {
  readonly shell: HandoffShell;
  readonly handoff: Departed;
}) {
  const connected = useConnectedEnvironmentIds().includes(handoff.environmentId);
  const target = useThreadShell(scopeThreadRef(handoff.environmentId, handoff.threadId));
  const there = threadContinuation(
    scopeThreadRef(shell.environmentId, shell.id),
    shell,
    () => target,
  );
  return connected && target !== null && there !== null ? (
    <Navigate to="/$environmentId/$threadId" params={buildThreadRouteParams(there)} replace />
  ) : null;
}

const failureToast = (title: string, description: string) =>
  toastManager.add(
    stackedThreadToast({ type: "error", title, description, data: { fullDescription: true } }),
  );

function KeepHereButton({ shell }: { readonly shell: HandoffShell }) {
  const { environmentId } = shell;
  const canCancel = useAtomValue(threadHandoffEnvironment.cancel.permissionAtom(environmentId));
  const cancel = useAtomCommand(threadHandoffEnvironment.cancel, { reportFailure: false });
  const [busy, setBusy] = useState(false);
  if (!canCancel) return null;
  return (
    <Button
      size="xs"
      variant="ghost"
      disabled={busy}
      onClick={() => {
        setBusy(true);
        void cancel({ environmentId, input: { threadId: shell.id } }).then((result) => {
          setBusy(false);
          if (result._tag !== "Failure" || isAtomCommandInterrupted(result)) return;
          failureToast("Could not cancel the move", atomCommandFailureMessage(result));
        });
      }}
    >
      Keep it here
    </Button>
  );
}

function TryAgainButton({ shell }: { readonly shell: HandoffShell }) {
  const canStart = useAtomValue(threadHandoffEnvironment.start.permissionAtom(shell.environmentId));
  return canStart ? (
    <Button
      size="xs"
      variant="ghost"
      onClick={() => openThreadHandoffDialog(scopeThreadRef(shell.environmentId, shell.id))}
    >
      Try again
    </Button>
  ) : null;
}

/** Opens the thread where it is now, or the page where this app can be connected to that node. */
function OpenThereButton({ handoff }: { readonly handoff: Departed }) {
  const navigate = useNavigate();
  const known = useAtomValue(
    environmentCatalog.catalogValueAtom,
    (catalog) => catalog.entries.get(handoff.environmentId)?.enabled === true,
  );
  return (
    <Button
      size="xs"
      variant="ghost"
      onClick={() =>
        void (known
          ? navigate({
              to: "/$environmentId/$threadId",
              params: buildThreadRouteParams(
                scopeThreadRef(handoff.environmentId, handoff.threadId),
              ),
            })
          : navigate({ to: "/settings/connections" }))
      }
    >
      {known ? "Open" : "Connect"}
      <ArrowUpRightIcon />
    </Button>
  );
}

function TakeBackButton({
  shell,
  handoff,
}: {
  readonly shell: HandoffShell;
  readonly handoff: Extract<ThreadHandoff, { readonly state: "departing" | "departed" }>;
}) {
  const { environmentId } = shell;
  const { label } = handoff;
  const canTakeBack = useAtomValue(threadHandoffEnvironment.takeBack.permissionAtom(environmentId));
  const takeBack = useAtomCommand(threadHandoffEnvironment.takeBack, { reportFailure: false });
  const [busy, setBusy] = useState(false);
  const givesUp = threadHandoffNeedsAbandon(handoff);
  // While it is on its way, there or back, all that is left is to stop waiting for that node.
  if (!canTakeBack || (!givesUp && (handoff.state === "departing" || handoff.returning === true))) {
    return null;
  }

  const run = async () => {
    let gone = false;
    if (!givesUp) {
      const result = await takeBack({ environmentId, input: { threadId: shell.id } });
      if (result._tag !== "Failure" || isAtomCommandInterrupted(result)) return;
      const error = squashAtomCommandFailure(result);
      gone = isHandoffError(error) && error.reason === "not_found";
      if (!gone && !(isHandoffError(error) && error.reason === "unreachable")) {
        failureToast("Could not take the thread back", atomCommandFailureMessage(result));
        return;
      }
    }
    const confirmed = await requestConfirmDialog(
      handoff.state === "departing"
        ? `Go on here without waiting for ${label}?\n` +
            `${label} has not said whether the thread arrived. If it did, the thread goes on there too, and both agents could change the same files.`
        : gone
          ? `The thread is no longer on ${label}. Go on from here?\n` +
            `What happened on ${label} since the move is missing here.`
          : `${label} does not answer. Go on from here?\n` +
            `What happened on ${label} since the move is missing here. If ${label} comes back, the thread there goes on too, and both agents could change the same files.`,
    );
    if (confirmed !== true) return;
    const result = await takeBack({
      environmentId,
      input: { threadId: shell.id, abandon: true },
    });
    if (result._tag !== "Failure" || isAtomCommandInterrupted(result)) return;
    failureToast("Could not take the thread back", atomCommandFailureMessage(result));
  };

  return (
    <Button
      size="xs"
      variant="ghost"
      disabled={busy}
      onClick={() => {
        setBusy(true);
        void run().then(() => setBusy(false));
      }}
    >
      {givesUp ? "Go on from here" : "Take back"}
    </Button>
  );
}

/** The notice for a thread's move to another node, with what the user can do about it. */
export function useThreadHandoffBannerItem(
  shell: HandoffShell | null,
): ComposerBannerStackItem | null {
  const cancel = useAtomCommand(threadHandoffEnvironment.cancel, { reportFailure: false });
  const dismissed = useAtomValue(dismissedThreadHandoffsAtom);
  const handoff = shell?.handoff ?? null;
  if (shell === null || handoff === null) return null;
  const { tone, title, description } = threadHandoffNotice(handoff);
  const notice = {
    id: `thread-handoff:${shell.id}:${handoff.handoffId}:${handoff.state}`,
    variant: tone,
    icon: tone === "info" ? <MonitorUpIcon /> : <TriangleAlertIcon />,
    title,
    description,
  } as const;
  switch (handoff.state) {
    case "pending":
      return { ...notice, actions: <KeepHereButton shell={shell} /> };
    case "departing":
      return threadHandoffNeedsAbandon(handoff)
        ? { ...notice, actions: <TakeBackButton shell={shell} handoff={handoff} /> }
        : notice;
    case "departed":
      return {
        ...notice,
        actions: (
          <>
            <TakeBackButton shell={shell} handoff={handoff} />
            <OpenThereButton handoff={handoff} />
          </>
        ),
      };
    case "failed":
      if (dismissed.has(handoff.handoffId)) return null;
      return {
        ...notice,
        actions: <TryAgainButton shell={shell} />,
        dismissLabel: "Dismiss",
        onDismiss: () => {
          // Hidden here at once; clearing it on the environment closes it on every client.
          appAtomRegistry.set(
            dismissedThreadHandoffsAtom,
            new Set([...dismissed, handoff.handoffId]),
          );
          void cancel({
            environmentId: shell.environmentId,
            input: { threadId: shell.id, handoffId: handoff.handoffId },
          });
        },
      };
  }
}
