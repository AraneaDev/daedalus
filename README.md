# Daedalus

Daedalus is a desktop workbench for running coding agents, development services, and tests side
by side. The daemon keeps each Git worktree’s processes running so you can close the window and
reconnect later from the desktop or a local browser.

![Daedalus desktop with an agent reviewing a Git diff, a service terminal, and a test runner](docs/screenshots/desktop-workbench.png)

## Install

Get the latest installer from
[GitHub Releases](https://github.com/AraneaDev/daedalus/releases/latest).

| Platform | Download | Install |
| --- | --- | --- |
| Ubuntu 24.04 or compatible Debian-based Linux, x86-64 | `*-amd64.deb` | `sudo apt install ./daedalus-<version>-amd64.deb` |
| Arch Linux, x86-64 | `*.pkg.tar.zst` | `sudo pacman -U ./daedalus-<version>-1-x86_64.pkg.tar.zst` |
| macOS, Apple Silicon or Intel | `*-arm64.pkg` or `*-x86_64.pkg` | Open the package in Installer. |
| Windows, x64 | `*.msi` | Open the setup wizard. |

The installers include the desktop app, daemon, and CLI. The macOS and Windows installers are
unsigned. See
[Install and get started](https://araneadev.github.io/daedalus/guide/getting-started.html) for
portable archives and checksum verification.

## Open a workspace

1. Launch **Daedalus** and choose your project folder.
2. Select **Review environment** to check the suggested agent, service, and test commands.
3. Choose **Open workspace** to start the agent. Use **Run tests** when you’re ready.

To try it with a shell from a project directory, run `daedalus-ui --dir . --agent shell`.

Use **Launch** to start a saved preset and **Focus terminal** or **Split terminals** to change the
layout. The desktop and browser share workspace settings and running terminals. Each client keeps
its own theme, terminal font size, and default agent for new workspaces.

## Documentation

- [Workspaces and terminals](https://araneadev.github.io/daedalus/guide/workspaces.html)
- [Widgets and sharing](https://araneadev.github.io/daedalus/guide/widgets.html)
- [Agent coordination](https://araneadev.github.io/daedalus/guide/agent-coordination.html)
- [Browser workbench](https://araneadev.github.io/daedalus/guide/browser.html)
- [CLI and HTTP reference](https://araneadev.github.io/daedalus/reference/cli.html)
- [Build from source and contribute](https://araneadev.github.io/daedalus/reference/development.html)

## License

[MIT](LICENSE)
