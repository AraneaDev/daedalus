# Remote daemon

The daemon runs where your projects live. It starts the coding agent, the development server and the
tests there, and the setup review checks and installs tools on that host. The UI and the CLI only
display and steer, so they can run on a different machine. Install the agent CLI, Git and your
project toolchain on the daemon host. The client needs only Daedalus.

Clients find the daemon through `--socket` or `DAEDALUS_SOCKET`, and send a token through
`--auth-token` or `DAEDALUS_AUTH_TOKEN`. When the socket points elsewhere, the UI does not start a
local daemon. Folder paths you enter belong to the daemon host, such as `/home/you/project`. The
folder the UI suggests is the home directory of the daemon host, not the working directory of the
client. Pass `--dir` to open the UI on a project there.

A daemon configured with a `tcp://host:port` RPC listener requires a nonblank token before it
opens the socket, including on loopback. Set `DAEDALUS_AUTH_TOKEN` or pass `--auth-token` to the
daemon and configure the same token on each client. Existing TCP deployments without a token
must set one before starting the upgraded daemon. Unix sockets and Windows named pipes can
still start with no token configured.

Direct TCP uses token authentication without encrypting the connection. Use
[SSH forwarding](#a-remote-host-over-ssh) when connecting over an untrusted network.

The daemon keeps the recent projects and each project's setup, so every client of that daemon
shares them. Set a project up from one machine and the other clients reopen it as it is.

## Keep the daemon running

A client with a local socket starts the daemon on demand. A remote client cannot, so run the daemon
as a systemd user service on the daemon host. Save this as
`~/.config/systemd/user/daedalusd.service`:

```ini
[Unit]
Description=Daedalus daemon

[Service]
EnvironmentFile=-%h/.config/daedalus/daemon.env
ExecStart=/usr/bin/daedalusd
Restart=on-failure

[Install]
WantedBy=default.target
```

Enable it, and let it start at boot without a login session:

```sh
systemctl --user daemon-reload
systemctl --user enable --now daedalusd
sudo loginctl enable-linger "$USER"
```

The optional `daemon.env` file holds settings such as `DAEDALUS_SOCKET` and `DAEDALUS_AUTH_TOKEN`.
Without it the daemon listens on `$XDG_RUNTIME_DIR/daedalus/daedalusd.sock`, which systemd sets to
`/run/user/<uid>`. Clients on the daemon host read the same variables, so give them the same values
or they start a second daemon on the default socket.

## Windows with projects in WSL

Install the Windows `.msi` on Windows and the `.deb` inside your WSL distribution. The daemon runs
in WSL and listens on localhost over TCP. A token is required because local Windows processes
can reach that port.

For a new WSL installation, create the settings file, then start the service from the previous
section. For an existing installation, keep your current settings and add the token if needed,
then run `systemctl --user restart daedalusd`.

```sh
mkdir -p ~/.config/daedalus
printf 'DAEDALUS_SOCKET=tcp://127.0.0.1:7777\nDAEDALUS_AUTH_TOKEN=%s\n' "$(openssl rand -hex 24)" \
  > ~/.config/daedalus/daemon.env
chmod 600 ~/.config/daedalus/daemon.env
```

In PowerShell on Windows, store the same two values for your account, then start **Daedalus** from
Start:

```powershell
setx DAEDALUS_SOCKET tcp://127.0.0.1:7777
setx DAEDALUS_AUTH_TOKEN "YOUR_TOKEN"
```

Replace `YOUR_TOKEN` with the token from `daemon.env`. `setx` applies to new processes. Open a
new terminal and run `daedalus-ctl ping` to verify the connection.
Windows reaches `127.0.0.1` inside WSL through localhost forwarding, which is on by default, and in
mirrored networking mode. The distribution must be running. With `vmIdleTimeout=-1` in
`.wslconfig` it stays up. Otherwise, open a WSL terminal first.

In the setup screen, type the WSL path of your project, such as `/home/you/project`. Ctrl-click
a web link to open it in your Windows browser. Ctrl-click a project PNG link in terminal
output to preview it in the Windows workbench.

## A remote host over SSH

The UI and the CLI open an SSH tunnel themselves when the socket starts with `ssh://`. This needs
the OpenSSH client on your machine (built into Windows 10 and later) and key-based login: the
tunnel cannot ask for a password or confirm an unknown host key. Run `ssh devbox` once to accept the
key and check that no prompt appears. Start the daemon on the remote host as described in
[Keep the daemon running](#keep-the-daemon-running).

Point the client at the remote daemon's Unix socket. Replace `devbox` with your SSH alias or
`user@host` and `1000` with the remote user's UID (`id -u`).

```sh
daedalus-ui --socket ssh://devbox/run/user/1000/daedalus/daedalusd.sock --dir /home/you/project
daedalus-ctl --socket ssh://devbox/run/user/1000/daedalus/daedalusd.sock ping
```

The form is `ssh://[user@]host[:port][/remote/socket/path]`. If the remote daemon listens on TCP,
use `ssh://devbox?tcp=127.0.0.1:7777` instead. Without a socket path or `tcp=`, the tunnel targets
`127.0.0.1:7777` on the remote host. The SSH server must allow forwarding to a Unix socket
(`AllowStreamLocalForwarding`, on by default). A token is optional when forwarding to a remote
Unix socket. TCP forwarding requires a token because the remote daemon listens on TCP. Whenever
the daemon has a token configured, set the same `DAEDALUS_AUTH_TOKEN` on the client.

Agents, terminals and tests keep running on the remote host when you close the UI or lose the
connection. Reconnect with the same command. Web links open in your local browser. For supported
PNG previews, the daemon reads the file from the workspace on its host and sends the preview to
the client. See [terminal links and image previews](workspaces.md#terminal-links-and-image-previews)
for details.

## Reopen a terminal or job

Use the saved host for each command. For example, attach to an existing
pane on `Lab` or run a command there and keep its job ID.

```bash
daedalus-ctl --host Lab pane attach "$PANE" --read-only
job=$(daedalus-ctl --host Lab job run "$WORKSPACE" --background -- cargo test)
daedalus-ctl --host Lab job wait "$job" --timeout-seconds 60
daedalus-ctl --host Lab job collect "$job" --remove
```

Press **Ctrl+]** to leave an attachment or **Ctrl+C** to stop following a
job. Both leave the remote process alone. To reopen a pane, run the attach
command again. After a disconnect, prefer the printed recovery command.
It uses the original profile, saved host UUID, named server and owner mode
when applicable. It never includes a token. Keep the saved token variable
available or supply your direct socket credential again. For a relative Unix
socket, run the recovery command in the original directory. If job stderr is
blocked for 250 ms, the recovery hint may be lost.

A rename does not move an active wait. Use the host’s new name or
`--host-id UUID` from `daedalus-ctl host list --json` on subsequent job and
attachment commands. Job IDs and `--resume-attachment` check the saved
identity and configured destination before connecting, then verify the
daemon instance. A removed host, reused name, changed destination or
restarted daemon prevents recovery. Keep SSH host key checks enabled.

A wait timeout leaves the job available. Collect within 15 minutes of
exit. Only the most recent 1 MiB is retained and gaps are reported.
Use `job interrupt` to stop a job and `job collect --remove` to free the
record after reading it. See [job options and statuses](../reference/cli.md#run-and-collect-jobs).

## Forward a local port over SSH

Forwarding is off by default. On the destination daemon, configure a distinct
[owner credential](../machine-commands.md) and append `.forwards.json` to
the state file path. For example, create `state.json.forwards.json` next
to `state.json`. On Unix the daemon account must own both the file (mode
0600) and its directory (0700). On Windows disable inheritance and grant
only the daemon account access to both. List only the destination TCP ports
the owner may reach.

```json
{"enabled":true,"machine":"build-01","ports":[5432]}
```

File, command and commit permissions are separate from forwarding.
[Commands](../machine-commands.md) run with the daemon account's access,
including files outside the granted folders. Keep the owner credential
private. Use a saved SSH host configured with that credential, for example

```sh
daedalus-ctl --host build machine-forward --machine build-01 --local 15432 --remote 5432
```

Check the machine and both endpoints on the controlling terminal. Type
`build-01` there within 60 seconds to confirm once. Piped input cannot
approve a forward. The CLI listens on `127.0.0.1:15432` and the target
connects to `127.0.0.1:5432`. A busy local port causes an error. **Other
local processes can connect to the forwarded port** while it is open.
Use a trusted computer and a service that requires authentication.

The CLI reports the endpoints and active connection count. Up to 16 clients
can connect at once. Each direction can have eight messages in flight. If a reader
stalls with all eight outstanding for five seconds, only that client
loses its connection. Press Ctrl+C to stop. Disconnecting or removing the policy,
disabling it or removing the port closes the listener and active connections.
The daemon checks permission every half second even while idle. Both ends
probe the private connection two seconds after startup and two seconds
after each reply. A probe that goes unanswered for eight seconds closes
the forward, even when no clients are connected. Start a new forward
and confirm again to reconnect.

## Transfer and edit files over SSH

Set up a distinct owner credential and [folder grants](../reference/cli.md#machine-files) on the
destination daemon first. These Unix examples use the saved SSH host `build` and the machine ID
`build-01` from its file settings. File access is independent of permission to run commands.

To create a file, pipe up to 2 MiB to `write` or send a local file with `upload`.
Both require a write grant and fail if the destination exists. Add `--parents` to an
absolute destination command to create missing directories inside the granted folder.
Directories are created at commit time. A failed commit may leave empty directories
behind. The destination file is published only after the final checks succeed.

```bash
printf 'ready\n' | daedalus-ctl --host build machine-file build-01 write /srv/inbox/day/status --parents
daedalus-ctl --host build machine-file build-01 upload report.txt /srv/inbox/report.txt
```

To send a file to a running terminal, set `pane_id` to its UUID. The daemon looks up
the pane's current directory and checks the write grant there. This example creates
`report.txt` in that directory. An existing file with the same name blocks the upload.

```bash
daedalus-ctl --host build machine-file build-01 upload ./results/report.txt --pane "$pane_id"
```

The upload stays bound to the original terminal process and directory. A closed
pane, changed folder or revoked grant can interrupt the transfer. Check the
destination before starting a new upload.

On Windows, use a local NTFS directory and an idle native 64-bit system `cmd.exe` with no child
processes. The daemon verifies the working directory against an open directory handle. If Windows
cannot supply both, use an absolute path inside a granted folder. Use an explicit path for
PowerShell too. Its current location can differ from the process directory or refer to something
outside the filesystem.

To edit UTF-8 text, read the file into a new local copy and use the returned SHA-256
revision. The destination requires both read and write grants.

```bash
revision=$(daedalus-ctl --host build machine-file build-01 read /srv/drafts/note.txt note.txt)
printf '%s\n' '[{"old":"Draft","new":"Review"},{"old":"Friday","new":"Monday"}]' |
  daedalus-ctl --host build machine-file build-01 replace /srv/drafts/note.txt --revision "$revision" --edits -
```

Use `--edits changes.json` to read the same JSON array from a local file. Supply 1 to 128
replacements in at most 2 MiB of JSON. Each nonempty `old` string must match exactly once
after the preceding changes, counting overlapping matches. An empty `new` deletes the match.
The daemon publishes the whole edit at once. If a match fails or the revision is stale,
the file stays unchanged. Read a fresh copy and review the changes before retrying.

## Temporary machines

Use `--temporary-profile` once per machine when launching the desktop. Each
JSON object supplies a unique display name and an argument list. The first
element names a trusted local executable. The remaining elements are passed
directly to it, with no local shell expansion. For example, from PowerShell 7.3+
on Windows, connect to a daemon in a WSL distribution with `socat` installed.

```powershell
daedalus-ui.exe --temporary-profile '{"name":"Linux lab","argv":["wsl.exe","--distribution","Ubuntu","--exec","socat","-","UNIX-CONNECT:/run/user/1000/daedalus/daedalusd.sock"]}'
```

Adjust the distribution and socket path to match the running daemon. For a
disposable sandbox, a local relay can expose its private socket directly.

```sh
daedalus-ui --temporary-profile '{"name":"Sandbox","argv":["socat","-","UNIX-CONNECT:/tmp/my-lab/daemon.sock"]}'
```

The relay must carry a binary stream on stdin and stdout without a PTY,
prompts or banners. A Fly relay can use a preauthenticated client with
`ssh`, `console`, `--app`, the app name, `-C` and the complete remote command
as separate arguments. The provider controls remote command parsing.
Pin the target machine and allow multiple independent connections for
background requests. Keep secrets out of argv and shell history. For daemon
authentication add a field such as `"token_env":"DAEDALUS_HOST_TOKEN_LAB"`
and set that variable before starting the desktop.

Choose the temporary entry in **Machines** to launch the relay. The desktop
retries lost connections. **Close connection** cancels the bridge and releases
its local relay processes. The entry stays available for this window. Quitting
removes the registration and leaves saved SSH aliases and remote daemons alone.
Normal desktop history and view preferences still apply.

## Saved custom launchers

In **Machines**, choose **Add custom launcher** and enter a JSON object with a
display name and an argument array. Use the same format as a temporary profile.

```json
{"name":"Lab","argv":["socat","-","UNIX-CONNECT:/tmp/my-lab/daemon.sock"]}
```

Check the executable and every argument before saving. Saving or editing a
launcher does not connect it. Select the saved entry and confirm the invocation
to connect. Changing the saved definition invalidates the previous approval.
The CLI host selector remains SSH-only.

Launchers run with your account's permissions. Only save trusted programs.
Keep credentials out of the name and argument list. The launcher checks common
credential formats but cannot recognize every secret. Use the optional
`token_env` field for the name of a Daedalus token variable.

## Saved machines

Open **Machines** from the desktop command palette to set up a trusted host.

1. Choose **Import** for literal aliases from `~/.ssh/config`. Review the alias,
   host name and any proxy commands before you enable monitoring. Imports start
   disabled and use the remote TCP default. For a custom socket, choose **Add SSH
   machine** instead, enter a name and endpoint, then optionally enter a token
   variable name. Adding an endpoint enables read-only monitoring immediately.
2. Search for **Sign in manually**. Run the displayed command in your own local
   terminal, for example `ssh -- devbox`. Verify the host key independently and
   load your key in your SSH agent. Daedalus needs a login that works without
   prompts. Never type passwords, private keys or token values into Machines.
3. Choose **Test connection** to refresh SSH credentials and check the daemon
   version over a new tunnel. Both this check and `daedalus-ctl host test` bypass
   existing SSH control sockets to test a fresh login with the current credentials.
   Your active terminal stays connected. If login fails, fix it in the local terminal
   and test again. Reopen Machines and select the connected host, workspace or pane.

An unreachable host needs a network, alias or port check. If SSH works but the
daemon is unavailable, check the forwarded socket and [start the service](#keep-the-daemon-running).
For a missing or incompatible daemon, [install the matching release](getting-started.md#install)
on the remote host and restart the service. Use the distribution package on Linux,
the `.pkg` on macOS or the `.msi` on Windows. The platform hint uses the daemon’s
home path when available. Confirm the OS before installing. The test checks the
advertised action protocol and accepts older peers that omit this field.

### Interactive sign-in

Choose **Sign in with system SSH and check installation** and review the
destination. Verify the host key before entering a password or one-time code
in the system terminal. Complete sign-in within three minutes.

- Linux uses xterm, GNOME Terminal or Konsole.
- macOS opens Terminal. Keep the window open until sign-in finishes.
- Windows opens a console for the system OpenSSH client. The destination
  also needs Python 3 and Bash for the connection and package checks.

The desktop checks the selected daemon and prepares a fresh installation
review over the same private SSH session. Installation needs separate
confirmation. Cancel the review to end the session. If the connection expires
or you change the destination, sign in and review again. If a terminal or
required tool is unavailable, follow the manual steps above. For a daemon
beyond an SSH gateway, install directly on the destination.

### Install or upgrade over SSH

In **Machines**, choose **Review SSH install or upgrade** on an enabled saved
host. The read-only check needs a trusted SSH host key, noninteractive login,
Bash, curl, sudo, apt and Debian package tools on amd64 or arm64. The host
fetches the SHA-256 file from the GitHub release matching this desktop version.
The review shows the endpoint, architecture, version change and digest in two
lines. Compare both lines against a trusted checksum before proceeding. The
release checksum alone cannot authenticate a compromised release.

**Cancel** is selected first. Esc also dismisses the review. Only the final
**Install** or **Upgrade** row authorizes a system-wide package change and
required dependencies via noninteractive sudo. The installer checks the
reviewed package state again, verifies the download against the reviewed
digest, and checks package name, architecture and version before invoking apt.
There is no password prompt or downgrade. If the operation times out, check
the remote package state before retrying.

After verifying the installed version, the desktop tests only the chosen
connection again. The package affects all users of that host. Existing
daemons keep running and may report an older version until you arrange a
restart. On a new machine, start and configure the daemon as described above,
then choose **Test connection**. No desktop restart is needed for a fresh test.

## Working on several machines

Select a connected machine in **Machines** to open its live session. Open another
machine the same way. The sidebar lists the current machine's workspaces first,
then the other open machines and their workspaces. Select a machine name to
resume its previous view or a workspace to go there directly. Each machine
keeps its own terminal subscriptions, focus, previews and layout.

If SSH drops during a command, select **Local** and keep working. The remote
machine shows **Reconnecting** while its connection retries with a bounded delay.
After it reconnects, inspect the remote terminal before resending anything.
Queued keystrokes are discarded with the lost connection.

Choose **Machines → Close connection** for a saved machine to release its live
session and return it to read-only monitoring. Closing the current connection
returns to the primary machine. Running jobs stay on the daemon.

Disable monitoring to disconnect an inactive machine. Switch to another machine
before disabling, removing or changing the token variable of the current one.

The CLI shares the same directory of machines. For example, with a remote Unix socket
that does not require a token, run the following commands.

```sh
daedalus-ctl host add Build ssh://devbox/run/user/1000/daedalus/daedalusd.sock
daedalus-ctl host test Build
daedalus-ctl --host Build workspace list
daedalus-ctl host rename Build Builder
daedalus-ctl host disable Builder
daedalus-ctl host list
daedalus-ctl host remove Builder
```

For a token-protected endpoint, populate a variable such as
`DAEDALUS_HOST_TOKEN_BUILD` in the client environment before starting the desktop or
CLI. Pass `--token-env DAEDALUS_HOST_TOKEN_BUILD` to `host add`. The catalog stores
the variable name only. The primary connection's `DAEDALUS_AUTH_TOKEN` stays with
that endpoint. Selecting a saved machine with a missing variable fails.

Both clients use the file next to the selected configuration, for example
`config.hosts.json` for `config.toml`. Use the same `--config` path in both clients.
The desktop checks for edits every five seconds with Machines closed and when you
open or refresh the picker. Invalid edits leave the last valid directory in use.
Changes to the active endpoint, token reference or enabled state wait until you switch
back to the primary machine. If the directory changes during review, choose again.

Use **Change token variable** to select a different variable available when the
desktop started. Restart the desktop if you changed the environment itself.
The CLI reads the current environment on each invocation. Use `daedalus-ctl host import`
to import aliases for review. An explicit CLI `--host` or test can reach a disabled entry.

Search by machine, workspace or pane. The picker prioritizes pins and attention across
hosts. Refresh the list to see changes while it is open. Selecting a result changes the
active connection in this window. Terminal input, launches and image transfers go to
the selected daemon. Pending actions are never retried on another machine. If a target
disappears, reopen Machines and select a current terminal. When a reply is interrupted,
check the original terminal before deciding whether to resend it.

## Live search across machines

Open **Agent inbox** from the command palette. With a saved SSH machine enabled,
search for a project shared by both machines. For example, **Local / Site** and
**Build / Site** are separate results even if their terminal IDs match. Filter by
machine, workspace, agent, pane ID or shared task name. The inbox includes pinned
terminals from monitored machines. Use **Machines** for the full terminal list.

The inbox refreshes while you search. Compatible daemons announce program status
and pin changes. Monitors also check workspace summaries about every two seconds
and read task names from up to two workspaces per pass. A disconnected machine
shows **Stale** and its old results become unavailable. Clear the query to see
disconnected machines.

Opening a desktop alert from a monitored machine selects its inbox row. Press
**Enter** on that row to switch this window and open the terminal. Pin or mark
items read on the active machine only. If the connection drops during selection,
choose a current result after reconnecting. Input stays blocked if the new
connection cannot verify the selected terminal. Replacing an endpoint or its
token variable clears its previous notification receipts.

## Named servers

Run more than one daemon under the same account. Each name gets a separate RPC
socket, events socket, credential, shell integration directory and workspace
state. Omitting the name keeps the original daemon and socket settings.

```sh
daedalus-ctl server create blue
daedalus-ctl server list
daedalus-ctl server connect blue
daedalus-ctl --server blue workspace list
daedalus-ctl server stop blue
```

Names start with a lowercase ASCII letter or digit and accept up to 32 lowercase
letters, digits, hyphens and underscores. The name `default` is reserved.
`connect` authenticates and prints the version. Pass `--server blue` to each
subsequent command. Stopping a server ends its running processes. Creating it
again reuses its saved workspace state. To see startup diagnostics in the
foreground, run `daedalusd --server blue` without any path or token overrides.

The list includes running and stopped names. In **Machines**, choose
**Named servers** for this computer or a saved SSH machine. Review the
machine identifier, name and state path before deleting a stopped server.
The CLI prints a preview when run without confirmation arguments.

```sh
daedalus-ctl server list --json
daedalus-ctl server delete blue
daedalus-ctl server delete blue --machine "$MACHINE" --confirm "$DIGEST"
```

Use the values from the reviewed preview. A restart or changed state
invalidates them. Deletion removes the server's own saved state and
credentials. Checkout files, machine policy and lock files remain.
Use a direct SSH destination for maintenance. Forwarding to a different
machine does not authorize changes on the gateway.

For a saved SSH host, add `--host` to the same commands.

```sh
daedalus-ctl --host lab server create blue
daedalus-ctl --host lab server list
daedalus-ctl --host lab server connect blue
daedalus-ctl --host lab --server blue ping
daedalus-ctl --host lab server stop blue
```

Use a Unix SSH host with noninteractive SSH access and both executables on its
PATH. Named commands use the saved SSH destination and port. The remote CLI
authenticates locally and relays RPC over the same SSH session. The named
credential stays on the remote host. The saved host socket and token stay
unchanged. A missing server fails without connecting to the default daemon.
