"""Forward only a provider's SessionStart UUID to Daedalus over local IPC."""

import json
import os
import re
import socket
import sys
import uuid


def main():
    token = os.environ.get("DAEDALUS_SESSION_TOKEN")
    if not token:
        return
    args = sys.argv[1:]
    if len(args) == 3 and args[-1] == "--managed-v1":
        args.pop()
    provider, endpoint = args
    if provider not in ("codex", "claude"):
        raise ValueError
    event = json.load(sys.stdin)
    if event.get("hook_event_name") != "SessionStart":
        return
    session = event["session_id"]
    identifier = uuid.UUID(session)
    if not identifier.int or str(identifier) != session.lower():
        return
    report = {
        "kind": "agent_session",
        "workspace_id": os.environ["DAEDALUS_WORKSPACE_ID"],
        "pane_id": os.environ["DAEDALUS_PANE_ID"],
        "provider": provider,
        "session_id": session,
        "token": token,
    }
    message = (json.dumps(report) + "\n").encode()
    if os.name == "nt":
        endpoint = endpoint.replace("/", "\\")
        if not re.fullmatch(r"\\\\\.\\pipe\\[\w.-]+", endpoint):
            raise ValueError
        with open(endpoint, "r+b", buffering=0) as pipe:
            pipe.write(message)
    else:
        with socket.socket(socket.AF_UNIX) as client:
            client.settimeout(1)
            client.connect(endpoint)
            client.sendall(message)


if __name__ == "__main__":
    try:
        main()
    except (AttributeError, KeyError, TypeError, ValueError, OSError, RecursionError):
        # Hook stderr must never contain a token, provider input or transcript.
        print("Daedalus could not report this session.", file=sys.stderr)
