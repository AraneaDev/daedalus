# Run one command on a machine

Commands are off by default. On a Unix daemon, configure a distinct
`DAEDALUS_HUMAN_TOKEN` for the owner and keep it out of shared and agent
environments. Anyone with that token can confirm commands as the daemon's
OS account. Use a protected local socket or trusted SSH connection.

To enable a server, append `.commands.json` to its full state file path.
For example, beside `state.json`, create `state.json.commands.json` with mode
0600. The daemon user must own the file and its directory. Use mode 0700
for the directory. The daemon rejects links and directories writable by
the group or others. Use a unique machine ID of 1–128 ASCII letters, digits,
dots, underscores or hyphens.

```json
{"enabled":true,"machine":"lab-1"}
```

Set the CLI's `DAEDALUS_AUTH_TOKEN` to the human credential, or select a
saved SSH host whose token environment variable holds that credential.
For a [named server](reference/cli.md#machine-files), provision its owner
credential first and pass `--server NAME --owner` before `machine-command`.
On Windows, use an absolute local `.exe` path and pass `--directory` with
a drive-qualified local path. Use exact case, an uppercase drive letter and
backslashes. Both paths must be on fixed local drives without junctions or
symbolic links. Place the private policy next to the selected
instance's state file. Disable permission inheritance on the policy and
its directory and grant access only to the daemon account.

```sh
daedalus-ctl machine-command --machine lab-1 --timeout-seconds 10 -- /usr/bin/uname -a
```

Review the machine, working directory, timeout and exact arguments. Commands
have the machine account's access to files, including folders outside file
grants. To approve the displayed command, type the machine ID
at the terminal. The daemon accepts a matching confirmation once, within
60 seconds, as the next request on that connection. It checks the policy
again at confirmation. Failed reauthentication closes the connection.
Remove the file or set `enabled` to false to prevent
new executions. File permissions granted through machine file access do
not enable commands.

On Unix, use `--directory /absolute/path` before `--` to choose the working directory
(default `/`). The program runs directly with only `PATH=/usr/bin:/bin`, closed
input, no PTY and no saved session. Use an absolute executable and at most
256 argument strings including the executable, totaling at most 32 KiB.
The daemon captures the first 64 KiB of each stream separately. The CLI
reports truncation and returns the program's exit status, or 124 on timeout
(default 15 seconds, range 1–60). Disconnect to cancel. The daemon stops the
process group on exit, timeout or disconnect. A program that deliberately
detaches from its group can outlive it. Only run trusted programs.

## Stream binary data

Add `--stream` to connect standard input, output and error to three separate
pipes. The command still runs without a PTY. For example, to compress a
local file on the selected machine, run

```sh
daedalus-ctl --server build --owner machine-command --stream \
  --machine lab-1 --directory /tmp --timeout-seconds 30 -- /usr/bin/gzip -c \
  < input.bin > result.gz 2> command.err
```

The review and approval use the controlling terminal, so input from a
file or pipeline cannot approve a command. Without a controlling terminal
the command is refused. Both ends must support streaming. The CLI never
retries a stream as a captured command.

Streaming has no 64 KiB capture limit. Each chunk holds at most 32 KiB.
End of input closes only the child's stdin. Keep consuming both output
pipes until the command exits. Slow readers can stall the child and count
toward its timeout. Ctrl+C cancels the command and returns 130. A timeout
returns 124. Disconnecting, rotating the named owner credential or revoking
the command policy also stops the process group. Check the exit status
before using output, which can be incomplete after cancellation or failure.
