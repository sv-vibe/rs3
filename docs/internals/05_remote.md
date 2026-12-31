# Remote architecture

Each connection joins a client to one environment over HTTP and WebSocket. Direct access
and SSH change how the client reaches the server; they do not introduce a different
execution model.

## Identity is independent of the route

- An environment keeps its ID across restarts and endpoint changes. Repository identity can
  correlate clones across environments (preferring `upstream` for PR features, grouping forks by
  `origin`), but work crosses environments only inside a [node group](#node-groups).
- [Environment ID initialization](../../apps/server/src/environment/ServerEnvironment.ts) publishes
  atomically and retains repair state so concurrent initializers choose the same winner; do not
  sweep that recovery state as temp cleanup.
- **Routes are untrusted hints.** Only the connecting client can prove reachability. Never fall back
  to loopback when a shareable endpoint is unavailable (loopback names the client's own machine).
  Verify a direct or learned route answers as the expected environment before sending credentials,
  and never let a token paired over HTTPS downgrade to plain HTTP.
- Pull request routing trust covers the saved route set: adding or changing a route revokes trust;
  reordering does not.

## Port forwarding tunnels loopback

A forwarded port is a local listener on the desktop that tunnels loopback connections through
`/api/preview/tunnel` on the environment's own origin:

- **Media tickets and local-owner check.** Desktop main holds no environment credentials, so the
  renderer supplies a media ticket per connection (also tracking route switches). Because a
  forwarded port is a plain local port, on Linux and macOS its listener serves only connections the system attributes to the current OS user (`/proc/net/tcp`
  on Linux, `lsof` on macOS), and a connection whose owner cannot be read is refused. On Windows
  the listener does not check the owner.

## Access and process ownership are separate

- [SSH cleanup](../../packages/ssh/src/tunnel.ts) stops a remote server only if the launcher started
  it; a server discovered already running must survive client disconnect.
- Remote servers outlive client releases. Clients negotiate features via advertised capabilities
  rather than assuming version parity.

## Node groups

Linux machines that a user joined into a group in Settings let each other's agents work there
without asking per call. Joining is the consent. Every member holds the whole
[group](../../apps/server/src/peer/NodeGroup.ts), any member can change it, and a node is in at most
one.

- **Links run over SSH only.** A [link](../../apps/server/src/peer/PeerLinks.ts) is a tunnel to the
  peer's loopback port, and the peer's session on top. Nodes need no open port, certificate or
  discovery, and whoever may sign in over SSH as that user already owns the peer's rs3.
- **Every node has its own SSH key,** used by rs3 alone and with its own `known_hosts`. A link reads
  the user's SSH config only for the way to the machine: host, port, user and proxies. It never
  signs in to the node with a key from there, because then taking a node's line out of
  `authorized_keys` would not keep it out. In `authorized_keys` rs3 adds and removes only the lines
  that end in its own `rs3-group:` comment. Each node writes the lines of all members, itself
  included, because members can share one home directory.
- **The tunnel's far end proves itself before any credential goes there.** The environment ID is
  public, and once rs3 stops, another account on the peer can listen on its port. The peer therefore
  answers a random challenge with a key it handed over by SSH when the link was made. The answer
  covers the port it was asked on, so it cannot be fetched from the real server and passed on.
- **Membership and the SSH key are the authority, not the session.** A link whose session ended signs
  in again by itself. To keep a node out, remove it from the group; ending its session in Sharing &
  access only interrupts it.
- **The higher revision of the group wins,** and at equal revisions the one changed by the greater
  environment ID, so all members settle on the same document without a leader. Membership is merged
  instead: a node that was away must not bring a removed node back or lose one that was added. That is
  why each member carries the revision it joined with, and each removed node the one it went with. Of
  two addresses or names set at the same time, one is lost and has to be set again.
- **A node's own entry follows the node.** Its name and keys are compared with every group it hears of,
  never written before it has heard from another member, which may hold a newer group.
- **A removed node is told once it can be reached.** Until then the others keep their link to it, not
  its key or its access. One that leaves tells whoever is connected. If nobody is, the others list it
  as failing until someone removes it.
- **A node remembers the groups it left** and takes one of them only when a user adds it again. Members
  that share a home directory share `authorized_keys`, so a missing line alone cannot keep it out.
- **Refused SSH sign-ins are retried slowly.** Many servers ban an address after a few, and that would
  lock out the user's own `ssh` from there too.
- **A helper on another node is an ordinary thread there,** and the parent's node only follows it. So a
  node that does not answer never ends a task: the work may go on there, and starting it again could
  have two agents write to the same folder. Only its result, a stop, or the node leaving the group does.
- **Mode ceilings always narrow.** A forwarded call carries the calling agent's modes in
  `Rs3-Mode-Limit`; the receiving `/mcp` can only lower them. All agents of a node share its session,
  so their idempotency keys are hashed with the caller's namespace before they leave.
- **A thread that moves is live on one node only.** Until the
  [import](../../apps/server/src/peer/handoff/ThreadHandoff.ts) is sent, any failure lets it go on
  where it is. Afterwards only the other node's answer counts, and the old copy waits for it as long as
  it takes, also after a restart of either node. An error from there therefore has to mean that
  nothing of the thread stayed there. Only the user can end that wait, and accepts two copies by it.
- **A card or an approval that waits must show in the thread list.** It outlives the turn that led to it,
  and the client may not see the helper's node at all, so the parent's own server says that it waits.
- **OpenCode's session travels as OpenCode wrote it.** The pinned schema would drop what a newer
  version added, and OpenCode itself drops fields it does not know. So an older OpenCode refuses the
  session, and the agent goes on from text.
- **Run rs3 as a [background service](./07_background-service.md) on every node.** A link starts rs3
  where none runs, but that server belongs to no service manager: nothing brings it back after a crash
  until the next try, or after a restart until another node connects.

### Worktrees in shared projects

Nodes share a project's `.git` but not the folders of its worktrees. Git keeps the worktrees of all
nodes in one list and takes a folder it cannot see for a deleted one, so in a shared project:

- **A bare `git worktree prune` is never right.** It drops the worktrees of the other nodes; their
  folders then stop working and cannot be repaired. Drop the one registration that is this node's.
- **Every worktree stays locked, with a reason that names its node.** That also stops a prune by a user
  or an agent. rs3 opens only its own locks, and removes without unlocking first.
- **The folder's name contains the node.** Nodes with the same home and mount paths would otherwise
  choose the same path, and Git keeps one worktree per path.
- **A ref per branch says which node works on it** ([branchOwner.ts](../../apps/server/src/vcs/branchOwner.ts)).
  Git's own check lets two nodes check out one branch when they do it at once, and the commits of one
  then silently undo those of the other. The ref changes only by compare-and-swap.

A thread that moves takes its worktree along through the shared `.git`
([WorktreeMove.ts](../../apps/server/src/peer/handoff/WorktreeMove.ts)). The old node saves files and
index under a hidden ref and lets go of the branch. The new one builds a complete worktree, and only
then takes the branch with that same compare-and-swap. It alone decides which node goes on, whatever
crashed and whichever answer was lost. The old folder stays, as it holds the ignored files, and is used
again when the thread returns and nothing changed in it.

A move that did not arrive ends only once the old node has the branch back. When that fails, for example
on a full disk, the thread stays on its way and rs3 tries again: a thread that went on without it could
run no turn, and its branch would count as moving for good. The same holds for a folder both nodes see,
which the new node owns from the import on: the old node takes it back, as only it knows that the thread
goes on there.

An explicit `git gc` while another node commits can lose objects. Git has the same race on one machine,
but nobody sees the other node's commits, so rs3 must not run one in a shared project.
