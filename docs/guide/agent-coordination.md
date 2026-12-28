# Agent coordination

See the [agent manual](./agent-manual.md) for an issue-to-review walkthrough,
automation rules and helper lifetimes.

In the browser, open **Agent Board** next to **Terminals** in the Workbench header. On desktop,
open it from the toolbar or press **Ctrl+Shift+G** (**Cmd+Shift+G** on macOS) from a terminal.
The board shows one workspace at a time. Start with the area that matches your task.

| What you want to do | Where to start |
| --- | --- |
| Set up your first team or add a running terminal | [First run](#first-run) |
| Review a proposal or answer an agent | [Needs you](#needs-you) |
| Find out what one agent is doing | [Agent cards](#agent-cards) |
| See what is queued, running or complete | [Work](#work) |
| Read a result or send a follow-up | [Conversation](#conversation) |

## Agent inbox

The **Agents** list in the workspace sidebar shows terminal reports across workspaces.
Select a team heading to collapse it. The most urgent agent stays visible, so you can
open a blocked helper directly and answer in that terminal. Expand the team to see
everyone again. The unseen count covers waiting agents, errors and unread terminal
completions. Collapsing a team changes only this window or tab and marks nothing read.
If a parent closes or the daemon cannot provide helper links, its helpers remain visible.

To check several projects at once, open the command palette with **Ctrl+K** (**Cmd+K** on macOS) and
choose **Agent inbox**. It covers open workspaces on the connected daemon. Search for a project,
workspace, agent, current task goal or terminal ID. Check the workspace name when two agents have
the same name.

Open a waiting agent to answer in its terminal. Open a decision to review it on the Board.
Opening a decision leaves approval up to you. If another viewer has already handled the
decision or closed the terminal, refresh the inbox before choosing another item.

A completed task can be unread even when its agent has returned to idle. Open the
result or select it and press **Ctrl+R** on desktop to mark it read. Pinning a live
agent makes it easier to find for everyone connected to that daemon. The pin lasts
until the terminal exits.

### Share completion reads

In the desktop **Agent inbox**, press **F2** and enter your
[personal inbox credential](../reference/cli.md#personal-inbox-credentials) in the
masked field. Press **Enter** to sign in or **Esc** to cancel. Sign in with the same
credential in each viewer of the same daemon. Keep it private. The desktop holds it
in memory for this window.

- **Shared** is the default after sign-in. Opening a completed Board result or a
  terminal reporting **Done** marks that exact completion read. Other viewers
  pick up changes when the inbox opens, refreshes or reconnects. Browsing the
  list leaves every item unread until you open it or mark it read.
- **F3** switches to **Independent**. This window keeps a separate set of marks
  and stops sending and receiving reads. Press **F3** again to return to the
  shared list. Independent marks stay available when you switch back and are
  never uploaded. The window retains the last 256 independent completion
  marks per live terminal. An older hidden status can appear unread again.
- **F4** signs out and clears this account's marks from the window. Sign out
  before changing users. Switching machines, restarting the daemon or having
  your credential rejected also requires a fresh sign-in.

**Local only** uses the window's signed-out marks. This applies before sign-in,
on older daemons, over direct TCP, and when an SSH tunnel forwards to another
host. Use a trusted local socket or SSH to the daemon host for sharing. A brief
disconnection keeps pending shared marks for retry on the same daemon. Switching
modes or signing out cancels outstanding retries. Each window keeps its own
alert settings, search and selection.

### Program status and alerts

A command in any terminal can report its own progress through the
[Program Status Protocol (OSC 7501)](https://www.superlogical.com/rex/docs/build/program-status).
A program can emit these sequences as its state changes.

```sh
printf '\033]7501;state=working\007'
printf '\033]7501;state=blocked:kind=question\007'
printf '\033]7501;state=done\007'
printf '\033]7501;state=clear\007'
```

A new shell prompt clears working and blocked states. Starting the next command clears
retained completions and errors in shells with command tracking.

For an interactive demonstration, run
the following command, leave it waiting while you visit another workspace, then return to
the terminal and press Enter.

```sh
printf '\033]7501;state=blocked:kind=question\007'; read -r answer; printf '\033]7501;state=done\007'
```

A completion stays distinct from idle. A status report never answers a prompt or approves a
Board decision. Select a workbench alert to inspect the terminal before responding.

In the browser, open **Agent inbox** and use **Blocked** and **Done** to choose which alerts
appear. These alerts appear within the workbench and require no browser notification permission.
On desktop, set either option to `false` in your UI's `config.toml` to mute that category.

```toml
notify_blocked = true
notify_done = true
desktop_notifications = true
```

Desktop notifications are off by default. To try one without enabling ongoing alerts,
press **Ctrl+K** (**Cmd+K** on macOS) and choose **Test desktop notification**.
The test has no terminal target. Turn on **Desktop alerts** in **Preferences** to
enable ongoing alerts. This choice overrides `desktop_notifications` for this profile.
Until you change it, Daedalus reads the top-level setting in `config.toml` at startup.

**Preferences** also lets you adjust inbox alerts on this device.

- **Inbox banner** switches between bottom right (the default) and top right in
  Daedalus. The OS controls the placement of desktop notifications.
- **External alerts** cycles through immediate delivery and delays of 5, 15, 30 and
  60 seconds. The inbox banner appears immediately. Open the alert through the inbox
  or banner before the deadline to cancel external delivery. Replaced reports and machine switches
  also cancel pending alerts. Repeated updates for the same event stay silent.
- **Choose alert sound** adds a short local WAV clip. Use **Preview sound** to
  check playback or **Remove sound** to stop using it. Playback stops after ten
  seconds and uses `/usr/bin/paplay` on Linux, `/usr/bin/afplay` on macOS and
  Windows PowerShell on Windows. The terminal activity ping is separate.
- **Also notify the launching terminal** sends only the status through standard
  error when it is a terminal and `TERM_PROGRAM` identifies WezTerm or iTerm2.
  Redirected output and unsupported terminals receive nothing. The terminal
  may require notification permission.

Sound and terminal delivery are both off by default. Each enabled channel receives
one attempt per event, even when another channel is unavailable. Changing channels
clears pending external alerts.

- Linux needs [notify-send](https://manpages.debian.org/testing/libnotify-bin/notify-send.1.en.html)
  at `/usr/bin/notify-send` with `--action` support and an action-capable notification service.
- macOS needs [alerter](https://github.com/vjeantet/alerter) with `--actions` support.
  Install it in `/opt/homebrew/bin` or `/usr/local/bin`. Allow notifications when prompted.
- Windows uses Windows PowerShell and a temporary notification area icon.

Try the waiting command above in another workspace on the active machine. Choose **Open**
or click the notification while it is active to visit the exact terminal. The desktop
message contains only a status, so terminal output, project names and prompts stay out
of the banner. You still answer in the terminal yourself. After a disconnect, machine
switch or change of target, use the inbox to check the latest state.

Up to four alerts can listen for clicks at once, for about a minute each. Additional
alerts still appear inside Daedalus. If a helper is missing, notifications are muted by
the OS or your desktop blocks focus requests, check the in-app alert and agent rail.

### Customize prompt detection

Claude Code, Codex and Agy have built-in prompt rules for direct launches.
Run `daedalusd --explain-provider agy` on the daemon host to see which rules and
recovery method apply. Supply the executable and arguments as you would at launch.
The command exits without starting the provider or printing its arguments. Avoid
secrets in arguments because your shell can save the command.

Daedalus checks local rules first, then built-in rules, then generic prompts for
unknown executables. A matching local rule replaces all prompt phrases for that
launch. It cannot grant a session credential or change which program Resume runs.

For agents without status reports, you can replace the built-in prompt patterns for a
specific launch command. On the daemon host, put `providers.toml` beside `config.toml`.
The usual Linux location is `~/.config/daedalus/providers.toml`. When the daemon uses
`DAEDALUS_CONFIG`, the file goes in the same directory as that configuration.

```toml
[[provider]]
command = ["env", "MODE=review", "my-agent"]
prompts = ["Proceed with this tool?", "Allow these changes?"]
ignore = ["Example:"]
```

This example matches `/usr/bin/env MODE=review my-agent` with or without extra arguments.
The first field matches the executable's filename. The remaining arguments must match the
start of the argument list exactly. The first matching rule wins. Prompt matching ignores
ASCII case. Put an ignored prefix such as `Example:` before a sample prompt to suppress
a waiting alert for the rest of that line.

Start a new Agent terminal to pick up changes. A missing or invalid file leaves the default
detector in place. The daemon logs a warning for invalid settings. Keep the file within
64 KiB and each prompt or ignore phrase within 384 bytes. Explicit status hooks and program
reports take priority over text matching.

## Mission control

![Desktop Agent Board with the team, Needs you, the work columns and the conversation](../screenshots/agent-coordination.png)

![Browser Agent Board with the same mission control layout](../screenshots/browser-agent-board-mission.png)

The board has a header and four regions, in this reading and keyboard order: **Needs you**,
**Team**, **Work** and **Conversation**. How they sit depends on the width of the board, which is
the window minus the workspace rail:

- From 1100 px, Team, Work and Conversation stand side by side, with Needs you pinned above the
  work columns. Team takes 300 px and Conversation 380 px, or 440 px on a board 2000 px or wider.
  Under 1300 px they narrow to 260 px and 340 px, so the work keeps its room.
- From 860 px, Team and Work stand side by side and Conversation sits under the work columns.
- Below 860 px, the board is one column that scrolls: Needs you, Team, Work, then Conversation.

The work columns scroll under Needs you, and Team and Conversation scroll on their own. A
1440x900 window shows every region at once.

### The header

The header carries **Agent Board**, the workspace picker, the goal line, the policy chip and the
board's actions.

- The goal line reads **Goal · Ship 0.0.49 · 3 of 7 tasks done** while a goal runs, or **No
  active goal**. It opens the [goal drawer](#drawers).
- The policy chip reads **Approval required** or **Direct dispatch**. It opens the
  [approval policy](#approval-policy).
- The actions, in order: **Propose task** (or **Dispatch task** under direct dispatch), **New
  goal**, **Start a team** (or **Add agents to the team** while a team runs), **Add an agent**
  (only while no team runs), **Stop team** (only while a team runs), **Refresh board** and, on
  desktop, **Back to terminals**. The browser keeps its way back in the Workbench header.

On a board narrower than 1200 px, the first two actions stay in the header and the rest move into
**More actions**, with the same labels.

### Needs you

**Needs you · 2** heads a band at the top of the work. It lists every decision that waits on you,
three at a time, with **Show all 5** for the rest. Each row has a title, a muted line with its
age, and its buttons, so you decide where you read. With nothing waiting it says **Nothing needs
you right now.** The rows come in this order:

1. A lead's request for another agent: **lead wants another agent: Claude · haiku as docs (1 of 2
   extra)**, with the reason under it and **Change…**, **Decline** and **Start it**. See
   [answer a request](#answer-a-request-for-another-agent).
2. A plan revision: **Plan revision 2 · 4 tasks from lead**, with **Review** (the goal drawer) and
   **Approve revision 2**.
3. A task proposal: the task's goal and **From lead → builder · proposed 2m ago**, with **Review
   task** (the task drawer) and **Approve task**.
4. An agent waiting in its own terminal: **builder-2 is waiting for approval in its terminal**,
   with the terminal's last line and **Open terminal**.
5. A blocked agent: **reviewer is blocked**, with the age and the first line of its result, and
   **Open terminal** and **Follow-up task**.
6. The board's other items keep their copy: **Review recovery** for a blocked or interrupted plan
   task, **Reconnect participant** for an offline agent that still holds work, **Confirm terminal
   stopped** for a writer's hold, and the setup steps such as **Choose an orchestrator**.
7. A question to you: **docs asks**, with the message, its age, **Dismiss** and **Reply**. Reply
   puts `@docs` in the conversation box and focuses it. The row clears once you send that agent a
   message. Dismiss hides it on this device only.

### Agent cards

The Team column is headed **Team · Crew · 4 agents · 1 of 2 extra used** while a team runs, and
**Agents · 3** otherwise. It holds one card per agent, the lead first.

- The first line shows the client's mark, the name and the state. The mark is a coloured letter:
  **C** for Claude, **X** for Codex, **A** for Agy and **?** when the client is unknown.
- The second line names the client and model: **Claude · opus**. An agent a team started without
  a model reads **Claude · default model**. Any other agent without one reads **model unknown**,
  because the board never guesses.
- The third line gives the role and the work: **Builder · Fix selection on resize · 14m**,
  **Reviewer · 1 queued**, or just the role. The lead without a role reads **Lead**.
- The fourth line shows the terminal's last line after **›**, with **active 12s ago** beside it.
  It is hidden while the agent is offline.
- **Nudges off** and **Auto-approve** follow the state where they apply.

The state is the first of these that holds: **Offline** (its terminal is gone), **Needs approval**
(its terminal waits for an approval), **Error**, **Blocked** (its latest result is blocked and it
has claimed nothing since), **Thinking** or **Idle**.

Each card has **Open terminal**, or **Reconnect** while the agent is offline, and **Details**,
which opens the agent drawer. Click the card itself to show only that agent's work: **Showing
tasks for builder-1** appears above the columns, and **Show all** or a second click clears it.

To bring in an agent that already runs in a terminal of this workspace, choose **Add an open
terminal** in the Team column, pick the terminal, give it a **Name** and choose **Add to board**.
On Linux and macOS, the board tries to type the brief into an eligible terminal once it is quiet.
On Windows, choose **Copy brief** in Conversation and paste the brief into the terminal yourself.

### Work

The work stands in three columns, **Queued · 2**, **In progress · 2** and **Done · 3**.

- Queued holds tasks nobody has claimed yet and plan tasks that wait. A plan task carries a
  **Goal** pill and says what it waits for, such as **after task 2** or **waits for a writer**.
  Proposals stay in Needs you until you approve them.
- In progress holds claimed tasks and running plan tasks, with the agent's last line and a
  **Blocked** or **Interrupted** pill when it applies.
- Done holds the newest 20 results with their outcome and age, and **Show all in Conversation**
  under them.

Every card shows the agent and the age, **builder · 14m**, and opens the task drawer. An empty
column says what comes next, such as **Nothing queued. Use Propose task to add work.**

### Conversation

Messages and results share one feed, newest at the bottom. **All**, **Messages** and **Results**
filter it, and **Agent · Everyone** narrows it to one agent's messages in both directions and its
results.

- A message reads **20:31 · reviewer → lead** with the text under it. You appear as **you**, and
  a message to the whole team goes to **team**.
- A result is a card with its outcome, the task, the time and the first lines of the result, with
  **Details** (the task drawer) and **Follow-up task**.
- Routine events, such as joins, claims and policy changes, fold into one quiet line, **20:34 ·
  Agent joined · builder-1 · 2 more events**, that opens in place. Blocked results and briefs that
  were not delivered never fold, and the undelivered brief keeps **Copy brief**.

Write in the box under the feed, **Message the team or @agent…**, and choose **Send message**. A
message goes to the whole team, unless it starts with `@name`: then only that agent gets it. A
name the board does not have is refused with **No agent named docs is on the board.** Every
message the agents send each other shows up here too.

### Drawers

![Browser task drawer with a proposal and its decisions in the footer](../screenshots/browser-agent-board-task-drawer.png)

A drawer slides over Work and Conversation, or over the whole board on a narrow window. Its
header has a status pill, a title and **Close**, and its footer holds the decisions, with the
main one last. Long content scrolls inside it and the footer stays put. One drawer is open at a
time. **Escape** closes it and puts the focus back on what opened it.

The **task drawer** shows the task's goal, **From lead → reviewer · proposed 2m ago · task
7f3a12bc**, **Done when** and **Artifacts**. When the agent is offline it adds **reviewer is
offline. Approving queues the task until it reconnects.** The footer follows the task's stage:

- **Cancel task** is always there.
- **Redispatch…** joins it for a proposal and a queued task.
- A proposal adds **Reject task** and **Approve task**.
- A queued task adds **Claim next** while its agent is online and free to take it.
- A claimed task adds **Report result** while its agent is online.
- A finished task offers **Follow-up task**.

**Propose task**, **Redispatch…**, **Report result** and **Follow-up task** open the same drawer
as a form, with the fields and the button that sends it.

![Browser goal drawer with revision 2 marking a new and a changed task](../screenshots/browser-agent-board-goal-drawer.png)

The **goal drawer** opens from the goal line. Its pill reads **Waiting for a plan**, **Revision 2
awaits you**, **Running**, **Completed** or **Cancelled**. The plan is a table of **#**, **Task**,
**Agent**, **Access** and **After**, and a task marked **new** or **changed** differs from the
revision before, summed up as **Changed since revision 1: task 1 changed, task 4 added.**
Attempts and results show under each task. While a revision waits for you, the footer offers
**Send back…**, with a field for your feedback, and **Approve revision 2**. **History** lists
earlier goals and **Back to plan** returns. With no goal yet it says **No goals yet.** and offers
**New goal**.

![Browser agent drawer with the terminal tail, its tasks and its thread](../screenshots/browser-agent-board-agent-drawer.png)

The **agent drawer** opens from **Details** on a card. It shows the agent's state and **Claude ·
opus · active 2m ago**, with **Open terminal** or **Reconnect**, and three sections:

- **Terminal**: the last 12 lines of its terminal, read again every 2 seconds while the drawer
  is open. An offline agent reads **builder is offline. Reconnect to see its terminal.**
- **Tasks**: its work in progress, queued and done, with **Claim next** when it can take a task.
- **Thread**: the messages to and from it, with a **Message builder…** box and **Send message**.

**More actions** in the agent drawer holds **Make orchestrator**, **Pause nudges** or **Resume
nudges**, **Copy brief** while its brief is undelivered, and **Remove from board**. Removal asks
first, with **Remove builder** and **Keep**. An agent on the active goal or with open tasks cannot
be removed yet, and the menu says why.

### Approval policy

The policy chip opens **Approval policy**, with two choices: **Require approval** (each task
waits until you approve it) and **Direct dispatch** (tasks go straight to the agent's queue).
**Save approval mode** applies the choice and **Cancel** leaves the policy as it is. Proposals
that are already waiting stay waiting until you decide them.

In the CLI, `agent approval-mode auto-start` switches to direct dispatch and
`agent approval-mode require-approval` switches back.

### First run

![Browser Agent Board first-run panel with the three setup steps](../screenshots/browser-agent-board-first-run.png)

If you already have an agent running in this workspace, choose **Add an open terminal**.
To start from scratch, follow the three steps in **Set up a team for this workspace**.

1. Choose [**Start a team**](#start-a-team) and select the agents and their roles.
2. Give the team a goal and wait for the lead to propose a plan.
3. Open **Review** in **Needs you**. Check the tasks and assignments before approving the revision.

The setup panel disappears when an agent joins. If the board still shows tasks, requests,
an active plan, a write hold or a team worktree, you can review that work before starting again.

## Start a team

![Browser Start dialog on Lead + 2 builders with both builders in their own worktrees](../screenshots/browser-agent-board-start-team.png)

**Start a team** opens the Start dialog. You also reach it from the command palette and the
first-run panel. A switch at its top picks one of three modes:

- **New goal** drafts a goal for the agents already on the board, with **Create goal** under the
  fields.
- **Start a team** opens a set of agents at once. While a team runs, this mode is **Add agents to
  the team** and adds to it.
- **Add an agent** starts a single agent. With no team running, that agent belongs to no team.

### Shapes and roles

A team starts from a **Shape**, a list of roles. Three are built in: **Solo** (a Claude lead),
**Lead + 2 builders** (a Claude lead and two Claude builders) and **Build + review** (a Claude
lead, a Claude builder and a Codex reviewer). The dialog opens on **Lead + 2 builders** the first
time and on the shape you used last on that device after that.

Each role row has:

- **Role**: a label such as Lead, Builder or Docs, 1 to 32 letters, digits, spaces, dots, dashes
  or underscores.
- **Client**: Claude, Codex or Agy.
- **Model**: free text, passed to the client. **Model suggestions** lists a few names per client.
  Leave it empty for the client's default model.
- **Count**: 1 to 8 agents.
- **Where**: **Shared checkout** (the default) runs the agents in the workspace's folder. **Own
  worktree** gives every agent of the role its own branch and folder.
- **Permissions**: **Client default** (the default) leaves the client's approval prompts on, so
  you approve in its terminal. **Auto-approve** starts the client in its own auto-approve mode.
  The card marks such an agent **Auto-approve**.
- **Lead**: one role, with a count of 1, can be the lead.

**Add role** and **Remove role** change the rows. Names come from the role, **lead**, **builder-1**,
**builder-2**, and you can edit each **Name** before you start. A name the board already has gets
the next free number. **Save as shape** keeps the rows under a **Shape name** for every workspace
on this daemon. **Delete shape** removes a saved shape after a second step, **Delete Review pair**
or **Keep**.

### Project programs and role templates

Use **template-review** with Codex to check a diff for regressions, or **template-build**
with Claude to identify files for a task and verify the change. These names are reserved.

Define reusable launch settings in the workspace’s `.daedalus.toml`. For example, this project
offers a Codex profile and a role that uses it.

```toml
[[programs]]
id = "review"
aliases = ["local-review"]
icon = "R"
argv = ["codex", "--profile", "review"]

[[role_templates]]
role = "inspect"
program = "local-review"
instructions = "Check regression coverage and cite paths."
task = "Read the current diff and report gaps to the lead."
```

Open the workspace and choose **review** in Add agent or Replace agent, or run
`daedalus-ctl pane spawn WORKSPACE_ID --program local-review`. The project’s
`[agent]` preset also accepts the alias. Each argv element stays separate. Program names
and aliases must be unique ignoring ASCII case, including the built-in names and aliases
`antigravity`, `claude-code`, `openai-codex` and `interactive-shell`. Missing executables
stay visible so the launch can report an error on the daemon host.

Review project instructions and arguments before starting a template. Enter **template-inspect** as
the team role and choose **Codex**, or use
`daedalus-ctl agent team add --role template-inspect --client codex`. Save the row in a shape to
reuse it. Template names allow 1–23 letters, digits, underscores or dashes. Both text fields are
single lines of up to 4096 bytes each. Choose the matching client for a direct
Claude, Codex or Agy program. Its instructions and first task arrive together with the board brief
once the new terminal is idle and quiet. A replacement terminal never receives the previous launch’s
task. After two minutes the board offers the undelivered brief for copying. Ordinary roles keep
their usual launch behavior.

For a custom interactive program, choose an explicit readiness policy in
`[[programs]]`. The program runs with its own arguments. For example, a program
that reports idle status can use these settings.

```toml
[[programs]]
id = "review-tool"
icon = "R"
argv = ["review-tool"]
readiness = "status"
submit_key = "enter"
stop_key = "escape"
paste_delay_ms = 250
```

Choose `status` for an explicit idle report, or `quiet` for a program that can
safely receive a brief after ten quiet seconds. Submission accepts `enter` or
`ctrl-j`. The stop key accepts `escape` or `ctrl-c`. The delay between pasting
and submitting can range from 0 to 5000 milliseconds. Check the terminal after
an interrupted delivery. Use **Edit brief** to review undelivered text and copy
your revision without sending it or replacing the current message draft.

### Goal and extra agents

**Goal** is optional. With a goal, the team starts working on it at once: the lead gets the goal
and proposes a plan. A goal needs a lead role. **Extra agents the lead may request** sets how many
more agents the lead may ask you for, 0 to 4, 2 by default.

The footer says what **Start** does, such as **Opens 3 agent terminals in this workspace, 1 in its
own worktree**. Each agent's terminal opens in the workspace, joins the board and gets its brief.
The dialog then lists each agent, **builder-1 · Started** or **builder-2 · Failed · reason**.
Agents that started stay started. **Retry failed** tries the failed ones again, and **Close**
leaves the dialog.

### Grow and stop a team

While a team runs, the header offers **Add agents to the team** and **Stop team**. Agents you add
join the running team, their brief names its goal, and they never use up the lead's allowance.
Every agent the daemon starts, from the dialog, from **Add agents to the team** or from a request,
also joins the active goal plan's team, so the lead can hand it tasks.

**Stop team** asks first, **Stop team?**, and names the agents: **Closes the terminals of lead,
builder-1 and builder-2 and removes them from the board. Worktrees are kept.** With an active
goal it adds that agents on the plan stay on the board, offline, until you cancel the plan.
Waiting requests for more agents go with the team.

### Answer a request for another agent

![Browser Needs you row with a lead's request for another agent](../screenshots/browser-agent-board-request.png)

A lead that needs more help asks for an agent, and the request waits in Needs you. You answer on
the row:

- **Start it** starts the agent as asked, in the shared checkout with the client's default
  permissions, and adds it to the team. It uses one of the lead's extra agents.
- **Change…** opens **Add an agent** with the request filled in. Change the client, the model,
  where it works or its permissions, then **Start** answers the request.
- **Decline** opens **Reason (optional)** with **Decline** and **Cancel**. The lead gets a
  message saying the request was declined, with your reason.

Either way the lead hears about it, and the request leaves Needs you.

### Worktrees

![Browser Worktrees list at the bottom of the Team column, asking before it removes a worktree with uncommitted changes](../screenshots/browser-agent-board-worktrees.png)

An agent with its own worktree works on a `team/NAME` branch, made from the branch the workspace
has checked out. **Worktrees · 2** at the bottom of the Team column lists every worktree a team
made in this workspace, earlier teams included. The list folds away while every worktree is clean
and opens by itself when one is not. A row shows the branch, the agent, its uncommitted changes
and its commits ahead of the base branch, such as **team/builder-1 · builder-1 · 2 uncommitted
changes · 3 commits ahead of main**, the folder with **Copy path**, and **Remove**.

**Remove** confirms first, **Remove the worktree for builder-1?**:

- With uncommitted changes, it names them, **It has 2 uncommitted changes: src/a.rs, src/b.rs.
  They will be lost.**
- With the agent still on the board, it says **builder-1 is still on the board. Its terminal will
  be closed first.**
- It always says **Ignored files in it are deleted too.**, since files such as `.env` or build
  output go with the folder.
- **Also delete the branch** deletes the `team/NAME` branch too. An unmerged branch asks once
  more before it goes.

**Remove all clean** takes a second step, **Remove 2 clean worktrees**, and then removes every
worktree whose agent has left the board and that has no uncommitted changes and no commits beyond
its base. Their branches stay. A worktree whose agent is still on the board of another workspace
open on the same folder stays too. The board says which worktrees it kept, and why.

### Closing a workspace

Closing a workspace with a team stops the team first: the close dialog says **Stops the team and
closes its terminals first.** When the workspace has clean team worktrees, the dialog offers
**Remove 2 clean worktrees**, ticked, with **Ignored files in them are deleted too.** under it. A
worktree with uncommitted changes stays, and the dialog says so: **builder-1's worktree has 2
uncommitted changes and is kept.** Kept worktrees belong to the folder, so they show up again
when you open it as a workspace.

## Work from the command line

Everything the board does is available from `daedalus-ctl`. Use `daedalus-ctl workspace list
--json` to find the workspace and pane IDs. Register your chosen model's pane as `lead`, register
the other panes, and select the lead as orchestrator. Inside a Daedalus pane, `agent join NAME`
uses the pane and workspace IDs from its environment. Each command uses the daemon's existing
authentication and prints JSON.

```sh
daedalus-ctl agent join lead LEAD_PANE_UUID --workspace WORKSPACE_UUID
daedalus-ctl agent join builder BUILDER_PANE_UUID --workspace WORKSPACE_UUID
daedalus-ctl agent join reviewer REVIEWER_PANE_UUID --workspace WORKSPACE_UUID
daedalus-ctl agent orchestrator lead --workspace WORKSPACE_UUID
daedalus-ctl agent dispatch lead builder 'Fix the report' \
  --done-when 'The report regression test passes' --artifact src/report.rs \
  --workspace WORKSPACE_UUID
daedalus-ctl agent board --workspace WORKSPACE_UUID
daedalus-ctl agent approve TASK_UUID --workspace WORKSPACE_UUID
```

New dispatches require approval by default. Approve a proposal to put the task in the agent's
queue, or reject it with `agent reject TASK_UUID`.

When the daemon has a token, each agent terminal it starts receives its own `DAEDALUS_AUTH_TOKEN`
instead of the daemon's. That token reaches the agent and plan commands of its own workspace
only. It can propose a goal plan, claim, report, message and ask for another agent, but
approving a task or a plan, rejecting a task, changing the approval mode, and starting, growing
or stopping a team stay with you.

The daemon sets the pane ID, workspace ID, role and authentication token after applying the
launch environment. Service and runner panes start without a Daedalus authentication token.
Restart existing terminals to apply these rules.

`next` polls an empty inbox for the given number of seconds and returns a task with its ID,
goal, completion condition and artifact references. A pending task stays queued while its
recipient has a claimed task. Inside an agent terminal, `dae` does the same without names or IDs
(see [For agents: dae and nudges](#for-agents-dae-and-nudges)). From another shell, use the full
form.

```sh
daedalus-ctl agent next builder --wait 30 --workspace WORKSPACE_UUID
daedalus-ctl agent finish builder TASK_UUID completed 'Tests pass at commit abc123' \
  --workspace WORKSPACE_UUID
daedalus-ctl agent send builder reviewer 'Patch ready at abc123' --workspace WORKSPACE_UUID
daedalus-ctl agent send person team 'Hold the release until the review is in' \
  --workspace WORKSPACE_UUID
daedalus-ctl agent inbox reviewer --workspace WORKSPACE_UUID
daedalus-ctl agent timeline --follow --workspace WORKSPACE_UUID
```

`person` and `team` name you and the whole team: only you can send as `person`, and a message to
`team` reaches every agent but the sender. Use `blocked` in place of `completed` to report a
blocker. On a persistent daemon, the approval mode, proposals, active tasks, and last 512 events
survive restarts. When an agent pane exits, join its replacement under the same name to resume
its task. Read successive pages with `--after` and the returned cursor. Use
`agent cancel lead TASK_UUID --workspace WORKSPACE_UUID` to cancel abandoned tasks, and
`agent leave NAME --workspace WORKSPACE_UUID` to remove an agent after its tasks are resolved.

Agent names identify work within the daemon's shared trust model. Clients connected to the daemon
can change the approval mode and decide proposals. Each coding agent calls `agent next` when it
can take work.

### Send once and wait for the agent

On Linux and macOS, use a pane UUID or a registered shell agent alias to send a
prompt only while the agent is in the expected state.

```sh
daedalus-ctl pane send PANE_UUID "Review the change" --expect idle --wait-observed 30
```

Use `--expect working` to send while the agent is working. The daemon checks the
foreground program when selecting the target and again just before writing.
A changed program, unread output or a newer event while the prompt is queued
cancels the send. Finish any draft before sending.

The command prints the turn UUID after delivery. Waiting observes the agent's
progress without acknowledging that UUID. A blocked or replaced agent ends the
wait with an error. If the connection drops or the wait times out, inspect the
pane before sending again. The command never retries the send.

On Windows, the daemon cannot verify which process will read console input.
The daemon refuses conditional writes to the console, typed briefs and nudges.
You can still type or paste into the terminal yourself. For conditional text
delivery, [link a separate Codex session](../reference/cli.md#start-an-agent-in-a-shell)
in PowerShell and send to its alias with `--expect idle`.

### Start a team from the command line

`daedalus-ctl agent team start --shape "Lead + 2 builders" --goal "TEXT"` opens one terminal per
agent, joins them to the board and hands the lead your goal. When the lead needs more hands, it
runs `dae request-agent`, and you answer with `agent team start-request` or `decline-request`.
The [CLI reference](../reference/cli.md#agent-teams) lists every subcommand, and the
[Agent Board contract](../reference/agent-board.md#agent-teams) explains the allowance for extra
agents, team worktrees and Stop team.

## For agents: dae and nudges

`dae` is the short form of `daedalus-ctl agent` for the agent inside a Daedalus terminal. It
reads the workspace and the pane from the terminal's environment and finds your own name on the
board from the pane, so a command needs no UUIDs and no `--workspace`. It prints short text by
default and the daemon's JSON with `--json`. Every `daedalus-ctl agent` subcommand still works
with explicit arguments, and `dae X` is the same as `daedalus-ctl agent X`.

`dae` exists only inside a Daedalus agent terminal. Anywhere else it exits with one line that
points you to `daedalus-ctl agent`. In a terminal that has not joined the board, a command that
needs your name says `This terminal has not joined the board. Run: dae join NAME`.

| Command | Does |
|---|---|
| `dae join [NAME] [--model M] [--client C]` | Join the board from this terminal. `NAME` defaults to the client name, made unique (`claude`, `claude-2`). |
| `dae next [--wait S]` | Resume your claimed task or claim the next one. Tasks from an approved goal plan come before direct tasks. |
| `dae done "summary" [--commit SHA] [--tests TEXT] [--artifact PATH]` | Finish the claimed task as completed. |
| `dae blocked "why"` | Finish the claimed task as blocked. |
| `dae ask NAME "message"` | Message another agent. `dae send` is the same command. |
| `dae ask team "message"` | Message every other agent on the board. |
| `dae ask person "message"` | Ask the person. The question waits in their Needs you. |
| `dae request-agent --role R --client C [--model M] --reason "why"` | The lead asks the person for one more agent. |
| `dae inbox` | Read up to 64 unread messages and mark them as read. |
| `dae inbox --after N` | Preview one page after event sequence N. Use `--after 0` to start at the earliest retained event. |
| `dae inbox --all` | Preview all retained messages. Add `--after N` to skip events through sequence N. |
| `dae team` | List who is on the board with client, model, state and last activity. |
| `dae nudges on\|off` | Switch your own nudges. |

Inbox previews leave your unread count unchanged. The daemon keeps the latest 512 workspace
events. If older events have expired since the requested cursor, the preview warns that history
may be incomplete. With `--json`, check `messages.gap` and use `messages.cursor` as the next
`--after` value.

With no claimed task, `dae done` and `dae blocked` say `Nothing is claimed. Run: dae next` and
exit with code 1.

```sh
dae join builder --model "Opus 5.5"
dae next --wait 30
dae done "Readiness check committed" --commit 9ac39bd --tests "6 tests passed"
dae ask reviewer "Patch ready at 9ac39bd"
```

### Talk to the team and to the person

Agents message each other freely, and the person sees every message in the conversation. `dae
ask team "..."` reaches every other agent's inbox and nudges each idle one. `dae ask person
"..."` puts the question in the person's Needs you as **builder asks**, where they reply or
dismiss it. Both print `Sent to the team.` or `Sent to the person.` A reply from the person shows
in your inbox as `the person: ...`, and you get a nudge for it like for any other message.

`person`, `team` and `you` are reserved, so no agent can join under any of them, in any case.
`you` is how the board labels you in the conversation.

### Ask for another agent

When the team needs more hands, the lead asks the person for an agent:

```sh
dae request-agent --role Docs --client claude --model sonnet --reason "The API changed"
```

`--role`, `--client` (`claude`, `codex` or `agy`) and `--reason` are required, and `--model` is
optional. The command prints `Asked the person for Docs (Claude · sonnet). You will get a message
when they answer.` What happens next:

1. The request waits in the person's Needs you, with your reason.
2. If they start it, the new agent joins the team, gets its brief and can take tasks at once. You
   get the message `Started docs for your request.`
3. If they decline it, you get `Your request for Docs was declined.`, with their reason when they
   gave one.

Either answer arrives in your inbox with a nudge. Only the lead of a running team can ask, and
only within the team's allowance of extra agents. Past that, the daemon refuses with the limit,
such as `This team may request 2 extra agents and 2 are started or waiting. Ask the person
instead.` Ask the person with `dae ask person` then.

### Briefs

On Linux and macOS, when you join or reconnect a terminal from the desktop app or the browser board,
the daemon types a short brief into it. The brief names the agent, the lead, the team and the
commands above. It ends with `Start with: dae next`. It also says how to message: `dae ask NAME`,
`dae ask team` and `dae ask person`. `dae join` and `daedalus-ctl agent join` print the same brief
in your terminal instead of typing it. The brief goes in under the same quiet rules as a nudge, even
when nudges are off, and it starts the same 30-second window and the same wait for the agent to
start working (or 5 minutes) as a nudge. If the terminal does not become quiet within 2 minutes, the
daemon gives up. The conversation then shows **Brief not delivered** and offers **Copy brief**, so
you can paste it yourself.

An agent a team starts gets the brief differently. Claude and Codex receive it as their first
prompt on the command line, so a question such as "trust this folder?" in a fresh worktree comes
first and the brief follows once you answer it. Agy gets it typed into its terminal on
Linux and macOS. On Windows, command-line delivery requires a directly launched Claude
or Codex `.exe` or `.com` file. A wrapper such as `cmd /c claude` could interpret punctuation
in the goal as commands. On Windows, the daemon marks any brief that would require typing
as **Brief not delivered**.
Use **Copy brief** to paste it yourself.

Nudges and typed briefs go only to terminals launched as Claude, Codex or Agy. A terminal started
as a shell never has anything typed into it: its brief shows **Brief not delivered** at once, with
**Copy brief**, and it gets no nudges.

### Nudges

On Linux and macOS, the daemon types one line into an idle agent's terminal when new
work arrives. The line is a bracketed paste followed by Enter:

```text
[daedalus] New task from lead: "Pin the drag anchor". 2 new messages (lead, reviewer). Run: dae next
```

A nudge goes in only when all of these hold:

- the daemon can verify the foreground program,
- the terminal is online and its detected state is Idle (never waiting for approval, thinking
  or in error),
- nobody has typed in it for 10 seconds, from any client,
- nudges are on for that agent.

Several events collapse into one line, and the last words say what to run: `Run: dae next`
for a task, `Run: dae inbox` for messages only. The daemon sends at most one nudge per
agent every 30 seconds. After a nudge it sends nothing more until the agent starts
working, which means its detected state leaves Idle, or 5 minutes pass. The echo of the nudge
itself does not count as starting work, and neither a nudge nor a brief counts as your typing.

The lead gets nudges too, ending in `Run: dae team`: when a plan is sent back to the lead, when a
teammate reports a result, and when a direct task is finished. Reading your inbox or claiming a
task clears the nudges that are no longer news. If an agent leaves, its pending nudges are
dropped.

### Switch nudges off

An agent runs `dae nudges off` to stop its own nudges and `dae nudges on` to bring them back.
`dae nudges` takes no name: an agent can switch only its own. You can switch any agent from
another shell:

```sh
daedalus-ctl agent nudges off builder --workspace WORKSPACE_UUID
```

On the board, **Pause nudges** and **Resume nudges** under **More actions** in the agent drawer do
the same. A paused agent shows **Nudges off** on its card. On Linux and macOS, the daemon can
still type a brief while nudges are off.

### Agent identity

An agent has a client (Claude, Codex or Agy) and a model. The daemon detects the client from the
terminal's command, or you pass it with `dae join --client`. It cannot see the model. The model
is whatever the agent reports with `dae join --model`, up to 64 characters, so treat it as the
agent's own claim. Until it reports one, the board says **model unknown**. An agent a team
started knows its model from the dialog, or reads **default model** when the row left it empty.
The board also shows when the terminal last produced output, for example **active 12s ago**.

## Run an approved plan

Choose **New goal** in the board header to open the Start dialog on its New goal mode. The draft
prefers the saved lead, or the orchestrator when no lead is saved. If that choice is unavailable,
the first online agent starts as lead. Other online agents start checked as teammates. Review
these choices before you choose **Create goal**. Changes on the board keep your selections.

Choose **Add existing terminal** to bring an open Agent terminal onto the board while you draft
the goal, then pick its role. The agent stays on the board if you close the draft.

After creating the goal, the goal drawer offers **Open lead terminal** to switch to the lead's
terminal and **Copy lead brief** to share the goal, its IDs and the status command. The lead reads
the goal with `agent plan status` and submits a proposal from a JSON array. For example, save the
following as `tasks.json`.

```json
[
  {
    "id": "build",
    "assignee": "builder",
    "goal": "Add a readiness check",
    "done_when": "The change is committed and its tests pass",
    "dependencies": [],
    "access": "write",
    "expected_outputs": ["Git commit", "Test summary"]
  },
  {
    "id": "review",
    "assignee": "reviewer",
    "goal": "Review the readiness check",
    "done_when": "Record the verdict for the builder's commit",
    "dependencies": ["build"],
    "access": "read",
    "expected_outputs": ["Review verdict"]
  }
]
```

Use the plan ID and the current base revision from `agent plan status`. The first revision
starts from base revision `0`.

```sh
daedalus-ctl agent plan status
daedalus-ctl agent plan propose PLAN_ID BASE_REVISION lead --file tasks.json
```

The revision shows up in Needs you. Choose **Review** to read it in the goal drawer and **Approve
revision 1**, or run `daedalus-ctl agent plan approve PLAN_ID REVISION`. Needs you also lists
standalone proposals, blocked or interrupted plan tasks, offline agents with assigned work, and
write holds that need review.

Workers wait for an approved task with `dae next --wait 30`, which claims a ready plan task
before any direct task, and report it with `dae done` or `dae blocked`. Behind them are the
explicit plan commands. They report against the attempt ID in the claim reply, and they take a
result file.

```sh
dae next --wait 30
dae done "Readiness check committed" --commit 9ac39bd --tests "6 tests passed"

daedalus-ctl agent plan claim PLAN_ID builder --wait 30
daedalus-ctl agent plan report PLAN_ID build ATTEMPT_ID builder completed --file result.json
daedalus-ctl agent plan claim PLAN_ID reviewer --wait 30
```

A result file includes a summary and any handoff references.

```json
{
  "summary": "Readiness check committed and tests passed",
  "artifacts": [
    { "kind": "git_commit", "value": "9ac39bd99881b38be12772b82bd3b46ac487ed72" },
    { "kind": "test_summary", "value": "6 tests passed" }
  ]
}
```

The reviewer receives the builder's result in `claim.prerequisites`. For a blocker, use
`blocked` as the report outcome. Dependent tasks stay waiting while you review the result,
retry, reassign, or cancel in the board. A retry returns a fresh attempt ID when claimed.
After a review requests changes, approve a successor with a reference to the previous
commit and verdict.

Commands run inside a Daedalus pane use its workspace automatically. Add
`--workspace WORKSPACE_ID` when calling from another shell. Every plan needs approval, even
under direct dispatch.

### Recover an interrupted writer

A plan allows one active `write` attempt per workspace. Tasks with `read` access can
run alongside it when their dependencies are ready. These access settings govern plan
scheduling. Agents still need to follow them in their own terminals.

If a writer goes offline or the daemon restarts, the plan can retain a write hold.
Cancelling the plan closes its coordination record and can leave that hold in place.
If **Needs you** shows a write hold and the old writer's pane still exists, open that
terminal and close it. Check the board again. The daemon can clear a hold when it verifies
the stop. If it still asks for confirmation, verify that the writer and any remaining
child processes have stopped before confirming.

For an active task, choose **Review recovery** in Needs you, pick the same assignee or a
teammate, and select **Retry task** or **Reassign task**. For a cancelled plan with a remaining
hold, choose **Confirm terminal stopped** and select **Resume write scheduling** after verifying
the stop.

On the CLI, use the current attempt ID to recover a task in an active plan. Add
`--confirm-stopped` only if the daemon needs confirmation and you have verified the stop.
Use the old pane ID to clear a cancelled writer's hold if it remains after you verify the stop.

```sh
daedalus-ctl agent plan recover PLAN_ID TASK_ID ATTEMPT_ID
daedalus-ctl agent plan confirm-stopped PANE_ID
```

For the persistence rules, see
[managed plan write holds](../reference/runtime.md#managed-plan-write-holds).
