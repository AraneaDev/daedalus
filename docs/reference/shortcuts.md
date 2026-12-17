# Keyboard shortcuts

These are the desktop defaults. See the [browser workbench](../guide/browser.md)
for browser controls. On macOS, use `Cmd+Shift+letter` for shortcuts
shown as `Ctrl+Shift+letter`. Workspace switching with `Ctrl+Tab` and `Ctrl+Shift+Tab`,
and moving a project with `Ctrl+Shift+PageUp` and `Ctrl+Shift+PageDown`, use the physical
Ctrl key on macOS.

On Linux and Windows, open the command palette and choose **Send Ctrl+K to terminal** when
the focused shell or terminal program needs that key.

| Shortcut | Action |
|----------|--------|
| `Alt+1` / `Alt+2` / `Alt+3` | Focus the agent, service or runner terminal. Repeat to cycle through terminals of the same role. |
| `Ctrl+Shift+H/J/K/L` | Directional focus across panes |
| `Ctrl+Alt+Shift+H/J/K/L` | Swap with the pane to the left, below, above or right. Use Cmd+Option+Shift on macOS. |
| `F6`, then arrows | Focus a [task divider](../guide/workspaces.md#navigate-and-resize-task-panes) and resize the split. Home and End go to the limits. |
| `Alt+Shift+Left/Right` | [Move the selected task tab](../guide/workspaces.md#reorder-task-tabs-and-workspaces). The order is shared with other viewers. |
| `Alt+Shift+Up/Down` | Move the active workspace within its repository group for this session. |
| `Ctrl+Shift+Z` | Switch between Focus terminal and Split terminals |
| `Ctrl+Shift+B` | Toggle workspace sidebar |
| `Ctrl+Shift+G` | Toggle the agent board. Escape returns keyboard focus to the terminal. |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | Switch to the next / previous workspace |
| `Ctrl+Shift+PageUp` / `Ctrl+Shift+PageDown` | Move the active workspace's project up or down in the sidebar. The order is kept by the daemon and shared by every window. |
| `Ctrl+Shift+S` | Open Workspace settings |
| `Ctrl+Shift+O` | Stop the active workspace: stop its terminals and run `docker compose stop`, keeping its containers and volumes. When the workspace is stopped, or none of its terminals is running, run `docker compose start` and relaunch its saved terminals. |
| `Ctrl+Shift+U` | Open Launch or stop sessions |
| `Ctrl+Shift+P` | Open/close Agent preset picker (`agy`, `claude`, `codex`, `shell`) |
| `Ctrl+Shift+X` | Ask to close the focused terminal and stop its process. When an image preview is selected, close just the preview. |
| `Ctrl+Shift+W` | Open/close New Git Worktree modal |
| `Ctrl+K` (`Cmd+K` on macOS) | Search workbench commands. Type to filter, use ↑/↓ to choose, and press Enter to run. |
| `Ctrl+Shift+A` | Open workspace action palette |
| `Ctrl+Shift+N` | Open the new workspace form |
| `Ctrl+Shift+T` | Run saved tests. Choose a preset when the workspace has more than one saved Runner. |
| `Ctrl+Shift+R` | Select a failed Runner terminal. Repeat to visit the next failing workspace. |
| `Ctrl+Shift+Y` | Browse the Since you left recap. Use Up or Down to select a pane event and Enter to open its terminal. |
| `Ctrl+Shift+E` | Forward latest `Runner` failure trace to `Agent` (bracketed paste) |
| `Ctrl+Shift+C` / `Ctrl+Shift+V` | Copy selected terminal text or paste from the clipboard. |
| `Ctrl+Shift+Space` | Enter [keyboard copy mode](#keyboard-copy-mode) to select across scrollback. Esc resumes terminal input. |
| `Ctrl+C` / `Ctrl+V` (Windows) | Copy selected terminal text or paste from the clipboard. |
| `Ctrl+.` (Windows) | Send an interrupt to the focused terminal. |
| `Shift+Arrow` | Send a modified arrow key to the focused terminal. |
| `Shift` + drag | Select terminal text while the terminal program tracks mouse input. |
| `Ctrl+Shift+F` | Find text in the focused pane. With the query focused, Enter advances and Shift+Enter goes back. Use Tab to reach the Find controls, F4 to toggle match case, and Esc to close Find. |
| `Shift+PageUp` / `PageDown` / `End` | Scrollback navigation |

Choose **Agent inbox** from the command palette to [find agents across
workspaces](../guide/agent-coordination.md#agent-inbox). Use ↑ and ↓ to move through results,
Enter to open the selected item and Escape to close the inbox. Press **Ctrl+P** to pin or unpin
an agent and **Ctrl+R** to mark a completion read.

Use **Alt+Shift+Page Down** or **Alt+Shift+Page Up** to jump to the next or previous
agent in inbox order. **Alt+Shift+1** through **Alt+Shift+9** jump directly to positions
one through nine. These shortcuts use the current inbox filter and skip non-agent rows.
For a later position, enter **Agent 12** in the command palette with the desired number.
The browser lists agents on its connected daemon.

Click **Workspaces** to show or hide the sidebar. In narrow windows, the panes stack
vertically. Scroll over a long sidebar list or use its page arrows.

Choose **Show image preview** from the workbench command palette to switch to a preview
that is already open.

While editing a Find query, use Ctrl+C to copy and Ctrl+X to cut the selected text.
Use Cmd+C and Cmd+X on macOS.

## Keyboard copy mode

Focus a terminal in the desktop app or browser and press **Ctrl+Shift+Space**
(**Cmd+Shift+Space** on macOS). The selection starts at the cursor on live
output or at the start of a history page. The terminal keeps running while you
select text. Typing and pasting stay out of the terminal until you press **Esc**.

| Key | Action |
|-----|--------|
| Arrows, Home, End | Move the active end by character, row, or to either end of the row. |
| **w**, **b** | Move forward or backward by word. |
| **{**, **}** | Move to the previous or next paragraph. |
| **/**, **?** | Search forward or backward for literal text. Press Enter to accept or Esc to cancel the search. |
| **n**, **N** | Repeat the search in the same or opposite direction. |
| Space | Start a new selection at the active end. |
| Tab | Switch which end moves. |
| Page Up, Page Down | Extend the selection into older or newer output. |
| Ctrl+A | Select the screen and retained scrollback. In an alternate screen, select only that screen. |
| Enter, Ctrl+C | Copy the selection and stay in copy mode. Soft wraps stay on one line. |
| Esc | Clear the selection and resume terminal input. |

On macOS, you can also use Cmd+A and Cmd+C in copy mode.

You can press Enter immediately after Ctrl+A. Copy mode waits for older pages to load
before writing to the clipboard. If the selected rows are gone or the selection exceeds
the 128 MiB history buffer, exit copy mode and select a smaller range. If a resize
reflows history and changes row identities, as it can with Ghostty, restart copy mode
to select the reflowed text.

## Terminal right-clicks

Right-click a terminal to open its menu. Choose **Send right-click to program** to pass
right-clicks to a program that has enabled mouse reporting. When mouse reporting is off,
the menu still opens.

**Shift+right-click** always opens the menu. Choose **Open menu on right-click** to switch back.
The desktop app and browser remember the choice separately for each terminal.
