import * as HostProcess from "@t3tools/shared/HostProcess";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";

const NO_SANDBOX_SIGNATURE = "No usable sandbox";
/** What Chrome prints itself when started sandboxed as root. */
const ROOT_SANDBOX_SIGNATURE = "Running as root without --no-sandbox";

export const sandboxDisabled = (env: Readonly<Record<string, string | undefined>>) =>
  env.T3CODE_SERVER_BROWSER_SANDBOX === "0";

/** Ubuntu's AppArmor profiles cover packaged browsers only, so an unpacked one is refused. */
export class PreviewBrowserSandboxError extends Schema.TaggedError<PreviewBrowserSandboxError>()(
  "PreviewBrowserSandboxError",
  { executable: Schema.String },
) {
  override get message(): string {
    return `This host does not let ${this.executable} start its sandbox. Install Chrome or Edge from its own system package, which Ubuntu 23.10+ allows by default, or allow unprivileged user namespaces for this browser.`;
  }
}

/** Chrome will not start its sandbox as root (crbug.com/638180), which no host setup fixes. */
export class PreviewBrowserRootError extends Schema.TaggedError<PreviewBrowserRootError>()(
  "PreviewBrowserRootError",
  {},
) {
  override get message(): string {
    return "T3 server is running as root; Chrome's sandbox cannot start. Run T3 as a nonroot user. Otherwise set `T3CODE_SERVER_BROWSER_SANDBOX=0` in the T3 server's environment and restart the server; this disables Chrome's sandbox. Manual: `T3CODE_SERVER_BROWSER_SANDBOX=0 t3 serve`. Systemd: add `Environment=T3CODE_SERVER_BROWSER_SANDBOX=0` under `[Service]`, reload systemd, then restart the service.";
  }
}

export type PreviewBrowserHostError = PreviewBrowserSandboxError | PreviewBrowserRootError;

export const diagnoseLaunchFailure = Effect.fn("PreviewBrowserHost.diagnoseLaunchFailure")(
  function* (input: { readonly executable: string; readonly output: string }) {
    if (input.output.includes(ROOT_SANDBOX_SIGNATURE)) return new PreviewBrowserRootError();
    if (!input.output.includes(NO_SANDBOX_SIGNATURE)) return undefined;
    return (yield* HostProcess.UserId) === 0
      ? new PreviewBrowserRootError()
      : new PreviewBrowserSandboxError({ executable: input.executable });
  },
);
