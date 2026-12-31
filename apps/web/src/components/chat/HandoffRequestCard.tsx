import { useAtomValue } from "@effect/atom-react";
import {
  handoffRequestDisplay,
  type HandoffRequestItem,
} from "@rs3/client-runtime/handoff-request";
import {
  atomCommandFailureMessage,
  isAtomCommandInterrupted,
} from "@rs3/client-runtime/state/runtime";
import { defaultHandoffTarget } from "@rs3/client-runtime/state/thread-handoff";
import type { EnvironmentId, OrchestrationV2ProjectedTurnItem } from "@rs3/contracts";
import { CheckIcon, LockIcon, MinusIcon, MonitorUpIcon, TriangleAlertIcon } from "lucide-react";
import { useRef, useState } from "react";

import { useQuietThreadShellSelector } from "~/state/entities";
import { useEnvironmentQuery } from "~/state/query";
import { threadHandoffEnvironment } from "~/state/threadHandoff";
import { useAtomCommand } from "~/state/use-atom-command";
import { textDirection } from "~/textDirection";
import { Button } from "../ui/button";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "../ui/select";
import { NodeLoadSummary, useNodeLoads } from "./NodeLoads";
import { WorkLogRow } from "./WorkLog";

const TITLE = "Move to another node";

const ANSWER_ICONS = {
  accepted: CheckIcon,
  failed: TriangleAlertIcon,
  declined: MinusIcon,
} as const;

/** An agent's ask to move its thread: the user picks the node and moves it, or declines. */
export function HandoffRequestCard(props: {
  readonly environmentId: EnvironmentId;
  readonly item: HandoffRequestItem;
  readonly visibility: OrchestrationV2ProjectedTurnItem["visibility"];
}) {
  const display = handoffRequestDisplay(props.item, props.visibility);
  if (display.kind === "pending") {
    return <PendingHandoffRequest environmentId={props.environmentId} item={props.item} />;
  }
  const Icon = display.kind === "answered" ? ANSWER_ICONS[display.outcome] : LockIcon;
  const detail = display.kind === "answered" ? display.detail : null;
  return (
    <WorkLogRow
      data-v2-item-type={props.item.type}
      icon={<Icon className="size-3.5 text-icon-muted" aria-hidden />}
      wrapLabel
      label={
        <>
          {TITLE} · {display.label}
          {detail === null ? null : `: ${detail}`}
        </>
      }
    />
  );
}

const hasOwnWorktree = (shell: { readonly worktreePath: string | null } | null) =>
  shell !== null && shell.worktreePath !== null;

function PendingHandoffRequest(props: {
  readonly environmentId: EnvironmentId;
  readonly item: HandoffRequestItem;
}) {
  const { environmentId, item } = props;
  const thread = { environmentId, threadId: item.threadId };
  const canMove = useAtomValue(threadHandoffEnvironment.start.permissionAtom(environmentId));
  const inWorktree = useQuietThreadShellSelector(thread, hasOwnWorktree);
  const targets = useEnvironmentQuery(
    threadHandoffEnvironment.options({ environmentId, input: { threadId: item.threadId } }),
  );
  const loads = useNodeLoads(environmentId);
  const start = useAtomCommand(threadHandoffEnvironment.start, { reportFailure: false });
  const cancel = useAtomCommand(threadHandoffEnvironment.cancel, { reportFailure: false });
  const [picked, setPicked] = useState<EnvironmentId | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Two clicks can land before a render.
  const inFlight = useRef(false);

  const options = targets.data?.options ?? [];
  const target = defaultHandoffTarget(options, picked ?? item.environmentId);
  const blocked = targets.data?.blocked ?? null;
  const reason = blocked ?? target?.reason ?? null;
  const disabled = submitting || !canMove;
  const asking = targets.data === null && targets.error === null;

  const answer = async (send: () => ReturnType<typeof start> | ReturnType<typeof cancel>) => {
    if (inFlight.current) return;
    inFlight.current = true;
    setSubmitting(true);
    setError(null);
    const result = await send();
    inFlight.current = false;
    setSubmitting(false);
    if (result._tag !== "Failure" || isAtomCommandInterrupted(result)) return;
    setError(atomCommandFailureMessage(result));
    targets.refresh();
  };

  return (
    <section
      data-v2-item-type={item.type}
      aria-label={TITLE}
      className="flex min-w-0 flex-col rounded-xl border border-border/60 bg-card p-1"
    >
      <div className="flex min-h-9 min-w-0 items-center gap-2 px-2.5 py-1.5">
        <MonitorUpIcon aria-hidden className="size-4 shrink-0 text-icon-muted" />
        <h3 className="min-w-0 flex-1 font-medium text-foreground text-sm">
          {item.label === undefined ? (
            "Move this thread to another node?"
          ) : (
            <>
              Move this thread to <bdi>{item.label}</bdi>?
            </>
          )}
        </h3>
      </div>
      <div className="flex min-w-0 flex-col gap-3 rounded-lg border border-border bg-background p-3">
        {item.reason === undefined ? null : (
          <p
            dir={textDirection(item.reason)}
            className="min-w-0 whitespace-pre-line text-foreground text-sm wrap-anywhere"
          >
            {item.reason}
          </p>
        )}
        <div className="flex min-w-0 flex-col gap-2">
          <Select
            value={target?.environmentId ?? null}
            disabled={disabled || options.length === 0}
            onValueChange={(value) => {
              if (value === null) return;
              setPicked(value);
              setError(null);
            }}
          >
            <SelectTrigger size="sm" aria-label="Node to continue on">
              <SelectValue>
                {target === undefined ? (
                  asking ? (
                    "Asking the nodes…"
                  ) : (
                    "Choose a node"
                  )
                ) : (
                  <span dir={textDirection(target.label)}>{target.label}</span>
                )}
              </SelectValue>
            </SelectTrigger>
            <SelectPopup alignItemWithTrigger={false} className="max-w-(--available-width)">
              {options.map((option) => (
                <SelectItem
                  key={option.environmentId}
                  value={option.environmentId}
                  disabled={option.reason !== null}
                >
                  <span className="flex min-w-0 flex-col gap-0.5 py-0.5">
                    <span className="truncate" dir={textDirection(option.label)}>
                      {option.label}
                    </span>
                    {option.reason === null ? (
                      <NodeLoadSummary
                        reading={loads.readings.get(option.environmentId)}
                        failed={loads.failed}
                      />
                    ) : (
                      <span className="text-muted-foreground text-xs">{option.reason}</span>
                    )}
                  </span>
                </SelectItem>
              ))}
            </SelectPopup>
          </Select>
          {target === undefined || target.reason !== null ? null : (
            <NodeLoadSummary
              detailed
              reading={loads.readings.get(target.environmentId)}
              failed={loads.failed}
            />
          )}
        </div>
        <p className="min-w-0 text-muted-foreground text-xs">
          The whole conversation moves, and this copy closes.
          {inWorktree
            ? " If that node does not see this worktree, it makes its own with your commits and uncommitted changes. Files that Git ignores stay here."
            : null}
        </p>
        {(error ?? targets.error) !== null ? (
          <p role="alert" className="text-destructive text-xs">
            {error ?? targets.error}
          </p>
        ) : !canMove ? (
          <p className="text-muted-foreground text-xs">
            Only someone who can run agents on this node can answer.
          </p>
        ) : reason !== null ? (
          <div role="status" className="flex min-w-0 items-start gap-2 text-xs">
            <p className="min-w-0 flex-1 text-warning-foreground">{reason}</p>
            <Button
              type="button"
              size="xs"
              variant="ghost"
              disabled={targets.isPending}
              onClick={targets.refresh}
            >
              {targets.isPending ? "Checking…" : "Check again"}
            </Button>
          </div>
        ) : null}
        <div className="flex flex-wrap items-center justify-end gap-1">
          <Button
            type="button"
            disabled={disabled || target === undefined || reason !== null}
            onClick={() => {
              if (target === undefined) return;
              void answer(() =>
                start({
                  environmentId,
                  input: {
                    threadId: item.threadId,
                    environmentId: target.environmentId,
                    turnItemId: item.id,
                  },
                }),
              );
            }}
          >
            Move
          </Button>
          <Button
            type="button"
            variant="ghost-muted"
            disabled={disabled}
            onClick={() =>
              void answer(() =>
                cancel({ environmentId, input: { threadId: item.threadId, turnItemId: item.id } }),
              )
            }
          >
            Not now
          </Button>
        </div>
      </div>
    </section>
  );
}
