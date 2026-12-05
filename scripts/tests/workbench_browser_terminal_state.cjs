const assert = require("node:assert/strict");
const { test } = require("node:test");

const terminalState = () => import("../../crates/daedalusd/src/server/web/workbench-terminal-state.js");

const previous = {
  seq: 4, cols: 2, rows: 3, rows_data: [0, 1, 2].map((row_index) => ({ row_index, cells: [] })), scrollback_len: 20,
  terminal_modes: { application_cursor: true }, insight: { state: "running" },
};

test("terminal grid merge preserves identity without a delta and rejects gaps", async () => {
  const { mergeTerminalGrid } = await terminalState();
  assert.equal(mergeTerminalGrid(previous, []), previous);
  assert.equal(mergeTerminalGrid(null, [{ seq: 5 }]), null);
  assert.equal(mergeTerminalGrid(previous, [{ seq: 6 }]), null);
});

test("terminal grid merge trims rows and adopts new metadata without inheriting retired state", async () => {
  const { mergeTerminalGrid } = await terminalState();
  const replacement = { row_index: 1, cells: [] };
  assert.deepEqual(mergeTerminalGrid(previous, [{ seq: 5, cols: 2, rows: 2, dirty_rows: [replacement] }]), {
    seq: 5, cols: 2, rows: 2, rows_data: [previous.rows_data[0], replacement], scrollback_len: 20,
  });
  assert.equal(previous.rows_data.length, 3);
});

test("terminal grid merge advances a metadata-only update and respects zero scrollback", async () => {
  const { mergeTerminalGrid } = await terminalState();
  const delta = { seq: 5, cols: 2, rows: 3, dirty_rows: [], scrollback_len: 0 };
  assert.deepEqual(mergeTerminalGrid(previous, [delta, { ...delta, seq: 6, scrollback_len: undefined }]), {
    seq: 6, cols: 2, rows: 3, rows_data: previous.rows_data, scrollback_len: 0,
  });
});
