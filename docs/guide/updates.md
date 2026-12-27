# Desktop client updates

Press **Ctrl+K** (**Cmd+K** on macOS) and search for **client updates**.
**Show current mode** displays your saved mode and release channel. Stable
is the default. **Include preview releases** considers both stable and preview
versions among the latest 30 published releases. **Use stable releases**
returns to stable checks. Switching channels does not downgrade the client.
**Open release notes** opens the stable release or the full release list
for the preview channel.

To read the notes included with the installed client, search the command palette
for **What changed in this version**. This works offline. The first launch
records the current version for this installation. After an upgrade, one window
shows the bundled notes. A rollback leaves the last seen version intact.

Notify and automatic modes check at launch and every six hours while
the desktop stays open. Changing channels alone never enables polling.

| Mode | Update behavior |
| --- | --- |
| Manual checks only (default) | No network request for updates. Select **Check for client updates** to check once. |
| Notify only | The desktop checks GitHub in the background and shows a notice when a newer version is available. |
| Automatically update portable client for next launch | The desktop checks in the background and installs a verified newer client for the next time you open it. Your current window stays open. |
| Use package manager | Checks and client downloads are disabled. Use your normal package channel. |

A manual check only reports availability, even in automatic mode. You can open
release notes in any mode. Choosing a mode saves it for this user in
`update-mode.json` under `~/.local/share/daedalus` or `%LOCALAPPDATA%\Daedalus`.
The channel lives in `update-channel.json` in the same directory.
You can switch modes at any time.

## Portable clients

Only the [portable desktop installer](./getting-started.md) creates a managed
installation eligible for replacement. Start the executable from
the following location to enable automatic updates.

- Linux and macOS use `~/.local/share/daedalus/portable/daedalus-ui`.
- Windows uses `%LOCALAPPDATA%\Daedalus\portable\daedalus-ui.exe`.

The updater checks ownership, the installation path and the adjacent
`managed-v1` marker. Clients installed by a package manager or extracted from
a full archive can still check for updates. They remain on their existing
installation channel, including when another copy enabled automatic updates.

Choose **Download portable client for next launch** for a one-time update.
It leaves your mode unchanged. The desktop checks that the release's `.api`
file matches the current action API and runs the normal compatibility handshake
with the machine selected when the check started. Missing metadata, incompatible
APIs and unreachable daemons block replacement. Older daemons that omit the
optional API field follow the normal legacy handshake.

The desktop downloads the matching executable and its SHA-256 checksum over
HTTPS from the same GitHub release. The checksum detects damaged or incomplete
downloads. It provides no independent signature. Linux also checks the ELF
header for a 64-bit executable matching the running architecture. A failed verification leaves
the installed client in place. If the desktop reports an error, check the
connection, disk space and file permissions before trying again.

After a successful download, keep working or choose **Restart desktop now**
and confirm. Restart reuses your original launch options. Save unfinished edits
first. No background check restarts the desktop.

After replacement, the previous executable is available as
`daedalus-ui.previous` in the same directory. To roll back, select **Manual
checks only**, close the desktop, then rename the backup over the desktop
executable. If the new client cannot open, remove `update-mode.json` first
to return to manual mode.

Client updates never request administrator access, replace the CLI or change
a local or remote daemon. Running jobs continue on their existing daemon.

## Review a portable daemon update

On Linux, use `bash packaging/install.sh --portable-daemon` from the source
tree for a first install. This verifies the release archive and puts the
daemon and its management marker under `~/.local/share/daedalus/portable/`.
It leaves existing installs alone. Start a [managed live session](../reference/runtime.md)
with that daemon. The desktop and daemon are installed separately.

Select the local session and choose **Review portable daemon update**. The
desktop checks the selected channel and stages the verified daemon using
`/usr/bin/tar`. Review the path, version and terminal count. Confirmation
allows a compatibility probe and replacement. Cancelling discards the
candidate. If the download stops or verification fails, the installed daemon
stays in place. Start a fresh review to retry.

Before replacement, the desktop rechecks your update settings, the
`daemon-managed-v1` marker and both executables under the update lock.
It keeps the previous executable as `daedalusd.previous`. After handoff,
the desktop reconnects and checks the worker version and terminal IDs.
If this fails, it attempts to restore the previous executable and reconnect
to the old version. Switching release channels or notification settings
during the health check still allows recovery. The desktop stops automatic
recovery and leaves both paths alone if you enable package-manager mode,
if the management marker is missing or invalid, or if another installer
replaces or modifies either file. Check the
supervisor log and the running version, then use the installer that owns
the files to restore a known working version. Check pending commands before
retrying them. A command already in flight may have run.

Package-manager mode disables staging. Use the same package manager to
install or restore a packaged daemon. On macOS and Windows, use the original
installer or restore the previous release from your saved archive. For a
remote daemon, perform these steps on its host. Save work and restart the
daemon explicitly on these installations.

## Update a local live daemon

For a dedicated [Windows live Runner](../reference/runtime.md#windows-live-runner-upgrades),
use the supervisor console to select a trusted replacement. The supervisor
keeps the previous worker if verification fails. This leaves the installed
version unchanged.

For a [managed live session](../reference/runtime.md#live-runner-upgrades-on-linux-and-macos)
on macOS, use the supervisor signal described in the runtime guide. This
requires a session started with a compatible supervisor. Ordinary sessions
still require an explicit restart.

On Linux, first install
a trusted compatible daemon at its original path. With that session selected,
choose **Update local live daemon from disk** and confirm. This requests a
handoff from the supervisor. Check its log for readiness and verify the outcome
of any pending commands before retrying them. A failed candidate leaves the old
daemon serving the session.

This action requires a local Unix socket, a same-user supervisor, Linux process
descriptors and access to process information in `/proc`. It never downloads a
daemon or restarts an ordinary service. For other installations, finish jobs
before updating and restarting the daemon through your usual package manager.
