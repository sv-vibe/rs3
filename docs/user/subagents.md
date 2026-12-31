# Subagents and delegation

rs3 supports running parallel agents—either spawned natively by a provider or delegated through rs3's orchestration tools—so a parent thread can split up research, implementation, or reviews across models and worktrees.

## Two kinds of subagents

| Type                         | How it starts                                                                                                   | Interactive?                                | Where approvals go                                       |
| ---------------------------- | --------------------------------------------------------------------------------------------------------------- | ------------------------------------------- | -------------------------------------------------------- |
| **rs3-delegated subagent**   | Agent calls `delegate_task` (supports choosing another OpenCode instance or model, or an isolated git worktree) | Yes—has its own composer                    | In the child thread (and surfaced via parent)            |
| **Provider-native subagent** | Spawned internally by OpenCode                                                                                  | Read-only—message the parent thread instead | Bubbles up to the parent thread with the subagent's name |

> Tip: Type `@` and part of a model name (such as `@opus` or `@opus:opencode`) in your prompt to tell the agent which model to delegate to without changing the current thread's model.

## Follow and manage subagents

- Expand the work duration and select a subagent to see its timeline. Use **Show more** to reveal the remaining agents in place and **Show less** to shorten the list.
- **Side panel vs. main view**: Subagents open as a tab in the right panel by default (`Cmd`/`Ctrl`-click or middle-click opens in the main view). Change the default in **Settings → Chat → Open subagents and side chats in**.
- **Stopping & archiving**: Pressing **Stop** on a parent thread also stops its delegated subagents. Wait for or cancel active delegated tasks before archiving the parent thread.
- **Permissions**: A delegated subagent can never exceed its parent thread's [permission mode](./permission-modes.md).
- **PR watching**: Subagents cannot watch pull requests—the parent thread watches PRs instead.

## Helpers on other nodes

In a [node group](./remote-access.md#node-groups), an agent can start delegated subagents on the other nodes, several at once if you like. Ask for it in your prompt: "Run the evaluation on whichever nodes have a free GPU." No approval is needed to start one. It uses the parent's model unless you name another, and never gets more than the parent's permission mode.

- **Files**: A helper works in the same folder as the parent, at the path that node has for it, so both see each other's changes at once. Ask for a separate worktree when they would get in each other's way. The worktree starts from the parent's last commit, so uncommitted changes are missing there. Either way the other node must see the project's folder.
- **Where it shows**: The parent lists the helper with its node and state. Select it to open its thread there. If your app is not connected to that node, this leads to the page where you connect it.
- **Questions and approvals**: A question goes to the parent agent first, which answers it or asks you. An approval waits for you in the helper's own thread. The parent's list says **Waiting for you**, and the thread list marks the parent. Connect your app to that node to give it.
- **Result**: The result returns to the parent by itself and wakes it when it is idle.
- **Stopping**: Stop a helper from the parent's list, in its own thread, or by stopping the parent.
- **A node that goes away**: The list says so within seconds. After five minutes the parent agent is told as well. rs3 does not start the work again elsewhere, because it may still run there. When the node is back, the result arrives as usual. This also holds when rs3 restarts on either node.
