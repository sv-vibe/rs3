# rs3 docs

## Using rs3

New to rs3? Start with the **[User Guide & Index](./user/README.md)** for how rs3 works, prerequisites, expectations, and the complete directory of feature guides.

### Essentials

- [Install rs3](./user/install.md) · [Welcome page](./user/welcome-page.md) · [FAQ](./user/faq.md)
- [Working with threads](./user/thread-sidebar.md) · [Messages and context](./user/composer.md) · [Permission modes](./user/permission-modes.md)
- [Diffs and workspace files](./user/diffs.md) · [Source control](./user/source-control.md) · [Subagents and delegation](./user/subagents.md)
- [Settings and project overrides](./user/project-settings.md) · [Project config (`rs3.json`)](./user/rs3-json.md) · [Multi-repo projects](./user/multi-repo-projects.md)

### Workspace tools & automation

- [Terminal](./user/terminal.md) · [Visual replies & MCP apps](./user/html-renders.md)
- [Text generation models](./user/text-generation.md) · [Prompt links](./user/prompt-links.md) · [MCP servers and skills](./user/tools.md)
- [Activity log](./user/activity-log.md) · [Appearance and themes](./user/appearance.md) · [Keybindings](./user/keybindings.md) · [Keyboard focus](./user/keyboard-focus.md)

### Remote, security & operations

- [Remote access](./user/remote-access.md)
- [Outside agents (MCP)](./user/outside-agents.md) · [Secrets](./user/secrets.md)
- [Background service](./user/background-service.md) · [Usage and limits](./user/usage.md) · [Maintenance & diagnostics](./user/diagnostics.md)
- [CLI reference (`rs3`)](./user/cli.md) · [Diagnostics export](./user/telemetry.md) · [Managed policy](./user/managed-policy.md) · [V1 migration](./user/thread-migration.md) · [Portable handoffs](./user/portable-handoffs.md) · [Question attachments](./user/question-attachments.md) · [Open source licenses](./user/open-source-licenses.md)

### Providers

[OpenCode](./user/providers-opencode.md)

---

## Working on rs3

Start with the [development runbook](./operations/00_development.md)
and [trademark policy](../TRADEMARK.md).

Internal docs preserve architectural decisions, trust boundaries, conventions, and cross-cutting
traps that the source alone does not explain. Most code changes do not need an internal
documentation update. Follow the [documentation rules](../AGENTS.md#documentation) before adding
anything.

### Internals (in reading order)

- [00 · Glossary](./internals/00_glossary.md)
- [01 · Architecture](./internals/01_architecture.md)
- [02 · Effect services](./internals/02_effect-services.md)
- [03 · Providers](./internals/03_providers.md)
- [04 · Environment auth](./internals/04_environment-auth.md)
- [05 · Remote environments](./internals/05_remote.md)
- [07 · Background service](./internals/07_background-service.md)
- [09 · Connection runtime](./internals/09_connection-runtime.md)
- [10 · Web UI](./internals/10_web-ui.md)
- [11 · Native client](./internals/11_native-client.md)
- [14 · UI copy](./internals/14_i18n.md)
- [15 · Testing](./internals/15_testing.md)
- [16 · Performance regression checks](./internals/16_performance-regressions.md)
- [17 · Scripts](./internals/17_scripts.md)

### Runbooks

- [00 · Development and local builds](./operations/00_development.md)
- [01 · Dev container](./operations/01_devcontainer.md)
- [03 · Release](./operations/03_release.md)
- [04 · Observability](./operations/04_observability.md)
- [05 · GitLab pipeline](./operations/05_gitlab-pipeline.md)
