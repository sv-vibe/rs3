// Writes the shell scripts that packages/ssh and the desktop's WSL support run on other machines, so
// the native client runs the very same ones. usage: node export-scripts.mjs <repo root>
import { createHash } from "node:crypto";
import * as fs from "node:fs";
import { registerHooks } from "node:module";
import * as path from "node:path";
import { pathToFileURL } from "node:url";

const repo = path.resolve(process.argv[2]);
const out = path.join(import.meta.dirname, "../core/src/host/scripts");
const extra = {
  "packages/ssh/src/tunnel.ts": "buildRemotePairingScript, buildRemoteStopScript, buildRemoteLogTailScript, remoteLoginShellArgs",
  "packages/ssh/src/config.ts": "parseSshConfigLine",
};
registerHooks({
  load(url, context, next) {
    const loaded = next(url, context);
    const file = Object.keys(extra).find((file) => url === pathToFileURL(path.join(repo, file)).href);
    return file ? { ...loaded, source: `${loaded.source}\nexport { ${extra[file]} };\n` } : loaded;
  },
});
const load = (file) => import(pathToFileURL(path.join(repo, file)).href);
const ssh = await load("packages/ssh/src/tunnel.ts");
const wsl = await load("apps/desktop/src/wsl/DesktopWslEnvironment.ts");

const write = (name, text) => fs.writeFileSync(path.join(out, name), text);
// Values that survive the original's checks and quoting, each replaced as a whole at run time.
const runner = { archiveVersion: "0.0.0-rs3version", releaseBaseUrl: "http://rs3.release.base", uploadSha256: "0000rs3uploadsha256" };
write("ssh-launch.sh", ssh.buildRemoteLaunchScript(runner));
write("ssh-pair.sh", ssh.buildRemotePairingScript("0000rs3statekey0", runner));
const anyHash = "0".repeat(64);
write("ssh-upload.txt", ssh.buildRemoteUploadCommand(runner.archiveVersion, anyHash).replace(anyHash, runner.uploadSha256));
write("ssh-stop.sh", ssh.buildRemoteStopScript("0000rs3statekey0", "0000rs3launcherid"));
write("ssh-log.sh", ssh.buildRemoteLogTailScript("0000rs3statekey0"));
write("ssh-shell.txt", ssh.remoteLoginShellArgs("0000rs3arguments").join(" "));
write("ssh-shell-plain.txt", ssh.remoteLoginShellArgs().join(" "));
const [id, sha, home] = ["0000rs3runtimeid", "0000rs3sha256", "/0000rs3home"];
write("wsl-install.sh", wsl.buildWslRuntimeInstallScript("/0000rs3archive", id, sha, home));
write("wsl-stage.sh", wsl.buildWslRuntimeInstallScript(null, id, sha, home));
write("wsl-prune.sh", wsl.buildWslRuntimePruneScript(id, home));
write("wsl-probe.sh", wsl.buildWslRuntimeProbeScript());

// The original's answers, for the tests of the Rust versions.
const digest = (text) => createHash("sha256").update(text).digest("hex");
const real = { archiveVersion: "1.2.3-beta.1", releaseBaseUrl: "https://user:pass@mirror.lan/it's/rs3//", uploadSha256: "ab".repeat(32) };
const command = await load("packages/ssh/src/command.ts");
const paths = await load("apps/desktop/src/wsl/wslPathParsing.ts");
const config = await load("packages/ssh/src/config.ts");
const migration = await load("packages/shared/src/databaseMigrationLog.ts");
const links = await load("packages/shared/src/promptLinks.ts");
const lines = [
  "Host dev", " HostName = 10.0.0.1 ", "host \"with space\" other # note", "Port=22", "Host a\\ b", "Match host x", "Include ~/x/*.conf 'y z'",
  "Host \"broken", "# comment", "", "HostName\tx#y", "Host 'a\\'b' \\\\c", "  =weird", "Port = = 5", "Host a\"b c\"d",
];
const logs = [
  "", "Running database migrations\n", "Running database migrations\nUpgrading database (3 of 12)\n", "Upgrading database (4 of 12, long step)\n",
  "x Upgrading database progress=\"5 of 9\"\n", "Upgrading database (5 of 4)\n", "Running database migrations\nUpgrading database (1 of 2)\nMigrations ran successfully\n", "Upgrading data",
  "Migrations ran successfully\nRunning database migrations", "Upgrading database (0 of 4)",
];
const unc = ["\\\\wsl.localhost\\Ubuntu\\home\\me", "\\\\wsl$\\Debian", "\\\\WSL$\\Ubuntu-24.04\\a b \\c", "C:\\x", "\\\\wsl$\\..\\x", "\\\\wsl.localhost\\My Distro\\", "  \\\\wsl$\\U\\a\\\\b", "\\\\server\\share"];
const picks = [undefined, {}, { initialPath: "  " }, { initialPath: "~" }, { initialPath: "~/a/b" }, { initialPath: "/srv/x" }, { initialPath: "\\\\wsl$\\U\\x" }, { initialPath: "rel" }];
const distros = [{ name: "Ubuntu", isDefault: true, version: 2 }, { name: "Debian", isDefault: false, version: 2 }];
const list = "  NAME                   STATE           VERSION\r\n* Ubuntu                 Running         2\r\n  docker-desktop         Stopped         2\r\n  Old One                Stopped         1\r\n  Bad                    Stopped         9\r\n";
const known = "|1|hash= ssh-ed25519 A\n# note\nhost,10.0.0.2 ssh-rsa A\n[box]:2222 ssh-rsa A\n@cert-authority *.corp ssh-rsa A\n@revoked bad ssh-rsa A\nfe80::1 ssh-rsa A\n!no,yes ssh-rsa B\n[x]:99999 k\nhost:22 k\n";
const appLinks = ["rs3://new?prompt=hi%20there", "rs3://new/?prompt=a&repo=x", "rs3://threads/env/thread?prompt=x", "rs3://threads/env/thread", "rs3://threads/env", "rs3-dev://new", "rs3://pair?pairingUrl=http%3A%2F%2Fh%2Fpair%23token%3DX", "https://example.com/new", "nonsense", "rs3://threads/a%2Fb/c"];
write("expected.json", `${JSON.stringify(
  {
    scripts: {
      launch: digest(ssh.buildRemoteLaunchScript(real)),
      pair: digest(ssh.buildRemotePairingScript("00ff00ff00ff00ff", real)),
      upload: digest(ssh.buildRemoteUploadCommand(real.archiveVersion, real.uploadSha256)),
      stop: digest(ssh.buildRemoteStopScript("00ff00ff00ff00ff", null)),
      wslInstall: digest(wsl.buildWslRuntimeInstallScript("/mnt/c/a 'b'/x.tar.gz", "sha256-ab/c", "abc", null)),
      wslStage: digest(wsl.buildWslRuntimeInstallScript(null, "sha256-abc", "abc", "/srv/it's")),
      wslPrune: digest(wsl.buildWslRuntimePruneScript("sha256-abc", "/srv/x")),
    },
    configLines: lines.map((line) => [line, config.parseSshConfigLine(line)]),
    knownHosts: [known, config.parseKnownHosts(known)],
    resolved: ["hostname 10.0.0.1\nuser me\nport 2200\n", "port x\n", ""].map((text) => [text, command.parseSshResolveOutput("dev", text)]),
    migrations: logs.map((log) => [log, migration.databaseMigrationProgress(log, { current: 1, total: 3 }), migration.isRunningDatabaseMigrations(log)]),
    uncDistro: unc.map((path) => [path, paths.extractDistroFromUncPath(path), paths.wslUncPathToLinuxPath(path)]),
    picks: picks.map((pick) => [pick?.initialPath ?? null, paths.resolveWslPickFolderDefaultPath(pick, { distro: null }, distros, "/home/me"), paths.resolveWslPickFolderDefaultPath(pick, { distro: "Debian" }, distros, null)]),
    distroList: [list, paths.parseWslDistroList(Buffer.from(list)), paths.parseWslDistroList(Buffer.from(`\ufeff${list}`, "utf16le"))],
    links: appLinks.map((link) => [link, links.promptLinkAppPath(link)]),
  },
  null,
  1,
)}\n`);
