# Running T3 Code in the background

Run T3 Code as a background user service on Linux, macOS, or Windows so your host stays reachable without keeping a terminal open.

## Manage the service

Install the `t3` CLI first ([Command line](./install.md#command-line)), then run these commands on the host machine:

| Task                                    | Command                                                   |
| --------------------------------------- | --------------------------------------------------------- |
| Set up access from other devices        | `t3 up`                                                   |
| Check how other devices reach it        | `t3 status`                                               |
| Install and start (or repair)           | `t3 service install`                                      |
| Check status and log path               | `t3 service status`                                       |
| Install a different release             | Install that `t3` version, then run `t3 service install`. |
| Restart                                 | `t3 service restart`                                      |
| Stop and remove from startup            | `t3 service uninstall`                                    |
| Remove service, launcher, and downloads | `t3 uninstall` (keeps `~/.t3/userdata` and `service.env`) |

- If the `t3` you run is not an installed release, such as a source build, `t3 service install` downloads that version. Set `T3CODE_RELEASE_BASE_URL` to [your own release mirror](./install.md#command-line) first.
- Pairing codes are never written to logs; run `t3 pair` or `t3 up` on the host to connect a device.

## Local network access

To pair devices over your LAN, run `t3 up --lan` (sets `T3CODE_LAN=true` in `service.env`), or `t3 up --no-lan` to stop. `T3CODE_HOST` overrides `T3CODE_LAN`.

## Configure the service environment

Add `KEY=VALUE` entries to `service.env` in your T3 home directory (`~/.t3/service.env` by default). Values are literal (quote spaces or `#`; no shell expansion) and survive installs and updates.

```dotenv
T3CODE_PORT=3773
T3CODE_HOST=127.0.0.1
```

- `PATH`, `T3CODE_HOME`, `T3_BOOT_SERVICE_UNIT`, and `T3_SERVICE_LAUNCHER_CONTEXT` cannot be overridden here.
- Run `t3 service restart` after editing (and `chmod 600 ~/.t3/service.env` if it holds secrets).

## Platform support

- **Linux**: Requires systemd user services with lingering enabled so T3 Code starts at boot and survives logout.
- **macOS**: Starts at login, stops at logout. Keep the Mac logged in and awake for unattended access. If agents can't read Desktop/Documents/Downloads, grant Full Disk Access to the `t3` path in `~/Library/LaunchAgents/com.t3tools.t3code.service.plist`. That path stays the same across updates, so the grant carries over; a service installed by an older version moves to it when reinstalled and needs the grant once more.
- **Windows**: Runs windowless via Task Scheduler (`t3code-<domain>-<user>`) while signed in and auto-restarts on exit. Lock the screen instead of signing out for unattended access.

## Keep the server responsive under memory pressure (Linux)

On Linux, agents run at lower priority than the server, but heavy memory use can still trigger the OOM killer. Run as your normal user:

```sh
t3 service protect
```

It previews system changes, asks for confirmation and `sudo`, and optionally protects SSH too. Run `t3 service restart` for OOM-killer protection to take effect, or `t3 service protect --undo` to remove it.

When the host is in trouble, the sidebar says so: **Low on memory** (this can happen before
memory runs out), **Almost out of disk space** (where T3 Code keeps its data and
worktrees), **Machine overloaded** (work waiting for a CPU), or **Disk I/O waits**
(some tasks are waiting for disk reads or writes).
A machine that is merely busy shows nothing. With several machines in trouble,
one notice covers them all. On Linux the warning names the agents using the most
memory or CPU, and you can force stop one there to free the machine for the
rest. Their threads also show a warning icon in the thread list.

You can hide the notice until the problem clears, for an hour, or until tomorrow. Hiding
lasts only on that device, and a different problem always shows. A notice hidden
until the problem clears also shows again if the problem comes back later, or if
no device was connected to that machine for a while. The thread warning icons
stay. A machine running an older T3
Code can't tell when a problem clears, so there only the timed choices are
offered.

## Troubleshooting

Run `t3 service status` on the host to see the log path and health checks:

| Status                                 | Fix                                                                                                                                             |
| -------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------- |
| `linger-disabled`                      | Run `sudo loginctl enable-linger "$(id -un)"` (or `ssh -t your-server '...'`), then retry setup as your normal user. Never run T3 Code as root. |
| `linger-unavailable`                   | Check `loginctl show-user "$(id -un)" --property=Linger` and verify `systemd-logind`.                                                           |
| `user-manager-unavailable`             | Run `systemctl --user status` in a login session to verify systemd user support.                                                                |
| `service-disabled` / `service-stopped` | Check the log and `systemctl --user status t3code.service`, then run `t3 service install`.                                                      |
| `restart-pending`                      | Run `t3 service restart` to switch to the newly installed version.                                                                              |

## Reclaim database space

T3 Code automatically prunes old internal history while keeping conversations. To keep large databases small, turn on **Settings → Labs → Delete old tool calls** on each machine. Once its database passes 1 GiB, T3 Code then permanently deletes tool calls, their output and reasoning that nobody has needed for a while:

- **Subagents:** after 2 days without activity. The parent thread keeps the prompt and the answer.
- **Other threads:** after 30 days without activity.
- **Compacted threads:** 2 days after a compaction, long tool input and output from before it goes. The calls stay with the start and end of a long input, and commands keep the last 2,000 characters of their output.

Messages, answers, plans, failed steps, checkpoints, rendered pages, side chats and anything a live fork still shows stay. Turning it off stops the deletion but does not bring anything back. The provider's own session files are separate and are not changed.

With or without it, very long tool input and output is shortened when it is saved.

Older databases that still hold freed space show a **Reclaim** button in **Settings → Maintenance** when at least 1 GiB is reclaimable (pauses the server/agents during repair).

For manually started servers (or CLI use), stop any hand-started server or desktop app and run:

```sh
t3 doctor          # Interactive repair (auto-stops/restarts a background service)
t3 doctor --dry-run
t3 doctor --fix    # Non-interactive recommended repairs
```

- Needs free disk space of ~2× active data size (in `TMPDIR`/`/var/tmp` and beside the database). Large databases can take over an hour.
- `t3 doctor` optionally offers to remove the legacy pre-0.1.0 `state.sqlite` backup only when all active projects and threads exist in the current database (`--fix` never deletes it automatically).
