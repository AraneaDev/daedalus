# Runtime behavior

## Direct TCP authentication

The daemon validates a nonblank token before opening a direct TCP RPC listener, including
loopback. Windows-to-WSL uses the same policy. Local Unix sockets and Windows named pipes can
rely on local access controls. The external status hook has a separate protocol and accepts
only local IPC. Remote clients can forward to the daemon Unix socket over SSH.

[Remote daemon](../guide/remote.md) describes credential configuration.
The daemon integration fixture checks rejected configurations and independent authenticated
clients. The installed Windows smoke exercises the authenticated transport and workspace
reconnection. A direct TCP token authenticates connections. Use SSH when the transport
itself must be protected on an untrusted network.

## Unreadable workspace snapshots

The daemon preserves the original bytes of a rejected startup snapshot. Workspace creation
and closure remain available in memory. The workbench displays a connection-level warning,
and the CLI writes a best-effort warning to stderr after a successful mutation. Project setup
saves that would replace the rejected snapshot still fail. Pong carries optional persistence
health so older clients and daemons can continue connecting.

Daemon and CLI integration tests check the original bytes and success semantics. UI tests
check the warning and its removal on a healthy reconnect.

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
restarted daemon can leave a writer running, so the plan keeps the write hold until recovery
is confirmed for that attempt. Unresolved holds can survive cancellation and continue to
block managed write claims in subsequent plans until recovery.

The hold is a scheduling guard. An operator verifies the old process has stopped before
releasing it. The [Agent Board contract](agent-board.md) describes the interaction, and the
[agent coordination guide](../guide/agent-coordination.md#recover-an-interrupted-writer)
describes the operator steps.
