import {
  type EnvironmentId,
  type NodeId,
  type OrchestrationV2Subagent,
  type OrchestratorMcpDelegateTaskInput,
  OrchestratorMcpFailure,
  type OrchestratorMcpTaskCancelResult,
  type OrchestratorMcpThreadRun,
  type OrchestratorMcpThreadSendInput,
  type OrchestratorMcpThreadSendResult,
} from "@rs3/contracts";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import { constant } from "effect/Function";
import * as Layer from "effect/Layer";
import type * as Scope from "effect/Scope";

import type * as McpInvocationContext from "../mcp/McpInvocationContext.ts";

type ThreadScope = McpInvocationContext.McpThreadInvocationScope;

/**
 * `delegate_task` to a linked environment. The task's child is an ordinary
 * thread there, launched through the link; the parent here records the task
 * like a local one, without a child thread, and a follower completes it when
 * the thread there ends, so the parent wakes as it would for a local child.
 */
export class RemoteDelegation extends Context.Service<
  RemoteDelegation,
  {
    /**
     * Starts the task in the caller's folder there (`SharedProjects.findOnPeer`), or in a worktree
     * there from the caller's commit with `isolation: "worktree"`, and records it on the parent.
     */
    readonly delegate: (
      scope: ThreadScope,
      input: OrchestratorMcpDelegateTaskInput & {
        readonly target: NonNullable<OrchestratorMcpDelegateTaskInput["target"]> & {
          readonly environmentId: EnvironmentId;
        };
      },
    ) => Effect.Effect<{ readonly taskId: NodeId }, OrchestratorMcpFailure>;
    /**
     * A `rs3_thread_send` there that started or queued a run on the thread of
     * one of this thread's tasks that has its result: like a follow-up to a
     * finished child here, that run is a new task, whose id the send returns.
     * Any other send is returned as it came.
     */
    readonly followUp: (
      scope: McpInvocationContext.McpInvocationScope,
      environmentId: EnvironmentId,
      request: Pick<OrchestratorMcpThreadSendInput, "message" | "clientRequestId">,
      sent: OrchestratorMcpThreadSendResult,
    ) => Effect.Effect<OrchestratorMcpThreadSendResult, OrchestratorMcpFailure>;
    /**
     * Stops the task's thread there, then completes it here as cancelled. A
     * task that already has its result keeps it; its thread there is still
     * stopped, as cancelling a local task stops follow-up work on its child.
     */
    readonly cancel: (
      scope: ThreadScope,
      task: OrchestrationV2Subagent,
      input: {
        readonly reason?: string | undefined;
        readonly clientRequestId?: string | undefined;
      },
    ) => Effect.Effect<OrchestratorMcpTaskCancelResult, OrchestratorMcpFailure>;
    /**
     * The status of the task's run there, or null when it cannot be read: an
     * unreachable machine reads as no news rather than failing the read here.
     */
    readonly runStatus: (
      scope: ThreadScope,
      task: OrchestrationV2Subagent,
    ) => Effect.Effect<OrchestratorMcpThreadRun["status"] | null>;
    /**
     * Follows every open remote task until it ends, including after a
     * restart, and a finished one again when a Stop here owes it a stop there.
     * While its node is away the task says so (`delegated_task.remote.reachability`),
     * and the parent is told after 5 minutes.
     */
    readonly start: () => Effect.Effect<void, never, Scope.Scope>;
  }
>()("rs3/peer/RemoteDelegation") {}

const notYet = Effect.fail(
  new OrchestratorMcpFailure({
    code: "orchestration_error",
    message: "Tasks on other nodes are not available yet. Omit target.environmentId.",
  }),
);

export const layer = Layer.succeed(
  RemoteDelegation,
  RemoteDelegation.of({
    delegate: constant(notYet),
    followUp: Effect.fn("RemoteDelegation.followUp")((_scope, _environmentId, _request, sent) =>
      Effect.succeed(sent),
    ),
    cancel: constant(notYet),
    runStatus: constant(Effect.succeed(null)),
    start: constant(Effect.void),
  }),
);
