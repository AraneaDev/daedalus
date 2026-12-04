# CLI and HTTP

## Command-line tools and status hooks

The NDJSON status hook uses a local Unix socket or Windows named pipe. To publish to a remote
daemon, use `daedalus-ctl status publish` through its RPC connection.

```bash
# Check daemon status
daedalus-ctl ping

# Discover or create an isolated git worktree workspace
daedalus-ctl worktree list --dir .
daedalus-ctl worktree create feat/billing --dir .

# Publish an external status badge via CLI
daedalus-ctl status publish --source phrourion --dir . --level warn --label "3 dirty"
```

On Unix, this example uses `jq` and `socat` to send one NDJSON line directly to the
default events socket. It assumes `XDG_RUNTIME_DIR` is set and the daemon uses
`$XDG_RUNTIME_DIR/daedalus/events.sock`. If the daemon uses a different socket path,
substitute that path in the `socat` command.

```bash
jq -cn --arg root_dir "$PWD" \
  '{source: "cassandra", root_dir: $root_dir, level: "error", label: "retry 3/5"}' \
  | socat - UNIX-CONNECT:"${XDG_RUNTIME_DIR}/daedalus/events.sock"
```

For a direct TCP connection, pass an absolute path on the daemon host to commands that select
a workspace by directory. Commands that accept a workspace ID can use it without a local path.

## Typed workbench actions

Use `daedalus-ctl rpc list --version 2` to see the action catalog and its JSON schemas.
`daedalus-ctl rpc run --file request.json` accepts a v2 envelope from a file or standard input. The
[v2 action reference](actions.md) lists requests and replies. The
[parity matrix](https://github.com/AraneaDev/daedalus/blob/master/scripts/data/workbench-action-inventory.tsv)
tracks each action's verification.

This command inspects a workspace and its settings revision.

```sh
printf '{"request":{"action":"workspace.inspect","workspace_id":"%s"}}\n' "$WORKSPACE_ID" |
  daedalus-ctl rpc run
```

For a daemon-managed mutation, include a UUID in `request_id`. The daemon reserves accepted
mutation IDs until it restarts. If the connection ends before it acknowledges a change, read
the workspace and resume the event feed. Resubmitting the same ID and payload in the same
daemon epoch returns the original result, epoch, and cursor while the reply is retained.
Replaying a plan claim also requires the original attempt to still be active. The daemon
keeps a bounded window of completed replies. If a reply expires, the same ID returns an
error and the action stays consumed. Inspect the current state before starting a new action.
For a managed plan whose writer stopped responding, follow the
[writer recovery steps](../guide/agent-coordination.md#recover-an-interrupted-writer).

Use `daedalus-ctl workspace create NAME --dir PATH --provision` to start the default
terminals as part of workspace creation. The form without `--provision` leaves terminal
startup pending. Use `workspace.provision` to start pending roles in an existing workspace,
or `setup.launch_reviewed` to retry assignments from a saved setup baseline. The v1 catalog
is still available with `daedalus-ctl rpc list`, and plain v1 action objects remain accepted.

Legacy `pane spawn`, legacy `pane resize`, `setup.launch_assignment`, and
`setup.launch_runner` allow up to 262,144 visible cells. For these actions, a zero
dimension becomes 1 before the cell limit is applied. A Windows daemon also rejects
terminal dimensions above 32,767 columns or rows. The other typed actions that set
terminal dimensions accept 1–320 columns and 1–120 rows.

## Loopback HTTP API

| Method and route | Purpose |
| --- | --- |
| `GET /api/v2/actions` | Catalog and schemas. Pass `workspace_id`, `pane_id`, or `session_id` to include availability. |
| `GET /api/v2/events?epoch={epoch}&after={sequence}` | Resume the bounded action feed. Refresh state when the response reports a gap. |
| `GET /api/v2/workspaces` | Workspace summaries with injected environment values removed. |
| `GET /api/v2/workspaces/{workspace_id}/state` | Workspace identity, pane membership, and setup. |
| `POST /api/v2/actions/{action_id}` | Execute a v2 JSON envelope. Its `request.action` matches the route ID. |

Send `Authorization: Bearer TOKEN` with API requests and `Content-Type: application/json`
on POST requests. Pass `session_id` for session-scoped operations such as terminal size control.
Existing `/api/v1` routes and IPC clients still work.

Set separate `DAEDALUS_HUMAN_TOKEN` and `DAEDALUS_AUTOMATION_TOKEN` credentials on the daemon
to attribute requests to their configured roles. Use the corresponding bearer credential
over HTTP or `--auth-token` over IPC. A shared token identifies only the connection and
a client-declared label remains a declaration. The event feed includes action IDs and workspace
IDs. Terminal text, arguments, paths, and credentials stay out of feed metadata.

Run `daedalus-ctl rpc events --v2` for the server's current epoch and sequence. Resume with
`daedalus-ctl rpc events --epoch EPOCH --after SEQUENCE`.
