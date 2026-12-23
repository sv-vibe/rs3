# CLI reference (`rs3`)

The `rs3` command runs and manages rs3 servers, background services, remote access, threads, workflows, and diagnostics. Run `rs3 --help` or `rs3 <command> --help` for full flags.

See [Install rs3](./install.md#command-line) for installation.

## Running and connecting

| Command                    | Description                                                                                          |
| -------------------------- | ---------------------------------------------------------------------------------------------------- |
| `rs3 [path]` / `rs3 start` | Start a foreground server and open the web app (optionally in a project directory).                  |
| `rs3 serve`                | Start the server without opening a browser (`--lan`, `--host`, `--port`, `--base-dir`).              |
| `rs3 app [path]`           | Open a directory as a project/thread in the running desktop app.                                     |
| `rs3 up`                   | Interactive setup for remote access over LAN plus background service (`--lan`, `--no-lan`, `--yes`). |
| `rs3 status`               | Show how other devices can reach this host (`--json`).                                               |
| `rs3 pair`                 | Generate a one-time pairing URL / QR code (`--scope <scope>`).                                       |
| `rs3 mcp url`              | Print the running host’s MCP endpoint (`--json`).                                                    |

## Background service

| Command         | Description                                                                                                                                         |
| --------------- | --------------------------------------------------------------------------------------------------------------------------------------------------- |
| `rs3 service`   | Manage the background service (`install`, `status`, `restart`, `uninstall`, `protect [--undo]`). See [Background service](./background-service.md). |
| `rs3 install`   | Install this version as the `rs3` command. To install the background service, run `rs3 service install`.                                            |
| `rs3 uninstall` | Remove the launcher, background service, and downloaded versions (keeps `~/.rs3/userdata` and `service.env`).                                       |

## Threads, projects, and workflows

| Command        | Description                                                                                                                                                                                                                 |
| -------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `rs3 thread`   | Script threads on the host (`start`, `send`, `show`, `configure`, `list`; supports `--wait`, `--json`, `--worktree`, `--provider`, `--model`, `--option`). See [Host scripts](./outside-agents.md#host-scripts-rs3-thread). |
| `rs3 project`  | Manage projects on the host (e.g. `rs3 project add <path> --track <folder>`).                                                                                                                                               |
| `rs3 workflow` | Start and steer durable workflows (`start`, `list`, `show`, `resume`, `cancel`, `questions`, `signal`, `withdraw`, `hooks`, `store`). See [Workflows](./workflows.md).                                                      |

## Environments, auth, themes, and policy

| Command           | Description                                                                                                                                             |
| ----------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `rs3 environment` | Name this environment on every device (`rs3 environment name "Big Box"`, `--reset`).                                                                    |
| `rs3 auth`        | Manage pairing codes and sessions (`pairing create`, `session list/revoke/issue`).                                                                      |
| `rs3 theme`       | Manage server-published themes (`set <id>`, `clear`, `show`). See [Appearance](./appearance.md#environment-themes).                                     |
| `rs3 policy`      | Validate, inspect, sign, and generate MDM/GPO templates for [managed policies](./managed-policy.md) (`check`, `show`, `settings`, `templates`, `sign`). |

## Diagnostics and maintenance

| Command             | Description                                                                                                            |
| ------------------- | ---------------------------------------------------------------------------------------------------------------------- |
| `rs3 doctor`        | Inspect database size and reclaim disk space (`--dry-run`, `--fix`); names a settings file it cannot read.             |
| `rs3 usage`         | Print quotas or token totals as JSON (`limits`, `tokens`). See [Usage and limits](./usage.md#read-usage-from-the-cli). |
| `rs3 trace summary` | Summarize local server trace latency and errors (`--since 30m`, `--limit 50`).                                         |
