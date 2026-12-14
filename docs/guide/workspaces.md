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

## Workspace settings and preferences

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

After a daemon restart, open **Recovery** from Launch on desktop or Workspace actions
in the browser. The workspace stays dormant until you choose what to open. You can
inspect a saved terminal’s directory and any recorded output before deciding. Opening a
terminal consumes its saved entry, so copy any history you want to keep first.

- **Open fresh shell** starts a new shell in the saved directory with the original role.
  Previously running commands, services and agents stay stopped. A missing directory
  must be restored before opening the shell. Refresh the list after restoring it.
- **Resume** appears for a recognized agent session. Check the provider and session ID
  before choosing it. Only the selected conversation is requested. Daedalus recognizes
  direct launches with a specific UUID, such as `codex resume <uuid>`,
  `claude --session-id <uuid>` or `claude --resume <uuid>`. The provider must still have
  that conversation. A fresh shell is available without resuming an agent.
- **Discard** removes that saved entry and its history. Closing a live terminal or
  deliberately stopping the workspace also removes the corresponding recovery entries.

### Save terminal output

History recording is off by default. Enable it in **Recovery** for each workspace where you
want to keep output. Terminal output can contain secrets. Anyone with access to the
daemon's state files may be able to read it.

The daemon saves recent rendered text about every 15 seconds and on normal shutdown.
It keeps up to 256 rows and 16 KiB per terminal, with a 256 KiB limit across workspaces.
After a crash the latest output or directory change may be missing.
Saved history is read-only. Opening a shell never sends the saved text to it.

**Clear history** removes saved output and stops recording already-open terminals until
they are relaunched. Turn recording off to remove saved output and stop recording future
terminals too. Neither action clears the scrollback of a running terminal.

## Work with branches

Use the **+ Worktree** button to open a branch in its own workspace. If you request Compose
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
branch name is present and the daemon is connected. The checkout list scrolls inside the dialog
while Create and Cancel remain visible.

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
