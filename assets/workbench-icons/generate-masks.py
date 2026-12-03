#!/usr/bin/env python3
"""Regenerate the native 48 px alpha masks from the shared workbench SVGs.

Run with Python, Pillow, and rsvg-convert installed.
"""

from io import BytesIO
from pathlib import Path
from subprocess import check_output

from PIL import Image

ICON_NAMES = (
    "command-search",
    "split",
    "focus",
    "board",
    "sun",
    "moon",
    "settings",
    "folder",
    "branch",
    "add",
    "launch",
    "close",
    "search",
    "chevron-up",
    "chevron-down",
    "chevron-left",
    "chevron-right",
    "warning",
    "output",
    "forward",
    "sharing",
    "activity",
    "history",
    "live-output",
    "terminal-actions",
    "take-size",
    "agent-claude",
    "agent-codex",
    "agent-agy",
    "agent-shell",
    "interrupt",
    "copy",
    "clipboard",
    "image",
    "check",
    "save",
    "refresh",
    "edit",
    "pin",
)
MASK_SIZE = "48"


def main():
    directory = Path(__file__).resolve().parent
    destination = directory / "masks"
    destination.mkdir(exist_ok=True)
    for name in ICON_NAMES:
        png = check_output(
            [
                "rsvg-convert",
                "-w",
                MASK_SIZE,
                "-h",
                MASK_SIZE,
                directory / f"{name}.svg",
            ]
        )
        with Image.open(BytesIO(png)) as image:
            mask = image.getchannel("A")
            (destination / f"{name}.alpha").write_bytes(mask.tobytes())


if __name__ == "__main__":
    main()
