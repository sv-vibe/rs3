export const DETAILS_CARD_CLEARANCE = 32;

export function resolveChatCanvasLayout({
  container,
  padding = 48,
  maxChatWidth = 768,
  maxHtmlPreviewWidth = maxChatWidth,
  detailsCardLeft = null,
}: {
  container: { readonly width: number; readonly height: number };
  padding?: number;
  maxChatWidth?: number;
  maxHtmlPreviewWidth?: number;
  /** Where the inline details card starts, or null without one. */
  detailsCardLeft?: number | null;
}) {
  const centeredWidth = Math.max(0, Math.min(maxChatWidth, container.width - padding * 2));
  const laneRight =
    detailsCardLeft === null ? container.width - padding : detailsCardLeft - DETAILS_CARD_CLEARANCE;
  const width = Math.max(0, Math.min(centeredWidth, laneRight - padding));
  const canvasCenterLeft = (container.width - width) / 2;
  const left = Math.max(padding, Math.min(canvasCenterLeft, laneRight - width));
  const chat = {
    left,
    width,
    insetStart: 0,
    insetEnd: Math.max(0, container.width - left * 2 - width),
  };
  // A wider HTML preview stays centered on the chat column while that fits, and
  // clear of the details card.
  const htmlPreviewWidth = Math.min(maxHtmlPreviewWidth, laneRight - padding);
  const htmlPreview =
    htmlPreviewWidth > width
      ? {
          left: Math.max(
            padding,
            Math.min(left + (width - htmlPreviewWidth) / 2, laneRight - htmlPreviewWidth),
          ),
          width: htmlPreviewWidth,
        }
      : { left, width };
  return { chat, htmlPreview };
}
