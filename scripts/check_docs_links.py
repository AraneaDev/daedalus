"""Check local navigation links and heading fragments in the built VitePress site."""

import argparse
import os
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import quote, unquote, urljoin, urlsplit

SITE_ORIGIN = "https://documentation.invalid"


class Page(HTMLParser):
    def __init__(self, path):
        super().__init__()
        self.anchors = set()
        self.links = []
        self.feed(path.read_text(encoding="utf-8"))
        self.close()

    def handle_starttag(self, tag, attributes):
        attrs = dict(attributes)
        if anchor := attrs.get("id") or (attrs.get("name") if tag == "a" else None):
            self.anchors.add(anchor)
        if tag in {"a", "area"} and (href := attrs.get("href")):
            self.links.append(href)


def check_links(root: Path, base: str) -> tuple[int, list[str]]:
    root = root.resolve()
    pages = {
        path.relative_to(root).as_posix(): Page(path)
        for path in sorted(root.rglob("*.html"))
    }
    if "index.html" not in pages:
        return len(pages), [f"Missing rendered home page in {root}"]

    problems = set()
    for source, page in pages.items():
        source_url = SITE_ORIGIN + base + quote(source)
        for href in page.links:
            target = urlsplit(urljoin(source_url, href))
            if f"{target.scheme}://{target.netloc}" != SITE_ORIGIN:
                continue
            if not target.path.startswith(base):
                problems.add(f"{source}: {href} points outside the site base {base}")
                continue
            relative = unquote(target.path.removeprefix(base))
            if not relative or relative.endswith("/"):
                relative += "index.html"
            elif not Path(relative).suffix:
                options = (relative + ".html", relative + "/index.html")
                relative = next(
                    (option for option in options if option in pages), relative
                )
            destination = (root / relative).resolve()
            if not destination.is_relative_to(root) or not destination.is_file():
                problems.add(f"{source}: {href} has no rendered target")
                continue
            fragment = unquote(target.fragment).split(":~:text=", 1)[0]
            if (
                fragment
                and relative in pages
                and fragment not in pages[relative].anchors
            ):
                problems.add(f"{source}: {href} has no rendered anchor")
    return len(pages), sorted(problems)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument(
        "--base", default=os.environ.get("PAGES_BASE_PATH") or "/daedalus/"
    )
    args = parser.parse_args()
    if (
        not args.base.startswith("/")
        or not args.base.endswith("/")
        or args.base.startswith("//")
    ):
        parser.error("the base must start and end with a slash")
    count, problems = check_links(args.output, args.base)
    if problems:
        print("\n".join(problems))
        return 1
    print(f"Checked local links and fragments in {count} rendered pages.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
