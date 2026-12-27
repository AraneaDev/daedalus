"""Fixed SSH command. Only the authenticated child pipes carry RPC or package data."""

import json
import signal
import socket
import subprocess
import sys

reader = sys.stdin.buffer
writer = sys.stdout.buffer


def send(data):
    remaining = memoryview(data)
    while remaining:
        written = writer.write(remaining)
        if not written:
            raise EOFError
        remaining = remaining[written:]


def exact(stream, size):
    data = bytearray()
    while len(data) < size:
        chunk = stream.read(size - len(data))
        if not chunk:
            raise EOFError
        data.extend(chunk)
    return data


def relay(destination):
    try:
        if destination.startswith("/"):
            peer = socket.socket(socket.AF_UNIX)
            peer.settimeout(5)
            peer.connect(destination)
        else:
            host, port = destination.rsplit(":", 1)
            host = host.strip("[]")
            if host not in ("localhost", "127.0.0.1", "::1"):
                raise ValueError
            peer = socket.create_connection((host, int(port)), timeout=5)
    except OSError:
        send(b"N")
        return
    with peer, peer.makefile("rb") as stream:
        send(b"Y")
        for _ in range(3):  # optional authentication, ping, zero-length end marker
            header = exact(reader, 4)
            size = int.from_bytes(header, "big")
            if size == 0:
                return
            if size > 16777216:
                raise ValueError
            peer.sendall(header + exact(reader, size))
            header = exact(stream, 4)
            size = int.from_bytes(header, "big")
            if not 0 < size <= 16777216:
                raise ValueError
            send(header + exact(stream, size))
        raise ValueError


def receive():
    signal.alarm(120)
    data = reader.readline(16384)
    signal.alarm(0)
    if not data.endswith(b"\n"):
        raise EOFError
    return json.loads(data)


def package(approved):
    args, script = receive()
    if len(args) != (5 if approved else 1):
        raise ValueError
    with subprocess.Popen(
        ["bash", "-s", "--", *args],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
    ) as child:
        child.stdin.write(script.encode())
        child.stdin.close()
        output = child.stdout.read(512)
        if len(output) >= 512:
            child.kill()
            raise ValueError
        status = child.wait()
    send(bytes([status]) + len(output).to_bytes(2, "big") + output)
    if status:
        sys.exit(0)


send(b"ready\n")
relay(receive())
package(False)
package(True)
relay(receive())
