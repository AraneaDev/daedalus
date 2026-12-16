import { printedTerminalLinks } from "./workbench-terminal-links.js";
import { layerImages, releaseTerminalImages, rowNode, terminalImageBudget } from "./workbench-terminal-render.js";
import { mergeTerminalGrid } from "./workbench-terminal-state.js";
import { byId, on } from "./workbench-ui.js";

export const ansiDark = [
  "#21262d", "#f85149", "#3fb950", "#d29922", "#58a6ff", "#bc8cff", "#39c5cf", "#b1bac4",
  "#6e7681", "#ff7b72", "#56d364", "#e3b341", "#79c0ff", "#d2a8ff", "#56d4dd", "#f0f6fc",
];
export const ansiLight = [
  "#073642", "#dc322f", "#859900", "#b58900", "#268bd2", "#d33682", "#2aa198", "#eee8d5",
  "#002b36", "#cb4b16", "#586e75", "#657b83", "#839496", "#6c71c4", "#93a1a1", "#fdf6e3",
];
export const ansiThemePresets = {
  "catppuccin-mocha": [
    "#45475a", "#f38ba8", "#a6e3a1", "#f9e2af", "#89b4fa", "#f5c2e7", "#94e2d5", "#bac2de",
    "#585b70", "#f38ba8", "#a6e3a1", "#f9e2af", "#89b4fa", "#f5c2e7", "#94e2d5", "#cdd6f4",
  ],
  "tokyo-night": [
    "#15161e", "#f7768e", "#9ece6a", "#e0af68", "#7aa2f7", "#bb9af7", "#7dcfff", "#a9b1d6",
    "#414868", "#f7768e", "#9ece6a", "#e0af68", "#7aa2f7", "#bb9af7", "#7dcfff", "#c0caf5",
  ],
  "gruvbox-dark": [
    "#282828", "#cc241d", "#98971a", "#d79921", "#458588", "#b16286", "#689d6a", "#a89984",
    "#928374", "#fb4934", "#b8bb26", "#fabd2f", "#83a598", "#d3869b", "#8ec07c", "#ebdbb2",
  ],
  "solarized-light": [
    "#073642", "#dc322f", "#859900", "#b58900", "#268bd2", "#d33682", "#2aa198", "#eee8d5",
    "#002b36", "#cb4b16", "#586e75", "#657b83", "#839496", "#6c71c4", "#93a1a1", "#fdf6e3",
  ],
};

// One view follows the active pane. The daemon owns the VT, its grid and history.
export function createTerminalView({
  session, sessionId, screen, viewport, capture, execute, rpc, request, announce, refreshWorkspace,
  focusTerminalCapture, clearFindResults, dialogs,
}) {
  const terminal = {
    generation: 0, grid: null, owner: null, history: null, historyPage: null, historyOffset: 0, historyRequest: 0,
    matches: [], matchIndex: -1, searchRequest: 0, navigation: 0, paneSelection: 0, revealCursor: false,
  };
  let terminalFlight;
  let resizeTimer;
  const resizeFlights = new Set();
  let resizeAttempt;
  const maxResizeAttempts = 2;
  let renderDeferred = false;

  function releaseImages() {
    if (releaseTerminalImages(screen, terminal.grid?.rows_data, terminal.history, terminal.copy?.rows)) {
      terminal.grid = null;
    }
  }
  document.addEventListener("workbench:connection", releaseImages);

  function currentTerminalGrid() {
    return terminal.grid;
  }

  function invalidateTerminalNavigation() {
    terminal.navigation++;
  }

  function captureTerminalHistoryRequest() {
    const request = terminal.historyRequest;
    return () => request === terminal.historyRequest;
  }

  function captureTerminalNavigation(workspace) {
    const { navigation } = terminal;
    const generation = session.workspaceGeneration;
    return () => session.workspaceId === workspace && session.workspaceGeneration === generation && terminal.navigation === navigation;
  }

  function resetPaneState() {
    resizeAttempt = null;
    renderDeferred = false;
  }

  function terminalSelectionRange(output = screen) {
    const selection = getSelection();
    if (!selection || selection.isCollapsed || selection.rangeCount !== 1) return null;
    const range = selection.getRangeAt(0);
    return output.contains(range.startContainer) && output.contains(range.endContainer) ? range : null;
  }

  function terminalRowTextOffset(row, container, offset) {
    const prefix = document.createRange();
    prefix.selectNodeContents(row);
    prefix.setEnd(container, offset);
    return prefix.toString().length;
  }

  function selectedTerminalText(output = screen) {
    if (output === screen && terminal.copy) return terminal.copy.text();
    const range = terminalSelectionRange(output);
    if (!range) return null;
    const parts = [];
    let previous = null;
    for (const node of output.children) {
      if (!range.intersectsNode(node)) continue;
      const row = node.row;
      if (!row) return null;
      const text = node.textContent;
      const start = node.contains(range.startContainer) ? terminalRowTextOffset(node, range.startContainer, range.startOffset) : 0;
      let end = node.contains(range.endContainer) ? terminalRowTextOffset(node, range.endContainer, range.endOffset) : text.length;
      if (row.wrap_column != null) {
        const retained = row.cells.slice(0, row.wrap_column).reduce((length, cell) =>
          cell.width ? length + (cell.text || " ").length : length, 0);
        end = Math.min(end, retained);
      }
      if (previous && !previous.wraps && previous.wrap_column == null) parts.push("\n");
      parts.push(text.slice(start, end));
      previous = row;
    }
    return previous ? parts.join("") : null;
  }

  function drawTerminal() {
    const grid = terminal.grid;
    if (!grid) return;
    if (terminalSelectionRange()) {
      renderDeferred = true;
      return;
    }
    renderDeferred = false;
    const rows = terminal.copy?.rows ?? terminal.history ?? grid.rows_data;
    const highlights = terminal.matches.length ? new Map(rows.filter(Boolean).map((row) => [row.abs_row, []])) : null;
    if (highlights) {
      terminal.matches.forEach((match, index) => {
        for (const span of [match, ...(match.continuations ?? [])]) {
          highlights.get(span.abs_row)?.push([span.start_col, span.end_col, index === terminal.matchIndex]);
        }
      });
    }
    reconcileTerminalRows(screen, rows, capture, terminal.copy || terminal.history ? null : grid.cursor, highlights);
    if (terminal.revealCursor && !terminal.history) {
      const request = terminal.historyRequest;
      // Text entry can scroll the hidden input into view after its event handler.
      requestAnimationFrame(() => {
        if (terminal.revealCursor && !terminal.history && request === terminal.historyRequest) {
          terminal.revealCursor = false;
          revealCurrentCursor();
        }
      });
    }
  }

  function revealCurrentCursor() {
    const cursor = screen.querySelector(".terminal-cursor");
    if (!cursor) return;
    const cell = cursor.getBoundingClientRect();
    const bounds = viewport.getBoundingClientRect();
    const left = bounds.left + viewport.clientLeft;
    const top = bounds.top + viewport.clientTop;
    const right = left + viewport.clientWidth;
    const bottom = top + viewport.clientHeight;
    if (cell.left < left) viewport.scrollLeft += cell.left - left;
    else if (cell.right > right) viewport.scrollLeft += cell.right - right;
    if (cell.top < top) viewport.scrollTop += cell.top - top;
    else if (cell.bottom > bottom) viewport.scrollTop += cell.bottom - bottom;
  }

  function reconcileTerminalRows(output, rows, focusFallback, cursor, highlights) {
    const focused = document.activeElement;
    const focusedLink = focused instanceof HTMLAnchorElement && output.contains(focused) ? {
      row: focused.closest(".terminal-row")?.dataset.row,
      column: focused.dataset.column,
      href: focused.href,
      peekAddress: focused.dataset.peekAddress,
      imagePath: focused.dataset.previewImage,
    } : null;
    const printedLinks = printedTerminalLinks(rows);
    const admitImages = terminalImageBudget();
    const pane = output === screen ? session.paneId : output.closest(".split-pane")?.dataset.pane;
    let hasImages = false;
    rows.forEach((row, index) => {
      if (!row) return;
      const column = cursor?.visible && index === cursor.row ? cursor.col : null;
      const spans = highlights?.get(row.abs_row);
      const highlight = spans?.length ? JSON.stringify(spans) : null;
      const links = printedLinks.get(row);
      const printed = links ? JSON.stringify(links) : null;
      const old = output.children[index];
      const count = admitImages(row);
      if (count) hasImages = true;
      const remaining = count ? rows.length - index : 0;
      if (old?.row === row && old.imageCount === count && old.remaining === remaining
        && old.cursor === column && old.highlight === highlight && old.printed === printed) return;
      const node = rowNode(row, column, spans, links, count, remaining, [session.daemonEpoch, pane]);
      Object.assign(node, { row, cursor: column, highlight, printed, imageCount: count, remaining });
      if (old) old.replaceWith(node);
      else output.append(node);
    });
    while (output.children.length > rows.length) output.lastElementChild.remove();
    if (hasImages) layerImages(output);
    if (focusedLink && !output.contains(focused)) {
      const row = [...output.children].find((node) => node.dataset.row === focusedLink.row);
      const replacement = row && [...row.querySelectorAll("a")].find((link) =>
        link.href === focusedLink.href && link.dataset.column === focusedLink.column
          && link.dataset.peekAddress === focusedLink.peekAddress
          && link.dataset.previewImage === focusedLink.imagePath);
      (replacement ?? focusFallback).focus({ preventScroll: true });
    }
  }

  document.addEventListener("selectionchange", () => {
    if (renderDeferred && !terminalSelectionRange()) drawTerminal();
  });
  document.addEventListener("copy", (event) => {
    if (event.defaultPrevented || !event.clipboardData) return;
    const target = event.target;
    if (target !== capture && target instanceof Element && target.closest("input, textarea, [contenteditable]")) return;
    const anchor = getSelection()?.anchorNode;
    const node = anchor instanceof Element ? anchor : anchor?.parentElement;
    const surface = node?.closest("#screen, #split-terminals .split-pane pre");
    if (!surface) return;
    const text = selectedTerminalText(surface);
    if (text === null) return;
    event.preventDefault();
    event.clipboardData.setData("text/plain", text);
  });

  function terminalGridSize(grid) {
    return grid.cols + " × " + grid.rows;
  }

  function updateTerminalMeta() {
    const grid = terminal.grid;
    const own = terminal.owner === sessionId;
    const take = byId("take-size");
    const before = byId("older-output");
    const back = byId("live-output");
    const focused = document.activeElement;
    screen.dataset.mouse = String(Boolean(grid?.terminal_modes?.mouse && grid.terminal_modes.mouse !== "Off"));
    take.disabled = !grid || own;
    take.title = own ? "Controlling size" : "Take control of size";
    take.querySelector(".sr-only").textContent = take.title;
    before.disabled = !grid || historyLimit(grid) <= terminal.historyOffset;
    back.hidden = !terminal.historyOffset;
    if (focused === take && take.disabled && own) focusTerminalCapture();
    if (focused === before && before.disabled && !back.hidden) back.focus({ preventScroll: true });
    if (focused === back && back.hidden) {
      (before.disabled ? byId("toggle-search") : before).focus({ preventScroll: true });
    }
    const history = byId("terminal-history");
    history.hidden = !terminal.historyOffset;
    const position = terminal.historyOffset ? "[SCROLL -" + terminal.historyOffset + "]" : "";
    if (history.textContent !== position) history.textContent = position;
    updateTerminalDimensions();
  }

  function updateTerminalDimensions() {
    const size = terminalViewportSize(viewport);
    const grid = terminal.grid;
    const meta = byId("terminal-meta");
    const text = grid && size
      ? terminalGridSize(size) + (grid.activity?.title ? " · " + grid.activity.title : "") +
        (terminal.owner && terminal.owner !== sessionId ? " · Size controlled by another session" : "")
      : session.paneId && !grid ? "Loading terminal…" : "";
    if (meta.textContent !== text) meta.textContent = text;
  }

  function renderLiveOutput(revealCursor = false) {
    terminal.historyOffset = 0;
    terminal.history = null;
    terminal.historyPage = null;
    terminal.revealCursor = revealCursor;
    updateTerminalMeta();
    drawTerminal();
  }

  function followLive(revealCursor = false) {
    terminal.historyRequest++;
    renderLiveOutput(revealCursor);
  }

  function followLiveForInput() {
    if (terminal.history || terminal.revealCursor) followLive(true);
    else terminal.historyRequest++;
  }

  function resetHistory() {
    clearFindResults();
    followLive();
  }

  function applyTerminalUpdate(update) {
    if (terminal.owner !== update.resize_owner) {
      terminal.owner = update.resize_owner;
    resizeAttempt = null;
      if (terminal.owner === sessionId) scheduleResize();
    }
    const grid = mergeTerminalGrid(update.snapshot ?? terminal.grid, update.deltas);
    if (!grid && update.deltas.length) {
      releaseImages();
      terminal.grid = null;
      return;
    }
    // Switching screens erases no history, but the rows on display belong to the other screen.
    const switchedScreen = Boolean(terminal.grid?.terminal_modes?.alternate_screen) !==
      Boolean(grid?.terminal_modes?.alternate_screen);
    if (grid && terminal.grid && (terminal.grid.history_generation !== grid.history_generation || switchedScreen)) {
      resetHistory();
    }
    terminal.grid = grid;
    terminal.copy?.checkGrid();
    updateTerminalMeta();
    if (update.snapshot || update.deltas.length) {
      drawTerminal();
      document.dispatchEvent(new CustomEvent("workbench:grid"));
    }
  }

  function pollTerminal() {
    const target = session.paneId;
    const generation = terminal.generation;
    if (!target || document.hidden) return;
    if (terminalFlight?.generation === generation) return terminalFlight.result;
    const flight = { generation };
    terminalFlight = flight;
    flight.result = readTerminalUpdate(target, generation).finally(() => {
      if (terminalFlight === flight) terminalFlight = null;
    });
    return flight.result;
  }

  async function readTerminalUpdate(target, generation) {
    try {
      const first = !terminal.grid;
      const args = { pane_id: target, after: terminal.grid?.seq ?? null };
      const update = await execute("terminal.updates", args);
      if (generation !== terminal.generation) return;
      if (first && !update.snapshot && !update.deltas.length) {
        update.snapshot = rpc(await execute("terminal.snapshot", { pane_id: target }), "Snapshot");
      }
      if (generation !== terminal.generation) return;
      applyTerminalUpdate(update);
    } catch (error) {
      if (generation === terminal.generation) {
        releaseImages();
        if (error.code === "pane_not_found") void refreshWorkspace();
        else if (!terminal.grid) byId("terminal-meta").textContent = error.message;
      }
    }
  }

  function historyPageSize(grid = terminal.grid) {
    return Math.min(200, grid?.rows ?? 0);
  }

  function oldestHistoryOffset(grid, scrollback = grid.scrollback_len) {
    return scrollback > 0 ? scrollback + grid.rows - historyPageSize(grid) : 0;
  }

  function historyLimit(grid, count = terminal.historyPage?.count) {
    const page = terminal.historyPage;
    return page && page.count === count ? page.oldest_offset : oldestHistoryOffset(grid);
  }

  function scrollHistory(direction, lines) {
    const grid = terminal.grid;
    if (!session.paneId || !grid) return false;
    const pageSize = historyPageSize(grid);
    const page = terminal.historyPage;
    const pageOffset = direction > 0 ? page?.older_offset : page?.newer_offset;
    const byPage = lines == null || (lines > 1 && lines >= pageSize);
    let offset = terminal.historyOffset + direction * Math.min(lines ?? pageSize, pageSize);
    if (pageOffset != null && lines !== 1) {
      if (byPage) offset = pageOffset;
      else offset = direction > 0 ? Math.min(offset, pageOffset) : Math.max(offset, pageOffset);
    }
    const historyRequest = ++terminal.historyRequest;
    const isCurrent = () => historyRequest === terminal.historyRequest;
    // The newer cursor describes a window that was fitted using this count.
    return showOffsetHistory(grid, session.paneId, offset, isCurrent, page?.count ?? pageSize);
  }

  function renderHistory(rows, offset, page, count) {
    terminal.history = rows;
    terminal.historyPage = page ? { ...page, count } : null;
    terminal.historyOffset = offset;
    terminal.revealCursor = false;
    updateTerminalMeta();
    drawTerminal();
  }

  async function showOffsetHistory(grid, target, offset, isCurrent, count = historyPageSize(grid)) {
    const clamped = Math.max(0, Math.min(historyLimit(grid, count), offset));
    if (!clamped) { renderLiveOutput(); return true; }
    try {
      const result = rpc(await execute("terminal.scrollback", {
        pane_id: target, offset_from_bottom: clamped, count,
      }), "ScrollbackRows");
      if (!isCurrent()) return false;
      const displayedOffset = result.page?.offset_from_bottom ??
        Math.min(oldestHistoryOffset(grid, result.total_scrollback), clamped);
      if (!displayedOffset) renderLiveOutput();
      else renderHistory(result.rows, displayedOffset, result.page, count);
      return true;
    } catch (error) {
      if (isCurrent()) announce(error.message, true);
      return false;
    }
  }

  let anchoredHistoryCapability;
  function supportsAnchoredHistory() {
    const epoch = session.eventCursor?.epoch ?? session.daemonEpoch;
    if (!anchoredHistoryCapability || anchoredHistoryCapability.epoch !== epoch) {
      const lookup = { epoch };
      lookup.result = request("/api/v2/actions")
        .then(({ actions }) => {
          if (!Array.isArray(actions)) throw new Error("The daemon action catalog could not be read. Try locating the output again.");
          return actions.some((action) => action?.id === "terminal.scrollback_at");
        })
        .catch((error) => {
          if (anchoredHistoryCapability === lookup) anchoredHistoryCapability = null;
          throw error;
        });
      anchoredHistoryCapability = lookup;
    }
    return anchoredHistoryCapability.result;
  }

  async function copyHistoryPage(grid, first, offset, isCurrent, needOlder = false) {
    const anchored = await supportsAnchoredHistory();
    if (!isCurrent()) return null;
    const args = { pane_id: grid.pane_id, count: 256 };
    if (!anchored) {
      // With a full scrollback buffer the length no longer tells us how far
      // output moved. Try the adjacent older page once, overlapping one row.
      for (let attempt = 0; attempt < 2 && isCurrent(); attempt++) {
        const result = rpc(await execute("terminal.scrollback", {
          ...args, offset_from_bottom: offset,
        }), "ScrollbackRows");
        if (result.pane_id !== grid.pane_id) return null;
        const index = result.rows.findIndex((row) => row.abs_row === first);
        if (index >= (needOlder ? 1 : 0)) return result.rows;
        if (result.rows.length < 2 || result.page?.oldest_offset <= offset) break;
        offset += result.rows.length - 1;
      }
      return null;
    }
    const result = rpc(await execute("terminal.scrollback_at", {
      ...args, abs_row: first, history_generation: grid.history_generation,
    }), "ScrollbackAt");
    return result.pane_id === grid.pane_id && result.history_generation === grid.history_generation
      ? result.rows : null;
  }

  function hasLiveRow(row) {
    return terminal.grid?.rows_data.some(({ abs_row }) => abs_row === row) ?? false;
  }

  async function refreshLiveRow(row, isCurrent) {
    if (hasLiveRow(row)) return true;
    const alreadyReading = terminalFlight?.generation === terminal.generation;
    await pollTerminal();
    if (alreadyReading && isCurrent() && !hasLiveRow(row)) await pollTerminal();
    return isCurrent() && hasLiveRow(row);
  }

  async function showTerminalRow(row, stillNavigating, requireRetained = false) {
    const grid = terminal.grid;
    const target = session.paneId;
    if (!target || !grid || stillNavigating?.() === false) return false;
    if (hasLiveRow(row)) {
      followLive();
      return true;
    }
    const historyRequest = ++terminal.historyRequest;
    const epoch = session.eventCursor?.epoch ?? session.daemonEpoch;
    const isCurrent = () => historyRequest === terminal.historyRequest && session.paneId === target &&
      terminal.grid?.history_generation === grid.history_generation && (session.eventCursor?.epoch ?? session.daemonEpoch) === epoch &&
      stillNavigating?.() !== false;
    const noLongerRetained = () => {
      announce("The terminal no longer retains that output.", true);
      return false;
    };
    try {
      const anchored = await supportsAnchoredHistory();
      if (!isCurrent()) return false;
      if (!anchored) {
        const bottom = grid.rows_data.at(-1)?.abs_row;
        if (bottom == null || (requireRetained && (row > bottom || bottom - row >= grid.scrollback_len + grid.rows))) {
          return noLongerRetained();
        }
        return showOffsetHistory(grid, target, bottom - row - Math.floor(historyPageSize(grid) / 2), isCurrent);
      }
      const address = {
        pane_id: target, abs_row: row, history_generation: grid.history_generation, count: historyPageSize(grid),
      };
      // Output may scroll a row into history between resolving it and reading the live grid.
      for (let attempt = 0; attempt < 2 && isCurrent(); attempt++) {
        const reply = await execute("terminal.scrollback_at", address, { includeEpoch: true });
        if (!isCurrent() || (reply.epoch && epoch && reply.epoch !== epoch)) return false;
        const result = rpc(reply.value, "ScrollbackAt");
        if (result.pane_id !== target) return false;
        const displayedOffset = result.page?.offset_from_bottom ?? result.offset_from_bottom;
        if (result.history_generation !== grid.history_generation || displayedOffset == null) return noLongerRetained();
        if (displayedOffset > 0) {
          renderHistory(result.rows, displayedOffset, result.page, address.count);
          return true;
        }
        if (await refreshLiveRow(row, isCurrent) && isCurrent()) {
          renderLiveOutput();
          return true;
        }
      }
      return false;
    } catch (error) {
      if (isCurrent()) announce(error.message, true);
      return false;
    }
  }

  on("older-output", "click", () => void scrollHistory(1));
  on("live-output", "click", () => {
    followLive(true);
    capture.focus({ preventScroll: true });
  });

  function metrics() {
    const measured = byId("terminal-measure").getBoundingClientRect();
    return { cell: measured.width, line: measured.height };
  }
  function terminalViewportSize(surface) {
    if (!surface.clientWidth || !surface.clientHeight) return null;
    const { cell, line } = metrics();
    if (cell <= 0 || line <= 0) return null;
    const css = getComputedStyle(surface);
    return {
      cols: Math.max(0, Math.floor((surface.clientWidth - parseFloat(css.paddingLeft) - parseFloat(css.paddingRight)) / cell)),
      rows: Math.max(0, Math.floor((surface.clientHeight - parseFloat(css.paddingTop) - parseFloat(css.paddingBottom)) / line)),
    };
  }

  function terminalSize() {
    const size = terminalViewportSize(viewport);
    if (!size) {
      const base = terminal.grid ?? { cols: 120, rows: 40 };
      return { cols: base.cols, rows: base.rows };
    }
    return {
      cols: Math.max(12, Math.min(300, size.cols)),
      rows: Math.max(4, Math.min(120, size.rows)),
    };
  }
  function scheduleResize(delay = 90) {
    clearTimeout(resizeTimer);
    resizeTimer = setTimeout(() => void resizeOwnedTerminal(), delay);
  }
  function sameTerminalSize(left, right) {
    return left.cols === right.cols && left.rows === right.rows;
  }
  async function resizeOwnedTerminal() {
    const target = session.paneId;
    if (!target || terminal.owner !== sessionId || !terminal.grid || resizeFlights.has(target)) return;
    const size = terminalSize();
    if (resizeAttempt?.target !== target || !sameTerminalSize(resizeAttempt, size)) {
      resizeAttempt = { target, ...size, count: 0, acknowledged: false };
    }
    const attempt = resizeAttempt;
    if (attempt.acknowledged || attempt.count >= maxResizeAttempts || sameTerminalSize(size, terminal.grid)) return;
    const isCurrent = () => resizeAttempt === attempt && session.paneId === target &&
      terminal.owner === sessionId && sameTerminalSize(size, terminalSize());
    resizeFlights.add(target);
    attempt.count++;
    try {
      await execute("terminal.resize", { pane_id: target, ...size }, { replayUnconfirmed: false });
      if (isCurrent()) attempt.acknowledged = true;
    } catch (error) {
      if (isCurrent()) {
        if (attempt.count === maxResizeAttempts) announce(error.message, true);
        void pollTerminal();
      }
    } finally {
      resizeFlights.delete(target);
      if (session.paneId === target && terminal.owner === sessionId) {
        if (!isCurrent()) scheduleResize();
        else if (!attempt.acknowledged && attempt.count < maxResizeAttempts) scheduleResize(250);
      }
    }
  }
  const terminalSizeObserver = new ResizeObserver(() => {
    updateTerminalDimensions();
    scheduleResize();
  });
  terminalSizeObserver.observe(viewport);
  terminalSizeObserver.observe(byId("terminal-measure"));
  on("take-size", "click", async () => {
    const id = session.paneId;
    const generation = terminal.generation;
    const take = byId("take-size");
    const hadFocus = document.activeElement === take;
    take.disabled = true;
    try {
      const result = await execute("terminal.take_resize_ownership", { pane_id: id });
      if (terminal.generation !== generation) return;
      terminal.owner = result.owner;
    resizeAttempt = null;
      scheduleResize();
    } catch (error) {
      if (terminal.generation === generation) announce(error.message, true);
    } finally {
      updateTerminalMeta();
      if (hadFocus && terminal.generation === generation && document.activeElement === document.body &&
          !dialogs().some((dialog) => dialog.open) && byId("agent-board").hidden) {
        if (take.disabled) focusTerminalCapture();
        else take.focus({ preventScroll: true });
      }
    }
  });

  return {
    terminal, currentTerminalGrid, invalidateTerminalNavigation, captureTerminalHistoryRequest,
    captureTerminalNavigation, resetPaneState, terminalSelectionRange, selectedTerminalText, drawTerminal,
    reconcileTerminalRows, terminalGridSize, updateTerminalMeta, followLive, followLiveForInput, resetHistory,
    pollTerminal, scrollHistory, copyHistoryPage, showTerminalRow, metrics, terminalViewportSize, terminalSize, scheduleResize,
    resizeOwnedTerminal,
  };
}
