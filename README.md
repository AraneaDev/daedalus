<!-- rumdl-disable MD033 MD041 -->
<div align="center">

# Daedalus

<img src="docs/public/mark.svg" width="56" alt="">

**A workspace for each Git branch.**

[Install](#install) ·
[Documentation](https://araneadev.github.io/daedalus/) ·
[Tool page](https://aranea.dev/tools/daedalus)

[![Release](https://img.shields.io/github/v/release/AraneaDev/daedalus?label=release)](https://github.com/AraneaDev/daedalus/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/AraneaDev/daedalus/ci.yml?branch=master&label=CI)](https://github.com/AraneaDev/daedalus/actions/workflows/ci.yml)

</div>
<!-- rumdl-enable MD033 MD041 -->

Daedalus keeps an agent, terminals, services and tests together for a project.
Switch branches in separate workspaces and return to the running processes for each one.

![An agent reviewing a diff beside a service terminal and test runner](docs/screenshots/desktop-workbench.png)

## Install

Download the installer for Linux, macOS or Windows from
[Releases](https://github.com/AraneaDev/daedalus/releases/latest).
The package includes the desktop app, daemon and CLI. The macOS and Windows installers are unsigned.

## Open a workspace

1. Launch **Daedalus** and choose your project folder.
2. Select **Review setup** and check the suggested agent, service and test commands.
3. Choose **Open workspace** to start the agent. Select **Run tests** when ready.

To start with a shell, run `daedalus-ui --dir . --agent shell` from the project directory.

[Getting started](https://araneadev.github.io/daedalus/guide/getting-started.html) ·
[Agent coordination](https://araneadev.github.io/daedalus/guide/agent-coordination.html)

[License](LICENSE) · [Changelog](CHANGELOG.md)
