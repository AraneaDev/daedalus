import unittest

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
            check(self.catalog, [], set()), ["Missing action terminal.close"]
        )

    def test_missing_surface_scenario_fails(self):
        del self.row["native_test"]
        self.assertEqual(
            check(
                self.catalog, [self.row], {"browser closes a terminal", "typed_close"}
            ),
            ["terminal.close has no native scenario"],
        )

    def test_ignores_failed_and_ignored_scenarios(self):
        output = (
            "test terminal::native_close ... ignored\n"
            "test terminal::typed_close ... ok\n"
            "not ok 1 - browser closes a terminal\n"
        )
        self.assertEqual(
            check(self.catalog, [self.row], passing_tests(output)),
            [
                "terminal.close native scenario did not pass: native_close",
                "terminal.close browser scenario did not pass: "
                "browser closes a terminal",
            ],
        )

    def test_accepts_a_complete_mapping_with_passing_scenarios(self):
        output = (
            "test terminal::native_close ... ok\n"
            "test terminal::typed_close ... ok\n"
            "ok 1 - browser closes a terminal\n"
        )
        self.assertFalse(check(self.catalog, [self.row], passing_tests(output)))

    def test_ignores_tap_skip_and_todo_directives(self):
        output = (
            "ok 1 - skipped without a display # SKIP chromium unavailable\n"
            "ok 2 - skipped without a reason # SKIP\n"
            "ok 3 - unfinished scenario # TODO\n"
            "ok 4 - displays ticket #72\n"
        )
        self.assertEqual(passing_tests(output), {"displays ticket #72"})


if __name__ == "__main__":
    unittest.main()
