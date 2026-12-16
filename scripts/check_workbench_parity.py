#!/usr/bin/env python3
"""Require a mapped, passing action scenario on each workbench surface."""

import argparse
import csv
import json
import re
import sys
from collections import Counter
from pathlib import Path

RUST_PASS = re.compile(r"^test (.+) \.\.\. ok$", re.MULTILINE)
TAP_PASS = re.compile(r"^ok \d+ - (.+)$", re.MULTILINE)
TAP_DIRECTIVE = re.compile(r"\s+#\s+(?:skip|todo)(?:\s|$)", re.IGNORECASE)
BROWSER_TEST_FILE = re.compile(r".+\.(?:cjs|js|mjs)")
SURFACES = ("native", "browser", "typed")
FRAMED_ACTIONS = {
    "app.open_editor",
    "app.open_url",
    "automation.lifetime",
    "automation.rule",
    "automation.saved",
    "automation.status",
    "changes.list",
    "changes.commit_all",
    "changes.diff",
    "file.pick_save",
    "files.list",
    "files.preview",
    "feedback.draft",
    "notification.show",
    "pane.view",
    "recovery.clear",
    "recovery.discard",
    "recovery.group",
    "recovery.history",
    "recovery.list",
    "recovery.open",
    "setup.launch_assignment",
    "setup.launch_reviewed",
    "setup.save_and_launch",
    "terminal.move_pane",
    "terminal.new_shell",
    "terminal.paste_image",
    "terminal.place_pane",
    "terminal.records",
    "terminal.save_records",
    "terminal.save_tasks",
    "terminal.task_trees",
    "terminal.save_task_trees",
    "terminal.tasks",
    "terminal.resize",
    "terminal.set_pinned",
    "terminal.take_resize_ownership",
}


def passing_tests(output: str) -> set[str]:
    rust_names = set(RUST_PASS.findall(output))
    rust_names.update(name.rsplit("::", 1)[-1] for name in list(rust_names))
    return rust_names | {
        name for name in TAP_PASS.findall(output) if not TAP_DIRECTIVE.search(name)
    }


def check(
    catalog: dict,
    rows: list[dict[str, str]],
    executed: dict[str, set[str]],
    evidence: set[tuple[str, str]],
) -> list[str]:
    expected = {entry["id"] for entry in catalog["actions"]}
    counts = Counter(row["action"] for row in rows)
    failures = [
        f"Missing action {action}" for action in sorted(expected - counts.keys())
    ]
    failures.extend(
        f"Undeclared action {action}" for action in sorted(counts.keys() - expected)
    )
    failures.extend(
        f"Duplicate action {action}" for action, count in counts.items() if count > 1
    )
    for row in rows:
        action = row["action"]
        if row.get("precondition") in (None, "", "pending"):
            failures.append(f"{action} has no host precondition")
        if row.get("typed") != action:
            failures.append(f"{action} has no matching typed entry point")
        for surface in SURFACES:
            if row.get(surface) in (None, "", "pending"):
                failures.append(f"{action} has no {surface} control")
            test = row.get(f"{surface}_test")
            if test in (None, "", "pending"):
                failures.append(f"{action} has no {surface} scenario")
            elif surface == "browser" and BROWSER_TEST_FILE.fullmatch(test):
                failures.append(
                    f"{action} browser scenario must name a test, not a file: {test}"
                )
            elif test not in executed.get(surface, set()):
                failures.append(f"{action} {surface} scenario did not pass: {test}")
            elif (
                surface == "typed"
                and action in FRAMED_ACTIONS
                and (test, action) not in evidence
            ):
                failures.append(f"{action} was not exercised by {test}")
    return failures


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("catalog", type=Path)
    parser.add_argument("matrix", type=Path)
    parser.add_argument("--typed-evidence", type=Path, required=True)
    for surface in SURFACES:
        parser.add_argument(f"--{surface}", type=Path, nargs="+", required=True)
    args = parser.parse_args()
    catalog = json.loads(args.catalog.read_text(encoding="utf8"))
    with args.matrix.open(newline="", encoding="utf8") as matrix:
        rows = list(csv.DictReader(matrix, delimiter="\t"))
    executed = {
        surface: {
            test
            for log in vars(args)[surface]
            for test in passing_tests(log.read_text(encoding="utf8"))
        }
        for surface in SURFACES
    }
    evidence = set()
    for trace in args.typed_evidence.glob("*.tsv"):
        for record in trace.read_text(encoding="utf8").splitlines():
            scenario, action = record.split("\t")
            evidence.add((scenario, action))
    failures = check(catalog, rows, executed, evidence)
    for failure in failures:
        print(failure, file=sys.stderr)
    if failures:
        return 1
    print(f"Verified {len(rows)} workbench actions")
    return 0


if __name__ == "__main__":
    sys.exit(main())
