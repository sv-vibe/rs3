import {
  canonicalJsonDigest,
  CommandId,
  type EnvironmentId,
  GitRefName,
  MessageId,
  NodeId,
  RuntimeRequestId,
  type OrchestratorMcpDelegateTaskInput,
  OrchestratorMcpFailure,
  type OrchestratorMcpTaskCancelResult,
  type OrchestratorMcpThreadRun,
  type OrchestratorMcpThreadSendInput,
  type OrchestratorMcpThreadSendResult,
  type OrchestratorMcpThreadTimelineItem,
  type OrchestrationV2AppThread,
  type OrchestrationV2RemoteTaskChild,
  type OrchestrationV2Subagent,
  type OrchestrationV2ThreadLaunchWorkspaceStrategy,
  PeerLinkError,
  type ProjectId,
  type ProviderInstanceId,
  ProviderDriverKind,
  type RunId,
  type ThreadId,
} from "@rs3/contracts";
import * as Cause from "effect/Cause";
import * as Context from "effect/Context";
import * as SecureRandom from "effect/crypto/SecureRandom";
import * as DateTime from "effect/DateTime";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Schedule from "effect/Schedule";
import * as Scope from "effect/Scope";
import * as Stream from "effect/Stream";
import { withExecutedModelNote } from "@rs3/provider-core/server/subagentProjection";
import * as KeyedLock from "@rs3/shared/KeyedLock";

import type * as McpInvocationContext from "../mcp/McpInvocationContext.ts";
import { ProjectToolkit } from "../mcp/toolkits/project/tools.ts";
import {
  providerOptionDescriptors,
  resolveInteractionMode,
  resolveRuntimeMode,
  taskPrompt,
  withoutAgentModePicks,
} from "../mcp/delegatedTaskModes.ts";
import { followUpOwnerRun } from "../orchestration-v2/CommandPolicy.ts";
import * as ProjectionStore from "../orchestration-v2/ProjectionStore.ts";
import * as ThreadManagement from "../orchestration-v2/ThreadManagementService.ts";
import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
import * as ProjectService from "../project/ProjectService.ts";
import * as ProviderRegistry from "../provider/ProviderRegistry.ts";
import { forkParked } from "../serverActivation.ts";
import * as GitVcsDriver from "../vcs/GitVcsDriver.ts";
import * as NodeGroup from "./NodeGroup.ts";
import * as PeerForwarding from "./PeerForwarding.ts";
import * as PeerLinks from "./PeerLinks.ts";
import {
  REMOTE_QUESTION_MESSAGE_PREFIX,
  remoteQuestionNotice,
  remoteQuestionPrefix,
} from "./remoteQuestion.ts";
import * as SharedProjects from "./SharedProjects.ts";

/**
 * How long one follow of a remote task waits on its thread there before asking again, and how much
 * longer the answer may take. Together they are how soon a frozen node is noticed.
 */
const FOLLOW_WAIT = Duration.seconds(10);
const ANSWER_GRACE = Duration.seconds(8);
/** After this the parent hears that the node of its task does not answer. */
const TELL_PARENT_AFTER = Duration.minutes(5);
/** What `task_status` and `task_cancel` spend on a node before they answer without it. */
const CALLER_PATIENCE = Duration.seconds(8);
const LAUNCH_PATIENCE = Duration.seconds(20);
/** NFS can hide a commit made a moment ago, for as long as it caches a folder's old contents. */
const COMMIT_VISIBLE_WITHIN = Duration.seconds(35);
/** While a node is away its link fails from memory, so asking often costs nothing. */
const FOLLOW_MAX_BACKOFF = Duration.seconds(15);
/** A follower that hits this many defects in a row fails its task instead of retrying. */
const FOLLOW_MAX_DEFECTS = 3;
/** How a follower retries; tests step it by hand. */
export const FollowRetrySchedule = Context.Reference<Schedule.Schedule<unknown>>(
  "rs3/peer/RemoteDelegation/FollowRetrySchedule",
  {
    defaultValue: () =>
      Schedule.exponential(Duration.seconds(1)).pipe(
        Schedule.modifyDelay(({ duration }) =>
          Effect.succeed(Duration.min(duration, FOLLOW_MAX_BACKOFF)),
        ),
      ),
  },
);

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

/** The other side refused because the thread there runs above this caller's modes. */
const isModeRefusal = (error: OrchestratorMcpFailure) =>
  error.code === "runtime_mode_escalation_denied" ||
  error.code === "interaction_mode_escalation_denied";

/**
 * Refusals that following again cannot change: the thread or run there is gone. Anything else (the
 * node asleep, a dropped route, another version during an update) is worth retrying for as long as
 * the node is in the group.
 */
const isFinal = (error: OrchestratorMcpFailure) =>
  error.code === "thread_not_found" || error.code === "run_not_found";

/** A failure of the way there, not an answer of the thread. */
const isAway = (error: OrchestratorMcpFailure) =>
  error.code === "orchestration_error" || error.code === "capability_denied";

const WORKTREE_INSTEAD =
  'Pass isolation "worktree" for a checkout there from this thread\'s last commit. Uncommitted changes stay here, so commit what the task needs.';

/** What a follower knows of the requests that block its task there. */
interface KnownRequests {
  /** Told to the parent. Also holds the notice that the node is away. */
  readonly questions: Set<RuntimeRequestId>;
  approvals: ReadonlyArray<RuntimeRequestId>;
}

/** Stands among a task's questions, so an answer of the node withdraws the notice like a question. */
const AWAY_NOTICE_PREFIX = "node-away:";

const make = Effect.gen(function* () {
  const followRetry = yield* FollowRetrySchedule;
  const forwarding = yield* PeerForwarding.PeerForwarding;
  const links = yield* PeerLinks.PeerLinks;
  const group = yield* NodeGroup.NodeGroup;
  const sharedProjects = yield* SharedProjects.SharedProjects;
  const git = yield* GitVcsDriver.GitVcsDriver;
  const providerRegistry = yield* ProviderRegistry.ProviderRegistry;
  const threads = yield* ThreadManagement.ThreadManagementService;
  const projections = yield* ProjectionStore.ProjectionStoreV2;
  const projects = yield* ProjectService.ProjectService;
  const random = yield* SecureRandom.SecureRandom;
  const hereId = yield* ServerEnvironment.ServerEnvironment.pipe(
    Effect.flatMap((environment) => environment.getEnvironmentId),
  );
  // Followers live as long as this service, so shutting down stops them.
  const followers = yield* Scope.Scope;
  const resultLocks = yield* KeyedLock.make<string>();

  // One follower runs per open task and holds what it read across a wait of
  // up to FOLLOW_WAIT, so it reads its own task, never the parent's whole
  // task list: a parent with thousands of tasks made every restart decode
  // that list once per open task at the same time and ran out of heap.
  const readTask = (parentThreadId: ThreadId, taskId: NodeId) =>
    threads
      .getThreadRecords(parentThreadId, ["subagents"], { subagentIds: [taskId] })
      .pipe(Effect.map(({ thread, subagents }) => ({ thread, task: subagents[0] })));

  const peerNamed = (environmentId: EnvironmentId) =>
    Effect.map(group.peers, (peers) => peers.find((peer) => peer.environmentId === environmentId));

  /** `effect`, or a failure once the node took longer than `patience` to answer. */
  const answered = <A>(
    environmentId: EnvironmentId,
    patience: Duration.Duration,
    effect: Effect.Effect<A, OrchestratorMcpFailure>,
  ) =>
    effect.pipe(
      Effect.timeoutOrElse({
        duration: patience,
        orElse: () =>
          links
            .recordOutcome(environmentId, {
              error: new PeerLinkError({
                reason: "unreachable",
                message: "The node does not answer.",
              }),
            })
            .pipe(
              Effect.andThen(
                Effect.fail(
                  new OrchestratorMcpFailure({
                    code: "orchestration_error",
                    message: "The node does not answer.",
                  }),
                ),
              ),
            ),
      }),
    );

  /**
   * Where the task works on the peer: the caller's own folder, found there by a file it can see, or
   * a new worktree there from the caller's commit, which the shared repository already has.
   */
  const resolveWorkspace = Effect.fn("RemoteDelegation.resolveWorkspace")(function* (
    thread: Pick<OrchestrationV2AppThread, "projectId" | "worktreePath" | "branch">,
    peer: { readonly environmentId: EnvironmentId; readonly label: string },
    isolation: OrchestratorMcpDelegateTaskInput["isolation"],
  ): Effect.fn.Return<
    {
      readonly projectId: ProjectId;
      readonly workspaceStrategy: OrchestrationV2ThreadLaunchWorkspaceStrategy;
    },
    OrchestratorMcpFailure
  > {
    const { environmentId, label } = peer;
    const refused = (message: string) =>
      new OrchestratorMcpFailure({ code: "invalid_request", message });
    const lookedUp = <A>(
      effect: Effect.Effect<A, { readonly _tag: string; readonly message: string }>,
    ) =>
      effect.pipe(
        Effect.mapError(
          (error) =>
            new OrchestratorMcpFailure({
              code: error._tag === "LinkRefusedError" ? "invalid_request" : "orchestration_error",
              message: `The thread's folder could not be looked up on ${label}: ${error.message}`,
            }),
        ),
      );
    const project = yield* projects.getById(thread.projectId).pipe(
      Effect.map(Option.getOrUndefined),
      Effect.orElseSucceed(() => undefined),
    );
    const projectId = Option.getOrUndefined(
      yield* lookedUp(sharedProjects.projectOnPeer(environmentId, thread.projectId)),
    );
    if (project === undefined || projectId === undefined) {
      return yield* refused(
        `This thread's project is not on ${label}: that node does not see its folder, or the project was removed there. Run the task here, or ask the user to add the project on ${label}.`,
      );
    }
    const { worktreePath, branch } = thread;
    if (isolation === "worktree") {
      const { commitSha } = yield* git
        .resolveCommit({ cwd: worktreePath ?? project.workspaceRoot, revision: "HEAD" })
        .pipe(
          Effect.mapError(() =>
            refused(
              'Isolation "worktree" starts from this thread\'s commit, and its folder has none. Omit isolation to work in the folder itself.',
            ),
          ),
        );
      return {
        projectId,
        workspaceStrategy: {
          type: "worktree",
          baseRef: GitRefName.make(commitSha),
          startFromOrigin: false,
        },
      };
    }
    if (worktreePath === null) return { projectId, workspaceStrategy: { type: "root" } };
    const found = yield* lookedUp(sharedProjects.findOnPeer(environmentId, worktreePath));
    if (Option.isNone(found)) {
      return yield* refused(
        `${label} does not see this thread's worktree ${worktreePath}. ${WORKTREE_INSTEAD}`,
      );
    }
    return {
      projectId,
      workspaceStrategy: {
        type: "existing_worktree",
        worktreePath: found.value.path,
        ...(branch === null ? {} : { branch: GitRefName.make(branch) }),
      },
    };
  });

  const delegate: RemoteDelegation["Service"]["delegate"] = Effect.fn("RemoteDelegation.delegate")(
    function* (scope, input) {
      const parent = yield* threads
        .getThreadRecords(scope.thread.threadId, ["runs"], {
          runStatuses: ThreadManagement.ACTIVE_RUN_STATUSES,
        })
        .pipe(
          Effect.mapError(
            () =>
              // oxlint-disable-next-line rs3/require-error-cause -- MCP wire failure with no cause field; any failed read is reported as thread not found
              new OrchestratorMcpFailure({
                code: "thread_not_found",
                message: "The calling thread was not found.",
              }),
          ),
        );
      const parentRun = ThreadManagement.latestActiveRun(parent);
      if (
        parentRun === undefined ||
        parentRun.rootNodeId === null ||
        parentRun.providerInstanceId !== scope.thread.providerInstanceId
      ) {
        return yield* new OrchestratorMcpFailure({
          code: "parent_not_active",
          message: "Delegated tasks require an active run owned by this MCP provider session.",
        });
      }
      const parentNodeId = parentRun.rootNodeId;
      const { target } = input;
      const { environmentId } = target;
      const peer = yield* peerNamed(environmentId);
      if (peer === undefined) {
        return yield* new OrchestratorMcpFailure({
          code: "invalid_request",
          message: `${environmentId} is no node of this one's group. rs3_environment_links lists them.`,
        });
      }
      if (target.projectId !== undefined && target.projectId !== parent.thread.projectId) {
        return yield* new OrchestratorMcpFailure({
          code: "invalid_request",
          message: "A task runs in this thread's project. Omit target.projectId.",
        });
      }
      // The provider and model inherit as they do for a task here. The launch there refuses a model
      // that node does not have, and names some it has.
      const inherited = parent.thread.modelSelection;
      const instanceId = target.providerInstanceId ?? inherited.instanceId;
      const provider = (yield* providerRegistry.getProviders).find(
        (candidate) => candidate.instanceId === instanceId,
      );
      if (target.driverKind !== undefined && provider?.driver !== target.driverKind) {
        return yield* new OrchestratorMcpFailure({
          code: "invalid_request",
          message: "Omit target.driverKind; pick a provider with target.providerInstanceId.",
        });
      }
      const model =
        target.model ?? (instanceId === inherited.instanceId ? inherited.model : undefined);
      if (model === undefined) {
        return yield* new OrchestratorMcpFailure({
          code: "target_required",
          message: "Pass target.model for another provider instance.",
        });
      }
      const inheritedOptions =
        instanceId === inherited.instanceId && model === inherited.model
          ? inherited.options
          : undefined;
      // Only full access may pick an agent's own mode there, and the other side cannot see
      // that this thread already runs in one. Below that the task starts in the agent's default.
      const options =
        target.options ??
        (inheritedOptions === undefined || parent.thread.runtimeMode === "full-access"
          ? inheritedOptions
          : withoutAgentModePicks(inheritedOptions, providerOptionDescriptors(provider)));
      // Modes asked for are checked against this thread. Omitted ones are left
      // to the other side, which inherits this thread's modes, or the broadest its
      // managed policy allows.
      const runtimeMode =
        input.runtimeMode === undefined || input.runtimeMode === "inherit"
          ? undefined
          : yield* resolveRuntimeMode(parent.thread.runtimeMode, input.runtimeMode);
      const interactionMode =
        input.interactionMode === undefined || input.interactionMode === "inherit"
          ? undefined
          : yield* resolveInteractionMode(parent.thread.interactionMode, input.interactionMode);
      const workspace = yield* resolveWorkspace(parent.thread, peer, input.isolation);
      // One key for the launch there and the record here, so a retry finds both.
      // Both are scoped to the provider session, as every key a caller passes is:
      // the forwarder scopes the launch's, and the record's names it.
      const key = input.clientRequestId ?? (yield* random.uuidV4());
      const task = taskPrompt(input);
      const title = input.title ?? parent.thread.title;
      // In a fiber of its own: a Stop of the caller in between must not leave a thread there that
      // nobody follows. The record then fails, which stops that thread.
      const started = yield* Effect.gen(function* () {
        const launched = yield* forwarding
          .call(scope, ProjectToolkit.tools.rs3_thread_launch, environmentId, {
            ...workspace,
            title,
            modelSelection: { instanceId, model, ...(options === undefined ? {} : { options }) },
            ...(runtimeMode === undefined ? {} : { runtimeMode }),
            ...(interactionMode === undefined ? {} : { interactionMode }),
            message: task,
            clientRequestId: `delegate:${scope.thread.threadId}:${key}`,
          })
          .pipe(
            (launch) => answered(environmentId, LAUNCH_PATIENCE, launch),
            // The launch happens there once however often it is asked for, so a lost answer is
            // asked for again.
            Effect.retry({
              times: 2,
              schedule: Schedule.spaced("1 second"),
              while: (error) => error.code === "orchestration_error",
            }),
            Effect.retry({
              schedule: Schedule.spaced("5 seconds").pipe(
                Schedule.while(({ elapsed }) => elapsed < Duration.toMillis(COMMIT_VISIBLE_WITHIN)),
              ),
              while: (error) =>
                workspace.workspaceStrategy.type === "worktree" &&
                error.code === "invalid_request" &&
                error.message.includes(workspace.workspaceStrategy.baseRef),
            }),
            Effect.mapError((error) =>
              workspace.workspaceStrategy.type === "existing_worktree" &&
              error.code === "invalid_request" &&
              error.message.includes("worktreePath")
                ? new OrchestratorMcpFailure({
                    code: "invalid_request",
                    message: `Git on ${peer.label} cannot use this thread's worktree. ${WORKTREE_INSTEAD}`,
                  })
                : error,
            ),
          );
        const commandId = CommandId.make(
          `command:mcp:${encodeURIComponent(scope.requestNamespace)}:remote-delegate:${encodeURIComponent(key)}`,
        );
        const remoteChild: OrchestrationV2RemoteTaskChild = {
          environmentId,
          threadId: launched.threadId,
          label: peer.label,
          title,
          ...(launched.runId === null ? {} : { runId: launched.runId }),
        };
        const recorded = yield* threads
          .dispatch({
            type: "delegated_task.remote.request",
            commandId,
            parentThreadId: scope.thread.threadId,
            parentRunId: parentRun.id,
            parentNodeId,
            task,
            ...(input.title === undefined ? {} : { title: input.title }),
            // The driver runs there; this side only labels the task with it.
            driver: ProviderDriverKind.make("remote"),
            modelSelection: launched.modelSelection,
            remoteChild,
            completionWake: input.mode === "wait" ? "settled_only" : "always",
          })
          .pipe(
            // The cause goes to the log; the caller learns only that recording failed.
            Effect.tapError((cause) =>
              Effect.logWarning("remote-delegation.record-failed", {
                parentThreadId: scope.thread.threadId,
                cause,
              }),
            ),
            Effect.mapError(
              () =>
                new OrchestratorMcpFailure({
                  code: "orchestration_error",
                  message: "Unable to record the delegated task.",
                }),
            ),
            // Nothing here follows a thread the task was never recorded for, so stop it there.
            // A crash between the launch and this record still leaves it running there
            // until a retry with the same clientRequestId records it.
            Effect.tapError(() =>
              stopThere(followScope(scope.thread, remoteChild), remoteChild, "stop").pipe(
                Effect.ignoreCause({ log: true }),
              ),
            ),
          );
        const taskEvent = recorded.storedEvents.find(
          (stored) => stored.event.type === "subagent.updated",
        );
        const taskId =
          taskEvent?.event.type === "subagent.updated"
            ? taskEvent.event.payload.id
            : // A replayed request recorded the task the first time.
              yield* threads.getThreadRecords(scope.thread.threadId, ["subagents"]).pipe(
                Effect.map(
                  ({ subagents }) =>
                    subagents.find((task) => task.remoteChild?.threadId === launched.threadId)?.id,
                ),
                Effect.orElseSucceed(() => undefined),
              );
        if (taskId === undefined) {
          return yield* new OrchestratorMcpFailure({
            code: "orchestration_error",
            message: "The delegated task was not recorded.",
          });
        }
        yield* followOne(scope.thread.threadId, taskId).pipe(Effect.forkIn(followers));
        return { taskId };
      }).pipe(Effect.forkIn(followers));
      return yield* Fiber.join(started);
    },
  );

  const followUp: RemoteDelegation["Service"]["followUp"] = Effect.fn("RemoteDelegation.followUp")(
    function* (scope, environmentId, request, sent) {
      // A steer joins a run that is already some task's, or no one's.
      if (scope.thread === undefined || (sent.delivery !== "started" && sent.delivery !== "queued"))
        return sent;
      const parentThreadId = scope.thread.threadId;
      const parent = yield* threads
        .getThreadRecords(parentThreadId, ["runs", "subagents"], {
          runStatuses: ThreadManagement.ACTIVE_RUN_STATUSES,
          includeLatestExecutedRun: true,
        })
        .pipe(Effect.orElseSucceed(() => undefined));
      const isThere = (task: OrchestrationV2Subagent) =>
        task.remoteChild?.environmentId === environmentId &&
        task.remoteChild.threadId === sent.threadId;
      const finished = parent?.subagents.find((task) => isThere(task) && task.result !== null);
      // Bound as a follow-up here is: a background caller's foreground run may have ended.
      const parentRun = parent === undefined ? null : followUpOwnerRun(parent.runs);
      if (
        finished?.remoteChild === undefined ||
        finished.model === null ||
        parentRun === null ||
        parentRun.rootNodeId === null
      )
        return sent;
      // The message id there is the send's, so a retry that reached the same send records once.
      const commandId = CommandId.make(
        `command:remote-followup:${encodeURIComponent(parentThreadId)}:${encodeURIComponent(environmentId)}:${encodeURIComponent(sent.messageId)}`,
      );
      const recorded = yield* threads
        .dispatch({
          type: "delegated_task.remote.request",
          commandId,
          parentThreadId,
          parentRunId: parentRun.id,
          parentNodeId: parentRun.rootNodeId,
          task: request.message,
          ...(finished.title === null ? {} : { title: finished.title }),
          driver: finished.driver,
          modelSelection: { instanceId: finished.providerInstanceId, model: finished.model },
          remoteChild: {
            environmentId,
            threadId: sent.threadId,
            label: finished.remoteChild.label,
            ...(finished.remoteChild.title === undefined
              ? {}
              : { title: finished.remoteChild.title }),
            runId: sent.runId,
          },
          completionWake: "always",
          ...(sent.delivery === "queued" ? { queued: true } : {}),
        })
        .pipe(
          Effect.tapError((cause) =>
            Effect.logWarning("remote-delegation.followup-record-failed", {
              parentThreadId,
              cause,
            }),
          ),
          Effect.mapError(
            () =>
              new OrchestratorMcpFailure({
                code: "orchestration_error",
                message:
                  request.clientRequestId === undefined
                    ? "The message was sent, but its task was not recorded; read the thread for its answer instead of sending it again."
                    : "The message was sent, but its task was not recorded; send it again with the same clientRequestId to record it.",
              }),
          ),
        );
      const taskEvent = recorded.storedEvents.find(
        (stored) => stored.event.type === "subagent.updated",
      );
      const taskId =
        taskEvent?.event.type === "subagent.updated"
          ? taskEvent.event.payload.id
          : // A replayed request recorded the task the first time.
            yield* threads.getThreadRecords(parentThreadId, ["subagents"]).pipe(
              Effect.map(
                ({ subagents }) =>
                  subagents.find((task) => isThere(task) && task.remoteChild?.runId === sent.runId)
                    ?.id,
              ),
              Effect.orElseSucceed(() => undefined),
            );
      if (taskId === undefined) return sent;
      yield* followOne(parentThreadId, taskId).pipe(Effect.forkIn(followers));
      return { ...sent, taskId };
    },
  );

  /**
   * Completes `task` here with its thread there's final state. Each attempt is its own
   * command, so a failed one never blocks the next; a report refused because the task already
   * has its result (a cancel, a Stop or an earlier report) is done. `stoppedThere` records that
   * nothing is left to stop there, even on a task that already has its result.
   */
  const complete = Effect.fn("RemoteDelegation.complete")(function* (
    parentThreadId: ThreadId,
    taskId: NodeId,
    status: "completed" | "failed" | "cancelled" | "interrupted",
    result: string,
    stoppedThere: "ran-out" | "stopped" | undefined,
    stopCount?: number,
    answer?: {
      readonly runId: RunId;
      readonly executedModel: string | undefined;
    },
  ) {
    const attempt = yield* random.uuidV4();
    yield* threads
      .dispatch({
        type: "delegated_task.remote.complete",
        commandId: CommandId.make(`command:remote-task-complete:${taskId}:${attempt}`),
        parentThreadId,
        taskId,
        status,
        result,
        ...(stoppedThere === undefined ? {} : { stoppedThere }),
        ...(stopCount === undefined ? {} : { stopCount }),
        ...(answer === undefined ? {} : { remoteResultRunId: answer.runId }),
        ...(answer?.executedModel === undefined ? {} : { executedModel: answer.executedModel }),
      })
      .pipe(
        Effect.catch((error) =>
          readTask(parentThreadId, taskId).pipe(
            Effect.flatMap(({ task }) => (task?.result != null ? Effect.void : Effect.fail(error))),
          ),
        ),
      );
  });

  /**
   * How this environment reaches a task's thread there: as the parent
   * thread, under one namespace per parent, so a stop sent again after a
   * restart or a dropped route is recorded there once.
   */
  const followScope = (
    parent: { readonly threadId: ThreadId; readonly providerInstanceId: ProviderInstanceId },
    remote: OrchestrationV2RemoteTaskChild,
  ): ThreadScope => ({
    environmentId: hereId,
    requestNamespace: `remote-task:${parent.threadId}`,
    thread: {
      threadId: parent.threadId,
      providerSessionId: `remote-task:${remote.threadId}`,
      providerInstanceId: parent.providerInstanceId,
    },
    client: undefined,
    capabilities: new Set(["orchestration"]),
    issuedAt: 0,
  });

  /**
   * Stops the task's own thread there as its Stop button does: its running turn, queued
   * messages, pull request watches and delegated tasks. `key` names the stop (the follower
   * sends one, each cancel its own), and each is recorded there once however often it is sent.
   */
  const stopThere = (
    scope: ThreadScope,
    remote: OrchestrationV2RemoteTaskChild,
    key: string,
    reason?: string,
  ) =>
    forwarding
      .interruptThread(scope, remote.environmentId, {
        threadId: remote.threadId,
        stop: true,
        ...(reason === undefined ? {} : { reason }),
        clientRequestId: `${key}:${remote.threadId}`,
      })
      .pipe(Effect.asVoid);

  /**
   * Stops the task there. A follow-up whose run there is still queued shares the thread with
   * other runs, so only that run is cancelled, as is one too old to be listed that is not the
   * thread's active run; anything else is stopped as `stopThere` does.
   * A run whose status cannot be read fails the stop rather than stopping the whole thread.
   */
  const stopTaskThere = (
    scope: ThreadScope,
    remote: OrchestrationV2RemoteTaskChild,
    key: string,
    reason?: string,
  ) => {
    const runId = remote.runId;
    if (runId === undefined) return stopThere(scope, remote, key, reason);
    return forwarding
      .readThread(scope, remote.environmentId, {
        threadId: remote.threadId,
        limit: 1,
        runLimit: 50,
      })
      .pipe(
        Effect.map(
          (read) =>
            read.recentRuns.find((run) => run.runId === runId)?.status === "queued" ||
            (read.thread.activeRunId !== runId &&
              !read.recentRuns.some((run) => run.runId === runId)),
        ),
        Effect.flatMap((runScoped) =>
          runScoped
            ? forwarding
                .interruptThread(scope, remote.environmentId, {
                  threadId: remote.threadId,
                  runId,
                  ...(reason === undefined ? {} : { reason }),
                  clientRequestId: `${key}:${remote.threadId}`,
                })
                .pipe(Effect.asVoid)
            : stopThere(scope, remote, key, reason),
        ),
      );
  };

  /**
   * The last reply `runId` gave on the task's thread there, which is its
   * result, read whole however long it is. A failed run prefers its error
   * from the activity view over an earlier reply, without taking another run's.
   * Led by a note when its provider reported running another model than it asked for.
   */
  const lastReply = Effect.fn("RemoteDelegation.lastReply")(function* (
    scope: ThreadScope,
    remote: OrchestrationV2RemoteTaskChild,
    runId: RunId | null,
    failed = false,
    probeSuccess = true,
  ) {
    let reply: OrchestratorMcpThreadTimelineItem | undefined;
    let error: OrchestratorMcpThreadTimelineItem | undefined;
    // Linked peers read newest first without a cursor, so this scan runs forward. It starts
    // after position 0, the message that started the thread, which no run's reply can precede;
    // older peers refuse -1.
    let afterPosition = 0;
    let run: OrchestratorMcpThreadRun | undefined;
    let remainingItems = 0;
    let tailProbed = false;
    while (true) {
      const read = yield* forwarding.readThread(scope, remote.environmentId, {
        threadId: remote.threadId,
        view: failed ? "activity" : "messages",
        limit: 100,
        runLimit: 50,
        // Keep the first and expected final activity pages whole. A result on a
        // middle page then needs an extra text read after the scan.
        maxCharsPerItem: failed && remainingItems > 100 ? 1 : 20_000,
        afterPosition,
      });
      run ??= read.recentRuns.find((candidate) => candidate.runId === runId);
      reply =
        read.items.findLast(
          (item) => item.type === "assistant_message" && (runId === null || item.runId === runId),
        ) ?? reply;
      if (failed) {
        error =
          read.items.findLast(
            (item) => item.type === "error" && (runId === null || item.runId === runId),
          ) ?? error;
      }
      if (!read.hasMore || read.nextPosition === null) break;
      if (!failed && probeSuccess && !tailProbed) {
        tailProbed = true;
        const tailPosition = Math.floor((read.thread.itemCount - 1) / 100) * 100 - 1;
        if (tailPosition > read.nextPosition) {
          const tail = yield* forwarding.readThread(scope, remote.environmentId, {
            threadId: remote.threadId,
            view: "messages",
            limit: 100,
            maxCharsPerItem: 20_000,
            afterPosition: tailPosition,
          });
          const tailReply = tail.items.findLast(
            (item) => item.type === "assistant_message" && (runId === null || item.runId === runId),
          );
          if (!tail.hasMore && tailReply !== undefined) {
            reply = tailReply;
            break;
          }
        }
      }
      afterPosition = read.nextPosition;
      remainingItems = read.thread.itemCount - afterPosition - 1;
    }
    reply = error ?? reply;
    const executedModel = run?.executedModel ?? undefined;
    if (reply === undefined) return { text: undefined, executedModel };
    let text = reply.text ?? "";
    let textOffset = reply.textTruncated ? (reply.nextTextOffset ?? null) : null;
    while (textOffset !== null) {
      const rest = yield* forwarding.readThread(scope, remote.environmentId, {
        threadId: remote.threadId,
        itemId: reply.itemId,
        textOffset,
        maxCharsPerItem: 20_000,
        runLimit: 1,
      });
      const part = rest.items[0];
      if (part === undefined) break;
      text += part.text ?? "";
      textOffset = part.textTruncated ? (part.nextTextOffset ?? null) : null;
    }
    return {
      text: run === undefined ? text : withExecutedModelNote(text, run.model, run.executedModel),
      executedModel,
    };
  });

  const isMember = (environmentId: EnvironmentId) =>
    Effect.map(peerNamed(environmentId), (peer) => peer !== undefined);

  /**
   * Records how an open task stands there. A task that ended meanwhile keeps nothing of it, so what
   * the dispatcher refuses then is not news.
   */
  const note = Effect.fn("RemoteDelegation.note")(function* (
    parentThreadId: ThreadId,
    taskId: NodeId,
    standing: { readonly unreachableSince?: string | null; readonly awaitingApproval?: boolean },
  ) {
    const attempt = yield* random.uuidV4();
    yield* threads
      .dispatch({
        type: "delegated_task.remote.update",
        commandId: CommandId.make(`command:remote-task-update:${taskId}:${attempt}`),
        parentThreadId,
        taskId,
        ...standing,
      })
      .pipe(Effect.ignoreCause({ log: "Debug" }));
  });

  /**
   * The task's node did not answer: its row says so at once, and the parent hears of it after a
   * while, once. The task goes on there if it can, so nothing is started again.
   */
  const noteAway = Effect.fn("RemoteDelegation.noteAway")(function* (
    parentThreadId: ThreadId,
    taskId: NodeId,
    notices: Set<RuntimeRequestId>,
  ) {
    const { thread, task } = yield* readTask(parentThreadId, taskId);
    const remote = task?.remoteChild;
    if (remote === undefined || task?.result !== null) return;
    const now = yield* DateTime.now;
    const since = remote.unreachableSince;
    if (since === undefined) {
      yield* note(parentThreadId, taskId, { unreachableSince: DateTime.formatIso(now) });
      return;
    }
    const notice = RuntimeRequestId.make(`${AWAY_NOTICE_PREFIX}${since}`);
    if (
      notices.has(notice) ||
      thread.archivedAt !== null ||
      thread.deletedAt !== null ||
      Duration.isLessThan(DateTime.distance(DateTime.makeUnsafe(since), now), TELL_PARENT_AFTER)
    )
      return;
    yield* tellParent(parentThreadId, task, remote, notice, {
      text: `${remote.label} has not answered since ${since}, so delegated task ${taskId} cannot be followed. It may still run there. Its result arrives by itself once ${remote.label} answers again. Do not start it again elsewhere unless the user asks for that; task_cancel gives it up.`,
      summary: `${remote.label} does not answer`,
    });
    notices.add(notice);
  });

  /** A task's thread there that ended without a reply. */
  const noReply = "(The thread on the other node ended without a reply.)";

  /** Ends a task whose node is not in this one's group (any more), so nothing can come of it. */
  const close = (
    parentThreadId: ThreadId,
    task: OrchestrationV2Subagent,
    remote: OrchestrationV2RemoteTaskChild,
    status: "failed" | "interrupted",
  ) =>
    complete(
      parentThreadId,
      task.id,
      task.result === null ? status : terminalStatus(task.status),
      task.result ??
        `${remote.label} is not in this node's group, so the task's result cannot arrive. Its thread may still run there.`,
      "stopped",
      remote.stopCount,
    );

  /** A message about an open task that waits for the parent's turn. One per task and `id`. */
  const tellParent = (
    parentThreadId: ThreadId,
    task: OrchestrationV2Subagent,
    remote: OrchestrationV2RemoteTaskChild,
    id: RuntimeRequestId,
    { text, summary }: { readonly text: string; readonly summary: string },
  ) => {
    const prefix = remoteQuestionPrefix(task.id);
    return threads.dispatch({
      type: "message.dispatch",
      commandId: CommandId.make(`server:${prefix}${id}`),
      threadId: parentThreadId,
      messageId: MessageId.make(`message:${prefix}${id}`),
      text,
      notification: {
        source: { kind: "delegated_task", taskIds: [task.id] },
        ...(task.runId === null ? {} : { sourceRunId: task.runId }),
        outcome: "updated",
        summary,
        threads: [
          {
            environmentId: remote.environmentId,
            threadId: remote.threadId,
            ...(remote.title === undefined ? {} : { title: remote.title }),
          },
        ],
      },
      attachments: [],
      dispatchMode: { type: "queue_after_active" },
      createdBy: "agent",
      creationSource: "server",
    });
  };

  const syncQuestions = Effect.fn("RemoteDelegation.syncQuestions")(function* (
    parentThreadId: ThreadId,
    taskId: NodeId,
    known: Set<RuntimeRequestId>,
    pending: readonly RuntimeRequestId[],
  ) {
    const prefix = remoteQuestionPrefix(taskId);
    for (const id of known) {
      if (pending.includes(id)) continue;
      const messageId = MessageId.make(`message:${prefix}${id}`);
      const { runs } = yield* threads.getThreadRecords(parentThreadId, ["runs"], {
        runForMessageId: messageId,
      });
      const queued = runs.find((run) => run.status === "queued" && run.userMessageId === messageId);
      if (queued) {
        yield* threads.dispatch({
          type: "queued-run.cancel",
          commandId: CommandId.make(`cancel:${prefix}${id}`),
          threadId: parentThreadId,
          runId: queued.id,
        });
      }
      known.delete(id);
    }
    if (!pending.some((id) => !known.has(id))) return;
    const { thread, task } = yield* readTask(parentThreadId, taskId);
    const remote = task?.remoteChild;
    if (remote === undefined || task?.result !== null) return;
    for (const id of pending) {
      if (known.has(id)) continue;
      if (thread.archivedAt !== null || thread.deletedAt !== null) {
        known.add(id);
        continue;
      }
      yield* tellParent(parentThreadId, task, remote, id, {
        text: remoteQuestionNotice(taskId, remote.environmentId, remote.threadId, id),
        summary: "Delegated task has a question",
      });
      known.add(id);
    }
  });

  /**
   * Waits for the task's run there to end, completes the task here, and stops it there if it
   * ended here first. A thread or run gone there, or a node that left the group, fails the task
   * with nothing left to stop; repeated defects here fail it too. Anything else (the node asleep, a
   * dropped route) is retried with back-off, and so is completing.
   */
  const follow = (
    parentThreadId: ThreadId,
    taskId: NodeId,
    known: KnownRequests,
  ): Effect.Effect<void> =>
    Effect.suspend(() => {
      let defects = 0;
      const noDefect = Effect.sync(() => {
        defects = 0;
      });
      return followOnce(parentThreadId, taskId, known).pipe(
        Effect.tap(noDefect),
        // `false` means it is still running there: follow again straight away.
        Effect.repeat({ while: (done) => !done }),
        Effect.catchTags({
          OrchestratorMcpFailure: Effect.fn("RemoteDelegation.followFailed")(function* (error) {
            if (!isFinal(error)) {
              if (isAway(error)) {
                yield* noteAway(parentThreadId, taskId, known.questions).pipe(
                  Effect.ignoreCause({ log: true }),
                );
              }
              return yield* error;
            }
            // Gone there: nothing left to stop.
            const { task } = yield* readTask(parentThreadId, taskId);
            const stopCount = task?.remoteChild?.stopCount;
            yield* complete(parentThreadId, taskId, "failed", error.message, "stopped", stopCount);
          }),
        }),
        Effect.tapError(() => noDefect),
        Effect.tapDefect(() =>
          Effect.sync(() => {
            defects += 1;
          }),
        ),
        failOnDefect,
        Effect.retry({ schedule: followRetry, while: () => defects < FOLLOW_MAX_DEFECTS }),
        Effect.catch(
          Effect.fn("RemoteDelegation.followGaveUp")(
            function* () {
              const { task } = yield* readTask(parentThreadId, taskId);
              const remote = task?.remoteChild;
              // A task with its result keeps it; completing it again would owe another stop there.
              if (remote === undefined || task?.result !== null) return;
              const result = `Following the thread ${remote.threadId} in ${remote.label} failed repeatedly, so it may still run there (task_cancel stops it).`;
              yield* complete(parentThreadId, taskId, "failed", result, undefined);
            },
            failOnDefect,
            Effect.retry(followRetry),
          ),
        ),
        Effect.andThen(() =>
          syncQuestions(parentThreadId, taskId, known.questions, []).pipe(
            failOnDefect,
            Effect.retry(followRetry),
          ),
        ),
        Effect.ignoreCause({ log: true }),
      );
    });

  /**
   * One wait on the task's thread there; true once the task here is done.
   * A task completed here first (cancelled, or its parent stopped) is
   * stopped there, and done once that stop is recorded here.
   */
  const followOnce = Effect.fn("RemoteDelegation.followOnce")(function* (
    parentThreadId: ThreadId,
    taskId: NodeId,
    known: KnownRequests,
  ) {
    const sequence = yield* threads.getThreadEventSequence(parentThreadId);
    const { thread, task } = yield* readTask(parentThreadId, taskId);
    if (task?.remoteChild === undefined) return true;
    const remote = task.remoteChild;
    if (!(yield* isMember(remote.environmentId))) {
      yield* close(parentThreadId, task, remote, "failed");
      return true;
    }
    const scope = followScope(
      { threadId: parentThreadId, providerInstanceId: thread.providerInstanceId },
      remote,
    );
    // Ended here, maybe while this follower backed off from an unreachable
    // machine or before a restart: it still has to be stopped there. So
    // does one its parent here was stopped after, for what followed there.
    if (task.result !== null) {
      if (
        remote.stoppedThere === false ||
        ((task.status === "cancelled" || task.status === "interrupted") &&
          remote.stoppedThere !== true)
      ) {
        const count = remote.stopCount === undefined ? "stop" : `stop-${remote.stopCount}`;
        // Named for its run too: a follow-up task shares the thread there and counts its own stops.
        const key = remote.runId === undefined ? count : `${count}:${remote.runId}`;
        yield* stopTaskThere(scope, remote, key).pipe(
          // Its thread there now runs above what this side may touch, say
          // because the parent here was lowered since; no retry changes that.
          Effect.catchIf(isModeRefusal, (error) =>
            Effect.logWarning("A node refused to stop a delegated task", {
              taskId,
              reason: error.message,
            }),
          ),
        );
        yield* complete(
          parentThreadId,
          taskId,
          terminalStatus(task.status),
          task.result,
          "stopped",
          remote.stopCount,
        );
        return yield* settled(parentThreadId, taskId);
      }
      return true;
    }
    const endedHere = threads
      .streamStoredEventsFrom({
        threadId: parentThreadId,
        afterSequence: sequence,
        eventType: "subagent.updated",
      })
      .pipe(
        Stream.filter(
          (stored) =>
            stored.event.type === "subagent.updated" &&
            stored.event.payload.id === taskId &&
            stored.event.payload.result !== null,
        ),
        Stream.runHead,
        Effect.flatMap((ended) =>
          Option.isSome(ended) ? Effect.succeed({ endedHere: true } as const) : Effect.never,
        ),
      );
    const pending = task.status === "pending";
    // The first look after an outage only asks how the task is, so its row is right again at once.
    const patience = remote.unreachableSince === undefined ? FOLLOW_WAIT : Duration.millis(1);
    const waited = yield* answered(
      remote.environmentId,
      Duration.sum(patience, ANSWER_GRACE),
      forwarding.waitForThread(
        scope,
        remote.environmentId,
        {
          threadId: remote.threadId,
          ...(remote.runId === undefined ? {} : { runId: remote.runId }),
          timeoutMs: Duration.toMillis(patience),
          // A thread there whose run ended may still be waiting on its own
          // tasks to wake it for the answer, which a task here waits for too.
          untilDelegatedWorkSettled: true,
        },
        canonicalJsonDigest([...known.questions, ...known.approvals].toSorted()),
      ),
    ).pipe(Effect.raceFirst(endedHere));
    // The next look reads the result and stops it there.
    if ("endedHere" in waited) return false;
    known.approvals = waited.pendingApprovalRequestIds ?? known.approvals;
    const awaitingApproval = known.approvals.length > 0;
    if (
      remote.unreachableSince !== undefined ||
      (remote.awaitingApproval === true) !== awaitingApproval
    ) {
      yield* note(parentThreadId, taskId, { unreachableSince: null, awaitingApproval });
    }
    if (waited.pendingQuestionRequestIds !== undefined) {
      yield* syncQuestions(
        parentThreadId,
        taskId,
        known.questions,
        waited.pendingQuestionRequestIds,
      );
    }
    if (waited.timedOut || waited.pendingQuestionRequestIds !== undefined) {
      if (pending && waited.status !== "queued") {
        yield* threads
          .dispatch({
            type: "delegated_task.remote.start",
            commandId: CommandId.make(`command:remote-task-start:${taskId}`),
            parentThreadId,
            taskId,
          })
          .pipe(
            // A result or a cancel recorded meanwhile ended it here first.
            Effect.catch((error) =>
              readTask(parentThreadId, taskId).pipe(
                Effect.flatMap(({ task }) =>
                  task?.status !== "pending" ? Effect.void : Effect.fail(error),
                ),
              ),
            ),
          );
      }
      return false;
    }
    // A task recorded without its run waits on the thread's latest; a
    // thread there with none has nothing left to wait for.
    if (waited.runId === null) {
      const reply = yield* lastReply(scope, remote, null);
      yield* complete(
        parentThreadId,
        taskId,
        reply.text === undefined ? "failed" : "completed",
        reply.text ?? "The thread on the other node has no run to follow.",
        "ran-out",
      );
      return yield* settled(parentThreadId, taskId);
    }
    if (!isTerminal(waited.status)) return false;
    const resultRun = waited.resultRun ?? { runId: waited.runId, status: waited.status };
    // Promoting queued sends can give several tasks one answer. Serialize only that answer
    // through the first commit so late followers (including after restart) can reuse it.
    const { environmentId, threadId } = remote;
    const { runId, status } = resultRun;
    yield* resultLocks.withLock(
      canonicalJsonDigest([parentThreadId, environmentId, threadId, runId]),
      Effect.gen(function* () {
        const {
          subagents: [owner],
        } = yield* projections.getThreadRecords(parentThreadId, ["subagents"], {
          subagentRemoteResult: { environmentId, threadId, runId },
        });
        const reply =
          owner?.result == null
            ? yield* lastReply(scope, remote, runId, status === "failed", status === "completed")
            : { text: owner.result, executedModel: owner.executedModel };
        yield* complete(
          parentThreadId,
          taskId,
          terminalStatus(status),
          reply.text ?? noReply,
          "ran-out",
          undefined,
          { runId, executedModel: reply.executedModel },
        );
      }),
    );
    return yield* settled(parentThreadId, taskId);
  });

  /**
   * Whether the task is done here after the follower reported its run ran
   * out there. A cancel or Stop that landed while the reply was read keeps
   * its result, and still owes a stop there for what may follow the run;
   * the next look sends it.
   */
  const settled = (parentThreadId: ThreadId, taskId: NodeId) =>
    readTask(parentThreadId, taskId).pipe(
      Effect.map(({ task }) => task?.remoteChild?.stoppedThere === true),
    );

  const following = new Map<NodeId, { again: boolean; readonly known: KnownRequests }>();

  /**
   * `follow`, at most once per task. Asked again while it runs, say by a
   * Stop here on a task that already has its result, it looks once more
   * before it ends, so that stop is not missed.
   */
  const followOne = (
    parentThreadId: ThreadId,
    taskId: NodeId,
    questions = new Set<RuntimeRequestId>(),
  ) =>
    Effect.suspend(() => {
      const running = following.get(taskId);
      if (running !== undefined) {
        for (const id of questions) running.known.questions.add(id);
        running.again = true;
        return Effect.void;
      }
      const state = { again: false, known: { questions: new Set(questions), approvals: [] } };
      following.set(taskId, state);
      return follow(parentThreadId, taskId, state.known).pipe(
        // Checked and released in one step, so a request between them is never lost.
        Effect.repeat({
          while: () => {
            if (state.again) {
              state.again = false;
              return true;
            }
            following.delete(taskId);
            return false;
          },
        }),
        Effect.ensuring(
          Effect.sync(() => {
            if (following.get(taskId) === state) following.delete(taskId);
          }),
        ),
      );
    });

  const cancel: RemoteDelegation["Service"]["cancel"] = Effect.fn("RemoteDelegation.cancel")(
    function* (scope, task, input) {
      const remote = task.remoteChild;
      if (remote === undefined) {
        return yield* new OrchestratorMcpFailure({
          code: "task_not_found",
          message: `Delegated task ${task.id} is not remote.`,
        });
      }
      const { reason } = input;
      const there = followScope(scope.thread, remote);
      // A later cancel stops what started there since; a retry of this one, nothing new.
      const key = `cancel:${encodeURIComponent(scope.requestNamespace)}:${
        input.clientRequestId ?? (yield* random.uuidV4())
      }`;
      if (task.result !== null) {
        // Best effort: the result stands whether or not the stop gets there.
        yield* answered(
          remote.environmentId,
          CALLER_PATIENCE,
          stopThere(there, remote, key, reason),
        ).pipe(
          Effect.andThen(
            complete(
              task.threadId,
              task.id,
              terminalStatus(task.status),
              task.result,
              "stopped",
              remote.stopCount,
            ),
          ),
          Effect.ignoreCause({ log: true }),
        );
        return {
          taskId: task.id,
          status:
            task.status === "completed" || task.status === "failed" || task.status === "interrupted"
              ? task.status
              : "cancelled",
        } satisfies OrchestratorMcpTaskCancelResult;
      }
      // A link that is gone or a machine that is down still cancels the task
      // here; its follower keeps trying to stop it there, across restarts.
      const unstopped = yield* answered(
        remote.environmentId,
        CALLER_PATIENCE,
        stopTaskThere(there, remote, key, reason),
      ).pipe(
        Effect.as(undefined),
        Effect.catch((error) => Effect.succeed(error.message)),
      );
      const cancelled = reason === undefined ? "Cancelled." : `Cancelled: ${reason}`;
      yield* complete(
        task.threadId,
        task.id,
        "cancelled",
        unstopped === undefined
          ? cancelled
          : `${cancelled} It could not be stopped in ${remote.label} and may still run there: ${unstopped}`,
        unstopped === undefined ? "stopped" : undefined,
        remote.stopCount,
      ).pipe(
        Effect.tapError((cause) =>
          Effect.logWarning("remote-delegation.cancel-record-failed", { taskId: task.id, cause }),
        ),
        Effect.mapError(
          () =>
            new OrchestratorMcpFailure({
              code: "orchestration_error",
              message: "Unable to record the cancellation.",
            }),
        ),
      );
      return {
        taskId: task.id,
        status: "cancel_requested",
      } satisfies OrchestratorMcpTaskCancelResult;
    },
  );

  const runStatus = Effect.fn("RemoteDelegation.runStatus")(
    function* (scope: ThreadScope, task: OrchestrationV2Subagent) {
      const remote = task.remoteChild;
      if (remote?.runId === undefined) return null;
      const read = yield* answered(
        remote.environmentId,
        CALLER_PATIENCE,
        forwarding.readThread(followScope(scope.thread, remote), remote.environmentId, {
          threadId: remote.threadId,
          limit: 1,
          runLimit: 50,
        }),
      );
      return read.recentRuns.find((run) => run.runId === remote.runId)?.status ?? null;
    },
    Effect.orElseSucceed(() => null),
  );

  /**
   * Closes a task whose node is not in the group when the server starts, such as one from the linked
   * environments before node groups. Nobody waits for it any more, so its parent is not woken.
   */
  const closeForeign = Effect.fn("RemoteDelegation.closeForeign")(function* (
    members: ReadonlySet<EnvironmentId>,
    parentThreadId: ThreadId,
    taskId: NodeId,
  ) {
    const { task } = yield* readTask(parentThreadId, taskId);
    const remote = task?.remoteChild;
    if (task === undefined || remote === undefined || members.has(remote.environmentId)) {
      return false;
    }
    if (task.result === null && task.completionDelivery?.state !== "disposed") {
      yield* threads.dispatch({
        type: "delegated_task.completion-delivery.dispose",
        commandId: CommandId.make(`command:remote-task-forgotten:${taskId}`),
        parentThreadId,
        taskId,
      });
    }
    yield* close(parentThreadId, task, remote, "interrupted");
    return true;
  });

  const start: RemoteDelegation["Service"]["start"] = () =>
    forkParked(
      Effect.gen(function* () {
        // A finished task's follower has ended, so a Stop here that owes its
        // thread there a stop starts it again. Started before the scan below;
        // a Stop that slips between the two stays owed for the next start.
        yield* Stream.runForEach(threads.streamReactorEvents("lifecycle"), (event) =>
          event.type === "subagent.updated" && event.payload.remoteChild?.stoppedThere === false
            ? followOne(event.threadId, event.payload.id).pipe(Effect.forkIn(followers))
            : Effect.void,
        ).pipe(
          Effect.ignoreCause({ log: true }),
          Effect.forkIn(followers, { startImmediately: true }),
        );
        const members = new Set((yield* group.peers).map((peer) => peer.environmentId));
        const open = yield* projections.getOpenRemoteDelegatedTasks.pipe(
          Effect.flatMap(
            Effect.filter(({ parentThreadId, taskId }) =>
              closeForeign(members, parentThreadId, taskId).pipe(
                Effect.map((closed) => !closed),
                Effect.catchCause((cause) =>
                  Effect.logWarning("An old task on another node could not be closed", {
                    parentThreadId,
                    taskId,
                    cause,
                  }).pipe(Effect.as(false)),
                ),
              ),
            ),
          ),
        );
        yield* Effect.forEach(
          Map.groupBy(open, (task) => task.parentThreadId),
          Effect.fn("RemoteDelegation.recoverParent")(function* ([parentThreadId, tasks]) {
            // An answer while this server was down must also withdraw the queued wake.
            const { runs } = yield* threads
              .getThreadRecords(parentThreadId, ["runs"], {
                runStatuses: ["queued"],
              })
              .pipe(Effect.orElseSucceed(() => ({ runs: [] })));
            const prefix = REMOTE_QUESTION_MESSAGE_PREFIX;
            const queued = new Map<string, Set<RuntimeRequestId>>();
            for (const { userMessageId } of runs) {
              if (!userMessageId?.startsWith(prefix)) continue;
              const separator = userMessageId.indexOf(":", prefix.length);
              if (separator < 0) continue;
              const key = userMessageId.slice(prefix.length, separator);
              const id = userMessageId.slice(separator + 1);
              if (!id.trim()) continue;
              const ids = queued.get(key) ?? new Set<RuntimeRequestId>();
              ids.add(RuntimeRequestId.make(id));
              queued.set(key, ids);
            }
            yield* Effect.forEach(
              tasks,
              ({ taskId }) =>
                followOne(parentThreadId, taskId, queued.get(encodeURIComponent(taskId))),
              { concurrency: "unbounded", discard: true },
            );
          }),
          {
            concurrency: "unbounded",
            discard: true,
          },
        );
      }).pipe(Effect.ignoreCause({ log: true })),
    );

  return RemoteDelegation.of({ delegate, followUp, cancel, runStatus, start });
});

/** A defect, logged, as a failure, so a retry covers it. */
const failOnDefect = <A, E, R>(effect: Effect.Effect<A, E, R>) =>
  Effect.catchDefect(effect, (defect) =>
    Effect.logWarning("A remote task's follower hit a defect", Cause.die(defect)).pipe(
      Effect.andThen(Effect.fail(new Cause.UnknownError(defect, "A follower hit a defect."))),
    ),
  );

const isTerminal = (status: string) =>
  status === "completed" ||
  status === "failed" ||
  status === "cancelled" ||
  status === "interrupted" ||
  status === "rolled_back";

const terminalStatus = (status: string): "completed" | "failed" | "cancelled" | "interrupted" =>
  status === "completed" || status === "failed" || status === "interrupted" ? status : "cancelled";

export const layer = Layer.effect(RemoteDelegation, make);
