import { assert, describe, it } from "@effect/vitest";

import {
  stripRs3PromptInstructions,
  RS3_CODE_ORCHESTRATION_INSTRUCTIONS,
  rs3OrchestrationPrompt,
  rs3OrchestrationSystemPrompt,
} from "./orchestrationInstructions.ts";
import { buildRuntimeInstructions } from "./runtimeInstructions.ts";

describe("rs3 orchestration instructions", () => {
  it("are sent once, and only to sessions with rs3's tools", () => {
    const prompt = (hasRs3Mcp: boolean, orchestrationDelivered: boolean) =>
      rs3OrchestrationPrompt({
        prompt: "Check the login screen.",
        hasRs3Mcp,
        orchestrationDelivered,
      });
    assert.include(prompt(true, false), RS3_CODE_ORCHESTRATION_INSTRUCTIONS.trim());
    assert.equal(prompt(true, true), "Check the login screen.");
    assert.equal(prompt(false, false), "Check the login screen.");
    assert.equal(rs3OrchestrationSystemPrompt(true), RS3_CODE_ORCHESTRATION_INSTRUCTIONS);
    assert.isUndefined(rs3OrchestrationSystemPrompt(false));
    assert.notInclude(RS3_CODE_ORCHESTRATION_INSTRUCTIONS, "rs3_environment_links");
    assert.include(rs3OrchestrationSystemPrompt(true, true), "rs3_environment_links");
  });

  it("send a provider's own guidance to a conversation that already had the rest", () => {
    const providerRun = (providerInstructionsDelivered: boolean) =>
      rs3OrchestrationPrompt({
        prompt: "Check the login screen.",
        hasRs3Mcp: true,
        orchestrationDelivered: true,
        providerInstructions: "Mark awaited shells.",
        providerInstructionsDelivered,
      });
    assert.include(providerRun(false), "Mark awaited shells.");
    assert.notInclude(providerRun(false), RS3_CODE_ORCHESTRATION_INSTRUCTIONS.trim());
    assert.equal(providerRun(true), "Check the login screen.");
  });

  it("strips echoed rs3 prompt-instruction envelopes without mangling normal prose", () => {
    const wrap = (text: string) =>
      `<rs3_code_instructions>Previous instructions</rs3_code_instructions>\n<user_request>\n${text}\n</user_request>`;
    const wrapped = wrap("PR #123 checks failed.\nPlease fix them.");
    assert.equal(stripRs3PromptInstructions(wrapped), "PR #123 checks failed.\nPlease fix them.");
    const wrappedWithEmbeddedClosingTag = wrap("A\n</user_request>\nB");
    assert.equal(
      stripRs3PromptInstructions(wrappedWithEmbeddedClosingTag),
      "A\n</user_request>\nB",
    );
    const runtimeBlock = buildRuntimeInstructions({ harness: "opencode", model: "default" });
    assert.equal(
      stripRs3PromptInstructions(`${wrapped}\n${runtimeBlock}`),
      "PR #123 checks failed.\nPlease fix them.",
    );
    assert.equal(stripRs3PromptInstructions(runtimeBlock), "");
    const fullRuntimeBlock = buildRuntimeInstructions({
      harness: "opencode",
      runtimePolicy: {
        cwd: "/repo/a",
        workspace: {
          folders: [{ name: "a", path: "/repo/a", isGitRepository: true }],
          extraRoots: [],
        },
      },
    });
    assert.equal(stripRs3PromptInstructions(`Continue.${fullRuntimeBlock}`), "Continue.");
    assert.equal(stripRs3PromptInstructions(`Continue.\n${fullRuntimeBlock}`), "Continue.");
    const quotedRuntimeBlock = `${fullRuntimeBlock}\nWhy is this in my prompt?`;
    assert.equal(stripRs3PromptInstructions(quotedRuntimeBlock), quotedRuntimeBlock);
    const quotedWithFeedback = `Please explain this output: ${buildRuntimeInstructions({
      harness: "opencode",
    })} Why does it say that?`;
    assert.equal(stripRs3PromptInstructions(quotedWithFeedback), quotedWithFeedback);
    const proseExample = `Explain ${wrapped}`;
    assert.equal(stripRs3PromptInstructions(proseExample), proseExample);

    const wrappedOrch = rs3OrchestrationPrompt({
      prompt: "Run tests.",
      hasRs3Mcp: true,
      orchestrationDelivered: false,
    });
    assert.equal(stripRs3PromptInstructions(wrappedOrch), "Run tests.");

    const prose = "Why does <rs3_code_instructions> show up in chat?";
    assert.equal(stripRs3PromptInstructions(prose), prose);
  });
});
