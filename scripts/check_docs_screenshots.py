#!/usr/bin/env python3
"""Check that the screenshot artifact matches the README and documentation images."""

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DOCS = ROOT / "docs"
IMAGES = re.compile(r"!\[[^\]]*\]\((?:docs/|(?:\.\./)*)screenshots/([^/\s)]+\.png)\)")
PNG_IHDR = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR"


def main(directory: Path) -> int:
    manifest = json.loads(
        (ROOT / "scripts/data/docs-screenshots.json").read_text(encoding="utf-8")
    )
    destinations = [name for source in manifest.values() for name in source.values()]
    expected = set(destinations)
    if len(destinations) != len(expected):
        print("Multiple captures use the same documentation filename.", file=sys.stderr)
        return 1

    pages = [ROOT / "README.md", *DOCS.glob("*.md")]
    for section in ("guide", "reference"):
        pages.extend((DOCS / section).rglob("*.md"))
    linked = {
        name
        for page in pages
        for name in IMAGES.findall(page.read_text(encoding="utf-8"))
    }
    if not directory.is_dir():
        print(f"Screenshot directory does not exist: {directory}", file=sys.stderr)
        return 1
    actual = {file.name for file in directory.iterdir()}
    errors = [
        *(f"Missing capture mapping for {name}." for name in sorted(linked - expected)),
        *(f"No documentation references {name}." for name in sorted(expected - linked)),
        *(f"Missing screenshot {name}." for name in sorted(expected - actual)),
        *(f"Unexpected screenshot {name}." for name in sorted(actual - expected)),
    ]
    for name in sorted(actual & expected):
        path = directory / name
        if not path.is_file():
            errors.append(f"{name} must be a PNG file.")
            continue
        with path.open("rb") as image:
            header = image.read(24)
        if (
            len(header) != 24
            or not header.startswith(PNG_IHDR)
            or not int.from_bytes(header[16:20])
            or not int.from_bytes(header[20:24])
        ):
            errors.append(f"{name} must be a PNG with nonzero dimensions.")
    if errors:
        print("\n".join(errors), file=sys.stderr)
        return 1
    print(f"Verified {len(expected)} documentation screenshots.")
    return 0


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("Usage: check_docs_screenshots.py SCREENSHOT_DIRECTORY")
    sys.exit(main(Path(sys.argv[1])))
