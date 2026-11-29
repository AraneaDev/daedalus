#!/usr/bin/env python3
"""Render the typed action catalog as a Markdown reference."""

import argparse
import json
import sys
from pathlib import Path


def format_fields(request_schema: dict) -> str:
    fields = request_schema["properties"]
    required = set(request_schema["required"])
    return (
        ", ".join(
            f"`{name}`" + ("" if name in required else " (optional)")
            for name in fields
            if name != "action"
        )
        or "None"
    )


def format_result(schema: dict) -> str:
    if "anyOf" in schema:
        return " or ".join(format_result(choice) for choice in schema["anyOf"])
    properties = schema["properties"]
    kind = properties["type"]["const"]
    if kind != "rpc":
        return f"`{kind}`"
    value = properties["value"]
    if "const" in value:
        return f"`{value['const']}`"
    if "anyOf" in value:
        return " or ".join(
            f"`{key}`" for choice in value["anyOf"] for key in choice["properties"]
        )
    return ", ".join(f"`{key}`" for key in value["properties"])


def render(catalog: dict) -> str:
    if catalog["version"] != 2:
        raise ValueError(
            "Generate the reference from daedalus-ctl rpc list --version 2."
        )
    lines = [
        "# Daedalus v2 actions",
        "",
        "Run `daedalus-ctl rpc list --version 2` for the complete action schemas.",
        "Mutations require a UUID in the envelope's `request_id`.",
        "Client-local operations also require the target `session_id`"
        " and return a private receipt.",
        "Poll `client.request.status` with that receipt to read the outcome.",
        "All successful replies include an event cursor.",
        "",
        "| Action | Effect | Request fields | Result |",
        "| --- | --- | --- | --- |",
    ]
    for action in sorted(catalog["actions"], key=lambda entry: entry["id"]):
        request = action["input_schema"]["properties"]["request"]
        result = action["output_schema"]["properties"]["result"]
        effect = "Write" if action["mutates"] else "Read"
        fields = format_fields(request)
        reply = format_result(result)
        lines.append(f"| `{action['id']}` | {effect} | {fields} | {reply} |")
    return "\n".join(lines) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--check", type=Path, help="compare the result with a checked-in reference"
    )
    args = parser.parse_args()
    reference = render(json.load(sys.stdin))
    if args.check:
        if args.check.read_text(encoding="utf8") != reference:
            print(
                f"{args.check} differs from the generated catalog reference",
                file=sys.stderr,
            )
            return 1
    else:
        sys.stdout.write(reference)
    return 0


if __name__ == "__main__":
    sys.exit(main())
