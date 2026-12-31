import {
  type ChatAttachment,
  EnvironmentId,
  isRuntimeModeAbove,
  type LinkCaller,
  LinkFailedError,
  LinkRefusedError,
  type OrchestrationV2ThreadHandoffProgress,
  type OrchestrationV2ThreadShell,
  PROVIDER_SEND_TURN_MAX_INPUT_CHARS,
  type RunId,
  RuntimeMode,
  ThreadId,
  type ThreadMoveFileName,
  type ThreadMoveId,
  type ThreadMoveImport,
  type ThreadMoveImportResult,
  type ThreadMoveMessage,
} from "@rs3/contracts";
import * as KeyedLock from "@rs3/shared/KeyedLock";
import * as Context from "effect/Context";
import * as Digest from "effect/crypto/Digest";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Hex from "effect/encoding/Hex";
import * as Fiber from "effect/Fiber";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Path from "effect/Path";
import * as Schema from "effect/Schema";
import * as Scope from "effect/Scope";
import * as SqlClient from "effect/sql/SqlClient";
import * as Stream from "effect/Stream";

import {
  attachmentRelativePath,
  createDeterministicAttachmentId,
  parseAttachmentFileExtension,
} from "../../attachmentStore.ts";
import * as ServerConfig from "../../config.ts";
import * as ServerEnvironment from "../../environment/ServerEnvironment.ts";
import { writtenMessageId } from "../../orchestration-v2/importedHistory.ts";
import * as ProjectionStore from "../../orchestration-v2/ProjectionStore.ts";
import * as ProviderAdapterRegistry from "../../orchestration-v2/ProviderAdapterRegistry.ts";
import * as ThreadImportService from "../../orchestration-v2/ThreadImportService.ts";
import * as ThreadManagement from "../../orchestration-v2/ThreadManagementService.ts";
import * as ProjectService from "../../project/ProjectService.ts";
import { withoutParentSpan } from "../../serverActivation.ts";
import * as ServerSettings from "../../serverSettings.ts";
import { makeMoveFiles } from "./moveFiles.ts";
import * as WorktreeMove from "./WorktreeMove.ts";

const Copies = Schema.Array(Schema.Struct({ environmentId: EnvironmentId, threadId: ThreadId }));
const Row = Schema.Struct({
  source_environment_id: EnvironmentId,
  handoff_id: Schema.String,
  thread_id: ThreadId,
  state: Schema.Literals(["receiving", "arrived"]),
  session_imported: Schema.Number,
  copies_json: Schema.fromJsonString(Copies),
  sent_runtime_mode: RuntimeMode,
  runtime_mode: RuntimeMode,
});
const decodeRows = Schema.decodeUnknownEffect(Schema.Array(Row));
const encodeCopies = Schema.encodeEffect(Schema.fromJsonString(Copies));

/** A thread that came from another node, as this one remembers it. */
export interface Arrival {
  readonly threadId: ThreadId;
  /** Where it was before, oldest first; the last one is where it came from. */
  readonly copies: typeof Copies.Type;
  /** The mode it had there, and the one this node's policy allowed. */
  readonly sentRuntimeMode: RuntimeMode;
  readonly runtimeMode: RuntimeMode;
}

/**
 * The receiving side of a move. A move is known by its sender and id, and each of its steps can be
 * repeated: the sender asks again until it hears whether the thread arrived, also after either node
 * restarted. An answer that is no success says that nothing of the thread stayed here.
 */
export class MoveReceiver extends Context.Service<
  MoveReceiver,
  {
    readonly receiveFile: (
      caller: LinkCaller["Service"],
      file: { readonly handoffId: ThreadMoveId; readonly name: ThreadMoveFileName },
      bytes: Stream.Stream<Uint8Array, unknown>,
    ) => Effect.Effect<void, LinkRefusedError | LinkFailedError>;
    readonly receiveImport: (
      caller: LinkCaller["Service"],
      input: ThreadMoveImport,
    ) => Effect.Effect<ThreadMoveImportResult, LinkRefusedError | LinkFailedError>;
    /** The thread a move from `caller` became, when it arrived. */
    readonly arrivedAs: (
      caller: LinkCaller["Service"],
      handoffId: ThreadMoveId,
    ) => Effect.Effect<Option.Option<Arrival>, LinkFailedError>;
    /** How a thread here came to this node last, when it came from another one. */
    readonly arrivalOf: (
      threadId: ThreadId,
    ) => Effect.Effect<Option.Option<Arrival>, LinkFailedError>;
    readonly sweepFiles: Effect.Effect<void>;
  }
>()("rs3/peer/handoff/MoveReceiver") {}

class FileBrokeOffError extends Schema.TaggedError<FileBrokeOffError>()("FileBrokeOffError", {
  cause: Schema.Defect(),
}) {}

/** What the old copy shows of the thread here. */
export const progressOf = (
  thread: OrchestrationV2ThreadShell,
): OrchestrationV2ThreadHandoffProgress => {
  if (thread.handoff?.state === "departed") return thread.handoff.progress ?? "running";
  if (thread.pendingRuntimeRequest !== null) return "waiting_for_user";
  if (thread.activeRunId !== null || thread.handoffBlocked === true) return "running";
  return (thread.pendingBackgroundTasks?.length ?? 0) > 0 ? "running" : "finished";
};

const MISSED_HISTORY_MAX_CHARS = 60_000;

/** The newest messages that fit, for an agent whose own session does not have them. */
const asText = (messages: ReadonlyArray<ThreadMoveMessage>) => {
  const lines: Array<string> = [];
  let left = MISSED_HISTORY_MAX_CHARS;
  for (const { role, text } of messages.toReversed()) {
    const line = `${role === "user" ? "User" : "You"}: ${text}`;
    if (line.length > left) {
      lines.push(left > 200 ? `${line.slice(0, left)} […]` : "[earlier messages left out]");
      break;
    }
    left -= line.length;
    lines.push(line);
  }
  return lines.toReversed().join("\n\n");
};

const make = Effect.gen(function* () {
  const scope = yield* Scope.Scope;
  const sql = yield* SqlClient.SqlClient;
  const digest = yield* Digest.Digest;
  const fileSystem = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const { attachmentsDir } = yield* ServerConfig.ServerConfig;
  const { managedPolicy } = yield* ServerSettings.ServerSettingsService;
  const environment = yield* ServerEnvironment.ServerEnvironment;
  const threads = yield* ThreadManagement.ThreadManagementService;
  const projections = yield* ProjectionStore.ProjectionStoreV2;
  const projects = yield* ProjectService.ProjectService;
  const imports = yield* ThreadImportService.ThreadImportService;
  const adapters = yield* ProviderAdapterRegistry.ProviderAdapterRegistryV2;
  const worktrees = yield* WorktreeMove.WorktreeMove;
  const files = yield* makeMoveFiles;
  const moves = yield* KeyedLock.make<string>();
  const ownId = yield* environment.getEnvironmentId;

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
  const refuse = (message: string) => new LinkRefusedError({ message });
  const toArrival = (row: typeof Row.Type): Arrival => ({
    threadId: row.thread_id,
    copies: row.copies_json,
    sentRuntimeMode: row.sent_runtime_mode,
    runtimeMode: row.runtime_mode,
  });
  const readRow = (caller: LinkCaller["Service"], handoffId: ThreadMoveId) =>
    sql`SELECT * FROM thread_moves
      WHERE source_environment_id = ${caller.environmentId} AND handoff_id = ${handoffId}`.pipe(
      Effect.flatMap(decodeRows),
      Effect.map((rows) => Option.fromUndefinedOr(rows[0])),
      orFail("This node could not read which threads moved here."),
    );

  /** Names a move here, and the thread it becomes when no old copy goes on. */
  const keyOf = (caller: LinkCaller["Service"], handoffId: ThreadMoveId) =>
    digest
      .digest(Digest.sha256, new TextEncoder().encode(`${caller.environmentId}\n${handoffId}`))
      .pipe(
        Effect.map((hash) => `thread:import:${Hex.encode(hash).slice(0, 32)}`),
        Effect.orDie,
      );

  /** Notes that a move is on its way, with the thread it goes to, before anything is changed. */
  const expect = Effect.fnUntraced(function* (
    caller: LinkCaller["Service"],
    input: ThreadMoveImport,
    key: string,
  ) {
    let threadId = ThreadId.make(key);
    for (const copy of input.copies) {
      if (copy.environmentId !== ownId) continue;
      const old = yield* projections.findThread(copy.threadId);
      if (old !== null && old.deletedAt === null && old.handoff?.state === "departed") {
        threadId = old.id;
      }
    }
    const ceiling = managedPolicy?.limits?.maxRuntimeMode;
    const mode = isRuntimeModeAbove(input.runtimeMode, ceiling)
      ? (ceiling ?? input.runtimeMode)
      : input.runtimeMode;
    const arrivedAt = DateTime.formatIso(yield* DateTime.now);
    yield* sql`INSERT INTO thread_moves (source_environment_id, handoff_id, thread_id, state,
        copies_json, sent_runtime_mode, runtime_mode, arrived_at)
      VALUES (${caller.environmentId}, ${input.handoffId}, ${threadId}, 'receiving',
        ${yield* encodeCopies([...input.copies, input.source])}, ${input.runtimeMode}, ${mode},
        ${arrivedAt})`;
    return yield* readRow(caller, input.handoffId).pipe(Effect.flatMap(Effect.fromOption));
  }, orFail("This node could not note down the thread that moves here."));

  const checkFile = Effect.fnUntraced(function* (
    folder: string,
    sent: ThreadMoveImport["attachments"][number],
  ) {
    const file = path.join(folder, sent.name);
    const found = yield* files
      .describe(file)
      .pipe(Effect.mapError(() => refuse("A file of the thread did not arrive. Move it again.")));
    if (found.byteLength !== sent.byteLength || found.sha256 !== sent.sha256) {
      return yield* refuse("A file of the thread arrived damaged. Move it again.");
    }
    return file;
  });

  /** Puts the files of the messages in this node's store, under names of the thread here. */
  const takeAttachments = Effect.fnUntraced(function* (
    input: ThreadMoveImport,
    threadId: ThreadId,
    messages: ReadonlyArray<ThreadMoveMessage>,
    folder: string,
  ) {
    const stored: Array<string> = [];
    const taken = yield* Effect.forEach(messages, (message) =>
      Effect.forEach(message.attachments ?? [], (attachment) =>
        Effect.gen(function* () {
          const sent = input.attachments.find(({ name }) => name === attachment.id);
          const extension = parseAttachmentFileExtension(attachment.id);
          const id = createDeterministicAttachmentId(
            threadId,
            `${input.handoffId}:${attachment.id}`,
          );
          if (sent === undefined || id === null) return [];
          const own: ChatAttachment = {
            ...attachment,
            id: extension === null ? id : `${id}-${extension}`,
          };
          const name = attachmentRelativePath(own);
          if (name === null) return [];
          const file = yield* checkFile(folder, sent);
          const target = path.join(attachmentsDir, name);
          stored.push(target);
          yield* fileSystem
            .copyFile(file, target)
            .pipe(orFail("This node could not save the thread's attachments."));
          return [own];
        }),
      ).pipe(Effect.map((attachments) => ({ ...message, attachments: attachments.flat() }))),
    );
    return { messages: taken, stored };
  });

  const nativeSessionIsTaken = (nativeId: string, threadId: ThreadId) =>
    sql`SELECT 1 FROM orchestration_v2_projection_provider_threads p
      JOIN orchestration_v2_projection_threads t ON t.thread_id = p.thread_id
      WHERE t.deleted_at IS NULL AND t.thread_id <> ${threadId}
        AND json_extract(p.payload_json, '$.nativeThreadRef.nativeId') = ${nativeId}
        AND json_extract(t.payload_json, '$.handoff.state') IS NOT 'departed'
      LIMIT 1`.pipe(Effect.map((rows) => rows.length > 0));

  /** Null, or why the agent has to go on from text. */
  const takeSession = Effect.fnUntraced(function* (
    input: ThreadMoveImport,
    threadId: ThreadId,
    cwd: string,
    folder: string,
  ) {
    const { session } = input;
    if (session === null) return input.sessionProblem;
    return yield* Effect.gen(function* () {
      const adapter = yield* adapters.get(input.modelSelection.instanceId);
      if (adapter.driver !== session.driver || adapter.sessionTransfer === undefined) {
        return "The agent's program here cannot take it.";
      }
      if (yield* nativeSessionIsTaken(session.nativeSessionId, threadId)) {
        return "Another thread here goes on in it.";
      }
      const file = yield* checkFile(folder, session.file);
      yield* adapter.sessionTransfer.importSession({
        nativeThreadId: session.nativeSessionId,
        cwd,
        session: fileSystem.stream(file).pipe(Stream.decodeText),
      });
      return null;
    }).pipe(
      Effect.catch((error) =>
        Effect.as(
          Effect.logWarning("The session of a moved thread was not imported", { cause: error }),
          error instanceof Error ? error.message : "It could not be read.",
        ),
      ),
    );
  });

  const importOnce = Effect.fn("MoveReceiver.importOnce")(function* (
    caller: LinkCaller["Service"],
    input: ThreadMoveImport,
  ) {
    if (input.source.environmentId !== caller.environmentId) {
      return yield* refuse("Only the node a thread is on can move it.");
    }
    const key = yield* keyOf(caller, input.handoffId);
    const row = Option.getOrUndefined(yield* readRow(caller, input.handoffId));
    const { thread_id: threadId, runtime_mode: runtimeMode } =
      row ?? (yield* expect(caller, input, key));
    const returns = threadId !== key;
    const folder = files.folderOf(input.handoffId, caller.environmentId);
    const forget = sql`DELETE FROM thread_moves
      WHERE source_environment_id = ${caller.environmentId} AND handoff_id = ${input.handoffId}`;
    const answer = (created: boolean, runId: RunId | null, sessionImported: boolean) => ({
      threadId,
      projectId: input.projectId,
      created,
      runId,
      sessionImported,
    });
    const goOn = (text: string) =>
      imports.startContinuation({
        key,
        threadId,
        source: { ...input.source, environmentLabel: caller.label },
        text,
      });
    if (
      row?.state === "arrived" ||
      (yield* imports.hasArrived(key).pipe(orFail("This node could not read its threads.")))
    ) {
      // The reply was lost, or this node stopped right after it saved the thread.
      yield* files.remove(folder);
      yield* sql`UPDATE thread_moves SET state = 'arrived'
        WHERE source_environment_id = ${caller.environmentId} AND handoff_id = ${input.handoffId}`.pipe(
        orFail("This node could not note down the thread that moved here."),
      );
      const imported = row?.session_imported === 1;
      return answer(false, yield* goOn(input.continuationPrompt), imported);
    }

    const { workspace } = input;
    const undo: Array<Effect.Effect<void>> = [];
    return yield* Effect.gen(function* () {
      const ownLabel = (yield* environment.getDescriptor).label;
      const project = yield* projects
        .getById(input.projectId)
        .pipe(orFail("This node could not read its projects."));
      if (Option.isNone(project)) {
        return yield* refuse(`${ownLabel} no longer has this project.`);
      }
      const { instanceId } = input.modelSelection;
      const enabled = yield* threads
        .isProviderInstanceEnabledForProject({ projectId: input.projectId, instanceId })
        .pipe(orFail("This node could not read its settings."));
      if (!enabled || Option.isNone(yield* Effect.option(adapters.get(instanceId)))) {
        return yield* refuse(
          `The agent "${instanceId}" is not set up or switched off on ${ownLabel}. Pick another one, or set it up there.`,
        );
      }

      const asRefusal = Effect.mapError((error: WorktreeMove.WorktreeMoveError) =>
        refuse(error.message),
      );
      const place = { projectId: input.projectId, sourceLabel: caller.label };
      let worktreePath: string | null = null;
      if (workspace.type === "same-worktree") {
        // Needs no undo here: the old node takes it back when it hears that the thread is not here.
        yield* worktrees.adopt({ ...place, handoffId: input.handoffId, workspace }).pipe(asRefusal);
        worktreePath = workspace.path;
      } else if (workspace.type === "restored-worktree") {
        const { handoffId } = input;
        undo.push(
          worktrees
            .release({ handoffId, projectId: input.projectId, workspace })
            .pipe(Effect.ignore({ log: true })),
        );
        const restored = yield* (
          returns
            ? worktrees.comeBack({ ...place, threadId, handoffId, workspace })
            : worktrees.restore({ ...place, handoffId, workspace })
        ).pipe(asRefusal);
        worktreePath = restored.path;
      }
      const cwd = worktreePath ?? project.value.workspaceRoot;

      const known = returns
        ? new Set(
            (yield* projections
              .getThreadRecords(threadId, ["messages"])
              .pipe(orFail("This node could not read its copy of the thread."))).messages.map(
              ({ id }) => writtenMessageId(threadId, id),
            ),
          )
        : new Set();
      const missing = input.messages.filter(({ id }) => !known.has(id));
      const history = yield* takeAttachments(input, threadId, missing, folder);
      undo.push(
        Effect.forEach(history.stored, (file) => fileSystem.remove(file, { force: true }), {
          discard: true,
        }).pipe(Effect.ignore),
      );

      const withoutSession = yield* takeSession(input, threadId, cwd, folder);
      const nativeSession =
        withoutSession === null && input.session !== null
          ? { driver: input.session.driver, nativeId: input.session.nativeSessionId }
          : null;
      const notices = [
        ...(withoutSession === null
          ? []
          : [
              `The agent's own session did not come along: ${withoutSession.replace(/\.?$/, ".")} It goes on from the messages as text and does not see the results of its earlier tool calls.`,
            ]),
        ...(input.omittedMessages > 0
          ? [
              `${input.omittedMessages} earlier messages were too many to move. The copy on ${caller.label} still has them.`,
            ]
          : []),
        ...(runtimeMode === input.runtimeMode
          ? []
          : [
              `The policy of ${ownLabel} does not allow the thread's mode, so it runs in ${runtimeMode}.`,
            ]),
      ];
      yield* imports
        .importThread({
          key,
          threadId,
          returns,
          projectId: input.projectId,
          title: input.title,
          ...(input.titleRenamed === undefined ? {} : { titleRenamed: input.titleRenamed }),
          ...(input.group === undefined ? {} : { group: input.group }),
          ...(input.tags === undefined ? {} : { tags: input.tags }),
          ...(input.toolOverrides === undefined ? {} : { toolOverrides: input.toolOverrides }),
          ...(input.linkedPullRequest === undefined
            ? {}
            : { linkedPullRequest: input.linkedPullRequest }),
          ...(input.pullRequests === undefined ? {} : { pullRequests: input.pullRequests }),
          ...(input.issues === undefined ? {} : { issues: input.issues }),
          modelSelection: input.modelSelection,
          runtimeMode,
          interactionMode: input.interactionMode,
          worktreePath,
          branch: workspace.type === "project" ? null : workspace.branch,
          messages: history.messages.map((message) => ({
            id: message.id,
            role: message.role,
            text: message.text,
            attachments: message.attachments,
            createdAt: DateTime.makeUnsafe(message.createdAt),
          })),
          nativeSession,
          notice: notices.length === 0 ? null : notices.join("\n\n"),
        })
        .pipe(
          Effect.mapError((error) =>
            error.reason === "unavailable"
              ? refuse(error.message)
              : new LinkFailedError({ message: error.message }),
          ),
          // From here on the thread is here, whatever happens.
          Effect.tap(() => Effect.sync(() => void (undo.length = 0))),
          Effect.uninterruptible,
        );
      yield* sql`UPDATE thread_moves
        SET state = 'arrived', session_imported = ${nativeSession === null ? 0 : 1}
        WHERE source_environment_id = ${caller.environmentId} AND handoff_id = ${input.handoffId}`.pipe(
        Effect.ignore({ log: true }),
      );
      const facts = [
        `[rs3: this thread moved from ${caller.label} to ${ownLabel}, where you run now.]`,
        cwd === input.cwd
          ? `Your folder is still ${cwd}.`
          : `Your folder is now ${cwd}. It was ${input.cwd} on ${caller.label}, which paths in the conversation so far name.`,
        ...(workspace.type === "restored-worktree"
          ? [
              "It has the same commits, staged changes, edits and new files. Files that Git ignores, such as installed packages and build output, may be missing.",
            ]
          : []),
        `Processes, ports and files outside of it stayed on ${caller.label}.`,
        ...(returns && nativeSession === null && missing.length > 0
          ? [
              `Your session does not have what happened on ${caller.label}. These are the messages from there:\n\n${asText(missing)}\n\n[End of the messages from ${caller.label}]`,
            ]
          : []),
      ].join("\n");
      const text = `${facts}\n\n${input.continuationPrompt}`.slice(
        0,
        PROVIDER_SEND_TURN_MAX_INPUT_CHARS,
      );
      const runId = yield* goOn(text);
      yield* files.remove(folder);
      return answer(true, runId, nativeSession !== null);
    }).pipe(
      Effect.onError(() =>
        Effect.suspend(() =>
          undo.length === 0
            ? Effect.void
            : Effect.forEach(undo.toReversed(), (step) => step, { discard: true }),
        ),
      ),
      Effect.tapError(() => Effect.andThen(Effect.ignore(forget), files.remove(folder))),
    );
  });

  return MoveReceiver.of({
    receiveFile: Effect.fn("MoveReceiver.receiveFile")(function* (caller, file, bytes) {
      const notSaved = orFail("This node could not save a file of the thread.");
      const write = files.write(
        files.folderOf(file.handoffId, caller.environmentId),
        file.name,
        bytes.pipe(Stream.mapError((cause) => new FileBrokeOffError({ cause }))),
      );
      // Under the move's lock: a sender that lost the reply sends the files again.
      yield* moves.withLock(`${caller.environmentId}\n${file.handoffId}`, write).pipe(
        Effect.catchTags({
          FileBrokeOffError: (error) => notSaved(Effect.fail(error)),
          PlatformError: (error) => notSaved(Effect.fail(error)),
          MoveFileTooLargeError: ({ message }) => Effect.fail(refuse(message)),
        }),
      );
    }),
    receiveImport: Effect.fn("MoveReceiver.receiveImport")(function* (caller, input) {
      // Goes on when the caller stops waiting: it asks again, and gets the outcome then.
      const fiber = yield* moves
        .withLock(`${caller.environmentId}\n${input.handoffId}`, importOnce(caller, input))
        .pipe(withoutParentSpan, Effect.forkIn(scope));
      return yield* Fiber.join(fiber);
    }),
    arrivedAs: Effect.fn("MoveReceiver.arrivedAs")((caller, handoffId) =>
      readRow(caller, handoffId).pipe(
        Effect.map(Option.filter((row) => row.state === "arrived")),
        Effect.map(Option.map(toArrival)),
      ),
    ),
    arrivalOf: Effect.fn("MoveReceiver.arrivalOf")((threadId) =>
      sql`SELECT * FROM thread_moves WHERE thread_id = ${threadId} AND state = 'arrived'
        ORDER BY arrived_at DESC LIMIT 1`.pipe(
        Effect.flatMap(decodeRows),
        Effect.map((rows) => Option.map(Option.fromUndefinedOr(rows[0]), toArrival)),
        orFail("This node could not read where the thread came from."),
      ),
    ),
    sweepFiles: files.sweep,
  });
});

export const layer = Layer.effect(MoveReceiver, make);
