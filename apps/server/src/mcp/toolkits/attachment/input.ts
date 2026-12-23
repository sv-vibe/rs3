import { AgentChatFileAttachment, ChatImageAttachment } from "@rs3/contracts";
import * as Schema from "effect/Schema";

export const McpAttachmentInput = Schema.Union([ChatImageAttachment, AgentChatFileAttachment]);
