# Daedalus

Daedalus is a native workbench for running coding agents, development services, and tests side by
side. Each Git worktree has its own panes, ports, and Compose project. A persistent daemon owns the
processes, so you can close the window and reconnect later.

![Split workbench showing an agent reviewing a Git diff, service output, and a test run](docs/images/workbench-2560.png)

## Install

Download the installer for your machine from
[GitHub Releases](https://github.com/AraneaDev/daedalus/releases/latest). Native installers start
with the 0.0.7 series. Earlier releases provide portable archives.

| Platform | Asset | Installation |
| --- | --- | --- |
| Ubuntu 24.04 or compatible Debian-based Linux, x86-64 | `.deb` | Run `sudo apt install ./daedalus-<version>-amd64.deb`. Launch **Daedalus** from the applications menu. |
| Arch Linux, x86-64 (v0.0.10 onward) | `.pkg.tar.zst` | Run `sudo pacman -U ./daedalus-<version>-1-x86_64.pkg.tar.zst`. Launch **Daedalus** from the applications menu. |
| macOS, Apple Silicon or Intel (Intel packages start with v0.0.11) | `*-arm64.pkg` or `*-x86_64.pkg` | Open the package, follow Installer, then open **Daedalus** from Applications. CLI tools are linked in `/usr/local/bin`. |
| Windows, x64 | `.msi` | Open the setup wizard, choose **Install**, then launch **Daedalus** from Start. Open a new terminal to use the CLI. |

Packages include the UI, daemon and control CLI. The macOS and Windows installers are unsigned. Each
asset has a sibling SHA-256 checksum. Compare the downloaded file with its checksum using
`sha256sum` on Linux, `shasum -a 256` on macOS, or `Get-FileHash` in PowerShell.

## First workspace

Launch **Daedalus** to set up your first workspace. Choose a project folder on the daemon host and
select **Review environment**. Daedalus reads the repository configuration and suggests commands
for the coding agent, development server, and tests. Review the commands and choose **Open
workspace**. Only the agent starts by default. Use **Run tests** when you are ready.

![Environment review with a missing coding agent, an installation command, and on-demand development server and tests](docs/images/environment-setup.png)

The review shows which executables the daemon can find. **Install here** shows the installer
command and runs it in a setup terminal on that host. When it exits, the review checks again
without discarding your command edits. For supported tools you can also open the official
installation guide and select **Check again**. A locked npm project without installed dependencies
offers a separate `npm ci` action.

You can skip setup and reopen it from **+ Workspace**. The start screen lists your recent projects
above the form for a new one. Choosing a project that already has a saved setup opens its workspace
and starts only its agent. A project without one goes through the environment review. To use the
existing direct-start flow from a terminal in a repository, run:

```sh
daedalus-ui --dir . --agent shell
```

The UI starts the local daemon and opens the agent terminal. Select a named tab to switch terminals.
Choose **Split** or press `Ctrl+Shift+Z`, then drag the dividers to resize the panes.
Use the shell preset to try the workbench immediately. To use Claude, Codex or agy, install the
corresponding CLI and choose its preset with the agent picker.
Select a preset or press `Enter` in the picker to add an agent in this workspace.
Press `Shift+Enter` to replace the selected Agent pane. Docker and Compose are needed only
for container workflows. [View the agent picker](docs/images/add-agent.png).

Choose **+ Workspace** to enter a name and a project folder on the daemon host. Select
**Create only** to save the workspace without starting any terminals. If the daemon refuses
the folder, the form keeps your entries and selects the folder for correction.
The sidebar groups linked worktrees under their repository and lists tools detected in each
workspace root. It recognizes Compose, Cargo, npm, Composer, Python, and Make. Opening a mixed
project shows each tool and preserves the commands you set in `.daedalus.toml`.
In **Settings → Launch presets**, add named agents or commands. For example, add a Codex agent named
“Reviewer” and a runner named “Unit tests”. For the runner, enter `cargo` as the executable
and `test` as its first argument. Each argument has its own field, so a value containing spaces
stays a single argument.
**Save** records the assignments on the daemon so its clients share them. With an older daemon
that lacks project setup support, Daedalus saves them in the client's local configuration.
**Save & launch** also opens the selected assignment in its own terminal. Switching workspaces
restores your selected terminal.

![Launch presets in Workspace settings with the navigation sidebar visible](docs/images/workspace-settings.png)

**Since you left** shows observed agent activity, command exits and changes in service status.
Select a pane event to open the terminal that produced it while that terminal is available.
With the keyboard, press `Ctrl+Shift+Y`, choose an event with Up or Down, and press Enter.
When you reopen the UI, the daemon can replay recent activity for each workspace. A gap is shown
if the daemon restarted or older events expired.

A worktree card shows **Failed →** when one of its runner terminals has failed. Select it to
open that terminal directly, even from another worktree. Press **Ctrl+Shift+R** to visit
failing workspaces in sidebar order. In the **Launch** palette, select **View failure** to
read the captured output and exit code for the Runner.

![Failed run button on the orbit worktree and the selected runner showing its failed health check](docs/images/failed-run.png)

## Compact workbench widgets

The focused agent view shows service and runner summaries below the terminal. Select a summary to
open its terminal. When Cargo reports a diagnostic, **View failure** reveals it in place and keeps
the agent selected. In split view the same information appears in the pane header. Recognized Codex
and Claude sessions have distinct tab marks alongside their session names.

![Focused agent terminal with compact service and runner summaries](docs/images/focused-workbench.png)

Add the **Cargo Test** or **Cargo Check** templates in **Settings → Custom widgets** to run
Cargo from the bottom bar. Use **Unpin** to hide a widget from the bar. To save an editable
runner command in the pane launcher, open **Settings → Launch presets** and choose **+ Command**.

![Windows workbench with Codex and Claude tabs, a test handoff, and Cargo buttons](docs/images/windows-agent-tabs.png)

Configure project widget defaults in the daemon checkout’s `.daedalus.toml`. For example:

```toml
[runner]
command = ["cargo", "test", "--workspace"]

[runner.widget]
preset = "cargo-test"
label = "Workspace tests"
show_duration = true
show_warnings = false

[service.widget]
preset = "service"
label = "Development server"
```

Use `cargo-check` for compiler progress and warnings, or `command` for generic command status.
Direct Cargo test and check manifest commands select their preset automatically. Cargo suite
summaries accumulate across crates. Final status follows command completion. The `service` preset
includes an observed workspace port when available. Choose `command` for process status alone.

Open **Settings → Pane widgets** to add or remove a service or runner widget, choose presets,
set labels, and control runner duration and warnings. **Save widgets** saves the overrides to
the daemon for this workspace. Older daemons use local settings. Default values and blank
labels inherit the project configuration.
Removing a widget leaves its terminal running.
When an agent asks for input, its workspace is highlighted in amber with a **Needs reply** badge.

![Pane widget settings with service and runner presets](docs/images/pane-widgets.png)

### Custom widgets and shared workspaces

Open **Settings → Custom widgets → New widget** to start from a blank widget or an
editable template. The built-in templates include Git Worktree, Cargo Test, Cargo
Check, Clippy, Dev Server, Docker Compose, and Custom Status. Use **Run test**
to check the result, then pin the widget to the bottom bar or leave it in Settings.
Use **On click** in the widget editor to choose between opening details and running
an action directly from the bottom bar. Open **View widget details** in Custom widgets
to inspect status and other actions for a button widget. The Cargo Test and Cargo Check
templates start a runner terminal when clicked.
**View diff** opens the Git patch in an output dialog with page controls for longer results.

Under **Appearance**, choose a **Badge**, a **Button**, or an **LED** with
a status light and label. The LED uses the widget's current status and theme colors.
Choose the click action separately. **Save as template** saves the style, sources, and
actions together for reuse.

Set an icon, a `#RRGGBB` accent, density, preferred width, surface, or status presentation.
The appearance editor shows a local sample as you edit. **Run test** evaluates live data.
A preferred width is measured in logical pixels and can shrink with the bottom bar. The accent
styles borders and controls.
Status presentation applies to standalone LEDs and Status elements. They use the theme's
status colors and keep their text available to assistive technology in light-only mode.

Use **Elements** in the widget editor to build an ordered row from these parts.

| Element | What it shows |
| --- | --- |
| Label | Text you supply |
| Status | A light and the widget's current status |
| Counter | A value from a widget source, with an optional label |
| Progress | A source value against a positive maximum |
| Button | A named action you can run directly |

When the row needs more space than the bottom bar has, open the widget to see its elements
and run its actions in **Custom widgets**. Templates store the row in `display.elements`.
Each button in the row runs its named action. Clicking the rest of the widget opens its details.

The **Advanced** editor accepts the full widget definition, including multiple
sources, highlight rules, icons, and actions. Set `display.style` to `badge`, `button`,
or `led` and `display.primary_action` to a named action ID. Set `run_in_runner` on a
command action to run its arguments in a terminal.

![Worktree widget open in the editor with appearance and element controls](docs/images/widget-editor.png)

[Browse the widget list](docs/images/custom-widgets.png) or
[view the appearance editor](docs/images/widget-appearance.png).

Commands run from the workspace directory on the daemon host. Configure a refresh
interval or use manual refresh. Advanced definitions also support refreshing when a
runner finishes. Available command outputs include exit status, matching text, JSON
fields, and a full widget result. Use `DAEDALUS_WORKSPACE_DIR` and
`DAEDALUS_GIT_BRANCH` in scripts to access workspace context.

For JSON command output, use selectors such as `json:/latency/p95` for a nested value
or `json:/latency.p95` for a literal dotted key. Dotted selectors still work when they
identify one value. In the bar and detail field controls, quote a selector that includes
a comma, as in `main:"json:/names/last,first"`.

Use **Import / export** in the custom widget settings to share one template or the
full workspace. A workspace file includes its layout, launch assignments, and the
widget definitions it uses. Commit it as `.daedalus-workspace.toml` to offer the
setup and future updates to teammates. Preview an import before applying it. Repo
updates retain local changes and offer a choice when the same field changed on
both sides. Live terminals stay open.

![Workspace import preview showing the incoming assignments and Apply button](docs/images/workspace-import.png)

The CLI and desktop save workbench changes through the daemon. It caches open
workspace documents and reads their saved state again when it reopens them.
These commands use the
workspace for the current directory unless supplied a workspace ID or directory.

```sh
daedalus-ctl widget template list
daedalus-ctl widget create branch --template git-worktree
daedalus-ctl widget edit branch --style led
daedalus-ctl widget show branch
daedalus-ctl widget template export git-worktree --file worktree-widget.toml
daedalus-ctl workspace export --file .daedalus-workspace.toml
daedalus-ctl workspace import --repo --dry-run --json
daedalus-ctl workspace import --repo --new /path/to/checkout
daedalus-ctl workspace update --dry-run --json
```

Use `widget preview --file worktree-widget.toml` to test a definition, and
`workspace configure --edit` to edit the complete setup in your terminal editor.
Both `widget create` and `widget edit` accept `--style badge|button|led`.
Use `--elements` with a JSON array to set the ordered row from the CLI. Use `[]` to
clear it. Counter and progress elements use the widget's source and field IDs, and
button elements use its action IDs. Set `max` to the value at full completion for a progress bar.

```sh
daedalus-ctl widget edit demo-runner --elements \
  '[{"kind":"status"},{"kind":"counter","source":"runner","field":"passed","label":"Passed"},{"kind":"button","action":"run-tests"}]'
```

#### Configure widgets from an agent

`widget show --effective` returns the instance's name, pin state, position, template,
workspace revision, and full definition, including settings inherited from a template.
`widget configure --patch` accepts a JSON object from a file or from stdin with `--patch -`.
Omitted keys keep their current values. Objects merge by key and arrays are replaced as a whole.
The patch can set `name`, `pinned`, one-based `order`, `template`, and any part of `definition`,
including sources, refresh policies, rules, actions, elements, and appearance.

```sh
daedalus-ctl widget show demo-runner --effective
daedalus-ctl widget configure demo-runner --patch - --dry-run --json <<'JSON'
{
  "definition": {
    "display": {
      "appearance": {
        "accent": "#818CF8",
        "width": 720,
        "density": "compact",
        "surface": "outline",
        "status": "light_and_text"
      }
    }
  }
}
JSON
```

Drop `--dry-run` to apply the same patch. Add `--create` to allow creating a missing widget,
or `--expect-revision REVISION` to reject changes made against an older workspace revision.
The daemon validates the preview without saving or running widget sources. A `null`
definition restores inheritance for a widget with a template. A `null` template detaches it.
Use `workspace import --file PATH --dry-run --json` to preview a full workspace configuration
that also includes layout and pane assignments.

### Workbench examples in this repository

The project's [Daedalus manifest](.daedalus.toml) defines a **Runner** for the workspace's
Cargo tests and a **Service** for a Python 3 demo server. The server listens on
`127.0.0.1:18765` and serves the [public example directory](examples/workbench/public/).
Open this checkout in Daedalus to use the pane commands.

Add the [Runner button](examples/workbench/runner-button.toml) and
[Service LED](examples/workbench/service-led.toml) with these commands from the checkout.

```sh
daedalus-ctl widget create demo-runner --dir . --file examples/workbench/runner-button.toml
daedalus-ctl widget create demo-service --dir . --file examples/workbench/service-led.toml
```

The Runner widget puts **Run tests** next to its status and test counts. The Service LED reports
when the daemon observes the demo port. To reuse either template in the desktop editor, open
**Settings → Custom widgets → Import / export** and choose **Import widget template**.
From the CLI, use `widget template import --file PATH` to add it to the library.

To start the demo server from the CLI in an existing workspace, get its UUID from
`daedalus-ctl workspace list` and pass it to `pane spawn`.

```sh
daedalus-ctl pane spawn WORKSPACE_UUID --role service -- \
  python3 -m http.server 18765 --bind 127.0.0.1 --directory examples/workbench/public
```

## Agent coordination

The agent bridge gives already-open agent panes a shared task board, inbox, and timeline.
The **Agents** button opens the native board, and a workspace with multiple open agent panes
shows it automatically. In its **Agents** tab, register panes and pick an orchestrator. Use
**Tasks** to approve or reject proposals. In **Dispatch settings**, choose approval or Auto-start.
The **Activity** tab shows recent messages and results. Auto-start queues tasks for participating
agents to claim when ready. You can reach these controls from **Settings → Agent dispatch**.

![Agent board showing a selected orchestrator, a proposal awaiting approval, and active work](docs/images/agent-coordination.png)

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
to put the task in the participant's queue or reject it with `agent reject TASK_UUID`. To queue
new dispatches immediately, set `agent approval-mode auto-start`. Set `agent approval-mode
require-approval` to switch back. Existing proposals remain pending until explicitly decided.

Give the coding agent its participant name and workspace ID so it can claim work from its
pane. `next` polls an empty inbox for the given number of seconds and returns a task with its ID,
goal, completion condition, and artifact references. A pending task stays queued while its recipient
has a claimed task. Any joined participant can message another participant directly.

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

## Terminal links, activity and image previews

Hover over an HTTP or HTTPS link to see its destination. Ctrl-click opens the destination in the
default browser on the computer running the UI. Use Cmd-click on macOS. This works for printed
URLs and labeled terminal hyperlinks (OSC 8), including output from WSL.

Agent tabs reflect activity reported by the terminal. A background notification marks the tab
unread until you return to it. In the UI’s `config.toml`, set `notification_ping = true` for
notification pings, or `reduced_motion = true` for a static activity indicator.

To inspect a project image, select its PNG path in terminal output and click **Preview image**
or press `Ctrl+Shift+I`.
The daemon reads the file from the workspace and sends a thumbnail up to 192 pixels on its
longest edge. Click the panel or repeat the shortcut to close it. The preview supports regular
PNG files up to 12 MiB and 4096 × 4096 pixels on Unix daemons, including Ubuntu in WSL.

![Selected health-report.png path beside a preview showing latency and checks passed](docs/images/image-preview.png)

## Keybindings (`daedalus-ui`)

| Shortcut | Action |
|----------|--------|
| `Alt+1` / `Alt+2` / `Alt+3` | Focus the agent, service or runner terminal. Repeat to cycle through terminals of the same role. |
| `Ctrl+Shift+H/J/K/L` | Directional focus across panes |
| `Ctrl+Shift+Z` | Toggle pane zoom |
| `Ctrl+Shift+B` | Toggle workspace sidebar |
| `Ctrl+Shift+G` | Toggle the agent board. Escape returns keyboard focus to the terminal. |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | Switch to the next / previous workspace |
| `Ctrl+Shift+S` | Edit workspace assignments |
| `Ctrl+Shift+U` | Open the Launch menu to start saved sessions or stop live terminals |
| `Ctrl+Shift+P` | Open/close Agent preset picker (`agy`, `claude`, `codex`, `shell`) |
| `Ctrl+Shift+X` | Close the focused terminal and stop its process. You can also click × on the selected terminal tab. |
| `Ctrl+Shift+W` | Open/close New Git Worktree modal |
| `Ctrl+K` (`Cmd+K` on macOS) | Search workbench commands. Type to filter, use ↑/↓ to choose, and press Enter to run. |
| `Ctrl+Shift+A` | Open workspace action palette |
| `Ctrl+Shift+N` | Open the new workspace form |
| `Ctrl+Shift+T` | Launch the saved setup test command in the current workspace. |
| `Ctrl+Shift+R` | Open a failed runner. Repeat to visit the next failing workspace. |
| `Ctrl+Shift+E` | Forward latest `Runner` failure trace to `Agent` (bracketed paste) |
| `Ctrl+Shift+C` / `Ctrl+Shift+V` | Copy selected terminal text or paste from the clipboard. |
| `Ctrl+C` / `Ctrl+V` (Windows) | Copy selected terminal text or paste from the clipboard. |
| `Ctrl+.` (Windows) | Send an interrupt to the focused terminal. |
| `Shift+Arrow` | Send a modified arrow key to the focused terminal. |
| `Shift` + drag | Select terminal text while the terminal program tracks mouse input. |
| `Ctrl+Shift+I` | Preview the selected workspace PNG path, or close its preview. |
| `Ctrl+Shift+F` | Search the focused pane. Enter advances, Shift+Enter goes back, and Esc closes search. The search bar also has previous and next controls and a match-case toggle (F4). |
| `Shift+PageUp` / `PageDown` / `End` | Scrollback navigation |

---

Click **Workspaces** to show or hide the sidebar at any window width. In narrow windows, the panes
stack vertically. For long workspace lists, scroll over the sidebar or use its page arrows.

On macOS, use Cmd for the workbench shortcuts shown with Ctrl+Shift. On Linux and Windows,
open the command palette and choose **Send Ctrl+K to terminal** when the focused shell or
terminal program needs that key.

Use the **+ Worktree** button to open a branch in its own workspace. If you request Compose
teardown when closing it and Docker fails, Daedalus stops the panes and keeps the workspace and
checkout so you can retry.

![New Git Worktree dialog with a branch name entered](docs/images/new-worktree.png)

Screen readers can select or close individual terminal tabs, edit workspace assignments, and
read connection status, dialog feedback and search context.
In **New Git Worktree**, type the branch name and activate **Create**
or **Cancel** with the pointer, keyboard, or an assistive tool. Create becomes available when a
branch name is present and the daemon is connected.

## CLI & External Status Hook (`daedalus-ctl` / `events.sock`)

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

# Or pipe 1-line NDJSON directly to $XDG_RUNTIME_DIR/daedalus/events.sock
printf '{"source":"cassandra","root_dir":"%s","level":"error","label":"retry 3/5"}\n' "$PWD" \
  | socat - UNIX-CONNECT:"${XDG_RUNTIME_DIR}/daedalus/events.sock"
```

---

### Typed workbench actions

Use `daedalus-ctl rpc list --version 2` to see the action catalog and its JSON schemas.
`daedalus-ctl rpc run --file request.json` accepts a v2 envelope from a file or standard
input. The [v2 action reference](docs/workbench/actions.md) lists requests and replies.
The [parity matrix](docs/workbench/action-inventory.tsv) tracks each action's verification.

This command inspects a workspace and its settings revision.

```sh
printf '{"request":{"action":"workspace.inspect","workspace_id":"%s"}}\n' "$WORKSPACE_ID" |
  daedalus-ctl rpc run
```

For a mutation, include a UUID in `request_id`. The daemon remembers workspace and terminal
mutation IDs until it restarts. If the connection ends before it acknowledges a change,
read the workspace and resume the event feed. Use the same request ID and payload if you need
to submit it again in the same daemon epoch. The reply includes the result, epoch, and cursor.

Use `daedalus-ctl workspace create NAME --dir PATH --provision` to start the default
terminals as part of workspace creation. The form without `--provision` leaves terminal
startup pending. Use `workspace.provision` to start pending roles in an existing workspace,
or `setup.launch_reviewed` to retry assignments from a saved setup baseline. The v1 catalog
is still available with `daedalus-ctl rpc list`, and plain v1 action objects remain accepted.

### Approve a client-local action

List connected windows and tabs with `client.sessions.list`. The list contains a session ID,
client type, and supported action IDs. The client’s connection diagnostics show its session ID.
Pass the chosen ID as `session_id` and a fresh
non-nil UUID as `request_id` to submit an operation.

```sh
printf '{"request":{"action":"client.sessions.list"}}\n' | daedalus-ctl rpc run
printf '{"session_id":"%s","request_id":"%s","request":{"action":"clipboard.read_text"}}\n' \
  "$SESSION_ID" "$REQUEST_ID" | daedalus-ctl rpc run
printf '{"request":{"action":"client.request.status","receipt":"%s"}}\n' "$RECEIPT" |
  daedalus-ctl rpc run
```

The person using the chosen window or tab sees the request, its attribution, and its
target. Clipboard reads and file opens return text to the requester after approval.
The immediate reply carries a private receipt in `result.value`. Use that receipt to
poll `client.request.status` without putting it in a URL. Retrying the same envelope
with the same requester credentials returns the original receipt during retention.
Keep the request ID private and use a new ID if the payload changes.

Unanswered requests expire after 60 seconds. Results are available for five minutes,
after which the retained receipt reports `expired` for up to five more minutes. If the client
disconnects after approval, the result is `indeterminate`. Check for any local effect
before submitting a fresh request for approval.

Clipboard text and workspace or widget-template TOML are limited to 256 KiB of UTF-8.
File open returns a basename and text. File save accepts a suggested TOML basename
and text. The browser opens a save picker where supported and otherwise reports that a
download started. Both clients can open HTTP or HTTPS links. Editor launch is available
on desktop for an existing regular file at an absolute path on the desktop host, with
optional positive line and column numbers. A column alone uses line 1. The desktop uses its
configured editor or platform opener. On Linux, native file dialogs use the desktop portal
or Zenity.

The same v2 envelopes work with the loopback HTTP action route. The event feed records
successful local actions with the action ID and daemon-resolved requester attribution.

### Local browser workbench

Start the daemon with `daedalusd --web-port 0` to enable the optional browser workbench on
`127.0.0.1`. Open the launch URL printed on startup. The launch credential grants access to
its workspace and terminal operations. Workspace directories and commands resolve on the
daemon host. Clipboard access and file selection use the browser's permissions.

Open an existing or recent workspace, start a reviewed setup, or choose a new or existing
worktree branch. The workbench shows individual launch outcomes so you can retry pending
assignments. Use **Find** to search terminal output and scrollback. **Take size control**
lets your browser set the PTY dimensions. Other viewers can continue reading the same grid.
Use **Commands** or **Ctrl/Cmd+K** to search for actions.

**Settings** manages launch assignments, layout, and widgets. **Sharing** previews a local
file or the daemon-host repository configuration before applying it. When a preview reports
conflicts, choose which values to keep and review the result before saving. **Agent Board**
shows participants, tasks, approvals, inboxes, and the timeline. Approval is required for
dispatch by default. Workspace activity and connection diagnostics show attribution and
state changes from the UI and command-line clients.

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
`daedalus-ctl rpc events --epoch EPOCH --after SEQUENCE`. To open the remote browser workbench,
start it on a fixed loopback port on the daemon host and use SSH local forwarding with the
same port on both ends.

## Sidebar status widgets

Register a provider and choose its sidebar rows in the workspace root's `.daedalus.toml`.
For example, this CI provider shows build and test results independently.

```toml
[[status_providers]]
id = "ci"
statuses = ["build", "test"]

[[sidebar_widgets]]
title = "Checks"
provider = "ci"
statuses = ["build", "test"]
```

Publish to a row using the provider ID and status key joined by a dot. Clearing a result returns
that row to **No report**. A plain external badge can still be published without a declaration.

```sh
daedalus-ctl status publish --source ci.build --dir . --level ok --label "Passed"
daedalus-ctl status publish --source ci.test --dir . --level error --label "2 failed"
daedalus-ctl status clear ci.test --dir .
```

## Run the daemon on another machine

The daemon runs where your projects live. It starts the coding agent, the development server and the
tests there, and the setup review checks and installs tools on that host. The UI and the CLI only
display and steer, so they can run on a different machine. Install the agent CLI, Git and your
project toolchain on the daemon host. The client needs only Daedalus.

Clients find the daemon through `--socket` or `DAEDALUS_SOCKET`, and send a token through
`--auth-token` or `DAEDALUS_AUTH_TOKEN`. When the socket points elsewhere, the UI does not start a
local daemon. Folder paths you enter belong to the daemon host, such as `/home/you/project`. The
folder the UI suggests is the home directory of the daemon host, not the working directory of the
client. Pass `--dir` to open the UI on a project there.

A daemon configured with a `tcp://host:port` RPC listener requires a nonblank token before it
opens the socket, including on loopback. Set `DAEDALUS_AUTH_TOKEN` or pass `--auth-token` to the
daemon and configure the same token on each client. Existing TCP deployments without a token
must set one before starting the upgraded daemon. Unix sockets and Windows named pipes can
still start with no token configured.

Direct TCP uses token authentication without encrypting the connection. Use
[SSH forwarding](#a-remote-host-over-ssh) when connecting over an untrusted network.

The daemon keeps the recent projects and each project's setup, so every client of that daemon
shares them. Set a project up from one machine and the other clients reopen it as it is.

### Keep the daemon running

A client with a local socket starts the daemon on demand. A remote client cannot, so run the daemon
as a systemd user service on the daemon host. Save this as
`~/.config/systemd/user/daedalusd.service`:

```ini
[Unit]
Description=Daedalus daemon

[Service]
EnvironmentFile=-%h/.config/daedalus/daemon.env
ExecStart=/usr/bin/daedalusd
Restart=on-failure

[Install]
WantedBy=default.target
```

Enable it, and let it start at boot without a login session:

```sh
systemctl --user daemon-reload
systemctl --user enable --now daedalusd
sudo loginctl enable-linger "$USER"
```

The optional `daemon.env` file holds settings such as `DAEDALUS_SOCKET` and `DAEDALUS_AUTH_TOKEN`.
Without it the daemon listens on `$XDG_RUNTIME_DIR/daedalus/daedalusd.sock`, which systemd sets to
`/run/user/<uid>`. Clients on the daemon host read the same variables, so give them the same values
or they start a second daemon on the default socket.

### Windows with projects in WSL

Install the Windows `.msi` on Windows and the `.deb` inside your WSL distribution. The daemon runs
in WSL and listens on localhost over TCP. A token is required because local Windows processes
can reach that port.

For a new WSL installation, create the settings file, then start the service from the previous
section. For an existing installation, keep your current settings and add the token if needed,
then run `systemctl --user restart daedalusd`.

```sh
mkdir -p ~/.config/daedalus
printf 'DAEDALUS_SOCKET=tcp://127.0.0.1:7777\nDAEDALUS_AUTH_TOKEN=%s\n' "$(openssl rand -hex 24)" \
  > ~/.config/daedalus/daemon.env
chmod 600 ~/.config/daedalus/daemon.env
```

In PowerShell on Windows, store the same two values for your account, then start **Daedalus** from
Start:

```powershell
setx DAEDALUS_SOCKET tcp://127.0.0.1:7777
setx DAEDALUS_AUTH_TOKEN "YOUR_TOKEN"
```

Replace `YOUR_TOKEN` with the token from `daemon.env`. `setx` applies to new processes. Open a
new terminal and run `daedalus-ctl ping` to verify the connection.
Windows reaches `127.0.0.1` inside WSL through localhost forwarding, which is on by default, and in
mirrored networking mode. The distribution must be running. With `vmIdleTimeout=-1` in
`.wslconfig` it stays up. Otherwise, open a WSL terminal first.

In the setup screen, type the WSL path of your project, such as `/home/you/project`. Ctrl-click
a web link to open it in your Windows browser. Select a project PNG path and press `Ctrl+Shift+I` to
preview it in the Windows workbench.

### A remote host over SSH

The UI and the CLI open an SSH tunnel themselves when the socket starts with `ssh://`. This needs
the OpenSSH client on your machine (built into Windows 10 and later) and key-based login: the
tunnel cannot ask for a password or confirm an unknown host key. Run `ssh devbox` once to accept the
key and check that no prompt appears. Start the daemon on the remote host as described in
[Keep the daemon running](#keep-the-daemon-running).

Point the client at the remote daemon's Unix socket. Replace `devbox` with your SSH alias or
`user@host` and `1000` with the remote user's UID (`id -u`):

```sh
daedalus-ui --socket ssh://devbox/run/user/1000/daedalus/daedalusd.sock --dir /home/you/project
daedalus-ctl --socket ssh://devbox/run/user/1000/daedalus/daedalusd.sock ping
```

The form is `ssh://[user@]host[:port][/remote/socket/path]`. If the remote daemon listens on TCP,
use `ssh://devbox?tcp=127.0.0.1:7777` instead. Without a socket path or `tcp=`, the tunnel targets
`127.0.0.1:7777` on the remote host. The SSH server must allow forwarding to a Unix socket
(`AllowStreamLocalForwarding`, on by default). A token is optional when forwarding to a remote
Unix socket. TCP forwarding requires a token because the remote daemon listens on TCP. Whenever
the daemon has a token configured, set the same `DAEDALUS_AUTH_TOKEN` on the client.

Agents, terminals and tests keep running on the remote host when you close the UI or lose the
connection. Reconnect with the same command. Terminal links open web URLs only, because file paths
belong to the remote host.

## Custom actions

Define actions in the workspace root's `.daedalus.toml`. For example, this action submits the
workspace test command to the runner pane.

```toml
[[actions]]
id = "test"
label = "Run workspace tests"
target = "runner"
command = "cargo test --workspace"
```

Open the action palette with **Ctrl+Shift+A** (**Cmd+Shift+A** on macOS), select an action, and
press Enter. From the CLI, use `daedalus-ctl action list --workspace <uuid>` or
`daedalus-ctl action run test --workspace <uuid>`. When connecting remotely, use the workspace UUID
reported by the remote daemon.

## Build from source

Use stable Rust with the 2024 edition. On Ubuntu, install
`pkg-config libxkbcommon-dev libwayland-dev libxcb1-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev`.
macOS builds use the Xcode command-line tools. Windows builds use the MSVC Rust toolchain and Visual
Studio C++ build tools.

```sh
cargo build --release --workspace --locked
```

Run the binaries from `target/release`. The default terminal backend is implemented in Rust.
To build the daemon with the native Ghostty terminal engine, install libghostty-vt from revision
`df28358dd4a228749a237ed031de2f8dde163d99`. Set `GHOSTTY_VT_DIR` to the installation prefix
or make `libghostty-vt.pc` available to pkg-config. Run
`cargo build --release --locked -p daedalusd --features ghostty-vt` and ensure the system loader
can find the shared library when starting the daemon. The native CI workflow builds the pinned
library and exercises both backends with terminal transcripts.

## Development

Run `scripts/screenshots.sh --showcase` on Linux to capture the full workbench and
the individual Settings and agent views. Run `scripts/screenshots.sh` for the five
Linux walkthroughs.
The scripts use Xvfb, xauth, xdotool, ImageMagick, Python 3, Git, and a working Mesa software
renderer on a private display. The showcase also uses xwininfo, curl, and jq.

On Linux, run `node scripts/tests/workbench_browser.cjs` after building the debug binaries.
The smoke test uses Playwright with Chromium and starts a temporary daemon. Set
`DAEDALUS_TEST_BIN_DIR` for a custom Cargo target directory,
`DAEDALUS_PLAYWRIGHT_MODULE` for a Playwright installation outside Node's search path, and
`DAEDALUS_CHROMIUM` for an alternate Chromium executable.

CI checks the default Rust backend on Linux, macOS and Windows. From a checkout, run:

```sh
git config core.hooksPath .githooks
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --locked --no-deps
cargo build --workspace --locked
```

Dependabot checks Cargo and GitHub Actions weekly. Run `cargo update --dry-run` to inspect
compatible lockfile updates. To run that same advisory check before each commit in this
checkout, enable the repository hook and set:

```sh
git config --local daedalus.checkDependencyUpdates true
```

The opt-in check contacts the registry and reports available updates. It leaves your lockfile
and commit untouched, including when the registry is unavailable.

Linux CI also checks Markdown structure and local links, Python lint and formatting, packaging
scripts, workflow definitions and the RustSec advisory database. To run the same checks, install
ShellCheck, then run:

```sh
python3 -m venv /tmp/daedalus-quality
. /tmp/daedalus-quality/bin/activate
pip install -r scripts/quality-tools.txt
scripts/check-sources.sh
cargo install cargo-audit --version 0.23.0 --locked
python3 scripts/check_audit.py
```

The audit fails on vulnerabilities, yanked dependencies and new advisory warnings. Five transitive
warnings from font rendering and Linux accessibility are printed on every run. Their exact versions
and advisory IDs are recorded in `scripts/check_audit.py` and need review at each version change.

To measure workspace coverage and test whether the suite detects mutations in framing, terminal
erasure, and workbench state, run on Linux:

```sh
rustup toolchain install 1.94.1 --profile minimal --component llvm-tools-preview
cargo install cargo-llvm-cov --version 0.9.2 --locked
cargo install cargo-mutants --version 27.1.0 --locked
RUSTUP_TOOLCHAIN=1.94.1 scripts/check-test-quality.sh
```

The workspace coverage floors are 92.9% for lines, 92.5% for functions, and 92.4% for regions. The
named launch, pointer, and terminal interaction modules each have an 85% line floor. The Linux gate
also runs clipboard and native desktop tests in Xvfb with Xauth, Mesa Vulkan, the system Python Xlib
package, and AT-SPI (`at-spi2-core`) on a private D-Bus session, so the accessibility tree is
covered. Set `DAEDALUS_TEST_PYTHON` to use a different Python interpreter with Xlib installed. The
mutation gate fails on surviving or timed-out mutations. Mutation results are written under
`target/quality/`. Native Ghostty checks require the external Ghostty C library and headers.

Release Please synchronizes the release PR lockfile and verifies that GitHub attaches the
required `check` and `title` checks to the synchronized PR head. To trigger those checks
automatically, install a GitHub App on this repository with Contents and Pull requests write
permissions. Set the `RELEASE_APP_ID` repository variable and the
`RELEASE_APP_PRIVATE_KEY` repository secret. With the built-in workflow token, GitHub may ask
a maintainer to approve workflow runs from the release PR page.

See [runtime decisions](docs/runtime-decisions.md) for transport, persistence, and cache behavior.

## License

MIT
