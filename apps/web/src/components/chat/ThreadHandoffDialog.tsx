import { useAtomValue } from "@effect/atom-react";
import {
  atomCommandFailureMessage,
  isAtomCommandInterrupted,
} from "@rs3/client-runtime/state/runtime";
import { defaultHandoffTarget } from "@rs3/client-runtime/state/thread-handoff";
import type { EnvironmentId, ScopedThreadRef } from "@rs3/contracts";
import { useState } from "react";

import { useQuietThreadShell } from "~/state/entities";
import { useEnvironmentQuery } from "~/state/query";
import {
  threadHandoffDialog,
  threadHandoffEnvironment,
  threadMoveAvailabilityAtom,
} from "~/state/threadHandoff";
import { useAtomCommand } from "~/state/use-atom-command";
import { textDirection } from "~/textDirection";
import { DialogWindow } from "../DialogWindow";
import { Button } from "../ui/button";
import {
  Dialog,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "../ui/dialog";
import { Radio, RadioGroup } from "../ui/radio-group";
import { Spinner } from "../ui/spinner";
import { stackedThreadToast, toastManager } from "../ui/toast";
import { NodeLoadSummary, useNodeLoads } from "./NodeLoads";

export function ThreadHandoffDialogHost() {
  // Mounted here for the menus that open this dialog.
  useAtomValue(threadMoveAvailabilityAtom);
  const request = useAtomValue(threadHandoffDialog.atom);
  if (request === null) return null;
  const close = () => threadHandoffDialog.close(request);
  return (
    <DialogWindow key={request.id} onWindowClosed={close}>
      <ThreadHandoffDialog threadRef={request.threadRef} onClose={close} />
    </DialogWindow>
  );
}

function ThreadHandoffDialog({
  threadRef,
  onClose,
}: {
  readonly threadRef: ScopedThreadRef;
  readonly onClose: () => void;
}) {
  const { environmentId, threadId } = threadRef;
  const shell = useQuietThreadShell(threadRef);
  const targets = useEnvironmentQuery(
    threadHandoffEnvironment.options({ environmentId, input: { threadId } }),
  );
  const loads = useNodeLoads(environmentId);
  const start = useAtomCommand(threadHandoffEnvironment.start, { reportFailure: false });
  const [picked, setPicked] = useState<EnvironmentId | null>(null);
  const options = targets.data?.options ?? [];
  const blocked = targets.data?.blocked ?? null;
  // A failed move starts over on the node it was going to.
  const failedOn = shell?.handoff?.state === "failed" ? shell.handoff.environmentId : null;
  const preferred = defaultHandoffTarget(options, picked ?? failedOn);
  const chosen = preferred?.reason === null ? preferred : undefined;

  // The move outlasts the dialog: the thread's own notice shows how it goes.
  const move = () => {
    if (chosen === undefined) return;
    onClose();
    void start({
      environmentId,
      input: { threadId, environmentId: chosen.environmentId },
    }).then((result) => {
      if (result._tag !== "Failure" || isAtomCommandInterrupted(result)) return;
      toastManager.add(
        stackedThreadToast({
          type: "error",
          title: `Could not move the thread to ${chosen.label}`,
          description: atomCommandFailureMessage(result),
          data: { fullDescription: true },
        }),
      );
    });
  };

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <DialogPopup className="max-w-lg">
        <DialogHeader>
          <DialogTitle>Continue on another node</DialogTitle>
          <DialogDescription>
            The whole conversation moves, and this copy closes. You can take the thread back later.
            {shell !== null && shell.worktreePath !== null
              ? " If the node does not see this worktree, it makes its own with your commits and uncommitted changes. Files that Git ignores stay here."
              : null}
          </DialogDescription>
        </DialogHeader>
        <DialogPanel>
          <div className="flex flex-col gap-4">
            {blocked === null ? null : (
              <div role="status" className="flex items-start gap-2 text-sm">
                <p className="min-w-0 flex-1 text-warning-foreground">{blocked}</p>
                <Button
                  size="xs"
                  variant="ghost"
                  disabled={targets.isPending}
                  onClick={targets.refresh}
                >
                  {targets.isPending ? "Checking…" : "Check again"}
                </Button>
              </div>
            )}
            {targets.data === null ? (
              targets.error === null ? (
                <p className="flex items-center gap-2 text-muted-foreground text-sm">
                  <Spinner size="sm" />
                  Asking the nodes…
                </p>
              ) : (
                <p role="alert" className="text-destructive text-sm">
                  {targets.error}
                </p>
              )
            ) : options.length === 0 ? (
              blocked === null ? (
                <p className="text-muted-foreground text-sm">There is no other node to go to.</p>
              ) : null
            ) : (
              <RadioGroup
                aria-label="Node to continue on"
                value={chosen?.environmentId ?? ""}
                disabled={blocked !== null}
                onValueChange={(value) => setPicked(value as EnvironmentId)}
              >
                {options.map((option) => (
                  <label
                    key={option.environmentId}
                    className="flex cursor-pointer items-start gap-2.5 rounded-lg border border-border p-3 text-sm has-data-disabled:cursor-default has-data-disabled:text-muted-foreground"
                  >
                    <Radio
                      className="mt-0.5"
                      value={option.environmentId}
                      disabled={option.reason !== null}
                    />
                    <span className="flex min-w-0 flex-1 flex-col gap-1">
                      <span className="truncate font-medium" dir={textDirection(option.label)}>
                        {option.label}
                      </span>
                      {option.reason === null ? (
                        <NodeLoadSummary
                          detailed={option === chosen}
                          reading={loads.readings.get(option.environmentId)}
                          failed={loads.failed}
                        />
                      ) : (
                        <span className="text-muted-foreground text-xs">{option.reason}</span>
                      )}
                    </span>
                  </label>
                ))}
              </RadioGroup>
            )}
          </div>
        </DialogPanel>
        <DialogFooter>
          <Button variant="outline" size="sm" onClick={onClose}>
            Cancel
          </Button>
          <Button size="sm" onClick={move} disabled={chosen === undefined || blocked !== null}>
            {chosen === undefined ? "Move thread" : `Move to ${chosen.label}`}
          </Button>
        </DialogFooter>
      </DialogPopup>
    </Dialog>
  );
}
