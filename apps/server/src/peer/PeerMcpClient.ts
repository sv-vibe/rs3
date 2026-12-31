import {
  type EnvironmentId,
  type OrchestrationV2LinkedSender,
  OrchestratorMcpFailure,
  type ProviderInteractionMode,
  type RuntimeMode,
} from "@rs3/contracts";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import { constant } from "effect/Function";
import * as Layer from "effect/Layer";
import type * as Schema from "effect/Schema";

/** The limits a call carries to the peer: the calling agent's modes here. */
export interface PeerCallLimits {
  readonly runtimeMode: RuntimeMode;
  readonly interactionMode: ProviderInteractionMode;
}

/**
 * Calls a linked environment's rs3 MCP tools as this environment's outside
 * agent. Each call carries the calling agent's limits in `rs3-Mode-Limit`, so
 * the peer enforces them. `PeerForwarding` is what tools use.
 */
export class PeerMcpClient extends Context.Service<
  PeerMcpClient,
  {
    /**
     * Calls `tool` on the peer and decodes its structured result with `success`. A lost connection
     * is an `orchestration_error` that says whether the call can have run there.
     */
    readonly call: <S extends Schema.Decoder<unknown>>(input: {
      readonly environmentId: EnvironmentId;
      readonly tool: string;
      readonly arguments: Record<string, unknown>;
      readonly limits: PeerCallLimits;
      readonly questionCursor?: string | undefined;
      /** The thread here the call is made for, sent as `rs3-Sender-Thread`. */
      readonly sender?: OrchestrationV2LinkedSender;
      readonly success: S;
    }) => Effect.Effect<S["Type"], OrchestratorMcpFailure>;
  }
>()("rs3/peer/PeerMcpClient") {}

export const layer = Layer.succeed(
  PeerMcpClient,
  PeerMcpClient.of({
    call: constant(
      Effect.fail(
        new OrchestratorMcpFailure({
          code: "orchestration_error",
          message: "This environment cannot reach other nodes yet.",
        }),
      ),
    ),
  }),
);
