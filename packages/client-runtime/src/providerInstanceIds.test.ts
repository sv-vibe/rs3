import { describe, expect, it } from "vite-plus/test";

import { deriveAvailableInstanceId } from "./providerInstanceIds.ts";

describe("deriveAvailableInstanceId", () => {
  it("derives a collision-free instance id without exceeding the slug limit", () => {
    const derive = (label: string) => `opencode_${label}`;
    const existing = new Set(["opencode_gemini", "opencode_gemini_2"]);

    expect(deriveAvailableInstanceId(derive, "gemini", existing)).toBe("opencode_gemini_3");

    const longBase = `opencode_${"a".repeat(55)}`;
    expect(deriveAvailableInstanceId(() => longBase, "ignored", new Set([longBase]))).toHaveLength(
      64,
    );
  });
});
