"""Manage the local SessionStart reporter without replacing other provider hooks."""

import argparse
import contextlib
import json
import os
import shlex
import sys
import tempfile
from pathlib import Path


def unique_object(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("duplicate JSON keys")
    return result


def definition(provider, endpoint):
    reporter = Path(__file__).resolve().with_name("report-agent-session.py")
    if os.name != "posix" or not Path(endpoint).is_absolute():
        raise ValueError("use an absolute Unix socket path on a POSIX host")
    command = shlex.join(
        [sys.executable, "-I", str(reporter), provider, endpoint, "--managed-v1"]
    )
    return {
        "matcher": "startup|resume",
        "hooks": [{"type": "command", "command": command}],
    }


def read_settings(path):
    if path.is_symlink() or (path.exists() and not path.is_file()):
        raise ValueError("expected a regular settings file")
    try:
        return path.read_bytes()
    except FileNotFoundError:
        return None


def update(path, provider, endpoint, action):
    if (
        action == "install"
        and not Path(__file__).with_name("report-agent-session.py").is_file()
    ):
        raise ValueError("place report-agent-session.py beside this manager")
    managed = definition(provider, endpoint)
    original = read_settings(path)
    config = (
        json.loads(original, object_pairs_hook=unique_object)
        if original is not None
        else {}
    )
    if not isinstance(config, dict) or not isinstance(config.get("hooks", {}), dict):
        raise ValueError("expected a settings object with a hooks object")
    groups = config.setdefault("hooks", {}).setdefault("SessionStart", [])
    if not isinstance(groups, list):
        raise ValueError("expected a SessionStart array")
    installed = managed in groups
    if action == "status" or installed == (action == "install"):
        return installed
    if action == "install":
        groups.append(managed)
    else:
        groups.remove(managed)
    payload = json.dumps(config, indent=2, ensure_ascii=False, allow_nan=False) + "\n"
    path.parent.mkdir(parents=True, exist_ok=True)
    with contextlib.ExitStack() as cleanup:
        with tempfile.NamedTemporaryFile(
            mode="w", encoding="utf-8", dir=path.parent, delete=False
        ) as file:
            tmp = Path(file.name)
            cleanup.callback(tmp.unlink, missing_ok=True)
            file.write(payload)
            file.flush()
            os.fsync(file.fileno())
        if read_settings(path) != original:
            raise ValueError("settings changed during update")
        tmp.replace(path)
    return action == "install"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["install", "status", "remove"])
    parser.add_argument("provider", choices=["codex", "claude"])
    parser.add_argument("--settings", type=Path, required=True)
    parser.add_argument("--socket", required=True)
    args = parser.parse_args()
    try:
        installed = update(args.settings, args.provider, args.socket, args.action)
    except (OSError, ValueError) as error:
        parser.error(str(error))
    print(args.provider, "SessionStart", "installed" if installed else "absent")


if __name__ == "__main__":
    main()
