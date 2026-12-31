import * as Schema from "effect/Schema";

import { ThreadToolOverrides } from "./agentTools.ts";
import {
  EnvironmentId,
  GitRefName,
  IsoDateTime,
  MessageId,
  NonBlankString,
  NonNegativeInt,
  ProjectId,
  RunId,
  ThreadId,
  TrimmedNonEmptyString,
  TurnItemId,
} from "./baseSchemas.ts";
import { ChatAttachment } from "./chatAttachment.ts";
import { ThreadIssueLink } from "./issue.ts";
import { ModelSelection } from "./modelSelection.ts";
import {
  OrchestrationV2ThreadHandoff,
  OrchestrationV2ThreadHandoffProgress,
  ThreadGroup,
} from "./orchestrationV2.ts";
import { ProviderDriverKind } from "./providerInstance.ts";
import { ProviderInteractionMode, RuntimeMode } from "./providerPolicy.ts";
import { ThreadLinkedPullRequest, ThreadPullRequestLink } from "./threadPullRequest.ts";

/**
 * Moving a thread to another node failed or was refused. The message says why and what to do;
 * the move itself, when one started, records it too.
 */
export class ThreadHandoffError extends Schema.TaggedError<ThreadHandoffError>()(
  "ThreadHandoffError",
  {
    reason: Schema.Literals(["not_found", "refused", "unreachable", "failed"]),
    message: Schema.String,
    cause: Schema.optionalKey(Schema.Defect()),
  },
) {}

/** A node the thread can go to, or why it cannot. Its load comes from `nodeLoads.read`. */
export const ThreadHandoffOption = Schema.Struct({
  environmentId: EnvironmentId,
  label: Schema.String,
  /** This thread's project there. */
  projectId: Schema.NullOr(ProjectId),
  /** Why the thread cannot go there now, or null when it can. */
  reason: Schema.NullOr(Schema.String),
});
export type ThreadHandoffOption = typeof ThreadHandoffOption.Type;

export const ThreadHandoffOptionsInput = Schema.Struct({ threadId: ThreadId });
export type ThreadHandoffOptionsInput = typeof ThreadHandoffOptionsInput.Type;

export const ThreadHandoffOptions = Schema.Struct({
  /** Why the thread can go nowhere now, such as a running background shell. */
  blocked: Schema.NullOr(Schema.String),
  options: Schema.Array(ThreadHandoffOption),
});
export type ThreadHandoffOptions = typeof ThreadHandoffOptions.Type;

export const ThreadHandoffStartInput = Schema.Struct({
  threadId: ThreadId,
  environmentId: EnvironmentId,
  /** The agent's request this accepts, when the move answers one. */
  turnItemId: Schema.optional(TurnItemId),
});
export type ThreadHandoffStartInput = typeof ThreadHandoffStartInput.Type;

/**
 * With `turnItemId` it declines that request; without, it cancels a move waiting on its turn or
 * clears a failed one. `handoffId` limits it to that move, so a stale dismiss can't end a newer one.
 */
export const ThreadHandoffCancelInput = Schema.Struct({
  threadId: ThreadId,
  turnItemId: Schema.optional(TurnItemId),
  handoffId: Schema.optional(TrimmedNonEmptyString),
});
export type ThreadHandoffCancelInput = typeof ThreadHandoffCancelInput.Type;

export const ThreadHandoffTakeBackInput = Schema.Struct({
  /** The old copy, here. */
  threadId: ThreadId,
  /**
   * Go on from the old copy as it is, without what happened there. For a node that is gone; the
   * copy there, if it comes back, is not stopped by this. Also ends a move that waits to hear
   * whether the thread arrived (`confirmingImport`).
   */
  abandon: Schema.optionalKey(Schema.Literal(true)),
});
export type ThreadHandoffTakeBackInput = typeof ThreadHandoffTakeBackInput.Type;

/** What the RPCs that start or undo a move answer: where the move stands, or null for none. */
export const ThreadHandoffStateResult = Schema.Struct({
  handoff: Schema.NullOr(OrchestrationV2ThreadHandoff),
});
export type ThreadHandoffStateResult = typeof ThreadHandoffStateResult.Type;

/** Names one move on both nodes: the `handoffId` of the old copy. */
export const ThreadMoveId = TrimmedNonEmptyString.check(
  Schema.isMaxLength(128),
  Schema.isPattern(/^[A-Za-z0-9-]+$/),
);
export type ThreadMoveId = typeof ThreadMoveId.Type;

/** `session`, or an attachment's id. */
export const ThreadMoveFileName = TrimmedNonEmptyString.check(
  Schema.isMaxLength(256),
  Schema.isPattern(/^[A-Za-z0-9][A-Za-z0-9._-]*$/),
);
export type ThreadMoveFileName = typeof ThreadMoveFileName.Type;

const ThreadMoveFile = Schema.Struct({
  name: ThreadMoveFileName,
  byteLength: NonNegativeInt,
  sha256: Schema.String.check(Schema.isPattern(/^[a-f0-9]{64}$/)),
});

export const ThreadMoveMessage = Schema.Struct({
  /** The id it had where it was written, so a node that already has it does not take it twice. */
  id: MessageId,
  role: Schema.Literals(["user", "assistant"]),
  text: Schema.String,
  attachments: Schema.optionalKey(Schema.Array(ChatAttachment)),
  createdAt: IsoDateTime,
});
export type ThreadMoveMessage = typeof ThreadMoveMessage.Type;

/** Where the thread works after the move. */
export const ThreadMoveWorkspace = Schema.Union([
  /** The project folder itself. */
  Schema.Struct({ type: Schema.Literal("project") }),
  /** The worktree it had, which both nodes see and Git works in. `path` is the receiver's. */
  Schema.Struct({
    type: Schema.Literal("same-worktree"),
    path: NonBlankString,
    branch: Schema.NullOr(GitRefName),
  }),
  /** A new worktree, filled from the state saved in the shared `.git`. */
  Schema.Struct({
    type: Schema.Literal("restored-worktree"),
    branch: Schema.NullOr(GitRefName),
    /** The hidden ref that holds the commits, index, working tree and untracked files. */
    stateRef: GitRefName,
    stateCommit: Schema.String.check(Schema.isPattern(/^[a-f0-9]{40,64}$/)),
  }),
]);
export type ThreadMoveWorkspace = typeof ThreadMoveWorkspace.Type;

const ThreadMoveCopy = Schema.Struct({ environmentId: EnvironmentId, threadId: ThreadId });

/** Everything of a thread but its files, which are sent first. Sending it twice imports once. */
export const ThreadMoveImport = Schema.Struct({
  handoffId: ThreadMoveId,
  source: ThreadMoveCopy,
  /**
   * Where the thread was before `source`, oldest first. A node that still has one of these old
   * copies goes on in it instead of in a new thread.
   */
  copies: Schema.Array(ThreadMoveCopy),
  projectId: ProjectId,
  title: TrimmedNonEmptyString,
  titleRenamed: Schema.optionalKey(Schema.Boolean),
  modelSelection: ModelSelection,
  runtimeMode: RuntimeMode,
  interactionMode: ProviderInteractionMode,
  group: Schema.optionalKey(ThreadGroup),
  tags: Schema.optionalKey(Schema.Array(Schema.String)),
  toolOverrides: Schema.optionalKey(ThreadToolOverrides),
  linkedPullRequest: Schema.optionalKey(Schema.NullOr(ThreadLinkedPullRequest)),
  pullRequests: Schema.optionalKey(Schema.Array(ThreadPullRequestLink)),
  issues: Schema.optionalKey(Schema.Array(ThreadIssueLink)),
  messages: Schema.Array(ThreadMoveMessage),
  /** How many earlier messages were too many to send. */
  omittedMessages: NonNegativeInt,
  workspace: ThreadMoveWorkspace,
  /** The folder the thread worked in there, which paths in the conversation name. */
  cwd: NonBlankString,
  /**
   * The provider's own session, as raw JSON in the file `session`. Without it, or when the import
   * fails there, the conversation goes on from `messages` as text.
   */
  session: Schema.NullOr(
    Schema.Struct({
      driver: ProviderDriverKind,
      nativeSessionId: TrimmedNonEmptyString,
      file: ThreadMoveFile,
    }),
  ),
  /** Why there is no `session` though the agent had one, for the user. */
  sessionProblem: Schema.NullOr(Schema.String),
  /** The files of `messages`, by attachment id. */
  attachments: Schema.Array(ThreadMoveFile),
  /** What the agent goes on with. The receiver puts what changed for it in front. */
  continuationPrompt: Schema.String,
});
export type ThreadMoveImport = typeof ThreadMoveImport.Type;

export const ThreadMoveImportResult = Schema.Struct({
  threadId: ThreadId,
  projectId: ProjectId,
  /** False when this move already arrived; the thread is returned as it is. */
  created: Schema.Boolean,
  runId: Schema.NullOr(RunId),
  /** False when the conversation went on from text instead of the provider's session. */
  sessionImported: Schema.Boolean,
});
export type ThreadMoveImportResult = typeof ThreadMoveImportResult.Type;

/** Answers whether a move arrived, for a lost reply, and how the thread there is doing. */
export const ThreadMoveStatus = Schema.Struct({
  /** Null when nothing arrived under this id. */
  threadId: Schema.NullOr(ThreadId),
  progress: Schema.NullOr(OrchestrationV2ThreadHandoffProgress),
  /** The thread there is on its way back to the caller, or waits for its turn to end first. */
  returning: Schema.Boolean,
});
export type ThreadMoveStatus = typeof ThreadMoveStatus.Type;
