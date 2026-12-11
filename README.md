<!-- rumdl-disable MD033 MD041 -->
<div align="center">

# Daedalus

**Keep your coding agents, development services, and tests together, one Git worktree at a time.**

**[Documentation](https://araneadev.github.io/daedalus/)** ·
[Install](https://araneadev.github.io/daedalus/guide/getting-started.html) ·
[Workspaces](https://araneadev.github.io/daedalus/guide/workspaces.html) ·
[Agent Board](https://araneadev.github.io/daedalus/guide/agent-coordination.html) ·
[Browser workbench](https://araneadev.github.io/daedalus/guide/browser.html)

[![Release](https://img.shields.io/github/v/release/AraneaDev/daedalus?label=release)](https://github.com/AraneaDev/daedalus/releases)
[![Tool page](https://img.shields.io/badge/tool%20page-aranea.dev-0b7285)](https://aranea.dev/tools/daedalus)
[![CI](https://img.shields.io/github/actions/workflow/status/AraneaDev/daedalus/ci.yml?branch=master&label=CI)](https://github.com/AraneaDev/daedalus/actions/workflows/ci.yml)
[![License](https://img.shields.io/github/license/AraneaDev/daedalus?label=license)](LICENSE)
[![Language](https://img.shields.io/github/languages/top/AraneaDev/daedalus)](https://github.com/AraneaDev/daedalus)

</div>
<!-- rumdl-enable MD033 MD041 -->

> **Daedalus** (Δαίδαλος) is the Greek mythological craftsman who built the Labyrinth on Crete.

Daedalus gives each Git worktree its own workspace for agent shells, development services, and
test commands. A local daemon keeps the processes running when you close a client. Reconnect from
the desktop or browser to pick up the same terminals and workspace settings.

![Daedalus desktop with an agent reviewing a Git diff, a service terminal, and a test runner](docs/screenshots/desktop-workbench.png)

## Features

- **Workspaces and terminals** keep each branch's processes together. Focus one terminal or put
  Agent, Service, and Runner side by side in Split view.
- **Launch presets** save repeatable commands for a workspace. Start a built-in agent preset,
  open a shell, or supply your own executable and arguments.
- **Agent Board** shows a workspace's agents on one screen: the team with each agent's state
  and last line, what needs your decision, the work in Queued, In progress and Done, and the
  conversation between agents and you. Tasks, goals and agents open in a drawer that slides
  over Work and Conversation.
- **Agent teams** start a lead and its agents from a shape such as Lead + 2 builders, each in
  the shared checkout or in its own worktree. The lead proposes a plan for your goal, you
  approve it, and the lead can ask you for more agents within an allowance you set. The board
  lists the team's worktrees with their uncommitted changes, so you can clean them up.
- **Widgets and activity** surface service status and test results. Open a recorded terminal
  row or forward a captured Runner failure to an agent.
- **Browser workbench** reconnects to the daemon and the same running terminals. Each client
  keeps its own theme and terminal font size.

![Agent Board with a running team, a plan revision and a proposal waiting for you, the work in three columns, and the conversation](docs/screenshots/agent-coordination.png)

## Installation

[Download a package for your platform](https://github.com/AraneaDev/daedalus/releases/latest)

| Platform | Package | Install |
| --- | --- | --- |
| Ubuntu 24.04 or compatible Debian-based Linux, x86-64 | `*-amd64.deb` | `sudo apt install ./daedalus-<version>-amd64.deb` |
| Arch Linux, x86-64 | `*.pkg.tar.zst` | `sudo pacman -U ./daedalus-<version>-1-x86_64.pkg.tar.zst` |
| macOS, Apple Silicon or Intel | `*-arm64.pkg` or `*-x86_64.pkg` | Open the package in Installer. |
| Windows, x64 | `*.msi` | Open the setup wizard. |

The installers include the desktop app, daemon, and CLI. The macOS and Windows installers are
unsigned. The installation guide covers portable archives and checksum verification.
[Install and get started](https://araneadev.github.io/daedalus/guide/getting-started.html)

## Open a workspace

1. Launch **Daedalus** and choose your project folder.
2. Select **Review setup** to check the suggested agent, service, and test commands.
3. Choose **Open workspace** to start the agent. Use **Run tests** when you are ready.

To start with a shell, run this from your project directory.

```sh
daedalus-ui --dir . --agent shell
```

## Further reading

- [Workspaces and terminals](https://araneadev.github.io/daedalus/guide/workspaces.html)
- [Widgets and sharing](https://araneadev.github.io/daedalus/guide/widgets.html)
- [Agent coordination](https://araneadev.github.io/daedalus/guide/agent-coordination.html)
- [Browser workbench](https://araneadev.github.io/daedalus/guide/browser.html)
- [CLI and HTTP reference](https://araneadev.github.io/daedalus/reference/cli.html)
- [Build from source and contribute](https://araneadev.github.io/daedalus/reference/development.html)
- [Changelog](CHANGELOG.md)

## License

[MIT](LICENSE).

---

Built by [Tim Schipper](https://tim-schipper.nl/en) and released as open source under
[aranea.dev](https://aranea.dev).
