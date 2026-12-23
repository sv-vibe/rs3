# Outside agents

Connect OAuth-capable MCP clients to your rs3 environment over MCP to read projects/threads, launch and message threads, and monitor events.

## Quick setup

- On a headless host, run `rs3 mcp url` to print the running server's MCP endpoint. Use `rs3 mcp url --json` for JSON output.
- To copy the raw MCP endpoint (`https://<environment-address>/mcp`) of the machine you are on, use **MCP URL** in **Settings → Sharing & access**: use a reachable HTTPS address or localhost.

In the client, add a custom remote MCP server pointing to `https://<environment-address>/mcp` with **OAuth** authentication (no client ID or secret needed).

## Approve access and permissions

The first time an outside agent connects, approve its sign-in page (via an already-authorized browser, or a one-time pairing code from **Settings → Sharing & access** / `rs3 auth pairing create`).

- **Read only**: Inspect projects, threads, providers, and models.
- **Supervised → Full access**: Also launch, message, and stop threads up to the granted permission mode. Managing [workflow runs](./workflows.md) or using approval-skipping agent modes requires **Full access** (or your policy's maximum mode).
- Sign-ins last **30 days**; revoke anytime in **Settings → Sharing & access**.

## Available tools and limits

Tools that act as a running rs3 thread (`delegate_task`, `create_threads`, `request_secret`, `html_render`, `rs3_worktree_handoff`) only work for agents running **inside** rs3.

- Use `rs3_thread_launch` + `rs3_thread_wait` / `rs3_thread_read` to run and follow work.
- If a launch reply is lost, call `rs3_thread_list` from the same session with the original `clientRequestId` and project. Use `allProjects: true` for Scratch. An empty list can mean the launch is still in flight. Retrying `rs3_thread_launch` can start work if the first request never arrived.
- Pass `projectId` or `threadId` explicitly (or `allProjects: true` on `rs3_thread_list`).
- **MCP Events (`io.modelcontextprotocol/events`)**: Bots can poll, stream, or subscribe via HTTPS webhooks (up to 1-hour leases; latest 1,000 milestones buffered in memory) for turn, approval, PR watch, and workflow events. For local webhook testing, set `RS3_MCP_WEBHOOK_ALLOWED_HOSTS=localhost,127.0.0.1` on the server.

## Host scripts (`rs3 thread`)

On the server machine itself, drive threads directly without OAuth:

```sh
id=$(rs3 thread start . "Find why the tests are slow")
rs3 thread send "$id" "Now fix it" --wait
rs3 thread send "$id" "Start over: review the diff" --fresh
rs3 thread show "$id"
rs3 thread configure "$id" --provider opencode --model openai/gpt-5.5
rs3 thread list
```

- Pass `--worktree <base-branch>`, `--title` / `--generate-title`, `--provider <id> --model <slug>`, `--option id=value`, or `-` to read the prompt from stdin.
- `--wait` prints the reply and exits `1` on failure/stop or `2` when waiting for user input. Add `--json` for structured output including the thread ID.
- `rs3 thread configure` prints a thread's provider and model. With `--provider` and `--model` (and `--option`), it saves them right away, as the `rs3_thread_configure` tool does. A running turn keeps its model, and the next turn uses the new one. A running turn blocks a provider change.
- To start a fresh provider session in the same thread, pass `--fresh` to `rs3 thread send`. The composer's `/clear` does not work here: `rs3 thread send` passes it to the provider as ordinary message text.
- `rs3 thread list` shows a thread that asked a question as `needs input`. `rs3 thread send` answers that question instead of queuing a new turn. With `--fresh` it exits with an error until the question is answered.
