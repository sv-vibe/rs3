import { describe, expect, it } from "vite-plus/test";
import { resolveChatCanvasLayout } from "./chatCanvasLayout";

describe("html preview lane", () => {
  const wide = (width: number, maxHtmlPreviewWidth = 1152) =>
    resolveChatCanvasLayout({
      container: { width, height: 900 },
      maxChatWidth: 736,
      maxHtmlPreviewWidth,
    });
  it("widens around a chat column that stays where it was", () => {
    const result = wide(1600);
    expect(result.chat).toEqual(wide(1600, 736).chat);
    expect(result.htmlPreview).toEqual({ left: 224, width: 1152 });
    expect(wide(1200).htmlPreview).toEqual({ left: 48, width: 1104 });
    expect(wide(1600, 1600).htmlPreview).toEqual({ left: 48, width: 1504 });
  });
});

describe("workspace card beside chat", () => {
  const withCard = (width: number) =>
    resolveChatCanvasLayout({
      container: { width, height: 900 },
      maxChatWidth: 736,
      detailsCardLeft: width - 292,
    });
  it("keeps chat centered while the card fits beside it", () => {
    expect(withCard(1500).chat).toEqual({ left: 382, width: 736, insetStart: 0, insetEnd: 0 });
  });
  it("narrows chat only after it reaches the left padding", () => {
    expect(withCard(1108).chat).toMatchObject({ left: 48, width: 736 });
    expect(withCard(1028).chat).toEqual({ left: 48, width: 656, insetStart: 0, insetEnd: 276 });
    expect(withCard(1012).chat).toMatchObject({ left: 48, width: 640 });
  });
});
