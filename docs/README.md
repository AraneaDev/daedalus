# Daedalus documentation

## Guide

- [Install and get started](guide/getting-started.md): install the app on Linux, macOS or Windows
  and open your first workspace
- [Desktop updates](guide/updates.md): update the desktop client, a portable daemon or a daemon that
  is running
- [Workspaces and terminals](guide/workspaces.md): save launch presets, organize terminals by task,
  work with branches and review Git changes
- [Widgets and sharing](guide/widgets.md): choose what the side panels show, make your own widgets
  and share a workspace
- [Local plugins](guide/plugins.md) covers loading a WebAssembly module on the desktop and
  granting or revoking access to a panel, an action and a shortcut
- [Agent coordination](guide/agent-coordination.md): start a team, follow it on the Agent Board and
  answer its requests
- [Agent manual](guide/agent-manual.md): for agents, how to take an issue through review with the
  `dae` commands
- [Browser workbench](guide/browser.md): use your terminals from a browser, also through SSH
- [Remote daemon](guide/remote.md): run the daemon where your projects live and work with several
  machines

## Reference

- [CLI and HTTP](reference/cli.md): the command-line tools, status hooks and the loopback HTTP API
- [Typed actions](reference/actions.md): every workbench action that a script or an agent can call
- [Client-local approvals](reference/client-local.md): let a script use the clipboard or a window of
  one client, after you approve it
- [Run one command on a machine](machine-commands.md): turn on confirmed commands for a daemon and
  see who may run them
- [Keyboard shortcuts](reference/shortcuts.md): the default keys of the desktop app and its copy
  mode
- [Runtime behavior](reference/runtime.md): authentication, runtime folders, snapshots and upgrades
  of a running daemon
- [Agent Board interaction contract](reference/agent-board.md): how the desktop and browser boards
  behave and which data they share
- [Development](reference/development.md): build Daedalus from source, take the screenshots and run
  the checks
