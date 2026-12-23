import { enableCliCompileCache } from "./cliCompileCache.ts";

// Packaged builds load this graph with require(esm): top-level await anywhere in it breaks them.
export async function runCliCommand() {
  const command = process.argv[2];
  if (process.argv.length === 3 && (command === "--version" || command === "-v")) {
    // SSH setup probes the installed version; it needs neither the socket guards nor Effect.
    const { printCliVersion } = await import("./cliVersion.ts");
    printCliVersion();
    return;
  }
  // Install the socket guards before importing code that can open outbound connections.
  const { extendConnectionAttemptTimeout, ignoreMacosTypeOfServiceEinval } =
    await import("./outboundHttp.ts");
  ignoreMacosTypeOfServiceEinval();
  extendConnectionAttemptTimeout();
  if (command === "__remove-worktree-contents") {
    const { removeWorktreeContents } = await import("./vcs/worktreeContentsWorker.ts");
    removeWorktreeContents(process.argv[3]!);
  } else if (command === "__document-text") {
    const { extractOfficeText } = await import("./provider/officeText.ts");
    try {
      process.stdout.write(await extractOfficeText(process.argv[3]!, process.argv[4]!));
    } catch (error) {
      if (error instanceof Error && "code" in error && /^E[A-Z0-9]+$/.test(String(error.code))) {
        throw error;
      }
      // Exit 2 identifies document rejections; OS and process failures remain retryable.
      process.exitCode = 2;
    }
  } else if (command === "__service-preflight") {
    // The launcher checks the staged runtime again on the user's restart path.
    enableCliCompileCache();
    const { runServicePreflightCli } = await import("./cli/servicePreflight.ts");
    runServicePreflightCli(process.argv.slice(3));
  } else if (command === "__shell-open") {
    const { runWindowsShellOpenWorker } = await import("./process/windowsShellOpenWorker.ts");
    runWindowsShellOpenWorker();
  } else {
    enableCliCompileCache();
    const { attachConsoleStdin } = await import("./cli/consoleStdin.ts");
    attachConsoleStdin();
    const importStart = performance.now();
    const { runCli } = await import("./binCli.ts");
    if (process.env.T3CODE_STARTUP_PROFILE_DIR) {
      performance.measure("server.import.binCli", { start: importStart });
    }
    runCli();
  }
}
