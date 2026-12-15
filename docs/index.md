---
layout: home
title: Daedalus

hero:
  name: Daedalus
  text: A workspace for each Git branch
  tagline: Run agents, services, and tests in isolated Git worktrees. Reconnect from the desktop or browser.
  actions:
    - theme: brand
      text: Get started
      link: /guide/getting-started
    - theme: alt
      text: Download
      link: https://github.com/AraneaDev/daedalus/releases/latest
---

![Daedalus desktop with a Git diff, service output and test results alongside the agent](./screenshots/desktop-workbench.png)

<div class="kn-caption">One workspace keeps a branch, its agent, development services and test results together. Open the screenshot to inspect the panes.</div>

## Open a branch without disturbing your current work

1. [Install Daedalus](./guide/getting-started.md) and choose a project directory on the daemon host.
2. Select **Review setup** and check the suggested commands. When you open the workspace, only the agent starts by default.
3. Choose **Run tests** when you want to check the branch. Use **Split terminals** to watch the test output alongside the agent.

![Setup review shows the proposed commands before the workspace opens](./screenshots/desktop-setup-review.png)

## Start with a shell

From an existing repository, open a workspace with a shell as the agent.

```sh
daedalus-ui --dir . --agent shell
```

- [Workspaces and terminals](./guide/workspaces.md) explains how to set up a separate Git worktree for another branch.
- [Agent coordination](./guide/agent-coordination.md) shows how to assign tasks and review approvals on the Agent Board.
- [Browser workbench](./guide/browser.md) explains how to reconnect to the daemon and pick up running terminals.
