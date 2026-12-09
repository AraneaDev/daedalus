"""Exercise the installed Debian binaries through a disposable OpenSSH server."""

import contextlib
import os
import pwd
import signal
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from uuid import uuid4


@contextlib.contextmanager
def fixture_user(home):
    name = f"dd-ssh-{uuid4().hex[:12]}"
    # An impossible password hash permits public-key authentication with PAM off.
    subprocess.run(
        [
            "useradd",
            "-MUl",
            "-d",
            str(home),
            "-s",
            "/usr/sbin/nologin",
            "-p",
            "*",
            name,
        ],
        check=True,
        timeout=5,
    )
    try:
        user = pwd.getpwnam(name)
        home.mkdir(mode=0o700)
        os.chown(home, user.pw_uid, user.pw_gid)
        yield user
    finally:
        # SSH children can still be exiting after the server and CLI have stopped.
        # userdel reports a busy account with status 8.
        deadline = time.monotonic() + 5
        while True:
            result = subprocess.run(
                ["userdel", name], stderr=subprocess.PIPE, text=True, timeout=5
            )
            if result.returncode != 8 or time.monotonic() >= deadline:
                sys.stderr.write(result.stderr)
                if result.returncode == 8:
                    with contextlib.suppress(subprocess.TimeoutExpired):
                        subprocess.run(
                            [
                                "ps",
                                "-u",
                                name,
                                "-U",
                                name,
                                "-o",
                                "pid,ppid,pgid,sid,state,comm",
                            ],
                            stdout=sys.stderr,
                            timeout=2,
                        )
                result.check_returncode()
                break
            time.sleep(0.1)


@contextlib.contextmanager
def process(args, **kwargs):
    child = subprocess.Popen(args, start_new_session=True, **kwargs)
    try:
        yield child
    finally:
        if child.returncode is None:
            with contextlib.suppress(ProcessLookupError):
                os.killpg(child.pid, signal.SIGTERM)
            try:
                child.wait(timeout=3)
            except subprocess.TimeoutExpired:
                os.killpg(child.pid, signal.SIGKILL)
                child.wait(timeout=3)


def wait_for(child, description, ready):
    deadline = time.monotonic() + 10
    while child.poll() is None and time.monotonic() < deadline:
        if ready():
            return
        time.sleep(0.05)
    raise RuntimeError(f"{description} did not become ready (status {child.poll()})")


def keypair(path, user=None):
    subprocess.run(
        ["/usr/bin/ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", str(path)],
        check=True,
        timeout=5,
    )
    if user:
        os.chown(path, user.pw_uid, user.pw_gid)
    return path.with_suffix(".pub").read_text().strip()


def smoke(root, user, version):
    home = Path(user.pw_dir)
    daemon_socket = home / "daemon.sock"
    host_public = keypair(root / "host_key")
    client_public = keypair(home / "client_key", user)
    wrong_public = keypair(home / "wrong_key", user)
    (home / "authorized_keys").write_text(f"restrict,port-forwarding {client_public}\n")
    (home / "authorized_keys").chmod(0o644)

    sshd_config = root / "sshd_config"
    sshd_config.write_text(
        f"""HostKey {root / "host_key"}
AuthorizedKeysFile {home / "authorized_keys"}
AllowUsers {user.pw_name}
AuthenticationMethods publickey
PasswordAuthentication no
KbdInteractiveAuthentication no
PermitRootLogin no
# The fixture does not need login sessions or a systemd user manager.
UsePAM no
# OpenSSH 9.6 also uses this setting to authorize local Unix-socket forwards.
AllowTcpForwarding local
AllowStreamLocalForwarding local
AllowAgentForwarding no
X11Forwarding no
MaxSessions 0
"""
    )

    known_hosts = root / "known_hosts"
    client_config = root / "ssh_config"
    # The CLI invokes ssh by name. Supply only the config path and execute real OpenSSH.
    ssh = root / "ssh"
    ssh.write_text(f'#!/bin/sh\nexec /usr/bin/ssh -F "{client_config}" "$@"\n')
    ssh.chmod(0o755)
    run_as_user = {
        "user": user.pw_uid,
        "group": user.pw_gid,
        "extra_groups": [],
        "cwd": home,
        "env": {"HOME": str(home), "PATH": f"{root}:/usr/bin:/bin", "LC_ALL": "C"},
    }

    def ping(host_key, identity):
        known_hosts.write_text(f"[127.0.0.1]:{port} {host_key}\n")
        client_config.write_text(
            f"""Host *
    BatchMode yes
    ConnectTimeout 3
    StrictHostKeyChecking yes
    UpdateHostKeys no
    UserKnownHostsFile {known_hosts}
    GlobalKnownHostsFile /dev/null
    IdentityFile {home / identity}
    IdentitiesOnly yes
    IdentityAgent none
"""
        )
        with process(
            ["/usr/bin/daedalus-ctl", "--socket", endpoint, "ping"],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            **run_as_user,
        ) as child:
            connection, _ = listener.accept()
            # Inetd mode ties each connection's sshd to this subprocess group.
            with (
                connection,
                process(
                    ["/usr/sbin/sshd", "-i", "-e", "-f", str(sshd_config)],
                    stdin=connection,
                    stdout=connection,
                    stderr=sshd_log,
                ) as sshd,
            ):
                # Only sshd should keep the server side of the connection open.
                connection.close()
                output, error = child.communicate(timeout=15)
                sshd.wait(timeout=3)
                return child.returncode, output, error

    daemon_args = [
        "/usr/bin/daedalusd",
        "--socket",
        str(daemon_socket),
        "--runtime-dir",
        str(home / "runtime"),
        "--events-socket",
        str(home / "events.sock"),
        "--state-file",
        str(home / "state.json"),
    ]
    with contextlib.ExitStack() as stack:
        daemon_log = stack.enter_context((root / "daemon.log").open("w"))
        sshd_log = stack.enter_context((root / "sshd.log").open("w"))
        listener = stack.enter_context(socket.socket())
        listener.bind(("127.0.0.1", 0))
        listener.listen()
        listener.settimeout(10)
        port = listener.getsockname()[1]
        endpoint = f"ssh://{user.pw_name}@127.0.0.1:{port}{daemon_socket}"
        daemon = stack.enter_context(
            process(
                daemon_args, stdout=daemon_log, stderr=subprocess.STDOUT, **run_as_user
            )
        )
        wait_for(daemon, "Installed daemon", daemon_socket.is_socket)

        code, output, error = ping(host_public, "client_key")
        if code != 0 or not output.startswith(f"daedalusd v{version} ("):
            raise RuntimeError(f"SSH Ping failed with exit {code}: {output}{error}")
        print(f"Installed daemon answered over SSH: {output.strip()}")

        for host_key, identity, expected in [
            (wrong_public, "client_key", "Host key verification failed"),
            (host_public, "wrong_key", "Permission denied (publickey)"),
        ]:
            code, output, error = ping(host_key, identity)
            if (
                code == 0
                or output
                or "ssh tunnel to " not in error
                or expected not in error
            ):
                raise RuntimeError(
                    f"Expected {expected!r}, got exit {code}: {output}{error}"
                )
            print(f"Installed CLI reported: {expected}")


def check_dae():
    # dae is the short agent command: --help under that name is the agent help.
    result = subprocess.run(
        ["/usr/bin/dae", "--help"], capture_output=True, text=True, timeout=10
    )
    help_text = result.stdout
    agent_help = "Usage: dae agent" in help_text and "inbox" in help_text
    if result.returncode != 0 or not agent_help:
        raise RuntimeError(
            f"/usr/bin/dae --help is not the agent help: {help_text} {result.stderr}"
        )


def main(version):
    check_dae()
    # Keep the socket path short and make the fixture's readable config accessible
    # to the temporary user while its keys and runtime stay in its private home.
    with tempfile.TemporaryDirectory(prefix="dd-pkg-ssh-", dir="/tmp") as directory:
        root = Path(directory)
        root.chmod(0o755)
        try:
            with fixture_user(root / "home") as user:
                smoke(root, user, version)
        except Exception:
            for log in (root / "daemon.log", root / "sshd.log"):
                if log.exists():
                    print(f"--- {log.name} ---\n{log.read_text()}", file=sys.stderr)
            raise


if __name__ == "__main__":
    if len(sys.argv) != 2 or os.geteuid() != 0:
        sys.exit("Usage: sudo python3 packaging/test-linux-installed-ssh.py VERSION")
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    main(sys.argv[1])
