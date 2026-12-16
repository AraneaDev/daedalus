"""Exercise the actual SessionStart command with a local events socket."""

import json
import os
import socket
import subprocess
import sys
import tempfile
import unittest
import uuid
from pathlib import Path


@unittest.skipUnless(os.name == "posix", "uses a Unix domain socket")
class ReportAgentSession(unittest.TestCase):
    def test_only_session_metadata_reaches_the_daemon(self):
        for provider in ("codex", "claude"):
            with self.subTest(provider=provider), tempfile.TemporaryDirectory() as root:
                endpoint = str(Path(root) / "events.sock")
                env = {
                    "DAEDALUS_WORKSPACE_ID": str(uuid.uuid4()),
                    "DAEDALUS_PANE_ID": str(uuid.uuid4()),
                    "DAEDALUS_SESSION_TOKEN": str(uuid.uuid4()),
                }
                event = {
                    "hook_event_name": "SessionStart",
                    "source": "startup",
                    "session_id": str(uuid.uuid4()),
                    "cwd": "/private/project",
                    "transcript_path": "/private/log.jsonl",
                    "model": "private-model",
                }
                with socket.socket(socket.AF_UNIX) as server:
                    server.bind(endpoint)
                    server.listen(1)
                    server.settimeout(3)
                    result = subprocess.run(
                        [
                            sys.executable,
                            "-I",
                            str(Path(__file__).with_name("report-agent-session.py")),
                            provider,
                            endpoint,
                            *(["--managed-v1"] if provider == "codex" else []),
                        ],
                        input=json.dumps(event),
                        text=True,
                        capture_output=True,
                        env=env,
                        check=True,
                        timeout=5,
                    )
                    self.assertEqual((result.stdout, result.stderr), ("", ""))
                    client, _ = server.accept()
                    with client, client.makefile("rb") as stream:
                        message = stream.read()
                self.assertTrue(message.endswith(b"\n"))
                self.assertEqual(message.count(b"\n"), 1)
                self.assertEqual(
                    json.loads(message),
                    {
                        "kind": "agent_session",
                        "workspace_id": env["DAEDALUS_WORKSPACE_ID"],
                        "pane_id": env["DAEDALUS_PANE_ID"],
                        "provider": provider,
                        "session_id": event["session_id"],
                        "token": env["DAEDALUS_SESSION_TOKEN"],
                    },
                )
