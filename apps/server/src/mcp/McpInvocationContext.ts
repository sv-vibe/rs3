import {
  type AuthMcpClientAccess,
  type EnvironmentId,
  McpCapabilityUnavailableError,
  OrchestratorMcpFailure,
  type ProviderInstanceId,
  type OrchestrationV2LinkedSender,
  type ProviderInteractionMode,
  type OrchestrationV2ThreadReference,
  type RuntimeMode,
  type ThreadId,
} from "@rs3/contracts";
import * as Context from "effect/Context";
import type * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import type { McpToolExposureMode } from "@rs3/provider-core/server/mcpSession";
import { formatThreadLink, hostedThreadLink } from "@rs3/shared/threadLinks";

const ALL_MCP_CAPABILITIES = [
  "orchestration",
  "worktree",
  "pull-requests",
  "issues",
  "background-wait",
] as const;
export type McpCapability = (typeof ALL_MCP_CAPABILITIES)[number];

export interface McpThreadCaller {
  readonly threadId: ThreadId;
  readonly providerSessionId: string;
  readonly providerInstanceId: ProviderInstanceId;
  /** A delegated child task; its parent owns the work it hands back. */
  readonly subagent?: boolean;
}

export interface McpClientCaller {
  readonly sessionId: string;
  readonly label: string;
  readonly access: AuthMcpClientAccess;
  /** Narrower modes requested through `rs3-Mode-Limit`. */
  readonly narrowedTo?: ClientModes | undefined;
  /** The node of this server's group that calls over its link, for one of its agents. */
  readonly linkedEnvironmentId?: EnvironmentId | undefined;
  /** When a link's session ends unless it is used again, answered as `rs3-Link-Expires-At`. */
  readonly linkExpiresAt?: DateTime.Utc | undefined;
  /** The thread there this request is made for (`rs3-Sender-Thread`). */
  readonly senderThread?: OrchestrationV2LinkedSender | undefined;
  /** An outside client's thread links go through this hosted app, as Copy thread's do. */
  readonly hostedAppUrl?: string | undefined;
}

/**
 * `rs3-Mode-Limit: <runtimeMode>/<interactionMode>` lets an OAuth client cap
 * a request below its approved access. It can only narrow (see
 * `clientModeCeiling`), so a client gains nothing by sending a broad one.
 */
export const MODE_LIMIT_HEADER = "rs3-mode-limit";

/**
 * `rs3-Link-Expires-At: <ISO time>` answers a link's request with when its session now ends.
 * Using a link renews it, so the linking side keeps this.
 */
export const LINK_EXPIRES_AT_HEADER = "rs3-link-expires-at";

/**
 * `rs3-Sender-Thread: <environmentId>/<threadId>/<title>`, each URI-encoded: the thread a linked
 * environment calls for. Read only from a link.
 */
export const SENDER_THREAD_HEADER = "rs3-sender-thread";

/** How far a linked environment has read the thread's questions. Read only from a link. */
export const QUESTION_CURSOR_HEADER = "rs3-question-cursor";

export interface ClientModes {
  readonly runtimeMode: RuntimeMode;
  readonly interactionMode: ProviderInteractionMode;
}

const runtimeModeRank: Record<RuntimeMode, number> = {
  "approval-required": 0,
  "auto-accept-edits": 1,
  auto: 2,
  "full-access": 3,
};
const interactionModeRank: Record<ProviderInteractionMode, number> = { plan: 0, default: 1 };

/**
 * The modes a client caller's writes are capped at: what it was approved
 * with, narrowed by what it asked for on this request. A read-only client
 * never reaches a write (`McpToolAccess` refuses it first), so it maps to the
 * lowest runtime mode rather than to nothing.
 */
export const clientModeCeiling = (client: McpClientCaller | undefined): ClientModes => {
  const approved: ClientModes = {
    runtimeMode:
      client === undefined || client.access === "read-only" ? "approval-required" : client.access,
    interactionMode: "default",
  };
  const asked = client?.narrowedTo;
  if (asked === undefined) return approved;
  return {
    runtimeMode:
      runtimeModeRank[asked.runtimeMode] < runtimeModeRank[approved.runtimeMode]
        ? asked.runtimeMode
        : approved.runtimeMode,
    interactionMode:
      interactionModeRank[asked.interactionMode] < interactionModeRank[approved.interactionMode]
        ? asked.interactionMode
        : approved.interactionMode,
  };
};

/**
 * A client approved above an administrator's runtime-mode ceiling acts as if it had narrowed
 * itself to the ceiling, so what it starts and schedules is not refused for a mode it never chose.
 */
export const withRuntimeModeCeiling = (
  scope: McpInvocationScope,
  ceiling: RuntimeMode | undefined,
): McpInvocationScope => {
  if (ceiling === undefined) return scope;
  if (scope.client === undefined) return { ...scope, runtimeModeCeiling: ceiling };
  const asked = scope.client.narrowedTo;
  return {
    ...scope,
    runtimeModeCeiling: ceiling,
    client: {
      ...scope.client,
      narrowedTo: {
        runtimeMode:
          asked !== undefined && runtimeModeRank[asked.runtimeMode] < runtimeModeRank[ceiling]
            ? asked.runtimeMode
            : ceiling,
        interactionMode: asked?.interactionMode ?? "default",
      },
    },
  };
};

/** Thread callers default to their own thread; client callers need thread for tools that act as the caller. */
export interface McpInvocationScope {
  readonly questionCursor?: string | undefined;
  readonly environmentId: EnvironmentId;
  readonly capabilities: ReadonlySet<McpCapability>;
  readonly issuedAt: number;
  readonly requestNamespace: string;
  readonly thread: McpThreadCaller | undefined;
  readonly client: McpClientCaller | undefined;
  /** The broadest runtime mode an administrator lets a thread run in here. Unset is full access. */
  readonly runtimeModeCeiling?: RuntimeMode | undefined;
  /** True while this server is in a node group; `/mcp` reads it per request. Unset is not. */
  readonly nodeGroup?: boolean;
  /** True while Labs → Thread groups is on here; `/mcp` reads it per request. Unset is off. */
  readonly threadGroups?: boolean;
  /**
   * The origin this `/mcp` request reached. Hosted clients cannot
   * see the URL they were configured with, so links they must fetch carry it. Unset in-process.
   */
  readonly origin?: string | undefined;
  /** False when the calling thread's project is on no forge rs3 reads; `/mcp` reads it per request. */
  readonly forge?: boolean;
  /** Set from `rs3-tool-exposure` when an ACP client defers optional rs3 MCP tools. */
  readonly toolExposure?: McpToolExposureMode | undefined;
}

export const callerThread = (
  scope: Pick<McpInvocationScope, "thread">,
): OrchestrationV2ThreadReference | undefined =>
  scope.thread === undefined ? undefined : { threadId: scope.thread.threadId };

/**
 * rs3 renders `rs3-thread://` links as thread chips. Other MCP clients cannot open them, so
 * they get the hosted link Copy thread copies, which opens the thread in either app or a browser.
 * A known `title` labels the chip for clients that cannot load this environment's threads.
 */
export const threadLinkFor = (
  scope: Pick<McpInvocationScope, "environmentId" | "client">,
  threadId: ThreadId,
  title?: string,
): string => {
  const hostedAppUrl = scope.client?.hostedAppUrl;
  const ref = { environmentId: scope.environmentId, threadId };
  return hostedAppUrl === undefined
    ? formatThreadLink(ref, title)
    : hostedThreadLink(ref, hostedAppUrl);
};

export class McpInvocationContext extends Context.Service<
  McpInvocationContext,
  McpInvocationScope
>()("rs3/mcp/McpInvocationContext") {}

export const pendingUploadOwner = (scope: McpInvocationScope): string =>
  scope.thread?.threadId ?? scope.requestNamespace;

/**
 * `McpSchema.EnabledWhen` for tools a delegated child must not see or call.
 * EnabledWhen only receives the MCP client profile, so read the rs3 caller from the request fiber.
 */
export const hiddenFromSubagents = (): boolean => {
  const fiber = Fiber.getCurrent();
  const scope = fiber && Context.getOrUndefined(fiber.context, McpInvocationContext);
  return scope?.thread?.subagent !== true;
};

/**
 * `McpSchema.EnabledWhen` for tools that act as the calling thread: a client
 * from outside has none. Discovery only; `McpToolAccess` still refuses the
 * call, and `toLayer` requires this on every thread-bound declaration.
 */
export const hiddenFromOutsideClients = (): boolean => {
  const fiber = Fiber.getCurrent();
  const scope = fiber && Context.getOrUndefined(fiber.context, McpInvocationContext);
  return scope === undefined || scope.thread !== undefined;
};

/** `hiddenFromOutsideClients`, and hidden from a thread whose provider cannot hold for background work. */
export const hiddenWithoutBackgroundWait = (): boolean => {
  const fiber = Fiber.getCurrent();
  const scope = fiber && Context.getOrUndefined(fiber.context, McpInvocationContext);
  return (
    scope === undefined || (scope.thread !== undefined && scope.capabilities.has("background-wait"))
  );
};

/** `McpSchema.EnabledWhen` for tools only a client outside a thread drives, such as the CLI. */
export const hiddenFromThreads = (): boolean => {
  const fiber = Fiber.getCurrent();
  const scope = fiber && Context.getOrUndefined(fiber.context, McpInvocationContext);
  return scope?.thread === undefined;
};

/** `McpSchema.EnabledWhen` for thread group tools. Discovery only: the handler refuses the call too. */
export const hiddenWhileThreadGroupsOff = (): boolean => {
  const fiber = Fiber.getCurrent();
  const scope = fiber && Context.getOrUndefined(fiber.context, McpInvocationContext);
  return scope?.threadGroups === true;
};

/** `McpSchema.EnabledWhen` for tools that need another node, for a thread on a server in a group. */
export const hiddenWithoutNodeGroup = (): boolean => {
  const fiber = Fiber.getCurrent();
  const scope = fiber && Context.getOrUndefined(fiber.context, McpInvocationContext);
  return scope?.nodeGroup === true && scope.thread !== undefined;
};

/** `McpSchema.EnabledWhen` for tools that act on the thread's forge, hidden where it has none. */
export const hiddenWithoutForge = (): boolean => {
  const fiber = Fiber.getCurrent();
  const scope = fiber && Context.getOrUndefined(fiber.context, McpInvocationContext);
  return scope?.forge !== false;
};

const missingCapability = (
  invocation: McpInvocationScope,
  capability: McpCapability,
): McpCapabilityUnavailableError =>
  new McpCapabilityUnavailableError({
    capability,
    environmentId: invocation.environmentId,
    ...(invocation.thread === undefined
      ? {}
      : {
          threadId: invocation.thread.threadId,
          providerSessionId: invocation.thread.providerSessionId,
          providerInstanceId: invocation.thread.providerInstanceId,
        }),
  });

export const requireMcpCapability = (
  capability: McpCapability,
): Effect.Effect<McpInvocationScope, McpCapabilityUnavailableError, McpInvocationContext> =>
  McpInvocationContext.pipe(
    Effect.filterOrFail(
      (invocation) => invocation.capabilities.has(capability),
      (invocation) => missingCapability(invocation, capability),
    ),
    Effect.withSpan("mcp.requireCapability"),
  );

const threadCallerRequired = (operation: string) =>
  new OrchestratorMcpFailure({
    code: "thread_credential_required",
    message: `${operation} acts as the calling rs3 thread, so it needs an agent running inside rs3. This MCP client signed in from outside a thread.`,
  });

export type McpThreadInvocationScope = McpInvocationScope & { readonly thread: McpThreadCaller };

export const requireThreadScope = (scope: McpInvocationScope, operation: string) =>
  scope.thread === undefined
    ? Effect.fail(threadCallerRequired(operation))
    : Effect.succeed(scope as McpThreadInvocationScope);
