"""Print the same marked UTF-8 sample for a live terminal and browser tests."""

import sys


def graph_rows() -> list[str]:
    glyphs = "".join(map(chr, range(0xF5D0, 0xF60E)))
    sample = [glyphs, "W" * len(glyphs)]
    sample.extend(glyphs[i : i + 16] for i in range(0, len(glyphs), 16))
    # A fork, two vertical paths, a join, and untouched neighbours.
    sample.extend(
        [
            "\uf5d6\uf5d0\uf608\uf5d0\uf5d7",
            "\uf5d1   \uf5d1",
            "\uf5d8\uf5d0\uf60b\uf5d0\uf5d9",
        ]
    )
    return [f"|{line}|" for line in sample]


def test_graph_range():
    assert set(map(chr, range(0xF5D0, 0xF60E))) <= set("".join(graph_rows()))
    assert all(line.startswith("|") and line.endswith("|") for line in graph_rows())
    assert len(graph_rows()[0]) == 64


if __name__ == "__main__":
    test_graph_range()
    sys.stdout.buffer.write(("\n".join(graph_rows()) + "\n").encode())
