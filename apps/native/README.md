# rs3 native client

A desktop app for Windows and Linux, written in Rust with GPUI. It ships beside the Electron app in `apps/desktop` and talks to the same server. Read [the native client](../../docs/internals/11_native-client.md) before changing it.

## Build, run and pair for development

The Rust client connects to a running rs3 server. The server runs OpenCode and the terminal sessions. You can run it on a different computer.

Use stable Rust with Cargo and run the commands below from `apps/native`. The repository includes the terminal engine binaries. For an offline build, populate the Cargo cache first with `cargo fetch --locked` while connected, then add `--offline` to the build command.

### Linux

Use an x86-64 or ARM64 machine with a Wayland or X11 desktop and a working graphics driver. Install a C/C++ toolchain, pkg-config, and the development libraries for Wayland, XCB and xkbcommon. On Debian or Ubuntu, start with these packages.

```sh
sudo apt install build-essential pkg-config libwayland-dev libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev libgtk-3-dev libwebkit2gtk-4.1-dev libfontconfig1-dev libssl-dev libx11-xcb-dev
cargo build --locked --release -p rs3 -p rs3-webhost
export RS3_NATIVE_DIR="$HOME/.local/share/rs3-native-test"
./target/release/rs3
```

Keep `rs3-webhost` beside `rs3` for HTML and MCP views. On Ubuntu 22.04 without a graphics device the client selects OpenGL to avoid a black window with software Vulkan. Set `RS3_OPENGL=1` to request OpenGL elsewhere or `RS3_OPENGL=0` to keep automatic GPU selection. Explicit Vulkan driver settings take precedence.

Unlock a Secret Service keyring such as GNOME Keyring or KWallet to keep the sign-in across restarts.

### Windows

Use x64 Rust with the MSVC toolchain. Install Visual Studio Build Tools with **Desktop development with C++** and a Windows SDK that includes `fxc.exe`. Run these commands in Developer PowerShell.

```powershell
cargo build --locked --release -p rs3 -p rs3-webhost
$env:RS3_NATIVE_DIR = "$env:LOCALAPPDATA\rs3-native-test"
.\target\release\rs3.exe
```

Keep `rs3-webhost.exe` beside `rs3.exe` for HTML and MCP views. These views require the WebView2 Runtime.

If GPUI cannot find the shader compiler, set `$env:GPUI_FXC_PATH` to the full path of the SDK's x64 `fxc.exe` and rebuild.

### Pair with a server

1. On the server computer, run `rs3 pair` using the server CLI. If you started the server with `--base-dir`, pass the same directory to `rs3 pair`.
2. Copy the full pairing URL, including `/pair#token=…`. Treat it as a secret. The address must be reachable from the client. A loopback address works for a local server or a matching SSH forward.
3. In the client, paste it into **Pairing URL** and choose **Add environment**. To add another server, use **+** beside **Environments**.
4. Open a thread. Use **Ctrl+K** for commands or **Ctrl+J** to show and hide the terminal drawer. With terminal focus, **Ctrl+D** splits the terminal by default.

Use the same `RS3_NATIVE_DIR` on each launch to reopen the test profile. It keeps its own connections, drafts, preferences, terminal layouts and credential entries. Choose a separate directory for each test profile.

Without `RS3_VERSION` at build time the app is a development build: its data folder and keyring entries are `rs3-native-dev`, apart from an installed app.

## Checks

| Command | What it does |
| --- | --- |
| `vp run test:native` | Tests of every crate. |
| `vp run native:generate` | Rewrites the Rust types after a change in `packages/contracts`. `--check` only compares; `vp run check:changed` runs that for you. |
| `conformance/check.sh` | Replays recorded sessions through the TypeScript and the Rust state and compares every step. Record sessions of a disposable server with `conformance/record.mjs` first; recordings are not committed. |
| `conformance/list.sh` | Compares the thread list on generated threads. |
| `core/gen/check.sh` | Compares the settings logic. |
| `node conformance/themes.mjs ../.. --check` | Compares the built-in themes. |
| `node app/licenses/generate.mjs --check` | Compares the licence list with `Cargo.lock`. |

The scripts run the repo's TypeScript, so run `vp i` first. The other scripts in `conformance` say in their first lines which test their output is for.

To build packages, see [the release runbook](../../docs/operations/03_release.md#native-client).
