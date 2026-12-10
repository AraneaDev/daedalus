# Agent coordination

In the browser, open **Agent Board** next to **Terminals** in the Workbench header. On desktop,
open it from the toolbar or press **Ctrl+Shift+G** (**Cmd+Shift+G** on macOS) from a terminal.
The Board guides you through the next setup step when the orchestrator is unavailable.
Use **Open an Agent** to open the agent picker or **Register a terminal** to begin registration
with an available Agent terminal. **Choose an orchestrator** and **Reconnect a participant**
take you to the relevant action in **Participants**.

The Board header shows the orchestrator and the approval policy in effect, **Approval
required** or **Direct dispatch**. On a wide window, **Propose task** and **New goal** sit at the
end of the row with the **Tasks**, **Participants**, **Inbox** and **Activity** tabs.

In **Tasks**, review proposals and decisions for the whole workspace under **Needs you**.
**Needs approval** at the end of the **Standalone tasks** heading counts pending proposals and
takes you to them. Use **Standalone tasks for** or a participant’s **Tasks** count to filter their
queued and active standalone work. Choose **All participants** to clear the filter. A stage with
no tasks is left out, so the stage with work gets the space. With an online orchestrator,
**Propose task** sends standalone work for approval and **Dispatch task** queues work for the
recipient to claim under direct dispatch.

![Desktop Agent Board showing Needs you and tasks grouped by status](../screenshots/agent-coordination.png)

![Browser Agent Board with Tasks filtered to the worker participant](../screenshots/browser-agent-board-task-filter.png)

![Browser Agent Board Participants with approval policy and assignment counts](../screenshots/browser-agent-board-participants.png)

Each row in **Participants** shows the agent’s role, availability, and assigned work. Use
**Open terminal** or **Reconnect** to reach the participant’s terminal. **Tasks** and
**Open inbox** take you to their work and messages. **Set orchestrator** and **Remove** sit
apart at the end of the row. **Remove** asks first: confirm with **Remove participant**, or
choose **Keep participant** to leave the roster as it is. A participant with assigned work
cannot be removed until that work is finished or cancelled. **Refresh participants** sits at the
end of the **Participants** heading.

**Inbox** opens the selected thread and defaults new messages to its recipient. Use **Inbox
recipient** in a compact view, or the roster beside the thread at wider widths, to switch
participants. **Activity** shows the recipient of
proposed, queued, and cancelled tasks, and includes the short task ID when a participant claims
work. Open a result to see its details or create a follow-up. Select another workspace from the
rail to see its Board. Use **Workspaces** to expand a collapsed rail. The workspace header gives
you access to settings and command search while the Board is open. Use the **Terminals**
and **Agent Board** tabs to switch views in the selected workspace.
On desktop, **Ctrl+Tab** and **Ctrl+Shift+Tab** also switch workspaces from the Board.
When you choose **Open terminal** from a task, the terminal shows the participant and task
beside its session name. Open **Agent Board** again to return to the same task and recipient
filter after refreshing the Board. If the task is gone, the Board returns to the filtered list.

![Browser Agent Board Inbox with the participant roster beside the selected thread](../screenshots/browser-agent-board-inbox.png)

![Browser Agent Board Activity showing task and participant events](../screenshots/browser-agent-board-activity.png)

![Browser Agent Board result details with the blocked outcome and follow-up action](../screenshots/browser-agent-board-result-details.png)

With focus on an Agent Board tab, use **Page Up** and **Page Down** to scroll its list.
**Home** and **End** jump to the beginning and end. In task or result details, focus
**Back to tasks** and use the same keys to scroll the inspector.

Use `daedalus-ctl workspace list --json` to find the workspace and pane IDs. Register your
chosen model's pane as `lead`, register the other panes, and select the lead as orchestrator.
Inside a Daedalus pane, `agent join NAME` uses the pane and workspace IDs from its environment.
Each command uses the daemon's existing authentication and prints JSON.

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

New dispatches require approval by default. Use the board to review a proposal, then approve it
to put the task in the participant's queue or reject it with `agent reject TASK_UUID`.

![Browser Agent Board task review with the proposal and approval actions](../screenshots/browser-agent-board-task-review.png)
To change the workspace policy, open **Participants** and choose **Require approval** or
**Direct dispatch** under **Approval policy**. The board marks the choice **Unsaved** and keeps
the current policy active until you select **Save approval mode**. Existing proposals remain
pending until you decide them.

In the CLI, use `agent approval-mode auto-start` for direct dispatch or
`agent approval-mode require-approval` to switch back.

Use **Recipient** in the task draft to choose an online participant. On desktop, press
**Down** on the picker to open it, use the arrow keys to choose a participant, and press
**Enter** to confirm. The expanded picker also has a **To** field for typing a name.

In **Send a message**, **From** offers online participants and starts with the orchestrator
when online. If the sender goes offline while you write, choose another sender to send the
same draft. **Recipient** includes all registered participants, including offline participants,
and starts with the open inbox. **Inbox** remembers which participant you opened for each
workspace and uses the first registered participant if that choice is unavailable.
On desktop, expand either picker to type a name in **From** or **To**.

On desktop, **Shift+Enter** adds a line in a goal, completion condition, artifact list,
message, result, revision note, or cancellation reason. **Page Up** and **Page Down** show
more lines in the focused field. Use **Left** and **Right** to move the caret,
or hold **Shift** to select text. **Home** and **End** move to the start and end
of the current line. **Enter** submits the draft.

In the browser, open **Board controls** in a task draft to refresh the board or switch
sections. Switching sections discards unsaved changes in the open draft.

Add artifact references one per line. Desktop also accepts a single-line comma-separated
list. Add a line break to keep a comma inside a single reference.

Give the coding agent its participant name and workspace ID so it can claim work from its
pane. When the daemon has a token, each agent terminal it starts receives its own
`DAEDALUS_AUTH_TOKEN` instead of the daemon's. That token reaches the agent and plan commands of
its own workspace only. It can propose a goal plan, claim, report and message, but approving a
task or a plan, rejecting a task and changing the approval mode stay with you. Terminals opened
before the upgrade get the token when they restart.

`next` polls an empty inbox for the given number of seconds and returns a task with its ID,
goal, completion condition, and artifact references. A pending task stays queued while its recipient
has a claimed task. Any joined participant can message another participant directly. Inside an
agent terminal, `dae` does the same without names or IDs (see
[For agents: dae and nudges](#for-agents-dae-and-nudges)). From another shell, use the full
form.

```sh
daedalus-ctl agent next builder --wait 30 --workspace WORKSPACE_UUID
daedalus-ctl agent finish builder TASK_UUID completed 'Tests pass at commit abc123' \
  --workspace WORKSPACE_UUID
daedalus-ctl agent send builder reviewer 'Patch ready at abc123' --workspace WORKSPACE_UUID
daedalus-ctl agent inbox reviewer --workspace WORKSPACE_UUID
daedalus-ctl agent timeline --follow --workspace WORKSPACE_UUID
```

Use `blocked` in place of `completed` to report a blocker. On a persistent daemon, the approval
mode, proposals, active tasks, and last 512 events survive restarts. When an agent pane exits, join
its replacement under the same name to resume its task. Read successive pages with `--after`
and the returned cursor.
Use `agent cancel lead TASK_UUID --workspace WORKSPACE_UUID` to cancel abandoned tasks.
Use `agent leave NAME --workspace WORKSPACE_UUID` to remove a participant after their tasks
are resolved.
Participant names identify work within the daemon's shared trust model. Clients connected to the
daemon can change the approval mode and decide proposals. Each coding agent calls `agent next`
when it can take work.

## For agents: dae and nudges

`dae` is the short form of `daedalus-ctl agent` for the agent inside a Daedalus terminal. It
reads the workspace and the pane from the terminal's environment and finds your own
participant name from the pane, so a command needs no UUIDs and no `--workspace`. It prints
short text by default and the daemon's JSON with `--json`. Every `daedalus-ctl agent` subcommand
still works with explicit arguments, and `dae X` is the same as `daedalus-ctl agent X`.

`dae` exists only inside a Daedalus agent terminal. Anywhere else it exits with one line that
points you to `daedalus-ctl agent`. In a terminal that has not joined the board, a command that
needs your name says `This terminal has not joined the board. Run: dae join NAME`.

| Command | Does |
|---|---|
| `dae join [NAME] [--model M] [--client C]` | Join the board from this terminal. `NAME` defaults to the client name, made unique (`claude`, `claude-2`). |
| `dae next [--wait S]` | Resume your claimed task or claim the next one. Tasks from an approved goal plan come before direct tasks. |
| `dae done "summary" [--commit SHA] [--tests TEXT] [--artifact PATH]` | Finish the claimed task as completed. |
| `dae blocked "why"` | Finish the claimed task as blocked. |
| `dae ask NAME "message"` | Message a participant. `dae send` is the same command. |
| `dae inbox` | Read your unread messages. Add `--all` for the whole history. |
| `dae team` | List who is on the board with client, model, state and last activity. |
| `dae nudges on\|off` | Switch your own nudges. |

With no claimed task, `dae done` and `dae blocked` say `Nothing is claimed. Run: dae next` and
exit with code 1.

```sh
dae join builder --model "Opus 5.5"
dae next --wait 30
dae done "Readiness check committed" --commit 9ac39bd --tests "6 tests passed"
dae ask reviewer "Patch ready at 9ac39bd"
```

### Briefs

When you join or reconnect a terminal from the desktop app or the browser board, the daemon types
a short brief into it. The brief names the agent, the lead, the team and the commands above, and
it ends with `Start with: dae next`. `dae join` and `daedalus-ctl agent join` print the same brief
in your terminal instead of typing it. The brief goes in under the same quiet rules as a nudge,
even when nudges are off, and it starts the same 30-second window and the same wait for the agent
to start working (or 5 minutes) as a nudge. If the terminal does not become quiet within 2
minutes, the daemon gives up. The timeline then shows **Brief not delivered** and offers **Copy
brief**, so you can paste it yourself.

Nudges and typed briefs go only to terminals launched as Claude, Codex or Agy. A terminal started
as a shell never has anything typed into it: its brief shows **Brief not delivered** at once, with
**Copy brief**, and it gets no nudges.

### Nudges

An agent that sits idle does not notice new work. When something arrives for it, the daemon
types one line into its terminal. The line is a bracketed paste followed by Enter:

```text
[daedalus] New task from lead: "Pin the drag anchor". 2 new messages (lead, reviewer). Run: dae next
```

A nudge goes in only when all of these hold:

- the terminal is online and its detected state is Idle (never waiting for approval, thinking
  or in error),
- nobody has typed in it for 10 seconds, from any client,
- nudges are on for that participant.

Several events collapse into one line, and the last words say what to run: `Run: dae next`
for a task, `Run: dae inbox` for messages only. The daemon sends at most one nudge per
participant every 30 seconds. After a nudge it sends nothing more until the agent starts
working, which means its detected state leaves Idle, or 5 minutes pass. The echo of the nudge
itself does not count as starting work, and neither a nudge nor a brief counts as your typing.

The lead gets nudges too, ending in `Run: dae team`: when a plan is sent back to the lead, when a
teammate reports a result, and when a direct task is finished. Reading your inbox or claiming a task
clears the nudges that are no longer news. If a participant leaves, its pending nudges are dropped.

### Switch nudges off

An agent runs `dae nudges off` to stop its own nudges and `dae nudges on` to bring them back.
`dae nudges` takes no name: an agent can switch only its own. You can switch any participant
from another shell:

```sh
daedalus-ctl agent nudges off builder --workspace WORKSPACE_UUID
```

On the board, **Pause nudges** and **Resume nudges** in **Participants** do the same. A brief is
still typed when nudges are off. A paused participant shows **Nudges off** on its row.

### Agent identity

A participant has a client (Claude, Codex or Agy) and a model. The daemon detects the client
from the terminal's command, or you pass it with `dae join --client`. It cannot see the model.
The model is whatever the agent reports with `dae join --model`, up to 64 characters, so treat
it as the agent's own claim. Until it reports one, the board says **model unknown**. The board
also shows when the terminal last produced output, for example **active 12s ago**.

### Start a team from the command line

`daedalus-ctl agent team start --shape "Lead + 2 builders" --goal "TEXT"` opens one terminal per
agent, joins them to the board and hands the lead your goal. When the lead needs more hands, it
runs `dae request-agent`, and you answer with `agent team start-request` or `decline-request`.
The [CLI reference](../reference/cli.md#agent-teams) lists every subcommand, and the
[Agent Board contract](../reference/agent-board.md#agent-teams) explains the allowance for extra
agents, team worktrees and Stop team.

## Run an approved plan

Choose **New goal** in the Board header. **View goals** in **Tasks** opens the goals overview, and
**Back to tasks** returns to the task list. The Tasks summary shows the active goal’s state,
completed tasks, and next action. The draft prefers the saved lead,
or the orchestrator when no lead is saved. If that choice is unavailable, the first online
participant starts as lead. Other online participants start checked as teammates. Review these
choices before creating the goal. Roster updates preserve your selections.

![Browser New goal draft with goal, lead, and teammate controls](../screenshots/browser-agent-board-goal.png)

Choose **Add existing terminal** to register an open Agent terminal while you draft the goal.
Select the new participant's role after registration. The participant stays registered if you
close the draft.

After creating the goal, use **Open lead terminal** to switch to the lead's Agent terminal or
**Copy lead brief** to share the goal, its IDs, and the status command. The lead reads the goal
with `agent plan status` and submits a proposal from a JSON array. For example, save the following
as `tasks.json`.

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

Open **Needs you** in Tasks to review and approve the proposed revision, or run
`daedalus-ctl agent plan approve PLAN_ID REVISION`. **Needs you** also links to standalone
proposals, blocked or interrupted plan attempts, offline participants with assigned work, and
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
when standalone tasks use Auto-start.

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

For an active task in the desktop app, open **Review recovery**, choose the same assignee
or a teammate, and select **Retry task** or **Reassign task**. For a cancelled plan with a
remaining hold, open **Review stop confirmation** and select **Resume write scheduling**
after verifying the stop.

On the CLI, use the current attempt ID to recover a task in an active plan. Add
`--confirm-stopped` only if the daemon needs confirmation and you have verified the stop.
Use the old pane ID to clear a cancelled writer's hold if it remains after you verify the stop.

```sh
daedalus-ctl agent plan recover PLAN_ID TASK_ID ATTEMPT_ID
daedalus-ctl agent plan confirm-stopped PANE_ID
```

For the persistence rules, see
[managed plan write holds](../reference/runtime.md#managed-plan-write-holds).
