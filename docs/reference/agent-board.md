# Agent Board interaction contract

The board is one workspace destination, mission control: a header, the **Needs you** band, and
the **Team**, **Work** and **Conversation** regions, with details in a drawer over them. Keep the
shared workspace header and rail available while the board is open, and restore terminal focus
on exit. On desktop, `Ctrl+Shift+G` opens the board. Use task IDs and agent names scoped to the
workspace to keep the selection and focus as snapshots change. Opening a terminal from the board
keeps the work filter and the open task for that workspace, and a fresh board read restores them
if the task still exists. Keep the terminal's agent and task context scoped to that pane and
workspace. Native and browser clients show the same labels in the same order, taken from
`daedalus_proto::board_copy` and `agent_team` and their browser mirrors.

## Mission control

### Layout

The layout follows the board's width, which is the window minus the workspace rail:

| Board width | Layout |
| --- | --- |
| 1100 px and up | Team, Work and Conversation side by side, Needs you over Work. Team 300 px, Conversation 380 px (440 px from 2000 px); under 1300 px, 260 px and 340 px. |
| 860 to 1099 px | Team (260 px) and Work side by side, Conversation under the work columns. |
| Under 860 px | One column: Needs you, Team, Work, Conversation. |

On desktop widths the board keeps 24 px outer margins. Needs you is pinned: the work columns scroll
under it, and Team and Conversation scroll on their own. Each region is a named group for assistive
tech, and Tab moves through header, Needs you, Team, Work and Conversation in that order. **Escape**
closes the open popover, menu, second step or drawer, innermost first, and returns focus to the
control that opened it. With nothing open, Escape leaves the board.

### Header

The header shows **Agent Board**, the workspace picker, the goal line (**Goal · {goal} · {done}
of {total} tasks done**, or **No active goal**) and the policy chip (**Approval required** or
**Direct dispatch**). The goal line opens the goal drawer and the chip opens the policy popover.

The actions follow in this order: **Propose task** under required approval or **Dispatch task**
under direct dispatch, **New goal**, **Start a team** or, while a team runs, **Add agents to the
team**, **Add an agent** while no team runs, **Stop team** while a team runs, **Refresh board**,
and **Back to terminals** on desktop. Below a board width of 1200 px, the first two actions that
show stay in the header and every later one moves into **More actions**, which opens on its first
item. With nothing to move there is no menu.

### Needs you

The band is headed **Needs you · {n}**, shows three rows and then **Show all {n}**, and reads
**Nothing needs you right now.** when empty. Every row has a title, a muted detail with an age and
its decision buttons. The rows come in this order:

| Item | Title and detail | Buttons |
| --- | --- | --- |
| Agent request | `request_title`, **Reason: {reason}** | **Change…**, **Decline**, **Start it** |
| Plan revision | **Plan revision {n} · {k} tasks from {lead}** | **Review**, **Approve revision {n}** |
| Task proposal | the goal, **From {from} → {to} · proposed {age} ago** | **Review task**, **Approve task** |
| Agent waiting for approval | **{name} is waiting for approval in its terminal**, its last line | **Open terminal** |
| Blocked agent | **{name} is blocked**, **{age} · {first line of the result}** | **Open terminal**, **Follow-up task** |
| Plan task to recover | the task, **Blocked · {goal}** or **Interrupted · {goal}** | **Review recovery** |
| Offline agent with work | the name, **Offline · {n} active assignments** | **Reconnect participant** |
| Write hold of a cancelled plan | **{name} terminal**, **Previous write terminal holds new write work.** | **Confirm terminal stopped**, or **Open terminal** until the daemon can confirm the stop |
| Message to the person | **{name} asks**, the message and its age | **Dismiss**, **Reply** |

While no orchestrator is online, the band also offers the next setup step: **Choose an
orchestrator**, **Register a terminal**, **Reconnect an agent** or **Open an Agent**.

- **Decline** opens an inline **Reason (optional)** field with **Decline** and **Cancel**. One
  answer per request is in flight at a time, whether it comes from the row or from the Start
  dialog. Once answered, focus moves to the next row, or the previous one, or the region.
- **Reply** puts `@{name}` and a space in the conversation box and focuses it. The question
  clears when the person sends that agent a message after it. **Dismiss** hides it on this
  device only.
- **Reconnect participant** sends `agent.join` with the original offline name and a currently
  eligible replacement pane. The daemon keeps the agent's assignments.

### Team

The heading reads **Team · {name} · {n} agents · {used} of {allowance} extra used** while a team
runs and **Agents · {n}** otherwise. One card per agent follows, the orchestrator first, then
board order:

1. The client mark, the name and the state pill. The mark is an 18 px rounded square with a dark
   letter: **C** Claude (#d97757), **X** Codex (#9aa4ff), **A** Agy (#4fa3f7), **?** grey for an
   unknown client. Its accessible name is the client's name.
2. The identity: **{Client} · {model}**, **{Client} · default model** for an agent a team started
   without a model, **{Client} · model unknown** for any other agent without one, or **Client
   unknown**.
3. The role and work: **{Role} · {current task} · {age}**, **{Role} · {n} queued**, or **{Role}**.
   The orchestrator without a role reads **Lead**.
4. The live line: **›** and the terminal's last line, one line, with **active {age} ago** at the
   end. Hidden while offline, and left out when the line is only a frame drawn by a terminal app.

The state pill is the first rule that holds: **Offline** (pane gone), **Needs approval** (the
pane waits for approval), **Error**, **Blocked** (its latest result is blocked and it has claimed
nothing since), **Thinking**, **Idle**. **Nudges off** and **Auto-approve** follow it where they
apply. The buttons are **Open terminal**, or **Reconnect** while offline, and **Details**.
Clicking the card body, named **Show tasks for {name}**, filters the work columns to that agent.
A chip **Showing tasks for {name}** with **Show all** sits over the columns, and a second click
clears the filter.

**Add an open terminal** in the Team column opens a dialog of that name. It lists the Agent
terminals of the workspace that are not on the board, with a **Name** field, **Cancel** and **Add
to board**, which joins the terminal with the brief delivered. The **Worktrees** list sits at the
bottom of the column; see [team worktrees](#team-worktrees).

### Work

Three columns, **Queued · {n}**, **In progress · {n}** and **Done · {n}**, share the width that
Team and Conversation leave.

- Queued: standalone tasks not yet claimed, and plan tasks that wait on prerequisites, an
  assignee or a writer, or are ready. Proposals stay in Needs you only. A plan task carries a
  **Goal** pill and **after task {n}** or **waits for a writer**.
- In progress: claimed standalone tasks and running, blocked or interrupted plan tasks, with the
  agent's last line and a **Blocked** or **Interrupted** pill.
- Done: the newest 20 results from the timeline with the outcome pill, and **Show all in
  Conversation** under them.

Queued and running cards read **{agent} · {age}**, done cards **{agent} · {age} ago**. Every card
opens the task drawer. Empty columns say **Nothing queued. Use {Propose task|Dispatch task} to add
work.**, **Nothing in progress. Queued tasks start when an agent takes them.** and **Nothing done
yet.**

### Conversation

The timeline and the inboxes form one feed, newest at the bottom, read with `agent.timeline` by
cursor and seeded from the board's `recent` events. **All**, **Messages** and **Results** filter
it. The **Agent** picker (**Everyone** or a name) narrows it to that agent's messages in both
directions and its results.

- A message: **{HH:MM} · {from} → {to}** and the text. The person reads as **you**, the whole
  team as **team**.
- A result: a card with the outcome pill, the task goal, the time, the first lines of the result,
  **Details** (task drawer) and **Follow-up task**. A result whose dispatch has expired still
  shows its task ID.
- Routine events (joins, leaves, claims, dispatches, orchestrator and policy changes, plan tasks
  becoming ready) fold into **{HH:MM} · {event} · {n} more events**, which opens in place.
  Results, messages, briefs that were not delivered and agent requests never fold. **Copy brief**
  stays on an undelivered brief.

The box reads **Message the team or @agent…** with **Send message**. A leading `@name` sends to
that agent, anything else to `the team`, always from `the person`. An unknown name is refused
with **No agent named {name} is on the board.** Empty: **No messages or results yet. Agents'
messages to each other appear here.**

Goal plans add their own events: **Plan task ready** when a task becomes ready for its
assignee, **Plan sent back** when a revision goes back to the lead, and **Plan task** with the
outcome when a teammate reports. A client shows an event kind it does not know as **Unknown
event** instead of failing the read.

### Drawers

A drawer covers 58% of the board on wide and medium layouts and all of it on compact ones. Its
header holds the status pill, the title and **Close**. Its footer holds the decisions sized to
their labels, the primary one last, and wraps into extra rows on a narrow drawer instead of
leaving it. The body scrolls under a fixed footer. Opening a drawer replaces the one that is
open, and controls the drawer covers leave the keyboard order.

**Task drawer.** Pill **Awaiting approval**, **Queued**, **In progress**, **Done**, **Blocked** or
**Cancelled**; the goal as title; **From {from} → {to} · proposed {age} ago · task {first 8 of the
ID}**; **Done when**; **Artifacts**; and **{to} is offline. Approving queues the task until it
reconnects.** for an offline recipient. The footer works by stage:

| Stage | Footer |
| --- | --- |
| Proposal | **Cancel task**, **Redispatch…**, **Reject task**, **Approve task** |
| Queued | **Cancel task**, **Redispatch…**, **Claim next** while the agent is online and not busy with a plan task |
| Claimed | **Cancel task**, **Report result** while the agent is online |
| Result | **Follow-up task** |

When a cancel cannot go ahead, its confirmation step says why. **Redispatch…** confirms that the
terminal process can continue, waits for a confirmed `agent.cancel`, and opens a draft carrying
the goal, completion condition and artifacts with no recipient. **Claim next** calls `agent.claim`
with the agent's name; the daemon decides queue order. In edit mode (**Propose task** or
**Dispatch task**, **Redispatch…**, **Report result**, **Follow-up task**) the drawer holds the
editor fields and its submit label.

**Goal drawer.** The goal as title and a pill: **Waiting for a plan**, **Revision {n} awaits you**,
**Running**, **Completed** or **Cancelled**. **History** switches to the goal history and **Back
to plan** returns. The plan is a table **#**, **Task**, **Agent**, **Access**, **After**, with
**new** or **changed** against the previous revision and **Changed since revision {p}: task 1
changed, task 4 added.** Attempts and results show under each row. In review the footer has
**Send back…** (a feedback field) and **Approve revision {n}**; other states keep the plan's own
actions, such as **Open lead terminal** and **Copy lead brief** for an active goal. With no goal
at all the drawer says **No goals yet.** and offers **New goal**. A decision on a revision that
changed since it was shown is refused as stale.

**Agent drawer.** Name, state pill and **{Client} · {model} · active {age} ago**; **Open
terminal** or **Reconnect**; and **More actions** with **Make orchestrator**, **Pause nudges** or
**Resume nudges**, **Copy brief** (only with an undelivered brief) and **Remove from board**.
Removal takes two steps, **Remove {name}** and **Keep**, and is blocked with **Close the active
goal before removing this agent.** or **Finish or cancel this agent's tasks before removing it.**
The sections are **Terminal** (the last 12 non-blank lines of the pane, read with
`terminal.snapshot` every 2 seconds while the drawer is open and the agent online, one read at a
time, **No output yet.** when empty, **{name} is offline. Reconnect to see its terminal.**),
**Tasks** (its work in progress, queued and done, **Claim next** when it can claim) and
**Thread** (messages to and from it, a **Message {name}…** box and **Send message**). Terminal
rows lose control, bidirectional and zero-width characters.

### Popovers and dialogs

- **Approval policy**: **Require approval** (**Each task waits until you approve it.**) and
  **Direct dispatch** (**Tasks go straight to the agent's queue.**), with **Cancel** and **Save
  approval mode**. Save checks the latest policy before writing; if the selected policy is
  already active, it closes without another write and focuses the chip.
- **Start dialog**: see [the Start dialog](#the-start-dialog).
- **Stop team?**: `stop_confirmation`, with **Cancel** and **Stop team**.
- **Close workspace**: see [closing a workspace](#closing-a-workspace).

### First-run panel

The board below the header is one panel while it has no agents, no running team and no live
work. Live work is a proposal, a task, an agent request, an active goal, a write hold, a plan
participant or a listed team worktree. History, such as `recent` events and the timeline, does
not count. The panel reads **Set up a team for this workspace**, **A lead plans the work and
hands tasks to agents. You approve the plan; they do the rest.**, the steps **1 · Start a team ·
Opens agent terminals and makes one of them the lead** (with **Start a team**), **2 · Give it a
goal · The lead proposes a plan and the agents it needs** and **3 · Approve the plan · Tasks
start; you see them here**, then **Already have agents running?** with **Add an open terminal**.
It goes as soon as an agent is on the board.

### Labels

The board talks about agents. These actions changed their labels with mission control, the same
in both clients:

| Action | Label |
| --- | --- |
| `agent.finish` | **Report result** |
| `agent.inbox` | **Details** (the agent drawer's thread) |
| `agent.join` | **Add to board** |
| `agent.leave` | **Remove from board** |
| `agent.list` | **Refresh board** |
| `agent.select_orchestrator` | **Make orchestrator** |
| `agent.send` | **Send message** |
| `agent.set_approval_mode` | **Save approval mode** |
| `agent.timeline` | **Conversation** |
| `agent.plan.get` | the goal line |
| `agent.request` | **Start it** |

## Board data

The board reads `agent.board`, the timeline and the plan. Mission control relies on these fields.
Each new field loads as its default from a board saved before it existed.

- `Event.at_ms`: Unix milliseconds when the daemon recorded the event, 0 when unknown. An event
  without a time shows without one.
- `Task.created_at_ms`, when the task was proposed or queued, and `Task.claimed_at_ms`, when an
  agent claimed it. Plan attempts carry `started_at_ms`. Ages on cards and rows come from these.
- `Participant.agent_state`: what the pane shows the agent doing, `idle`, `thinking`,
  `waiting_for_approval` or `error`, when the daemon can tell.
- `Participant.last_line`: the last non-blank row of the pane's screen, trimmed, at most 160
  characters. It refreshes on the same 5-second throttle as `last_output_at`.
- `Plan.previous_tasks`: the task specs of the revision before, for the **new** and **changed**
  marks.
- `Participant.role`, `auto_approve` and `branch`: set for an agent a team started.

### The person and the team

Two names on the bus stand for parties that are not agents:

- `the person` is you. `agent.send` accepts `from = "the person"` only from a person origin and
  refuses it for agent tokens and automation. Agents reach you with `to = "the person"`; such a
  message becomes a Needs you row. Agents read your messages in their inbox as `the person: …`.
- `the team` is everyone. `agent.send` accepts `to = "the team"` from anyone. The message reaches
  every inbox and nudges every idle agent except the sender.

`dae ask person "…"` and `dae ask team "…"` map to them, and `daedalus-ctl agent send` takes
`person` and `team` the same way. To keep the two apart from agents, `person` and `team` are
reserved names, in any case. So is `you`, the label the conversation gives the person. A join or a
team start under any of the three is refused with **{name} is reserved. Choose another name.**,
and derived team names skip them.

## Agent identity

Each agent carries a client, a model, a nudge switch and the time its terminal last produced
output. The client is detected from the terminal's command, or set with `dae join --client`. The
model is self-reported: the agent passes it with `dae join --model`, as free text trimmed to 64
characters, and the daemon does not verify it. An agent a team started carries the model its row
gave, or none for the client's default.

**Pause nudges** and **Resume nudges** sit under **More actions** in the agent drawer. The label
names what a click does. They send `agent.set_nudges`, which an agent token may call within its
own workspace. `dae nudges on|off` switches only the caller's own nudges, and
`daedalus-ctl agent nudges on|off NAME` is the form for a person.

## Nudges and briefs

Windows cannot verify which process reads console input. The daemon drops nudge triggers
on Windows and records queued briefs as **Brief not delivered** so you can **Copy brief**.
Tasks and inbox messages remain available.

On Linux and macOS, the daemon types a nudge into an agent's terminal as one coalesced line, a bracketed paste
followed by Enter, ending in `Run: dae next`, `Run: dae inbox` or `Run: dae team`. It does so
only when the pane is online, its detected state is Idle, no client has sent it input for 10
seconds and the agent's nudges are on. It sends at most one per agent every 30
seconds. After a nudge it waits until the agent's detected state leaves Idle, or 5 minutes pass.
The echo of the nudge does not count as the agent starting work. A nudge or a brief never
counts as input, so it does not restart the 10-second quiet window.

Triggers are a new task, a ready plan task, a message from another agent or the person, a
message to the whole team (for everyone but its sender) and, for the lead, a plan sent back, a
teammate's report and a finished direct task. An agent that leaves loses its pending triggers,
and a terminal that now belongs to someone else receives nothing. Reading the inbox clears
pending message triggers and claiming clears pending task triggers.

Joining or reconnecting a terminal from the desktop app or the browser board queues a brief for that
terminal under the same quiet rules. A delivered brief starts the 30-second window and the wait for
the agent to start working (or 5 minutes), like a nudge. A brief does not wait for the nudge switch.
`dae join` and `daedalus-ctl agent join` do not queue one: they print the brief in the terminal
where it runs. After 2 minutes without a quiet moment the daemon drops the brief and records
**Brief not delivered** on the timeline, with the text. The conversation offers **Copy brief**
on that line, and the agent drawer's **More actions** offers it too.

The brief names the agent, the lead, the team and the commands, and its messaging line reads
`Message anyone with: dae ask NAME "your message". Use dae ask team to message everyone, and dae
ask person to ask the person. Everything is visible to the person.` An agent a team starts gets
the brief as described under [launch commands](#launch-commands).

Nudges and typed briefs go only to a terminal whose launch preset is Claude, Codex or Agy. For a
terminal started as a shell, the brief is recorded as **Brief not delivered** at once, with **Copy
brief**, and its nudge triggers are dropped.

## Refresh and writes

Continue refresh while drawers, dialogs or forms are open. A background refresh never moves focus
and never announces a loading state, and an identical reply changes nothing on screen. Immediately
before writing, check the workspace and a fresh board snapshot. Check the relevant task state, agent
eligibility, orchestrator, and policy. If the approval policy changed during composition, show the
updated policy and ask the operator to submit the saved draft again. A stale decision can be
detected before writing, and races after the check can still be rejected by the daemon. Preserve
editable fields on recoverable errors.

When the daemon advertises checked dispatch, both clients include the reviewed approval mode.
The daemon compares the mode in the same transaction that records the task. If it changed,
keep the draft and show the updated mode for the operator's next submission.

A valid write reply confirms the operation even when the following read fails. Show that the
operation succeeded and the board needs refresh, retire the submitted action, and retain the next
draft if cancellation already opened one. When the write itself lacks confirmation, show the
uncertainty and let the operator check the latest state before retrying. Apply an asynchronous
reply only while its workspace, selection, or form still matches.

If a goal was saved and its Create reply was lost, a fresh plan read can confirm the submitted
goal ID in the active goal or recent history in the same workspace. Open the confirmed goal
without submitting Create again. Show the lead handoff for an active goal. Keep the draft open if
the read has no matching goal.

## Agent teams

A team is a set of agents started together in one workspace: you pick a shape (see
[the CLI reference](cli.md#agent-teams)), the daemon opens one terminal per agent, joins each to
the board and hands the lead the goal. One team runs per workspace, and starting a second is
refused with `A team is already running here. Use Add agents to the team.` until you stop the
first.

Only the person starts, grows and stops teams. `team.start`, `agent.start`,
`agent.request.start`, `agent.request.decline`, `team.stop`, `team.worktree.remove`,
`team.worktree.remove_clean`, `team.shape.save` and `team.shape.delete` are refused for agent
tokens and for automation with `Only the person can start, stop or change agent teams.` Of the
team actions, an agent token may use `agent.request` only.

### The Start dialog

The header's **Start a team**, **Add agents to the team**, **Add an agent** and **New goal**, the
command palette and the first-run panel open one dialog. A segmented switch at its top picks the
mode: **New goal** (Goal, Lead, Team, with **Create goal** under the fields), **Start a team**
(**Add agents to the team** while a team runs) and **Add an agent**, which starts a single agent
through `agent.start`; with no team running, it belongs to no team. Each mode keeps its own
draft.

The team modes show **Shape** and one row per role with **Role**, **Count**, **Client**, **Model**
(with **Model suggestions**), **Where** (**Shared checkout** or **Own worktree**),
**Permissions** (**Client default** or **Auto-approve**) and **Lead**, then a **Name** per agent,
**Goal** and **Extra agents the lead may request**. **Add role**, **Remove role**, **Save as
shape** (with **Shape name**) and **Delete shape** edit the shapes; Delete shape takes a second
step, **Delete {shape}** beside **Keep**. The dialog opens on **Lead + 2 builders** the first
time and on the last shape used on that device after that.

The limits match the daemon's, and the dialog refuses what the daemon would refuse before it
sends anything:

- Role: 1 to 32 letters, digits, spaces, dots, dashes and underscores. A new row starts as
  **Builder**.
- Count: 1 to 8. At most one row is the lead, and the lead's count is 1.
- Model: optional, trimmed, at most 64 characters under the [model rule](#agent-requests).
- Name: 1 to 64 letters, digits, dots, dashes or underscores, unique, never a reserved name, and
  usable as a `team/NAME` branch for a worktree agent. Names derive from the role (`lead`,
  `builder-1`, `builder-2`) and skip a name on the board or one whose branch a kept worktree
  holds. A name you typed stays while you edit the rows.
- Extra agents: 0 to 4, 2 by default. A goal needs a lead.

The footer comes from `start_summary`, such as **Opens 4 agent terminals in this workspace, 1 in
its own worktree**. Only **Start** opens terminals; Enter in a text field does not, except in
**Shape name**, where it saves the shape. After a start the dialog lists **{name} · Started** or
**{name} · Failed · {reason}** per agent, and **The goal was not sent · {reason}** when the lead
did not get the goal. **Retry failed** starts the failed agents again, and **Close** leaves.

### Team record

The board carries the running team as `team`: its `id`, its `name` (the shape's name, or `Team`),
its `members`, how many extra agents the lead may request (`extra_agents`), how many of those are
started (`extra_used`) and when it began (`started_at_ms`). Each member has a role, an optional
`team/NAME` branch and an auto-approve marker, which `dae team` shows as `role`, `branch` and
`auto-approve`. A member that leaves the board drops off the team. Agents added with **Add agents
to the team** or `agent team add` join the running team and never use up its allowance. Every
agent the daemon starts for a team also joins the team of the active goal plan, when there is
one.

### Agent requests

The lead can ask you for another agent with `dae request-agent`. The request waits in the
board's `agent_requests` until you start it or decline it. Each one carries its `id`, `from`,
`role`, `client`, optional `model`, `reason` and `requested_at_ms`. Each step is an event on the
timeline, and none of them folds in the conversation:

| Event | Kind | Timeline label |
| --- | --- | --- |
| The lead asks | `agent_requested` | **Agent requested · LEAD · Client as Role** |
| You start it | `agent_request_started` | **Agent request started · NAME** |
| You decline it | `agent_request_declined` | **Agent request declined · Role** |

On the board the request is the first kind of Needs you row. Its title comes from
`request_title`, **lead wants another agent: Claude · haiku as docs (1 of 2 extra)**, where the
first number counts the extra agents already started, the requests ahead of it and this one. Its
detail is **Reason:
{reason}**, with bidirectional controls and zero-width characters taken out so a reason cannot
disguise what it says. **Start it** sends `agent.request.start` as asked. **Change…** opens **Add
an agent** filled in with the request; its **Start** sends `agent.request.start` with the changed
agent. **Decline** opens **Reason (optional)** and sends `agent.request.decline`.

Starting or declining sends the lead a message from `the person`: `Started NAME for your
request.` or `Your request for Role was declined.` with your reason when you gave one. A request
that fails to start stays waiting. Pending requests are cleared when a team begins or stops.

The daemon accepts a request only under these rules:

- A team is running and has a lead. Only the lead can request agents.
- The client is `claude`, `codex` or `agy`. The role takes 1–32 letters, digits, spaces, dots,
  dashes and underscores. The model takes 1–64 letters, digits and the characters
  `. _ - : / @ + [ ]`, and cannot start with a dash, so no shell and no client option parser
  reads it as anything but a model name. Otherwise the reply says `A model name may only use
  letters, digits and . _ - : / @ + [ ], and cannot start with a dash.` The reason is one line of
  at most 512 bytes without control characters.
- The same model rule applies to every start: `agent team start`, `agent team add` and starting
  a request, with or without a changed model.
- The team allows extra agents, 0–4 (default 2), and the started extra agents plus the waiting
  requests are fewer than that. Otherwise the reply says `This team may request N extra agents
  and M are started or waiting. Ask the person instead.`, or `This team has no allowance for
  extra agents. Ask the person instead.` for a team set to 0.

The daemon starts a requested agent in the shared folder with the client's default permissions,
named after its role. Use `agent team add` for a worktree or auto-approve agent.

### Launch commands

Each agent starts as its client, with the model and permission flags below. If the workspace's
own agent command names the same client, that command is the base. Otherwise the bare client
name runs, so a Codex row in a Claude workspace still starts `codex`.

| Client | Command |
| --- | --- |
| Claude | `claude --model M [--permission-mode auto] BRIEF` |
| Codex | `codex --model M [--approve-for-me] -- BRIEF` |
| Agy | `agy --model M [--mode auto]`, with the brief typed on Linux and macOS |

`--model` is left out when the agent has no model, and the bracketed flag is added for an
auto-approve agent. The brief names the whole planned team and the goal, so agents that start
first still know about the ones after them.

Claude and Codex take the brief as the last argument on the command line. On Windows,
this requires a directly launched `.exe` or `.com` file. The daemon keeps the brief off the
command line for `.cmd` and `.bat` files, wrappers such as `cmd`, `powershell` or `pwsh`,
and names it cannot resolve on `PATH`. In those cases and for Agy on Windows, use
**Copy brief** and paste the text yourself. On Linux and macOS, the daemon types Agy's
brief once the client is quiet.

### Team worktrees

An agent started with a worktree works on its own branch, `team/NAME`, created from the branch
the workspace's folder has checked out. If the folder is on a detached HEAD, the start is
refused with `The project is on a detached HEAD. Check out a branch before starting a team that
works in worktrees.` A branch that another worktree already has checked out is refused too.

The daemon records each worktree under the workspace's folder, so the list survives the
workspace and a new workspace on the same folder sees it. A record git no longer lists is
forgotten. `agent team worktrees` shows each one as `BRANCH · AGENT · N uncommitted changes · N
commits ahead of BASE`.

Removing one worktree follows these rules:

- If its agent is still on the board, the removal is refused until you confirm closing the
  agent's terminal (`--close-agent`). Resolve assigned tasks and proposals and close any
  active plan involving the agent first. If the agent has left the board and its terminal
  is still using the worktree, close that terminal before removing the worktree.
- Uncommitted changes are removed only when you confirm them by name. The CLI lists them and
  sends the list back. If the set has grown since you looked, for instance because the agent
  wrote more before its terminal closed, the removal is refused and names the unconfirmed paths.
- If no branch contains the detached HEAD, save it before removing the worktree. Run
  `git branch saved-work HEAD` in the worktree, choosing an unused branch name. To discard
  those commits deliberately, use `remove-worktree PATH --confirm-unmerged` without
  `--delete-branch`. When deleting the team branch, confirmation covers only that branch.
- The branch is kept unless you pass `--delete-branch`. It is deleted only when it is merged
  into its base branch, or when you also pass `--confirm-unmerged`.
- Ignored files in the worktree, such as `.env` files or build output, are deleted with it and
  are not listed as changes.

Before removing a team worktree, Daedalus checks that it still belongs to the project.
If a different branch is checked out, switch back to the recorded branch after saving
your work. A workspace open in the checkout or a subdirectory also prevents removal.
Close that workspace before trying again. A tag with the same name as a branch does
not count toward the merge check.

Git can hide tracked edits from status. Daedalus keeps the worktree if a file is marked
`assume-unchanged` or if a file marked `skip-worktree` is present on disk. Check those
files before clearing the flags. Absent sparse checkout files do not prevent cleanup.
Ordinary untracked files count as changes even when Git is configured to hide them.

Remove all clean (`remove-clean`) is stricter. It removes only worktrees whose agent is off
the board and that have no uncommitted changes and no commits beyond the base branch, and it
keeps their branches. Every other worktree stays, with the reason. A worktree whose agent is on
the board of another workspace open on the same folder stays with **Another workspace uses it.**
Both clients show what was kept: **Kept 2 worktrees. team-two: The worktree for two has
uncommitted changes. team-four: four is still on the board.**

On the board, the **Worktrees** list sits at the bottom of the Team column, read with
`team.worktrees` after each board read, one read at a time. Its heading, **Worktrees · {n}**,
opens and closes it: it closes when every worktree turns clean, opens when one stops being clean,
and otherwise keeps your choice. Clean means no uncommitted changes, no commits ahead and no read
error. A failed read keeps the last list and shows the error under the heading. Each row shows
`worktree_detail`, such as **team/builder-1 · builder-1 (on the board) · 2 uncommitted changes ·
1 commit ahead of main**, then the path with **Copy path** (**Path copied.**) and **Remove**.

**Remove** opens **Remove the worktree for {agent}?** with what it loses (**It has 2 uncommitted
changes: src/a.rs, src/b.rs. They will be lost.**, naming five and counting the rest), **{agent}
is still on the board. Its terminal will be closed first.** when that applies, **Ignored files in
it are deleted too.**, the checkbox **Also delete the branch**, and for an unmerged branch a second
checkbox, **{branch} is not merged into {base}. Delete it anyway?** **Cancel** has the focus; the
danger **Remove** sends `team.worktree.remove` with the changes shown and the agent's state as
seen. The confirmation closes if another worktree takes the same path. The daemon checks
`reviewed_worktree` against its registration before closing a terminal or removing any files.
**Remove all clean** shows under the list while a clean worktree's agent is off the board.
It takes a second step, **Ignored files in them are deleted too.** (**in it** for one) with
**Cancel** and **Remove {n} clean worktrees**, and sends `team.worktree.remove_clean`.

### Stop team

Stop team (`agent team stop`) closes the terminal of every member and takes it off the board,
then clears the team record and its waiting requests. Worktrees are kept. A member the active
goal plan or a task still needs stays on the board, offline, and its outcome says why
(`NAME  kept on the board  REASON`). A member whose terminal would not close also stays, with
the error. The confirmation names the members and, with an active plan, says `Agents on the
active goal plan stay on the board, offline, until you cancel the plan.`

On the board, **Stop team** asks first under **Stop team?**, with `stop_confirmation` as
its body: `Closes the terminals of lead, builder-1 and builder-2 and removes them from the board.
Worktrees are kept.`, plus the active-plan line when a goal runs. **Cancel** sits beside a danger
**Stop team**.

### Closing a workspace

Closing a workspace stops its team first, but only once the close is allowed: a close the daemon
would refuse leaves the team running. With `remove_clean_team_worktrees` enabled,
`workspace.close` checks the folder's team worktrees after closing. The optional
`reviewed_team_worktrees` list limits cleanup to matching `path`, `branch`, `base_branch`,
`agent` and `created_at_ms` values. An empty list keeps every worktree. Omitting the list preserves
the folder-wide cleanup available to command-line callers.

Both close dialogs wait for the board and team worktrees before enabling confirmation.
You can cancel while waiting. If the board cannot be read, a warning says that closing
stops any running team. Both dialogs send only the clean worktrees reviewed when the
dialog opened. The daemon checks that each one is still clean and available for removal.
While a team
runs it says **Stops the team and closes its terminals first.** With clean team worktrees it adds
the checkbox **Remove {n} clean worktrees**, ticked, and under it **Ignored files in them are
deleted too.** (**in it** for one). Each worktree with uncommitted changes gets **{agent}'s
worktree has {n} uncommitted changes and is kept.**

### Trust

The daemon trusts the `from` name an agent sends on its own workspace's bus. Any agent holding
that workspace's agent token can therefore speak as another agent there, including as the
lead when it requests an agent. `dae request-agent` always sends the caller's own name, and the
daemon has no way to check that. Treat everyone with the token of a workspace as equally trusted.
The one name an agent token can never use is `the person`.

## Shared scenarios

Both clients run the same scenarios. Their copy and seeds live in
`scripts/tests/fixtures/workbench-ux-scenarios.json` (`board_mission_regions`,
`board_decision_queue`, `board_participants_and_inbox`), and the board's display text in
`agent-board-copy.json` and `agent-team-copy.json` next to it.

- Open a board with a lead and a worker at 1440x900, 2560x1440 and 390x780. Verify the regions
  **Needs you**, **Team**, **Work** and **Conversation** in that order, and **No active goal** in
  the header.
- Register two Agent terminals, select an orchestrator, propose two tasks, approve them in reverse
  order, and verify that claim returns the first approved one. A repeated daemon claim returns the
  active claim. Complete or block it, then claim and report the second task.
- Switch to direct dispatch, verify the new task is unclaimed, cancel it, and verify a fresh draft
  uses the current policy. Reject a separate proposal. Race approval against rejection and
  cancellation against cancellation, and verify one resulting transition per task.
- Close a worker's terminal with an active claim, verify the agent and claim remain, then join a
  replacement Agent terminal under the same name and report the old claim.
- Check conversation results with the prior dispatch or proposal retained. Then expire earlier
  events and verify the retained result renders with its task ID and an editable follow-up draft.
- Switch the agent drawer's thread and workspaces while reads are delayed. Switch workspaces
  during an outstanding write. Reopen the board with an unchanged snapshot. Complete a write
  followed by a failed board refresh and verify recovery reads before any retry.
- Start a team, answer one agent request with **Start it** and one with **Decline**, stop the
  team, and remove its clean worktrees, with every label as the fixtures give it.
