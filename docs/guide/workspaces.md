# Workspaces and terminals

A workspace groups terminals and settings for a project directory. The daemon keeps the
processes running as you switch workspaces or close a client.

## Save launch presets

Choose **+ Workspace** to enter a name and a project folder on the daemon host. Select
**Create only** to save the workspace without starting any terminals. If the daemon refuses
the folder, the form keeps your entries and selects the folder for correction.
The workspace rail groups linked worktrees by repository. When the rail fills, scroll over it or
drag its scrollbar to reach the lower entries. **Workspace details** shows the selected workspace’s
folder, Git state, detected tools, and reported checks. Daedalus recognizes
Compose, Cargo, npm, Composer, Python, and Make, and preserves the commands you set in
`.daedalus.toml`.

![Desktop workspace rail with Workspace details and Recent actions expanded](../screenshots/workspace-sidebar.png)

In **Workspace settings → Launch presets**, add a named agent or command. You could save a
Codex agent named “Reviewer” and a Runner named “Unit tests”. For the Runner, enter `cargo` as
the executable and `test` as its first argument. Each argument has its own field, so a value
containing spaces stays a single argument. Scroll through the fields or use **Tab** to move to
the next argument. Scroll the preset list or use **Previous** and **Next** to select a preset.
For a shorter list around the current preset, choose **Show fewer**. **Show all** restores
the full list.
**Save** records the presets on the daemon so its clients share them. With an older daemon that
lacks project setup support, Daedalus saves them in the client’s local configuration.
**Save & launch** starts the presets marked **Launch after saving**, or the open preset if none
are marked.

![Launch presets in Workspace settings with the navigation sidebar visible](../screenshots/workspace-settings.png)

Open **Launch** in the workspace rail to find session controls, saved runners, project actions,
and workspace settings. Choose **Launch or stop sessions** to launch a preset, stop a live
terminal, or inspect a Runner failure. Stopping a session asks for confirmation.
Saved launches show their preset names on the terminal tabs in both clients. A running
terminal keeps the name it launched with when you edit the preset or reconnect a client.
Switching workspaces restores your selected terminal.

Choose **Run saved tests** in Launch or in the command palette to start a saved Runner.
If the workspace has more than one, **Saved runners** lists the presets by name. Use Up or Down
to choose one and press Enter to start it.

## Browse workspace files

Focus a terminal. On desktop, open the command palette with **Ctrl+K** (**Cmd+K** on macOS)
and choose **Files**. In the browser, choose **Files** in the terminal toolbar.
The drawer opens at the terminal’s directory on the connected daemon. If that directory
is unavailable or outside the workspace, browsing starts at the workspace root.

Open a folder to list its contents or select a text file to preview it. On desktop, use
the arrow keys and **Enter** to navigate. Folders show up to 200 entries per page.
Use the page controls for more entries. To return to the terminal’s directory,
choose **Follow focused pane** on desktop or **Follow pane** in the browser.
Press **Esc** to close the drawer. Services and Runner keep their current terminals.

Files requires a Unix daemon, including when connecting over SSH from Windows.
Previews are read-only and show up to 256 KiB of text. Binary files have no text preview.
Symbolic links and special files cannot be opened. Names that aren't valid UTF-8 are
omitted. Check for sensitive content before sharing your screen.

### Review Git changes

Focus a terminal in a Git checkout inside the workspace. Open **Files** and select
**Changes**, or choose **Changes** directly from the desktop command palette.
Check the branch and repository before reviewing a path.
A file with both staged and unstaged edits has a separate entry for each. Select a
staged entry to compare it with the last commit, or an unstaged entry to compare
the working copy with the index. Untracked files show their current contents.
Resolve conflicts before previewing affected files. Unstaged symlinks and
submodules have no preview.

The browser highlights added and removed lines in short diffs. The `+` and
`-` markers stay in the text when you copy it. Long diffs and untracked
files appear as plain text.

![Browser Changes drawer with the unstaged diff for service.py on feature/healthcheck](../screenshots/browser-changes.png)

After editing or staging files, choose **Refresh Changes** on desktop or
**Refresh** in the browser. Changes checks the revision
when you select a path. Edits made while Git generates the preview can still
appear in it. Refresh and reselect the path if another process is editing it.
Reviewing a diff leaves the index and working copy untouched.

Diff previews show up to 256 KiB. Changes requires UTF-8 paths and a known terminal
directory. To keep review bounded, it declines lists above 10,000 paths, Git status
or line counts above 1 MiB per command, or more than 128 MiB of changed working
files to check for edits.

### Commit everything you reviewed

Use **Commit all** only in a checkout you trust. Git runs the repository’s hooks
and configured signing tools on the daemon host. Review all listed paths, including
deletions and untracked files. A partially staged file contributes its entire
working copy. Ignored untracked files stay out.

- **Desktop:** In **Changes**, choose **Commit all…**, enter a message and select
  **Review included files**. Check the list before choosing **Confirm commit all**.
- **Browser:** In **Changes**, choose **Review commit…**. Check the branch and
  paths, enter a message and select **Commit all**.

This creates a local commit on the displayed branch and never pushes. To commit
only selected paths or staged lines, use Git directly.

For a local desktop commit, run the Unix daemon with a distinct `DAEDALUS_HUMAN_TOKEN` and give
the desktop the same value as its `DAEDALUS_AUTH_TOKEN`. Use a local Unix socket.
Shared and automation credentials cannot commit. In the browser, open the daemon’s
local launch URL with its launch token. A deliberately forwarded loopback port or
Unix socket can appear local to the daemon. Keep these endpoints and credentials
private and avoid forwarding them when using Commit all.

Use Git directly for detached HEAD, sparse checkouts, conflicts, operations in
progress or files whose staged bytes differ from the reviewed content. A rejected
hook leaves your previous staging intact, though hooks can edit working files.
After a timeout or lost connection, check `git log -1` and `git status` before
reviewing again. Neither interface automatically retries the commit.

### Commit on an SSH machine

Connect the desktop over SSH as the authenticated human owner. On the Unix
host, enable commits for that server in the private file named by appending
`.commits.json` to the state file path. For example, use
`{"enabled":true,"machine":"build-1"}`. Independently grant read access to
the checkout in the corresponding `.files.json` with the same machine ID.
Keep both files owner-only (mode `0600`). Reconnect after enabling access.

1. Focus a terminal in the target checkout. Open **Changes**, choose
   **Commit all…**, enter the message and select **Review machine commit**.
2. Check both the saved host label and the daemon’s machine ID. Verify the
   checkout, branch, revision, message and every staged, unstaged and
   untracked section. Quoted lines show escapes for tabs, line endings and
   non-ASCII characters. The desktop refuses incomplete reviews and reviews
   over 16 KiB or 500 lines after escaping. Use Git on the host for larger changes.
3. Choose **Cancel** or scroll to **Confirm machine commit** within 60 seconds
   of requesting the review. Switching machines or closing the panel cancels
   an unconfirmed review. Confirmation creates one commit on that machine.
   It never pushes or changes your client checkout.

If the connection drops or Git times out during a branch update, refresh
**Changes** and check `git status`, `git log -1` and Git lock files on the
host before retrying. The daemon leaves locks in place when ownership is
uncertain. It never retries the commit automatically.

## Workspace settings and preferences

Choose the section based on who should see the change.

| What you want to change | Where to go | Who sees it |
| --- | --- | --- |
| Name and preferred layout | **This workspace → Workspace** | Everyone using this workspace |
| Which presets appear in the side panels | [**This workspace → Workspace**](#choose-what-runs-in-each-side-panel) | Everyone using this workspace |
| Theme and terminal text size | [**This client → Preferences**](#client-preferences-and-diagnostics) | This desktop or browser only |

Under **Workspace settings → This workspace**, open **Workspace** to rename the workspace,
set its preferred terminal layout, or adjust the Agent column width. Choose **Save** to share
those settings through the daemon. Open **Workspace status** in the same group to publish status.
The **Focus terminal** and **Split terminals** toolbar controls switch layouts while
you work. Each pane footer shows how many columns and rows fit at the current font size.

### Choose what runs in each side panel

Split view starts with an Agent on the left, a Service at the upper right and a Runner
at the lower right. You can put any saved launch preset in either side panel.

For example, to work with three agents side by side, keep your lead agent open and save
two more Agent presets named “Reviewer” and “Tester”. In **Workspace settings → Workspace**,
choose **Reviewer** for the upper panel and **Tester** for the lower panel. Select **Save**,
then open **Launch or stop sessions** to start either preset if needed. Choose
**Split terminals** to see all three.

Saving a panel choice neither starts nor stops a process. Select a terminal tab to reach
a session outside the current layout. A preset keeps its role wherever it appears. For
example, Tester is still an Agent and can join the Board. To see test failures in the lower
panel again, restore its Runner default and save. You can keep Tester running and choose it
as the recipient when you forward a failure.

Each panel follows a preset by its saved ID. Renaming a preset keeps the link. If you delete
it, select another preset or restore that panel's default.

### Client preferences and diagnostics

Under **This client**, open **Preferences** to change the theme, terminal font size, or
default agent for new workspaces on this client. Use **Open workspace details by default** and
**Open recent actions by default** to choose which sections start expanded in the rail.

![Desktop Preferences for theme, default agent, font size and sidebar sections](../screenshots/workspace-preferences.png)

Open **Diagnostics** under **This client** for daemon health, the last successful refresh,
and recent workspace actions with their actors. **Copy diagnostics** copies the current report.

![Desktop Diagnostics with session origin, daemon version, and recent activity](../screenshots/desktop-diagnostics.png)

## Recover terminals after a restart

After a daemon restart, Daedalus opens fresh shells in their saved positions
and last recorded directories. This applies to recognized default shells in
active workspaces. On Linux and macOS, the daemon checks the shell process
for directory changes. On Windows or if verification fails, it keeps the last
verified directory, usually the launch directory. Terminal output cannot change
the directory used for automatic recovery. A crash can leave a recent change unsaved.
Shell startup files run as usual. Daedalus does not replay terminal input,
restart previous commands or resume agents automatically. Rules linked to an
automatically restored shell are disabled. Review them before enabling them again.

For the remaining terminals, open **Recovery** from Launch on desktop or
Workspace actions in the browser. Older entries without a known launch type
and entries with missing directories stay available for manual recovery.
Inspect the saved directory and any recorded output before deciding. Opening a
terminal consumes its saved entry. Recorded output remains available in **Recovery**
under **Previous output**, above the **Terminal restarted** divider.

- **Open fresh shell** asks you to confirm the terminal and directory, even with
  recording off. The new shell keeps the original role.
  Previously running commands, services and agents stay stopped. A missing directory
  must be restored before opening the shell. Refresh the list after restoring it.
- **Review task** lists the saved terminals in a task, including parked terminals
  and unavailable directories. Choose **Open task shells** to start a fresh shell
  for each listed terminal. This keeps the task layout and parking and leaves
  services and agents stopped. To run a task again, review and start it separately.
  Check the result beside each terminal ID. If another window already opened one
  terminal, the others can still open. Daedalus never retries the group automatically.
  If a folder is missing, restore it, refresh and review the task again. Only the
  remaining entries appear for retry.
- **Resume** appears for a recognized agent session. Check the provider and session ID
  and confirm that conversation, even with recording off. Daedalus recognizes
  direct launches with a specific UUID, such as `codex resume <uuid>`,
  `claude --session-id <uuid>`, `claude --resume <uuid>` or `agy --conversation <uuid>`.
  On Linux, launch `pi --offline --no-extensions --session <uuid>` with
  the full lowercase UUID of an existing local session. Recovery requires
  a unique matching v3 session header in the default project directory
  under `~/.pi/agent/sessions`. If the file changes identity, the directory
  has more than 256 entries or discovery fails, select the session manually.
  Pi's offline flag does not isolate a process from the network.
  On Linux, an explicit `opencode --pure --session <id>` can reopen a session
  with the full supported `ses_` identifier. This preserves pure mode.
  The provider must still have that conversation. A fresh shell is available
  without resuming an agent.
- **Discard** removes that saved entry and its history. Closing a live terminal or
  deliberately stopping the workspace also removes the corresponding recovery entries.

Session offers expire after 30 days. Daedalus checks the saved session, workspace,
pane, directory, local account, host and provider profile location again before
launch. The original executable must still match the one on the launch
path. For Codex, Claude Code, OpenCode and Pi the daemon compares metadata
of the local sign-in file when present. A token refresh can invalidate the
offer. A sign-in change stored only in a system keychain can go undetected.
For Codex and Claude Code, recognized command-line overrides for the
profile, account, directory or remote session leave only a fresh shell available.
Older entries without this binding still offer a fresh shell. Check the
signed-in provider account yourself if you changed accounts within the same
profile. Daedalus does not read provider credentials.

### Agent support

| Direct command | Prompt detection | Managed session hook | Confirmed resume |
| --- | --- | --- | --- |
| `codex`, `claude` | Provider rules | SessionStart | Explicit or reported UUID |
| `agy` | Provider rules | None | Explicit conversation UUID |
| `opencode` | Shared patterns | None | Explicit pure-mode session on Linux |
| `pi` | Shared patterns | None | Explicit offline session without extensions on Linux |
| `omp`, `cursor-agent`, `grok`, `copilot`, `devin`, `droid`, `kimi` | Shared patterns | None | Fresh shell only |
| `qoder`, `qwen`, `letta`, `kilo`, `hermes`, `mastracode` | Shared patterns | None | Fresh shell only |

For a command with shared patterns, use `daedalusd --explain-provider` with
the executable and arguments, then add specific prompts in `providers.toml`.
For a provider without a managed session hook, start it yourself in an Agent
pane. Use its own history picker after a fresh start and check the folder and
account before continuing. A recognized executable never grants access to a session.

### Connect ordinary agent launches

On Linux or macOS keep [the hook manager][hook-manager] and
[the reporting script][session-report] together in a trusted, permanent directory.
Run the following there using your daemon’s actual events socket. For Claude Code
use `claude` and `"$HOME/.claude/settings.json"` in place of the Codex arguments.

```sh
settings="$HOME/.codex/hooks.json"
socket="$XDG_RUNTIME_DIR/daedalus/events.sock"
python3 -I provider_hooks.py install codex --settings "$settings" --socket "$socket"
python3 -I provider_hooks.py status codex --settings "$settings" --socket "$socket"
```

On Windows, run the manager from the same directory in PowerShell. Substitute
your daemon’s events pipe for the example and use a stable Python installation.

```powershell
$settings = Join-Path $HOME '.codex/hooks.json'
$pipe = '\\.\pipe\daedalus-Alice-events'
python -I provider_hooks.py install codex --settings $settings --socket $pipe
python -I provider_hooks.py status codex --settings $settings --socket $pipe
```

Replace `status` with `remove` to uninstall. Use the same interpreter, script
location and socket. The manager checks for its exact SessionStart entry, keeps
other hooks and refuses ambiguous JSON or symlinks. Status checks configuration
only. Complete any hook approval in the provider and start a new Agent pane.
To switch endpoints, run `update` with the new `--socket` and the same settings
file. Remove the old entry before moving the scripts or interpreter.

Agy supports a direct local launch with a UUID and a single conversation selector
(`--conversation`, `--resume` or `-r`). Plain Agy, latest-session shortcuts,
remote projects, extra arguments and shell presets provide no verified Agy ID.
They offer a fresh shell. Daedalus never infers an ID from screen output.

#### Manual hook setup

To make **Resume** available after launching plain `codex` or `claude`, configure
a **SessionStart** command hook in [Codex](https://developers.openai.com/codex/hooks/)
or [Claude Code](https://code.claude.com/docs/en/hooks). Use a trusted copy of
[the reporting script][session-report] and the daemon’s
local events socket. For example, merge this into the provider’s hook settings
on Linux, substituting your absolute paths. For Claude Code change `codex` to
`claude`. On Windows use the daemon’s local events named pipe.

```json
{
  "hooks": {
    "SessionStart": [{
      "matcher": "startup|resume",
      "hooks": [{
        "type": "command",
        "command": "python3 -I /opt/daedalus/report-agent-session.py codex /run/user/1000/daedalus/events.sock"
      }]
    }]
  }
}
```

Launch the executable directly in an Agent pane. The script forwards the
provider’s session UUID with the pane and workspace IDs and a one-use launch
token. Keep that token private. Processes inside the agent pane can inherit
it. Daedalus accepts the first matching report while the pane is live.
Wrappers, missing reports and non-UUID identifiers leave only a fresh shell
available. Session references work independently of output recording.

After restarting the daemon, open **Recovery**, check the provider, session ID and
folder, then select **Resume** and confirm. The supported commands are
`codex resume <uuid>`, `claude --resume <uuid>`, `agy --conversation <uuid>` and
the Linux OpenCode or Pi forms above. If the provider exits with an error,
refresh to open a fresh shell.

### Restore an earlier layout

The daemon keeps the 12 most recent distinct layouts next to its state file.
On Linux, look in `$XDG_STATE_HOME/daedalus/state.json.layouts` or
`~/.local/state/daedalus/state.json.layouts`. If you set `DAEDALUS_STATE_FILE`,
append `.layouts` to that filename. The highest numbered JSON file is the newest.
These files contain workspace and task layout, names, roles, IDs and directories.
They omit commands, conversation references and terminal output, even with recording on.

1. Stop the daemon. Make a private copy of the current state file if you want
   to keep its recovery entries or recorded output.
2. Inspect the numbered files and choose the arrangement you want. In the
   layouts directory, write just its number to `restore-next`. For example,
   run `echo 7 > restore-next` to select `7.json`.
3. Start the daemon and open **Recovery**. This replaces the workspace list
   and recovery entries. Recording starts off and every restored workspace
   uses manual launch, even if it has no saved terminals. Open fresh shells
   individually. No commands or agents restart automatically.

A failed state load blocks normal saves. The daemon log shows the recovery
directory. With an explicit selection the daemon first preserves a corrupt
or unsupported state file as `preserved-<uuid>` in that directory. Treat this
copy as sensitive. It can contain recorded output and stays until you delete it.
If the selection is invalid or preservation fails, the current file stays intact.
Stop the daemon and correct or remove `restore-next` before restarting.
If saving the replacement fails, the daemon keeps your selection for the
next start. Fix the write problem before retrying.

### Save terminal output

History recording is off by default. Enable it in **Recovery** for each workspace where you
want to keep output. Terminal output can contain secrets. Anyone with access to the
daemon's state files may be able to read it.

The daemon saves recent rendered text about every 2 seconds and on normal shutdown.
It keeps up to 256 rows and 16 KiB per terminal, with a 256 KiB limit across workspaces.
After a crash the latest output or directory change may be missing.
Saved history is read-only. Opening a shell or agent never sends the saved text to it.
After reopening, the previous preview stays in daemon memory until the next
restart or terminal close. New output displaces the oldest preview rows
within the same limits. Only the new terminal’s output is saved for the next restart.

**Clear history** removes saved output and stops recording already-open terminals until
they are relaunched. Turn recording off to remove saved output and stop recording future
terminals too. Neither action clears the scrollback of a running terminal.

## Follow terminal activity in titles

Open **Tasks ▾** on desktop or **Organize** in the browser. Choose
**Set workspace title** or **Rename task**, leave the field empty and save.
The title follows the first working terminal in workspace order. A task considers
only its members. The title shows the session name or role, the current folder
when it differs from the workspace root, and **Running**. When work stops, the
saved workspace or task name returns. The rail also keeps the original workspace
name visible. Titles use pane metadata and never read terminal output.

Enter a title to keep it fixed. Workspace titles and the choice to follow activity
are saved on this device across restarts. A task rename is shared and a new name
takes precedence over a previous automatic title. Existing names stay in place
until you opt in.

Unnamed terminal tabs also show the folder during work. **Rename terminal**
overrides this label. Save an empty name to return to the launch preset name
or the automatic label.

## Move a running shell to another workspace

Select an independent shell and open **Tasks ▾** on desktop or **Organize** in the browser.
Choose **Move shell to workspace** and a running workspace on the same machine. The shell
arrives in **Workspace** with its name, working directory, scrollback and process intact.
Its environment still contains the original launch settings, including the workspace ID.
Open a new shell in the destination if you need that workspace’s environment.

For a specific destination, choose a split beside a terminal in a task, a new task tab
or a new workspace. Choose the neighbor and direction for a split. The percentage controls
the left or top pane, regardless of which pane you moved. A new workspace starts
with the same project root and a task named after the workspace.

The original workspace can stay open with no terminals. A split closes around the
remaining terminals. Saved restart information follows the shell. If either workspace has
recording disabled, the move clears saved output and excludes this shell from recording
until you relaunch it. Default terminals, assignments, connected
team members and terminals used by active automation stay in their workspace. If another
viewer changes either layout, reopen the controls to review the move.

## Organize terminals by task

Use task tabs to separate work in the same project. For example, put a test
runner in **Build** and a shell for inspecting diffs in **Review**.

- **Desktop:** Choose **Tasks ▾ → New task** and name it **Build**. The new tab
  starts empty. Return to **Workspace**, focus your runner and choose **Tasks ▾**
  again. Select **Move** with the runner’s name and **Build** as the destination.
- **Browser:** Choose **Organize**, select the runner, enter **Build** in
  **New task name** and choose **Create task**. This moves the selected terminal
  into the new task. For an existing task, select the destination and choose **Move**.

Repeat with the shell for **Review**. Search by task name, terminal name, label or
pane ID to find a terminal. Use **Peek** to check its output before moving it.

![Browser Organize terminals dialog with a read-only preview of test results from Checks](../screenshots/browser-organize.png)

To start a shell in a running terminal’s directory, focus that terminal.
On desktop, choose **Tasks ▾ → New shell · inherit directory**. In the browser,
choose **Shell**, keep **Agent** and **Default shell** selected and leave the
directory blank. If the daemon cannot find that directory, choose an absolute
path on the daemon host. With no sibling, a new shell starts in the workspace
directory. Saved presets keep their own launch settings.

In a split task, the new shell starts with the rows and columns that fit its new
pane. The viewer that opened it controls its size. Opening the same task in a larger
browser window leaves the shell size unchanged. Choose **Take control of size** in
that window to resize the shell to fit it.

- Split a task side by side or stack the panes. Resize the leading pane between 15% and
  85% and swap terminals to change their order. Use tabs to reach additional terminals.
- **Peek** shows a read-only preview. Park a running terminal to hide it, then restore
  it to its task. Parking leaves the process running and consuming resources. Close
  the terminal separately to stop it.
- Task membership, names, order, splits and parking are shared. Focus and zoom belong
  to each viewer. If someone edits the layout while you are arranging it, refresh and
  repeat your change against the latest layout.
- After a daemon restart, use **Recovery** for terminals that did not reopen automatically.
  Parking does not keep processes alive across a restart.

### Temporarily change your own view

In **Tasks ▾** on desktop or **Organize** in the browser, choose another terminal
and **Show temporarily in focused pane**. Keyboard input goes to that terminal.
Choose **Return to original terminal** to restore the previous pane. If the
original terminal closed, select a remaining terminal to continue.

Choose **Hide current tab until agent attention** to put aside a task containing
an agent or an agent terminal in **Workspace**. The tab returns on the next
attention event from one of its agents. You can also show it early from
**Tasks ▾** or use **Keep in tab** on a terminal marked **Hidden here** in
**Organize**. Other viewers keep their tabs and the saved layout and parking
stay unchanged.

### Label terminals and keep finished records

On desktop open **Tasks ▾** and choose **Labels and finished terminals**. In the
browser open **Organize**. Select a terminal and replace its labels with up to eight
comma-separated names of 1–40 characters each. Save an empty list to clear them.
Search by label to find a terminal even when parked.

When a terminal exits, the daemon remembers its ID, role, exit code if available,
custom alias and labels. It keeps up to 64 records per workspace across restarts.
**Keep** protects a record from eviction, up to 32 protected records. **Release**
makes it eligible again. The oldest eligible record expires first. **Remove record**
forgets it immediately. These actions leave panes, recovery offers and processes
alone. A finished record cannot start a terminal. Records contain no output,
commands, environment or working directory. Labels and aliases are shared, so
leave private information out of them.

For typed access, read `terminal.records`. Send its revision, workspace ID and
pane ID to `terminal.save_records`. Choose one edit per request. Set `remove` to
false with either a `labels` array or a `kept` boolean, or send `remove: true`
alone with the identifying fields. Refresh before retrying a stale revision.

### Share a terminal address

On desktop open **Tasks**, choose **Peek** for a running terminal and select
**Copy terminal address**. In the browser select the terminal in **Organize
terminals** and choose **Copy terminal address**. When the address appears in
terminal output, click it in the browser or Ctrl-click it on desktop (Command-click
on macOS) to see a read-only Peek.

The address contains the daemon epoch, workspace ID and pane ID. It works only
in that workspace on the already connected daemon. Renaming a terminal leaves
the address valid. Closing the terminal or restarting the daemon expires it.
Opening an address never connects to another host or sends terminal input.

### Reorder task tabs and workspaces

Drag a task tab onto another tab in the same workspace to take its position.
The **Workspace** tab stays first. If a task is out of view, select it from
**Tasks ▾** on desktop or the **All task tabs** list in the browser. Move it
with Alt+Shift+Left or Alt+Shift+Right. On desktop the shortcut moves the
selected task. In the browser, focus the tab first. Reopen the workspace to
see the saved order. Other viewers see the new order and keep their own focus.

Drag a workspace row onto another row in the same repository group, or use
Alt+Shift+Up and Alt+Shift+Down. On desktop this moves the active workspace.
In the browser, focus the row first. This order lasts for your desktop or
browser session and leaves other viewers’ sidebars unchanged.

### Stack two terminals on the right

1. Move three terminals into one task and arrange them side by side. Focus the middle terminal.
2. On desktop, open **Tasks ▾** and choose **Split below** with the third terminal’s name.
   In the browser, open **Organize**, select the third terminal and choose **Split below**.
   The first terminal stays on the left. The other two share the right side.
3. To divide a pane side by side, focus it and use **Split right** with another terminal
   from the same task. Parking a terminal temporarily gives its space to its sibling.
4. Reconnect and select the task to see the same layout. After a daemon restart, review
   any remaining terminals together in **Recovery**. Use **Flatten task splits** on desktop
   or **Flatten** in the browser to return to a single row or column.

Existing tasks keep their original layout until you make a nested split. Older clients
show a flat view and cannot change the arrangement of a nested task. Desktop shows
up to three terminals at once. Select another terminal tab to bring it into view.

### Navigate and resize task panes

In the three-pane layout above, focus the left pane and move right. Focus moves
to the pane sharing more of the edge. A tie goes to the first pane in layout
order. At an outer edge, focus stays put. Swap exchanges the two terminals and
keeps focus on the same terminal. Other viewers see the new arrangement and keep
their own focus.

- On desktop, press Ctrl+Shift+H, J, K or L for left, down, up or right.
  Use Cmd in place of Ctrl on macOS. Add Alt (Option on macOS) to swap.
  To change the letters, set `left`, `down`, `up`, `right` or their
  `swap_left`, `swap_down`, `swap_up`, `swap_right` counterparts under
  `[personalization.keys]` and reload the desktop configuration.
- In the browser, open terminal preferences and assign letters to the **Focus**
  and **Swap** directions. Press Ctrl+Shift or Cmd+Shift with the configured letter.
- Drag a divider to give the first side 15% to 85% of that split. Release to
  save once or press Escape during the drag to cancel. You can also focus a
  divider (F6 on desktop, Tab in the browser) and use the arrow keys along its
  axis. Home and End go to the limits. On desktop, press Shift+F6 to move
  back through dividers or Esc to leave the divider.
- If someone changes the layout during a drag, let the view refresh and drag
  again. The earlier drag cannot overwrite their change.

### Paste a screenshot

In the browser, **Send with Enter** submits one line of up to 4096 characters.
If you paste several lines or exceed the limit, the draft stays open for editing.
Choose **Paste clipboard text** to paste several lines into the terminal.

Copy a screenshot, focus the terminal and paste. The desktop app converts clipboard
images to PNG. In the browser, use Ctrl+V or Command+V for a PNG. The **Paste clipboard text**
menu action only sends text. You can also choose **Paste PNG path…**
on desktop or **Paste image** in the browser to select a file. The PNG limit is 1 MiB.
Check the host, workspace and terminal before confirming. If the destination
changes, paste again to review the new target. The daemon validates the PNG,
saves it on its own machine and pastes the file path without pressing Enter.
Review the input before submitting it.
If you disconnect after confirming, check the terminal before trying again. A fully
received upload can finish even if you missed the reply.

The file remains in `terminal-images` next to the daemon state file until you remove it.
On a remote connection this sends the image to the remote machine. Check screenshots for
sensitive information first. Clearing terminal history leaves these files in place.

### Personalize the desktop terminal

Save the desktop client's `config.toml`. The client checks for changes every five seconds
while the Machines picker is closed. Choose **Reload personalization from config.toml**
in the action palette to apply changes immediately. Invalid edits keep the previous
settings. Remove the entries and save to reset them. The browser has separate local preferences.

```toml
font_family = "JetBrains Mono"
font_size = 14.0

[personalization]
line_height = 1.15
cell_width = 1.05
scroll_speed = 1.5
sound = "alert"
palette = [
  "#161821", "#e27878", "#b4be82", "#e2a478",
  "#84a0c6", "#a093c7", "#89b8c2", "#c6c8d1",
  "#6b7089", "#e98989", "#c0ca8e", "#e9b189",
  "#91acd1", "#ada0d3", "#95c4ce", "#d2d4de"
]

[personalization.keys]
zoom = "F"
find = "Z"

[personalization.layouts.split]
font_family = "Cascadia Mono"
font_size = 12.0
cell_width = 0.95

[personalization.bindings]
"i 1" = "workspace:1"
"i t" = "terminal:2"
"i d" = "workspace_details"
m = "recent_actions"
```

If a shortcut or layout override makes the desktop hard to use, open **Settings**
with the mouse. In **Preferences**, choose **Reset keys and layouts**. Check
the shortcuts and layout names before confirming. The desktop backs up the
local configuration and removes the keys, bindings and layout overrides shown
above. Running terminals, panel commands and host profiles stay in place.

Choose **Restore backup** to restore the original configuration. Restore
stops if the file changed after the reset. If the original bindings were
invalid, correct them in the file before reloading. The backup contains the
full local profile, so keep it private.

Choose an installed font family or leave the name out for the default monospace font.
A missing font falls back to monospace. A saved Preferences size takes priority over
the base size in the file. The `split` and `zoomed` layouts can each override
`font_family`, `font_size` (8–32), `line_height`, `cell_width` and the ANSI `palette`.
Omitted fields inherit the base values.

Line height and cell width accept multipliers from 0.8 to 2.0. Scroll speed accepts
0.25 to 8.0. Supply all 16 ANSI colors or omit the palette to use the theme.
Choose `ping`, `alert` or `silent`. Audible notifications also require sound to be enabled.

Shortcuts use Control+Shift on Windows and Linux or Command+Shift on macOS, plus one
letter. G, Q and Y are reserved. Change both entries together to swap keys. The available names
are `left`, `down`, `up`, `right`, `zoom`, `sidebar`, `actions`, `sessions`, `agent_picker`,
`worktree`, `close_workspace`, `toggle_running`, `close_terminal`, `find`, `new_workspace`,
`settings`, `copy`, `paste`, `forward_failure`, `next_failure` and `tests`.

For the example above, press Control+Shift+I (Command+Shift+I on macOS), release
the modifiers, then press 1 within one second to select the first workspace in sidebar
order. Use T instead to select the second visible terminal tab. Both indices start
at one. Escape cancels a prefix. Unmatched or late keys follow normal keyboard
handling. Dialogs and copy mode keep their own controls.

In `[personalization.bindings]`, a free letter can run one command directly or
prefix several chords. The optional second key is one ASCII letter or digit.
Duplicate chords, reserved letters as prefixes and conflicts with existing shortcuts
reject the edit. Palette commands keep their availability and confirmation checks.
Supported names are `workspace_details`, `recent_actions`, `inbox`, `agent_board`,
`new_workspace`, `new_worktree`, `settings`, `workspace_actions`, `activity`, `recovery`,
`files`, `changes`, `sessions`, `add_terminal`, `next_workspace`, `previous_workspace`,
`start_workspace`, `stop_workspace`, `sidebar`, `zoom`, `machines`, `reload`, `resize_splits`,
`find`, `close_terminal` and `tests`.

## Work with branches

On a supported local Unix connection, open **Preferences** and select
**Choose worktree folder**. The desktop app saves this choice for the connection.
In **New Git Worktree**, enter a branch and check the destination before creating
the checkout. Daedalus groups new checkouts under the repository name inside your
chosen folder. **Use the default folder for new worktrees** restores the daemon
default. Existing checkouts stay where they are.

Use **+ Worktree** to open a branch in its own workspace. In the native dialog,
you can choose a starting branch, tag or commit for a new branch. Leave the base
blank to use the current commit. To override the folder preference for one checkout,
enter an absolute path to a new directory on the connected machine. Review the
resolved commit and path before selecting **Create**. If the branch moves or the
destination changes, check the new preview before trying again. These fields require
a compatible daemon and a human-authenticated session for TCP connections.

When you close a primary workspace with linked workspaces in the native app, use
**Next** and **Previous** to review each checkout, its terminals and affected teams.
Press **Escape** to keep everything open. **Close group** becomes available on the
last page. It stops the listed sessions and removes their workspace registrations.
Your branches, files, local changes and Compose services stay in place. To keep the
primary workspace open, close individual linked workspaces instead.

If you request Compose
teardown when closing it and Docker fails, Daedalus stops the panes and keeps the workspace and
checkout so you can retry.

![Close Workspace dialog with Git worktree cleanup options and confirmation](../screenshots/browser-close-workspace.png)

If another workspace uses the same checkout, close without removing the worktree.
Daedalus keeps each generated Compose project name stable across restarts. When older
workspace state gives one Compose project name to multiple workspaces, Daedalus assigns fresh
names, records the change in its log, and leaves the previously shared containers running.

A workspace-level `COMPOSE_PROJECT_NAME` sets the name used by launched terminals and
monitoring. Daedalus treats that project as externally managed and refuses Compose teardown
before stopping any panes. Close the workspace without requesting Compose teardown.
If a generated project shares that label, it receives a fresh managed name on restart.

Teardown uses the workspace's launch environment and Compose files. Daedalus reconstructs
generated files and manifest settings when it restarts. Overrides supplied when opening a
workspace apply only to that daemon session. If a managed Compose project had such
overrides, tear it down from the original environment after a restart, then close the
workspace without Compose teardown.

Screen readers can select or close individual terminal tabs, edit workspace assignments, and
read connection status, dialog feedback and search context.
In **New Git Worktree**, type the branch name and activate **Create**
or **Cancel** with the pointer, keyboard, or an assistive tool. Create becomes available when a
branch name is present, the daemon is connected and any destination check has passed.
The checkout list scrolls inside the dialog while Create and Cancel remain visible.

![Browser New Git Worktree dialog with branch controls, existing checkouts, and actions](../screenshots/browser-worktree.png)

## Activity and failed runs

Expand **Recent actions** in the workspace rail to see up to ten recent actions for the selected
workspace. **Since you left** is a separate recap of agent activity, command exits, and changes
in service status. Select a pane event to open the terminal that produced it while that terminal
is available.
On desktop, press `Ctrl+Shift+Y` (`Cmd+Shift+Y` on macOS), choose a recap event with Up or Down,
and press Enter.
When you reopen the UI, the daemon can replay recent activity for each workspace. A gap is shown
if the daemon restarted or older events expired.

Open **Activity** in the workspace rail to browse recorded events with the newest first. Use
**Check for new activity** to refresh the list. Select an output event to reopen its recorded
terminal row while it is still available. Other pane events open the terminal that produced them.

![Desktop Workspace Activity showing recorded terminal rows and the refresh action](../screenshots/desktop-workspace-activity.png)

A worktree card shows **Failed →** when one of its runner terminals has failed. Select it to
select that Runner and open its captured failure details, even from another worktree.
The details show the exit code and any captured output. Use **Forward failure** to send the
trace to an available Agent. You can also find **View failure** under **Launch → Launch or stop
sessions**. On desktop, press **Ctrl+Shift+R** (**Cmd+Shift+R** on macOS) to cycle through
failed Runner terminals in workspace order.

![Browser Runner failure dialog with the exit status, output, and Forward failure action](../screenshots/browser-runner-failure.png)

## Terminal links and image previews

Hover over an HTTP or HTTPS link to see its destination. Ctrl-click opens the destination in the
default browser on the computer running the UI. Use Cmd-click on macOS. This works for printed
URLs and labeled terminal hyperlinks (OSC 8), including output from WSL.

Agent tabs reflect activity reported by the terminal. A background notification marks the tab
unread until you return to it. In the UI’s `config.toml`, set `notification_ping = true` for
notification pings, or `reduced_motion = true` for a static activity indicator.

Open a workspace image from a printed PNG path or a labeled OSC 8 file link in terminal
output. In the web app, click the link or press Enter when it has focus. In the desktop app,
Ctrl-click the link, or Cmd-click on macOS. A labeled file link can use a percent-encoded
path for filenames containing spaces.

The image opens in a tab named for the file. The terminal stays open, so you can switch
back to it and reopen the same preview from the tab. Opening another image updates the
preview tab. Click its **Close image preview** button or press Escape while it is active.

![Browser Split view with the PNG preview open in a terminal tab](../screenshots/browser-image-preview.png)

The daemon reads the file from the workspace and sends a thumbnail up to 192 pixels on its
longest edge. The preview supports regular PNG files up to 12 MiB and 4096 × 4096 pixels on
Unix daemons, including Ubuntu in WSL.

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

See [keyboard shortcuts](../reference/shortcuts.md) for navigation and terminal controls.

[hook-manager]: https://github.com/AraneaDev/daedalus/blob/master/scripts/provider_hooks.py
[session-report]: https://github.com/AraneaDev/daedalus/blob/master/scripts/report-agent-session.py

## Customize labels and the window title

In browser **Preferences**, open **Labels and window title**, enter a format for
each surface you want to change and select **Apply labels**. Select **Reset labels**
to restore automatic labels. On desktop, add this section to `config.toml`, then
choose **Reload personalization from config.toml**. Remove the section and reload
to reset it.

```toml
[labels]
workspace = "{workspace}|{branch}|{status}"
tab = "{name}|{status}"
pane = "{role}|{cwd}"
title = "Daedalus|{workspace}|{name}|{publisher}"
```

Fields appear in the order written. A vertical bar separates parts, joined with
a middle dot. If any value in a part is missing, that part disappears with its
separator. Empty results, unknown tokens, unmatched braces and formats over 256
characters restore the automatic label for that surface.

- `{workspace}`, `{branch}`, `{root}` and `{publisher}` show the workspace name,
  Git branch, root directory and latest published status label.
- `{name}` uses the terminal's display name, or the workspace name on its row.
  `{role}`, `{preset}` and `{cwd}` show the terminal role, launch preset and directory.
- `{status}` shows the terminal process state, or the workspace activity and port
  summary on a workspace row.

A custom workspace label replaces the usual name, branch and status text. Result
buttons, badges, side panel assignments and terminal selection stay independent.
The title follows the focused terminal in the desktop window or browser tab.
Values are plain text. Control characters are stripped and output is limited to
256 characters. The client sends no title commands to the shell. Paths in a title
can be visible to others during screen sharing.

## Inline terminal graphics

Applications using the Kitty graphics protocol can send images directly to a terminal.
The desktop and browser clip each image to its pane. Copying terminal text leaves the
image out. The desktop samples large images to limit drawing work.

Use direct transfers (`t=d`) with RGB, RGBA or PNG data. The terminal accepts transmit,
display, query and delete commands, including chunked transfers. Specify cell columns
and rows for predictable sizing. Without them it assumes an 8 by 16 pixel cell.
Ordinary placements follow absolute rows. Reflow and partial scrolling regions can shift
content relative to an image.

For an image that moves with text, create a virtual placement with `U=1` and a nonzero
image ID. Print Unicode placeholders (U+10EEEE) using the image ID as the foreground
color and the placement ID as the underline color. Combining marks select the source
row and column. Erasing or overwriting a placeholder removes that part of the image
from view.

Each terminal supports up to 64 stored images and 64 placements. A single image can occupy up to
1,048,576 pixels, with at most 2048 pixels per side. Visible placements share a 2 MiB encoded budget
and a 4,194,304 pixel budget. Use zlib compression (`o=z`), pixel crops, offsets, relative
placements and layer order within these limits. Animation frames share those budgets. Playback can
loop or pause. In loading mode (`s=2`), playback holds the last available frame until
the next frame arrives. Hidden panes stop scheduling frames and resume at the elapsed
position.

Terminal escape sequences cannot request files or shared memory. To display a
static PNG from a [granted folder](../reference/cli.md#machine-files), run
`daedalus-ctl machine-file build-01 display /srv/reports/plot.png` in a local
terminal with the owner credential. The CLI reads through the daemon and sends
the image as direct chunks. The command requires terminal output and a local
connection. It cannot confirm whether the terminal displayed the image.
