import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";
import * as NodeChildProcess from "node:child_process";

const require = NodeModule.createRequire(import.meta.url);
// oxlint-disable-next-line rs3/no-global-process-runtime -- Standalone repair script has no Effect runtime.
const hostPlatform = NodeOS.platform();

function getPlatformPath() {
  switch (hostPlatform) {
    case "darwin":
      return "Electron.app/Contents/MacOS/Electron";
    case "freebsd":
    case "openbsd":
    case "linux":
      return "electron";
    case "win32":
      return "electron.exe";
    default:
      throw new Error(`Electron builds are not available on platform: ${hostPlatform}`);
  }
}

function ensureExecutable(filePath) {
  if (hostPlatform !== "win32") {
    NodeFS.chmodSync(filePath, 0o755);
  }
}

function repairPathFile(electronDir, platformPath) {
  const pathFile = NodePath.join(electronDir, "path.txt");
  const currentPath = NodeFS.existsSync(pathFile)
    ? NodeFS.readFileSync(pathFile, "utf8")
    : undefined;

  if (currentPath !== platformPath) {
    NodeFS.writeFileSync(pathFile, platformPath);
  }
}

function getRequiredRuntimePaths(electronDir, platformPath) {
  const paths = [NodePath.join(electronDir, "dist", platformPath)];

  if (hostPlatform === "darwin") {
    paths.push(
      NodePath.join(electronDir, "dist", "Electron.app", "Contents", "Info.plist"),
      NodePath.join(
        electronDir,
        "dist",
        "Electron.app",
        "Contents",
        "Frameworks",
        "Electron Framework.framework",
        "Electron Framework",
      ),
    );
  }

  return paths;
}

function isMachO(filePath) {
  if (hostPlatform !== "darwin") {
    return true;
  }

  const result = NodeChildProcess.spawnSync("file", ["-b", filePath], {
    encoding: "utf8",
  });

  return result.status === 0 && result.stdout.includes("Mach-O");
}

function missingRuntimePaths(electronDir, platformPath) {
  return getRequiredRuntimePaths(electronDir, platformPath).filter((runtimePath) => {
    return !NodeFS.existsSync(runtimePath);
  });
}

function invalidRuntimePaths(electronDir, platformPath) {
  if (hostPlatform !== "darwin") {
    return [];
  }

  return [
    NodePath.join(electronDir, "dist", platformPath),
    NodePath.join(
      electronDir,
      "dist",
      "Electron.app",
      "Contents",
      "Frameworks",
      "Electron Framework.framework",
      "Electron Framework",
    ),
  ].filter((runtimePath) => NodeFS.existsSync(runtimePath) && !isMachO(runtimePath));
}

// electron's own installer goes through @electron/get, which reuses its
// download cache (~/.cache/electron, ~/Library/Caches/electron) and verifies
// the bundled checksums. pnpm 11 never runs it because electron has no
// install script, so a new worktree would otherwise download 130 MB again.
function installElectron(electronDir, allowDownload) {
  // Without --allow-net, Node's permission model leaves the installer only the cache.
  const offline = [
    "--permission",
    "--allow-fs-read=*",
    "--allow-fs-write=*",
    "--allow-addons",
    "--disable-warning=PERM0001",
  ];
  const result = NodeChildProcess.spawnSync(
    process.execPath,
    [...(allowDownload ? [] : offline), NodePath.join(electronDir, "install.js")],
    { stdio: ["ignore", "inherit", "inherit"] },
  );
  if (result.status === 0) return;
  throw new Error(
    allowDownload
      ? "Electron could not be installed. Behind a mirror, set ELECTRON_MIRROR, or put the archive in Electron's download cache."
      : "Electron is not in its download cache. Run `vp run --filter @rs3/desktop ensure:electron` once to download it.",
  );
}

function resetRuntime(electronDir) {
  NodeFS.rmSync(NodePath.join(electronDir, "dist"), { recursive: true, force: true });
  NodeFS.rmSync(NodePath.join(electronDir, "path.txt"), { force: true });
}

/** Installs from Electron's download cache; only `allowDownload` may use the network. */
export function ensureElectronRuntime({ allowDownload = false } = {}) {
  const electronPackageJsonPath = require.resolve("electron/package.json");
  const electronDir = NodePath.dirname(electronPackageJsonPath);
  const platformPath = getPlatformPath();
  const electronPath = NodePath.join(electronDir, "dist", platformPath);
  const needsInstall = () =>
    missingRuntimePaths(electronDir, platformPath).length > 0 ||
    invalidRuntimePaths(electronDir, platformPath).length > 0;

  if (needsInstall()) {
    resetRuntime(electronDir);
    installElectron(electronDir, allowDownload);
  }

  const missingAfterInstall = missingRuntimePaths(electronDir, platformPath);
  const invalidAfterInstall = invalidRuntimePaths(electronDir, platformPath);
  if (missingAfterInstall.length > 0 || invalidAfterInstall.length > 0) {
    throw new Error(
      `Electron runtime is incomplete after install.\nMissing:\n${missingAfterInstall
        .map((runtimePath) => `- ${runtimePath}`)
        .join("\n")}\nInvalid:\n${invalidAfterInstall
        .map((runtimePath) => `- ${runtimePath}`)
        .join("\n")}`,
    );
  }

  ensureExecutable(electronPath);
  repairPathFile(electronDir, platformPath);

  return electronPath;
}

export function setup() {
  ensureElectronRuntime();
}

// `file://${argv[1]}` never matches on Windows (drive letters need `file:///C:/`).
if (process.argv[1] && NodeURL.pathToFileURL(process.argv[1]).href === import.meta.url) {
  const electronPath = ensureElectronRuntime({ allowDownload: true });
  process.stdout.write(`${electronPath}\n`);
}
