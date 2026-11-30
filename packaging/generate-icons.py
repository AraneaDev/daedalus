#!/usr/bin/env python3
"""Regenerate the Daedalus icons from daedalus.svg using rsvg-convert and Pillow."""

from io import BytesIO
from pathlib import Path
from struct import pack
from subprocess import check_output
from xml.etree import ElementTree

from PIL import Image

ICO_SIZES = (16, 20, 24, 32, 40, 48, 64, 128, 256)
ICNS_FRAMES = {
    # Pixel dimensions, including the scale factor for Retina frames.
    b"icp4": 16,
    b"icp5": 32,
    b"icp6": 64,
    b"ic07": 128,
    b"ic08": 256,
    b"ic09": 512,
    b"ic10": 1024,
    b"ic11": 32,
    b"ic12": 64,
    b"ic13": 256,
    b"ic14": 512,
}
SVG_NAMESPACE = "http://www.w3.org/2000/svg"


def render_png(svg, size):
    return check_output(["rsvg-convert", "-w", str(size), "-h", str(size)], input=svg)


def windows_icon(pngs):
    header = pack("<HHH", 0, 1, len(ICO_SIZES))
    offset = len(header) + 16 * len(ICO_SIZES)
    directory = bytearray()
    for size in ICO_SIZES:
        dimension = size % 256  # ICO represents 256 pixels with a zero byte.
        length = len(pngs[size])
        directory.extend(
            pack("<BBBBHHII", dimension, dimension, 0, 0, 1, 32, length, offset)
        )
        offset += length
    return header + directory + b"".join(pngs[size] for size in ICO_SIZES)


def macos_icon(pngs):
    entries = bytearray()
    frames = bytearray()
    for kind, size in ICNS_FRAMES.items():
        entry = pack(">4sI", kind, len(pngs[size]) + 8)
        entries.extend(entry)
        frames.extend(entry + pngs[size])
    toc = pack(">4sI", b"TOC ", 8 + len(entries)) + entries
    return pack(">4sI", b"icns", 8 + len(toc) + len(frames)) + toc + frames


def main():
    packaging = Path(__file__).resolve().parent
    public = packaging.parent / "docs" / "public"
    favicon = (packaging / "daedalus.svg").read_bytes()
    sizes = sorted(set(ICO_SIZES) | set(ICNS_FRAMES.values()))
    pngs = {size: render_png(favicon, size) for size in sizes}

    ElementTree.register_namespace("", SVG_NAMESPACE)
    mark = ElementTree.fromstring(favicon)
    mark.remove(mark.find(f"{{{SVG_NAMESPACE}}}rect"))
    transparent = ElementTree.tostring(mark, encoding="utf-8") + b"\n"

    public.mkdir(parents=True, exist_ok=True)
    (public / "favicon.svg").write_bytes(favicon)
    (public / "daedalus-mark.svg").write_bytes(transparent)
    (packaging / "daedalus.png").write_bytes(pngs[256])
    (packaging / "daedalus.ico").write_bytes(windows_icon(pngs))
    (packaging / "daedalus.icns").write_bytes(macos_icon(pngs))
    with Image.open(BytesIO(pngs[64])) as image:
        (packaging / "window-icon.rgba").write_bytes(image.convert("RGBA").tobytes())


if __name__ == "__main__":
    main()
