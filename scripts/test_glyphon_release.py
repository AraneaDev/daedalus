"""Test the weekly glyphon check without invoking Cargo or the network."""

import contextlib
import io
import json
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from glyphon_release import LOCK, MANIFEST, PIN, main

ORIGINAL = f"[workspace.dependencies]\n{PIN}\n"
GRAPH = """[[package]]
name = "glyphon"
version = "0.12.0"
source = "git+example"
dependencies = ["wgpu"]

[[package]]
name = "wgpu"
version = "31.0.1"
source = "registry+example"

[[package]]
name = "daedalus-ui"
dependencies = ["glyphon", "wgpu"]
"""


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        self.enterContext(
            contextlib.chdir(self.enterContext(tempfile.TemporaryDirectory()))
        )
        MANIFEST.write_text(ORIGINAL)
        LOCK.write_text(GRAPH)
        self.stdout = self.enterContext(contextlib.redirect_stdout(io.StringIO()))
        self.index = self.enterContext(patch("urllib.request.urlopen"))
        self.cargo = self.enterContext(patch("subprocess.run"))
        self.index.return_value = io.StringIO(
            "\n".join(
                json.dumps({"vers": version, "yanked": version == "1.0.0"})
                for version in [
                    "0.12.0",
                    "0.12.9",
                    "1.0.0",
                    "0.11.0",
                    "0.12.10",
                    "2.0.0-rc.1",
                ]
            )
        )

    def test_removed_pin_skips_network(self):
        MANIFEST.write_text('glyphon = "0.13.0"\n')
        main()
        self.index.assert_not_called()
        self.cargo.assert_not_called()
        self.assertEqual(self.stdout.getvalue(), "")

    def test_retry_older_release_with_original_lock(self):
        versions = iter(["0.12.10", "0.12.9"])

        def resolve(command, **kwargs):
            self.assertEqual(command[:2], ["cargo", "metadata"])
            self.assertEqual(LOCK.read_text(), GRAPH)
            version = next(versions)
            self.assertIn(f'glyphon = "={version}"', MANIFEST.read_text())
            graph = GRAPH.replace("0.12.0", version).replace("git+", "registry+")
            if version == "0.12.10":
                graph += (
                    '[[package]]\nname="wgpu"\nversion="32.0.0"\nsource="registry+x"'
                )
            LOCK.write_text(graph)
            return subprocess.CompletedProcess(command, 0)

        self.cargo.side_effect = resolve
        main()
        self.assertEqual(self.stdout.getvalue(), "0.12.9\n")
        self.assertEqual(
            MANIFEST.read_text(), ORIGINAL.replace(PIN, 'glyphon = "0.12.9"')
        )
        self.assertIn('version = "0.12.9"', LOCK.read_text())

    def test_reject_changed_wgpu_or_missing_direct_edge(self):
        def resolve(command, **kwargs):
            version = MANIFEST.read_text().split('"=')[1].split('"')[0]
            graph = GRAPH.replace("0.12.0", version).replace("git+", "registry+")
            if version == "0.12.10":
                graph = graph.replace("31.0.1", "31.0.2")
            else:
                graph = graph.replace('["wgpu"]', "[]")
            LOCK.write_text(graph)
            return subprocess.CompletedProcess(command, 0)

        self.cargo.side_effect = resolve
        main()
        self.assertEqual(self.cargo.call_count, 2)
        self.assertEqual(self.stdout.getvalue(), "")
        self.assertEqual(MANIFEST.read_text(), ORIGINAL)
        self.assertEqual(LOCK.read_text(), GRAPH)

    def test_download_failure_restores_files_and_fails(self):
        def fail(command, **kwargs):
            LOCK.write_text("changed")
            return subprocess.CompletedProcess(command, 101, stderr="download failed")

        self.cargo.side_effect = fail
        with self.assertRaisesRegex(SystemExit, "download failed"):
            main()
        self.assertEqual(MANIFEST.read_text(), ORIGINAL)
        self.assertEqual(LOCK.read_text(), GRAPH)
        self.assertEqual(self.stdout.getvalue(), "")
