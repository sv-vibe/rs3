import {
  type ChatAttachment,
  EventId,
  MessageId,
  type ThreadId,
  TurnItemId,
  type OrchestrationV2ConversationMessage,
  type OrchestrationV2DomainEvent,
  type OrchestrationV2TurnItem,
} from "@rs3/contracts";
import type * as DateTime from "effect/DateTime";

/** Items of a thread that moved here. They belong to no run and go after what is there already. */
export const MOVED_ITEM_PREFIX = "thread-move:";

/** One message of a conversation that happened on another node. */
export interface ImportedHistoryMessage {
  readonly id: MessageId;
  readonly role: "user" | "assistant";
  readonly text: string;
  readonly attachments: ReadonlyArray<ChatAttachment>;
  readonly createdAt: DateTime.Utc;
}

/**
 * Message ids are unique here across threads, so a message keeps the id it was written with only
 * inside this one. `writtenMessageId` gives that id back when the thread moves on.
 */
const importedPrefix = (threadId: ThreadId) => `${MOVED_ITEM_PREFIX}${threadId}:`;
const importedMessageId = (threadId: ThreadId, id: MessageId) =>
  MessageId.make(`${importedPrefix(threadId)}${id}`);
export const writtenMessageId = (threadId: ThreadId, id: MessageId): MessageId => {
  const prefix = importedPrefix(threadId);
  return id.startsWith(prefix) ? MessageId.make(id.slice(prefix.length)) : id;
};

const runlessItem = (threadId: ThreadId, id: TurnItemId, ordinal: number, at: DateTime.Utc) => ({
  id,
  threadId,
  runId: null,
  nodeId: null,
  providerThreadId: null,
  providerTurnId: null,
  nativeItemRef: null,
  parentItemId: null,
  ordinal,
  status: "completed" as const,
  title: null,
  startedAt: at,
  completedAt: at,
  updatedAt: at,
});

const turnItemEvent = (payload: OrchestrationV2TurnItem): OrchestrationV2DomainEvent => ({
  id: EventId.make(payload.id),
  type: "turn-item.updated",
  threadId: payload.threadId,
  occurredAt: payload.updatedAt,
  payload,
});

/** The run-less events for one imported message. */
export function importedMessageEvents(input: {
  readonly threadId: ThreadId;
  readonly ordinal: number;
  readonly message: ImportedHistoryMessage;
}): ReadonlyArray<OrchestrationV2DomainEvent> {
  const { threadId, message: imported } = input;
  const { role, text, attachments, createdAt: at } = imported;
  const messageId = importedMessageId(threadId, imported.id);
  const common = runlessItem(threadId, TurnItemId.make(`${messageId}:item`), input.ordinal, at);
  const message: OrchestrationV2ConversationMessage = {
    createdBy: role === "user" ? "user" : "agent",
    creationSource: "server",
    id: messageId,
    threadId,
    runId: null,
    nodeId: null,
    role,
    text,
    attachments,
    streaming: false,
    createdAt: at,
    updatedAt: at,
  };
  return [
    {
      id: EventId.make(messageId),
      type: "message.updated",
      threadId,
      occurredAt: at,
      payload: message,
    },
    turnItemEvent(
      role === "user"
        ? {
            ...common,
            createdBy: "user",
            creationSource: "server",
            type: "user_message",
            messageId,
            inputIntent: "turn_start",
            text,
            attachments,
          }
        : { ...common, type: "assistant_message", messageId, text, streaming: false },
    ),
  ];
}

/** A line in the thread about the move itself, such as what could not come along. */
export const importNoticeEvent = (input: {
  readonly threadId: ThreadId;
  readonly key: string;
  readonly ordinal: number;
  readonly message: string;
  readonly at: DateTime.Utc;
}): OrchestrationV2DomainEvent =>
  turnItemEvent({
    ...runlessItem(
      input.threadId,
      TurnItemId.make(`${MOVED_ITEM_PREFIX}${input.key}:notice`),
      input.ordinal,
      input.at,
    ),
    type: "system_notice",
    message: input.message,
  });
