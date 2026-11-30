import tempfile
import unittest
from pathlib import Path

from check_docs_links import check_links


class DocumentationLinksTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)

    def page(self, path, html):
        destination = self.root / path
        destination.parent.mkdir(parents=True, exist_ok=True)
        destination.write_text(html, encoding="utf-8")

    def test_links_resolve_under_the_configured_base(self):
        self.page(
            "index.html",
            '<a href="/preview/guide/start.html?x=y#caf%C3%A9">Start</a>'
            '<a href="https://example.org/unrelated#missing">External</a>',
        )
        self.page(
            "guide/start.html",
            '<h1 id="café">Start</h1><a href="#café">Heading</a><a href="../">Home</a>',
        )
        count, problems = check_links(self.root, "/preview/")
        self.assertEqual(count, 2)
        self.assertEqual(problems, [])

    def test_reports_broken_navigation_and_heading_links(self):
        self.page(
            "index.html",
            '<nav><a href="/daedalus/guide/retired.html">Retired</a></nav>'
            '<a href="guide/start.html#retired-heading">Old heading</a>'
            '<a href="/guide/start.html">Wrong base</a>',
        )
        self.page("guide/start.html", '<h1 id="current-heading">Start</h1>')
        _, problems = check_links(self.root, "/daedalus/")
        self.assertEqual(len(problems), 3)
        for href in (
            "/daedalus/guide/retired.html",
            "#retired-heading",
            "/guide/start.html",
        ):
            self.assertTrue(any(href in problem for problem in problems), problems)

    def test_empty_output_fails(self):
        count, problems = check_links(self.root, "/daedalus/")
        self.assertEqual(count, 0)
        self.assertTrue(problems)
