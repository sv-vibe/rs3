import {
  CommandId,
  type EnvironmentId,
  EventId,
  MessageId,
  type ModelSelection,
  type OrchestrationV2AppThread,
  type OrchestrationV2DomainEvent,
  type OrchestrationV2ProviderThread,
  type ProjectId,
  type ProviderDriverKind,
  type ProviderInteractionMode,
  ProviderThreadId,
  type RunId,
  type RuntimeMode,
  type ThreadId,
  type ThreadMoveImport,
} from "@rs3/contracts";
import * as Context from "effect/Context";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";
import * as SqlClient from "effect/sql/SqlClient";

import * as EventSink from "./EventSink.ts";
import * as ImportedHistory from "./importedHistory.ts";
import * as ProjectionStore from "./ProjectionStore.ts";
import * as ThreadCommandExecutor from "./ThreadCommandExecutor.ts";
import * as ThreadManagement from "./ThreadManagementService.ts";

/** `unavailable`: the thread the import should go on in was deleted, or goes on by itself. */
export class ThreadImportError extends Schema.TaggedError<ThreadImportError>()(
  "ThreadImportError",
  {
    reason: Schema.Literals(["unavailable", "failed"]),
    message: Schema.String,
    cause: Schema.optional(Schema.Defect()),
  },
) {}

export interface ThreadImportInput extends Pick<
  ThreadMoveImport,
  | "title"
  | "titleRenamed"
  | "group"
  | "tags"
  | "toolOverrides"
  | "linkedPullRequest"
  | "pullRequests"
  | "issues"
> {
  /** Names this arrival, the same on every retry. Also the prefix of the message it starts with. */
  readonly key: string;
  /** A new thread, or the old copy that goes on when `returns` is set. */
  readonly threadId: ThreadId;
  readonly returns: boolean;
  readonly projectId: ProjectId;
  readonly modelSelection: ModelSelection;
  readonly runtimeMode: RuntimeMode;
  readonly interactionMode: ProviderInteractionMode;
  readonly worktreePath: string | null;
  readonly branch: OrchestrationV2AppThread["branch"];
  /** An old copy that goes on gets only those it does not have. */
  readonly messages: ReadonlyArray<ImportedHistory.ImportedHistoryMessage>;
  /** The provider's session with the whole conversation, which is ready on this machine. */
  readonly nativeSession: {
    readonly driver: ProviderDriverKind;
    readonly nativeId: string;
  } | null;
  /** What the user should know about the move, such as something that could not come along. */
  readonly notice: string | null;
}

/**
 * Puts a thread of another node into this one's store. Its messages belong to no run and it is
 * marked imported, so without the provider's session the first run gets them as context. Every id
 * derives from `key` and the message, so a repeated import changes nothing.
 */
export class ThreadImportService extends Context.Service<
  ThreadImportService,
  {
    /** Whether an earlier try already wrote the thread. */
    readonly hasArrived: (key: string) => Effect.Effect<boolean, ThreadImportError>;
    readonly importThread: (input: ThreadImportInput) => Effect.Effect<void, ThreadImportError>;
    /** Starts the agent once; a retry replays the same command. Null when it could not start. */
    readonly startContinuation: (input: {
      readonly key: string;
      readonly threadId: ThreadId;
      readonly source: {
        readonly environmentId: EnvironmentId;
        readonly environmentLabel: string;
        readonly threadId: ThreadId;
      };
      readonly text: string;
    }) => Effect.Effect<RunId | null>;
  }
>()("rs3/orchestration-v2/ThreadImportService") {}

const make = Effect.gen(function* () {
  const sink = yield* EventSink.EventSinkV2;
  const threads = yield* ThreadManagement.ThreadManagementService;
  const projections = yield* ProjectionStore.ProjectionStoreV2;
  const commands = yield* ThreadCommandExecutor.ThreadCommandExecutor;
  const sql = yield* SqlClient.SqlClient;

  const failed = (cause: unknown) =>
    new ThreadImportError({
      reason: "failed",
      message: "The thread could not be saved there. That node's log has the details.",
      cause,
    });
  const threadEventId = (key: string) =>
    EventId.make(`${ImportedHistory.MOVED_ITEM_PREFIX}${key}:thread`);

  const hasArrived: ThreadImportService["Service"]["hasArrived"] = Effect.fn(
    "ThreadImportService.hasArrived",
  )((key) =>
    sql`SELECT 1 FROM orchestration_events WHERE event_id = ${threadEventId(key)}`.pipe(
      Effect.map((rows) => rows.length > 0),
      Effect.mapError(failed),
    ),
  );

  const providerThreadFor = (
    input: ThreadImportInput,
    session: NonNullable<ThreadImportInput["nativeSession"]>,
    current: OrchestrationV2ProviderThread | undefined,
    now: DateTime.Utc,
  ): OrchestrationV2ProviderThread => {
    const { driver } = session;
    const fresh = {
      driver,
      providerInstanceId: input.modelSelection.instanceId,
      providerSessionId: null,
      nativeThreadRef: { driver, nativeId: session.nativeId, strength: "strong" as const },
      nativeConversationHeadRef: null,
      status: "not_loaded" as const,
      contextUsage: null,
      pendingBackgroundTasks: [],
      updatedAt: now,
    };
    return current === undefined
      ? {
          ...fresh,
          // Not derived from the native id alone: an old copy or a deleted thread can hold that one.
          id: ProviderThreadId.make(`provider-thread:moved:${input.threadId}:${input.key}`),
          appThreadId: input.threadId,
          ownerNodeId: null,
          firstRunOrdinal: null,
          lastRunOrdinal: null,
          handoffIds: [],
          forkedFrom: null,
          createdAt: now,
        }
      : { ...current, ...fresh };
  };

  const importThread: ThreadImportService["Service"]["importThread"] = Effect.fn(
    "ThreadImportService.importThread",
  )(function* (input) {
    const { threadId, key } = input;
    yield* commands.withLock(
      threadId,
      Effect.gen(function* () {
        if (yield* hasArrived(key)) return;
        const now = yield* DateTime.now;
        const existing = yield* projections.findThread(threadId).pipe(Effect.mapError(failed));
        if (
          input.returns
            ? existing === null ||
              existing.deletedAt !== null ||
              existing.handoff?.state !== "departed"
            : existing !== null
        ) {
          return yield* new ThreadImportError({
            reason: "unavailable",
            message: "The copy of this thread there was deleted, or goes on by itself.",
          });
        }
        const records =
          existing === null
            ? undefined
            : yield* projections
                .getThreadRecords(threadId, ["providerThreads"])
                .pipe(Effect.mapError(failed));
        const active = records?.providerThreads.find(
          ({ id }) => id === existing?.activeProviderThreadId,
        );
        const providerThread =
          input.nativeSession === null
            ? undefined
            : providerThreadFor(
                input,
                input.nativeSession,
                active?.providerInstanceId === input.modelSelection.instanceId ? active : undefined,
                now,
              );
        const settings = {
          projectId: input.projectId,
          title: input.title,
          ...(input.titleRenamed === undefined ? {} : { titleRenamed: input.titleRenamed }),
          providerInstanceId: input.modelSelection.instanceId,
          modelSelection: input.modelSelection,
          runtimeMode: input.runtimeMode,
          interactionMode: input.interactionMode,
          branch: input.branch,
          worktreePath: input.worktreePath,
          linkedPullRequest: input.linkedPullRequest ?? null,
          ...(input.pullRequests === undefined ? {} : { pullRequests: input.pullRequests }),
          ...(input.issues === undefined ? {} : { issues: input.issues }),
          ...(input.toolOverrides === undefined ? {} : { toolOverrides: input.toolOverrides }),
          group: input.group ?? null,
          tags: input.tags ?? [],
          activeProviderThreadId: providerThread?.id ?? existing?.activeProviderThreadId ?? null,
          updatedAt: now,
          archivedAt: null,
          settledOverride: null,
          settledAt: null,
        } satisfies Partial<OrchestrationV2AppThread>;
        const eventBase = {
          id: threadEventId(key),
          threadId,
          providerInstanceId: input.modelSelection.instanceId,
          occurredAt: now,
        };
        const threadEvent = (): OrchestrationV2DomainEvent => {
          if (existing !== null) {
            const { handoff: _handoff, ...rest } = existing;
            return {
              ...eventBase,
              type: "thread.metadata-updated",
              payload: { ...rest, ...settings },
            };
          }
          return {
            ...eventBase,
            type: "thread.created",
            payload: {
              createdBy: "user",
              creationSource: "server",
              id: threadId,
              ...settings,
              branchPullRequest: null,
              historyOrigin: "v1_import",
              lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: threadId },
              forkedFrom: null,
              createdAt: now,
              unsettledAt: null,
              snoozedUntil: null,
              snoozedAt: null,
              pinnedAt: null,
              pinOrderKey: null,
              activeOrderKey: null,
              lastVisitedAt: null,
              deletedAt: null,
            },
          };
        };
        const items = [
          ...input.messages.flatMap((message, index) =>
            ImportedHistory.importedMessageEvents({ threadId, ordinal: index + 1, message }),
          ),
          ...(input.notice === null
            ? []
            : [
                ImportedHistory.importNoticeEvent({
                  threadId,
                  key,
                  ordinal: input.messages.length + 1,
                  message: input.notice,
                  at: now,
                }),
              ]),
          ...(providerThread === undefined
            ? []
            : [
                {
                  id: EventId.make(`${ImportedHistory.MOVED_ITEM_PREFIX}${key}:provider-thread`),
                  type: "provider-thread.updated" as const,
                  threadId,
                  driver: providerThread.driver,
                  providerInstanceId: providerThread.providerInstanceId,
                  occurredAt: now,
                  payload: providerThread,
                },
              ]),
        ];
        yield* sink
          .write({
            // An old copy opens last, a new thread has to be there first.
            events: existing === null ? [threadEvent(), ...items] : [...items, threadEvent()],
          })
          .pipe(Effect.mapError(failed));
      }),
    );
  });

  const startContinuation: ThreadImportService["Service"]["startContinuation"] = Effect.fn(
    "ThreadImportService.startContinuation",
  )(function* ({ key, threadId, source, text }) {
    // Clients draw a message with this id as the line where the thread moved.
    const messageId = MessageId.make(`${key}:continue`);
    return yield* Effect.gen(function* () {
      const { thread } = yield* threads.getThreadRecords(threadId, []);
      yield* threads.dispatch({
        type: "message.dispatch",
        commandId: CommandId.make(`command:${key}:continue`),
        threadId,
        messageId,
        linkedSender: { ...source, title: thread.title },
        text,
        attachments: [],
        modelSelection: thread.modelSelection,
        dispatchMode: { type: "start_immediately" },
        createdBy: "system",
        creationSource: "server",
      });
      const { runs } = yield* threads.getThreadRecords(threadId, ["runs"]);
      return runs.find((run) => run.userMessageId === messageId)?.id ?? null;
    }).pipe(
      // The thread is there. It arrived even if its first run could not start.
      Effect.catch((cause) =>
        Effect.logWarning("A moved thread did not go on by itself", { threadId, cause }).pipe(
          Effect.as(null),
        ),
      ),
    );
  });

  return ThreadImportService.of({ hasArrived, importThread, startContinuation });
});

export const layer = Layer.effect(ThreadImportService, make);
