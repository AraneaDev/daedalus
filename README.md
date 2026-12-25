<!-- rumdl-disable MD013 MD033 MD041 -->
<!-- aranea-top:start -->
<div align="center">

<h1><picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/public/banner-light.svg">
  <img src="docs/public/banner.svg" alt="Daedalus: A workspace for each Git branch." width="100%">
</picture></h1>

[Install](#install) · [Documentation](https://daedalus.aranea.dev) · [Tool page](https://aranea.dev/tools/daedalus)

[![Release](https://img.shields.io/github/v/release/AraneaDev/daedalus?label=release&labelColor=191d26&color=00744a)](https://github.com/AraneaDev/daedalus/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/AraneaDev/daedalus/ci.yml?branch=master&label=CI&labelColor=191d26)](https://github.com/AraneaDev/daedalus/actions/workflows/ci.yml)
[![Tested on Linux, macOS, Windows](https://img.shields.io/badge/tested%20on-Linux%20%7C%20macOS%20%7C%20Windows-5b3fe0?labelColor=191d26)](https://github.com/AraneaDev/daedalus/actions/workflows/ci.yml)
[![License](https://img.shields.io/github/license/AraneaDev/daedalus?label=license&labelColor=191d26&color=5b3fe0)](LICENSE)

</div>
<!-- aranea-top:end -->
<!-- rumdl-enable MD013 MD033 MD041 -->

Daedalus keeps an agent, terminals, services and tests together for a project.
Switch branches in separate workspaces and return to the running processes for each one.

![An agent reviewing a diff beside a service terminal and test runner](docs/screenshots/desktop-workbench.png)

- [Organize terminals][organize] by task and preview output without switching panes.
- [Customize the side panels][choose] to keep a server, test runner or shell beside your agent.
- [Review changes][review] in the browser or open the Agent Board to check requests from your team.

## Install

Download the installer for Linux, macOS or Windows from
[Releases](https://github.com/AraneaDev/daedalus/releases/latest).
The package includes the desktop app, daemon and CLI. The macOS and Windows installers are unsigned.

## Open a workspace

1. Launch **Daedalus** and choose your project folder.
2. Select **Review setup** and check the suggested agent, service and test commands.
3. Keep only the agent selected and choose **Open and start 1 terminal**.
   Select **Run tests** when ready.

To start with a shell, run `daedalus-ui --dir . --agent shell` from the project directory.

[Getting started](https://daedalus.aranea.dev/guide/getting-started.html) ·
[Agent coordination](https://daedalus.aranea.dev/guide/agent-coordination.html)

[organize]: https://daedalus.aranea.dev/guide/workspaces.html#organize-terminals-by-task

[choose]: https://daedalus.aranea.dev/guide/workspaces.html#choose-what-runs-in-each-side-panel

[review]: https://daedalus.aranea.dev/guide/workspaces.html#review-git-changes

<!-- aranea-end:start -->

---

[Documentation](https://daedalus.aranea.dev) · [Changelog](CHANGELOG.md) · [License](LICENSE)

See the other [Aranea tools](https://aranea.dev/tools).

<!-- aranea-end:end -->
