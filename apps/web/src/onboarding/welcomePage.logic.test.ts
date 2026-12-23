import { ProviderDriverKind, ProviderInstanceId, type ServerProvider } from "@t3tools/contracts";
import { describe, expect, it } from "vite-plus/test";

import { groupWelcomeAgents } from "./welcomePage.logic";

function provider(name: string, overrides: Partial<ServerProvider> = {}): ServerProvider {
  return {
    instanceId: ProviderInstanceId.make(name.toLowerCase()),
    driver: ProviderDriverKind.make(name.toLowerCase()),
    displayName: name,
    enabled: true,
    installed: true,
    version: "1.0.0",
    status: "ready",
    auth: { status: "authenticated" },
    checkedAt: "2026-08-23T00:00:00.000Z",
    models: [],
    slashCommands: [],
    skills: [],
    ...overrides,
  };
}

const nameOf = (entry: ServerProvider) => entry.displayName ?? entry.driver;
const names = (entries: ReadonlyArray<ServerProvider>) => entries.map(nameOf);
const allowAll = () => true;

describe("groupWelcomeAgents", () => {
  it("lists agents on the computer by state, then name, and everything else by name", () => {
    const groups = groupWelcomeAgents(
      [
        provider("Zeta", { auth: { status: "unauthenticated" }, status: "error" }),
        provider("Beta"),
        provider("Omega", { enabled: false, status: "disabled" }),
        provider("Gamma", { installed: false, status: "error", auth: { status: "unknown" } }),
        provider("Alpha"),
        provider("Delta", { installed: false, status: "warning", auth: { status: "unknown" } }),
      ],
      undefined,
      nameOf,
      allowAll,
    );

    expect(names(groups.found)).toEqual(["Alpha", "Beta", "Zeta"]);
    // Delta is still being checked; it stays listed instead of disappearing.
    expect(names(groups.available)).toEqual(["Delta", "Gamma", "Omega"]);
    expect(groups.checking).toBe(true);
    expect(groups.readyCount).toBe(2);
  });

  it("leads with the default OpenCode instance regardless of its state", () => {
    const named = (name: string, driver: string, overrides: Partial<ServerProvider> = {}) =>
      provider(name, { driver: ProviderDriverKind.make(driver), ...overrides });
    const groups = groupWelcomeAgents(
      [
        // A second OpenCode account is listed like any other agent; the default instance leads.
        named("OpenCode_Work", "opencode"),
        named("OpenCode", "opencode", {
          instanceId: ProviderInstanceId.make("opencode"),
          installed: false,
          status: "error",
          auth: { status: "unknown" },
        }),
        provider("Omega"),
      ],
      undefined,
      nameOf,
      allowAll,
    );

    expect(names(groups.firstClass)).toEqual(["OpenCode"]);
    expect(names(groups.found)).toEqual(["Omega", "OpenCode_Work"]);
    expect(groups.readyCount).toBe(2);
  });
});
