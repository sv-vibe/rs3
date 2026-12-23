import { useMessages, msg } from "gt-react";
import { thrownErrorMessage } from "@t3tools/client-runtime/errors";

import type { ToolCallDiffTarget } from "../../diffPanelStore";
import type { EnvironmentProject } from "@t3tools/client-runtime/state/shell";
import { formatFilePathForClipboard } from "@t3tools/client-runtime/media-actions";
import { resolveWorkspaceFilePath } from "@t3tools/shared/path";
import { useStableCallback } from "../../hooks/useStableCallback";
import { writeTextToClipboard } from "../../hooks/useCopyToClipboard";
import { type ScopedThreadRef } from "@t3tools/contracts";
import { scopeThreadRef } from "@t3tools/client-runtime/environment";
import { sideThreadComposer, sideThreadKindOf } from "@t3tools/client-runtime/side-thread";
import { readThreadShell } from "../../state/entities";
import { scopedThreadKey } from "@t3tools/client-runtime/environment";
import { useDiffPanelStore } from "../../diffPanelStore";
import { type ThreadPanelPresentation } from "../../rightPanelLayout";
import {
  selectThreadPanelOpen,
  selectThreadRightPanelState,
  type FileTabMode,
  type RightPanelSurface,
  useRightPanelStore,
  withPullRequestUrlHost,
} from "../../rightPanelStore";
import { closeRightPanel } from "../../lib/closeRightPanel";
import { requestWorkspaceContentFocus, requestWorkspaceFocus } from "../../lib/workspaceFocus";
import { focusActivePanelTerminal, focusTerminal } from "../../lib/terminalFocus";
import { useOwnerWindow } from "../../lib/ownerWindow";
import type { threadPullRequestPanelTarget } from "../pullRequest/pullRequestDetail.logic";
import { stackedThreadToast, toastManager } from "../ui/toast";
import type { ChatShortcutCommands } from "./useChatShortcuts";
interface RightPanelActionsInput {
  readonly activeThreadRef: ScopedThreadRef | null;
  readonly activeProject: EnvironmentProject | null;
  readonly pullRequestPanelTarget: ReturnType<typeof threadPullRequestPanelTarget> | null;
  readonly threadPanelPresentation: ThreadPanelPresentation;
  readonly isServerThread: boolean;
  /** The thread has a diff to show: a Git folder, or turns that changed tracked repositories. */
  readonly diffAvailable: boolean;
  readonly diffOpen: boolean;
  readonly rightPanelOpen: boolean;
  readonly canMaximizeRightPanel: boolean;
  readonly rightPanelMaximized: boolean;
  readonly supportsPullRequests: boolean;
  readonly pullRequestsSurfaceAvailable: boolean;
  readonly subagentsSurfaceAvailable: boolean;
  readonly gitCwd: string | null;
  readonly activeProjectCwd: string | null;
  readonly onDiffPanelOpen: (() => void) | undefined;
}

/**
 * Opening, closing, and arranging the right panel's surfaces: diff, files, pull requests, and
 * terminal tabs.
 */
export function useRightPanelActions(input: RightPanelActionsInput) {
  const m = useMessages();
  const {
    activeThreadRef,
    activeProject,
    pullRequestPanelTarget,
    threadPanelPresentation,
    isServerThread,
    diffAvailable,
    diffOpen,
    rightPanelOpen,
    canMaximizeRightPanel,
    rightPanelMaximized,
    supportsPullRequests,
    pullRequestsSurfaceAvailable,
    subagentsSurfaceAvailable,
    gitCwd,
    activeProjectCwd,
    onDiffPanelOpen,
  } = input;

  // The window that shows this chat, whose panel and focus these actions move.
  const view = useOwnerWindow();
  const onToggleDiff = () => {
    if (!activeThreadRef) return false;
    const { byThreadKey, open, close } = useRightPanelStore.getState();
    const { surfaces } = selectThreadRightPanelState(byThreadKey, activeThreadRef);
    // Without a Git diff, only a retained tool-call diff still has something to show.
    const retainsToolCallDiff =
      surfaces.some((surface) => surface.kind === "diff") &&
      useDiffPanelStore.getState().byThreadKey[scopedThreadKey(activeThreadRef)]?.kind ===
        "tool-call";
    if (!diffAvailable && !diffOpen && !retainsToolCallDiff) return false;
    if (diffOpen) return close(activeThreadRef);
    onDiffPanelOpen?.();
    open(activeThreadRef, "diff");
  };
  const onToggleDiffStable = useStableCallback(onToggleDiff);
  const addDiffSurface = () => {
    if (!activeThreadRef || !diffAvailable) return;
    useDiffPanelStore.getState().selectDefaultScope(activeThreadRef);
    useRightPanelStore.getState().open(activeThreadRef, "diff");
    onDiffPanelOpen?.();
  };
  const addDiffSurfaceStable = useStableCallback(addDiffSurface);
  const openChangesFromThreadPanel = () => {
    addDiffSurface();
  };
  const openChangesFromThreadPanelStable = useStableCallback(openChangesFromThreadPanel);
  const addFilesSurface = () => {
    if (!activeThreadRef || !activeProject) return;
    useRightPanelStore.getState().open(activeThreadRef, "files");
  };
  const addFilesSurfaceStable = useStableCallback(addFilesSurface);
  const addPullRequestsSurface = () => {
    if (!activeThreadRef || !pullRequestsSurfaceAvailable) return;
    useRightPanelStore.getState().open(activeThreadRef, "pull-requests");
  };
  const addPullRequestsSurfaceStable = useStableCallback(addPullRequestsSurface);
  const addSubagentsSurface = () => {
    if (!activeThreadRef || !subagentsSurfaceAvailable) return;
    useRightPanelStore.getState().open(activeThreadRef, "subagents");
  };
  const addSubagentsSurfaceStable = useStableCallback(addSubagentsSurface);
  const openFileSurface = (relativePath: string, tabMode?: FileTabMode) => {
    if (!activeThreadRef || !activeProject) return;
    useRightPanelStore.getState().openFile(activeThreadRef, relativePath, undefined, tabMode);
  };
  const openFileSurfaceStable = useStableCallback(openFileSurface);
  const keepFileSurface = (relativePath: string) => {
    if (!activeThreadRef) return;
    useRightPanelStore.getState().keepFile(activeThreadRef, relativePath);
  };
  const keepFileSurfaceStable = useStableCallback(keepFileSurface);
  const closePreviewPanel = () => {
    if (activeThreadRef) closeRightPanel(activeThreadRef);
  };
  const closePreviewPanelStable = useStableCallback(closePreviewPanel);
  const activateRightPanelSurface = (surface: RightPanelSurface) => {
    if (!activeThreadRef) return;
    useRightPanelStore.getState().activateSurface(activeThreadRef, surface.id);
    if (surface.kind === "terminal") {
      focusTerminal(activeThreadRef, surface.activeTerminalId);
    }
    if (surface.kind === "thread") {
      const kind = sideThreadKindOf(
        readThreadShell(scopeThreadRef(activeThreadRef.environmentId, surface.threadId)),
      );
      // A thread with no composer, or one not known yet, takes focus as any other tab does.
      requestWorkspaceFocus(
        kind !== null && sideThreadComposer(kind) === "composer"
          ? {
              area: "panel",
              selector: `[data-side-chat-pane="${CSS.escape(surface.threadId)}"] [data-workspace-area="composer"] [contenteditable="true"]`,
            }
          : { area: "panel" },
      );
    }
    if (surface.kind === "diff" && !diffOpen) {
      onDiffPanelOpen?.();
    }
  };
  const activateRightPanelSurfaceStable = useStableCallback(activateRightPanelSurface);
  const toggleRightPanel = () => {
    if (!activeThreadRef) return;
    if (rightPanelOpen) {
      closePreviewPanel();
      return;
    }
    useRightPanelStore.getState().toggleVisibility(activeThreadRef, view !== window);
    focusActivePanelTerminal(activeThreadRef);
  };
  const toggleRightPanelStable = useStableCallback(toggleRightPanel);
  const toggleThreadPanel = () => {
    if (!activeThreadRef) return;
    const store = useRightPanelStore.getState();
    if (threadPanelPresentation === "inline") {
      const open = selectThreadPanelOpen(
        store.threadPanelVisibilityByThreadKey,
        activeThreadRef,
        "inline",
      );
      if (!open) requestWorkspaceFocus({ area: "details" }, view.document);
      else if (view.document.activeElement?.closest('[data-workspace-area="details"]'))
        requestWorkspaceContentFocus(view.document);
    }
    store.toggleThreadPanel(activeThreadRef, threadPanelPresentation);
  };
  const toggleThreadPanelStable = useStableCallback(toggleThreadPanel);
  const toggleRightPanelMaximized = () => {
    if (!activeThreadRef) return;
    if (!rightPanelOpen) {
      // A closed panel opens straight into maximized.
      requestWorkspaceFocus({ area: "panel" }, view.document);
      useRightPanelStore.getState().requestMaximize(activeThreadRef);
      toggleRightPanel();
      return;
    }
    if (!canMaximizeRightPanel) return;
    if (!rightPanelMaximized) requestWorkspaceFocus({ area: "panel" }, view.document);
    useRightPanelStore.getState().setMaximized(activeThreadRef, !rightPanelMaximized);
  };
  const toggleRightPanelMaximizedStable = useStableCallback(toggleRightPanelMaximized);
  const moveRightPanelSurfaces = (surfaceIds: readonly string[], targetId: string) => {
    if (activeThreadRef)
      useRightPanelStore.getState().moveSurfaces(activeThreadRef, surfaceIds, targetId);
  };
  const moveRightPanelSurfacesStable = useStableCallback(moveRightPanelSurfaces);
  const copyRightPanelFilePath = (relativePath: string) => {
    const cwd = gitCwd ?? activeProjectCwd;
    const clipboardPath = formatFilePathForClipboard(
      cwd ? resolveWorkspaceFilePath(relativePath, cwd) : relativePath,
    );
    void writeTextToClipboard(clipboardPath).then(undefined, (error) => {
      toastManager.add(
        stackedThreadToast({
          type: "error",
          title: m(msg("Failed to copy path")),
          description: thrownErrorMessage(error, m) ?? m(msg("An error occurred.")),
        }),
      );
    });
  };
  const copyRightPanelFilePathStable = useStableCallback(copyRightPanelFilePath);
  const addPullRequestSurface = () => {
    if (!supportsPullRequests || activeThreadRef === null || pullRequestPanelTarget === null)
      return;
    useRightPanelStore
      .getState()
      .openPullRequest(activeThreadRef, withPullRequestUrlHost(pullRequestPanelTarget));
  };
  const addPullRequestSurfaceStable = useStableCallback(addPullRequestSurface);
  const onOpenToolDiffStable = useStableCallback((target: ToolCallDiffTarget) => {
    if (!isServerThread || !activeThreadRef) return;
    useDiffPanelStore.getState().selectToolCall(activeThreadRef, target);
    useRightPanelStore.getState().open(activeThreadRef, "diff");
    onDiffPanelOpen?.();
  });

  const shortcuts = {
    "rightPanel.toggle": () => toggleRightPanel(),
    "rightPanel.toggleMaximized": ({ event }) => {
      if (!event.repeat) toggleRightPanelMaximized();
    },
    "threadPanel.toggle": () => toggleThreadPanel(),
    "diff.toggle": () => onToggleDiff(),
  } satisfies ChatShortcutCommands;

  return {
    shortcuts,
    activateRightPanelSurfaceStable,
    addDiffSurfaceStable,
    addFilesSurfaceStable,
    addPullRequestSurfaceStable,
    addPullRequestsSurfaceStable,
    addSubagentsSurfaceStable,
    closePreviewPanelStable,
    copyRightPanelFilePathStable,
    keepFileSurfaceStable,
    moveRightPanelSurfacesStable,
    onOpenToolDiffStable,
    onToggleDiffStable,
    openChangesFromThreadPanelStable,
    openFileSurfaceStable,
    toggleRightPanelMaximizedStable,
    toggleRightPanelStable,
    toggleThreadPanelStable,
  };
}
