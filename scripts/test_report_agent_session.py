"""Exercise the actual SessionStart command with a local events socket."""

import io
import json
import os
import runpy
import shlex
import socket
import subprocess
import sys
import tempfile
import unittest
import uuid
from pathlib import Path
from unittest.mock import mock_open, patch

from provider_hooks import definition


@unittest.skipUnless(os.name == "posix", "uses a Unix domain socket")
class ReportAgentSession(unittest.TestCase):
    def test_only_session_metadata_reaches_the_daemon(self):
        for provider in ("codex", "claude"):
            with self.subTest(provider=provider), tempfile.TemporaryDirectory() as root:
                endpoint = str(Path(root) / "events ' $test.sock")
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
                    command = definition(provider, endpoint)["hooks"][0]["command"]
                    result = subprocess.run(
                        ["/bin/sh", "-c", command],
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

    def test_invalid_input_is_redacted(self):
        result = subprocess.run(
            [
                sys.executable,
                "-I",
                str(Path(__file__).with_name("report-agent-session.py")),
                "claude",
                "/tmp/unused",
            ],
            input='{"hook_event_name":"SessionStart","session_id":"private-input"}',
            text=True,
            capture_output=True,
            env={"DAEDALUS_SESSION_TOKEN": "private-token"},
            check=True,
            timeout=5,
        )
        self.assertEqual(result.stdout, "")
        self.assertEqual(result.stderr, "Daedalus could not report this session.\n")


class NamedPipeReporter(unittest.TestCase):
    def test_windows_pipe_delivery(self):
        main = runpy.run_path(str(Path(__file__).with_name("report-agent-session.py")))[
            "main"
        ]
        env = {
            "DAEDALUS_WORKSPACE_ID": str(uuid.uuid4()),
            "DAEDALUS_PANE_ID": str(uuid.uuid4()),
            "DAEDALUS_SESSION_TOKEN": str(uuid.uuid4()),
        }
        session = str(uuid.uuid4())
        event = json.dumps(
            {
                "hook_event_name": "SessionStart",
                "session_id": session,
                "prompt": "private",
            }
        )
        endpoint = r"\\.\pipe\daedalus-test-events"
        for provider in ("codex", "claude"):
            with (
                self.subTest(provider=provider),
                patch(
                    "provider_hooks.REPORTER",
                    r"C:\Program Files\Daedalus\report-agent-session.py",
                ),
                patch.object(sys, "executable", r"C:\Python Home\python.exe"),
            ):
                command = definition(provider, endpoint, "nt")["hooks"][0]["command"]
                args = shlex.split(command)
                self.assertEqual(
                    args[:3],
                    [
                        "C:/Python Home/python.exe",
                        "-I",
                        "C:/Program Files/Daedalus/report-agent-session.py",
                    ],
                )
                with (
                    patch.object(os, "name", "nt"),
                    patch.dict(os.environ, env),
                    patch.object(sys, "argv", args[2:]),
                    patch.object(sys, "stdin", io.StringIO(event)),
                    patch("builtins.open", mock_open()) as pipe,
                ):
                    main()
                    pipe.assert_called_once_with(endpoint, "r+b", buffering=0)
                    pipe().write.assert_called_once()
                    message = pipe().write.call_args.args[0]
                    self.assertTrue(message.endswith(b"\n"))
                    self.assertNotIn(b"private", message)
                    self.assertEqual(json.loads(message)["session_id"], session)
                    self.assertEqual(json.loads(message)["provider"], provider)
