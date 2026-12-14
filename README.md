<!-- rumdl-disable MD033 MD041 -->
<div align="center">

# Daedalus

<img src="docs/public/mark.svg" width="56" alt="">

**A workspace for each Git branch.**

[Install](#install) ·
[Documentation](https://araneadev.github.io/daedalus/) ·
[Tool page](https://aranea.dev/tools/daedalus)

[![Release](https://img.shields.io/github/v/release/AraneaDev/daedalus?label=release)](https://github.com/AraneaDev/daedalus/releases)
[![Tool page](https://img.shields.io/badge/tool%20page-aranea.dev-0b7285)](https://aranea.dev/tools/daedalus)
[![CI](https://img.shields.io/github/actions/workflow/status/AraneaDev/daedalus/ci.yml?branch=master&label=CI)](https://github.com/AraneaDev/daedalus/actions/workflows/ci.yml)
[![License](https://img.shields.io/github/license/AraneaDev/daedalus?label=license)](LICENSE)
[![Language](https://img.shields.io/github/languages/top/AraneaDev/daedalus)](https://github.com/AraneaDev/daedalus)
[![Last commit](https://img.shields.io/github/last-commit/AraneaDev/daedalus?label=last%20commit)](https://github.com/AraneaDev/daedalus/commits/master)
[![Platform](https://img.shields.io/badge/platform-Linux%20%7C%20macOS%20%7C%20Windows-364fc7)](#install)
[![Conventional Commits](https://img.shields.io/badge/commits-conventional-fe5196?logo=conventionalcommits&logoColor=white)](https://www.conventionalcommits.org/)
[![Status](https://img.shields.io/badge/status-released-2b8a3e)](#install)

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
