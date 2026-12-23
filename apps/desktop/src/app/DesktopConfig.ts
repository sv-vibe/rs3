import { OtlpHeadersFromString, OtlpProtocol } from "@rs3/shared/observability";
import * as Config from "effect/Config";
import * as ConfigProvider from "effect/ConfigProvider";
import * as Option from "effect/Option";

const trimNonEmptyOption = (value: string): Option.Option<string> => {
  const trimmed = value.trim();
  return trimmed.length > 0 ? Option.some(trimmed) : Option.none();
};

export const trimmedString = (name: string) =>
  Config.String(name).pipe(Config.option, Config.map(Option.flatMap(trimNonEmptyOption)));

const commaSeparatedStrings = (name: string) =>
  trimmedString(name).pipe(
    Config.map(
      Option.match({
        onNone: () => [],
        onSome: (value) =>
          value
            .split(",")
            .map((entry) => entry.trim())
            .filter((entry) => entry.length > 0),
      }),
    ),
  );

const compactEnv = (env: Readonly<Record<string, string | undefined>>): Record<string, string> =>
  Object.fromEntries(
    Object.entries(env).filter((entry): entry is [string, string] => entry[1] !== undefined),
  );

export const DesktopConfig = Config.all({
  appDataDirectory: trimmedString("APPDATA"),
  xdgConfigHome: trimmedString("XDG_CONFIG_HOME"),
  xdgDataHome: trimmedString("XDG_DATA_HOME"),
  rs3Home: trimmedString("RS3_HOME"),
  devServerUrl: Config.URL("VITE_DEV_SERVER_URL").pipe(Config.option),
  /** Development only: its own profile, so side-by-side dev windows don't share one or its lock. */
  userDataDirectoryOverride: trimmedString("RS3_DESKTOP_USER_DATA_DIR"),
  appUserModelIdOverride: trimmedString("RS3_DESKTOP_APP_USER_MODEL_ID"),
  devRemoteRs3ServerEntryPath: trimmedString("RS3_DEV_REMOTE_RS3_SERVER_ENTRY_PATH"),
  configuredBackendPort: Config.Port("RS3_PORT").pipe(Config.option),
  commitHashOverride: trimmedString("RS3_COMMIT_HASH"),
  desktopLanHostOverride: trimmedString("RS3_DESKTOP_LAN_HOST"),
  desktopHttpsEndpointUrls: commaSeparatedStrings("RS3_DESKTOP_HTTPS_ENDPOINTS"),
  otlpTracesUrl: trimmedString("RS3_OTLP_TRACES_URL"),
  otlpMetricsUrl: trimmedString("RS3_OTLP_METRICS_URL"),
  otlpLogsUrl: trimmedString("RS3_OTLP_LOGS_URL"),
  otlpExportIntervalMs: Config.Int("RS3_OTLP_EXPORT_INTERVAL_MS").pipe(Config.withDefault(10_000)),
  otlpHeaders: Config.schema(OtlpHeadersFromString, "RS3_OTLP_HEADERS").pipe(Config.option),
  otlpProtocol: Config.schema(OtlpProtocol, "RS3_OTLP_PROTOCOL").pipe(
    Config.withDefault("http/json"),
  ),
  desktopLauncherPath: trimmedString("RS3_DESKTOP_LAUNCHER_PATH"),
  appImagePath: trimmedString("APPIMAGE"),
});

export const layerTest = (env: Readonly<Record<string, string | undefined>>) =>
  ConfigProvider.layer(ConfigProvider.fromEnv({ env: compactEnv(env) }));
