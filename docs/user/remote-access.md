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

## Node groups

Join several Linux machines that each run rs3, such as GPU nodes that share folders over NFS. Agents on one node then see how busy the others are, start [helpers](./subagents.md) there, and can ask to move their thread to another node. You approve each move.

Every node can work on every other with full access, so add only machines you trust equally. A helper never gets more than the permission mode of the thread that started it.

### Set up a group

Open **Settings → Environments → Linked environments**, create a group on one machine, and add the others by their SSH address (`user@host`, `user@host:port`, or an alias from that machine's SSH config). A machine can be in one group. To add nodes you need full access to the machine you add them from.

rs3 picks the first way in that works:

1. SSH from the first machine already works without a password.
2. Your app is connected to the new machine too, with full access. Nothing is asked.
3. rs3 asks for the machine's password. It uses it once and does not store it. If the machine takes no password, rs3 shows a command to run there.

If the first machine does not know the new one yet, rs3 shows its host key fingerprint before anything else. Compare it with the one the machine itself prints; a different one means another machine is answering.

The nodes then link to each other by themselves. A pair that cannot connect is listed with the reason. If one node reaches another under a different name or network, give that pair its own address.

- Nodes talk only over SSH. The port of rs3 does not need to be open, but each SSH server must allow port forwarding.
- rs3 needs to be installed on every node. It is started over SSH when it is not running, but a [background service](./background-service.md) is better: the node is then also back after a restart.
- Each node has its own SSH key for this. rs3 adds one line per node to `~/.ssh/authorized_keys`, marked `rs3-group:`, and deletes only those lines when a node leaves.
- Shared folders need NFS 4.1 or newer.
- If the nodes share a home folder, give each its own rs3 folder and OpenCode data folder on a local disk: set `RS3_HOME` and `XDG_DATA_HOME`. A database that two machines write to over NFS can break.
- A node that is offline hears of changes when it is back. You can remove it meanwhile; the others refuse it from then on.
- An administrator can turn groups off with a [managed policy](./managed-policy.md#other-capabilities).

### Shared projects

A project you create on one node appears on every node that sees the same folder, also where the share, or only a part of it, is mounted at another path. This includes projects you had before the group, and nodes that join later or were offline. The app shows the copies as one project. A folder that only one node sees stays a project of that node.

When you remove such a project, choose between this node and all nodes. A project removed from a node does not come back there by itself. Files are never deleted. Only adding and removing is shared: project settings stay separate on each node.

Each node keeps its own [worktrees](./thread-sidebar.md) of a shared project, on its own disk, and a branch can be in use on one node at a time. rs3 locks these worktrees, because Git on the other nodes takes them for deleted. Delete them in rs3, or on their own node with `git worktree remove --force --force <folder>`.

### Move a thread to another node

An agent can ask to continue on another node, for example because a GPU is free there. It asks with a card in the thread: accept it, choose another node, or decline. The card shows how busy each node is right now, and the thread list marks the thread as waiting for you. To move a thread yourself, choose **Continue on another node** in its menu or the command palette.

The whole thread moves: its messages, attachments, settings and the agent's own session, so the agent still sees the results of its earlier commands. It goes on by itself on the other node. Files come along as they are, including uncommitted changes. When both nodes see the same folder, the thread stays in it. Otherwise the other node makes its own worktree on the same branch.

What stays behind:

- Running commands, terminals and ports. A thread with background commands, helpers or queued messages does not move until they are done.
- Files that Git ignores, such as virtual environments, datasets and build output, when the other node makes its own worktree. They stay in the old folder, which is kept until you delete the old thread. The project's setup script runs on the other node first.
- Files outside the project, such as a local Python environment.
- [Scheduled tasks](./project-settings.md#scheduled-tasks-and-webhooks) of the thread. They turn off at their next run. Turn them on again when the thread is back, or create them on the other node.

If you accept while the agent still works, the thread moves once its turn ends. A new message from you cancels that. An unfinished merge or rebase, or another thread in the same worktree, also stops a move, and the thread says why.

The old copy closes and links to the new one. It shows whether the thread is running, waits for you, is finished, or cannot be reached. The thread list marks it when it waits for you. **Take back** brings the thread home with everything that happened there. If your app is connected to the other node too, it opens the thread there by itself and takes an unsent message along, and the list shows only that copy. To bring the thread back from there, move it to its first node again. Once you archive or delete the thread there, the old copy stays out of the list too. Unarchive the thread there to see it again. If your app is not connected to that node, the old copy is listed.

If the connection breaks during a move, rs3 waits for the other node to say whether the thread arrived, so that it never runs in both places. If that node does not come back, you can go on with the old copy as it was. Should the node return later, its copy goes on too.

The agent continues from the messages alone if its session cannot move, for example when OpenCode on the other node is older. The thread then says so. If a policy of the other node does not allow the thread's permission mode, it runs there in a lower one.

### Machines panel

In the [native app](./install.md#native-app-windows-and-linux), **Machines** beside Settings and Usage shows the CPU, memory and GPUs of every node, now and over the last hour. Point at a graph to compare all nodes at the same moment. Open a machine to see each GPU with its memory and who uses it. GPU figures need `nvidia-smi` on the node.

The panel and the agents get the same figures. rs3 does not reserve GPUs or limit who uses them.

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
