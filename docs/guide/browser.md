# Browser workbench

Start the daemon with `daedalusd --web-port 0` to enable the optional browser workbench on
`127.0.0.1`. Open the launch URL printed on startup. Keep it private, including when
sharing screenshots or logs. The launch credential grants access to
its workspace and terminal operations. Workspace directories and commands resolve on the
daemon host. Clipboard access and file selection use the browser's permissions.

## Open a workspace

On your first visit, choose **Create workspace** and select a folder on the daemon host.

![Browser workbench before the first workspace opens](../screenshots/browser-empty.png)

Select a workspace in the rail or choose **+ Workspace** to [review a project
setup](getting-started.md#open-your-first-workspace). The workbench shows individual
launch outcomes so you can retry pending assignments.

| What you see | Next step |
| --- | --- |
| **No workspaces open** | Select **Create workspace** and choose a directory on the daemon host. |
| **No terminals open** | Choose **Open launch options** to start a session, or **Recovery** to [inspect saved terminals](workspaces.md#recover-terminals-after-a-restart). |
| **No visible terminals** | The current task is empty or its terminals are parked. Use **Organize terminals** to move or restore a terminal, or **Shell** to open one here. |
| **Workspaces are unavailable** | Check that the daemon is running and any SSH tunnel is connected, then select **Retry**. |

Open **Search commands** with **Ctrl+K** (**Cmd+K** on macOS). Type a few
letters to find actions such as **Run saved tests** or **Agent inbox**.

![Browser command palette showing searchable workspace and terminal commands](../screenshots/browser-command-palette.png)

## Work with a terminal

Choose **Add terminal** in the workspace rail to start another session.
Use **Launch → Launch or stop sessions** to manage running processes and
[saved presets](workspaces.md#save-launch-presets).

Use **Find** to search terminal output and scrollback. **Take control of size**
lets your browser set the PTY dimensions. Other viewers can continue reading the same grid.
Each pane footer shows how many columns and rows fit in its own visible area.
Use **Older output** and **Live output** to move between scrollback and the live terminal.
Press **Shift+End** from a terminal to return to live output.
To copy a long trace, enter [keyboard copy mode](../reference/shortcuts.md#keyboard-copy-mode)
with **Ctrl+Shift+Space** (**Cmd+Shift+Space** on macOS). Press **Esc** to resume typing.

![Browser workbench showing terminal output and the Find controls](../screenshots/browser-workbench.png)

On a Unix daemon, choose **Files → Changes** to [review a diff](workspaces.md#review-git-changes)
without leaving the terminal. Use **Organize** above the panes to
[group terminals by task](workspaces.md#organize-terminals-by-task) or preview
a running terminal with **Peek**.

Press **Ctrl+Shift+X** (**Cmd+Shift+X** on macOS) to open the terminal close confirmation.
When an image preview is selected, the shortcut closes the preview.

## Configure this browser

In **Workspace settings**, use **Workspace** for the name and terminal layout, **Launch presets**
for saved commands, and **Pane widgets** or **Custom widgets** to configure workbench controls.
Press **Ctrl/Cmd+S** to save changes in Workspace, Launch presets, or Pane widgets.
**Preferences** sets the theme, terminal font size, default agent, and which sections of the
workspace rail open by default in this browser. The browser offers the same named theme
presets as desktop. Drag the font-size slider or enter an exact size in pixels.

![Browser Preferences with the Dark theme selected](../screenshots/browser-preferences.png)

Choose **Light** in the **Theme** menu to switch to the light theme.

![Browser Preferences with the Light theme selected](../screenshots/browser-preferences-light.png)

Open **Import / export** under **Custom widgets** to preview a local file or the daemon-host
repository configuration before applying it. The workspace rail's **Sharing** button opens
the same view.
When a preview reports conflicts, choose which values to keep and review the result before saving.

On a phone, pinned widgets share one row. Open **More widgets** for the full readings and actions
in [Custom widgets](widgets.md#create-custom-widgets).

## Follow agents and activity

Switch between **Terminals** and **Agent Board** in the Workbench header. The workspace
rail stays available in both views. The Board shows your agents, the work they do, what needs
your decision and their conversation on one screen. Dispatch requires approval by default.
For a list across workspaces, open **Search commands** and choose
[Agent inbox](agent-coordination.md#agent-inbox). After reviewing an item, choose
**Inbox** to return to the list.

Expand **Workspace details** or **Recent actions** in the rail for the active workspace.
**Activity** opens a longer workspace history, and **Diagnostics** in **Workspace settings**
shows the current daemon session and recent workbench actions.

![Browser workspace rail with Workspace details and Recent actions expanded](../screenshots/browser-sidebar.png)

## Share inbox reads

Open **Agent inbox** and enter your [personal inbox key](../reference/cli.md#personal-inbox-credentials)
in **Personal inbox key**. Choose **Share reads** and wait for **Shared reads**.
Use the same key on your other devices connected to this daemon. Keep the key
private and enter it only in the trusted loopback workbench. Keep that port
connected to the same daemon throughout the session. **Sign out before changing
or restarting an SSH tunnel or reusing its port.** The browser checks the daemon
before each request, but cannot detect a port switch between the check and the
request.

Opening a completed Board result or a **Done** pane from the inbox, or choosing
**Mark read**, removes that completion from your other shared inboxes on refresh.
Browsing the list, dismissing an alert and muting notifications leave it unread.

Select **Independent** to keep a separate read history for this tab. Clear the
checkbox to return to shared reads. Switching back never uploads independent
reads. Without a key or on an older daemon, reads stay local to the tab.

For a brief interruption on the same trusted link, keep the tab open in shared mode. The browser retries
pending reads when the same daemon responds. Changing modes cancels pending
retries. **Sign out**, a page reload or a daemon change clears the key and the
signed-in tab’s independent history. Sign in again to see saved shared reads.

## Connect through SSH

To use the browser with a remote daemon, choose a fixed loopback port on that host. For example,
start the daemon with `daedalusd --web-port 7778` on the remote host, then run this on your machine.

```sh
ssh -N -L 7778:127.0.0.1:7778 devbox
```

Open the daemon’s launch URL in your local browser while the tunnel is running. Keep the link
private. It contains the launch credential.

See [CLI and HTTP](../reference/cli.md#loopback-http-api) for programmatic access.
