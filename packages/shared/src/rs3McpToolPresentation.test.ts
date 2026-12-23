import { describe, expect, it } from "vite-plus/test";

import {
  RS3_MCP_TOOL_NAMES,
  resolveRs3McpSummaryAction,
  resolveRs3McpToolPresentation,
} from "./rs3McpToolPresentation.ts";

describe("resolveRs3McpToolPresentation", () => {
  it("recognizes every rs3 tool across provider prefixes and completion suffixes", () => {
    for (const tool of RS3_MCP_TOOL_NAMES) {
      const presentation = resolveRs3McpToolPresentation(tool);
      for (const prefix of [
        "mcp__rs3-code__",
        "mcp__rs3_code__",
        "mcp__rs3__",
        "rs3-code.",
        "rs3.",
        "rs3-code-direct.",
        "mcp__rs3_code_direct__",
        "rs3_code/",
        "rs3:",
        "mcp_rs3-code_",
        "rs3 ",
        "rs3-code · ",
      ]) {
        expect(resolveRs3McpToolPresentation(`${prefix}${tool} completed`), tool).toEqual(
          presentation,
        );
      }
      expect(resolveRs3McpToolPresentation(`mcp__another-server__${tool}`), tool).toBeNull();
    }
  });
});

describe("resolveRs3McpSummaryAction", () => {
  it("summarizes an action tool by the action each call ran", () => {
    expect(resolveRs3McpSummaryAction("mcp__rs3-code__rs3_queue", { action: "list" })).toBe(
      "queue-list",
    );
    expect(resolveRs3McpSummaryAction("rs3_queue", { action: "edit" })).toBe("queue-edit");
    expect(resolveRs3McpSummaryAction("rs3_thread_transfer", { action: "status" })).toBe(
      "thread-transfers",
    );
    expect(resolveRs3McpSummaryAction("rs3_thread_configure", {})).toBe("thread-configuration");
    expect(
      resolveRs3McpSummaryAction("rs3_thread_configure", {
        toolName: "rs3_thread_configure",
        args: { modelSelection: { provider: "opencode", model: "gpt-5" } },
      }),
    ).toBe("thread-configure");
    expect(resolveRs3McpSummaryAction("schedule_task", { scheduledTaskId: "task-1" })).toBe(
      "schedule-update",
    );
    expect(resolveRs3McpSummaryAction("delegate_task", { task: "x" })).toBe("delegate");
  });
});
