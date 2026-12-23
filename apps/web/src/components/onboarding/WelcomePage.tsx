import { useAtomValue } from "@effect/atom-react";
import type {
  EnvironmentId,
  ProjectId,
  ProviderInstanceId,
  ScopedProjectRef,
  ServerConfig,
  ServerProvider,
} from "@t3tools/contracts";

import { scopeProjectRef, scopeThreadRef } from "@t3tools/client-runtime/environment";
import { resolveProviderInstanceDisplayName as agentName } from "@t3tools/client-runtime/state/provider-instance-display";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "@t3tools/client-runtime/state/runtime";
import {
  AuthProvidersManageScope,
  AuthTerminalOperateScope,
  CommandId,
  AuthOrchestrationOperateScope,
  isManagedDriverAllowed,
  ProviderDriverKind,
  ThreadId,
  withProviderUsageAccess,
} from "@t3tools/contracts";
import { Link, useBlocker } from "@tanstack/react-router";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { Atom } from "effect/reactivity";
import {
  CheckIcon,
  ChevronDownIcon,
  ChevronRightIcon,
  FolderSearchIcon,
  PlusIcon,
  SmartphoneIcon,
  TerminalIcon,
} from "lucide-react";
import { msg, T, useGT, useLocale, useMessages, Var, plural, part } from "gt-react";
import { useEffect, useEffectEvent, useId, useRef, useState, type ReactNode } from "react";

import { TYPOGRAPHY_ADVANCED_STORAGE_KEY } from "../../appearanceFonts";
import { MOBILE_APP_URL } from "../../branding";
import { isElectron } from "../../env";
import { useLocalStorage } from "../../hooks/useLocalStorage";
import { usePersistEnvironmentProviderInstanceMutation } from "../../hooks/useSettings";

import { workspaceAreaProps } from "../../lib/workspaceFocus";

import { completeOnboarding } from "../../onboarding/firstRun";
import { resolveOnboardingProviderLoginCommand } from "../../onboarding/providerReadiness.logic";
import {
  groupWelcomeAgents,
  isBrokenVersion,
  isFirstClassAgentDriver,
  turnedOnInstance,
  welcomeAgentState,
} from "../../onboarding/welcomePage.logic";
import { newProjectId, randomUUID } from "../../lib/utils";
import { readProjects, useProjects, waitForProject } from "../../state/entities";
import { useEnvironmentIdentities, usePrimaryEnvironmentId } from "../../state/environments";
import { managedInstanceLocks, useManagedPolicy } from "../../state/managedPolicy";
import { appAtomRegistry } from "../../rpc/atomRegistry";
import { projectEnvironment } from "../../state/projects";
import { environmentProvidersIgnoringCheckedAtAtom, serverEnvironment } from "../../state/server";
import {
  readEnvironmentScope,
  useEnvironmentScope,
  useEnvironmentsWithScope,
} from "../../state/session";
import { terminalEnvironment } from "../../state/terminal";
import { useThreadRunningTerminalIds } from "../../state/terminalSessions";
import { useAtomCommand } from "../../state/use-atom-command";
import { getProviderSummary } from "../settings/providerStatus";
import { AddProviderInstanceDialog } from "../settings/AddProviderInstanceDialog";
import { useDesktopCliCommand } from "../settings/CliCommandSettingsRow";
import { TerminalViewport } from "../ThreadTerminalDrawer";
import { ProviderInstanceIcon } from "../chat/ProviderInstanceIcon";
import { AgentRowLayout, ReadyMark, RowIcon } from "./WelcomeAgentSetup";
import { Button, InlineButton } from "../ui/button";
import { Checkbox } from "../ui/checkbox";
import { Collapsible, CollapsiblePanel, CollapsibleTrigger } from "../ui/collapsible";
import { QRCodeSvg } from "../ui/qr-code";
import { ScrollArea } from "../ui/scroll-area";
import { SidebarInset } from "../ui/sidebar";
import { toastManager } from "../ui/toast";
import { WorkspacePageHeader } from "../WorkspacePageHeader";
import { cn } from "../../lib/utils";
import { formatCompactRelativeTime } from "@t3tools/client-runtime/relative-time";
import { SharedTooltipTrigger } from "../ui/shared-tooltip";

const AGENT_ONBOARDING_THREAD_ID = ThreadId.make("onboarding-agent-setup");
export function WelcomePage({
  environmentId,
  onDone,
  onCancel,
  reviewProjects = false,
  setupInstanceId,
}: {
  readonly environmentId: EnvironmentId;
  readonly onDone: (projectRef?: ScopedProjectRef) => void | Promise<void>;
  // Leaves without importing or finishing setup, such as back to Settings.
  readonly onCancel?: (() => void) | undefined;
  readonly reviewProjects?: boolean;
  // An agent to start setting up on arrival, such as from a chat banner's Set up button.
  readonly setupInstanceId?: ProviderInstanceId | undefined;
}) {
  const environments = useEnvironmentIdentities();
  const gt = useGT();
  const label =
    environments.find((environment) => environment.environmentId === environmentId)?.label ??
    gt`this computer`;
  const { readyCount } = useWelcomeAgents(environmentId);
  const agentReady = readyCount > 0;
  // Projects and the phone wait for an agent, unless Settings opened the page to import projects.
  const projectsOpen = agentReady || reviewProjects;
  // The phone and `t3` on PATH belong to the primary computer, so only it offers them.
  const isPrimary = usePrimaryEnvironmentId() === environmentId;

  const [isStarting, setIsStarting] = useState(false);
  const holdPageRef = useRef(false);
  useBlocker({
    shouldBlockFn: () => {
      if (!holdPageRef.current) return false;
      toastManager.add({
        id: "welcome-finishing",
        type: "info",
        title: gt`Finishing setup`,
        description: gt`One moment.`,
      });
      return true;
    },
    // Electron cancels a quit silently when unload is blocked. A later visit resumes the import.
    enableBeforeUnload: false,
  });
  const finishingPromiseRef = useRef<Promise<boolean> | null>(null);
  const completionErrorToastIdRef = useRef<ReturnType<typeof toastManager.add> | null>(null);
  const finish = () => {
    if (finishingPromiseRef.current !== null) return finishingPromiseRef.current;
    if (completionErrorToastIdRef.current !== null) {
      toastManager.close(completionErrorToastIdRef.current);
      completionErrorToastIdRef.current = null;
    }

    holdPageRef.current = true;
    const completion = completeOnboarding()
      .then(async () => {
        if (completionErrorToastIdRef.current !== null) {
          toastManager.close(completionErrorToastIdRef.current);
          completionErrorToastIdRef.current = null;
        }
        // Release before onDone so its own navigation is not blocked.
        holdPageRef.current = false;
        await onDone();
        return true;
      })
      .catch(() => {
        holdPageRef.current = false;
        const errorToast = {
          type: "error",
          title: gt`Could not finish setup`,
          description: gt`Your settings could not be saved. Try again.`,
        } as const;
        if (completionErrorToastIdRef.current === null) {
          completionErrorToastIdRef.current = toastManager.add(errorToast);
        } else {
          toastManager.update(completionErrorToastIdRef.current, errorToast);
        }
        return false;
      })
      .finally(() => {
        if (finishingPromiseRef.current === completion) {
          finishingPromiseRef.current = null;
        }
      });
    finishingPromiseRef.current = completion;
    return completion;
  };
  const start = () => {
    setIsStarting(true);
    void finish().finally(() => setIsStarting(false));
  };
  const cancelable = onCancel !== undefined;
  const cancel = useEffectEvent((event: KeyboardEvent) => {
    if (event.key !== "Escape" || event.defaultPrevented || event.isComposing) return;
    if (isStarting || holdPageRef.current) return;
    onCancel?.();
  });
  // On window so popups and the sign-in terminal, which handle Escape on document, go first.
  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- listens for Escape anywhere on the page, including with nothing focused
  useEffect(() => {
    if (!cancelable) return;
    window.addEventListener("keydown", cancel);
    return () => window.removeEventListener("keydown", cancel);
  }, [cancelable]);

  return (
    <SidebarInset
      {...workspaceAreaProps("home", 1, gt`Welcome`)}
      role="main"
      className="h-dvh min-h-0 overflow-hidden overscroll-y-none"
    >
      <div className="flex min-h-0 min-w-0 flex-1 flex-col bg-background">
        {/* The desktop window only moves where CSS opts in, so keep a titlebar strip. */}
        {isElectron ? <WorkspacePageHeader electron /> : null}
        <div className="min-h-0 flex-1 overflow-y-auto scrollbar-gutter-both">
          <div className="mx-auto flex min-h-full w-full max-w-3xl flex-col px-6 pt-12 pb-8 sm:pt-20">
            <AgentsSection
              environmentId={environmentId}
              label={label}
              isPrimary={isPrimary}
              setupInstanceId={setupInstanceId}
            />

            <div className="mt-6 flex flex-wrap items-center justify-between gap-3">
              <span />
              <div className="flex items-center gap-3">
                {onCancel === undefined ? null : (
                  <InlineButton tone="muted" disabled={isStarting} onClick={onCancel}>
                    <T context="verb, leaves without importing">Back</T>
                  </InlineButton>
                )}
                {agentReady ? null : (
                  <InlineButton tone="muted" disabled={isStarting} onClick={start}>
                    <T>Start without an agent</T>
                  </InlineButton>
                )}
                <Button disabled={!agentReady || isStarting} onClick={start}>
                  {isStarting ? gt`Starting…` : gt`Start`}
                </Button>
              </div>
            </div>
          </div>
        </div>
      </div>
    </SidebarInset>
  );
}

/** A bright first sentence and a muted second one, as on the phone's Welcome. */
function WelcomeHeadline({
  readyCount,
  label,
  action,
}: {
  readonly readyCount: number;
  // Another computer's name; the primary computer needs none.
  readonly label: string | null;
  // Sits at the end of the headline, such as Set up all.
  readonly action: ReactNode;
}) {
  const gt = useGT();
  const [bright, muted] =
    readyCount > 0
      ? [
          gt`You're set.`,
          gt`${plural(
            { count: readyCount },
            {
              one: part`${{ count: readyCount }} agent ready.`,
              other: part`${{ count: readyCount }} agents ready.`,
            },
          )}`,
        ]
      : [
          label === null
            ? gt`Set up your agents.`
            : gt`Set up your agents on ${{ computer: label }}.`,
          gt`Connect OpenCode to get started.`,
        ];
  return (
    <div className="flex flex-wrap items-center justify-between gap-3">
      <h1 className="text-2xl font-semibold tracking-tight text-foreground">
        {bright} <span className="text-muted-foreground">{muted}</span>
      </h1>
      {action}
    </div>
  );
}

// Each part of the page is one band: its label on the left, its rows on the right.
function WelcomeSection({
  title,
  children,
}: {
  readonly title: string;
  readonly children: ReactNode;
}) {
  return (
    <section className="grid gap-x-10 border-b border-border/60 py-4 sm:grid-cols-[6rem_minmax(0,1fr)]">
      <div className="flex items-center justify-between gap-2 sm:flex-col sm:items-start sm:justify-start">
        <h2 className="text-sm leading-10 text-muted-foreground">{title}</h2>
      </div>
      <div className="min-w-0">{children}</div>
    </section>
  );
}

interface AgentTerminalSession {
  readonly environmentId: EnvironmentId;
  readonly providerInstanceId: ServerProvider["instanceId"];
  readonly agent: string;
  readonly cwd: string;
  readonly command: string;
  readonly keybindings: ServerConfig["keybindings"];
}

type WelcomeServerConfig = Pick<ServerConfig, "environment" | "managedPolicy" | "settings">;

const welcomeServerConfigAtom = Atom.family((environmentId: EnvironmentId) =>
  Atom.make((get): WelcomeServerConfig | null => {
    const config = get(serverEnvironment.configValueAtom(environmentId));
    if (config === null) return null;
    const previous = Option.getOrNull(get.self<WelcomeServerConfig | null>());
    if (
      previous !== null &&
      previous.environment === config.environment &&
      previous.managedPolicy === config.managedPolicy &&
      previous.settings === config.settings
    ) {
      return previous;
    }
    return {
      environment: config.environment,
      settings: config.settings,
      ...(config.managedPolicy !== undefined ? { managedPolicy: config.managedPolicy } : {}),
    };
  }).pipe(Atom.withLabel(`web-welcome-server-config:${environmentId}`)),
);

function terminalCommandFor(provider: ServerProvider, serverConfig: WelcomeServerConfig | null) {
  if (serverConfig === null) return null;
  const os = serverConfig.environment.platform.os;
  if (provider.installed) {
    return resolveOnboardingProviderLoginCommand(provider, serverConfig.settings, os);
  }
  return null;
}

// Shared by the page (to enable Start) and the agents section, so both agree on what is ready.
function useWelcomeAgents(environmentId: EnvironmentId) {
  const providers = useAtomValue(environmentProvidersIgnoringCheckedAtAtom(environmentId));
  const serverConfig = useAtomValue(welcomeServerConfigAtom(environmentId));
  const managedPolicy = serverConfig?.managedPolicy;
  return {
    providers,
    serverConfig,
    ...groupWelcomeAgents(providers, serverConfig?.settings, agentName, (provider) =>
      isManagedDriverAllowed(managedPolicy, provider.driver),
    ),
  };
}

function AgentsSection({
  environmentId,
  label,
  isPrimary,
  setupInstanceId,
}: {
  readonly environmentId: EnvironmentId;
  readonly label: string;
  readonly isPrimary: boolean;
  readonly setupInstanceId: ProviderInstanceId | undefined;
}) {
  const { serverConfig, checking, readyCount, firstClass, found, available } =
    useWelcomeAgents(environmentId);
  const gt = useGT();
  const m = useMessages();
  const managedPolicy = useManagedPolicy(environmentId);
  const refreshProviders = useAtomCommand(serverEnvironment.refreshProviders, {
    reportFailure: false,
  });
  const persistProviderInstance = usePersistEnvironmentProviderInstanceMutation(environmentId);
  const canOperateTerminal = useEnvironmentScope(environmentId, AuthTerminalOperateScope);
  const canManageProviders = useEnvironmentScope(environmentId, AuthProvidersManageScope);
  const [terminalSession, setTerminalSession] = useState<AgentTerminalSession | null>(null);
  const [addingProvider, setAddingProvider] = useState(false);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- asks the environment to refresh its provider list when the environment changes
  useEffect(() => {
    void refreshProviders({ environmentId, input: {} });
  }, [environmentId, refreshProviders]);
  const settings = serverConfig?.settings;
  const stateOf = (provider: ServerProvider) => welcomeAgentState(provider, settings);
  // Set up reads the computer's latest config, since it can run long after a render.
  const readConfig = () => appAtomRegistry.get(serverEnvironment.configValueAtom(environmentId));

  const openTerminal = (provider: ServerProvider) => {
    const config = readConfig();
    const command = terminalCommandFor(provider, config);
    if (
      command === null ||
      config === null ||
      !readEnvironmentScope(environmentId, AuthTerminalOperateScope)
    ) {
      return;
    }
    setTerminalSession({
      environmentId,
      providerInstanceId: provider.instanceId,
      agent: agentName(provider),
      cwd: config.cwd,
      command,
      keybindings: config.keybindings,
    });
  };

  const turnOn = async (provider: ServerProvider) => {
    const config = readConfig();
    if (config === null) return false;
    const instance = config.settings.providerInstances[provider.instanceId] ?? {
      driver: provider.driver,
    };
    const result = await persistProviderInstance({
      operation: "upsert",
      instanceId: provider.instanceId,
      instance: turnedOnInstance(instance),
    });
    if (result._tag === "Failure") {
      if (!isAtomCommandInterrupted(result)) {
        const cause = squashAtomCommandFailure(result);
        toastManager.add({
          type: "error",
          title: gt`Could not turn on ${{ agent: agentName(provider) }}`,
          ...(cause instanceof Error ? { description: cause.message } : {}),
        });
      }
      return false;
    }
    void refreshProviders({ environmentId, input: { instanceId: provider.instanceId } });
    return true;
  };
  const settingsAction = (provider: ServerProvider, actionLabel: string) => (
    <Button
      size="xs"
      variant="outline"
      aria-label={gt`${{ action: actionLabel }}: ${{ agent: agentName(provider) }}`}
      render={
        <Link
          to="/settings/providers"
          search={{ environmentId, instanceId: provider.instanceId }}
        />
      }
    >
      {actionLabel}
    </Button>
  );

  const actionFor = (provider: ServerProvider) => {
    const state = stateOf(provider);
    const name = agentName(provider);
    if (state === "disabled") {
      return (
        <Button
          size="xs"
          variant="outline"
          aria-label={gt`Turn on: ${{ agent: name }}`}
          disabled={!canManageProviders || serverConfig === null}
          onClick={() => void turnOn(provider)}
        >
          <T>Turn on</T>
        </Button>
      );
    }
    // Settings updates a broken CLI the way it was installed, including a custom binary path.
    if (isBrokenVersion(provider))
      return settingsAction(provider, gt({ context: "verb, updates an agent CLI" })`Update`);
    if (state === "signIn" && terminalCommandFor(provider, serverConfig)) {
      return (
        <TerminalAction
          name={name}
          disabled={
            terminalSession?.providerInstanceId === provider.instanceId ||
            serverConfig === null ||
            !canOperateTerminal
          }
          onClick={() => openTerminal(provider)}
        />
      );
    }
    return settingsAction(
      provider,
      state === "signIn" ? gt`Sign in` : state === "attention" ? gt`Details` : gt`Set up`,
    );
  };

  const agents = [...firstClass, ...found, ...available].filter(
    (provider) => provider.driver === "opencode",
  );
  return (
    <>
      <WelcomeHeadline readyCount={readyCount} label={isPrimary ? null : label} action={null} />
      <WelcomeSection title={gt`Agents`}>
        {agents.map((provider) => (
          <AgentRow
            key={provider.instanceId}
            provider={provider}
            state={stateOf(provider)}
            action={actionFor(provider)}
          />
        ))}
        {canManageProviders &&
        isManagedDriverAllowed(managedPolicy, ProviderDriverKind.make("opencode")) ? (
          <Button size="sm" variant="outline" onClick={() => setAddingProvider(true)}>
            <T>Add OpenCode instance</T>
          </Button>
        ) : null}
        {isPrimary ? <CliPathSetup /> : null}
        {terminalSession !== null ? (
          <AgentInstallTerminal
            key={`${terminalSession.environmentId}:${terminalSession.providerInstanceId}:${terminalSession.command}`}
            session={terminalSession}
            onCommandFinished={() =>
              void refreshProviders({
                environmentId,
                input: { instanceId: terminalSession.providerInstanceId },
              })
            }
            onClose={() => setTerminalSession(null)}
          />
        ) : null}
        {addingProvider ? (
          <AddProviderInstanceDialog
            open
            environmentId={environmentId}
            environmentLabel={label}
            onOpenChange={setAddingProvider}
            onCreated={() => void refreshProviders({ environmentId, input: {} })}
          />
        ) : null}
      </WelcomeSection>
    </>
  );
}
function TerminalAction({
  name,
  disabled,
  onClick,
}: {
  readonly name: string;
  readonly disabled: boolean;
  readonly onClick: () => void;
}) {
  const gt = useGT();
  const label = gt`Sign in`;
  return (
    <Button
      size="xs"
      variant="outline"
      aria-label={gt`${{ action: label }}: ${{ agent: name }}`}
      disabled={disabled}
      onClick={onClick}
    >
      <TerminalIcon className="size-3.5" />
      {label}
    </Button>
  );
}

function AgentRow({
  provider,
  state,
  action,
  compact = false,
}: {
  readonly provider: ServerProvider;
  readonly state: ReturnType<typeof welcomeAgentState>;
  readonly action?: ReactNode;
  // A row in the "Add more agents" grid: the button carries the state, so no detail line.
  readonly compact?: boolean;
}) {
  const messages = useMessages();
  const brokenMessage = isBrokenVersion(provider)
    ? (provider.compatibilityAdvisory?.message ?? null)
    : null;
  const detail =
    compact || state === "ready" || state === "checking"
      ? null
      : state === "attention"
        ? (provider.unavailableReason ??
          brokenMessage ??
          provider.message ??
          getProviderSummary(provider, messages).headline)
        : (brokenMessage ?? getProviderSummary(provider, messages).headline);
  return (
    <AgentRowLayout
      provider={provider}
      compact={compact}
      detail={detail}
      trailing={
        state === "ready" ? (
          <ReadyMark />
        ) : state === "checking" ? (
          <span className="text-xs text-muted-foreground">
            <T>Checking…</T>
          </span>
        ) : (
          action
        )
      }
    />
  );
}

function AgentInstallTerminal({
  session,
  onCommandFinished,
  onClose,
}: {
  readonly session: AgentTerminalSession;
  readonly onCommandFinished: () => void;
  readonly onClose: () => void;
}) {
  const { agent, command, cwd, environmentId, keybindings, providerInstanceId } = session;
  const canOperateTerminal = useEnvironmentScope(environmentId, AuthTerminalOperateScope);
  const gt = useGT();
  const [advancedTypography] = useLocalStorage(
    TYPOGRAPHY_ADVANCED_STORAGE_KEY,
    false,
    Schema.Boolean,
  );
  const openTerminal = useAtomCommand(terminalEnvironment.open, { reportFailure: false });
  const writeTerminal = useAtomCommand(terminalEnvironment.write, { reportFailure: false });
  const closeTerminal = useAtomCommand(terminalEnvironment.close, { reportFailure: false });
  const setupQueueRef = useRef(Promise.resolve());
  const setupGenerationRef = useRef(0);
  const activeSetupGenerationRef = useRef<number | null>(null);
  const [terminalId] = useState(() => `onboarding-${providerInstanceId}-${randomUUID()}`);
  const threadRef = scopeThreadRef(environmentId, AGENT_ONBOARDING_THREAD_ID);
  const [setupAttempt, setSetupAttempt] = useState(0);
  const [setupState, setSetupState] = useState<
    "preparing" | "ready" | "openFailed" | "writeFailed"
  >("preparing");
  const terminalReady = setupState === "ready" || setupState === "writeFailed";
  const commandRunning = useThreadRunningTerminalIds({
    environmentId,
    threadId: AGENT_ONBOARDING_THREAD_ID,
  }).includes(terminalId);
  const commandStartedRef = useRef(false);
  const handleCommandFinished = useEffectEvent(onCommandFinished);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- the shell stays open after an install or sign-in, so its command exiting is the only signal to check the agent again
  useEffect(() => {
    if (commandRunning) {
      commandStartedRef.current = true;
    } else if (commandStartedRef.current) {
      commandStartedRef.current = false;
      handleCommandFinished();
    }
  }, [commandRunning]);

  // StrictMode can finish a cancelled open after replacement setup; it must not close or pre-type into that
  // session.
  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- opens the setup PTY, types the command into it, and closes it on cleanup
  useEffect(() => {
    const generation = setupGenerationRef.current + 1;
    setupGenerationRef.current = generation;
    activeSetupGenerationRef.current = generation;
    // oxlint-disable-next-line react/set-state-in-effect -- A retry or a new command reopens the terminal, which shows as preparing until the open settles.
    setSetupState("preparing");

    setupQueueRef.current = setupQueueRef.current.then(async () => {
      if (activeSetupGenerationRef.current !== generation) return;
      if (!readEnvironmentScope(environmentId, AuthTerminalOperateScope)) {
        setSetupState("openFailed");
        return;
      }
      const opened = await openTerminal({
        environmentId,
        input: {
          threadId: AGENT_ONBOARDING_THREAD_ID,
          terminalId,
          cwd,
          providerInstanceId,
        },
      });
      if (opened._tag !== "Success") {
        if (activeSetupGenerationRef.current === generation) setSetupState("openFailed");
        return;
      }

      if (activeSetupGenerationRef.current !== generation) return;
      if (!readEnvironmentScope(environmentId, AuthTerminalOperateScope)) {
        setSetupState("writeFailed");
        return;
      }

      const wrote = await writeTerminal({
        environmentId,
        input: { threadId: AGENT_ONBOARDING_THREAD_ID, terminalId, data: command },
      });
      if (activeSetupGenerationRef.current !== generation) return;
      setSetupState(wrote._tag === "Success" ? "ready" : "writeFailed");
    });

    // Revocation leaves the PTY running; close only while terminal access remains.
    return () => {
      if (activeSetupGenerationRef.current === generation) {
        activeSetupGenerationRef.current = null;
      }
      setupQueueRef.current = setupQueueRef.current.then(async () => {
        if (!readEnvironmentScope(environmentId, AuthTerminalOperateScope)) return;
        await closeTerminal({
          environmentId,
          input: { threadId: AGENT_ONBOARDING_THREAD_ID, terminalId, deleteHistory: true },
        });
      });
    };
  }, [
    closeTerminal,
    command,
    cwd,
    environmentId,
    openTerminal,
    providerInstanceId,
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- Retry bumps setupAttempt to open the terminal again.
    setupAttempt,
    terminalId,
    writeTerminal,
  ]);

  return (
    <div
      data-thread-terminal-drawer
      className="mt-4 overflow-hidden rounded-lg border border-border/70 bg-background text-foreground"
    >
      <div className="flex items-center justify-between border-b border-border/60 bg-background/60 px-3 py-1.5">
        <span className="text-2xs font-medium text-muted-foreground">
          {!canOperateTerminal ? (
            gt`This connection cannot control terminals.`
          ) : setupState === "writeFailed" ? (
            <T>
              Run{" "}
              <code className="rounded bg-muted px-1 font-mono">
                <Var>{command}</Var>
              </code>{" "}
              in this terminal.
            </T>
          ) : setupState === "ready" ? (
            gt`Review the command, then press Enter to run it.`
          ) : setupState === "openFailed" ? (
            gt`Could not open the setup terminal.`
          ) : (
            gt`Preparing command...`
          )}
        </span>
        <div className="flex items-center gap-1">
          {setupState === "openFailed" ? (
            <Button
              size="xs"
              variant="ghost"
              disabled={!canOperateTerminal}
              onClick={() => {
                if (readEnvironmentScope(environmentId, AuthTerminalOperateScope)) {
                  setSetupAttempt((value) => value + 1);
                }
              }}
            >
              <T>Retry</T>
            </Button>
          ) : null}
          <Button size="xs" variant="ghost-muted" onClick={onClose}>
            <T>Close</T>
          </Button>
        </div>
      </div>
      <div className="h-64">
        {terminalReady ? (
          <TerminalViewport
            threadRef={threadRef}
            threadId={AGENT_ONBOARDING_THREAD_ID}
            terminalId={terminalId}
            terminalLabel={gt`Set up ${{ agent }}`}
            cwd={cwd}
            providerInstanceId={providerInstanceId}
            advancedTypography={advancedTypography}
            onSessionExited={onClose}
            autoFocus
            visible
            keybindings={keybindings}
          />
        ) : null}
      </div>
    </div>
  );
}

function CliPathSetup() {
  const { state, busy, run } = useDesktopCliCommand();
  const setup = state?.pathSetup;
  if (!setup) return null;
  return (
    <div className="flex min-h-10 items-center gap-3">
      <RowIcon>
        <TerminalIcon className="size-4" />
      </RowIcon>
      <p className="min-w-0 flex-1 text-sm text-muted-foreground">
        {setup.added ? (
          <T>
            Added to <Var>{setup.file}</Var>. Open a new terminal to use{" "}
            <code className="font-mono">t3</code>.
          </T>
        ) : (
          <T>
            Use <code className="font-mono">t3</code> from any terminal. Adds one line to{" "}
            <Var>{setup.file}</Var>.
          </T>
        )}
      </p>
      {setup.added ? null : (
        <Button size="xs" variant="outline" disabled={busy} onClick={() => run("addToPath")}>
          <T>Add to PATH</T>
        </Button>
      )}
    </div>
  );
}
