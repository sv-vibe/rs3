// Writes what the settings pages take from the contract: defaults, which settings a project may
// override, and the keybinding commands. usage: node settings.mjs <repo root> <output.json>
import fs from "node:fs";
import { loadWeb } from "./web.mjs";

const [repo, output] = process.argv.slice(2);
const web = await loadWeb(repo, `
export * as contracts from "@rs3/contracts";
export { isNullableProjectSettingsOverride, PROJECT_SCOPED_SERVER_SETTING_KEYS, PROJECT_FILE_BACKED_SETTINGS, STATIC_KEYBINDING_COMMANDS } from "@rs3/contracts";
export { getSettingsSearchTargetScope, searchSettings, filterAvailableSettingsSearchItems } from "./components/settings/settingsSearch";
export { commandLabel, buildWhenVariableOptions } from "./components/settings/KeybindingsSettings.logic";
export { DEFAULT_RESOLVED_KEYBINDINGS, DEFAULT_KEYBINDINGS } from "@rs3/shared/keybindings";
export { getBackgroundActivityPresetSettings } from "@rs3/shared/backgroundActivitySettings";
export { AUTH_SCOPE_OPTIONS } from "@rs3/shared/authScopeOptions";
export * as Schema from "effect/Schema";
export { mSource } from "gt-react";
`);
const { Schema, contracts, mSource } = web;
const encode = (schema, value) => Schema.encodeSync(Schema.toCodecJson(schema))(value);
const seconds = (value) => (value && typeof value === "object" && "value" in value ? Number(value.value.millis ?? value.value) : value);
const preset = (name) => Object.fromEntries(Object.entries(web.getBackgroundActivityPresetSettings(name)).map(([key, value]) => [key, seconds(value)]));
const result = {
  server: encode(contracts.ServerSettings, contracts.DEFAULT_SERVER_SETTINGS),
  client: encode(contracts.ClientSettingsSchema, contracts.DEFAULT_CLIENT_SETTINGS),
  project: web.PROJECT_SCOPED_SERVER_SETTING_KEYS,
  projectNullable: web.PROJECT_SCOPED_SERVER_SETTING_KEYS.filter((key) => web.isNullableProjectSettingsOverride(key)),
  projectFile: web.PROJECT_FILE_BACKED_SETTINGS,
  backgroundActivity: Object.fromEntries(["balanced", "performance", "battery-saver"].map((name) => [name, preset(name)])),
  scopes: web.AUTH_SCOPE_OPTIONS.map((option) => ({ scope: option.scope, title: mSource(option.title), description: mSource(option.description) })),
  standardScopes: contracts.AuthStandardClientScopes,
  keybindingCommands: web.STATIC_KEYBINDING_COMMANDS.map((command) => [command, web.commandLabel(command)]),
  keybindingDefaults: web.DEFAULT_RESOLVED_KEYBINDINGS,
  keybindingWhen: web.buildWhenVariableOptions(),
};
fs.writeFileSync(output, `${JSON.stringify(result, null, 1)}\n`);
