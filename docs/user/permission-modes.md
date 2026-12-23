# Permission modes

Permission modes control when an agent must ask for your approval before running commands or editing files. Set the mode per thread from the composer (`mod+shift+a` or the model picker's **Permissions** menu).

Configure the default for new threads in **Settings → Threads → New threads → Permissions** (default: **Full access**; projects can override). Administrators can cap available modes with a [managed policy](./managed-policy.md#permission-modes).

| Mode                  | Behavior                                                                     |
| --------------------- | ---------------------------------------------------------------------------- |
| **Supervised**        | Requests approval for commands and file changes.                             |
| **Auto-accept edits** | Approves file edits automatically; commands and other actions may still ask. |
| **Auto**              | Behaves like **Supervised** with OpenCode, which has no automatic review.    |
| **Full access**       | Runs commands and edits without approval prompts.                            |

Permission modes never stop an agent from asking clarifying questions. Subagent approval requests appear in the parent conversation with the subagent's name so you can approve without switching threads.

## Remembering T3 Code tool approvals

Open **Settings → Tools → T3 Code tools** to revoke an approval. **Reset all** clears the approvals shown by your current filters.

## Git push hooks below Full access

When an agent below **Full access** opens a PR using T3 Code's built-in pull request tool and the push would execute local Git hooks (`pre-push`, `reference-transaction`, or `hook.<name>.command`), T3 Code prompts you every time—naming the branch and hook files/commands—before pushing.

- Declining cancels the push. There is no "always allow" option, and Plan mode prompts too.
- An agent client that can't show this prompt pushes without running hooks, and the agent is told.
- Direct shell commands (`git push`, `glab mr create`) follow OpenCode's normal command approval rules instead.

## How OpenCode applies them

Some read-only actions proceed even in **Supervised**. See [OpenCode approvals](./providers-opencode.md#compaction-approvals-and-catalog-refresh) for what asks and how far **Allow for workspace** reaches.
