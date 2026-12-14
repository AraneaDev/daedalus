# Browser workbench

Start the daemon with `daedalusd --web-port 0` to enable the optional browser workbench on
`127.0.0.1`. Open the launch URL printed on startup. The launch credential grants access to
its workspace and terminal operations. Workspace directories and commands resolve on the
daemon host. Clipboard access and file selection use the browser's permissions.

Open an existing or recent workspace, start a reviewed setup, or choose a new or existing
worktree branch. The workbench shows individual launch outcomes so you can retry pending
assignments. Use **Find** to search terminal output and scrollback. **Take control of size**
lets your browser set the PTY dimensions. Other viewers can continue reading the same grid.
Each pane footer shows how many columns and rows fit in its own visible area.
Use **Older output** and **Live output** to move between scrollback and the live terminal.
Press **Shift+End** from a terminal to return to live output.
Press **Ctrl+Shift+X** (**Cmd+Shift+X** on macOS) to open the terminal close confirmation.
When an image preview is selected, the shortcut closes the preview.
Use **Search commands** or **Ctrl/Cmd+K** to find actions.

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
Switch between **Terminals** and **Agent Board** in the Workbench header. The workspace
rail stays available in both views. The Board shows your agents, the work they do, what needs
your decision and their conversation on one screen. Dispatch requires approval by default.
For a list across workspaces, open **Search commands** and choose
[Agent inbox](agent-coordination.md#agent-inbox). After reviewing an item, choose
**Inbox** to return to the list.

On a phone, pinned widgets share one row. Open **More widgets** for the full readings and actions
in [Custom widgets](widgets.md#create-custom-widgets).
Expand **Workspace details** or **Recent actions** in the rail for the active workspace.
**Activity** opens a longer workspace history, and **Diagnostics** in **Workspace settings**
shows the current daemon session and recent workbench actions.

![Browser workbench showing terminal output and the Find controls](../screenshots/browser-workbench.png)

![Browser workspace rail with Workspace details and Recent actions expanded](../screenshots/browser-sidebar.png)

## Connect through SSH

To use the browser with a remote daemon, choose a fixed loopback port on that host. For example,
start the daemon with `daedalusd --web-port 7778` on the remote host, then run this on your machine.

```sh
ssh -N -L 7778:127.0.0.1:7778 devbox
```

Open the daemon’s launch URL in your local browser while the tunnel is running. Keep the link
private. It contains the launch credential.

See [CLI and HTTP](../reference/cli.md#loopback-http-api) for programmatic access.
