import { ENVIRONMENT_NAME_MAX_LENGTH } from "@t3tools/contracts";
import * as Console from "effect/Console";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import * as Argument from "effect/cli/Argument";
import * as Command from "effect/cli/Command";
import * as Flag from "effect/cli/Flag";

import { resolveServerEnvironmentLabel } from "../environment/ServerEnvironmentLabel.ts";
import * as ProcessRunner from "../processRunner.ts";
import { baseDirFlag } from "./config.ts";
import { readSettingsObject, resolveSettingsPaths, updateSettingsFile } from "./theme.ts";

export class EnvironmentNameUsageError extends Schema.TaggedError<EnvironmentNameUsageError>()(
  "EnvironmentNameUsageError",
  { detail: Schema.String },
) {
  override get message(): string {
    return this.detail;
  }
}

/**
 * Writes `environmentName` in settings.json, so it works with the server stopped; a running
 * server reads the file as it is saved and renames itself on every connected client.
 */
const environmentNameCommand = Command.make("name", {
  baseDir: baseDirFlag,
  reset: Flag.Boolean("reset").pipe(
    Flag.withDescription("Use the machine's name again."),
    Flag.withDefault(false),
  ),
  name: Argument.String("name").pipe(
    Argument.withDescription("The new name. Leave it out to show the current one."),
    Argument.optional,
  ),
}).pipe(
  Command.withDescription("Show or change this environment's name on every device."),
  Command.withHandler((flags) =>
    Effect.gen(function* () {
      const { settingsPath } = yield* resolveSettingsPaths(flags.baseDir);
      const name = Option.map(flags.name, (value) => value.trim());
      if (flags.reset && Option.isSome(name)) {
        return yield* new EnvironmentNameUsageError({
          detail: "Pass a name or --reset, not both.",
        });
      }
      if (flags.reset) {
        yield* updateSettingsFile(settingsPath, ({ environmentName: _name, ...rest }) => rest);
        yield* Console.log("This environment uses its machine name again.\n");
        return;
      }
      if (Option.isNone(name)) {
        const { settings } = yield* readSettingsObject(settingsPath);
        const saved =
          typeof settings.environmentName === "string" ? settings.environmentName.trim() : "";
        if (saved.length > 0) {
          yield* Console.log(`${saved}\n`);
          return;
        }
        const machineName = yield* resolveServerEnvironmentLabel({ cwdBaseName: "" }).pipe(
          Effect.provide(ProcessRunner.layer),
        );
        yield* Console.log(`${machineName} (the machine name)\n`);
        return;
      }
      if (name.value.length === 0 || name.value.length > ENVIRONMENT_NAME_MAX_LENGTH) {
        return yield* new EnvironmentNameUsageError({
          detail: `Use a name of 1 to ${ENVIRONMENT_NAME_MAX_LENGTH} characters, or --reset for the machine name.`,
        });
      }
      yield* updateSettingsFile(settingsPath, (settings) => ({
        ...settings,
        environmentName: name.value,
      }));
      yield* Console.log(`Renamed this environment to ${name.value}.\n`);
    }),
  ),
);

export const environmentCommand = Command.make("environment").pipe(
  Command.withDescription("Name this environment."),
  Command.withSubcommands([environmentNameCommand]),
);
