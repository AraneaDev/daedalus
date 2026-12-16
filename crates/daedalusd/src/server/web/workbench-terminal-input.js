import { startTerminalCopy } from "./workbench-terminal-copy.js";
import { storageGet } from "./workbench-ui.js";
import { personal } from "./workbench-personalization.js";

export function createTerminalInput({
  openTerminalMenu,
  terminal, drawTerminal, copyHistoryPage, screen, viewport, capture, currentPane, currentGrid, historyOffset,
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
    if (copyMode && event.data && target) copyMode.append(event.data);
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
    if (copyMode && text) copyMode.append(text);
    if (!copyMode && text && !capture.readOnly) {
      if (event.inputType === "insertFromPaste") sendPaste(text);
      else {
        followLiveForInput();
        sendText(text);
      }
    }
  });
  function leaveCopyMode() {
    copyMode = null;
    terminal.copy = null;
    getSelection().removeAllRanges();
    drawTerminal();
  }

  capture.addEventListener("keydown", (event) => {
    if (event.isComposing || event.keyCode === 229) return;
    const shortcut = (event.ctrlKey || event.metaKey) && !event.altKey;
    const control = event.key.toLowerCase();
    if (copyMode || (shortcut && event.shiftKey && event.key === " ")) {
      event.preventDefault();
      event.stopPropagation();
      if (copyMode && event.key === "Escape" && !copyMode.searching()) {
        leaveCopyMode();
        announce("Left copy mode.");
      } else if (copyMode) copyMode.key(event, shortcut, control);
      else if (currentPane() && currentGrid() && !event.repeat) {
        if (composition) composition.retired = true;
        endMouse();
        copyMode = startTerminalCopy({ terminal, screen, viewport, copyHistoryPage, drawTerminal, announce, copyText });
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

  const rightClickKey = () => "daedalus.browser.right-click." + currentPane();
  function rightClickProgram() {
    return storageGet(localStorage, rightClickKey()) === "program";
  }

  function mouseModes() {
    const modes = currentGrid()?.terminal_modes;
    return !copyMode && modes?.mouse && modes.mouse !== "Off" && historyOffset() === 0 && !capture.readOnly ? modes : null;
  }

  function cellAtPointer(event, clamp = false) {
    const grid = currentGrid();
    if (!grid) return null;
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

  const legacyMousePoint = ({ x, y }) => x <= 223 && y <= 223;

  function mouseReport(event, code, kind, point) {
    const modes = mouseModes();
    if (!modes) return false;
    point ??= cellAtPointer(event);
    if (!point) return false;
    const { x, y } = point;
    const modifier = modes.mouse === "Press" ? 0 : 8 * Number(event.altKey) + 16 * Number(event.ctrlKey);
    if (modes.sgr_mouse) raw(escapePrefix + "[<" + (code + modifier) + ";" + x + ";" + y + (kind === "up" ? "m" : "M"));
    else if (legacyMousePoint(point)) raw([27, 91, 77, (kind === "up" ? 3 : code) + modifier + 32, x + 32, y + 32]);
    else return false;
    if (kind === "down") {
      pressedMouse = {
        button: code, pointer: event.pointerId, target: currentPane(), modes, point,
        altKey: event.altKey, ctrlKey: event.ctrlKey,
      };
    } else if (kind === "move" && pressedMouse) pressedMouse.point = point;
    return true;
  }

  viewport.addEventListener("pointerdown", (event) => {
    if (event.pointerType === "mouse" && event.button === 2) {
      event.preventDefault();
      if (event.shiftKey || !rightClickProgram() || !mouseReport(event, 2, "down")) {
        openTerminalMenu();
        return;
      }
    } else {
      if (event.target.closest("a[data-peek-address]")) return;
      if (event.target.closest("a") && (event.ctrlKey || event.metaKey)) return;
      if (event.pointerType !== "mouse" || event.shiftKey || ![0, 1].includes(event.button)) return;
      if (!mouseReport(event, event.button, "down")) return;
      event.preventDefault();
    }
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
    mouseReport(event, 32 + (pressedMouse?.button ?? 3), "move", point);
  });
  function endMouse(event) {
    const press = pressedMouse;
    mouseCell = "";
    if (!press || (event && press.pointer !== event.pointerId)) return;
    if (event?.type === "pointerup" && event.button !== press.button) return;
    if (press.target === currentPane() && press.modes.mouse !== "Press" && press.modes.sgr_mouse === mouseModes()?.sgr_mouse) {
      const point = event?.type === "pointerup" && cellAtPointer(event, true);
      // Outside the legacy coordinate range, release at the last reported cell.
      const release = point && (press.modes.sgr_mouse || legacyMousePoint(point)) ? point : press.point;
      mouseReport(event ?? press, press.button, "up", release);
    }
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
    if (event.button === 2 && event.pointerType !== "touch") event.preventDefault();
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
    if (!copyMode && !historyOffset() && event.deltaY > 0) return;
    event.preventDefault();
    const unitsPerLine = event.deltaMode === WheelEvent.DOM_DELTA_PIXEL ? metrics().line : 1;
    const lines = Math.max(1, Math.ceil(Math.abs(event.deltaY) * personal.scroll / unitsPerLine));
    if (copyMode) {
      copyMode.page(-Math.sign(event.deltaY), lines);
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
    rightClickProgram,
    setRightClickProgram(program) {
      try {
        localStorage.setItem(rightClickKey(), program ? "program" : "menu");
        if (program) announce("Shift + right-click opens Terminal actions.");
      } catch {
        announce("Could not save the right-click preference.", true);
      }
    },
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
      // Balance the button before setPane changes the input destination.
      endMouse();
      // Keep the native composition range intact until Blink delivers its final events.
      if (composition) composition.retired = true;
      else capture.value = "";
    },
  };
}
