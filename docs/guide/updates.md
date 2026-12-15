# Desktop client updates

Press **Ctrl+K** (**Cmd+K** on macOS) and search for **client updates**.
**Show current mode** displays your saved choice. **Open release notes** opens
the [latest stable release](https://github.com/AraneaDev/daedalus/releases/latest)
in your browser.

| Mode | What happens when you launch Daedalus |
| --- | --- |
| Manual checks only (default) | No network request for updates. Select **Check for client updates** to check once. |
| Notify only | The desktop checks GitHub in the background and shows a notice when a newer stable version is available. |
| Automatically update portable client for next launch | The desktop checks in the background and installs a verified newer client for the next time you open it. Your current window stays open. |
| Use package manager | Both startup and manual checks are disabled. Use your normal package channel. |

A manual check only reports availability, even in automatic mode. You can open
release notes in any mode. Choosing a mode saves it for this user in
`update-mode.json` under `~/.local/share/daedalus` or `%LOCALAPPDATA%\Daedalus`.
You can switch modes at any time.

## Portable clients

Only the [portable desktop installer](./getting-started.md) creates a managed
installation eligible for automatic replacement. Start the executable from
the following location to enable automatic updates.

- Linux and macOS use `~/.local/share/daedalus/portable/daedalus-ui`.
- Windows uses `%LOCALAPPDATA%\Daedalus\portable\daedalus-ui.exe`.

The updater checks ownership, the installation path and the adjacent
`managed-v1` marker. Clients installed by a package manager or extracted from
a full archive can still check for updates. They remain on their existing
installation channel, including when another copy enabled automatic updates.

The desktop downloads the matching executable and its SHA-256 checksum over
HTTPS from the same GitHub release. The checksum detects damaged or incomplete
downloads. It provides no independent signature. A failed verification leaves
the installed client in place. If the desktop reports an error, check the
connection, disk space and file permissions before trying again.

After replacement, the previous executable is available as
`daedalus-ui.previous` in the same directory. To roll back, select **Manual
checks only**, close the desktop, then rename the backup over the desktop
executable. If the new client cannot open, remove `update-mode.json` first
to return to manual mode.

Client updates never request administrator access, replace the CLI or change
a local or remote daemon. Running jobs continue on their existing daemon.
