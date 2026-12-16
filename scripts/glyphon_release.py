"""Replace the temporary glyphon pin when a release shares the locked wgpu."""

import json
import re
import subprocess
import sys
import tomllib
import urllib.request
from pathlib import Path

PIN = (
    'glyphon = { git = "https://github.com/grovesNL/glyphon", '
    'rev = "8c1c2abdac42b08a4d835022809cd0be13d7fe06" }'
)
INDEX = "https://index.crates.io/gl/yp/glyphon"
MANIFEST = Path("Cargo.toml")
LOCK = Path("Cargo.lock")


def releases(current):
    def key(version):
        return tuple(map(int, version.split(".")))

    with urllib.request.urlopen(INDEX, timeout=30) as response:
        versions = [
            entry["vers"]
            for entry in map(json.loads, response)
            if not entry["yanked"]
            and re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", entry["vers"])
            and key(entry["vers"]) > key(current)
        ]
    return sorted(versions, key=key, reverse=True)


def packages(lock):
    return tomllib.loads(lock.decode())["package"]


def compatible(version, wgpu):
    result = subprocess.run(
        ["cargo", "metadata", "--format-version", "1"],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
        text=True,
    )
    if result.returncode:
        if "error: failed to select a version for" in result.stderr:
            print(result.stderr, file=sys.stderr)
            return False
        raise SystemExit(result.stderr)

    # Cargo qualifies dependency names only when the lock has multiple matches.
    graph = packages(LOCK.read_bytes())
    if [(p["version"], p["source"]) for p in graph if p["name"] == "wgpu"] != [wgpu]:
        return False
    glyphons = [p for p in graph if p["name"] == "glyphon"]
    ui = next(p for p in graph if p["name"] == "daedalus-ui")
    return (
        len(glyphons) == 1
        and glyphons[0]["version"] == version
        and glyphons[0]["source"].startswith("registry+")
        and "wgpu" in glyphons[0].get("dependencies", [])
        and {"glyphon", "wgpu"}.issubset(ui["dependencies"])
    )


def main():
    original = MANIFEST.read_bytes()
    if PIN.encode() not in original.splitlines():
        return
    lock = LOCK.read_bytes()
    graph = packages(lock)
    (glyphon,) = (p for p in graph if p["name"] == "glyphon")
    (wgpu,) = ((p["version"], p["source"]) for p in graph if p["name"] == "wgpu")
    for version in releases(glyphon["version"]):
        accepted = False
        try:
            # Resolve exactly this candidate, then allow normal caret upgrades.
            MANIFEST.write_bytes(
                original.replace(PIN.encode(), f'glyphon = "={version}"'.encode())
            )
            if compatible(version, wgpu):
                MANIFEST.write_bytes(
                    original.replace(PIN.encode(), f'glyphon = "{version}"'.encode())
                )
                accepted = True
                print(version)
                return
        finally:
            if not accepted:
                MANIFEST.write_bytes(original)
                LOCK.write_bytes(lock)


if __name__ == "__main__":
    main()
