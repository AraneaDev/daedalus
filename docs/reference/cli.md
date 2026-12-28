# CLI and HTTP

## Attach to a terminal

Run `daedalus-ctl pane attach "$PANE"` with a terminal on both standard input
and standard output. Use a running pane UUID or a named agent such as
`@review`. Press **Ctrl+]** to detach. The process stays in its pane.
**Ctrl+C** goes to the pane while attached.

By default, you can type and the current size owner keeps control.
Use `--take-size` to explicitly take over resizing or `--read-only` to discard
local input and leave the size alone. These options are mutually exclusive.
After a connection failure, check the last input before resending it. The
recovery command uses the resolved pane UUID and preserves read-only mode.
Take over sizing again explicitly if needed.

## Run and collect jobs

Use a workspace UUID and pass the program and arguments after `--`. The
daemon runs a separate 80×24 terminal in the workspace. Its output can
contain terminal controls and carriage returns. Use a trusted program.
For interactive input, attach to a regular pane instead.

```bash
daedalus-ctl job run "$WORKSPACE" --remove -- cargo test
job=$(daedalus-ctl job run "$WORKSPACE" --background -- cargo build)
daedalus-ctl job wait "$job" --timeout-seconds 60
daedalus-ctl job collect "$job" --remove
```

- Foreground `run` streams output to stdout and prints the retained job
  ID to stderr at completion. Save the ID to replay or remove the result.
  For repeated runs, add `--remove` to free the slot after all output
  reaches stdout. A gap, write failure or Ctrl+C while streaming leaves
  the job available for collection.
- `run --background` prints the job ID to stdout and returns 0 after
  launch. Save that ID. This option conflicts with `run --remove`.
- `wait` normally waits for exit without printing output. Choose at most
  one condition to return 0 earlier. `--text ready` and
  `--regex 'ready|listening'` search retained and incoming output across
  block boundaries within a rolling 1 MiB window. `--next-turn` prints the
  initial turn number plus one once the counter advances, even if several
  turns finish between readings. A job
  that ends before the condition is met returns 1.
- Waiting has no default timeout. `--timeout-seconds N` covers connection,
  authentication and waiting together. A timeout returns 124 and leaves
  the job running.
- `collect` starts at the oldest retained byte and follows to exit.
  Repeating it can print the same output again. Add `--remove` to forget
  the finished job after successfully writing its output.
- Press **Ctrl+C** while following to stop the client with status 130.
  Use `daedalus-ctl job interrupt "$job"` to stop the process explicitly.
  You can still collect its output. If launch confirmation was lost,
  check for side effects before retrying.
- Foreground runs, unconditional waits and collection return the process
  exit status. Missing status (including signal termination), a code the
  client cannot represent, or a CLI error returns 1.

Each daemon holds up to 64 running and retained jobs. It saves the last
1 MiB per job in memory and expires results 15 minutes after exit.
A truncation warning on stderr counts missing bytes. Searches start over
after a gap. Closing the workspace stops running jobs. Restarting the
daemon loses job records. Use the same unscoped terminal credential for
every operation. Managed sessions and older daemons without job support
cannot run jobs. See [remote recovery](../guide/remote.md#reopen-a-terminal-or-job).

## Command-line tools and status hooks

The NDJSON status hook uses a local Unix socket or Windows named pipe. To publish to a remote
daemon, use `daedalus-ctl status publish` through its RPC connection.

```bash
# Check daemon status
daedalus-ctl ping

# Discover or create an isolated git worktree workspace
daedalus-ctl worktree list --dir .
daedalus-ctl worktree create feat/billing --dir .

# Publish an external status badge via CLI
daedalus-ctl status publish --source phrourion --dir . --level warn --label "3 dirty"
```

Use `status set` and `status remove` as aliases for publish and clear. For
sequenced updates, supply a private publisher token in
`DAEDALUS_STATUS_SOURCE_TOKEN`. Use a separate token for each publisher.
Choose a pane UUID with `--pane` or a workspace with `--workspace` or `--dir`.

```bash
daedalus-ctl status set --source build --pane "$PANE" --sequence 1 --ttl-ms 60000 --level warn --label "Retrying"
daedalus-ctl status remove --source build --pane "$PANE" --sequence 2
```

The first update binds the token to that source and scope for the daemon
session. Increase the sequence after every update, including clear and expiry.
Optional lifetimes run from 1 to 86400000 milliseconds on the daemon clock.
Unsequenced workspace badges remain independent. A daemon restart resets
publisher history. The local hook accepts `scoped_status` and
`clear_scoped_status` with a nested `publisher` containing `source_token`,
`sequence`, optional `pane_id` and optional `ttl_ms` for publication.

On Unix, this example uses `jq` and `socat` to send one NDJSON line directly to the
default events socket. It assumes `XDG_RUNTIME_DIR` is set and the daemon uses
`$XDG_RUNTIME_DIR/daedalus/events.sock`. If the daemon uses a different socket path,
substitute that path in the `socat` command.

```bash
jq -cn --arg root_dir "$PWD" \
  '{source: "cassandra", root_dir: $root_dir, level: "error", label: "retry 3/5"}' \
  | socat - UNIX-CONNECT:"${XDG_RUNTIME_DIR}/daedalus/events.sock"
```

For a direct TCP connection, pass an absolute path on the daemon host to commands that select
a workspace by directory. Commands that accept a workspace ID can use it without a local path.

## Personal inbox credentials

Read receipts stay local unless a viewer connects with a personal inbox
credential. A shared daemon or workbench token alone cannot identify a reader.
The personal credential grants no command, file or terminal access.

1. On the daemon host, run `daedalusd --new-inbox-credential` in a private,
   unrecorded terminal. It prints JSON once and writes no files. Give only the
   `credential` value to one person through a private channel. Keep it out of
   URLs, command arguments, screenshots and logs.
2. Save just the **contents of the `policy` object**, including its braces,
   next to the daemon state file. Append `.inbox-users.json` to the full file
   name (for example, `state.json.inbox-users.json`). Merge additional entries
   into that same object. Each user UUID and each token digest must be unique.
   The maximum policy size is 64 KiB.
3. Create the file with owner-only access from the start (Unix mode `0600`,
   Windows protected, single-owner ACL on both file and directory). Use a
   daemon-owned directory that other users cannot write to. Avoid symlinks.
   Replace the policy atomically when updating it.
4. Use the same credential in that person's viewers of this daemon. To rotate
   it, generate another and replace the digest under the **existing** user UUID.
   Remove the entry to revoke access. The daemon checks the file on each
   request. Never reassign a former user's UUID to someone else.

## Choose a worktree base and destination

Pass `--base` to start a new branch at a specific commit, branch or tag. Use `--path` to
choose the exact checkout directory on the daemon host. The path must be absolute, contain
no `..` components and point to a new directory. Without `--path`, the daemon chooses a
directory under its configured worktree folder.

```sh
daedalus-ctl worktree create feat/billing --dir . --base main --path "$HOME/checkouts/billing"
daedalus-ctl worktree create review --dir . --existing --path "$HOME/checkouts/review"
```

An existing branch already has a starting commit, so `--existing` cannot be combined
with `--base`. The daemon checks the resolved destination and commit again before creating
the checkout. If they change, review the target and retry. A connected TCP daemon needs
a human-authenticated session for these options.

## Close a group of linked workspaces

Closing a primary workspace while linked workspaces are registered lists the affected
workspaces and leaves them open. You can close a linked workspace on its own. To close
the group together, use the primary workspace ID from `daedalus-ctl workspace list`.

```sh
daedalus-ctl workspace close "$primary_id" --group --preview
daedalus-ctl workspace close "$primary_id" --group
```

The first command only lists the affected registrations, terminals and teams. The second
shows a fresh list and asks you to type `close`. Any other answer cancels. If membership,
checkout paths or terminal identities change, review the group again. A TCP connection
requires a human token.

Group close stops terminals and teams and forgets the workspace registrations. Git
branches, checkout directories, uncommitted changes and Compose services are kept.
You cannot combine `--group` with `--compose-down`, `--remove-worktree` or `--force`.

When closing a single workspace with `--remove-worktree`, save any detached commits
that have no branch first. Run `git branch saved-work HEAD` in the checkout, choosing
an unused name. The `--force` flag only authorizes discarding local file changes.
The daemon checks the checkout identity before removal. If an older workspace has no
recorded identity, close it while keeping the checkout, then reopen it to register it.

## Shell completions

Generate completions locally with `daedalus-ctl completions <shell>`. This works
without a running daemon. Regenerate saved scripts after upgrading the CLI.

For Bash, save the script and add the `source` line to `~/.bashrc`.

```bash
daedalus-ctl completions bash > ~/.daedalus-completion.bash
source ~/.daedalus-completion.bash
```

For Zsh, save the function and add its directory to `fpath` before running
`compinit` in `~/.zshrc`.

```zsh
mkdir -p ~/.zfunc
daedalus-ctl completions zsh > ~/.zfunc/_daedalus-ctl
fpath=(~/.zfunc $fpath)
autoload -Uz compinit && compinit
```

For Fish, save the script in the user completions directory.

```fish
mkdir -p ~/.config/fish/completions
daedalus-ctl completions fish > ~/.config/fish/completions/daedalus-ctl.fish
```

For PowerShell, add this line to `$PROFILE`.

```powershell
daedalus-ctl completions powershell | Out-String | Invoke-Expression
```

## Agent teams

Run `daedalus-ctl --skill` to print the versioned setup guide and agent examples offline.

Use `daedalus-ctl agent helpers --workspace ID` to list approved helpers. Filter by
`--parent PANE_UUID` or repeat `--helper PANE_UUID`. Add `--wait SECONDS` (1 to 86400) to wait
for the selected group, or `--json` to print the result. See
the [agent manual](../guide/agent-manual.md).

`daedalus-ctl agent team` starts, grows and stops a team of agents in one workspace. The
[Agent Board contract](agent-board.md#agent-teams) describes the rules behind these commands.
Only you can start, stop or change a team: an agent token gets `Only the person can start, stop or
change agent teams.` and may only list requests. Every subcommand takes `--workspace ID` or
`--dir PATH`, and `--json` prints the daemon's reply instead of short text (see
[JSON output](#json-output)). Inside an agent terminal, the workspace is the terminal's own.

```bash
# See the shapes, then start a team with a goal for its lead
daedalus-ctl agent team shapes
daedalus-ctl agent team start --shape "Build + review" --goal "Add a readiness check" --extra 2

# Start more agents next to the running team
daedalus-ctl agent team add --role Docs --client claude --model sonnet --worktree

# Answer the lead's requests for more agents
daedalus-ctl agent team requests
daedalus-ctl agent team start-request REQUEST_UUID
daedalus-ctl agent team decline-request REQUEST_UUID --reason "Use the builders first"

# Stop the team, then tidy the worktrees it left behind
daedalus-ctl agent team stop
daedalus-ctl agent team worktrees
daedalus-ctl agent team remove-clean
```

| Subcommand | What it does |
| --- | --- |
| `start --shape NAME \| --file PATH [--goal TEXT] [--extra N]` | Start a team from a built-in or saved shape, or from a JSON shape file. `--goal` hands a goal to the lead and needs a lead role. `--extra` is how many extra agents the lead may request, 0–4, default 2. Refused while a team is running. |
| `add --role ROLE --client C [--model M] [--count N] [--worktree] [--auto-approve]` | Start more agents next to the running team. `--client` is `claude`, `codex` or `agy`, `--count` is 1–8 (default 1), `--worktree` gives each agent its own `team/NAME` branch and `--auto-approve` starts the agents with their client's approval prompts off. These agents never count against the lead's allowance. |
| `stop [--yes]` | Close every member's terminal and take it off the board, then clear the team and its waiting requests. A member the active goal plan or a task still needs stays on the board, offline, until you cancel the plan. Worktrees are kept. It asks `Stop team?` first unless you pass `--yes`. |
| `requests` | List the requests waiting for you, each with its ID, the headline and the reason. Agents may run this too. |
| `start-request ID` | Start the agent a request asks for. |
| `decline-request ID [--reason TEXT]` | Decline a request. The lead gets a message with your reason. |
| `worktrees` | List the worktrees the team left behind, with branch, agent, uncommitted changes and commits ahead of the base branch. |
| `remove-worktree PATH [--confirm-changes] [--close-agent] [--delete-branch] [--confirm-unmerged]` | Remove one team worktree. `PATH` must match the listed path exactly over SSH or TCP. Local paths may be relative or end in a slash; it has to name a worktree `worktrees` lists. Ignored files in it, such as `.env` or build output, are deleted with it. See the [removal rules](agent-board.md#team-worktrees). |
| `remove-clean` | Remove every team worktree whose agent is off the board and that has no uncommitted changes and no commits beyond its base. Branches stay. |
| `shapes` | List the built-in shapes (`Solo`, `Lead + 2 builders`, `Build + review`) and your saved ones. |
| `save-shape --file PATH` | Save a shape from a JSON file. |
| `delete-shape NAME` | Delete a saved shape. |

A shape file has a `name` and `rows`. Each row has a `role`, a `client`, a `count` (1–8) and
optionally a `model`, a `place` (`shared` or `worktree`), `permissions` (`client_default` or
`auto_approve`) and `orchestrator`. At most one row is the lead, and it holds one agent.

```json
{
  "name": "Crew",
  "rows": [
    { "role": "Lead", "client": "claude", "count": 1, "orchestrator": true },
    { "role": "Builder", "client": "codex", "model": "gpt-6.2-sol", "count": 2, "place": "worktree" }
  ]
}
```

Agent names come from the role in lowercase with dashes: `lead`, `builder-1`, `builder-2`.
A name already on the board, or one whose `team/NAME` branch a kept worktree holds, is skipped.
`start` and `add` print one line per agent, `NAME  started` or `NAME  failed  REASON`, and
`The goal was not sent  REASON` when you gave a goal and the lead could not receive it. A lead
that started but could not be made the lead shows as `lead  failed  lead started but is not the
lead: REASON`, since its requests for agents would be refused. When the agents started but the
team could not be recorded, `start` adds `The agents started, but the team was not recorded:
REASON`.

### JSON output

With `--json`, standard output carries one JSON object and nothing else:

- `start`, `add`, `start-request`, `decline-request`, `stop`, `worktrees`, `remove-worktree`,
  `remove-clean`, `shapes`, `save-shape` and `delete-shape` print the daemon's team reply. Its
  `kind` is `started`, `declined`, `stopped`, `worktrees`, `removed` or `shapes`; `save-shape`
  and `delete-shape` reply with the shapes as they are after the change.
- `requests` prints `{"kind": "agent_requests", "team": TEAM, "agent_requests": [...]}`, read
  from the board. `team` is `null` when no team is running.
- `request-agent` prints the agent bus reply, `{"kind": "updated", "sequence": N}`, like the
  other agent commands.

There is no prompt to answer under `--json`, so `stop` without `--yes` is refused with `With
--json there is no prompt to answer. Pass --yes to stop the team.` The list of changes
`remove-worktree --confirm-changes` removes goes to standard error.

### Request an agent

The lead asks you for another agent with `dae request-agent`, the short form of
`daedalus-ctl agent request-agent`.

```sh
dae request-agent --role Docs --client claude --model sonnet --reason "The API changed"
```

`--role`, `--client` (`claude`, `codex` or `agy`) and `--reason` are required, `--model` is
optional. The request is always made as the agent on this terminal, and the command has no
flag to name someone else. It prints `Asked the person for Docs (Claude · sonnet). You will get a
message when they answer.` The daemon refuses it when no team is running, when the caller is not
the lead, or when the [allowance](agent-board.md#agent-requests) is used up. The person's answer
arrives in the lead's inbox: `Started NAME for your request.` or `Your request for ROLE was
declined.`, with their reason when they gave one.

### Message the team or the person

`dae ask` (the same command as `dae send` and `daedalus-ctl agent send`) takes two names that are
not agents: `team` and `person`.

```sh
dae ask team "The API client moved to src/api. Rebase before you push."
dae ask person "Ship tonight, or wait for the review?"
```

`dae ask team` reaches every other agent on the board and nudges the idle ones. `dae ask person`
asks you: the question shows in Needs you as **NAME asks**, with **Reply** and **Dismiss**. Both
print `Sent to the team.` or `Sent to the person.` From another shell, the full form names the
sender first: `daedalus-ctl agent send builder team "TEXT"`. Only the person may send as
`person`, so an agent token that tries is refused. `person`, `team` and `you` are reserved: no
agent can join under any of them, in any case. `you` is how the board labels the person.

### See the team

`dae team` lists the board, one line per agent: name, client and model, `online` or
`offline`, `active 12s ago` and `nudges on` or `nudges off`. An agent started by a team
adds `role NAME`, `branch team/NAME` when it works in a worktree, and `auto-approve` when its
approval prompts are off.

```text
lead       Claude · opus  online  active 4s ago   nudges on  role Lead
builder-1  Codex · gpt-6.2-sol  online  active 12s ago  nudges on  role Builder  branch team/builder-1  auto-approve
```

## Explain agent detection

Use a local daemon connection to inspect an Agent pane. To reproduce a match
offline, give the daemon a capture of up to 1 MiB and the original executable
and matching arguments. Put the capture option first. The replay exits without
starting a server or launching the command.

```sh
daedalus-ctl detector explain "$pane_id"
daedalusd --explain-screen capture.txt --explain-provider codex
```

The report shows the provider, rule source and version, match location, state
and fallback reason. Match ranges count UTF-8 bytes from zero in the filtered
prompt window and exclude the upper bound. The window covers up to four lines
and 384 bytes. Reports omit screen text and launch arguments. Replay uses only
the capture. A live pane can also have a temporary state override or idle timer.

The first matching local rule in `providers.toml` takes precedence over a signed
cache, followed by bundled rules. Keep these files beside the daemon's
`config.toml`. After editing local rules, run `daedalus-ctl detector reload`.
Running agents can re-evaluate up to 2 KiB of recent output. A failed refresh
leaves active rules in place.

### Install a signed rule update

A publisher can sign a provider file of up to 64 KiB with Python 3.11 or newer,
the `cryptography` package and an offline Ed25519 PEM key. Increase the positive
version number for each change.

```sh
python3 scripts/sign_provider_rules.py --key KEY.pem --version 1 providers.toml > providers.feed.json
```

The publisher distributes the base64 public key printed on standard error through
a separate trusted channel. Save that value in `providers.pub` on the receiving
machine. Place the signed envelope in `providers.feed.json` in the same folder
and run `daedalus-ctl detector fetch`. The daemon checks the signature, version,
size and rule schema before replacing `providers.cache.json`. It verifies this
cache again on startup. Keep the private key on the signing machine.

Start the daemon with `--poll-provider-rules` to check the staged local file
at startup and once per minute. Polling is off by default. Both fetch and polling
work offline. There is no network feed or upload of terminal data.

## Send a guarded prompt and wait for its turn

Use a pane ID from `daedalus-ctl workspace list --json`. A guarded send prints a
turn UUID after the terminal write succeeds. The daemon expands `{{turn_id}}`
in the guarded prompt so the receiving agent can acknowledge that exact request.

```sh
turn=$(daedalus-ctl pane send "$PANE_ID" \
  "Review the patch. When done run daedalus-ctl pane complete-turn $PANE_ID {{turn_id}}" \
  --expect idle --key end --key enter) || exit 1
daedalus-ctl pane wait-turn "$PANE_ID" "$turn" --timeout 120
```

The agent needs access to the same daemon. Completion requires an explicit
acknowledgement. Echoed output and idle transitions never complete a wait.
Any client with daemon access and both IDs can acknowledge the request.
Treat completion as a signal to review the result, never as proof of who sent it.
Typing or a new prompt interrupts a pending turn. The pane retains its last 64
acknowledged IDs until the actor closes. A timeout ends only the wait.

Use `--expect idle` to target an available agent or `--expect working`
to target an agent that is currently working. A state mismatch rejects the
send immediately. The daemon checks the agent launch, current state and
draft immediately before queuing the write. It waits for ten seconds of quiet
between sends by rejecting earlier attempts. An unfinished draft blocks
delivery even after that interval. A standalone Enter or Ctrl+C clears the
draft once its write succeeds. Ambiguous sequences keep it protected.
The writer checks the foreground process again before delivering the queued
input. These checks cover input passing through the pane actor. On Windows the shared
console cannot verify the next reader, so conditional sends require a
[linked Codex alias](#start-an-agent-in-a-shell). This separate connection
accepts idle text only and waits for the app server to finish each turn.

Use up to 32 ordered `--key` flags with `home`, `end`, `left`, `right` or a final
`enter`. The daemon submits once, adding Enter if omitted, and selects paste
mode from the terminal. Plain `pane send` without `--expect` sends raw input
and bypasses these checks.

### Start an agent in a shell

On a Linux or macOS daemon, select a local interactive shell with a verified
empty prompt. To give the program a temporary name, supply the pane UUID,
the name and a literal argument list after `--`.

```sh
daedalus-ctl agent start reviewer --pane "$PANE_ID" --timeout-ms 30000 -- codex
daedalus-ctl pane read @reviewer
daedalus-ctl pane send @reviewer "Review the patch" --expect idle --wait-observed 120
```

On a Windows daemon, opt in from the intended integrated PowerShell 7.5 or
newer pane. Pass the full path of a trusted local Codex executable. For example,

```powershell
Connect-DaedalusCodex -Executable 'C:\Tools\Codex\codex.exe'
```

Within 60 seconds, run these commands from a **second** PowerShell pane.
Replace the placeholder with the pane ID printed by the first command.

```powershell
daedalus-ctl agent start reviewer --pane "PASTE-PANE-ID-HERE" -- codex
daedalus-ctl pane send @reviewer "Review the patch" --expect idle --wait-observed 120
daedalus-ctl pane read @reviewer
```

This starts a separate read-only [Codex app-server](https://developers.openai.com/codex/app-server/)
thread in the first pane’s working directory. Prompts can reach your configured
provider. The link accepts one idle text request at a time. Use Ctrl+C in the
first pane to disconnect. Requests requiring approval close the link.
Check the pane after a timeout before resending. The daemon checks the pipe
owner and sends no text through the shared console. Start other Windows
programs manually. No alias is available for an ordinary interactive Codex
session.

On supported shells, the command keeps the existing shell and layout. It refuses busy editors,
unfinished input, unrecognized prompts and unavailable foreground process checks.
A name becomes usable after readiness and follows the pane across moves on the
same daemon. It expires on exit or replacement. Use `--expect` when sending to
a name. Check the original pane after a startup timeout because the program may
still be running.

`--wait-observed` bounds the send and wait in seconds. It reports whether the
agent returned to idle after activity, became blocked, was replaced or timed
out. A status change can reflect other work. Use `wait-turn` when you need an
explicit acknowledgement. The client never resends input after a timeout or
disconnect. Inspect the pane before trying again.

## Label and find terminals

Repeat `--label key=value` when launching a terminal. List terminals across
workspaces or add `--workspace` to narrow the results. Every filter must match.

```sh
pane=$(daedalus-ctl pane spawn "$WORKSPACE_ID" --label team=api --label stage=review)
daedalus-ctl pane list --label team=api --label stage=review --json
daedalus-ctl pane label "$WORKSPACE_ID" "$pane" stage=done
daedalus-ctl pane label "$WORKSPACE_ID" "$pane" --remove stage
```

Keys ignore ASCII case. Values match exactly. Repeating a key keeps its last
value. Each edit checks the record revision and leaves unrelated labels in
place. A terminal can have up to eight labels, including existing plain labels.
Finished records retain their labels until removed or evicted. Each workspace
retains up to 64 finished records, of which 32 can be kept.

## Read and arrange terminal panes

Use the pane IDs from `daedalus-ctl workspace list --json`. A new `pane spawn`
starts at 120 columns by 40 rows. Set `DAEDALUS_HEADLESS_COLS` and
`DAEDALUS_HEADLESS_ROWS` to change those defaults. Explicit `--cols` and
`--rows` take precedence. These settings apply only when spawning a pane.
Reading or arranging panes leaves resize ownership with the attached viewer.

Use `daedalus-ctl pane spawn "$WORKSPACE_ID" --program claude-code` to launch by name or alias. The
[project catalogue](../guide/agent-coordination.md#project-programs-and-role-templates) also
supplies named argument lists. Use `--program` on its own without `--shell` or a trailing command.

```sh
daedalus-ctl pane geometry "$PANE_ID" --json
daedalus-ctl pane read "$PANE_ID" --visible
daedalus-ctl pane read "$PANE_ID" --scrollback 50 --offset 10
```

Geometry reports the live grid dimensions, zero-based cursor position and
retained history length. By default, `pane read` prints the visible rows.
`--scrollback` requests 1–256 rows above the viewport in reading order.
The offset skips the most recent history rows and defaults to zero.

Use `--source recent` for the screen plus up to 256 rows of retained history.
`recent-unwrapped` also joins lines split by soft wraps. Use `--source` on its own
without `--visible` or `--scrollback`. The default format is plain text. The ANSI
format reconstructs cell styles and excludes terminal control commands.

```sh
daedalus-ctl pane read "$PANE_ID" --source recent-unwrapped --format ansi
daedalus-ctl pane read "$PANE_ID" --source detection
```

On an Agent pane, `detection` prints the plain text window used to recognize approval
prompts, limited to 384 bytes and four lines. Terminal text can contain sensitive
information. Review it before sharing.

For panes in a shared task, use `left`, `right`, `up` or `down`. Focus prints
the neighboring pane ID for the caller. Each desktop or browser viewer keeps
its own focus. Parked and unavailable panes are skipped.

```sh
next=$(daedalus-ctl pane focus "$WORKSPACE_ID" "$PANE_ID" right)
daedalus-ctl pane read "$next"
revision=$(daedalus-ctl pane divider "$WORKSPACE_ID" "$PANE_ID" right 60)
daedalus-ctl pane swap "$WORKSPACE_ID" "$PANE_ID" right --revision "$revision"
```

The divider percentage sets the left or top share of the split between the
two panes and accepts 15–85. Swap exchanges the panes while retaining the
split proportions. Both edits print the new shared task revision. Pass
`--revision` to focus, swap or divider to require a specific revision.
If another viewer saves a change during an edit, inspect the layout again
with `terminal.task_trees` before retrying.

### Target one viewer

Use `client.sessions.list` to identify a connected window or tab. Supply its session ID
with `--viewer` to change focus or zoom there. The target must be viewing the workspace.
The command waits for that viewer to acknowledge the change. If it disconnects, check
the viewer and its current layout before retrying.

```sh
printf '%s\n' '{"request":{"action":"client.sessions.list"}}' | daedalus-ctl rpc run
daedalus-ctl pane focus "$WORKSPACE_ID" "$PANE_ID" right --viewer "$SESSION_ID"
daedalus-ctl pane zoom "$WORKSPACE_ID" "$PANE_ID" --viewer "$SESSION_ID"
daedalus-ctl pane zoom "$WORKSPACE_ID" "$PANE_ID" --viewer "$SESSION_ID" --off
```

### Notifications and feedback

Choose a session advertising `notification.show` or `feedback.draft` in its
capabilities. Use a distinct event ID per notification and reuse it on retry.

```sh
daedalus-ctl notification show --viewer "$SESSION_ID" --event-id build-42 \
  --title "Build complete" --body "Tests passed" --corner top-right --sound false
daedalus-ctl feedback draft --viewer "$SESSION_ID" --origin agent \
  --text "Suggestion for the workspace picker"
```

The viewer applies its notification preferences, suppresses duplicate event IDs
and limits bursts. Placement accepts `top-left`, `top-right`, `bottom-left` and
`bottom-right`. System notifications use OS placement. Acceptance means the
viewer queued the alert. It leaves the agent inbox unchanged. Event IDs and
titles allow 128 UTF-8 bytes each and bodies allow 1024. Avoid control characters.

Drafts default to `agent`. Use `--origin person` for your own text. The draft
accepts up to 4096 UTF-8 bytes, including tabs and line feeds. Review the text
and remove sensitive details before copying it. Opening the issue composer
requires a separate user action. The viewer never submits an issue.

### Move an independent shell

Choose one of these destinations. Each successful move prints the destination workspace ID.

```sh
daedalus-ctl pane move "$WORKSPACE_ID" "$PANE_ID" split "$DESTINATION" "$NEIGHBOR" right --ratio 60
daedalus-ctl pane move "$WORKSPACE_ID" "$PANE_ID" new-tab "$DESTINATION" "Review"
daedalus-ctl pane move "$WORKSPACE_ID" "$PANE_ID" new-workspace "Investigation"
```

A split places the shell beside a live neighbor in a task. The ratio sets the left or top
share from 15 to 85 percent. Use `--revision` before the subcommand to check the source
and `--destination-revision` after `split` or `new-tab` to check the destination.
The shell keeps its process, current directory and original environment. See
[workspace moves](../guide/workspaces.md#move-a-running-shell-to-another-workspace)
for eligibility and recording rules.

## Typed workbench actions

Use `daedalus-ctl rpc list --version 2` to see the action catalog and its JSON schemas.
`daedalus-ctl rpc run --file request.json` accepts a v2 envelope from a file or standard input. The
[v2 action reference](actions.md) lists requests and replies. The
[parity matrix](https://github.com/AraneaDev/daedalus/blob/master/scripts/data/workbench-action-inventory.tsv)
tracks each action's verification.

This command inspects a workspace and its settings revision.

```sh
printf '{"request":{"action":"workspace.inspect","workspace_id":"%s"}}\n' "$WORKSPACE_ID" |
  daedalus-ctl rpc run
```

For a daemon-managed mutation, include a UUID in `request_id`. The daemon reserves accepted
mutation IDs until it restarts. If the connection ends before it acknowledges a change, read
the workspace and resume the event feed. Resubmitting the same ID and payload in the same
daemon epoch returns the original result, epoch, and cursor while the reply is retained.
Replaying a plan claim also requires the original attempt to still be active. The daemon
keeps a bounded window of completed replies. If a reply expires, the same ID returns an
error and the action stays consumed. Inspect the current state before starting a new action.
For a managed plan whose writer stopped responding, follow the
[writer recovery steps](../guide/agent-coordination.md#recover-an-interrupted-writer).

Use `daedalus-ctl workspace create NAME --dir PATH --provision` to start the default
terminals as part of workspace creation. The form without `--provision` leaves terminal
startup pending. Use `workspace.provision` to start pending roles in an existing workspace,
or `setup.launch_reviewed` to retry assignments from a saved setup baseline. The v1 catalog
is still available with `daedalus-ctl rpc list`, and plain v1 action objects remain accepted.

Legacy `pane spawn`, legacy `pane resize`, `setup.launch_assignment`, and
`setup.launch_runner` allow up to 262,144 visible cells. For these actions, a zero
dimension becomes 1 before the cell limit is applied. A Windows daemon also rejects
terminal dimensions above 32,767 columns or rows. The other typed actions that set
terminal dimensions accept 1–320 columns and 1–120 rows.

## Loopback HTTP API

| Method and route | Purpose |
| --- | --- |
| `GET /api/v2/actions` | Catalog and schemas. Pass `workspace_id`, `pane_id`, or `session_id` to include availability. |
| `GET /api/v2/events?epoch={epoch}&after={sequence}` | Resume the bounded action feed. Refresh state when the response reports a gap. |
| `GET /api/v2/workspaces` | Workspace summaries with injected environment values removed. |
| `GET /api/v2/workspaces/{workspace_id}/state` | Workspace identity, pane membership, and setup. |
| `POST /api/v2/actions/{action_id}` | Execute a v2 JSON envelope. Its `request.action` matches the route ID. |

Send `Authorization: Bearer TOKEN` with API requests and `Content-Type: application/json`
on POST requests. Pass `session_id` for session-scoped operations such as terminal size control.
Existing `/api/v1` routes and IPC clients still work.

Set separate `DAEDALUS_HUMAN_TOKEN` and `DAEDALUS_AUTOMATION_TOKEN` credentials on the daemon
to attribute requests to their configured roles. Use the corresponding bearer credential
over HTTP or `--auth-token` over IPC. A shared token identifies only the connection and
a client-declared label remains a declaration. The event feed includes action IDs and workspace
IDs. Terminal text, arguments, paths, and credentials stay out of feed metadata.

Run `daedalus-ctl rpc events --v2` for the server's current epoch and sequence. Resume with
`daedalus-ctl rpc events --epoch EPOCH --after SEQUENCE`.

## Capture a desktop window

Run `daedalus-ctl screenshot --list` locally to see window UUIDs and process IDs.
With one Daedalus desktop open, save the next rendered frame with
`daedalus-ctl screenshot workbench.png`. With several windows, pass
`--window UUID` to choose one. The client refuses to overwrite an existing file.

The PNG includes Daedalus panes and in-app overlays. It excludes other windows,
the system desktop and operating system decorations. Keep the target visible.
Capture requires a supported GPU surface and a frame within the 64 MiB limit.
The desktop and CLI communicate through a local user-specific endpoint. Processes
running as your user can request captures. Review images for terminal secrets
before sharing.

## Connect an external tool

`daedalus-ctl rpc openrpc` prints the OpenRPC document without connecting to a
daemon. Use `daedalus-ctl rpc stdio` for JSON-RPC 2.0 over standard streams.
The connection uses the normal CLI endpoint and credentials. Discovery describes
the client's v2 catalog. The daemon still checks action support and permissions.

Send one JSON object per line, up to 2 MiB. Read one JSON object per line from
stdout. Diagnostics go to stderr. The transport accepts named parameters. The
method and the action inside `params.call.request` must match. For example, send
the following requests in a single session.

```jsonl
{"jsonrpc":"2.0","id":1,"method":"rpc.discover"}
{"jsonrpc":"2.0","id":2,"method":"daemon.subscribe"}
{"jsonrpc":"2.0","id":3,"method":"workspace.list","params":{"call":{"request":{"action":"workspace.list"}}}}
```

Keep stdin open to receive `daemon.event` notifications for new action events.
Handle notifications separately from replies with an `id`. Stop with
`{"jsonrpc":"2.0","id":4,"method":"daemon.unsubscribe"}`. On an event gap,
refresh state and subscribe again. Closing stdin ends the bridge.

A JSON-RPC `id` correlates a reply. Use strings or signed or unsigned 64-bit
integers. Fractional and out-of-range numbers are rejected. Mutations also require a nonzero UUID
in `params.call.request_id`. Keep that UUID for the same operation across a retry.
Include `params.call.session_id` where the action requires it. The bridge
does not run local editors, open URLs or approve operations on a person's behalf.

## Machine files

A daemon owner can grant access to specific folders on that machine. Configure
a distinct `DAEDALUS_HUMAN_TOKEN` for the daemon and use that value as the CLI's
`DAEDALUS_AUTH_TOKEN` or the saved SSH host's token. Use a private socket or SSH.
Shared credentials, automation, agent panes and the web workbench cannot use this
RPC. On a named server, provision a separate owner credential on the
server machine and select it explicitly for each operation.

```bash
daedalus-ctl server provision-owner work
daedalus-ctl --server work --owner machine-file build-01 read /srv/drafts/note.txt note.txt
daedalus-ctl server rotate-owner work
```

Rotation invalidates the previous credential. Keep the instance's runtime and state directories
outside any granted folder. Access relies on the security of the daemon's OS account. A process
running as that account may have direct access to the credential and files. Windows requires a local
fixed drive with persistent ACLs and canonical drive-qualified paths. Use backslashes and exact
case. Network shares, alternate streams, short names and junctions are rejected.
[Pane-relative uploads](../guide/remote.md#transfer-and-edit-files-over-ssh) support Linux,
macOS and idle native 64-bit Windows system `cmd.exe` panes with a verifiable NTFS directory.
Use absolute paths for PowerShell.

Create a private JSON file next to the daemon state, appending `.files.json` to
the state filename. The default is
`~/.local/state/daedalus/state.json.files.json` unless `XDG_STATE_HOME` or the
state path is overridden. Use absolute paths without symlinks. On Unix, the daemon user
must own the settings directory and file. Use modes `0700` and `0600` respectively.
Choose a unique machine ID for each daemon and keep the state directory outside
the folders you grant.

```json
{
  "machine": "build-01",
  "read": ["/srv/reports", "/srv/drafts"],
  "write": ["/srv/drafts", "/srv/inbox"]
}
```

Reads require a read grant. Uploads create new files only and require a write
grant. Edits replace an existing file and require both grants and its SHA-256
revision. Each grant includes subfolders. The daemon checks the ID and reloads
the settings at each step. Remove a folder or the settings file to revoke access.

```bash
revision=$(daedalus-ctl --host build machine-file build-01 read /srv/drafts/note.txt note.txt)
# Edit the new local copy before sending it back.
daedalus-ctl --host build machine-file build-01 edit note.txt /srv/drafts/note.txt --revision "$revision"
daedalus-ctl --host build machine-file build-01 upload report.txt /srv/inbox/report.txt
```

Files must be regular files with a single link, up to 2 MiB. Transfers use one
connection with 64 KiB upload chunks and a 60-second upload deadline. Incomplete
uploads stay in memory until cancellation or timeout. The daemon publishes a
private file atomically, so edits replace the original permissions and metadata.
The revision check serializes daemon edits. An external process writing between
the check and replacement can still race it.
