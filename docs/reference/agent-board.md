# Agent Board interaction contract

The board is a workspace destination with Tasks, Participants, Inbox, and Activity. Remember the
last destination by workspace ID, default to Tasks, and restore terminal focus on exit. On desktop,
`Ctrl+Shift+G` opens the board and Escape backs out of task details before leaving the board. Use
task IDs and participant names scoped to the workspace to preserve the selection and focus as
snapshots change.

## Views and actions

- The header shows the named orchestrator, their online status, and the current approval policy. The
  primary action says **Propose task** for `require_approval` and **Dispatch task** for
  `auto_start`. Direct dispatch queues work for the recipient to claim. Prompt the operator to
  register an eligible, open, unbound Agent terminal and select an online orchestrator when setup is
  incomplete.
- Tasks uses `agent.board` proposals for Needs approval, unclaimed tasks for Queued, and claimed
  tasks for In progress. A participant filter uses the recipient name. Details show goal, completion
  condition, artifacts, sender and recipient before presenting approve, reject, cancel, or report
  actions. Wide views display details alongside tasks. Narrow views provide an in-board Back
  control. In Participants, **Tasks** shows each participant’s standalone assignment count.
  Open it to apply their filter and focus the participant filter control in Tasks.
- **Needs you** appears at the top of Tasks when there is an outstanding decision or recovery.
  It links to standalone proposals, the exact managed revision awaiting approval, blocked or
  interrupted managed attempts, offline participants with pending or claimed standalone work, and
  retained write holds. Group standalone work by offline participant and show one recovery entry
  when a managed write attempt already accounts for a hold. Back restores focus to the originating
  control if it remains available, or to another available Tasks control if it has disappeared.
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
- Inbox keys its selected recipient, messages, cursor, and loading state by workspace and
  participant. Ignore late replies from an older selection or workspace. Switching back should
  preserve the current selection and recover current messages without leaking another participant's
  inbox.
- Managed goals use `agent.plan.get` and `agent.plan.apply`. The Tasks destination keeps plan
  review, history, and task recovery accessible alongside standalone work. Plans require approval
  of the reviewed revision under either standalone dispatch policy. If a plan refresh fails,
  both clients show a warning and keep the last successful plan snapshot, including its
  **Needs you** entries and current review. A successful refresh updates those entries.
- **New goal** sits beside the standalone action in Tasks. **Add existing terminal** registers an
  open, unbound Agent terminal with `agent.join`. Confirmed registration persists independently of
  the goal. Restore the same draft and let the operator select the new participant's role. Keep
  the draft through roster changes, competing goals, and recoverable submission errors. A
  confirmed goal offers **Open lead terminal** and **Copy lead brief** with its workspace ID,
  plan ID, and workspace-scoped `agent plan status` command.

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
goal ID for the still-open draft in the same workspace. Show the lead handoff without submitting
Create again. Keep the draft open if the read returns a different goal.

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
