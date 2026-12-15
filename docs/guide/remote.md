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

## Saved machines

Open **Machines** from the desktop command palette. Add an SSH endpoint, give it a
name and optionally supply the name of a token variable. Added machines connect for
read-only monitoring. They need a running daemon and non-interactive SSH access.
Use **Test connection** to check an endpoint. Disable monitoring to disconnect an
inactive machine. Switch to another machine before disabling or removing the current one.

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
Restart the desktop to load CLI edits and changed environment variables.

**Import** and `daedalus-ctl host import` read literal aliases from `~/.ssh/config`.
Review each imported alias before enabling it. Check the SSH configuration as well,
including proxy commands. An alias without a socket path uses the remote TCP default.
For a custom socket or token variable, remove the imported entry and add the endpoint
explicitly. An explicit CLI `--host` or test can reach a disabled entry.

Search by machine, workspace or pane. The picker prioritizes pins and attention across
hosts. Refresh the list to see changes while it is open. Selecting a result changes the
active connection in this window. Terminal input, launches and image transfers go to
the selected daemon. Pending actions are never retried on another machine. If a target
disappears, reopen Machines and select a current terminal. When a reply is interrupted,
check the original terminal before deciding whether to resend it.
