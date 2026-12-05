// A gap retires the grid so the next read requests a complete snapshot.
export function mergeTerminalGrid(grid, deltas) {
  for (const delta of deltas) {
    if (!grid || delta.seq !== grid.seq + 1) return null;
    const rows = grid.rows_data.slice(0, delta.rows);
    for (const row of delta.dirty_rows) rows[row.row_index] = row;
    const { dirty_rows, ...metadata } = delta;
    grid = { ...metadata, rows_data: rows, scrollback_len: delta.scrollback_len ?? grid.scrollback_len };
  }
  return grid;
}
