import {
  type EnvironmentId,
  type LinkCaller,
  LinkFailedError,
  LinkRefusedError,
  type ThreadHandoffCancelInput,
  ThreadHandoffError,
  type ThreadHandoffOptions,
  type ThreadHandoffStartInput,
  type ThreadHandoffStateResult,
  type ThreadHandoffTakeBackInput,
  type ThreadId,
  type ThreadMoveFileName,
  type ThreadMoveId,
  type ThreadMoveImport,
  type ThreadMoveImportResult,
  type ThreadMoveStatus,
} from "@rs3/contracts";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import { constant } from "effect/Function";
import * as Layer from "effect/Layer";
import type * as Scope from "effect/Scope";
import type * as Stream from "effect/Stream";

import type * as McpInvocationContext from "../../mcp/McpInvocationContext.ts";

/**
 * Moves a thread to another node with its conversation, provider session and worktree. One copy
 * stays live, and a failed move releases this one. An agent only asks, with a card its user answers.
 */
export class ThreadHandoff extends Context.Service<
  ThreadHandoff,
  {
    /** Where the thread can go, and why it cannot go somewhere or anywhere now. */
    readonly options: (
      threadId: ThreadId,
    ) => Effect.Effect<ThreadHandoffOptions, ThreadHandoffError>;
    /**
     * Shows a card in the calling agent's thread asking its user to move it. Nothing moves
     * until a client answers with `start`; `environmentId` is a suggestion the user may change.
     */
    readonly propose: (
      scope: McpInvocationContext.McpInvocationScope,
      input: {
        readonly environmentId?: EnvironmentId | undefined;
        readonly reason: string;
        readonly continuationPrompt?: string | undefined;
      },
    ) => Effect.Effect<
      { readonly environmentId?: EnvironmentId; readonly label?: string },
      ThreadHandoffError
    >;
    /**
     * Moves `threadId` to `environmentId`, for its user. With `turnItemId` it accepts that
     * request, and while the asking turn still runs the thread moves once it ends. Returns the
     * state the move is in, not its outcome.
     */
    readonly start: (
      input: ThreadHandoffStartInput,
    ) => Effect.Effect<ThreadHandoffStateResult, ThreadHandoffError>;
    /**
     * Declines the request `turnItemId`, cancels a move still waiting for its turn to end, or
     * clears a failed one, so its notice closes on every client.
     */
    readonly cancel: (
      input: ThreadHandoffCancelInput,
    ) => Effect.Effect<ThreadHandoffStateResult, ThreadHandoffError>;
    /**
     * Brings a moved thread back into its old copy here: the node there sends it like any move,
     * once its turn ends. With `abandon` the old copy just goes on as it is.
     */
    readonly takeBack: (
      input: ThreadHandoffTakeBackInput,
    ) => Effect.Effect<ThreadHandoffStateResult, ThreadHandoffError>;

    /** Answers `PUT /api/links/moves/:handoffId/files/:name`. Kept until the import or a while. */
    readonly receiveFile: (
      caller: LinkCaller["Service"],
      file: { readonly handoffId: ThreadMoveId; readonly name: ThreadMoveFileName },
      bytes: Stream.Stream<Uint8Array, unknown>,
    ) => Effect.Effect<void, LinkRefusedError | LinkFailedError>;
    /** Answers `POST /api/links/moves/import`. The same `handoffId` twice imports once. */
    readonly receiveImport: (
      caller: LinkCaller["Service"],
      input: ThreadMoveImport,
    ) => Effect.Effect<ThreadMoveImportResult, LinkRefusedError | LinkFailedError>;
    /** Answers `GET /api/links/moves/:handoffId`. */
    readonly receiveStatus: (
      caller: LinkCaller["Service"],
      handoffId: ThreadMoveId,
    ) => Effect.Effect<ThreadMoveStatus, LinkFailedError>;
    /** Answers `POST /api/links/moves/:handoffId/give-back`: starts a move back to the caller. */
    readonly receiveGiveBack: (
      caller: LinkCaller["Service"],
      handoffId: ThreadMoveId,
    ) => Effect.Effect<void, LinkRefusedError | LinkFailedError>;

    /**
     * Runs moves whose turn ended, settles any a restart cut short, and keeps the `progress` of
     * moved threads current.
     */
    readonly runMoves: () => Effect.Effect<void, never, Scope.Scope>;
  }
>()("rs3/peer/handoff/ThreadHandoff") {}

const MESSAGE = "Moving threads between nodes is not available yet.";
const refused = Effect.fail(new ThreadHandoffError({ reason: "refused", message: MESSAGE }));
const linkRefused = Effect.fail(new LinkRefusedError({ message: MESSAGE }));

export const layer = Layer.succeed(
  ThreadHandoff,
  ThreadHandoff.of({
    options: constant(Effect.succeed({ blocked: MESSAGE, options: [] })),
    propose: constant(refused),
    start: constant(refused),
    cancel: constant(refused),
    takeBack: constant(refused),
    receiveFile: constant(linkRefused),
    receiveImport: constant(linkRefused),
    receiveStatus: constant(Effect.fail(new LinkFailedError({ message: MESSAGE }))),
    receiveGiveBack: constant(linkRefused),
    runMoves: constant(Effect.void),
  }),
);
