import {
  type EnvironmentId,
  type OrchestratorMcpEnvironmentLinksResult,
  OrchestratorMcpFailure,
  type OrchestratorMcpThreadInterruptInput,
  type OrchestratorMcpThreadInterruptResult,
  type OrchestratorMcpThreadReadInput,
  type OrchestratorMcpThreadReadResult,
  type OrchestratorMcpThreadWaitInput,
  type OrchestratorMcpThreadWaitResult,
} from "@rs3/contracts";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import { constant } from "effect/Function";
import * as Layer from "effect/Layer";
import type * as Tool from "effect/ai/Tool";

import type * as McpInvocationContext from "../mcp/McpInvocationContext.ts";
import * as NodeLoads from "./NodeLoads.ts";

type Scope = McpInvocationContext.McpInvocationScope;

/**
 * Runs rs3 MCP tools in a linked environment for an agent here. The tool's own
 * declaration checks the agent here first; the linked environment then holds
 * the call to the agent's modes, which every forwarded call carries, and to its
 * own managed limit.
 */
export class PeerForwarding extends Context.Service<
  PeerForwarding,
  {
    /**
     * Runs `tool` in the linked environment `environmentId` with `params`. A
     * `rs3_thread_wait` goes in pieces short enough to survive any route.
     */
    readonly call: <T extends Tool.Any>(
      scope: Scope,
      tool: T,
      environmentId: EnvironmentId,
      params: Tool.Parameters<T>,
    ) => Effect.Effect<Tool.Success<T>, OrchestratorMcpFailure>;
    /** `rs3_thread_read` there. */
    readonly readThread: (
      scope: Scope,
      environmentId: EnvironmentId,
      input: OrchestratorMcpThreadReadInput,
    ) => Effect.Effect<OrchestratorMcpThreadReadResult, OrchestratorMcpFailure>;
    /** `rs3_thread_interrupt` there. */
    readonly interruptThread: (
      scope: Scope,
      environmentId: EnvironmentId,
      input: OrchestratorMcpThreadInterruptInput,
    ) => Effect.Effect<OrchestratorMcpThreadInterruptResult, OrchestratorMcpFailure>;
    /** `rs3_thread_wait` there, bounded like a local wait. */
    readonly waitForThread: (
      scope: Scope,
      environmentId: EnvironmentId,
      input: OrchestratorMcpThreadWaitInput,
      questionCursor?: string,
    ) => Effect.Effect<OrchestratorMcpThreadWaitResult, OrchestratorMcpFailure>;
    /** Every node of the group with its load, for `rs3_environment_links`. */
    readonly links: (
      scope: Scope,
    ) => Effect.Effect<OrchestratorMcpEnvironmentLinksResult, OrchestratorMcpFailure>;
  }
>()("rs3/peer/PeerForwarding") {}

/** What an agent hears when it names another node on a server that is in no group. */
export const noNodeGroup = new OrchestratorMcpFailure({
  code: "capability_denied",
  message:
    "This machine is in no node group, so no tool can act on another machine. Leave out environmentId to work here.",
});

/** The linked environment a call names, or nothing when it names this one. */
export const remoteTarget = (
  scope: Pick<Scope, "environmentId">,
  environmentId: EnvironmentId | undefined,
) => (environmentId === scope.environmentId ? undefined : environmentId);

const make = Effect.gen(function* () {
  const loads = yield* NodeLoads.NodeLoads;
  const notYet = Effect.fail(
    new OrchestratorMcpFailure({
      code: "orchestration_error",
      message: "This environment cannot reach other nodes yet.",
    }),
  );
  return PeerForwarding.of({
    call: constant(notYet),
    readThread: constant(notYet),
    interruptThread: constant(notYet),
    waitForThread: constant(notYet),
    links: Effect.fn("PeerForwarding.links")(function* (scope) {
      if (scope.nodeGroup !== true) return yield* noNodeGroup;
      return { links: yield* loads.forAgent };
    }),
  });
});

export const layer = Layer.effect(PeerForwarding, make);
