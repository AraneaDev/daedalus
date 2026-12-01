# Workspaces and terminals

A workspace groups terminals and settings for a project directory. The daemon keeps the
processes running as you switch workspaces or close a client.

## Save launch presets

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

Open **Launch** in the workspace rail to find session controls, saved runners, project actions,
and workspace settings. Choose **Launch or stop sessions** to launch a preset, stop a live
terminal, or inspect a Runner failure. Stopping a session asks for confirmation.
Saved launches show their preset names on the terminal tabs in both clients. A running
terminal keeps the name it launched with when you edit the preset or reconnect a client.

Choose **Run saved tests** in Launch or in the command palette to start a saved Runner.
If the workspace has more than one, **Saved runners** lists the presets by name. Use Up or Down
to choose one and press Enter to start it.

![Launch presets in Workspace settings with the navigation sidebar visible](../screenshots/workspace-settings.png)

## Work with branches

Use the **+ Worktree** button to open a branch in its own workspace. If you request Compose
teardown when closing it and Docker fails, Daedalus stops the panes and keeps the workspace and
checkout so you can retry.

If another workspace uses the same checkout, close without removing the worktree.
Daedalus keeps each generated Compose project name stable across restarts. When older
workspace state gives one Compose project name to multiple workspaces, Daedalus assigns fresh
names, records the change in its log, and leaves the previously shared containers running.

A workspace-level `COMPOSE_PROJECT_NAME` sets the name used by launched terminals and
monitoring. Daedalus treats that project as externally managed and refuses Compose teardown
before stopping any panes. Close the workspace without requesting Compose teardown.
If a generated project shares that label, it receives a fresh managed name on restart.

Screen readers can select or close individual terminal tabs, edit workspace assignments, and
read connection status, dialog feedback and search context.
In **New Git Worktree**, type the branch name and activate **Create**
or **Cancel** with the pointer, keyboard, or an assistive tool. Create becomes available when a
branch name is present and the daemon is connected.

## Activity and failed runs

**Since you left** shows observed agent activity, command exits and changes in service status.
Select a pane event to open the terminal that produced it while that terminal is available.
With the keyboard, press `Ctrl+Shift+Y`, choose an event with Up or Down, and press Enter.
When you reopen the UI, the daemon can replay recent activity for each workspace. A gap is shown
if the daemon restarted or older events expired.

A worktree card shows **Failed →** when one of its runner terminals has failed. Select it to
open that terminal directly, even from another worktree. Press **Ctrl+Shift+R** to visit
failing workspaces in sidebar order. Open **Launch → Launch or stop sessions** and select
**View failure** to read the captured output and exit code for the Runner.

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
