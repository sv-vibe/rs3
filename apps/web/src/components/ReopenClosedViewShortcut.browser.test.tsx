import { EnvironmentId } from "@t3tools/contracts";
import type { ResolvedKeybindingsConfig } from "@t3tools/contracts";
import { DEFAULT_RESOLVED_KEYBINDINGS } from "@t3tools/shared/keybindings";
import {
  createMemoryHistory,
  createRootRoute,
  createRoute,
  createRouter,
  Outlet,
  RouterProvider,
} from "@tanstack/react-router";
import * as Cause from "effect/Cause";
import { AsyncResult, type Atom } from "effect/reactivity";
import { describe, expect, it, vi } from "vite-plus/test";

import { act, render } from "../../test/render";

const state = vi.hoisted(() => ({
  keybindings: [] as ResolvedKeybindingsConfig,
  params: {} as Record<string, string>,
  workspaceAvailable: true,
  navigate: vi.fn(),
  toast: vi.fn(),
  workflowIds: ["remote"],
  shellLive: true,
}));

vi.mock(import("./workflows/useWorkflowEnvironmentIds"), () => ({
  readWorkflowEnvironmentIds: () => state.workflowIds.map((id) => EnvironmentId.make(id)),
}));
vi.mock(import("@effect/atom-react"), async (original) => ({
  ...(await original()),
  useAtomValue: (() => state.keybindings) as never,
}));
vi.mock(import("@tanstack/react-router"), async (original) => ({
  ...(await original()),
  useNavigate: (() => state.navigate) as never,
  useParams: (() => state.params) as never,
}));
vi.mock(import("../state/use-atom-command"), async (original) => ({
  ...(await original()),
  useAtomCommand: ((command: unknown) => command) as never,
}));
vi.mock(import("../connection/catalog"), async (original) => {
  const actual = await original();
  const { Atom } = await import("effect/reactivity");
  return {
    ...actual,
    environmentCatalog: {
      ...actual.environmentCatalog,
      catalogValueAtom: Atom.make({
        isReady: true,
        entries: new Map([["remote", { target: { _tag: "DirectConnectionTarget" } }]]),
      }) as never,
    },
  };
});
vi.mock(import("../state/shell"), async (original) => {
  const actual = await original();
  const { Atom } = await import("effect/reactivity");
  const live = Atom.make({ status: "live" });
  const connecting = Atom.make({ status: "connecting" });
  return {
    ...actual,
    environmentShell: {
      ...actual.environmentShell,
      stateValueAtom: (() => (state.shellLive ? live : connecting)) as never,
    },
  };
});
vi.mock(import("../state/server"), async (original) => {
  const actual = await original();
  const { Atom } = await import("effect/reactivity");
  const workflows = Atom.keepAlive(Atom.make<unknown>(null));
  return {
    ...actual,
    serverEnvironment: {
      ...actual.serverEnvironment,
      workflowsLive: (() => workflows) as never,
    },
  };
});
vi.mock(import("../state/entities"), async (original) => ({
  ...(await original()),
  readThreadShell: (() => ({ projectId: "project-1", worktreePath: null })) as never,
  readProject: (() =>
    state.workspaceAvailable ? { workspaceRoot: "/work/project" } : null) as never,
}));
vi.mock(import("./ui/toast"), async (original) => {
  const actual = await original();
  return { ...actual, toastManager: { ...actual.toastManager, add: state.toast } };
});

import { useClosedViewStore } from "../closedViewStore";
import { appAtomRegistry } from "../rpc/atomRegistry";
import { serverEnvironment } from "../state/server";
import { PULL_REQUESTS_PANEL_REF, useRightPanelStore } from "../rightPanelStore";
import { useTerminalUiStateStore } from "../terminalUiStateStore";
import { writePullRequestListPreferences } from "./pullRequest/pullRequestListPreferences";
import { ReopenClosedViewShortcut } from "./ReopenClosedViewShortcut";

/** Sets what every environment's workflow run list currently reports. */
function setWorkflowRuns(result: readonly string[] | "pending" | "failed") {
  appAtomRegistry.set(
    // The mock serves one writable atom for every environment.
    serverEnvironment.workflowsLive({
      environmentId: EnvironmentId.make("remote"),
      input: {},
    }) as unknown as Atom.Writable<unknown>,
    result === "pending"
      ? AsyncResult.initial(true)
      : result === "failed"
        ? AsyncResult.failure(Cause.fail(new Error("offline")))
        : AsyncResult.success({
            runs: result.map((runId) => ({ runId })),
            workflows: [],
            questions: [],
          }),
  );
}

function setup() {
  vi.clearAllMocks();
  Object.assign(state, {
    keybindings: DEFAULT_RESOLVED_KEYBINDINGS,
    params: {},
    workspaceAvailable: true,
    workflowIds: ["remote"],
    shellLive: true,
  });
  setWorkflowRuns(["run-1"]);
  state.navigate.mockResolvedValue(undefined);
  useClosedViewStore.setState({ entries: [] });
  useRightPanelStore.setState({ byThreadKey: {}, userActionRevisionByThreadKey: {} });
  useTerminalUiStateStore.setState({
    terminalUiStateByThreadKey: {},
    suppressedTerminalIdsByThreadKey: {},
  });
}

function press(target: Element = document.body) {
  const event = new KeyboardEvent("keydown", {
    key: "T",
    ctrlKey: true,
    shiftKey: true,
    bubbles: true,
    cancelable: true,
  });
  target.dispatchEvent(event);
  return event;
}

describe("root reopen shortcut", () => {
  it("reopens a closed pull request tab from another route with saved list preferences and no foreign search params", async () => {
    setup();
    window.localStorage.removeItem("t3.pullRequests.preferences");
    using _cleanup = {
      [Symbol.dispose]: () => window.localStorage.removeItem("t3.pullRequests.preferences"),
    };
    writePullRequestListPreferences({ involvement: "reviewing", state: "merged" });
    useClosedViewStore.getState().remember({
      kind: "panel-tab",
      threadRef: PULL_REQUESTS_PANEL_REF,
      surface: {
        id: "pull-request:remote:project-1:gitlab.com:pingdotgg/t3code#42",
        kind: "pull-request",
        environmentId: "remote",
        projectId: "project-1",
        host: "gitlab.com",
        repository: "pingdotgg/t3code",
        number: 42,
      },
    });

    const history = createMemoryHistory({
      initialEntries: [
        "/issues?who=assigned&status=closed&q=login&host=gitlab.com&tracker=gitlab&scope=acme%2Feng&key=12",
      ],
    });
    const root = createRootRoute({
      component: () => (
        <>
          <ReopenClosedViewShortcut />
          <Outlet />
        </>
      ),
    });
    const router = createRouter({
      history,
      routeTree: root.addChildren([
        createRoute({ getParentRoute: () => root, path: "issues" }),
        createRoute({ getParentRoute: () => root, path: "pull-requests" }),
      ]),
    });
    state.navigate.mockImplementation(router.navigate);
    using _platform = vi.spyOn(navigator, "platform", "get").mockReturnValue("Linux x86_64");
    await using _view = await render(<RouterProvider router={router} />, { router: false });

    await act(() => {
      press();
    });

    expect(router.state.location.pathname).toBe("/pull-requests");
    expect(router.state.location.search).toEqual({
      involvement: "reviewing",
      state: "merged",
      repository: "pingdotgg/t3code",
      number: 42,
      selectedProjectId: "project-1",
      selectedHost: "gitlab.com",
      selectedEnvironmentId: "remote",
    });
  });
});
