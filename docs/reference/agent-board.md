# Agent Board interaction contract

The board is a workspace destination with Tasks, Participants, Inbox, and Activity. Keep the
shared workspace header and rail available while the board is open. Remember the
last destination by workspace ID, default to Tasks, and restore terminal focus on exit. On desktop,
`Ctrl+Shift+G` opens the board and Escape backs out of task details before leaving the board. Use
task IDs and participant names scoped to the workspace to preserve the selection and focus as
snapshots change. Opening a terminal from the Board retains the current recipient filter and
task selection for that workspace. A fresh Board read restores the selection and scroll
position if the task still exists. Keep the terminal’s participant and task context scoped to
that pane and workspace.

## Views and actions

- The header shows the orchestrator and the policy in effect, **Approval required** or **Direct
  dispatch**. On wide layouts the destination tabs share one row with **Propose task** or
  **Dispatch task** and **New goal**; the selected tab is outlined rather than filled, so it does
  not read as an action. **Propose task** under required approval and **Dispatch task** under
  direct dispatch each send standalone work to one participant.
  When the workspace lacks an online orchestrator, the Board shows the next setup action.
  **Open an Agent** opens the agent picker, **Register a terminal** opens registration with an
  eligible terminal selected, **Choose an orchestrator** leads to the online roster, and
  **Reconnect a participant** focuses the offline participant’s reconnect action.
- **Needs you** shows one review action for each workspace decision. It includes standalone
  proposals, the exact managed revision awaiting approval, blocked or interrupted managed attempts,
  offline participants with queued or active standalone assignments, and retained write holds.
  Group standalone assignments by offline participant and use a single recovery entry for a
  managed attempt and its associated write hold. The approval count, **Needs approval**, sits at
  the end of the **Standalone tasks** heading and links to the first proposal.
  Back returns focus to the originating review or the next available decision.
- **Standalone tasks** groups unclaimed tasks under **Queued** and claimed tasks under
  **In progress**, leaving out a stage with no tasks. **Standalone tasks for** filters those lists
  by recipient and leaves **Needs you** workspace-wide. Participants’ **Tasks** counts show queued
  and active assignments.
  Opening a count applies the recipient filter and focuses it. Task details show the goal,
  completion condition, artifacts, and participants before presenting actions. The details
  open beside the task list at wide widths and provide an in-board Back control at narrow widths.
- Offer one **Claim next** per online recipient who has queued work and no active claim. A managed
  attempt can also hold the recipient. Use the daemon's board snapshot to explain that they must
  finish or recover the managed task before claiming standalone work. Call `agent.claim` with the
  participant name, display any returned task, and refresh eligibility after a race. The daemon
  determines queue order, including the order in which proposals are approved. Keep the full brief
  visible while completing or blocking a claim and send the result via `agent.finish`.
- **Reconnect participant** sends `agent.join` with the original offline name and a currently
  eligible replacement pane. The daemon retains the participant's assignments. **Cancel and
  redispatch** confirms that the terminal process can continue, waits for a confirmed
  `agent.cancel`, and opens a separate draft carrying the goal, completion condition, and artifacts
  with no recipient selected. The new submission uses an online recipient and the current approval
  policy.
- Activity is scoped to the Agent Board in the current workspace. Use **All**, **Results**, or
  **Messages**, and optionally choose an **Activity participant** from the current roster or
  retained events. Activity uses `agent.timeline`, paged by cursor, and can seed from the board's
  `recent` events. Match results and claims to a retained dispatch or proposal to show the task
  title. Open a result to inspect its brief and artifacts, or use its task ID when the brief has
  expired.
  **Create follow-up** opens an editable draft seeded from the recovered brief if available and
  shows the prior result as context.
  Goal plans add timeline events: **Plan task ready** when a task becomes ready for its assignee,
  **Plan sent back** when a revision is sent back to the lead, and **Plan task** with the outcome
  when a teammate reports. An older client shows an event kind it does not know as
  **Unknown event** instead of failing the read.
- Revision review shows each proposed task's assignee, terminal availability, access, and
  dependencies. Open task details to inspect the completion condition and expected outputs.
  **Approve revision** and **Send back** stay within reach while the proposed tasks scroll.
  If a newer revision arrives, review it before applying a decision. A pending feedback draft
  is available when you reopen **Send back** for the same goal.
- Participants shows each agent’s role, availability and workload. **Open terminal** or
  **Reconnect** leads each row, with the **Tasks** and **Open inbox** shortcuts next. Each action
  takes the width of its label. **Set orchestrator** and **Remove** form a quieter group at the
  row's end. **Remove** asks before writing: the row shows what removal does, offers **Remove
  participant** in the danger style and **Keep participant**, and focuses Keep. The reason remains
  available when removal is blocked. Change the workspace approval policy in its own section.
  Refresh controls sit at the end of the **Participants** and **Events** headings. The detail
  line and the nudge switch are described under [Participant identity](#participant-identity).
- Inbox shows the selected thread immediately. On compact views, use **Inbox recipient** to
  switch threads. Wide views keep the roster beside the thread. **Send a message** uses the
  selected recipient and stays available while reading when an online sender is available.
  The selection, messages, cursor, and loading state are scoped to the workspace and participant.
  Late replies from a previous selection leave the current thread intact.
- Managed goals use `agent.plan.get` and `agent.plan.apply`. Tasks shows the active goal state,
  completion count, and next actor. **View goals**, at the end of the **Goals** heading, opens the
  active goal and history; **Back to tasks** returns to the task list. Plans require
  approval of the reviewed revision under either standalone dispatch policy. If a plan refresh
  fails, both clients show a warning and keep the last successful plan snapshot, including its
  **Needs you** entries and current review. A successful refresh updates those entries.
- **New goal** is available in the Board header whenever there is no active goal and an online
  participant or eligible Agent terminal is available. The managed lead is selected in the draft.
  **Add existing terminal** registers an open, unbound Agent terminal with `agent.join`. Confirmed
  registration persists independently of the goal. Restore the draft and let the operator select
  the new participant's role. Keep the draft through roster changes, competing goals, and
  recoverable submission errors. A confirmed active goal offers **Open lead terminal** and
  **Copy lead brief** with its workspace ID,
  plan ID, and workspace-scoped `agent plan status` command.

## Participant identity

Each participant carries a client, a model, a nudge switch and the time its terminal last
produced output. The detail line in **Participants** reads:

```text
Name · Client · model · role · Online/Offline[ · Nudges off][ · active 12s ago][ · workload]
```

For a participant with a client, the model shows as **model unknown** until one is known. A
participant with no client leaves out the client and model. A workload segment can end the line. The
role is **Orchestrator** or **Participant**. **Nudges off** appears only while the switch is off.
The activity part is left out when the terminal has not produced output yet.

The client is detected from the terminal's command, or set with `dae join --client`. The model
is self-reported: the agent passes it with `dae join --model`, as free text trimmed to 64
characters, and the daemon does not verify it.

**Pause nudges** and **Resume nudges** sit in the participant admin group, beside **Set
orchestrator** and **Remove**. The label names what a click does. They send `agent.set_nudges`,
which an agent token may call within its own workspace. `dae nudges on|off` switches only the
caller's own participant, and `daedalus-ctl agent nudges on|off NAME` is the form for a person.

## Nudges and briefs

The daemon types a nudge into an agent's terminal as one coalesced line, a bracketed paste
followed by Enter, ending in `Run: dae next`, `Run: dae inbox` or `Run: dae team`. It does so
only when the pane is online, its detected state is Idle, no client has sent it input for 10
seconds and the participant's nudges are on. It sends at most one per participant every 30
seconds. After a nudge it waits until the agent's detected state leaves Idle, or 5 minutes pass.
The echo of the nudge does not count as the agent starting work. A nudge or a brief never
counts as input, so it does not restart the 10-second quiet window.

Triggers are a new task, a ready plan task, a message from another participant and, for the
lead, a plan sent back, a teammate's report and a finished direct task. A participant that leaves
loses its pending triggers, and a terminal that now belongs to someone else receives nothing.
Reading the inbox clears pending message triggers and claiming clears pending task triggers.

Joining or reconnecting a terminal from the desktop app or the browser board queues a brief for that
terminal under the same quiet rules. A delivered brief starts the 30-second window and the wait for
the agent to start working (or 5 minutes), like a nudge. A brief does not wait for the nudge switch.
`dae join` and `daedalus-ctl agent join` do not queue one: they print the brief in the terminal
where it runs. After 2 minutes without a quiet moment the daemon drops the brief and records
**Brief not delivered** on the timeline, with the text. The row offers **Copy brief**.

Nudges and typed briefs go only to a terminal whose launch preset is Claude, Codex or Agy. For a
terminal started as a shell, the brief is recorded as **Brief not delivered** at once, with **Copy
brief**, and its nudge triggers are dropped.

## Refresh and writes

In Participants, selecting an approval policy marks it **Unsaved** while the current policy
remains active. **Save approval mode** checks the latest policy before writing. If the check
already finds the selected policy active, clear the draft, confirm the current policy, and
return focus to its control without sending another write.

Continue refresh while details or forms are open. Immediately before writing, check the workspace
and a fresh board snapshot. Check the relevant task state, participant eligibility, orchestrator,
and policy. If the approval policy changed during composition, show the updated policy and ask the
operator to submit the saved draft again. A stale decision can be detected before writing, and races
after the check can still be rejected by the daemon. Preserve editable fields on recoverable errors.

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
refused until you stop the first.

### Team record

The board carries the running team: its name, its members, how many extra agents the lead may
request (`extra_agents`), how many of those are started (`extra_used`) and when it began. Each
member has a role, an optional `team/NAME` branch and an auto-approve marker, which `dae team`
shows as `role`, `branch` and `auto-approve`. A member that leaves the board drops off the team.
Agents added with `agent team add` join the running team and never use up its allowance.

### Agent requests

The lead can ask you for another agent with `dae request-agent`. The request waits on the board
until you start it or decline it, and each step is an event on the timeline:

| Event | Timeline label |
| --- | --- |
| The lead asks | **Agent requested · LEAD · Client as Role** |
| You start it | **Agent request started · NAME** |
| You decline it | **Agent request declined · Role** |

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
| Codex | `codex --model M [--approve-for-me] BRIEF` |
| Agy | `agy --model M [--mode auto]`, with the brief typed into its terminal |

`--model` is left out when the agent has no model, and the bracketed flag is added for an
auto-approve agent. The brief names the whole planned team and the goal, so agents that start
first still know about the ones after them.

Claude and Codex take the brief as the last argument on the command line. Agy does not: the
daemon types its brief into the terminal once the client is quiet, under the same rules as a
nudge. On Windows, a client that resolves to a `.cmd` or `.bat` file gets its brief typed too,
because `cmd.exe` re-parses command-line arguments and the brief cannot travel as one argument.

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
  agent's terminal (`--close-agent`).
- Uncommitted changes are removed only when you confirm them by name. The CLI lists them and
  sends the list back. If the set has grown since you looked, for instance because the agent
  wrote more before its terminal closed, the removal is refused and names the unconfirmed paths.
- Commits on a detached HEAD are on no branch, so removing the worktree loses them. That needs
  `--confirm-unmerged`.
- The branch is kept unless you pass `--delete-branch`. It is deleted only when it is merged
  into its base branch, or when you also pass `--confirm-unmerged`.
- Ignored files in the worktree, such as `.env` files or build output, are deleted with it and
  are not listed as changes.

Remove all clean (`remove-clean`) is stricter. It removes only worktrees whose agent is off
the board and that have no uncommitted changes and no commits beyond the base branch, and it
keeps their branches. Every other worktree stays, with the reason.

### Stop team

Stop team (`agent team stop`) closes the terminal of every member and takes it off the board,
then clears the team record and its waiting requests. Worktrees are kept. A member the active
goal plan or a task still needs stays on the board, offline, and its outcome says why
(`NAME  kept on the board  REASON`). A member whose terminal would not close also stays, with
the error. The confirmation names the members and, with an active plan, says `Agents on the
active goal plan stay on the board, offline, until you cancel the plan.`

Closing a workspace stops its team first, but only once the close is allowed: a close the daemon
would refuse leaves the team running. A close can also remove the clean worktrees of the folder
once the workspace is gone.

### Trust

The daemon trusts the `from` name an agent sends on its own workspace's bus. Any agent holding
that workspace's agent token can therefore speak as another participant there, including as the
lead when it requests an agent. `dae request-agent` always sends the caller's own name, but
that is the CLI's behavior, not a check the daemon can make. Treat everyone with the token of a
workspace as equally trusted.

## Shared scenarios

- Register two Agent terminals, select an orchestrator, propose two tasks, approve them in reverse
  order, and verify that claim returns the first approved one. A repeated daemon claim returns the
  active claim. Complete or block it, then claim and report the second task.
- Switch to direct dispatch, verify the new task is unclaimed, cancel it, and verify a fresh draft
  uses the current policy. Reject a separate proposal. Race approval against rejection and
  cancellation against cancellation, and verify one resulting transition per task.
- Close a worker's terminal with an active claim, verify the participant and claim remain, then join
  a replacement Agent terminal under the same name and report the old claim.
- Check Activity results with the prior dispatch or proposal retained. Then expire earlier events
  and verify the retained result renders with its task ID and an editable follow-up draft.
- Switch Inbox recipients and workspaces while reads are delayed. Switch workspaces during an
  outstanding write. Reopen the board with an unchanged snapshot. Complete a write followed by a
  failed board refresh and verify recovery reads before any retry.
