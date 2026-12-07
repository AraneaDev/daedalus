const assert = require("node:assert/strict");
const { test } = require("node:test");

const terminalRender = () => import("../../crates/daedalusd/src/server/web/workbench-terminal-render.js");

const cell = (text, extra = {}) => ({ text, width: 1, fg: "Default", bg: "Default", flags: "", ...extra });
const texts = (runs) => runs.map(({ text, col }) => [col, text]);

test("cell runs merge adjacent cells that look the same", async () => {
  const { cellRuns } = await terminalRender();
  const row = { abs_row: 0, cells: [cell("a"), cell("b"), cell(""), cell("c", { flags: "BOLD" }), cell("d", { flags: "BOLD" })] };
  assert.deepEqual(texts(cellRuns(row, null)), [[0, "ab "], [3, "cd"]]);
});

test("cell runs split at the cursor, highlights and wide cells, and skip spacer cells", async () => {
  const { cellRuns } = await terminalRender();
  const row = { abs_row: 0, cells: [cell("a"), cell("b"), cell("c"), cell("界", { width: 2 }), cell("", { width: 0 }), cell("d"), cell("e")] };
  const runs = cellRuns(row, 1, [[5, 7, true]]);
  assert.deepEqual(texts(runs), [[0, "a"], [1, "b"], [2, "c"], [3, "界"], [5, "de"]]);
  assert.deepEqual(runs.map(({ isCursor, highlighted, width }) => [isCursor, highlighted, width]),
    [[false, 0, 1], [true, 0, 1], [false, 0, 1], [false, 0, 2], [false, 2, 1]]);
});

test("cell runs prefer explicit links over printed links and swap inverse colours", async () => {
  const { cellRuns } = await terminalRender();
  const row = {
    abs_row: 0,
    cells: [cell("x", { flags: "INVERSE", bg: { Indexed: 1 } }), cell("y"), cell("z")],
    links: [{ start: 1, end: 2, url: "https://example.test/" }],
  };
  const runs = cellRuns(row, null, [], [{ start: 1, end: 3, url: "https://printed.test/" }]);
  assert.deepEqual(texts(runs), [[0, "x"], [1, "y"], [2, "z"]]);
  assert.deepEqual([runs[0].fg, runs[0].bg, runs[0].background], ["var(--ansi-1)", "var(--terminal-text)", "Default"]);
  assert.deepEqual([runs[1].url, runs[1].printedLink], ["https://example.test/", undefined]);
  assert.equal(runs[2].url, "https://printed.test/");
  assert.ok(runs[2].printedLink);
});
