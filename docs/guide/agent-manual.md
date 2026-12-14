# Agent manual

In an Agent terminal, run `dae team` to see who is working and `dae inbox` for messages.
Read the startup [brief](./agent-coordination.md#briefs) before claiming work. Each
agent uses its own pane identity. A person manages the team through the Agent Board
or `daedalus-ctl agent` from outside an agent terminal.

## Take an issue through review

This example uses a repository with an empty-report bug tracked as issue 42. Supply
the issue description and acceptance criteria yourself. No issue tracker connection
is required. The built-in **Build + review** shape uses Claude and Codex. Check
[client and permission settings](./agent-coordination.md#shapes-and-roles) first.

### 1. Create a workspace

As the person, start from a clean Git checkout at the intended base. The following
commands create a separate branch and print the workspace ID. Save that ID for later.

```sh
ws=$(daedalus-ctl worktree create fix/issue-42 --dir .) || exit 1
printf '%s\n' "$ws"
daedalus-ctl agent team start --workspace "$ws" --shape "Build + review" \
  --goal "Issue 42. Empty reports must return an empty list. Add a test and ask reviewer to verify."
daedalus-ctl agent board --workspace "$ws"
```

Check the actual names before assigning work. This example assumes `lead`, `builder`
and `reviewer`. Keep the reviewer read-only by instruction and run one writer at a
time in the shared checkout. Leave task approval on. You can show a test command in
the Runner panel or add a [workspace widget](./widgets.md) for a summary.

### 2. Assign and verify the fix

The lead proposes the work from its own terminal. If the startup goal already
produced a proposal, use that one.

```sh
dae dispatch lead builder 'Fix issue 42 and add an empty-report regression test' \
  --done-when 'An empty report returns an empty list and the report tests pass'
```

As the person, inspect the proposal under **Needs you** and approve it. The builder
runs `dae next --wait 30`, verifies the assignment, reproduces the failure, writes the
test and fix, then runs the report suite. If blocked, use `dae blocked "reason"`
and describe the decision needed. After committing a verified fix, report what ran.
Replace the example test command and result with the actual evidence.

```sh
dae done "Empty reports now return an empty list" --commit "$(git rev-parse HEAD)" \
  --tests "cargo test report passed, including the empty case"
```

### 3. Obtain a review and report back

The lead checks the builder's report and proposes a review of that exact commit.

```sh
dae dispatch lead reviewer 'Review issue 42. Inspect the diff and rerun the report tests.' \
  --artifact "$(git rev-parse HEAD)" --done-when 'Report findings, tested commit and test results'
```

After approval the reviewer runs `dae next`, checks that the supplied SHA matches
the checkout, inspects the diff and reruns the tests. The reviewer reports findings
with `dae done` or explains a blocker with `dae blocked`. If changes are needed,
assign them back to the builder and review the new commit.

The lead sends a completion report to the person with the issue, branch, tested SHA,
checks, reviewer and outstanding risks. Here is an example after a successful review.

```sh
dae ask person "Issue 42 on fix/issue-42 at $(git rev-parse HEAD). Reviewer verified
the empty-report test and report suite. No open findings. Ready for your review."
```

As the person, inspect the result and publish the branch through your normal review
process. Check for uncommitted changes before stopping the team. Keep the worktree
until you have preserved the commits. [Worktree cleanup](./agent-coordination.md#worktrees)
remains a separate decision.

## Forward one failed test run

1. Open **Launch → Automation and helpers** in the workspace with the failing tests.
2. Choose **Runner fails**, the Runner that runs those tests and the specific Agent
   that should receive the trace. Match the pane IDs when labels look alike.
3. Enable the rule. Run a failing test, inspect the outcome and review the pasted
   trace before pressing Enter. Disable the rule to stop future delivery.

Rules belong to the running daemon and the selected workspace. They follow exact
terminal IDs. Reconnecting a viewer does not replay a failure. Recreate the rule
after replacing the terminal or restarting the daemon. A disabled rule remains
visible. A pending approval still requires a person. The daemon can skip a delivery
when the destination needs attention. Check the latest outcome before retrying.

For a record without terminal input, choose **Record the event**. You can also record
[program attention and completion](./agent-coordination.md#program-status-and-alerts).
Automation has no custom scripts. Review Runner output for credentials before enabling
forwarding to an agent that uses an external service.

## Ask for help and wait

The lead can request another agent within the team's allowance. The request waits
for the person. A declined request creates no helper relationship.

```sh
dae request-agent --role Docs --client claude --reason "Verify the documented empty response"
dae inbox
dae helpers
dae helpers --wait 60
```

The wait snapshots the current group. It finishes when all selected helpers report
done or exit. Attention still needs a response. A timeout reports the unfinished
group and leaves it running. To wait for a subset, repeat `--helper PANE_UUID`.
Agents can use `--json` for machine-readable status.

Approved helpers appear under their parent in **Automation and helpers**. Attention
and exit reports go to the parent. The default keeps helpers running after the parent
exits. Only a person can select **Stop with parent** for an individual helper.
Independent teammates stay running. A write hold can prevent automatic closure.
Use the [Agent Board](./agent-coordination.md#recover-an-interrupted-writer) to
resolve ownership before assigning another writer.

For the full command list, see [agent commands](./agent-coordination.md#for-agents-dae-and-nudges)
and the [CLI reference](../reference/cli.md#agent-teams).
