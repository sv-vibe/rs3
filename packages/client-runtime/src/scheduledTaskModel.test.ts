import { describe, expect, it } from "@effect/vitest";
import {
  DEFAULT_SERVER_SETTINGS,
  ProjectId,
  ProviderInstanceId,
  type ServerConfig,
} from "@t3tools/contracts";

import { scheduledTaskDefaultModel } from "./scheduledTaskModel.ts";

const opencode = ProviderInstanceId.make("opencode");
const work = ProviderInstanceId.make("opencode_work");
const projectId = ProjectId.make("project");

const provider = (instanceId: ProviderInstanceId, models: ReadonlyArray<object>, extra = {}) => ({
  instanceId,
  driver: "opencode",
  enabled: true,
  installed: true,
  status: "ready",
  auth: { status: "authenticated" },
  models: models.map((model) => ({ isCustom: false, capabilities: null, ...model })),
  ...extra,
});

describe("scheduledTaskDefaultModel", () => {
  const projectSelection = { instanceId: opencode, model: "project-model" };
  const config = {
    settings: {
      ...DEFAULT_SERVER_SETTINGS,
      defaultModelSelection: { instanceId: opencode, model: "environment-model" },
    },
    providers: [
      provider(opencode, [
        { slug: "environment-model", name: "Environment" },
        { slug: "project-model", name: "Project" },
      ]),
    ],
  } as unknown as ServerConfig;

  it("prefers the project's configured model", () => {
    expect(
      scheduledTaskDefaultModel(config, { id: projectId, defaultModelSelection: projectSelection }),
    ).toEqual(projectSelection);
    const overridden = {
      ...config,
      settings: {
        ...config.settings,
        projectSettingsOverrides: { [projectId]: { defaultModelSelection: projectSelection } },
      },
    };
    expect(scheduledTaskDefaultModel(overridden, { id: projectId })).toEqual(projectSelection);
  });

  it("keeps a default model saved as the alias of the provider's default", () => {
    const opencode = ProviderInstanceId.make("opencode");
    const saved = { instanceId: opencode, model: "alias" };
    const withAlias = {
      settings: {
        ...DEFAULT_SERVER_SETTINGS,
        defaultModelSelection: saved,
        providerInstances: { [opencode]: { driver: "opencode", enabled: true } },
      },
      providers: [
        {
          ...provider(opencode, [{ slug: "gemini-4-carbon", isDefault: true, aliases: ["alias"] }]),
          driver: "opencode",
        },
      ],
    } as unknown as ServerConfig;
    expect(scheduledTaskDefaultModel(withAlias, null)).toEqual(saved);
  });

  // Clients drifted on these: Nitro kept a signed-out default, web offered hidden models.
  it("skips defaults and models a new task could not run or the picker hides", () => {
    const drifted = {
      settings: {
        ...DEFAULT_SERVER_SETTINGS,
        defaultModelSelection: { instanceId: work, model: "opus" },
        providerInstances: { [work]: { driver: "opencode", enabled: true } },
        providerModelPreferences: { [opencode]: { hiddenModels: ["hidden"], modelOrder: [] } },
      },
      providers: [
        provider(work, [{ slug: "opus" }], { auth: { status: "unauthenticated" } }),
        provider(opencode, [
          { slug: "legacy", isLegacy: true },
          { slug: "hidden", isDefault: true },
          { slug: "listed" },
        ]),
      ],
    } as unknown as ServerConfig;
    expect(scheduledTaskDefaultModel(drifted, null)).toEqual({
      instanceId: opencode,
      model: "listed",
    });
  });
});
