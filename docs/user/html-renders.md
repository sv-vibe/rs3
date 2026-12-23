# Visual replies and MCP apps

Agents can render self-contained HTML visuals (charts, diagrams, tables, image collages, mockups) and interactive MCP Apps inline in a thread.

## Visual replies (HTML renders)

Ask an agent for a visual (e.g. "show this as a chart" or "make a collage of these screenshots"). The rendered page appears above the agent's reply, adapts to your light/dark theme, and runs sandboxed away from your T3 Code session.

- **Find in thread** searches the text saved when a visual is published. It jumps to the matching visual and outlines it. You cannot search visuals published before this version or on a server without an installed browser.
- **Local images**: Embedded when published so they stay intact even if the original files move or are deleted. Only threads with Full access can reference a local image by path; other threads embed it as a `data:` URI.
- **Preview browser**: Before publishing, agents check their visual with the Chrome, Edge or Chromium installed on the machine that runs the T3 server. It starts in the background with an empty temporary profile, separate from your own browsing. Nothing is downloaded. To use a browser from another location, set `T3CODE_BROWSER_PATH` to its executable in the server environment and restart. Never run the T3 server as root (Chrome's sandbox rejects root); if sandboxing is impossible on your host, set `T3CODE_SERVER_BROWSER_SANDBOX=0` and restart.
- **Network restrictions**: Previews can load public CDN assets but block private/local-network IPs. Without internet access, ask the agent to inline every resource. If Clash/Mihomo fake-IP DNS causes CDN loads to fail, inline the resource, add the host to `fake-ip-filter`, or switch proxy DNS to `redir-host`.

## MCP apps

MCP servers supporting the [MCP Apps](https://github.com/modelcontextprotocol/ext-apps) standard render interactive UIs directly below their tool calls.

- **Safety**: T3 Code asks before an MCP app runs non-read-only server tools, posts messages to the thread, or saves files. Navigating away from its own page stops the app.
- **Session requirement**: Apps remain viewable after a turn ends, but interacting with them requires the thread's agent session to be running.
- **Full screen**: Expand an app full screen and press `Esc` (or the corner button) to return to the thread.
