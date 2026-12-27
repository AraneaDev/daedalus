import json
import os
import shlex
import subprocess
import sys
import tempfile
import unittest
from functools import partial
from pathlib import Path

from provider_hooks import update


@unittest.skipUnless(os.name == "posix", "uses a Unix domain socket")
class ProviderHooks(unittest.TestCase):
    def test_exact_ownership_and_repeat_updates(self):
        for provider in ("codex", "claude"):
            with self.subTest(provider=provider), tempfile.TemporaryDirectory() as root:
                path = Path(root) / "settings.json"
                endpoint = str(path.parent / "events with ' spaces.sock")

                run = partial(update, path, provider, endpoint)

                self.assertFalse(run("status"))
                self.assertFalse(run("remove"))
                self.assertFalse(path.exists())
                user = {"hooks": [{"type": "command", "command": "my-hook"}]}
                original = {"theme": "dark", "hooks": {"SessionStart": [user]}}
                path.write_text(json.dumps(original))
                self.assertTrue(run("install"))
                raw = path.read_bytes()
                self.assertTrue(run("status"))
                self.assertTrue(run("install"))
                self.assertEqual(raw, path.read_bytes())
                hooks = json.loads(raw)["hooks"]["SessionStart"]
                self.assertEqual(len(hooks), 2)
                command = shlex.split(hooks[1]["hooks"][0]["command"])
                self.assertEqual(command[-3:], [provider, endpoint, "--managed-v1"])
                self.assertFalse(run("remove"))
                self.assertFalse(run("remove"))
                self.assertEqual(json.loads(path.read_bytes()), original)

    def test_refuse_malformed_or_ambiguous_settings(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "settings.json"
            for text in ("", '{"hooks":1,"hooks":{}}', '{"hooks":{"SessionStart":{}}}'):
                path.write_text(text)
                with self.assertRaises(ValueError):
                    update(path, "codex", "/tmp/events.sock", "install")
                self.assertEqual(path.read_text(), text)


class HookRoundtrip(unittest.TestCase):
    def test_provider_hook_roundtrip(self):
        for provider in ("codex", "claude"):
            for platform, prefix in (("posix", "/tmp/"), ("nt", "\\\\.\\pipe\\")):
                with self.subTest(provider=provider, platform=platform):
                    self.check_roundtrip(provider, platform, prefix)

    def check_roundtrip(self, provider, platform, prefix):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "settings.json"
            original = (
                b'{\r\n"other" : 1e1, "h\\u006foks": {"SessionStart" : [ '
                b'{"hooks": [{"type":"command","command":"echo  old"}]}  ] }}\r\n'
            )
            path.write_bytes(original)
            run = partial(update, path, provider, platform=platform)
            current = prefix + "daedalus-old"
            new = prefix + "daedalus-new"
            self.assertTrue(run(current, "install"))
            raw = path.read_bytes()
            self.assertTrue(run(current, "install"))
            self.assertTrue(run(current, "status"))
            self.assertEqual(raw, path.read_bytes())
            for action in ("status", "install"):
                with self.assertRaisesRegex(ValueError, "different endpoint.*update"):
                    run(new, action)
                self.assertEqual(raw, path.read_bytes())
            self.assertTrue(run(new, "update"))
            replaced = path.read_bytes()
            self.assertTrue(run(new, "status"))
            self.assertEqual(replaced, path.read_bytes())
            self.assertIn(b"daedalus-new", replaced)
            self.assertNotIn(b"daedalus-old", replaced)
            self.assertIn(original[: original.rindex(b"}  ]") + 1], replaced)
            self.assertTrue(run(new, "update"))
            self.assertEqual(replaced, path.read_bytes())
            self.assertFalse(run(new, "remove"))
            self.assertFalse(run(new, "remove"))
            self.assertFalse(run(new, "status"))
            self.assertEqual(path.read_bytes(), original)

    def test_status_directs_endpoint_mismatch_to_update(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "settings.json"
            prefix = "\\\\.\\pipe\\" if os.name == "nt" else "/tmp/"
            update(path, "codex", prefix + "private-old", "install")
            result = subprocess.run(
                [
                    sys.executable,
                    "-I",
                    str(Path(__file__).with_name("provider_hooks.py")),
                    "status",
                    "codex",
                    "--settings",
                    str(path),
                    "--socket",
                    prefix + "private-new",
                ],
                capture_output=True,
                text=True,
                timeout=5,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(result.stdout, "")
            self.assertRegex(result.stderr, "different endpoint.*update")
            self.assertNotIn("private-", result.stderr)

    def test_unsafe_windows_endpoints(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "settings.json"
            for endpoint in (
                r"\\remote\pipe\events",
                r"\\.\pipe\..\events",
                r"\\.\pipe\events%PATH%",
                r'\\.\pipe\events" & echo unsafe',
            ):
                with self.subTest(endpoint=endpoint), self.assertRaises(ValueError):
                    update(path, "codex", endpoint, "install", platform="nt")
                self.assertFalse(path.exists())

    def test_preserve_ambiguous_entries(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "settings.json"
            run = partial(update, path, "codex", "/tmp/test", platform="posix")
            run("install")
            group = json.loads(path.read_bytes())["hooks"]["SessionStart"][0]
            modified = {**group, "matcher": "startup"}
            for groups in ([group, group], [modified]):
                raw = json.dumps({"hooks": {"SessionStart": groups}}).encode()
                path.write_bytes(raw)
                for action in ("install", "update", "remove"):
                    with self.assertRaises(ValueError):
                        run(action)
                    self.assertEqual(path.read_bytes(), raw)


if __name__ == "__main__":
    unittest.main()
