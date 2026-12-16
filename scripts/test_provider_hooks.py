import json
import os
import shlex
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
