import { createContext, useContext } from "react";
import type { resolveChatCanvasLayout } from "./chatCanvasLayout";
import type { resolveThreadDetailsCardLayout } from "./threadDetailsCardLayout";
import type { ScopedThreadRef } from "@t3tools/contracts";

/** The inline details card's measured full-density height at a card width. */
export interface DetailsCardMeasurement {
  readonly threadRef: ScopedThreadRef;
  readonly width: number;
  readonly fullContentHeight: number;
}

export const ChatCanvasContext = createContext<{
  container: { width: number; height: number };
  lane: { padding: number; minChatWidth: number };
  layout: ReturnType<typeof resolveChatCanvasLayout>;
  measureDetailsCard: (measurement: DetailsCardMeasurement) => void;
  detailsCardTopInset: number;
  /** Where the inline card sits; null when the canvas is too narrow and it shows as a popover. */
  preferredDetailsCard: ReturnType<typeof resolveThreadDetailsCardLayout>;
} | null>(null);

export const useChatCanvas = () => useContext(ChatCanvasContext);

export const ChatCanvasTimelineContext = createContext<{
  registerTimeline: (element: HTMLElement | null) => void;
} | null>(null);
