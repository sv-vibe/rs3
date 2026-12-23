# FAQ

## Is T3 Code a harness?

T3 Code runs [OpenCode](./providers-opencode.md) and lets you manage its threads, projects, and tools.

## Why use T3 Code?

- **Multiple instances** let you keep separate accounts or endpoints in one place.
- **Remote-first**: Run `t3 up` on any box and drive it from anywhere.
- **Open source (MIT)**: Fork the source code under your own branding if you ever want something different.

## How much does T3 Code cost?

Nothing. You pay your own model/agent providers.

## Can I fork or redistribute T3 Code?

Yes, for the source code. The [MIT License](https://github.com/pingdotgg/t3code/blob/main/LICENSE) covers source code only—not T3 Code's trademarks, name, wordmark, logos, or icons. Any public fork or build must use its own branding and clearly state that it is unofficial and not affiliated with T3 Tools, Inc. See [TRADEMARK.md](https://github.com/pingdotgg/t3code/blob/main/TRADEMARK.md).

## How do I use T3 Code remotely?

Your agents run wherever the T3 Code server runs (desktop, server, or VPS). Run `t3 up` on that machine and pair over your LAN. See [Remote access](./remote-access.md).

## How do I use T3 Code on my phone?

Install the [iOS](https://apps.apple.com/us/app/t3-code-remote-claude-more/id6787819824) or [Android](https://play.google.com/store/apps/details?id=com.t3tools.t3code) app and connect it to your computer with a pairing link. The phone is a remote control—your host computer runs the agents and must stay on. See [Mobile app](./install.md#mobile-app) and [Remote access](./remote-access.md).

## Can I use multiple accounts?

Add separate work and personal instances in **Settings → Providers**. Select the instance you want to use in the model picker.

## Can I use an API key or OpenRouter instead of a subscription?

Yes. Configure the model provider in [OpenCode](./providers-opencode.md) on the host.

## Does T3 Code support local models?

No. T3 Code focuses on frontier coding agents.

## Does my code go to T3 servers?

No. Code and prompts go directly from your machine to your chosen provider.

No. This app collects no usage analytics. You can export diagnostics to your own OpenTelemetry collector: see [Diagnostics export](./telemetry.md).

## Worktrees are eating my disk. How do I clean them up?

Enable automatic cleanup in **Settings → Worktrees → Cleanup**, or run **Delete now** in **Settings → Maintenance → Cleanup**. See [Storage cleanup](./project-settings.md#storage-cleanup).

## Does it work on Windows, Mac, and Linux?

Yes, all three (desktop app and CLI). Note: there is no standalone `t3` binary for Intel Macs (use the desktop app there), and Windows users can also run agents inside WSL. See [Install](./install.md).

## Why is my provider not showing up?

Check that OpenCode is on the server’s `PATH`. Run `opencode auth login` on that machine and set **Binary path** in **Settings → Providers** if needed.
