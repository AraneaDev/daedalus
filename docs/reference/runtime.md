# Runtime behavior

## Direct TCP authentication

The daemon validates a nonblank token before opening a direct TCP RPC listener, including
loopback. Windows-to-WSL uses the same policy. A direct TCP listener admits up to 32 concurrent
RPC connections. Clients must complete authentication within 10 seconds of acceptance.
Established connections can stay open while idle.

Local Unix sockets and Windows named pipes can rely on local access controls when the daemon
has no shared token. Clients that supply an explicit credential to a daemon configured with
shared or role credentials must supply a valid one. The external status hook accepts local
IPC. Remote clients can forward to the daemon Unix socket over SSH.

[Remote daemon](../guide/remote.md) describes credential configuration.
The daemon integration fixture checks rejected configurations and independent authenticated
clients. The installed Windows smoke exercises the authenticated transport and workspace
reconnection. A direct TCP token authenticates connections. Use SSH when the transport
itself must be protected on an untrusted network.

Direct TCP authentication has a ten-second deadline. The daemon accepts up to 32 concurrent
connections on a direct TCP RPC endpoint or 64 on a local IPC endpoint. The separate local
status hook accepts up to 32 producer connections.

## Managed Unix runtime directory

The daemon creates its managed socket and shell-assets directory with mode `0700` on Unix.
It checks ownership, directory type, and the parent path before writing shell assets or
binding managed sockets. It tightens a trusted older directory to mode `0700` when other
users lack write access to it or cannot traverse its immediate parent.

If the startup error asks you to move an existing path aside, stop the daemon and move the
path named in the error before starting it again. If the error identifies an unsafe parent,
correct its ownership or permissions, or configure a trusted location. Use `--runtime-dir`,
`--socket`, and `--events-socket` to specify custom paths.

## Unreadable workspace snapshots

The daemon preserves the original bytes of a rejected startup snapshot. Workspace creation
and closure remain available in memory. The workbench displays a connection-level warning,
and the CLI writes a best-effort warning to stderr after a successful mutation. Project setup
saves that would replace the rejected snapshot still fail. Pong carries optional persistence
health so older clients and daemons can continue connecting.

Daemon and CLI integration tests check the original bytes and success semantics. UI tests
check the warning and its removal on a healthy reconnect.

Each running daemon needs its own state directory. The directory holds the workspace snapshot,
Workbench files, and agent plans. Changing only the snapshot filename still uses the same
directory. A second daemon reports that the directory is already in use. Choose a state file path
distinct from generated shell assets and, on Unix, the IPC sockets.

On Unix, the daemon syncs newly written state and the directory entries that point to it. If a
directory sync fails after a file replacement, the running daemon keeps the committed state and
logs that recovery after a host crash is uncertain.

## Terminal frame size

Terminal snapshots, incremental updates, and history pages stay within the IPC frame limit.
On unusually dense output, a frame can omit hyperlink metadata or trailing text attached to
individual cells. Terminal search and failure capture use the stored contents. History requests
return the actual page offsets so navigation reaches the oldest retained rows after a resize.

## Managed workbench cache

Persisted workbench documents are cached while their workspace is open. The store caches raw
documents and overlays the latest project setup on each returned copy. Disk-backed entries
have a 128-entry limit. Close retires scheduled readers before clearing the cached entry.
Update a live document through a daemon API. Reopening the UI or restarting the daemon
loads managed settings for registrations that are still saved. **Close workspace**
removes the registration. Registering the directory again creates a new workspace ID
and starts from the current project defaults unless you import a saved configuration.

The old managed file stays on disk under its original workspace ID. Use the
[portable workspace export and import workflow](../guide/widgets.md#share-a-workspace)
to carry settings to a new registration. Use the shared checkout document for
configuration you want to keep with the repository.

Store and daemon fixtures cover cold reads, revision precedence, failed writes, and restart.
The Linux quality gate also checks that viable mutants in the selected read and revision
logic are caught.

## Managed plan write holds

Managed plans serialize approved write attempts within a workspace. A disconnected pane or
restarted daemon can leave a writer running, so the plan keeps the write hold until the
daemon verifies the stop or an operator confirms it. Unresolved holds can survive cancellation
and block managed write claims in subsequent plans until recovery.

The hold is a scheduling guard. When the daemon asks for confirmation, verify that the old
process has stopped before releasing the hold. The [Agent Board contract](agent-board.md)
describes the interaction, and the
[agent coordination guide](../guide/agent-coordination.md#recover-an-interrupted-writer)
describes the operator steps.

## Live Runner upgrades on Linux and macOS

A dedicated Linux or macOS session can keep up to 64 jobs and their terminal screens through a
planned replacement of the daemon serving clients. Start the job in this mode from
its working directory. Use a private socket directory and an unused socket path.
The example keeps the supervisor in the foreground. Use a short directory
name on macOS so the staging socket also fits the Unix socket path limit.

```sh
session=$(mktemp -d /tmp/daedalus.XXXXXXXX)
printf 'Session socket %s\n' "$session/runner.sock"
daedalusd --socket "$session/runner.sock" --live-runner sh -c 'while true; do date; sleep 2; done'
```

Run `daedalusd --live-capabilities` to check this build's protocol, session limit
and transfer size. Protocol 3 negotiates batches of up to 16 terminals and
switches input ownership once for the whole session. When either peer lacks
support, save your work and restart explicitly. A request for 65 or more
jobs is rejected before the first job starts.

For a group of terminals, supply one JSON array with `--live-panes` instead of
`--live-runner`. Each entry names a role (`agent`, `service` or `runner`) and a
command with its arguments. All jobs start in the current directory. For example,
run the following in a fresh session.

```sh
session=$(mktemp -d /tmp/daedalus.XXXXXXXX)
daedalusd --socket "$session/live.sock" --live-panes '[
  {"role":"service","argv":["sh","-c","while true; do date; sleep 2; done"]},
  {"role":"runner","argv":["sh"]}
]'
```

Handoff of full-screen terminal applications is experimental. Verify each screen
after reconnecting. A failed launch closes jobs already started for this group.

From another shell, run `daedalus-ui --no-auto-spawn --socket PATH` using the printed
socket. The process prints its supervisor PID and the replaceable daemon PID. The
supervisor owns the PTY, process, scrollback and terminal parser. The daemon owns
client connections and serves the existing terminal controls. Only local Unix
sockets are supported. Set `DAEDALUS_AUTH_TOKEN` in both shells to require a shared
credential. The live session does not provide project management, extra terminals,
role credentials, the external status hook or browser access.

1. Install a trusted compatible release at the same daemon executable path. Verify
   the download and use an atomic replacement. Keep the supervisor running.
2. Send `kill -USR2 SUPERVISOR_PID` to the **live Runner supervisor** only. Sending
   this signal to an ordinary daemon can terminate it.
3. Watch for `Live daemon ready`. The replacement must authenticate when configured
   and return every current screen on a private staging socket. Only then does the
   supervisor switch the public socket and retire the old daemon. The desktop
   reconnects. A command in flight can have an unknown outcome. Check its output
   before repeating it.
4. If the candidate exits between batches or fails verification, the original
   daemon keeps the public socket and all panes. Continue using the same connection.
   Correct the installation before retrying. If the active daemon crashes, the
   supervisor retains the jobs offline. Send SIGUSR2 again to restore access.
   To finish the session and its jobs,
   stop the supervisor with Ctrl+C.

This mode requires a compatible build on both sides. A supervisor or machine crash
can still terminate the job. The supervisor and terminal parser themselves update
when the session ends. For ordinary workspaces and other operating systems, finish
jobs and restart the daemon manually. [Desktop updates](../guide/updates) leave
running daemons alone.
