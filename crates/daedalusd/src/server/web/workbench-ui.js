const byId = (id) => document.getElementById(id);

const on = (id, type, listener) => byId(id).addEventListener(type, listener);

const element = (tag, text) => {
  const node = document.createElement(tag);
  if (text != null) node.textContent = text;
  return node;
};

function button(label, run, action, icon) {
  const node = element("button", label);
  node.type = "button";
  if (action) node.dataset.agentAction = action;
  if (icon) {
    node.classList.add("dialog-icon");
    node.dataset.icon = icon;
  }
  node.addEventListener("click", run);
  return node;
}

function scrollViewportWithKey(viewport, key, lineHeight = 24) {
  const maximum = viewport.scrollHeight - viewport.clientHeight;
  if (maximum <= 0) return false;
  const page = Math.max(1, viewport.clientHeight - lineHeight);
  let top = viewport.scrollTop;
  switch (key) {
    case "ArrowUp": top -= lineHeight; break;
    case "ArrowDown": top += lineHeight; break;
    case "PageUp": top -= page; break;
    case "PageDown": top += page; break;
    case "Home": top = 0; break;
    case "End": top = maximum; break;
    default: return false;
  }
  const next = Math.max(0, Math.min(top, maximum));
  if (next === viewport.scrollTop) return false;
  viewport.scrollTop = next;
  return true;
}

function storageGet(storage, key) {
  try { return storage.getItem(key); } catch { return null; }
}

function storageSet(storage, key, value) {
  try { storage.setItem(key, value); } catch { /* Storage may be disabled. */ }
}

function labeledInput(parent, label, id, input) {
  const node = element("label", label);
  node.htmlFor = id;
  input.id = id;
  parent.append(node, input);
  return [node, input];
}

function argumentLines(value) {
  return value ? value.split("\n") : [];
}

const terminalRunnerLabels = new Map([["cargo-test", "Cargo Test"], ["cargo-check", "Cargo Check"]]);

function valueOf(id) { return byId(id).value; }

function setValue(id, value) { byId(id).value = value ?? ""; }

function textInput(placeholder = "") {
  const input = element("input");
  input.type = "text";
  input.placeholder = placeholder;
  return input;
}

function selectOptions(options, value) {
  const select = element("select");
  for (const [key, label] of options) select.add(new Option(label, key));
  if (value != null) select.value = value;
  return select;
}

function labeledArea(parent, id, label, value = "", rows = 2) {
  const area = element("textarea");
  area.rows = rows;
  area.value = value;
  labeledInput(parent, label, id, area);
  return area;
}

function stableList(parent, signature, render, selector = "button, input, select, a[href], summary", focusFallback = parent) {
  if (parent.dataset.signature === signature) return;
  const active = document.activeElement;
  const focused = parent.contains(active) && active.matches(selector);
  const key = (control) => JSON.stringify([
    control.closest("[data-focus-group]")?.dataset.focusGroup,
    control.dataset.agentAction,
    control.dataset.focusKey ?? control.getAttribute("aria-label") ?? control.textContent,
  ]);
  const focusedKey = focused ? key(active) : null;
  parent.dataset.signature = signature;
  parent.replaceChildren(...render());
  if (focusedKey) {
    const replacement = [...parent.querySelectorAll(selector)]
      .find((control) => !control.disabled && key(control) === focusedKey);
    if (!replacement && focusFallback === parent && !parent.hasAttribute("tabindex")) parent.tabIndex = -1;
    (replacement ?? focusFallback).focus({ preventScroll: true });
  }
}

function enhanceFilePickers() {
  for (const picker of document.querySelectorAll("[data-file-picker]")) {
    const input = byId(picker.dataset.filePicker);
    const filename = picker.querySelector("[data-file-name]");
    const placeholder = filename.textContent;
    const syncFilename = () => {
      const name = input.files[0]?.name;
      filename.textContent = name ?? placeholder;
      picker.title = name ?? "";
      if (name) picker.setAttribute("aria-describedby", filename.id);
      else picker.removeAttribute("aria-describedby");
    };
    picker.addEventListener("click", () => input.click());
    picker.addEventListener("dragover", (event) => {
      if (event.dataTransfer.types.includes("Files")) {
        event.preventDefault();
        event.dataTransfer.dropEffect = "copy";
      }
    });
    picker.addEventListener("drop", (event) => {
      const file = event.dataTransfer.files[0];
      if (!file) return;
      event.preventDefault();
      const selection = new DataTransfer();
      selection.items.add(file);
      input.files = selection.files;
      input.dispatchEvent(new Event("change", { bubbles: true }));
    });
    input.addEventListener("change", syncFilename);
    input.form?.addEventListener("reset", () => requestAnimationFrame(syncFilename));
    syncFilename();
  }
}

function downloadToml(text, name) {
  const url = URL.createObjectURL(new Blob([text], { type: "application/toml" }));
  const link = element("a");
  link.href = url;
  link.download = name;
  document.body.append(link);
  link.click();
  link.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

// Arrow keys move between the buttons of a navigation strip; the rail also takes up and down.
function cycleNavigation(event, id, active, select) {
  if (event.defaultPrevented || event.isComposing || event.keyCode === 229 ||
      event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
  const parent = byId(id);
  const keys = id === "workspaces" ? ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"] : ["ArrowLeft", "ArrowRight"];
  if (!keys.includes(event.key) || !parent.contains(event.target)) return;
  const nodes = [...parent.querySelectorAll("button[data-id]")];
  const index = nodes.indexOf(event.target);
  if (index < 0) return;
  event.preventDefault();
  const next = nodes[(index + (["ArrowDown", "ArrowRight"].includes(event.key) ? 1 : -1) + nodes.length) % nodes.length];
  if (active !== next.dataset.id) select(next.dataset.id);
  next.focus();
}

export {
  argumentLines, button, byId, cycleNavigation, downloadToml, element, enhanceFilePickers, labeledArea, labeledInput, on,
  scrollViewportWithKey, selectOptions, setValue, stableList, storageGet, storageSet, terminalRunnerLabels, textInput,
  valueOf,
};

// Drag state belongs to this viewer. Do not accept ids from external drops.
// Capture the exact revision and order at pickup, including offscreen rows.
export function reorderControls(parent, { vertical, group, move }) {
  const selector = "button[data-id][draggable=true]";
  const control = (event) => event.target.closest(selector);
  let drag;
  function start(button) {
    if (!button) return null;
    const id = button.dataset.id;
    const snapshot = group(id);
    return snapshot && { id, button, ...snapshot };
  }
  function finish(source, index) {
    if (index < 0 || index >= source.ids.length || source.ids[index] === source.id) return;
    const ids = source.ids.filter((id) => id !== source.id);
    ids.splice(index, 0, source.id);
    move(source, ids);
  }
  parent.addEventListener("keydown", (event) => {
    if (!event.altKey || !event.shiftKey || event.ctrlKey || event.metaKey || event.isComposing) return;
    const arrows = vertical ? ["ArrowUp", "ArrowDown"] : ["ArrowLeft", "ArrowRight"];
    if (!arrows.includes(event.key)) return;
    const source = start(control(event));
    if (!source) return;
    event.preventDefault();
    finish(source, source.ids.indexOf(source.id) + (event.key === arrows[0] ? -1 : 1));
  });
  parent.addEventListener("dragstart", (event) => {
    drag = start(control(event));
    if (!drag) return;
    event.dataTransfer.effectAllowed = "move";
    event.dataTransfer.setData("text/plain", "");
  });
  function target(event) {
    if (!drag?.button.isConnected) return null;
    const button = control(event);
    if (!button || !drag.ids.includes(button.dataset.id)) return null;
    const current = group(button.dataset.id);
    return current && current.base === drag.base && current.ids.join() === drag.ids.join() ? button : null;
  }
  parent.addEventListener("dragover", (event) => {
    if (target(event)) event.preventDefault();
  });
  parent.addEventListener("drop", (event) => {
    const button = target(event);
    const source = drag;
    drag = null;
    if (!button || button === source.button) return;
    event.preventDefault();
    const rect = button.getBoundingClientRect();
    const after = vertical ? event.clientY >= rect.y + rect.height / 2 : event.clientX >= rect.x + rect.width / 2;
    const index = source.ids.filter((id) => id !== source.id).indexOf(button.dataset.id);
    finish(source, index + Number(after));
  });
  parent.addEventListener("dragend", () => { drag = null; });
}
