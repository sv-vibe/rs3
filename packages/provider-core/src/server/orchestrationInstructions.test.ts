import { assert, describe, it } from "@effect/vitest";

import {
  stripT3PromptInstructions,
  T3_CODE_ORCHESTRATION_INSTRUCTIONS,
  t3OrchestrationPrompt,
  t3OrchestrationSystemPrompt,
} from "./orchestrationInstructions.ts";
import { buildRuntimeInstructions } from "./runtimeInstructions.ts";

describe("T3 orchestration instructions", () => {
  it("are sent once, and only to sessions with T3's tools", () => {
    const prompt = (hasT3Mcp: boolean, orchestrationDelivered: boolean) =>
      t3OrchestrationPrompt({
        prompt: "Check the login screen.",
        hasT3Mcp,
        orchestrationDelivered,
      });
    assert.include(prompt(true, false), T3_CODE_ORCHESTRATION_INSTRUCTIONS.trim());
    assert.equal(prompt(true, true), "Check the login screen.");
    assert.equal(prompt(false, false), "Check the login screen.");
    assert.equal(t3OrchestrationSystemPrompt(true), T3_CODE_ORCHESTRATION_INSTRUCTIONS);
    assert.isUndefined(t3OrchestrationSystemPrompt(false));
  });

  it("send a provider's own guidance to a conversation that already had the rest", () => {
    const providerRun = (providerInstructionsDelivered: boolean) =>
      t3OrchestrationPrompt({
        prompt: "Check the login screen.",
        hasT3Mcp: true,
        orchestrationDelivered: true,
        providerInstructions: "Mark awaited shells.",
        providerInstructionsDelivered,
      });
    assert.include(providerRun(false), "Mark awaited shells.");
    assert.notInclude(providerRun(false), T3_CODE_ORCHESTRATION_INSTRUCTIONS.trim());
    assert.equal(providerRun(true), "Check the login screen.");
  });

  it("strips echoed T3 prompt-instruction envelopes without mangling normal prose", () => {
    const wrap = (text: string) =>
      `<t3_code_instructions>Previous instructions</t3_code_instructions>\n<user_request>\n${text}\n</user_request>`;
    const wrapped = wrap("PR #123 checks failed.\nPlease fix them.");
    assert.equal(stripT3PromptInstructions(wrapped), "PR #123 checks failed.\nPlease fix them.");
    const wrappedWithEmbeddedClosingTag = wrap("A\n</user_request>\nB");
    assert.equal(stripT3PromptInstructions(wrappedWithEmbeddedClosingTag), "A\n</user_request>\nB");
    const runtimeBlock = buildRuntimeInstructions({ harness: "opencode", model: "default" });
    assert.equal(
      stripT3PromptInstructions(`${wrapped}\n${runtimeBlock}`),
      "PR #123 checks failed.\nPlease fix them.",
    );
    assert.equal(stripT3PromptInstructions(runtimeBlock), "");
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
    assert.equal(stripT3PromptInstructions(`Continue.${fullRuntimeBlock}`), "Continue.");
    assert.equal(stripT3PromptInstructions(`Continue.\n${fullRuntimeBlock}`), "Continue.");
    const quotedRuntimeBlock = `${fullRuntimeBlock}\nWhy is this in my prompt?`;
    assert.equal(stripT3PromptInstructions(quotedRuntimeBlock), quotedRuntimeBlock);
    const quotedWithFeedback = `Please explain this output: ${buildRuntimeInstructions({
      harness: "opencode",
    })} Why does it say that?`;
    assert.equal(stripT3PromptInstructions(quotedWithFeedback), quotedWithFeedback);
    const proseExample = `Explain ${wrapped}`;
    assert.equal(stripT3PromptInstructions(proseExample), proseExample);

    const wrappedOrch = t3OrchestrationPrompt({
      prompt: "Run tests.",
      hasT3Mcp: true,
      orchestrationDelivered: false,
    });
    assert.equal(stripT3PromptInstructions(wrappedOrch), "Run tests.");

    const prose = "Why does <t3_code_instructions> show up in chat?";
    assert.equal(stripT3PromptInstructions(prose), prose);
  });
});
