"""Manage the local SessionStart reporter without replacing other provider hooks."""

import argparse
import contextlib
import json
import os
import re
import shlex
import sys
import tempfile
from pathlib import Path

REPORTER = Path(__file__).resolve().with_name("report-agent-session.py")
MARKER = "--managed-v1"
WHITESPACE = re.compile(r"\s*")
KEY_SEPARATOR = re.compile(r"\s*:\s*")


class EndpointMismatch(ValueError):
    """The managed command belongs to this installation but uses another socket."""


def unique_object(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("duplicate JSON keys")
    return result


def invalid_constant(_):
    raise ValueError("invalid JSON number")


def definition(provider, endpoint, platform=os.name):
    if provider not in ("codex", "claude"):
        raise ValueError("unsupported provider")
    if platform == "nt":
        if not re.fullmatch(r"\\\\\.\\pipe\\[\w.-]+", endpoint):
            raise ValueError("expected a local named pipe")
        # Forward slashes survive both cmd and Bash parsing. Restore the native
        # pipe spelling in the reporter before opening the endpoint.
        executable, script, pipe = (
            value.replace("\\", "/")
            for value in (sys.executable, str(REPORTER), endpoint)
        )
        if not all(re.fullmatch(r"[\w ./():+-]+", p) for p in (executable, script)):
            raise ValueError(
                "unsupported shell characters in interpreter or script path"
            )
        command = f'"{executable}" -I "{script}" {provider} "{pipe}" {MARKER}'
    elif platform == "posix" and endpoint.startswith("/") and "\0" not in endpoint:
        command = shlex.join(
            [sys.executable, "-I", str(REPORTER), provider, endpoint, MARKER]
        )
    else:
        raise ValueError("expected an absolute Unix socket path")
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


def children(text, start):
    """Locate immediate values in validated JSON without reformatting siblings."""
    decoder = json.JSONDecoder()
    mapping = text[start] == "{"
    cursor = start + 1
    while True:
        cursor = WHITESPACE.match(text, cursor).end()
        if text[cursor] in "]}":
            return
        if mapping:
            _, cursor = decoder.raw_decode(text, cursor)
            cursor = KEY_SEPARATOR.match(text, cursor).end()
        _, end = decoder.raw_decode(text, cursor)
        yield cursor, end
        cursor = WHITESPACE.match(text, end).end()
        if text[cursor] != ",":
            return
        cursor += 1


def managed_index(groups, provider, platform):
    found = None
    for index, group in enumerate(groups):
        if not isinstance(group, dict) or not isinstance(group.get("hooks"), list):
            raise ValueError("expected a SessionStart hook group")
        for hook in group["hooks"]:
            if not isinstance(hook, dict):
                raise ValueError("expected a hook object")
            command = hook.get("command", "")
            if not isinstance(command, str):
                raise ValueError("expected a command string")
            if MARKER not in command or "report-agent-session.py" not in command:
                continue
            args = shlex.split(command)
            if len(args) != 6 or found is not None:
                raise ValueError("ambiguous managed hooks")
            socket = args[4].replace("/", "\\") if platform == "nt" else args[4]
            if group != definition(provider, socket, platform):
                raise ValueError("unexpected managed hook")
            found = index
    return found


def edit(text, provider, endpoint, action, platform):
    managed = definition(provider, endpoint, platform)
    config = json.loads(
        text, object_pairs_hook=unique_object, parse_constant=invalid_constant
    )
    start = len(text) - len(text.lstrip())
    for key in ("hooks", "SessionStart"):
        if not isinstance(config, dict):
            raise ValueError("expected a settings object with a hooks object")
        positions = dict(zip(config, children(text, start), strict=True))
        if key not in config:
            if action != "install":
                return text, False
            value = [managed] if key == "SessionStart" else {"SessionStart": [managed]}
            insert = json.dumps({key: value})[1:-1] + ("," if config else "")
            offset = start + 1
            return text[:offset] + insert + text[offset:], True
        config = config[key]
        start = positions[key][0]
    if not isinstance(config, list):
        raise ValueError("expected a SessionStart array")
    index = managed_index(config, provider, platform)
    installed = index is not None and config[index] == managed
    if index is not None and not installed and action in ("status", "install"):
        raise EndpointMismatch(
            "SessionStart uses a different endpoint. Run update with the new --socket."
        )
    if action == "status" or (installed and action != "remove"):
        return text, installed
    spans = list(children(text, start))
    if index is None:
        if action != "install":
            return text, False
        offset = spans[-1][1] if spans else start + 1
        insert = ("," if spans else "") + json.dumps(managed)
        return text[:offset] + insert + text[offset:], True
    left, right = spans[index]
    if action == "update":
        return text[:left] + json.dumps(managed) + text[right:], True
    if action != "remove" or not installed:
        raise ValueError("different managed hook installed")
    if index:
        left = text.rindex(",", spans[index - 1][1], left)
    elif len(spans) > 1:
        right = text.index(",", right, spans[1][0]) + 1
    return text[:left] + text[right:], False


def update(path, provider, endpoint, action, *, platform=os.name):
    if action in ("install", "update") and not REPORTER.is_file():
        raise ValueError("place report-agent-session.py beside this manager")
    original = read_settings(path)
    text = original.decode("utf-8") if original is not None else "{}\n"
    payload, installed = edit(text, provider, endpoint, action, platform)
    if payload == text:
        return installed
    path.parent.mkdir(parents=True, exist_ok=True)
    with contextlib.ExitStack() as cleanup:
        with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as file:
            tmp = Path(file.name)
            cleanup.callback(tmp.unlink, missing_ok=True)
            file.write(payload.encode("utf-8"))
            file.flush()
            os.fsync(file.fileno())
        if read_settings(path) != original:
            raise ValueError("settings changed during update")
        tmp.replace(path)
    return installed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["install", "status", "update", "remove"])
    parser.add_argument("provider", choices=["codex", "claude"])
    parser.add_argument("--settings", type=Path, required=True)
    parser.add_argument("--socket", required=True)
    args = parser.parse_args()
    try:
        installed = update(args.settings, args.provider, args.socket, args.action)
    except EndpointMismatch as error:
        parser.error(str(error))
    except (OSError, ValueError, RecursionError):
        parser.error("check settings, local endpoint and managed hook ownership")
    print(args.provider, "SessionStart", "installed" if installed else "absent")


if __name__ == "__main__":
    main()
