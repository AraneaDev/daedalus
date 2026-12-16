// Keep the original cells and wrap boundaries while live rows advance or resize.
// Each endpoint indexes this immutable layout, never the current DOM page.
function copyRow(row) {
  const cells = [];
  let text = "";
  for (const [column, cell] of row.cells.slice(0, row.wrap_column ?? row.cells.length).entries()) {
    if (!cell.width) continue;
    const start = text.length;
    text += cell.text || " ";
    cells.push({ column, start, end: text.length });
  }
  return { row, cells, text, wraps: row.wraps || row.wrap_column != null };
}

function copyColumn(row, column) {
  return Math.max(0, row.cells.findLastIndex((cell) => cell.column <= column));
}

function boundary(node, offset) {
  const walker = document.createTreeWalker(node, NodeFilter.SHOW_TEXT);
  for (let text = walker.nextNode(); text; text = walker.nextNode()) {
    if (offset <= text.length) return [text, offset];
    offset -= text.length;
  }
  return [node, node.childNodes.length];
}

export function startTerminalCopy({ terminal, screen, viewport, copyHistoryPage, drawTerminal, announce, copyText }) {
  const grid = terminal.grid;
  const alternate = Boolean(grid.terminal_modes?.alternate_screen);
  const history = alternate ? 0 : grid.scrollback_len;
  const rows = new Array(history + grid.rows_data.length);
  grid.rows_data.forEach((row, i) => { rows[history + i] = copyRow(row); });
  const pageSize = grid.rows_data.length;
  let previous = grid;
  let liveStart = history;
  let frozen = false;
  let top = history;
  let loaded = history;
  let historyBytes = 0;
  const cursor = grid.cursor;
  let head = { row: history + Math.min(pageSize - 1, cursor?.row ?? 0), col: 0 };
  head.col = copyColumn(rows[head.row], cursor?.col ?? 0);
  let anchor = { ...head };
  let search, lastSearch, pending, lost = false;
  const queued = [];
  const last = (row) => Math.max(0, rows[row].cells.length - 1);
  const backwards = () => anchor.row > head.row || (anchor.row === head.row && anchor.col > head.col);

  function text() {
    if (lost || pending) return null;
    const [start, end] = backwards() ? [head, anchor] : [anchor, head];
    const parts = [];
    for (let i = start.row; i <= end.row; i++) {
      const row = rows[i];
      if (i > start.row && !rows[i - 1].wraps) parts.push("\n");
      parts.push(row.text.slice(i === start.row ? row.cells[start.col]?.start : 0,
        i === end.row ? row.cells[end.col]?.end : undefined));
    }
    return parts.join("").split("\n").map((line) => line.trimEnd()).join("\n");
  }

  function show() {
    checkGrid();
    if (lost) return;
    if (head.row < top || head.row >= top + pageSize) {
      top = Math.min(history, Math.max(loaded, head.row - head.row % pageSize));
    }
    const bottom = Math.min(top + pageSize, rows.length);
    terminal.copy.rows = rows.slice(top, bottom).map(({ row }) => row);
    getSelection().removeAllRanges();
    drawTerminal();
    const edgeAt = ({ row, col }, end) => {
      const visible = Math.max(top, Math.min(row, bottom - 1));
      const offset = row < top ? 0 : row >= bottom ? rows[visible].text.length :
        rows[row].cells[col]?.[end ? "end" : "start"] ?? 0;
      return boundary(screen.children[visible - top], offset);
    };
    const edge = edgeAt(head, !backwards());
    getSelection().setBaseAndExtent(...edgeAt(anchor, backwards()), ...edge);
    screen.children[head.row - top].scrollIntoView({ block: "nearest", inline: "nearest" });
    if (viewport.scrollWidth > viewport.clientWidth) {
      const cursor = document.createRange();
      cursor.setStart(...edge);
      cursor.collapse(true);
      const x = cursor.getBoundingClientRect().left - viewport.getBoundingClientRect().left;
      if (x < 0) viewport.scrollLeft += x;
      else if (x > viewport.clientWidth) viewport.scrollLeft += x - viewport.clientWidth;
    }
  }

  function invalidate(reason = "The selected output is no longer retained.") {
    lost = true;
    terminal.copy.rows = null;
    getSelection().removeAllRanges();
    drawTerminal();
    search = null;
    queued.length = 0;
    announce(reason + " Press Escape to leave copy mode.", true);
  }

  function checkGrid() {
    const current = terminal.grid;
    if (lost || !current) return;
    if (alternate !== Boolean(current.terminal_modes?.alternate_screen)) return invalidate();
    if (previous.history_generation !== current.history_generation) {
      // Reflow can invalidate every daemon address. Retain the captured cells
      // but never splice rows from the new generation into this snapshot.
      if (pending || (previous.cols === current.cols && previous.rows === current.rows)) return invalidate();
      frozen = true;
    }
    const before = previous;
    previous = current;
    if (frozen || alternate) return;
    const start = Math.min(head.row, anchor.row);
    // IDs can skip alternate-screen rows. Measure the physical distance from
    // an actual shared live row, never by subtracting two row identities.
    const shifted = before.rows_data.findIndex((row) => row.abs_row === current.rows_data[0].abs_row);
    if (shifted >= 0) {
      liveStart += shifted;
      if (start < liveStart - current.scrollback_len) invalidate();
      return;
    }
    if (!current.scrollback_len) return invalidate();
    // A burst replaced the whole viewport. Check the oldest selected identity
    // directly. For an offset-only peer this distance is just a lookup hint.
    liveStart += Math.max(before.rows_data.length, current.scrollback_len - before.scrollback_len);
    if (pending) {
      queued.unshift(verifyRetained);
      return;
    }
    verifyRetained();
  }

  function verifyRetained() {
    const start = Math.min(head.row, anchor.row);
    const first = rows[start].row.abs_row;
    const offset = Math.max(0, liveStart + previous.rows_data.length - 1 - start);
    const current = () => terminal.copy === mode && !lost;
    hold(copyHistoryPage(grid, first, offset, current), (page) => {
      if (!page?.some((row) => row.abs_row === first)) invalidate();
    });
  }

  // Overlap every history request with the first known row. A moving bottom
  // can shift the requested offset, so splice only at the exact retained ID.
  async function load(until) {
    while (loaded > until) {
      const first = rows[loaded].row.abs_row;
      const current = () => terminal.copy === mode && !lost;
      const offset = liveStart + previous.rows_data.length - 1 - loaded;
      const page = await copyHistoryPage(grid, first, offset, current, true);
      if (!current()) return;
      const overlap = page?.findIndex((row) => row.abs_row === first) ?? -1;
      if (overlap < 1) return invalidate();
      for (let i = overlap - 1; i >= 0 && loaded; i--) {
        const row = page[i];
        // Bound retained cell data independently of the daemon's page limit.
        const pinned = copyRow({ ...row, images: [], links: [] });
        historyBytes += 128 + row.cells.length * 96 + pinned.text.length * 2;
        if (historyBytes > 128 * 1024 * 1024) return invalidate("Selection exceeds the copy history limit.");
        rows[--loaded] = pinned;
      }
    }
  }

  function afterLoad(until, action) {
    if (loaded <= until) return action();
    if (frozen) return announce("Earlier output is unavailable after the terminal resized. Restart copy mode to load it.", true);
    announce("Loading terminal history…");
    hold(load(until), () => {
      announce("History loaded. Enter copies, Escape exits.");
      action();
    });
  }

  function hold(request, action) {
    pending = request.then((result) => {
      pending = null;
      if (terminal.copy !== mode || lost) return;
      action(result);
      while (queued.length && !pending && !lost) queued.shift()();
    }).catch((error) => {
      pending = null;
      queued.length = 0;
      if (terminal.copy === mode && !lost) invalidate(error.message);
    });
  }

  function page(direction, lines = pageSize) {
    if (pending || lost) return;
    const target = Math.min(rows.length - 1, Math.max(0, head.row - direction * lines));
    afterLoad(target, () => {
      head = { row: target, col: copyColumn(rows[target], rows[head.row].cells[head.col]?.column ?? 0) };
      top = Math.min(history, Math.max(loaded, top - direction * lines));
      show();
    });
  }

  function navigate(key) {
    let source = "";
    const starts = [];
    for (let i = loaded; i < rows.length; i++) {
      const row = rows[i];
      starts[i] = source.length;
      source += row.text + (row.wraps ? "" : "\n");
    }
    const position = starts[head.row] + (rows[head.row].cells[head.col]?.start ?? 0);
    let offset;
    if (key === "n" || key === "N") {
      if (!lastSearch) return;
      const { query, reverse } = lastSearch;
      if (reverse !== (key === "N")) {
        offset = position ? source.lastIndexOf(query, position - 1) : -1;
        if (offset < 0) offset = source.lastIndexOf(query);
      } else {
        offset = source.indexOf(query, position + 1);
        if (offset < 0) offset = source.indexOf(query);
      }
      if (offset < 0) return announce("No matching terminal text.");
      announce("Found " + query);
    } else {
      const pattern = key === "w" || key === "b" ? /\S+/gu : /(?:^|\n[ \t]*\n)[ \t]*\S/gu;
      const forward = key === "w" || key === "}";
      for (const match of source.matchAll(pattern)) {
        const start = match.index + match[0].search(/\S/u);
        if (forward && start > position) { offset = start; break; }
        if (!forward && start < position) offset = start;
      }
      if (offset == null) return;
    }
    const row = starts.findLastIndex((start) => start <= offset);
    head = { row, col: Math.max(0, rows[row].cells.findLastIndex((cell) => starts[row] + cell.start <= offset)) };
    show();
  }

  function append(query) {
    if (!search) return;
    search.query += query;
    announce((search.reverse ? "?" : "/") + search.query);
  }

  function key(event, shortcut, control) {
    if (lost) return;
    if (pending) {
      if (!event.repeat) queued.push(() => key(event, shortcut, control));
      return;
    }
    if (search) {
      if (event.key === "Escape") { search = null; announce("Search cancelled."); }
      else if (event.key === "Enter") {
        if (search.query) lastSearch = search;
        search = null;
        afterLoad(0, () => navigate("n"));
      } else if (event.key === "Backspace") {
        search.query = [...search.query].slice(0, -1).join("");
        append("");
      } else if (!shortcut && [...event.key].length === 1) append(event.key);
      return;
    }
    if (event.key === "/" || event.key === "?") {
      search = { reverse: event.key === "?", query: "" };
      return append("");
    }
    if (event.key === "w" || event.key === "}") return navigate(event.key);
    if (["b", "{", "n", "N"].includes(event.key)) return afterLoad(0, () => navigate(event.key));
    if (shortcut && control === "a") {
      return afterLoad(0, () => {
        anchor = { row: 0, col: 0 };
        head = { row: rows.length - 1, col: last(rows.length - 1) };
        show();
      });
    }
    if (event.key === "Enter" || (shortcut && control === "c")) {
      if (!event.repeat) void copyText(text());
      return;
    }
    if (event.key === "PageUp" || event.key === "PageDown") return page(event.key === "PageUp" ? 1 : -1);
    if (event.key === "Tab" && !event.repeat) [anchor, head] = [head, anchor];
    else if (event.key === " ") anchor = { ...head };
    else if (event.key === "Home") head.col = 0;
    else if (event.key === "End") head.col = last(head.row);
    else if (event.key === "ArrowLeft") {
      if (head.col) head.col--;
      else if (head.row) return afterLoad(head.row - 1, () => { head.col = last(--head.row); show(); });
    } else if (event.key === "ArrowRight") {
      if (head.col < last(head.row)) head.col++;
      else if (head.row + 1 < rows.length) { head.row++; head.col = 0; }
    } else if (event.key === "ArrowUp" || event.key === "ArrowDown") {
      const column = rows[head.row].cells[head.col]?.column ?? 0;
      const row = Math.max(0, Math.min(rows.length - 1, head.row + (event.key === "ArrowUp" ? -1 : 1)));
      return afterLoad(row, () => { head = { row, col: copyColumn(rows[row], column) }; show(); });
    } else return;
    show();
  }

  const mode = { text, checkGrid, page, key, append, searching: () => Boolean(search) };
  terminal.copy = mode;
  if (terminal.history?.length && !alternate) {
    const entry = terminal.history;
    mode.rows = entry;
    const first = entry[0].abs_row;
    afterLoad(0, () => {
      const row = rows.findIndex(({ row }) => row.abs_row === first);
      if (row < 0 || entry.some((item, i) => rows[row + i]?.row.abs_row !== item.abs_row)) return invalidate();
      entry.forEach((item, i) => { rows[row + i] = copyRow(item); });
      top = row;
      anchor = { row, col: 0 };
      head = { ...anchor };
      show();
    });
  } else show();
  return mode;
}
