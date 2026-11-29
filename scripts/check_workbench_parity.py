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
SURFACES = ("native", "browser", "typed")


def passing_tests(output: str) -> set[str]:
    rust_names = set(RUST_PASS.findall(output))
    rust_names.update(name.rsplit("::", 1)[-1] for name in list(rust_names))
    return rust_names | {
        name for name in TAP_PASS.findall(output) if not TAP_DIRECTIVE.search(name)
    }


def check(
    catalog: dict, rows: list[dict[str, str]], executed: dict[str, set[str]]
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
            elif test not in executed.get(surface, set()):
                failures.append(f"{action} {surface} scenario did not pass: {test}")
    return failures


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("catalog", type=Path)
    parser.add_argument("matrix", type=Path)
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
    failures = check(catalog, rows, executed)
    for failure in failures:
        print(failure, file=sys.stderr)
    if failures:
        return 1
    print(f"Verified {len(rows)} workbench actions")
    return 0


if __name__ == "__main__":
    sys.exit(main())
