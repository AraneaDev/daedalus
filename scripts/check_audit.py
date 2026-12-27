"""Fail on RustSec vulnerabilities, yanks and new informational advisories."""

import hashlib
import json
import subprocess
import sys
from pathlib import Path

# Reviewed transitive warnings. A version change requires a fresh review.
# glyphon 0.12 calls pop_lru, not the affected pop operation.
# Font loading and the Linux accessibility adapter require the other four crates.
REVIEWED = {
    ("unsound", "RUSTSEC-2026-0253", "lru", "0.16.4"),
    ("unmaintained", "RUSTSEC-2026-0192", "ttf-parser", "0.25.1"),
    ("unmaintained", "RUSTSEC-2026-0371", "zbus_names", "4.3.5"),
    ("unmaintained", "RUSTSEC-2026-0370", "zvariant", "5.15.1"),
    ("unmaintained", "RUSTSEC-2026-0372", "zvariant_derive", "5.15.1"),
}


def audit() -> int:
    """Keep every warning visible and propagate database or vulnerability failures."""
    result = subprocess.run(
        ["cargo", "audit", "--json"], stdout=subprocess.PIPE, check=False
    )
    if not result.stdout:
        return result.returncode or 1
    status = check_report(json.loads(result.stdout))
    return result.returncode or status or audit_accessibility_source()


def audit_accessibility_source() -> int:
    """Cargo skips local crates. Also audit the original release against the same DB."""
    root = Path("vendor/zbus")
    digest = hashlib.sha256()
    lock = root / "upstream.lock"
    for path in [root / "Cargo.toml", lock, *sorted(root.rglob("*.rs"))]:
        digest.update(path.relative_to(root).as_posix().encode() + b"\0")
        digest.update(path.read_bytes().replace(b"\r\n", b"\n") + b"\0")
    if digest.hexdigest() != (
        "08a0b6433ca81ddb636cdeb772e14a6d117f356a6fa62eda32644f9c356cb1a4"
    ):
        print("Review the changed zbus backport before accepting it.", file=sys.stderr)
        return 1
    result = subprocess.run(
        ["cargo", "audit", "--no-fetch", "--json", "--file", str(lock)],
        stdout=subprocess.PIPE,
        check=False,
    )
    if not result.stdout or result.returncode not in (0, 1):
        return result.returncode or 1
    report = json.loads(result.stdout)
    if not result.returncode:
        return check_report(report)
    if matches_backport(report):
        print("zbus 5.19.0: local fix for RUSTSEC-2026-0724 verified", file=sys.stderr)
        return 0
    check_report(report)
    return result.returncode


def matches_backport(report: dict) -> bool:
    """Only for the original archive. The project lockfile never gets exceptions."""
    findings = report["vulnerabilities"]
    if report["warnings"] or not findings["found"] or len(findings["list"]) != 1:
        return False
    finding = findings["list"][0]
    return (
        finding["package"]["name"] == "zbus"
        and finding["package"]["version"] == "5.19.0"
        and finding["advisory"]["id"] == "RUSTSEC-2026-0724"
    )


def check_report(report: dict) -> int:
    """Apply the exact-version warning policy to one cargo audit report."""
    failed = report["vulnerabilities"]["found"]
    for vulnerability in report["vulnerabilities"]["list"]:
        advisory = vulnerability["advisory"]
        print(f"{advisory['id']} {advisory['title']}", file=sys.stderr)
    for kind, warnings in report["warnings"].items():
        for warning in warnings:
            advisory = warning.get("advisory") or {}
            package = warning["package"]
            key = (kind, advisory.get("id"), package["name"], package["version"])
            reviewed = key in REVIEWED
            print("reviewed" if reviewed else "new", *key, file=sys.stderr)
            failed |= not reviewed
    return int(failed)


if __name__ == "__main__":
    sys.exit(audit())
