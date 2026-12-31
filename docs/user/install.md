# Install rs3

rs3 runs coding agents on your computer (or server) and lets you control them from the desktop app or web app. Install rs3 on the machine where your agents will run first.

## Requirements

Install OpenCode and sign in on the server before starting a thread. You can launch rs3 first and set up OpenCode from the [Welcome page](./welcome-page.md) or **Settings → Providers**.

## Desktop app

There is no download page. [Build the installer](../operations/00_development.md#desktop-artifacts) for your platform, or get it from whoever builds it for your network:

| Platform | Installer                                                      |
| -------- | -------------------------------------------------------------- |
| macOS    | `.dmg`                                                         |
| Windows  | `.exe`                                                         |
| Linux    | `.AppImage` (make it executable and run it directly) or `.deb` |

The app does not update itself. To update, install a newer build over the old one.

### Native app (Windows and Linux)

`rs3-native` is a second desktop app that uses much less memory. It installs beside the desktop app, and you can use both. [Build its packages](../operations/03_release.md#native-client) or get them from whoever builds them for your network: `.zip` or `.exe` for Windows, `.deb` or `.AppImage` for Linux. Unpack the `.zip` anywhere and start `rs3-native.exe` in it. To update, delete the folder and unpack the new version; your settings and threads are kept elsewhere. `rs3-native://` links open the app only after an install with the `.exe`.

Before the native app opens a link to an outside site in your browser, it shows the full address and asks. Choose **Always trust this site** to skip the question for that site from then on. Edit the list under **Settings → General → Trusted sites**; it is kept on each device. Your own rs3 servers and `localhost` never ask.

The native app has its own server and data, so your existing threads do not appear by themselves. To see them, run `rs3 pair` on the computer that has them and paste the address in **Settings → Environments → Add environment**. The other server must be running.

### The `rs3` command

The desktop app bundles `rs3` and sets it up on first launch (manage anytime under **Settings → About → rs3 command**). Use **Add to PATH** if needed, then open a new terminal.

- **Open a folder in the running desktop app**: Run `rs3 app` (or `rs3 app ../my-project`) from a terminal, or drag folders from your file manager onto the desktop sidebar.

## Command line

On a host without the desktop app, install the `rs3` command from a release archive. The install scripts require a release mirror. Host the archives on your own network and specify the exact version.

1. [Build an archive](../operations/03_release.md#cli-archives) for each platform.
2. Serve each archive and a `SHA256SUMS` file that lists it under `<mirror>/v<version>/`.
3. Run the install script from this repository on the host. It installs to `~/.local/bin`.

```bash
# macOS / Linux
RS3_RELEASE_BASE_URL=https://files.example.com/rs3 RS3_VERSION=<version> sh scripts/install.sh
```

```powershell
# Windows (PowerShell)
$env:RS3_RELEASE_BASE_URL = "https://files.example.com/rs3"
$env:RS3_VERSION = "<version>"
./scripts/install.ps1
```

| Task                          | Command                                                                  |
| ----------------------------- | ------------------------------------------------------------------------ |
| Start server and open web app | `rs3` (or `rs3 ./my-project`)                                            |
| Start server without browser  | `rs3 serve`                                                              |
| Set up remote access          | `rs3 up` ([Remote access](./remote-access.md))                           |
| Run in the background         | `rs3 service install` ([Background service](./background-service.md))    |
| Reclaim database space        | `rs3 doctor` ([Details](./background-service.md#reclaim-database-space)) |
| Uninstall                     | `rs3 uninstall`                                                          |

If `rs3` reports a server is already running, connect with `rs3 pair` or pass a separate `--base-dir`. Run `rs3 --help` for all commands.

### Intel Macs

There is no standalone `rs3` binary for Intel Macs. Use the desktop app, or build a server from a checkout ([development runbook](../operations/00_development.md#first-checkout)):

```bash
vp i && vp run build:desktop
node apps/server/dist/bin.mjs
```

## Windows Subsystem for Linux

Select a WSL distro in **Settings → Sharing & access** to run agents and projects inside WSL (install OpenCode inside that distro). rs3 manages its own server runtime inside WSL automatically. With **WSL only** on, the `rs3` command installs inside that distro, where it uses the same server and data as the app.

## Providers

Open **Settings → Providers**, select the environment, and configure your OpenCode instances. Installation and sign-in always happen on the **environment's machine**.

| Provider     | Install and authenticate                                               | Guide                               |
| ------------ | ---------------------------------------------------------------------- | ----------------------------------- |
| **OpenCode** | Install [OpenCode](https://opencode.ai) and run `opencode auth login`. | [OpenCode](./providers-opencode.md) |

- **Binary path**: If a CLI isn't on the server's `PATH` (common with version managers), set **Binary path** in the provider's settings.
- **Updates**: With **Settings → Maintenance → Provider update checks** on, click **Update now** on an outdated card (needs access to the package registry; supports Homebrew, mise `latest`, npm/pnpm/Yarn/Bun/Volta/Vite+, or the CLI's own updater; update Nix, Chocolatey, or pinned mise installs manually).
- **Multiple instances**: Add extra provider instances for separate accounts, API keys, or custom endpoints (mark secret env vars as sensitive).

### Provider check timeouts

If a working CLI times out during rs3's readiness check, increase its probe deadline (in milliseconds) in the server's environment (or systemd override / `service.env`) and restart:

```bash
RS3_OPENCODE_PROBE_TIMEOUT_MS=60000 rs3 serve
```

## Next steps

- [User guide index](./README.md): overview of how rs3 works.
- [Working with threads](./thread-sidebar.md): start tasks and organize parallel work.
- [Permission modes](./permission-modes.md): control when agents ask before acting.
- [Remote access](./remote-access.md): connect from another device.
