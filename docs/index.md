---
layout: home
title: Daedalus

hero:
  name: Daedalus
  text: A workspace for each Git branch
  tagline: Run agents, services and tests side by side. Switch worktrees and return to the same running terminals from your desktop or browser.
  actions:
    - theme: brand
      text: Get started
      link: /guide/getting-started
    - theme: alt
      text: Download
      link: https://github.com/AraneaDev/daedalus/releases/latest
---

![A Git diff in the agent terminal, beside a running service and its test results](./screenshots/desktop-workbench.png)

## Open your first workspace

1. [Install Daedalus](./guide/getting-started.md) and choose a project directory on the daemon host.
2. Select **Review setup** and check the suggested commands. Leave only the agent selected
   and choose **Open and start 1 terminal**.
3. Choose **Run tests** when you want to check the branch. Use **Split terminals** to
   watch the test output alongside the agent.

![Setup review shows the proposed commands before the workspace opens](./screenshots/desktop-setup-review.png)

## Start with a shell

From an existing repository, open a workspace with a shell as the agent.

```sh
daedalus-ui --dir . --agent shell
```

## Pick up a running task

- **Find a terminal.** Open [Organize](./guide/workspaces.md#organize-terminals-by-task), search by
  name and select **Peek** to read its latest output without switching panes.
- **Review a change.** In the browser, open
  [Files → Changes](./guide/workspaces.md#review-git-changes) and select a file to see the diff.
- **Check on a team.** Open the [Agent Board](./guide/agent-coordination.md) to review requests,
  assign tasks and follow progress across worktrees.
- **Reconnect.** Use the [browser workbench](./guide/browser.md) to return to a running workspace on
  the same daemon.

![Agent Board showing the team, current tasks and recent activity](./screenshots/agent-coordination.png)
