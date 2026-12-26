# Remote access

Drive rs3 from a browser or another desktop app while your agents run on a host computer or server. The host must stay awake and running while you work.

## Pair over a LAN or private network

- **Desktop host**: Enable **Settings → Sharing & access → Network access** (restarts desktop) and create a one-time pairing link.
- **CLI host**: Run `rs3 up --lan` (background service) or `rs3 serve --lan` (foreground), then run `rs3 pair` to generate a QR code / pairing URL (`rs3://pair` opens directly in the desktop app).
- **Session lifetime**: Paired devices stay signed in while active; sessions unused for 30 days must re-pair.

### Reach one machine several ways

A host can have multiple routes (LAN, VPN, another URL, SSH). rs3 learns LAN routes from any host that has network access on. It reconnects over the route that worked last, then moves to a higher-priority route once that one is connected, so switching never interrupts your session. Reorder or add routes in **Settings → Environments** (**Add route**).

### Balance new threads across machines

With 2+ connected machines, enable **Settings → Environments → Load balancing** (per client) to auto-select a host for new threads in shared projects. Set each machine to **Prefer**, **Normal**, **Less often**, or **Manual only**.

### Machines that are often offline

rs3 learns which machines stay online. A machine that is online less than 22 hours on most days, such as a laptop, counts as often offline after two days of use. While another machine is connected or connecting, rs3 loads without waiting for it and does not report it as failing to connect. Load balancing picks it only when no other machine can take the thread, also while it is online. There is no setting.

## Desktop-managed SSH

In the desktop app, open **Settings → Environments → Add environment → SSH** and enter a host or SSH alias (e.g. `user@example.com`). The Linux or Apple Silicon macOS host downloads the rs3 runtime to `~/.rs3/runtime`, starts or reuses a server, and manages port forwarding automatically.

- The [native app](./install.md#native-app-windows-and-linux) for Windows brings the server and OpenCode for Linux x64 hosts and sends them over the SSH connection. Such a host downloads nothing; it needs `tar`, `gzip` and Git, and Debian 12 or newer. The next two points do not apply to it, except that you still sign in to OpenCode on the host: open a terminal in rs3 and run `opencode auth login`.
- Set `RS3_RELEASE_BASE_URL` to [your release mirror](./install.md#command-line) in the environment of the desktop app, or install the same `rs3` version on the host first.
- OpenCode must be on a non-interactive login shell's `PATH` (check with `ssh user@example.com 'sh -lc "command -v opencode"'`).
- For 2FA/Duo hosts on macOS/Linux, enable SSH `ControlMaster` in `~/.ssh/config` and open a terminal SSH session first.
- Revoke unused SSH sessions in **Settings → Sharing & access** or `rs3 auth session revoke <id>`.
- If you open the rs3 app on the host itself while a server started over SSH uses the host's default rs3 home, the app stops that server and uses the home, and the SSH environment reconnects to the app's server. This interrupts work running on that server. A server from a newer rs3 version is left running, and the app explains how to stop it.

## Servers on a remote environment

- **Port forwarding (desktop)**: Forward any remote host port to your local `localhost` via the thread's **Servers** list or **Forwarded ports** in the command palette. Forwarded pages open in your system browser.
- **Local servers**: rs3 lists listening ports from your terminals and agents as `http://localhost:<port>`. Disable discovery with `RS3_PORT_DISCOVERY=0`.
- **Disable port forwarding**: Turn off **Settings → Sharing & access → Preview tunnel** on the host (or via [managed policy](./managed-policy.md#other-capabilities)).

## Manage or revoke access

Manage pairing links and active client sessions in **Settings → Sharing & access** or via `rs3 auth --help`.

- **Scoped tokens**: Pass `--scope <scope>` (repeatable) to `rs3 pair`, `rs3 auth pairing create`, or `rs3 auth session issue` to restrict permissions (e.g. `orchestration:read`, `source-control:write`, `filesystem:read`, `filesystem:write`, `terminal:operate`). Cloning a repository, or creating a worktree in a folder you name, needs both `source-control:write` and `orchestration:operate`. Re-pair with a fresh link to change an existing client's scopes.
- Treat pairing URLs and codes as passwords—never paste them into logs or screenshots.

## Desktop app as a remote only

Switch off **Settings → Environments → Local environment** in the desktop app to run with no local server, WSL backend, or incoming connections while continuing to drive remote hosts (if a local background service uses the same rs3 home, **Open in** still works locally).
