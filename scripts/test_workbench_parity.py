import os
import shutil
import subprocess
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from check_workbench_parity import check, passing_tests


class MatrixTest(unittest.TestCase):
    def setUp(self):
        self.catalog = {"actions": [{"id": "terminal.close"}]}
        self.row = {
            "action": "terminal.close",
            "native": "Close terminal",
            "browser": "Close terminal",
            "typed": "terminal.close",
            "precondition": "A live terminal",
            "native_test": "native_close",
            "browser_test": "browser closes a terminal",
            "typed_test": "typed_close",
        }

    def test_missing_action_mapping_fails(self):
        self.assertEqual(
            check(self.catalog, [], {}, set()), ["Missing action terminal.close"]
        )

    def test_missing_surface_scenario_fails(self):
        del self.row["native_test"]
        self.assertEqual(
            check(
                self.catalog,
                [self.row],
                {"browser": {"browser closes a terminal"}, "typed": {"typed_close"}},
                set(),
            ),
            ["terminal.close has no native scenario"],
        )

    def test_ignores_failed_and_ignored_scenarios(self):
        executed = {
            "native": passing_tests("test terminal::native_close ... ignored\n"),
            "typed": passing_tests("test terminal::typed_close ... ok\n"),
            "browser": passing_tests("not ok 1 - browser closes a terminal\n"),
        }
        self.assertEqual(
            check(self.catalog, [self.row], executed, set()),
            [
                "terminal.close native scenario did not pass: native_close",
                "terminal.close browser scenario did not pass: "
                "browser closes a terminal",
            ],
        )

    def test_accepts_a_complete_mapping_with_passing_scenarios(self):
        executed = {
            "native": passing_tests("test terminal::native_close ... ok\n"),
            "typed": passing_tests("test terminal::typed_close ... ok\n"),
            "browser": passing_tests("ok 1 - browser closes a terminal\n"),
        }
        self.assertFalse(check(self.catalog, [self.row], executed, set()))

    def test_passing_browser_file_cannot_satisfy_an_action(self):
        for suite in (
            "scripts/tests/workbench_browser.cjs",
            "scripts/tests/workbench_browser blank.cjs",
        ):
            with self.subTest(suite=suite):
                row = {**self.row, "browser_test": suite}
                executed = {
                    "native": passing_tests("test terminal::native_close ... ok\n"),
                    "typed": passing_tests("test terminal::typed_close ... ok\n"),
                    "browser": passing_tests(
                        f"# Subtest: {suite}\nok 1 - {suite}\n"
                        "# Subtest: unrelated browser scenario\n"
                        "ok 2 - unrelated browser scenario\n"
                    ),
                }
                self.assertEqual(
                    check(self.catalog, [row], executed, set()),
                    [
                        "terminal.close browser scenario must name a test, not a file: "
                        f"{suite}"
                    ],
                )

    def test_requires_the_framed_action_in_the_mapped_passing_scenario(self):
        catalog = {"actions": [{"id": "terminal.resize"}]}
        row = {**self.row, "action": "terminal.resize", "typed": "terminal.resize"}
        executed = {
            "native": {self.row["native_test"]},
            "browser": {self.row["browser_test"]},
            "typed": {"typed_close", "different_passing_scenario"},
        }
        evidence = {("typed_close", "terminal.resize")}
        self.assertFalse(check(catalog, [row], executed, evidence))
        row["typed_test"] = "different_passing_scenario"
        self.assertEqual(
            check(catalog, [row], executed, evidence),
            ["terminal.resize was not exercised by different_passing_scenario"],
        )
        self.assertEqual(
            check(catalog, [row], executed, set()),
            ["terminal.resize was not exercised by different_passing_scenario"],
        )

    def test_ignores_tap_skip_and_todo_directives(self):
        output = (
            "ok 1 - skipped without a display # SKIP chromium unavailable\n"
            "ok 2 - skipped without a reason # SKIP\n"
            "ok 3 - unfinished scenario # TODO\n"
            "ok 4 - displays ticket #72\n"
        )
        self.assertEqual(passing_tests(output), {"displays ticket #72"})

    def test_requires_scenarios_to_run_on_their_mapped_surface(self):
        native = passing_tests("test terminal::native_close ... ok\n")
        browser = passing_tests("ok 1 - browser closes a terminal\n")
        typed = passing_tests("test terminal::typed_close ... ok\n")
        result = check(
            self.catalog,
            [self.row],
            {"native": typed, "browser": browser, "typed": native},
            set(),
        )
        self.assertEqual(
            result,
            [
                "terminal.close native scenario did not pass: native_close",
                "terminal.close typed scenario did not pass: typed_close",
            ],
        )


@unittest.skipUnless(os.name == "posix" and shutil.which("bash"), "requires Bash")
class ParityCleanupTest(unittest.TestCase):
    def test_removes_owned_scratch_and_build_directory_on_failure(self):
        self.check_cleanup(retain_target=False)

    def test_preserves_supplied_build_directory_on_failure(self):
        self.check_cleanup(retain_target=True)

    def check_cleanup(self, *, retain_target):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            cargo = root / "cargo"
            cargo.write_text(
                "#!/bin/sh\n"
                'mkdir -p "$CARGO_TARGET_DIR"\n'
                'touch "$CARGO_TARGET_DIR/build-output"\n'
                'printf "%s\n" "$TMPDIR" "$CARGO_TARGET_DIR" > "$PARITY_TEST_PATHS"\n'
                "exit 37\n"
            )
            cargo.chmod(0o755)
            paths = root / "paths"
            env = {
                **os.environ,
                "PATH": f"{root}{os.pathsep}{os.environ['PATH']}",
                "TMPDIR": str(root),
                "PARITY_TEST_PATHS": str(paths),
            }
            env.pop("CARGO_TARGET_DIR", None)
            if retain_target:
                env["CARGO_TARGET_DIR"] = str(root / "shared-target")
            script = Path(__file__).with_name("check-workbench-parity.sh")
            result = subprocess.run(["bash", script], env=env, capture_output=True)
            self.assertEqual(result.returncode, 37, result.stderr.decode())
            scratch, target = map(Path, paths.read_text().splitlines())
            self.assertFalse(scratch.exists())
            self.assertEqual((target / "build-output").exists(), retain_target)


if __name__ == "__main__":
    unittest.main()
