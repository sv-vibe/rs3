import {
  CommandId,
  type EnvironmentId,
  LinkFailedError,
  LinkRefusedError,
  type LinkCaller,
  MessageId,
  ORCHESTRATION_V2_HANDOFF_BLOCKING_RUN_STATUSES,
  type OrchestrationV2AppThread,
  type OrchestrationV2ThreadHandoff,
  type PeerLinkError,
  type ProjectId,
  type ThreadHandoffCancelInput,
  ThreadHandoffError,
  type ThreadHandoffOption,
  type ThreadHandoffOptions,
  type ThreadHandoffStartInput,
  type ThreadHandoffStateResult,
  type ThreadHandoffTakeBackInput,
  type ThreadId,
  type ThreadMoveFileName,
  ThreadMoveId,
  type ThreadMoveImport,
  type ThreadMoveImportResult,
  type ThreadMoveMessage,
  type ThreadMoveStatus,
  type ThreadMoveWorkspace,
  TurnItemId,
  isThreadMoveMessage,
} from "@rs3/contracts";
import { pullRequestWatchTaskId } from "@rs3/shared/orchestrationV2PendingBackgroundWork";
import * as Context from "effect/Context";
import * as SecureRandom from "effect/crypto/SecureRandom";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Scope from "effect/Scope";
import * as Stream from "effect/Stream";

import { resolveAttachmentPath } from "../../attachmentStore.ts";
import * as ServerConfig from "../../config.ts";
import * as ServerEnvironment from "../../environment/ServerEnvironment.ts";
import type * as McpInvocationContext from "../../mcp/McpInvocationContext.ts";
import * as EffectOutbox from "../../orchestration-v2/EffectOutbox.ts";
import { writtenMessageId } from "../../orchestration-v2/importedHistory.ts";
import * as ProjectionStore from "../../orchestration-v2/ProjectionStore.ts";
import * as ProviderAdapterRegistry from "../../orchestration-v2/ProviderAdapterRegistry.ts";
import * as ThreadManagement from "../../orchestration-v2/ThreadManagementService.ts";
import * as ProjectService from "../../project/ProjectService.ts";
import { forkParked, withoutParentSpan } from "../../serverActivation.ts";
import * as NodeGroup from "../NodeGroup.ts";
import * as PeerLinks from "../PeerLinks.ts";
import * as SharedProjects from "../SharedProjects.ts";
import { makeMoveFiles, type MoveFile } from "./moveFiles.ts";
import * as MoveReceiver from "./MoveReceiver.ts";
import * as WorktreeMove from "./WorktreeMove.ts";

const DEFAULT_CONTINUATION =
  "Go on where you left off. If nothing was left to do, start nothing: say so in one sentence and wait for the user.";

/**
 * Moves a thread to another node with its conversation, provider session and worktree. One copy
 * stays live, and a failed move releases this one. An agent only asks, with a card its user answers.
 */
export class ThreadHandoff extends Context.Service<
  ThreadHandoff,
  {
    /** Where the thread can go, and why it cannot go somewhere or anywhere now. */
    readonly options: (
      threadId: ThreadId,
    ) => Effect.Effect<ThreadHandoffOptions, ThreadHandoffError>;
    /**
     * Shows a card in the calling agent's thread asking its user to move it. Nothing moves
     * until a client answers with `start`; `environmentId` is a suggestion the user may change.
     */
    readonly propose: (
      scope: McpInvocationContext.McpInvocationScope,
      input: {
        readonly environmentId?: EnvironmentId | undefined;
        readonly reason: string;
        readonly continuationPrompt?: string | undefined;
      },
    ) => Effect.Effect<
      { readonly environmentId?: EnvironmentId; readonly label?: string },
      ThreadHandoffError
    >;
    /**
     * Moves `threadId` to `environmentId`, for its user. With `turnItemId` it accepts that
     * request, and while the asking turn still runs the thread moves once it ends. Returns the
     * state the move is in, not its outcome.
     */
    readonly start: (
      input: ThreadHandoffStartInput,
    ) => Effect.Effect<ThreadHandoffStateResult, ThreadHandoffError>;
    /**
     * Declines the request `turnItemId`, cancels a move still waiting for its turn to end, or
     * clears a failed one, so its notice closes on every client.
     */
    readonly cancel: (
      input: ThreadHandoffCancelInput,
    ) => Effect.Effect<ThreadHandoffStateResult, ThreadHandoffError>;
    /**
     * Brings a moved thread back into its old copy here: the node there sends it like any move,
     * once its turn ends. With `abandon` the old copy just goes on as it is.
     */
    readonly takeBack: (
      input: ThreadHandoffTakeBackInput,
    ) => Effect.Effect<ThreadHandoffStateResult, ThreadHandoffError>;

    /** Answers `PUT /api/links/moves/:handoffId/files/:name`. Kept until the import or a while. */
    readonly receiveFile: (
      caller: LinkCaller["Service"],
      file: { readonly handoffId: ThreadMoveId; readonly name: ThreadMoveFileName },
      bytes: Stream.Stream<Uint8Array, unknown>,
    ) => Effect.Effect<void, LinkRefusedError | LinkFailedError>;
    /** Answers `POST /api/links/moves/import`. The same `handoffId` twice imports once. */
    readonly receiveImport: (
      caller: LinkCaller["Service"],
      input: ThreadMoveImport,
    ) => Effect.Effect<ThreadMoveImportResult, LinkRefusedError | LinkFailedError>;
    /** Answers `GET /api/links/moves/:handoffId`. */
    readonly receiveStatus: (
      caller: LinkCaller["Service"],
      handoffId: ThreadMoveId,
    ) => Effect.Effect<ThreadMoveStatus, LinkFailedError>;
    /** Answers `POST /api/links/moves/:handoffId/give-back`: starts a move back to the caller. */
    readonly receiveGiveBack: (
      caller: LinkCaller["Service"],
      handoffId: ThreadMoveId,
    ) => Effect.Effect<void, LinkRefusedError | LinkFailedError>;

    /**
     * Runs moves whose turn ended, settles any a restart cut short, and keeps the `progress` of
     * moved threads current.
     */
    readonly runMoves: () => Effect.Effect<void, never, Scope.Scope>;
  }
>()("rs3/peer/handoff/ThreadHandoff") {}

type Handoff<State extends OrchestrationV2ThreadHandoff["state"]> = Extract<
  OrchestrationV2ThreadHandoff,
  { state: State }
>;

/** Long enough for a large worktree on a slow share. A lost link ends the wait much earlier. */
const IMPORT_TIMEOUT = "10 minutes";
const PEER_TIMEOUT = "15 seconds";
/** How often an unanswered import is sent again, and the progress of a moved thread is asked. */
const TICK = "10 seconds";
/** A finished thread changes only when somebody writes to it there. */
const TICKS_PER_FINISHED_CHECK = 12;
const MAX_MESSAGES = 5_000;
// The routes between nodes take 64 MiB of JSON.
const MAX_MESSAGE_BYTES = 40 * 1024 * 1024;

const refused = (message: string) => new ThreadHandoffError({ reason: "refused", message });
const notFound = (cause: unknown) =>
  new ThreadHandoffError({ reason: "not_found", message: "The thread was not found.", cause });
const failed = (message: string) => (cause: unknown) =>
  new ThreadHandoffError({ reason: "failed", message, cause });
const fromPeer = (error: PeerLinkError | LinkRefusedError | LinkFailedError) =>
  new ThreadHandoffError({
    reason:
      error._tag === "PeerLinkError"
        ? "unreachable"
        : error._tag === "LinkRefusedError"
          ? error.gone === true
            ? "not_found"
            : "refused"
          : "failed",
    message: error.message,
    cause: error,
  });

const make = Effect.gen(function* () {
  const background = yield* Scope.Scope;
  const threads = yield* ThreadManagement.ThreadManagementService;
  const projections = yield* ProjectionStore.ProjectionStoreV2;
  const projects = yield* ProjectService.ProjectService;
  const adapters = yield* ProviderAdapterRegistry.ProviderAdapterRegistryV2;
  const group = yield* NodeGroup.NodeGroup;
  const links = yield* PeerLinks.PeerLinks;
  const shared = yield* SharedProjects.SharedProjects;
  const worktrees = yield* WorktreeMove.WorktreeMove;
  const receiver = yield* MoveReceiver.MoveReceiver;
  const outbox = yield* EffectOutbox.EffectOutboxV2;
  const fileSystem = yield* FileSystem.FileSystem;
  const files = yield* makeMoveFiles;
  const random = yield* SecureRandom.SecureRandom;
  const { attachmentsDir } = yield* ServerConfig.ServerConfig;
  const ownId = yield* Effect.flatMap(
    ServerEnvironment.ServerEnvironment,
    (environment) => environment.getEnvironmentId,
  );
  const newId = Effect.map(Effect.orDie(random.uuidV4()), (id) => id.replaceAll("-", ""));

  /** Moves on their way, so that a tick or the end of a turn does not start one twice. */
  const departing = new Set<ThreadId>();
  /** Moves without an answer, tried again until there is one. */
  const waiting = new Set<ThreadId>();
  /** Moves that failed, with the reason, while the thread's worktree is still to be given back. */
  const unreleased = new Map<ThreadMoveId, string>();
  /** The old copies here, with what they last heard. */
  const moved = new Map<ThreadId, Handoff<"departed">>();

  const threadOf = (threadId: ThreadId) =>
    threads.getThreadRecords(threadId, []).pipe(
      Effect.map((records) => records.thread),
      Effect.mapError(notFound),
      Effect.filterOrFail(({ deletedAt }) => deletedAt === null, notFound),
    );

  /** For another node: a thread that cannot be read must not pass for one that is gone. */
  const arrivedShell = (threadId: ThreadId) =>
    threads.getThreadShell(threadId).pipe(
      Effect.tapError((cause) => Effect.logWarning("A moved thread was not read", { cause })),
      Effect.mapError(() => new LinkFailedError({ message: "The thread could not be read." })),
    );

  const setHandoff = Effect.fnUntraced(function* (
    threadId: ThreadId,
    expected: OrchestrationV2ThreadHandoff | null,
    handoff: OrchestrationV2ThreadHandoff | null,
    acceptRequestId?: TurnItemId,
  ) {
    yield* threads
      .dispatch({
        type: "thread.handoff.update",
        commandId: CommandId.make(`command:handoff:${threadId}:${yield* newId}`),
        threadId,
        expected:
          expected === null ? null : { state: expected.state, handoffId: expected.handoffId },
        handoff,
        ...(acceptRequestId === undefined ? {} : { acceptRequestId }),
      })
      .pipe(Effect.mapError((error) => refused(error.message)));
    return handoff;
  });

  /** The group's other nodes, and why one cannot be reached. */
  const peers = Effect.gen(function* () {
    const states = yield* links.states;
    return (yield* group.peers).map(({ environmentId, label }) => {
      const state = states.find((link) => link.environmentId === environmentId);
      return {
        environmentId,
        label,
        unreachable:
          state?.status === "connected"
            ? null
            : (state?.failure?.message ?? `${label} is still being connected.`),
      };
    });
  });
  const peerNamed = Effect.fnUntraced(function* (environmentId: EnvironmentId) {
    const peer = (yield* peers).find((candidate) => candidate.environmentId === environmentId);
    if (peer === undefined) return yield* refused("That machine is no node of this one's group.");
    return peer;
  });

  /**
   * Why the thread cannot move now, or null. `duringTurn` leaves its running turn and work out: the
   * move waits for that turn, and asks again then.
   */
  const blockerOf = Effect.fn("ThreadHandoff.blockerOf")(function* (
    thread: OrchestrationV2AppThread,
    duringTurn: boolean,
  ) {
    if (thread.archivedAt !== null) return "Unarchive the thread to move it.";
    if (
      thread.lineage.relationshipToParent === "subagent" ||
      thread.lineage.sideChat === true ||
      thread.workflowRun !== undefined
    ) {
      return "This thread belongs to another one and cannot move by itself.";
    }
    const shell = yield* threads.getThreadShell(thread.id).pipe(
      Effect.mapError(notFound),
      Effect.filterOrFail((found) => found !== null, notFound),
    );
    const { runs } = yield* threads
      .getThreadRecords(thread.id, ["runs"], {
        runStatuses: ORCHESTRATION_V2_HANDOFF_BLOCKING_RUN_STATUSES,
      })
      .pipe(Effect.mapError(notFound));
    if (runs.some(({ status }) => status === "queued")) {
      return "Messages are queued in this thread. Let them run or remove them, then move it.";
    }
    if (!duringTurn) {
      if (runs.length > 0) return "The thread is running a turn. Stop it, then move it.";
      const rewind = yield* EffectOutbox.pendingRollback(outbox, thread).pipe(
        Effect.mapError(failed("This node could not read the thread's work.")),
      );
      if (rewind !== undefined) return "The thread is being rewound. Move it when that is done.";
      // A watched pull request is watched from there on.
      const watches = new Set((thread.pullRequests ?? []).map(pullRequestWatchTaskId));
      const work = (shell.pendingBackgroundTasks ?? []).filter(
        ({ taskId }) => !watches.has(taskId),
      );
      if (work.some(({ kind }) => kind === "subagent") || (shell.runningSubagentCount ?? 0) > 0) {
        return "Helper agents of this thread still work. Wait for them or stop them, then move it.";
      }
      if (work.length > 0) {
        const { description } = work[0]!;
        return `Background commands of this thread still run${description === undefined ? "" : ` (${description.slice(0, 80)})`}. Wait for them or stop them, then move it.`;
      }
    }
    return yield* worktrees
      .check(thread.id)
      .pipe(Effect.catch((error) => Effect.succeed(error.message)));
  });
  const ensureFree = (thread: OrchestrationV2AppThread, duringTurn: boolean) =>
    Effect.flatMap(blockerOf(thread, duringTurn), (blocker) =>
      blocker === null ? Effect.void : Effect.fail(refused(blocker)),
    );
  const ensureUnmoved = (thread: OrchestrationV2AppThread) => {
    const { handoff } = thread;
    return handoff === undefined || handoff.state === "failed"
      ? Effect.void
      : Effect.fail(
          refused(
            handoff.state === "departed"
              ? `This thread already moved to ${handoff.label}.`
              : `This thread already moves to ${handoff.label}.`,
          ),
        );
  };

  const projectThere = (peer: { environmentId: EnvironmentId; label: string }, id: ProjectId) =>
    shared.projectOnPeer(peer.environmentId, id).pipe(
      Effect.mapError(fromPeer),
      Effect.flatMap(
        Option.match({
          onNone: () =>
            refused(
              `${peer.label} does not see this project's folder, or its project was removed there.`,
            ),
          onSome: Effect.succeed,
        }),
      ),
    );

  const requestCards = (threadId: ThreadId) =>
    threads
      .getThreadRecords(threadId, ["turnItems"], {
        turnItemTypes: ["handoff_request"],
        messageRoles: [],
      })
      .pipe(
        Effect.map((records) =>
          records.turnItems.flatMap((item) =>
            item.type === "handoff_request" && item.runId !== null && item.nodeId !== null
              ? [{ ...item, runId: item.runId, nodeId: item.nodeId }]
              : [],
          ),
        ),
        Effect.mapError(notFound),
      );
  type RequestCard = Effect.Success<ReturnType<typeof requestCards>>[number];
  const openCard = Effect.fnUntraced(function* (threadId: ThreadId, turnItemId: TurnItemId) {
    const card = (yield* requestCards(threadId)).find(({ id }) => id === turnItemId);
    if (card?.handoffStatus !== "pending") {
      return yield* refused("This request to move the thread was already answered.");
    }
    return card;
  });
  const recordRequest = (
    card: Pick<
      RequestCard,
      | "id"
      | "threadId"
      | "runId"
      | "nodeId"
      | "environmentId"
      | "label"
      | "reason"
      | "continuationPrompt"
    >,
    handoffStatus: RequestCard["handoffStatus"],
  ) =>
    threads
      .dispatch({
        type: "handoff_request.record",
        commandId: CommandId.make(`handoff-request:${card.id}:${handoffStatus}`),
        threadId: card.threadId,
        runId: card.runId,
        nodeId: card.nodeId,
        turnItemId: card.id,
        ...(card.environmentId === undefined ? {} : { environmentId: card.environmentId }),
        ...(card.label === undefined ? {} : { label: card.label }),
        ...(card.reason === undefined ? {} : { reason: card.reason }),
        ...(card.continuationPrompt === undefined
          ? {}
          : { continuationPrompt: card.continuationPrompt }),
        handoffStatus,
      })
      .pipe(
        Effect.asVoid,
        Effect.mapError((error) => refused(error.message)),
      );
  /** Ends requests still open, which a newer request or a move by other means replaces. */
  const closeOpenRequests = (threadId: ThreadId) =>
    Effect.flatMap(requestCards(threadId), (cards) =>
      Effect.forEach(
        cards.filter((card) => card.handoffStatus === "pending"),
        (card) => recordRequest(card, "cancelled"),
        { discard: true },
      ),
    );

  /**
   * Ends a move as failed. An agent whose request the user accepted ended its turn to wait for
   * the move, so it is woken with the reason.
   */
  const failMove = Effect.fnUntraced(function* (
    threadId: ThreadId,
    current: Handoff<"pending" | "departing">,
    lastError: string,
  ) {
    const { handoffId, environmentId, label } = current;
    yield* setHandoff(threadId, current, {
      state: "failed",
      handoffId,
      environmentId,
      label,
      lastError,
    });
    yield* Effect.gen(function* () {
      const asked = (yield* requestCards(threadId)).some(
        (card) => card.acceptedHandoffId === handoffId,
      );
      if (!asked) return;
      yield* threads.dispatch({
        type: "message.dispatch",
        commandId: CommandId.make(`command:handoff:${threadId}:${handoffId}:tell-agent`),
        threadId,
        messageId: MessageId.make(`message:handoff-failed:${handoffId}`),
        text: `The user accepted moving this thread to ${label}, but the move failed: ${lastError} The thread stays here.`,
        notification: {
          source: { kind: "background_task" },
          outcome: "failed",
          summary: `Could not move to ${label}`,
        },
        attachments: [],
        dispatchMode: { type: "queue_after_active" },
        createdBy: "agent",
        creationSource: "server",
      });
    }).pipe(Effect.ignoreCause({ log: true }));
  });

  const messagesOf = Effect.fnUntraced(function* (threadId: ThreadId) {
    const total = yield* projections.getMessageCount(threadId);
    const { messages } = yield* threads.getThreadRecords(threadId, ["messages"], {
      messageRoles: ["user", "assistant"],
      recentMessageLimit: MAX_MESSAGES,
    });
    const kept: Array<ThreadMoveMessage> = [];
    let bytes = 0;
    let omitted = messages.length < MAX_MESSAGES ? 0 : Math.max(0, total - messages.length);
    for (const message of messages.toReversed()) {
      if (
        message.role === "system" ||
        message.streaming ||
        message.notification !== undefined ||
        message.delegatedCompletion !== undefined ||
        isThreadMoveMessage(message) ||
        (message.text.trim() === "" && message.attachments.length === 0)
      ) {
        continue;
      }
      bytes += Buffer.byteLength(message.text) + 1_000;
      if (bytes > MAX_MESSAGE_BYTES) {
        omitted += 1;
        continue;
      }
      kept.push({
        id: writtenMessageId(threadId, message.id),
        role: message.role,
        text: message.text,
        ...(message.attachments.length === 0 ? {} : { attachments: message.attachments }),
        createdAt: DateTime.formatIso(message.createdAt),
      });
    }
    return { messages: kept.toReversed(), omitted };
  });

  /** The worktree as it is when Git works in it there too, or its state saved in the shared `.git`. */
  const workspaceFor = Effect.fnUntraced(function* (
    thread: OrchestrationV2AppThread,
    root: string,
    handoffId: ThreadMoveId,
    environmentId: EnvironmentId,
  ): Effect.fn.Return<ThreadMoveWorkspace, ThreadHandoffError> {
    if (thread.worktreePath === null) return { type: "project" };
    const isAtSamePath = (folder: string) =>
      shared.findOnPeer(environmentId, folder).pipe(
        Effect.map(Option.exists((found) => found.path === folder)),
        // Such as a folder rs3 cannot write its marker to. Saving its state says what is wrong.
        Effect.catchTags({ LinkRefusedError: () => Effect.succeed(false) }),
        Effect.mapError(fromPeer),
      );
    // A worktree and its repository name each other by absolute path.
    if ((yield* isAtSamePath(thread.worktreePath)) && (yield* isAtSamePath(root))) {
      return { type: "same-worktree", path: thread.worktreePath, branch: thread.branch };
    }
    return yield* worktrees
      .save({ threadId: thread.id, handoffId })
      .pipe(Effect.mapError((error) => refused(error.message)));
  });

  const sessionOf = Effect.fnUntraced(function* (thread: OrchestrationV2AppThread, folder: string) {
    const { providerThreads } = yield* threads
      .getThreadRecords(thread.id, ["providerThreads"])
      .pipe(Effect.mapError(notFound));
    const active = providerThreads.find(({ id }) => id === thread.activeProviderThreadId);
    const nativeSessionId = active?.nativeThreadRef?.nativeId;
    if (active === undefined || nativeSessionId == null) return { session: null, problem: null };
    return yield* Effect.gen(function* () {
      const { sessionTransfer } = yield* adapters.get(active.providerInstanceId);
      if (sessionTransfer === undefined) {
        return { session: null, problem: "The agent's program cannot copy it." };
      }
      const file = yield* files.write(
        folder,
        "session",
        sessionTransfer.exportSession(nativeSessionId).pipe(Stream.encodeText),
      );
      return {
        session: { driver: active.driver, nativeSessionId, file: yield* files.describe(file) },
        problem: null,
      };
    }).pipe(
      Effect.catch((error) =>
        Effect.as(
          Effect.logWarning("The session of a thread could not be exported", { cause: error }),
          { session: null, problem: error.message },
        ),
      ),
    );
  });

  const sent = ({ byteLength, sha256 }: MoveFile, name: string) => ({
    name,
    byteLength,
    sha256,
  });

  /** Everything the other node needs. Leaves the thread as it is, but for a saved worktree. */
  const prepare = Effect.fn("ThreadHandoff.prepare")(function* (
    thread: OrchestrationV2AppThread,
    handoff: Handoff<"departing">,
    handoffId: ThreadMoveId,
  ) {
    const { environmentId, label } = handoff;
    const projectId =
      handoff.projectId ?? (yield* projectThere({ environmentId, label }, thread.projectId));
    const project = yield* projects
      .getById(thread.projectId)
      .pipe(Effect.mapError(failed("This node could not read its projects.")));
    if (Option.isNone(project)) return yield* refused("The thread's project was removed.");
    const { workspaceRoot } = project.value;
    const folder = files.folderOf(handoffId);
    const { messages, omitted } = yield* messagesOf(thread.id).pipe(
      Effect.mapError(failed("The conversation could not be read.")),
    );
    const uploads: Array<{ readonly name: ThreadMoveFileName; readonly path: string }> = [];
    const attachments: Array<ReturnType<typeof sent>> = [];
    for (const attachment of messages.flatMap((message) => message.attachments ?? [])) {
      const file = resolveAttachmentPath({ attachmentsDir, attachment });
      if (file === null || uploads.some(({ name }) => name === attachment.id)) continue;
      // One that is gone here is left out there too.
      const described = yield* Effect.option(files.describe(file));
      if (Option.isNone(described)) continue;
      uploads.push({ name: attachment.id, path: file });
      attachments.push(sent(described.value, attachment.id));
    }
    const { session, problem } = yield* sessionOf(thread, folder);
    if (session !== null) uploads.push({ name: "session", path: session.file.path });
    const arrival = Option.getOrUndefined(
      yield* receiver.arrivalOf(thread.id).pipe(Effect.mapError(fromPeer)),
    );
    // Last, so that nothing else can fail after the worktree lost its branch.
    const workspace = yield* workspaceFor(thread, workspaceRoot, handoffId, environmentId);
    const payload: ThreadMoveImport = {
      handoffId,
      source: { environmentId: ownId, threadId: thread.id },
      copies: (arrival?.copies ?? []).filter(
        (copy, index, all) =>
          (copy.environmentId !== ownId || copy.threadId !== thread.id) &&
          all.findLastIndex(
            (other) =>
              other.environmentId === copy.environmentId && other.threadId === copy.threadId,
          ) === index,
      ),
      projectId,
      title: thread.title,
      ...(thread.titleRenamed === undefined ? {} : { titleRenamed: thread.titleRenamed }),
      modelSelection: thread.modelSelection,
      // This node's policy lowered it. It holds here only.
      runtimeMode:
        arrival !== undefined && arrival.runtimeMode === thread.runtimeMode
          ? arrival.sentRuntimeMode
          : thread.runtimeMode,
      interactionMode: thread.interactionMode,
      ...(thread.group == null ? {} : { group: thread.group }),
      ...(thread.tags === undefined ? {} : { tags: thread.tags }),
      ...(thread.toolOverrides === undefined ? {} : { toolOverrides: thread.toolOverrides }),
      ...(thread.linkedPullRequest === undefined
        ? {}
        : { linkedPullRequest: thread.linkedPullRequest }),
      ...(thread.pullRequests === undefined ? {} : { pullRequests: thread.pullRequests }),
      ...(thread.issues === undefined ? {} : { issues: thread.issues }),
      messages,
      omittedMessages: omitted,
      workspace,
      cwd: thread.worktreePath ?? workspaceRoot,
      session:
        session === null
          ? null
          : {
              driver: session.driver,
              nativeSessionId: session.nativeSessionId,
              file: sent(session.file, "session"),
            },
      sessionProblem: problem,
      attachments,
      continuationPrompt: handoff.continuationPrompt ?? DEFAULT_CONTINUATION,
    };
    return { payload, uploads };
  });

  /**
   * One try of a move: prepare, send, import. Until the import is sent any failure ends the move and
   * the thread goes on here. After it only the other node's answer does: this copy waits, for as
   * long as it takes, rather than going on in two places.
   */
  const departOnce = Effect.fn("ThreadHandoff.depart")(function* (
    thread: OrchestrationV2AppThread,
    handoff: Handoff<"departing">,
  ) {
    const threadId = thread.id;
    const handoffId = ThreadMoveId.make(handoff.handoffId);
    const { environmentId, label } = handoff;
    let current = handoff;
    const wait = Effect.fnUntraced(function* (problem: string) {
      if (current.problem === problem) return;
      yield* setHandoff(threadId, current, { ...current, problem });
    });

    const arrived = Effect.fnUntraced(function* (there: ThreadId) {
      if (thread.worktreePath !== null) {
        yield* worktrees.finish({ threadId, handoffId }).pipe(Effect.ignore({ log: true }));
      }
      yield* files.remove(files.folderOf(handoffId));
      const departed: Handoff<"departed"> = {
        state: "departed",
        handoffId,
        environmentId,
        label,
        threadId: there,
        progress: "running",
      };
      yield* setHandoff(threadId, current, departed);
      moved.set(threadId, departed);
    });

    /**
     * Nothing of the thread is there. It goes on here once its worktree is given back: before that a
     * turn would find no branch, and the other nodes a branch that is under way for good.
     */
    const release = Effect.fnUntraced(function* (reason: string) {
      if (thread.worktreePath !== null) {
        const outcome = yield* worktrees
          .rollback({ threadId, handoffId })
          .pipe(Effect.catch((error) => Effect.succeed(error)));
        if (outcome === "moved") {
          return yield* wait(`${label} has the worktree but not the thread yet: ${reason}`);
        }
        if (outcome !== "rolled_back") {
          yield* Effect.logWarning("A worktree was not released after a failed move", {
            cause: outcome,
          });
          // There is nothing to give back when it was refused, such as for a deleted folder.
          if (outcome.reason !== "refused") {
            unreleased.set(handoffId, reason);
            return yield* wait(`${reason} ${outcome.message} rs3 keeps trying.`);
          }
        }
      }
      unreleased.delete(handoffId);
      yield* files.remove(files.folderOf(handoffId));
      yield* failMove(threadId, current, reason);
    });

    const ended = unreleased.get(handoffId);
    if (ended !== undefined) return yield* release(ended);
    if (handoff.confirmingImport === true) {
      const status = yield* links
        .call(environmentId, (client) =>
          client.moves.status({ headers: {}, params: { handoffId } }),
        )
        .pipe(Effect.timeoutOption(PEER_TIMEOUT), Effect.result);
      if (status._tag === "Failure") return yield* wait(status.failure.message);
      if (Option.isNone(status.success)) return yield* wait(`${label} does not answer.`);
      const there = status.success.value.threadId;
      if (there !== null) return yield* arrived(there);
    } else {
      const blocker = yield* blockerOf(thread, false);
      if (blocker !== null) return yield* release(blocker);
    }

    const ready = yield* prepare(thread, handoff, handoffId).pipe(
      Effect.tap(({ uploads }) =>
        Effect.forEach(
          uploads,
          ({ name, path }) =>
            links
              .call(environmentId, (client) =>
                client.moves.file({
                  headers: {},
                  params: { handoffId, name },
                  payload: fileSystem.stream(path),
                }),
              )
              .pipe(Effect.mapError(fromPeer)),
          { discard: true },
        ),
      ),
      Effect.result,
    );
    if (ready._tag === "Failure") {
      const { message } = ready.failure;
      return yield* handoff.confirmingImport === true ? wait(message) : release(message);
    }
    if (current.confirmingImport !== true) {
      const confirming: Handoff<"departing"> = { ...current, confirmingImport: true };
      yield* setHandoff(threadId, current, confirming);
      current = confirming;
    }
    const answer = yield* links
      .call(environmentId, (client) =>
        client.moves.import({ headers: {}, payload: ready.success.payload }),
      )
      .pipe(Effect.timeoutOption(IMPORT_TIMEOUT), Effect.result);
    if (answer._tag === "Success") {
      return yield* Option.match(answer.success, {
        onNone: () => wait(`${label} does not answer.`),
        onSome: (result) => arrived(result.threadId),
      });
    }
    return yield* answer.failure._tag === "PeerLinkError"
      ? wait(answer.failure.message)
      : release(answer.failure.message);
  });

  const depart = Effect.fnUntraced(
    function* (threadId: ThreadId) {
      if (departing.has(threadId)) return;
      departing.add(threadId);
      yield* Effect.gen(function* () {
        const thread = yield* threadOf(threadId);
        if (thread.handoff?.state !== "departing") return;
        yield* departOnce(thread, thread.handoff);
      }).pipe(
        Effect.ensuring(
          Effect.gen(function* () {
            departing.delete(threadId);
            const now = yield* threadOf(threadId).pipe(Effect.option);
            if (Option.isSome(now) && now.value.handoff?.state === "departing") {
              waiting.add(threadId);
            } else {
              waiting.delete(threadId);
            }
          }),
        ),
      );
    },
    withoutParentSpan,
    Effect.ignoreCause({ log: true }),
  );

  /** Starts a move, or lets it wait for the running turn. Answers the state it is in. */
  const begin = Effect.fnUntraced(function* (
    thread: OrchestrationV2AppThread,
    environmentId: EnvironmentId,
    options: {
      readonly duringTurn: boolean;
      readonly request?: RequestCard;
    },
  ) {
    yield* ensureUnmoved(thread);
    yield* ensureFree(thread, options.duringTurn);
    const peer = yield* peerNamed(environmentId);
    if (peer.unreachable !== null) {
      return yield* new ThreadHandoffError({ reason: "unreachable", message: peer.unreachable });
    }
    const projectId = yield* projectThere(peer, thread.projectId);
    const base = {
      handoffId: yield* newId,
      environmentId,
      label: peer.label,
      projectId,
      ...(options.request?.continuationPrompt === undefined
        ? {}
        : { continuationPrompt: options.request.continuationPrompt }),
    };
    const accepted = options.request?.id;
    const before = thread.handoff ?? null;
    if (options.duringTurn) {
      const pending = { state: "pending" as const, ...base };
      yield* setHandoff(
        thread.id,
        before,
        { ...pending, acceptedAt: DateTime.formatIso(yield* DateTime.now) },
        accepted,
      );
      // The turn may have ended while the other node was asked.
      yield* settle(thread.id);
    } else {
      yield* setHandoff(thread.id, before, { state: "departing", ...base }, accepted);
      yield* Effect.forkIn(depart(thread.id), background);
    }
    yield* closeOpenRequests(thread.id).pipe(Effect.ignoreCause({ log: true }));
    return (yield* threadOf(thread.id)).handoff ?? null;
  }, Effect.uninterruptible);

  const isBusy = (threadId: ThreadId) =>
    threads
      .getThreadRecords(threadId, ["runs"], {
        runStatuses: ["preparing", "starting", "running", "waiting"],
      })
      .pipe(
        Effect.map(({ runs }) => runs.length > 0),
        Effect.mapError(notFound),
      );

  /** Lets a pending move go once its turn ended, and goes on with one a restart cut short. */
  const settle = Effect.fnUntraced(
    function* (threadId: ThreadId) {
      // A deleted thread also ends its turns.
      const found = yield* Effect.option(threadOf(threadId));
      if (Option.isNone(found)) return;
      const thread = found.value;
      const { handoff } = thread;
      if (handoff?.state === "pending") {
        if (yield* isBusy(threadId)) return;
        const blocker = yield* blockerOf(thread, false);
        if (blocker !== null) return yield* failMove(threadId, handoff, blocker);
        const { acceptedAt: _accepted, ...moving } = handoff;
        yield* setHandoff(threadId, handoff, { ...moving, state: "departing" });
      } else if (handoff?.state !== "departing") {
        return;
      }
      yield* Effect.forkIn(depart(threadId), background);
    },
    withoutParentSpan,
    Effect.ignoreCause({ log: true }),
  );

  /** Asks how moved threads are doing on one node, and writes down what changed. */
  const askProgress = Effect.fnUntraced(function* (
    environmentId: EnvironmentId,
    which: ReadonlyArray<readonly [ThreadId, Handoff<"departed">]>,
    failing: boolean,
  ) {
    const ask = (handoffId: string) =>
      links
        .call(environmentId, (client) =>
          client.moves.status({ headers: {}, params: { handoffId: ThreadMoveId.make(handoffId) } }),
        )
        .pipe(
          Effect.timeoutOption(PEER_TIMEOUT),
          Effect.map(Option.getOrUndefined),
          Effect.map((status) => ({ status })),
          Effect.catchTags({ PeerLinkError: () => Effect.succeed({ status: undefined }) }),
          Effect.orElseSucceed(() => null),
        );
    let silent = failing;
    for (const [threadId, known] of which) {
      // One question without an answer is enough for all threads there.
      const answer = silent ? { status: undefined } : yield* ask(known.handoffId);
      if (answer === null) continue;
      const { status } = answer;
      if (status === undefined) silent = true;
      if (status !== undefined && status.progress === null) continue;
      const { returning, ...rest } = known;
      const progress = status?.progress ?? "unreachable";
      // A take back that failed there is no longer on its way.
      const stillReturning = returning === true && (status === undefined || status.returning);
      if (progress === known.progress && stillReturning === (returning === true)) continue;
      const next: Handoff<"departed"> = {
        ...rest,
        progress,
        ...(stillReturning ? { returning: true } : {}),
      };
      // Checked and written in one go: the thread can come back at any moment.
      yield* threadOf(threadId).pipe(
        Effect.flatMap(({ handoff }) =>
          handoff?.state === "departed" && handoff.handoffId === known.handoffId
            ? Effect.asVoid(setHandoff(threadId, handoff, next))
            : Effect.sync(() => void moved.delete(threadId)),
        ),
        Effect.tap(() =>
          Effect.sync(() => {
            if (moved.has(threadId)) moved.set(threadId, next);
          }),
        ),
        Effect.catch(() => Effect.sync(() => void moved.delete(threadId))),
      );
    }
  });
  const askNodes = Effect.fnUntraced(function* (options: {
    readonly finishedToo: boolean;
    readonly only?: EnvironmentId;
  }) {
    const failing = new Set(
      (yield* links.states).flatMap((link) => (link.failure === null ? [] : [link.environmentId])),
    );
    const byNode = Map.groupBy(
      [...moved].filter(
        ([, { progress, returning, environmentId }]) =>
          (options.only === undefined || options.only === environmentId) &&
          (options.finishedToo ||
            progress !== "finished" ||
            returning === true ||
            failing.has(environmentId)),
      ),
      ([, { environmentId }]) => environmentId,
    );
    yield* Effect.forEach(
      byNode,
      ([environmentId, which]) => askProgress(environmentId, which, failing.has(environmentId)),
      { concurrency: "unbounded", discard: true },
    );
  });

  const runMoves: ThreadHandoff["Service"]["runMoves"] = Effect.fn("ThreadHandoff.runMoves")(
    function* () {
      yield* forkParked(
        Effect.gen(function* () {
          yield* receiver.sweepFiles;
          for (const threadId of yield* projections.listDepartedThreadIds()) {
            const { handoff } = yield* threadOf(threadId);
            if (handoff?.state === "departed") moved.set(threadId, handoff);
          }
          const { threadIds, snapshotSequence } = yield* projections.getPendingHandoffSnapshot();
          // Moves a restart cut short, or that waited for a turn that ended meanwhile.
          yield* Effect.forEach(threadIds, settle, { discard: true });
          // Turns that ended from the snapshot on, during that sweep included, still settle.
          yield* threads.streamReactorEvents("lifecycle", snapshotSequence).pipe(
            Stream.filter(
              (event) =>
                (event.type === "run.updated" &&
                  ["completed", "failed", "cancelled", "interrupted", "rolled_back"].includes(
                    event.payload.status,
                  )) ||
                // The sweep above skips archived threads.
                event.type === "thread.unarchived",
            ),
            Stream.runForEach(({ threadId }) => Effect.forkIn(settle(threadId), background)),
          );
        }).pipe(Effect.ignoreCause({ log: true })),
      );
      yield* forkParked(
        Stream.runForEach(group.peerOnline, (environmentId) =>
          Effect.forEach([...waiting], (threadId) => Effect.forkIn(depart(threadId), background), {
            discard: true,
          }).pipe(Effect.andThen(askNodes({ finishedToo: true, only: environmentId }))),
        ),
      );
      let ticks = 0;
      yield* forkParked(
        Stream.runForEach(Stream.tick(TICK), () =>
          Effect.suspend(() => {
            ticks += 1;
            return Effect.forEach(
              [...waiting],
              (threadId) => Effect.forkIn(depart(threadId), background),
              { discard: true },
            ).pipe(
              Effect.andThen(askNodes({ finishedToo: ticks % TICKS_PER_FINISHED_CHECK === 0 })),
            );
          }).pipe(withoutParentSpan, Effect.ignoreCause({ log: true })),
        ),
      );
    },
  );

  /** Ends a move, or gives up the copy elsewhere: this one goes on with what it has. */
  const goOnHere = Effect.fnUntraced(function* (threadId: ThreadId) {
    // Like a move on its way, so no retry sends the thread while this one takes it back.
    if (departing.has(threadId)) {
      return yield* refused("The other node is being asked right now. Try again in a moment.");
    }
    departing.add(threadId);
    return yield* Effect.gen(function* () {
      const thread = yield* threadOf(threadId);
      const { handoff } = thread;
      if (
        handoff?.state !== "departed" &&
        !(handoff?.state === "departing" && handoff.confirmingImport === true)
      ) {
        return yield* refused("This thread did not move away.");
      }
      const handoffId = ThreadMoveId.make(handoff.handoffId);
      const { branch } = yield* worktrees.abandon({ threadId, handoffId }).pipe(
        Effect.tapError((cause) =>
          Effect.logWarning("A worktree could not go on here", { threadId, cause }),
        ),
        // The files are here in any case, such as in a folder that is no worktree any more.
        Effect.catchIf(
          ({ reason }) => reason === "refused",
          () => Effect.succeed({ branch: thread.branch }),
        ),
        Effect.mapError((error) => failed(`${error.message} Try again.`)(error)),
      );
      yield* setHandoff(threadId, handoff, null);
      if (thread.worktreePath !== null && branch !== thread.branch) {
        yield* threads
          .dispatch({
            type: "thread.metadata.update",
            commandId: CommandId.make(`command:handoff:${threadId}:${handoff.handoffId}:branch`),
            threadId,
            branch,
          })
          .pipe(Effect.ignore({ log: true }));
      }
      waiting.delete(threadId);
      unreleased.delete(handoffId);
      moved.delete(threadId);
      return { handoff: null };
    }).pipe(Effect.ensuring(Effect.sync(() => departing.delete(threadId))));
  }, Effect.uninterruptible);

  return ThreadHandoff.of({
    options: Effect.fn("ThreadHandoff.options")(function* (threadId) {
      const thread = yield* threadOf(threadId);
      const asked = (yield* requestCards(threadId)).some(
        ({ handoffStatus }) => handoffStatus === "pending",
      );
      const blocked = yield* ensureUnmoved(thread).pipe(
        Effect.andThen(ensureFree(thread, asked && (yield* isBusy(threadId)))),
        Effect.as(null),
        Effect.catchIf(
          ({ reason }) => reason === "refused",
          ({ message }) => Effect.succeed(message),
        ),
      );
      const options = yield* Effect.forEach(
        yield* peers,
        (peer): Effect.Effect<ThreadHandoffOption> => {
          const { environmentId, label } = peer;
          return peer.unreachable !== null
            ? Effect.succeed({ environmentId, label, projectId: null, reason: peer.unreachable })
            : projectThere(peer, thread.projectId).pipe(
                Effect.timeoutOrElse({
                  duration: PEER_TIMEOUT,
                  orElse: () => Effect.fail(refused(`${label} does not answer.`)),
                }),
                Effect.match({
                  onSuccess: (projectId) => ({ environmentId, label, projectId, reason: null }),
                  onFailure: ({ message }) => ({
                    environmentId,
                    label,
                    projectId: null,
                    reason: message,
                  }),
                }),
              );
        },
        { concurrency: 8 },
      );
      return { blocked, options };
    }),

    propose: Effect.fn("ThreadHandoff.propose")(function* (scope, input) {
      if (scope.thread === undefined) {
        return yield* refused("Only an agent running in an rs3 thread can ask to move it.");
      }
      const { threadId, providerInstanceId } = scope.thread;
      const records = yield* threads
        .getThreadRecords(threadId, ["runs"], { messageRoles: [] })
        .pipe(Effect.mapError(notFound));
      yield* ensureUnmoved(records.thread);
      yield* ensureFree(records.thread, true);
      const peer =
        input.environmentId === undefined ? undefined : yield* peerNamed(input.environmentId);
      if (peer !== undefined && peer.unreachable !== null) {
        return yield* new ThreadHandoffError({ reason: "unreachable", message: peer.unreachable });
      }
      const run = ThreadManagement.latestActiveRun(records);
      if (
        run === undefined ||
        run.rootNodeId === null ||
        run.providerInstanceId !== providerInstanceId
      ) {
        return yield* refused("Only the agent of a running turn can ask to move its thread.");
      }
      const suggestion =
        peer === undefined ? {} : { environmentId: peer.environmentId, label: peer.label };
      yield* closeOpenRequests(threadId);
      yield* recordRequest(
        {
          id: TurnItemId.make(`turn-item:handoff-request:${yield* newId}`),
          threadId,
          runId: run.id,
          nodeId: run.rootNodeId,
          ...suggestion,
          reason: input.reason,
          continuationPrompt: input.continuationPrompt,
        },
        "pending",
      );
      return suggestion;
    }),

    start: Effect.fn("ThreadHandoff.start")(function* ({ threadId, environmentId, turnItemId }) {
      const thread = yield* threadOf(threadId);
      const request = turnItemId === undefined ? undefined : yield* openCard(threadId, turnItemId);
      return {
        handoff: yield* begin(thread, environmentId, {
          duringTurn: request !== undefined && (yield* isBusy(threadId)),
          ...(request === undefined ? {} : { request }),
        }),
      };
    }),

    cancel: Effect.fn("ThreadHandoff.cancel")(function* ({ threadId, turnItemId, handoffId }) {
      if (turnItemId !== undefined) {
        yield* recordRequest(yield* openCard(threadId, turnItemId), "declined");
        return { handoff: (yield* threadOf(threadId)).handoff ?? null };
      }
      const { handoff } = yield* threadOf(threadId);
      if (handoff?.state === "departing") {
        return yield* refused(
          handoff.confirmingImport === true
            ? `The thread was sent to ${handoff.label}, and only that machine knows whether it arrived. It goes on here if it did not.`
            : `The thread is already on its way to ${handoff.label}.`,
        );
      }
      if (
        (handoff?.state !== "pending" && handoff?.state !== "failed") ||
        (handoffId !== undefined && handoff.handoffId !== handoffId)
      ) {
        return yield* refused("This thread has no move to cancel.");
      }
      return { handoff: yield* setHandoff(threadId, handoff, null) };
    }),

    takeBack: Effect.fn("ThreadHandoff.takeBack")(function* ({ threadId, abandon }) {
      if (abandon === true) return yield* goOnHere(threadId);
      const { handoff } = yield* threadOf(threadId);
      if (handoff?.state !== "departed") return yield* refused("This thread did not move away.");
      yield* links
        .call(handoff.environmentId, (client) =>
          client.moves.giveBack({
            headers: {},
            params: { handoffId: ThreadMoveId.make(handoff.handoffId) },
          }),
        )
        .pipe(
          Effect.mapError(fromPeer),
          Effect.timeoutOrElse({
            duration: "60 seconds",
            orElse: () =>
              Effect.fail(
                new ThreadHandoffError({
                  reason: "unreachable",
                  message: `${handoff.label} does not answer.`,
                }),
              ),
          }),
        );
      const returning: Handoff<"departed"> = { ...handoff, returning: true };
      const now = (yield* threadOf(threadId)).handoff;
      // It can be back already.
      if (now?.state !== "departed" || now.handoffId !== handoff.handoffId) {
        return { handoff: now ?? null };
      }
      yield* setHandoff(threadId, now, returning).pipe(Effect.ignore);
      moved.set(threadId, returning);
      return { handoff: (yield* threadOf(threadId)).handoff ?? null };
    }),

    receiveFile: receiver.receiveFile,
    receiveImport: Effect.fn("ThreadHandoff.receiveImport")(function* (caller, input) {
      const result = yield* receiver.receiveImport(caller, input);
      moved.delete(result.threadId);
      return result;
    }),
    receiveStatus: Effect.fn("ThreadHandoff.receiveStatus")(function* (caller, handoffId) {
      const arrival = Option.getOrUndefined(yield* receiver.arrivedAs(caller, handoffId));
      if (arrival === undefined) return { threadId: null, progress: null, returning: false };
      const { threadId } = arrival;
      const shell = yield* arrivedShell(threadId);
      const state = shell?.handoff?.state;
      return {
        threadId,
        progress:
          shell === null || shell.deletedAt !== null ? "finished" : MoveReceiver.progressOf(shell),
        returning:
          shell?.handoff?.environmentId === caller.environmentId &&
          (state === "pending" || state === "departing"),
      };
    }),
    receiveGiveBack: Effect.fn("ThreadHandoff.receiveGiveBack")(function* (caller, handoffId) {
      const arrival = Option.getOrUndefined(yield* receiver.arrivedAs(caller, handoffId));
      const gone = new LinkRefusedError({
        gone: true,
        message:
          "The thread was deleted there. You can go on from the copy here, without what happened there.",
      });
      if (arrival === undefined) return yield* gone;
      const asRefusal = Effect.mapError(
        ({ message }: ThreadHandoffError) => new LinkRefusedError({ message }),
      );
      const shell = yield* arrivedShell(arrival.threadId);
      if (shell === null || shell.deletedAt !== null) return yield* gone;
      const thread = yield* threadOf(arrival.threadId).pipe(asRefusal);
      const { handoff } = thread;
      if (
        (handoff?.state === "pending" || handoff?.state === "departing") &&
        handoff.environmentId === caller.environmentId
      ) {
        return;
      }
      if (handoff?.state === "departed") {
        return yield* new LinkRefusedError({
          message: `The thread moved on to ${handoff.label}. Take it back there first.`,
        });
      }
      const duringTurn = yield* isBusy(thread.id).pipe(asRefusal);
      yield* begin(thread, caller.environmentId, { duringTurn }).pipe(asRefusal);
    }),
    runMoves,
  });
});

export const layer = Layer.effect(ThreadHandoff, make).pipe(Layer.provide(MoveReceiver.layer));
