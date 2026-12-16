import { personal } from "./workbench-personalization.js";

export function createTerminalInput({
  screen, viewport, capture, currentPane, currentGrid, historyOffset,
  execute, announce, pollTerminal, followLiveForInput, scrollHistory, metrics, returnToLive,
  openSearch, focusTerminalCapture, selectedTerminalText, hasTerminalSelection, writeClipboard, reviewClipboardImage,
}) {
  const encoder = new TextEncoder();
  let copyMode = null;
  let pressedMouse = null;
  let mouseCell = "";

  const queues = new Map();

  function sendTerminal(action, field, value, target = currentPane()) {
    if (!target || (target === currentPane() && (copyMode || capture.readOnly))) return;
    enqueueTerminalWrite({ action, field, value, target });
  }

  function enqueueTerminalWrite(write) {
    let pending = queues.get(write.target);
    if (!pending) {
      pending = [];
      queues.set(write.target, pending);
      setTimeout(() => void flushTerminalWrites(write.target, pending), 24);
    }
    const tail = pending.at(-1);
    if (!write.submit && tail && !tail.submit && tail.action === write.action &&
        write.action !== "terminal.paste" && tail.value.length + write.value.length <= 4096) {
      tail.value = tail.value.concat(write.value);
    } else {
      pending.push(write);
    }
  }

  function submitTerminal(text, target, isCurrent) {
    if (copyMode && target === currentPane()) return Promise.reject(new Error("Leave copy mode with Escape before sending text."));
    return new Promise((resolve, reject) => enqueueTerminalWrite({
      action: "terminal.input", field: "text", value: text, target, submit: true, isCurrent, resolve, reject,
    }));
  }

  async function flushTerminalWrites(target, pending) {
    try {
      while (pending.length) {
        const write = pending.shift();
        if (write.isCurrent && !write.isCurrent()) {
          write.reject(new Error("The terminal selection changed. Reopen Terminal actions to continue."));
          continue;
        }
        const fields = { pane_id: target, [write.field]: write.value };
        if (write.action === "terminal.input") fields.submit = Boolean(write.submit);
        try {
          await execute(write.action, fields);
          if (write.resolve) write.resolve();
          else if (target === currentPane()) void pollTerminal();
        } catch (error) {
          if (write.reject) write.reject(error);
          else announce(error.message, true);
          if (error.unconfirmed) {
            const blocked = new Error("Earlier terminal input could not be confirmed. Review the terminal before sending again.");
            for (const waiting of pending) waiting.reject?.(blocked);
            pending.length = 0;
          }
        }
      }
    } finally {
      queues.delete(target);
    }
  }

  const raw = (data) => sendTerminal("terminal.send_bytes", "data", typeof data === "string" ? [...encoder.encode(data)] : data);
  const sendText = (text, target) => sendTerminal("terminal.input", "text", text, target);
  function sendPaste(text) {
    if (copyMode || !text || !currentPane() || capture.readOnly) return;
    if (encoder.encode(text).length > 256 * 1024) {
      announce("Clipboard text is too large. Paste up to 256 KiB at a time.", true);
      return;
    }
    followLiveForInput();
    sendTerminal("terminal.paste", "text", text);
  }

  const escapePrefix = "\x1b";
  const cursorKeys = { ArrowUp: "A", ArrowDown: "B", ArrowRight: "C", ArrowLeft: "D", Home: "H", End: "F" };
  const tildeKeys = { Insert: 2, Delete: 3, PageUp: 5, PageDown: 6, F5: 15, F6: 17, F7: 18, F8: 19, F9: 20, F10: 21, F11: 23, F12: 24 };
  const ss3Keys = { F1: "P", F2: "Q", F3: "R", F4: "S" };
  function keySequence(event) {
    const key = event.key;
    const altGraph = event.getModifierState("AltGraph");
    const alt = event.altKey && !altGraph;
    const ctrl = event.ctrlKey && !altGraph;
    const modifier = 1 + Number(event.shiftKey) + 2 * Number(alt) + 4 * Number(ctrl);
    if (cursorKeys[key]) {
      const unmodifiedPrefix = currentGrid()?.terminal_modes?.application_cursor === true ? "O" : "[";
      return escapePrefix + (modifier === 1 ? unmodifiedPrefix : "[1;" + modifier) + cursorKeys[key];
    }
    if (tildeKeys[key]) return escapePrefix + "[" + tildeKeys[key] + (modifier === 1 ? "" : ";" + modifier) + "~";
    if (ss3Keys[key]) return escapePrefix + (modifier === 1 ? "O" : "[1;" + modifier) + ss3Keys[key];
    const controls = { Enter: "\r", Escape: escapePrefix, Backspace: ctrl ? "\x08" : "\x7f", Tab: "\t" };
    if (Object.hasOwn(controls, key)) return (alt ? escapePrefix : "") + controls[key];
    if (ctrl && /^[a-z@[\]\\^_ ?]$/i.test(key)) {
      const code = key === " " ? 0 : key === "?" ? 127 : key.toUpperCase().charCodeAt(0) & 31;
      return (alt ? escapePrefix : "") + String.fromCharCode(code);
    }
    if (alt && Array.from(key).length === 1) return escapePrefix + key;
    return null;
  }

  let composition = null;
  capture.addEventListener("compositionstart", () => {
    composition = { target: currentPane(), retired: false };
  });
  capture.addEventListener("compositionend", (event) => {
    const target = composition?.retired ? null : composition?.target;
    composition = null;
    capture.value = "";
    if (!copyMode && event.data && target && target === currentPane() && !capture.readOnly) {
      followLiveForInput();
      sendText(event.data, target);
    }
  });
  capture.addEventListener("input", (event) => {
    if (event.isComposing || (composition && !composition.retired)) return;
    // A retired native range can include old text even after a new edit. Keep
    // it intact until compositionend so a later commit remains identifiable.
    const retired = composition?.retired;
    const text = event.data ?? (retired ? "" : capture.value);
    if (!retired) capture.value = "";
    // Composition commits are handled by compositionend, including late events.
    if (event.inputType === "insertCompositionText" || event.inputType === "insertFromComposition") return;
    if (!copyMode && text && !capture.readOnly) {
      if (event.inputType === "insertFromPaste") sendPaste(text);
      else {
        followLiveForInput();
        sendText(text);
      }
    }
  });
  // A native selection pins the rendered page while new output arrives. Walk
  // leading cells only, mapping each grapheme to its full UTF-16 DOM range.
  function copyRows() {
    return Array.from(screen.children, (node) => {
      const row = node.row;
      const cells = [];
      let offset = 0;
      for (const [column, cell] of row.cells.slice(0, row.wrap_column ?? row.cells.length).entries()) {
        if (!cell.width) continue;
        const start = offset;
        offset += (cell.text || " ").length;
        cells.push({ column, start, end: offset });
      }
      return { node, cells };
    });
  }

  function copyColumn(row, column) {
    return Math.max(0, row.cells.findLastIndex((cell) => cell.column <= column));
  }

  function boundary({ node, cells }, col, end) {
    let offset = cells[col]?.[end ? "end" : "start"] ?? 0;
    const walker = document.createTreeWalker(node, NodeFilter.SHOW_TEXT);
    for (let text = walker.nextNode(); text; text = walker.nextNode()) {
      if (offset <= text.length) return [text, offset];
      offset -= text.length;
    }
    return [node, node.childNodes.length];
  }

  function showCopyRange() {
    const { anchor, head, rows } = copyMode;
    const backwards = anchor.row > head.row || (anchor.row === head.row && anchor.col > head.col);
    const edge = boundary(rows[head.row], head.col, !backwards);
    getSelection().setBaseAndExtent(...boundary(rows[anchor.row], anchor.col, backwards), ...edge);
    rows[head.row].node.scrollIntoView({ block: "nearest", inline: "nearest" });
    if (viewport.scrollWidth > viewport.clientWidth) {
      const cursor = document.createRange();
      cursor.setStart(...edge);
      cursor.collapse(true);
      const x = cursor.getBoundingClientRect().left - viewport.getBoundingClientRect().left;
      if (x < 0) viewport.scrollLeft += x;
      else if (x > viewport.clientWidth) viewport.scrollLeft += x - viewport.clientWidth;
    }
  }

  function startCopyPage(atCursor) {
    const rows = copyRows();
    if (!rows.length) {
      if (copyMode) copyMode.loading = false;
      return;
    }
    const cursor = atCursor && !historyOffset() && currentGrid()?.cursor;
    const row = Math.min(rows.length - 1, cursor?.row ?? 0);
    const col = copyColumn(rows[row], cursor?.col ?? 0);
    copyMode = { rows, anchor: { row, col }, head: { row, col } };
    showCopyRange();
  }

  function leaveCopyMode() {
    copyMode = null;
    getSelection().removeAllRanges();
  }

  async function copyPage(direction, lines) {
    const mode = copyMode;
    mode.loading = true;
    getSelection().removeAllRanges();
    await scrollHistory(direction, lines);
    if (copyMode === mode) startCopyPage(false);
  }

  function copyKey(event, shortcut, key) {
    const mode = copyMode;
    if (event.key === "Escape") {
      leaveCopyMode();
      announce("Left copy mode.");
      return;
    }
    if (mode.loading) return;
    if (!mode.rows[mode.head.row].node.isConnected) {
      startCopyPage(false);
      return;
    }
    const { rows, head } = mode;
    const last = (row) => Math.max(0, rows[row].cells.length - 1);
    if (shortcut && key === "a") {
      mode.anchor = { row: 0, col: 0 };
      mode.head = { row: rows.length - 1, col: last(rows.length - 1) };
    } else if (event.key === "Enter" || (shortcut && key === "c")) {
      const text = selectedTerminalText();
      if (text !== null && !event.repeat) void copyText(text);
      return;
    } else if (event.key === "PageUp" || event.key === "PageDown") {
      void copyPage(event.key === "PageUp" ? 1 : -1);
      return;
    } else if (event.key === "Tab" && !event.repeat) {
      [mode.anchor, mode.head] = [head, mode.anchor];
    } else if (event.key === " ") mode.anchor = { ...head };
    else if (event.key === "Home") head.col = 0;
    else if (event.key === "End") head.col = last(head.row);
    else if (event.key === "ArrowLeft") {
      if (head.col) head.col--;
      else if (head.row) head.col = last(--head.row);
    } else if (event.key === "ArrowRight") {
      if (head.col < last(head.row)) head.col++;
      else if (head.row + 1 < rows.length) { head.row++; head.col = 0; }
    } else if (event.key === "ArrowUp" || event.key === "ArrowDown") {
      const column = rows[head.row].cells[head.col]?.column ?? 0;
      head.row = Math.max(0, Math.min(rows.length - 1, head.row + (event.key === "ArrowUp" ? -1 : 1)));
      head.col = copyColumn(rows[head.row], column);
    } else return;
    showCopyRange();
  }

  capture.addEventListener("keydown", (event) => {
    if (event.isComposing || event.keyCode === 229) return;
    const shortcut = (event.ctrlKey || event.metaKey) && !event.altKey;
    const control = event.key.toLowerCase();
    if (copyMode || (shortcut && event.shiftKey && event.key === " ")) {
      event.preventDefault();
      event.stopPropagation();
      if (copyMode) copyKey(event, shortcut, control);
      else if (currentPane() && currentGrid() && !event.repeat) {
        if (composition) composition.retired = true;
        startCopyPage(true);
        announce("Copy mode. Move with arrows, Space sets the anchor, Tab swaps ends, Enter copies, Escape exits.");
      }
      return;
    }
    if (shortcut && event.shiftKey && ["k", "f", "x"].includes(control)) {
      // Retired application shortcuts must never turn into terminal control bytes.
      event.preventDefault();
      return;
    }
    if (shortcut && control === "f") {
      event.preventDefault();
      event.stopPropagation();
      openSearch();
      return;
    }
    if (shortcut && control === "c") {
      const text = selectedTerminalText();
      if (text !== null) {
        event.preventDefault();
        void copyText(text);
        return;
      }
      if (event.shiftKey) return;
    }
    if (event.metaKey || (shortcut && control === "v") || (event.shiftKey && event.key === "Tab")) return;
    if (event.shiftKey && event.key === "End" && !event.ctrlKey && !event.altKey) {
      event.preventDefault();
      event.stopPropagation();
      returnToLive();
      return;
    }
    if (event.shiftKey && ["PageUp", "PageDown"].includes(event.key)) {
      event.preventDefault();
      void scrollHistory(event.key === "PageUp" ? 1 : -1);
      return;
    }
    if (capture.readOnly) return;
    const data = keySequence(event);
    if (data != null) {
      event.preventDefault();
      event.stopPropagation();
      followLiveForInput();
      raw(data);
    }
  });

  function onPaste(event) {
    const data = event.clipboardData;
    event.preventDefault();
    if (copyMode || capture.readOnly || !currentPane()) return;
    if (!data) return announce("Clipboard unavailable. Try Paste image from Terminal actions.", true);
    const image = Array.from(data.files ?? []).find((file) => file.type.startsWith("image/"));
    if (image) return reviewClipboardImage(image);
    sendPaste(data.getData("text/plain"));
  }
  capture.addEventListener("paste", onPaste);
  screen.addEventListener("paste", onPaste);

  function mouseModes() {
    const modes = currentGrid()?.terminal_modes;
    return !copyMode && modes && modes.mouse !== "Off" && historyOffset() === 0 && !capture.readOnly ? modes : null;
  }

  function cellAtPointer(event, clamp = false) {
    const grid = currentGrid();
    const rect = screen.getBoundingClientRect();
    const { cell, line } = metrics();
    let x = Math.floor((event.clientX - rect.left) / cell) + 1;
    let y = Math.floor((event.clientY - rect.top) / line) + 1;
    if (clamp) {
      x = Math.max(1, Math.min(grid.cols, x));
      y = Math.max(1, Math.min(grid.rows, y));
    }
    return x > 0 && x <= grid.cols && y > 0 && y <= grid.rows ? { x, y } : null;
  }

  function mouseReport(event, code, kind, clamp = false) {
    const modes = mouseModes();
    const point = modes && cellAtPointer(event, clamp);
    if (!point) return false;
    const { x, y } = point;
    const modifier = modes.mouse === "Press" ? 0 : 8 * Number(event.altKey) + 16 * Number(event.ctrlKey);
    if (modes.sgr_mouse) raw(escapePrefix + "[<" + (code + modifier) + ";" + x + ";" + y + (kind === "up" ? "m" : "M"));
    else if (x <= 223 && y <= 223) raw([27, 91, 77, (kind === "up" ? 3 : code) + modifier + 32, x + 32, y + 32]);
    else return false;
    return true;
  }

  viewport.addEventListener("pointerdown", (event) => {
    if (event.target.closest("a[data-peek-address]")) return;
    if (event.target.closest("a") && (event.ctrlKey || event.metaKey)) return;
    if (event.pointerType !== "mouse" || event.shiftKey || ![0, 1, 2].includes(event.button)) return;
    if (!mouseReport(event, event.button, "down")) return;
    event.preventDefault();
    pressedMouse = { button: event.button, pointer: event.pointerId };
    viewport.setPointerCapture(event.pointerId);
    focusTerminalCapture(event);
  });
  viewport.addEventListener("pointermove", (event) => {
    if (event.pointerType !== "mouse" || event.shiftKey) return;
    const mouse = mouseModes()?.mouse;
    if (mouse !== "Any" && !(mouse === "Drag" && pressedMouse)) return;
    const point = cellAtPointer(event);
    if (!point) return;
    const cell = point.x + "/" + point.y;
    if (mouseCell === cell) return;
    mouseCell = cell;
    mouseReport(event, 32 + (pressedMouse?.button ?? 3), "move");
  });
  function endMouse(event) {
    const press = pressedMouse;
    mouseCell = "";
    if (!press || press.pointer !== event.pointerId) return;
    if (event.type === "pointerup" && event.button !== press.button) return;
    if (mouseModes()?.mouse !== "Press") mouseReport(event, press.button, "up", true);
    pressedMouse = null;
  }
  viewport.addEventListener("pointerup", (event) => {
    if (pressedMouse) {
      endMouse(event);
    } else if (event.button === 0 && !hasTerminalSelection() && !event.target.closest("a")) {
      focusTerminalCapture(event);
    }
  });
  viewport.addEventListener("pointercancel", endMouse);
  viewport.addEventListener("lostpointercapture", endMouse);
  viewport.addEventListener("contextmenu", (event) => {
    if (mouseModes() && !event.shiftKey) event.preventDefault();
  });
  viewport.addEventListener("wheel", (event) => {
    if (!currentGrid() || event.deltaY === 0 || event.ctrlKey || Math.abs(event.deltaX) > Math.abs(event.deltaY)) return;
    const modes = mouseModes();
    if (modes && !event.shiftKey && mouseReport(event, event.deltaY < 0 ? 64 : 65, "wheel")) {
      event.preventDefault();
      return;
    }
    if ((event.deltaY < 0 && viewport.scrollTop > 0) ||
        (event.deltaY > 0 && viewport.scrollTop < viewport.scrollHeight - viewport.clientHeight)) {
      if (personal.scroll !== 1) {
        event.preventDefault();
        const unit = event.deltaMode === WheelEvent.DOM_DELTA_LINE ? metrics().line
          : event.deltaMode === WheelEvent.DOM_DELTA_PAGE ? viewport.clientHeight : 1;
        viewport.scrollTop += event.deltaY * unit * personal.scroll;
      }
      return;
    }
    if (!historyOffset() && event.deltaY > 0) return;
    event.preventDefault();
    const unitsPerLine = event.deltaMode === WheelEvent.DOM_DELTA_PIXEL ? metrics().line : 1;
    const lines = Math.max(1, Math.ceil(Math.abs(event.deltaY) * personal.scroll / unitsPerLine));
    if (copyMode) {
      if (!copyMode.loading) void copyPage(-Math.sign(event.deltaY), lines);
    } else void scrollHistory(-Math.sign(event.deltaY), lines);
  }, { passive: false });

  async function copyText(text) {
    try {
      await writeClipboard(text);
      announce("Terminal selection copied.");
    } catch {
      announce("Clipboard access was denied. Use your browser’s copy command on the selection.", true);
    }
  }

  return {
    isCopyMode: () => Boolean(copyMode),
    interrupt(target) {
      if (!target || (target === currentPane() && copyMode)) return;
      if (target === currentPane() && !capture.readOnly) followLiveForInput();
      sendTerminal("terminal.send_bytes", "data", [3], target);
    },
    paste: sendPaste,
    copy: copyText,
    submit: submitTerminal,
    resetPane() {
      if (copyMode) leaveCopyMode();
      pressedMouse = null;
      mouseCell = "";
      // Keep the native composition range intact until Blink delivers its final events.
      if (composition) composition.retired = true;
      else capture.value = "";
    },
  };
}
