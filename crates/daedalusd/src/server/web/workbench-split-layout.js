import { workspaceCache } from "./workbench-session.js";
import { displayLabel } from "./workbench-labels.js";
import { releaseTerminalImages } from "./workbench-terminal-render.js";
import { mergeTerminalGrid } from "./workbench-terminal-state.js";
import { button, byId, element, on } from "./workbench-ui.js";
import {
  announce, execute, focusTerminalCapture, forgetDialogOrigin, labeledPanes, currentPaneRequest, reconcileTerminalRows,
  revealTerminalTab, roleLabels, rpc, session, setPane, setUtilityAction, terminalGridSize, terminalTabCloseFocus,
  terminalTasks, terminalViewportSize,
} from "./workbench.js";

const splitDefaults = { column: 550, right_row: 500, upper: 500, lower: 750 };
const splitNames = {
  taskWidth: "First terminal width", taskHeight: "First terminal height",
  column: "Terminal column width", right_row: "Service and Runner heights",
  upper: "Agent height", lower: "Runner divider",
};
const splitHolder = byId("terminal-layout");
const splitHandles = [byId("terminal-divider"), byId("terminal-row-divider")];
const splitRoles = ["agent", "service", "runner"];
const sideNames = { service: "Upper panel", runner: "Lower panel" };
const splitSelections = workspaceCache();
let sharedLayout;

function startSplitLayout(settings) {
  sharedLayout = settings;
}

function workspaceSplitSelection(workspace) {
  return splitSelections.get(workspace);
}
const addAgentButton = byId("terminal-add-agent");
const liveTerminalHeader = addAgentButton.parentElement;
const agentHeaderStates = {
  blocked: ["Blocked", "Agent blocked", "warning"],
  working: ["Working", "Agent working", "accent"],
  done: ["Done", "Agent done", "success"],
  waiting_for_approval: ["Approval", "Agent waiting for approval", "warning"],
  thinking: ["Thinking", "Agent thinking", "accent"],
  idle: ["Idle", "Agent idle", "success"],
  error: ["Error", "Agent error", "danger"],
};
const splitPaneCache = new Map();
function clearSplitPaneCache() {
  splitPaneCache.clear();
  for (const view of document.querySelectorAll("#split-terminals .split-pane pre")) releaseTerminalImages(view);
}
document.addEventListener("workbench:connection", clearSplitPaneCache);
const splitFlights = new WeakSet();
const splitWrites = new Map();
let splitDrag;
function clampSplit(value, min, max) { return Math.round(Math.max(min, Math.min(max, value))); }
function splitRange(key, values) {
  if (key === "upper") return [100, values.lower - 100];
  if (key === "lower") return [values.upper + 100, 900];
  return [150, 850];
}
function readSplitValues(layout) {
  const saved = { ...splitDefaults, ...layout?.splits };
  const lower = clampSplit(saved.lower, 200, 900);
  return {
    column: clampSplit(saved.column, 150, 850),
    right_row: clampSplit(saved.right_row, 150, 850),
    upper: clampSplit(saved.upper, 100, lower - 100),
    lower,
  };
}
function currentSplitPercent(layout) { return readSplitValues(layout).column / 10; }
function columnSplit(key) { return key === "column" || key === "taskWidth"; }
function currentSplitValues() {
  const task = terminalTasks.active();
  if (task) {
    const key = task.vertical ? "taskHeight" : "taskWidth";
    return { [key]: splitDrag?.value ?? task.ratio * 10 };
  }
  const values = {
    ...readSplitValues(sharedLayout.cachedSettingsState(session.workspaceId)?.document.layout),
    ...splitWrites.get(session.workspaceId)?.values,
  };
  if (splitDrag) values[splitDrag.key] = splitDrag.value;
  return readSplitValues({ splits: values });
}
function hasPanelPresets() {
  const layout = sharedLayout.cachedSettingsState(session.workspaceId)?.document.layout;
  return Boolean(layout?.upper_preset || layout?.lower_preset);
}
function taskTracks(taskRatio) {
  splitHolder.style.setProperty("--task-first", taskRatio * 2 + "fr");
  splitHolder.style.setProperty("--task-rest", (1000 - taskRatio) * (splitHolder.dataset.taskCount === "3" ? 1 : 2) + "fr");
}
function drawSplitValues(values) {
  const taskRatio = values.taskWidth ?? values.taskHeight;
  if (taskRatio != null) {
    taskTracks(taskRatio);
    splitHandles[0].setAttribute("aria-valuenow", String(taskRatio / 10));
    splitHandles[0].setAttribute("aria-valuemin", "15");
    splitHandles[0].setAttribute("aria-valuemax", "85");
    updateSplitDimensions();
    return;
  }
  const { column, right_row: service, upper, lower } = values;
  for (const [track, fraction] of Object.entries({
    "terminal-column": column, "secondary-column": 1000 - column,
    "split-service": service, "split-runner": 1000 - service,
    "split-upper": upper, "split-middle": lower - upper, "split-lower": 1000 - lower,
  })) splitHolder.style.setProperty("--" + track, fraction + "fr");
  for (const handle of splitHandles) {
    const key = handle.dataset.splitKey;
    const [min, max] = splitRange(key, values);
    handle.setAttribute("aria-valuemin", String(min / 10));
    handle.setAttribute("aria-valuemax", String(max / 10));
    handle.setAttribute("aria-valuenow", String(values[key] / 10));
    if (key === "lower") {
      const label = hasPanelPresets() ? "Lower panel" : "Runner";
      handle.setAttribute("aria-valuetext", `${(1000 - lower) / 10}% ${label} height`);
    } else handle.removeAttribute("aria-valuetext");
  }
  updateSplitDimensions();
}
function stopSplitDrag() {
  if (!splitDrag) return false;
  const { handle, pointer } = splitDrag;
  splitDrag = null;
  if (handle.hasPointerCapture(pointer)) handle.releasePointerCapture(pointer);
  return true;
}
function syncSplitHandles(active) {
  const stacked = getComputedStyle(splitHolder).getPropertyValue("--split-stacked").trim() === "1";
  const names = hasPanelPresets()
    ? { ...splitNames, right_row: "Side panel heights", upper: "Main panel height", lower: "Lower panel divider" }
    : splitNames;
  const task = terminalTasks.active();
  const keys = task ? [task.vertical ? "taskHeight" : "taskWidth"] : stacked ? ["upper", "lower"] : ["column", "right_row"];
  if (splitDrag && (!active || splitDrag.workspace !== session.workspaceId || splitDrag.generation !== session.workspaceGeneration ||
    splitDrag.task !== task || splitDrag.key !== keys[splitHandles.indexOf(splitDrag.handle)])) stopSplitDrag();
  for (const [index, handle] of splitHandles.entries()) {
    const key = keys[index];
    handle.hidden = !active || !key;
    if (!key) continue;
    if (handle.dataset.splitKey === key && handle.getAttribute("aria-label") === names[key]) continue;
    handle.dataset.splitKey = key;
    handle.setAttribute("aria-label", names[key]);
    handle.setAttribute("aria-orientation", columnSplit(key) ? "vertical" : "horizontal");
  }
  if (active) drawSplitValues(currentSplitValues());
}
let layoutOverride;
on("toggle-split", "click", () => {
  if (terminalTasks.active()) return terminalTasks.toggleZoom();
  const state = sharedLayout.cachedSettingsState(session.workspaceId);
  layoutOverride = {
    workspace: session.workspaceId,
    savedSplit: Boolean(state?.document.layout?.split_view),
    visible: byId("terminal-layout").dataset.split !== "true",
  };
  renderSplitLayout();
});

// Slot keys are the original grid areas. Only the defaults depend on the pane role.
function resolveSplitSlots(panes, live, selected, { layout, assignments }) {
  const slots = new Map();
  const missing = {};
  const presets = { service: layout.upper_preset, runner: layout.lower_preset };
  for (const [slot, id] of Object.entries(presets)) {
    if (!id) continue;
    const preset = assignments?.find((item) => item.id === id);
    const matches = panes.filter(([pane]) => pane.assignment_id === id && !slots.has(pane.id));
    const match = matches.findLast(([pane]) => typeof pane.status === "string" && pane.status !== "exited") ?? matches.at(-1);
    if (preset && match) slots.set(match[0].id, slot);
    else missing[slot] = preset
      ? `Start ${preset.name} with Save & launch in Launch presets.`
      : "Missing preset. Choose another in Workspace settings.";
  }
  // The tabs and Inbox can open a displaced Service or Runner in the main panel.
  // Visiting a pinned terminal must leave the other panels where they were.
  if (!slots.has(live.id)) {
    const slot = presets[live.role] ? "agent" : live.role;
    selected.defaults[slot] = live.id;
  }
  for (const slot of splitRoles) {
    if (presets[slot]) continue;
    const available = panes.filter(([pane]) => !slots.has(pane.id));
    const preferred = presets.service || presets.runner ? selected.defaults[slot] : selected[slot];
    const remembered = available.find(([pane]) => pane.id === preferred &&
      (pane.role === slot || (slot === "agent" && presets[pane.role])));
    const match = remembered ?? available.findLast(([pane]) => pane.role === slot);
    if (match) slots.set(match[0].id, slot);
  }
  return { slots, missing };
}

let treeDrag;

function cancelTreeDrag() {
  if (!treeDrag) return;
  const { handle, pointer } = treeDrag;
  treeDrag = null;
  handle.style.translate = "";
  if (handle.hasPointerCapture(pointer)) handle.releasePointerCapture(pointer);
}

document.addEventListener("keydown", (event) => {
  if (event.key === "Escape" && (treeDrag || splitDrag?.task)) {
    event.preventDefault();
    event.stopPropagation();
    cancelTreeDrag();
    if (stopSplitDrag()) drawSplitValues(currentSplitValues());
  }
}, { capture: true });
window.addEventListener("blur", cancelTreeDrag);
document.addEventListener("workbench:workspace-pending", cancelTreeDrag);

function newTreeDivider() {
  const handle = document.createElement("div");
  handle.className = "tree-divider";
  handle.setAttribute("role", "separator");
  handle.tabIndex = 0;
  handle.setAttribute("aria-valuemin", "15");
  handle.setAttribute("aria-valuemax", "85");
  handle.addEventListener("keydown", (event) => {
    const { split, base, id } = handle.targetSplit;
    const keys = split.axis === "horizontal" ? ["ArrowLeft", "ArrowRight"] : ["ArrowUp", "ArrowDown"];
    if (!keys.includes(event.key)) return;
    event.preventDefault();
    const value = clampSplit(split.ratio + (event.key === keys[0] ? -3 : 3), 15, 85);
    if (value !== split.ratio) terminalTasks.resizeTree(base, id, split.path, value);
  });
  handle.addEventListener("pointerdown", (event) => {
    if (treeDrag || event.button !== 0 || !event.isPrimary) return;
    const { split, base, id, first, last } = handle.targetSplit;
    const horizontal = split.axis === "horizontal";
    const start = first.getBoundingClientRect()[horizontal ? "left" : "top"];
    const end = last.getBoundingClientRect()[horizontal ? "right" : "bottom"];
    if (end <= start) return;
    event.preventDefault();
    handle.setPointerCapture(event.pointerId);
    handle.focus({ preventScroll: true });
    treeDrag = { handle, pointer: event.pointerId, horizontal, base, id, split, size: end - start,
      origin: horizontal ? event.clientX : event.clientY, value: split.ratio };
  });
  const matches = (event) => treeDrag?.handle === handle && treeDrag.pointer === event.pointerId;
  handle.addEventListener("pointermove", (event) => {
    if (!matches(event)) return;
    const { horizontal, origin, size, split } = treeDrag;
    const delta = (horizontal ? event.clientX : event.clientY) - origin;
    treeDrag.value = clampSplit(split.ratio + delta * 100 / size, 15, 85);
    const offset = (treeDrag.value - split.ratio) * size / 100 + "px";
    handle.style.translate = horizontal ? offset : "0 " + offset;
  });
  handle.addEventListener("pointerup", (event) => {
    if (!matches(event)) return;
    const { base, id, split, value } = treeDrag;
    cancelTreeDrag();
    if (value !== split.ratio) terminalTasks.resizeTree(base, id, split.path, value);
  });
  for (const name of ["pointercancel", "lostpointercapture"]) {
    handle.addEventListener(name, (event) => { if (matches(event)) cancelTreeDrag(); });
  }
  return handle;
}

function treeDividers(holder, positions, cards, row, col) {
  const base = terminalTasks.layout();
  const id = terminalTasks.active()?.id;
  const existing = new Map([...holder.querySelectorAll(".tree-divider")].map((node) => [node.dataset.path, node]));
  if (treeDrag && (treeDrag.base !== base || treeDrag.id !== id || !positions.length)) cancelTreeDrag();
  function edge(node, side) {
    return node.leaf ? cards.get(node.leaf) : edge(node.split[side], side);
  }
  for (const { split, x, y, right, bottom, cut } of positions) {
    const handle = existing.get(split.path) ?? newTreeDivider();
    existing.delete(split.path);
    handle.dataset.path = split.path;
    handle.targetSplit = { base, id, split, first: edge(split.first, "first"), last: edge(split.second, "second") };
    const horizontal = split.axis === "horizontal";
    handle.setAttribute("aria-label", horizontal ? "Task column width" : "Task row height");
    handle.setAttribute("aria-valuenow", split.ratio);
    handle.setAttribute("aria-orientation", horizontal ? "vertical" : "horizontal");
    handle.style.gridArea = horizontal
      ? [row.line(y), col.line(x), row.line(bottom), col.line(cut)].join(" / ")
      : [row.line(y), col.line(x), row.line(cut), col.line(right)].join(" / ");
    if (!handle.isConnected) holder.append(handle);
  }
  for (const node of existing.values()) {
    if (treeDrag?.handle === node) cancelTreeDrag();
    node.remove();
  }
}

// Keep the live terminal in place for IME and focus. Every distinct split
// coordinate becomes a grid line, so unrelated branches can span it.
function treeGrid(holder, tree) {
  const rects = new Map();
  const positions = [];
  const columns = new Set([0, 1]);
  const rows = new Set([0, 1]);
  function visit(node, x, y, right, bottom) {
    if (node.leaf) {
      rects.set(node.leaf, { x, y, right, bottom });
      return;
    }
    const { axis, ratio, first, second } = node.split;
    if (axis === "horizontal") {
      const cut = x + (right - x) * ratio / 100;
      columns.add(cut);
      positions.push({ split: node.split, x, y, right, bottom, cut });
      visit(first, x, y, cut, bottom);
      visit(second, cut, y, right, bottom);
    } else {
      const cut = y + (bottom - y) * ratio / 100;
      rows.add(cut);
      positions.push({ split: node.split, x, y, right, bottom, cut });
      visit(first, x, y, right, cut);
      visit(second, x, cut, right, bottom);
    }
  }
  visit(tree, 0, 0, 1, 1);
  function tracks(lines) {
    const ordered = [...lines].sort((a, b) => a - b);
    const sizes = ordered.slice(1).map((end, i) => "minmax(0," + (end - ordered[i]) * 1000 + "fr)");
    return { css: sizes.join(" "), line: (value) => ordered.indexOf(value) + 1 };
  }
  const row = tracks(rows);
  const col = tracks(columns);
  holder.style.gridTemplate = row.css + " / " + col.css;
  function gridArea(id) {
    const { x, y, right, bottom } = rects.get(id);
    return [row.line(y), col.line(x), row.line(bottom), col.line(right)].join(" / ");
  }
  return { positions, row, col, gridArea };
}

// Ask CSS to lay out the future slot, including fractional tracks, gutters,
// minimum sizes and the split header. Restore the live grid before painting.
export function taskShellSize(measure) {
  const task = terminalTasks.active();
  if (!task) return measure();
  const preview = byId("image-peek");
  const previewHidden = preview.hidden;
  const meta = byId("terminal-meta");
  const emptyFooter = !meta.textContent;
  const holder = splitHolder;
  const area = byId("terminal-area");
  const others = byId("split-terminals");
  const hidden = others.hidden;
  const previous = [holder.style.cssText, area.style.cssText];
  const keys = ["split", "tree", "taskAxis", "taskCount", "activeSlot"];
  const saved = keys.map((key) => holder.dataset[key]);
  try {
    // Selecting the new shell dismisses the preview and reveals the viewport.
    preview.hidden = true;
    // A hidden viewport clears the grid label. Reserve its line on the new shell.
    if (emptyFooter) meta.textContent = "Loading terminal…";
    if (terminalTasks.zoomed()) return measure();
    others.hidden = true;
    holder.dataset.split = "true";
    const tree = terminalTasks.visibleTree();
    if (tree) {
      const shell = Symbol();
      holder.dataset.tree = "true";
      holder.dataset.taskAxis = "horizontal";
      area.style.gridArea = treeGrid(holder, terminalTasks.appendTree(tree, shell)).gridArea(shell);
    } else {
      const panes = terminalTasks.visible(labeledPanes(session.activeWorkspace.panes));
      const count = Math.min(3, panes.length + 1);
      holder.dataset.taskAxis = task.vertical ? "vertical" : "horizontal";
      holder.dataset.taskCount = String(count);
      holder.dataset.activeSlot = splitRoles[count - 1];
      taskTracks(task.ratio * 10);
    }
    return measure();
  } finally {
    [holder.style.cssText, area.style.cssText] = previous;
    keys.forEach((key, index) => {
      if (saved[index] === undefined) delete holder.dataset[key];
      else holder.dataset[key] = saved[index];
    });
    others.hidden = hidden;
    if (emptyFooter) meta.textContent = "";
    preview.hidden = previewHidden;
  }
}

function drawTree(holder, tree) {
  const area = byId("terminal-area");
  const cards = [...holder.querySelectorAll(".split-pane[data-pane]")];
  if (!tree) {
    if (!holder.hasAttribute("data-tree")) return;
    treeDividers(holder, []);
    holder.removeAttribute("data-tree");
    holder.style.removeProperty("grid-template");
    for (const card of [area, ...cards]) card.style.removeProperty("grid-area");
    return;
  }
  holder.dataset.tree = "true";
  const { positions, row, col, gridArea } = treeGrid(holder, tree);
  const elements = new Map(cards.map((card) => [card.dataset.pane, card]));
  elements.set(session.paneId, area);
  treeDividers(holder, positions, elements, row, col);
  for (const card of [area, ...cards]) {
    card.style.gridArea = gridArea(card === area ? session.paneId : card.dataset.pane);
  }
}

function selectVisibleSplitPanes(panes, task, tree, paneId) {
  if (!task || tree || panes.length <= 3) return panes;
  const selected = panes.find(([pane]) => pane.id === paneId);
  const visible = panes.slice(0, 3);
  if (selected && !visible.includes(selected)) visible[2] = selected;
  return visible;
}

function projectSplitSlotIds(slots) {
  const original = [...slots];
  slots.clear();
  for (const [id, slot] of original) slots.set(terminalTasks.projectPane(id), slot);
}

function renderSplitLayout() {
  const holder = splitHolder;
  const paneArea = byId("split-terminals");
  const extrasArea = byId("split-extras");
  const focus = captureSplitFocus(paneArea);
  const state = sharedLayout.cachedSettingsState(session.workspaceId);
  const task = terminalTasks.active();
  const candidates = terminalTasks.visible(labeledPanes(session.activeWorkspace?.panes ?? []));
  const tree = terminalTasks.visibleTree();
  const panes = selectVisibleSplitPanes(candidates, task, tree, session.paneId);
  const livePane = panes.find(([pane]) => pane.id === session.paneId)?.[0];
  const liveRole = livePane?.role;
  const selected = splitSelections.get(session.workspaceId) ?? { defaults: {} };
  if (liveRole && !task) {
    const original = terminalTasks.placement(livePane);
    selected[original.role] = original.id;
    splitSelections.set(session.workspaceId, selected);
  }
  const savedSplit = Boolean(state?.document.layout?.split_view);
  if (layoutOverride && (layoutOverride.workspace !== session.workspaceId || (state && layoutOverride.savedSplit !== savedSplit))) {
    layoutOverride = undefined;
  }
  const canSplit = Boolean(liveRole && (task ? panes.length > 1 : state));
  const active = canSplit && (task ? !terminalTasks.zoomed() : layoutOverride?.visible ?? savedSplit);
  if (task && active) {
    holder.dataset.taskAxis = task.vertical ? "vertical" : "horizontal";
    holder.dataset.taskCount = String(panes.length);
  } else {
    delete holder.dataset.taskAxis;
    delete holder.dataset.taskCount;
  }
  updateAgentHeaderBadge(byId("terminal-agent-status"), active ? headerAgentState(livePane) : null);
  const starting = paneArea.hidden && active;
  const toggle = syncSplitToggle(canSplit, active);
  const layoutChanged = holder.dataset.split !== String(active);
  holder.dataset.split = String(active);
  if (active && focus.closeFocused) terminalTabCloseFocus(focus.closeFocused)?.focus({ preventScroll: true });
  if (layoutChanged) revealTerminalTab();
  syncSplitHandles(active && !tree);
  paneArea.hidden = !active;
  if (!active) {
    drawTree(holder, null);
    delete holder.dataset.activeRole;
    delete holder.dataset.activeSlot;
    placeAddAgentButton(liveRole === "agent" ? liveTerminalHeader : null);
    restoreSplitFocus(focus, false, paneArea, toggle, canSplit);
    return;
  }
  holder.dataset.activeRole = liveRole;
  const { slots, missing } = task
    ? { slots: new Map(panes.map(([pane], index) => [pane.id, splitRoles[index] ?? "task-" + index])), missing: {} }
    : resolveSplitSlots(panes.map(([pane, label]) => [terminalTasks.placement(pane), label]),
        terminalTasks.placement(livePane), selected, state.document);
  if (!task) projectSplitSlotIds(slots);
  const liveSlot = slots.get(livePane.id);
  holder.dataset.activeSlot = liveSlot;
  const passive = panes.filter(([pane]) => pane.id !== session.paneId);
  const activeIds = new Set(passive.map(([pane]) => pane.id));
  for (const id of splitPaneCache.keys()) {
    if (!activeIds.has(id)) splitPaneCache.delete(id);
  }
  const headers = passive.map(([pane, label]) => {
    const header = splitPaneHeader(pane, label, state?.document.pane_widgets);
    if (task || terminalTasks.layout()?.names[pane.id]) header.name = label;
    if (hasPanelPresets() && header.name !== label && panes.some(([other]) => other.id !== pane.id && other.role === pane.role)) {
      header.name += " · " + label;
    }
    header.name = displayLabel("pane", session.activeWorkspace, pane, header.name) ?? header.name;
    return header;
  });
  const signature = JSON.stringify([session.workspaceId, session.workspaceGeneration, liveSlot, [...slots], missing, headers]);
  const changed = paneArea.dataset.signature !== signature;
  if (changed) {
    paneArea.dataset.signature = signature;
    reconcileSplitCards(paneArea, extrasArea, { passive, activeIds, headers, slots, missing, liveSlot });
  }
  drawTree(holder, tree);
  const agentHeader = liveRole === "agent" ? liveTerminalHeader :
    paneArea.querySelector('.split-empty[data-slot="agent"] > header, header:has([data-role="agent"])');
  placeAddAgentButton(agentHeader);
  restoreSplitFocus(focus, true, paneArea, toggle, canSplit);
  updateSplitDimensions();
  if (task && (starting || changed)) {
    const area = byId("terminal-area").getBoundingClientRect();
    const frame = holder.getBoundingClientRect();
    if (area.left < frame.left) holder.scrollLeft += area.left - frame.left;
    else if (area.right > frame.right) holder.scrollLeft += area.right - frame.right;
    if (area.top < frame.top) holder.scrollTop += area.top - frame.top;
    else if (area.bottom > frame.bottom) holder.scrollTop += area.bottom - frame.bottom;
  }
  if (starting || changed) void refreshSplitPanes();
}

// What had focus before a render rearranges the terminal layout. Read it before any DOM write.
function captureSplitFocus(paneArea) {
  const current = document.activeElement;
  return {
    focused: paneArea.contains(current) ? current : null,
    addAgentFocused: current === addAgentButton,
    closeFocused: current?.matches(".terminal-tab-close") ? current : null,
    dividerFocused: splitHandles.includes(current),
  };
}

// Puts focus back after the layout changed, so it does not fall to the document body.
function restoreSplitFocus(focus, active, paneArea, toggle, canSplit) {
  const { focused, addAgentFocused, dividerFocused } = focus;
  if (!active) {
    if (addAgentFocused && !addAgentButton.hidden) addAgentButton.focus({ preventScroll: true });
    else if (focused || dividerFocused) (canSplit ? toggle : session.paneId ? byId("terminal-capture") : byId("workbench")).focus({ preventScroll: true });
    return;
  }
  if (addAgentFocused && document.activeElement !== addAgentButton) addAgentButton.focus({ preventScroll: true });
  else if (focused && document.activeElement !== focused) {
    (paneArea.contains(focused) ? focused : toggle).focus({ preventScroll: true });
  }
}

function syncSplitToggle(canSplit, active) {
  const toggle = byId("toggle-split");
  toggle.parentElement.hidden = !canSplit;
  toggle.setAttribute("aria-expanded", String(active));
  if (active) setUtilityAction(toggle, "focus", "Focus terminal");
  else setUtilityAction(toggle, "split", "Split terminals");
  return toggle;
}

// Brings the split cards in line with the passive panes: one card per pane, the selected
// terminals in their slots (or an empty card), the rest in the extras area.
function reconcileSplitCards(paneArea, extrasArea, { passive, activeIds, headers, slots, missing, liveSlot }) {
  const selection = JSON.stringify([session.workspaceId, session.workspaceGeneration]);
  if (paneArea.dataset.workspace !== selection) {
    paneArea.dataset.workspace = selection;
    paneArea.replaceChildren(extrasArea);
    extrasArea.replaceChildren();
  }
  const cards = new Map([...paneArea.querySelectorAll("[data-pane]")].map((card) => [card.dataset.pane, card]));
  for (const [id, card] of cards) if (!activeIds.has(id)) card.remove();
  const primaryCards = new Map();
  const extras = [];
  passive.forEach(([pane], index) => {
    const { name, status, statusLabel, agentState } = headers[index];
    const card = cards.get(pane.id) ?? createSplitCard(pane);
    card.setAttribute("aria-label", name + " terminal");
    const action = card.querySelector(".split-pane-focus");
    action.textContent = name;
    action.setAttribute("aria-label", "Focus " + name + " terminal");
    action.dataset.status = status;
    card.querySelector(".split-pane-status").textContent = "· " + statusLabel;
    updateAgentHeaderBadge(card.querySelector(".terminal-agent-status"), agentState);
    if (slots.has(pane.id)) {
      card.dataset.slot = slots.get(pane.id);
      primaryCards.set(card.dataset.slot, card);
    } else {
      delete card.dataset.slot;
      extras.push(card);
    }
  });
  const roles = terminalTasks.active() ? [...slots.values()] : splitRoles;
  const cardsBySlot = roles.filter((slot) => slot !== liveSlot).map((slot) =>
    primaryCards.get(slot) ?? createEmptySplitCard(slot, missing[slot]));
  reconcileSplitChildren(paneArea, [...cardsBySlot, extrasArea]);
  reconcileSplitChildren(extrasArea, extras);
  extrasArea.hidden = extras.length === 0;
}

function placeAddAgentButton(header) {
  const target = header ?? liveTerminalHeader;
  if (addAgentButton.parentElement !== target) target.append(addAgentButton);
  addAgentButton.hidden = !header;
  const paneRequest = currentPaneRequest();
  if (paneRequest?.agentOnly && paneRequest.generation !== session.workspaceGeneration) {
    forgetDialogOrigin(byId("pane-dialog"));
  }
}

function reconcileSplitChildren(parent, children) {
  children.forEach((child, index) => {
    if (parent.children[index] !== child) parent.insertBefore(child, parent.children[index] ?? null);
  });
  while (parent.children.length > children.length) parent.lastElementChild.remove();
}

function createEmptySplitCard(role, hint) {
  const card = element("section");
  card.className = "split-empty";
  card.dataset.slot = role;
  card.setAttribute("aria-label", hint ? sideNames[role] : roleLabels[role] + " terminal");
  card.append(element("header", hint ? sideNames[role] : roleLabels[role]));
  if (hint) card.append(element("p", hint));
  return card;
}

function splitPaneHeader(pane, fallback, preferences) {
  const role = pane.role;
  const override = preferences?.[role]?.label?.trim();
  const manifest = session.activeWorkspace?.manifest?.[role + "_widget"]?.label?.trim();
  const name = preferences?.[role + "_enabled"] === false ? fallback : override || manifest || fallback;
  const status = typeof pane.status === "string" ? pane.status : "exited";
  const exitCode = pane.status?.exited?.code;
  const statusLabel = { idle: "Idle", busy: "Running", starting: "Starting" }[status] ??
    (exitCode == null ? "Exited" : "Exited " + exitCode);
  return { id: pane.id, name, status, statusLabel, agentState: headerAgentState(pane) };
}

function headerAgentState(pane) {
  const state = pane?.program_status?.state ?? pane?.agent_state;
  return pane?.role === "agent" && Object.hasOwn(agentHeaderStates, state) ? state : null;
}

function updateAgentHeaderBadge(badge, state) {
  if (!badge || (badge.dataset.state ?? null) === state) return;
  if (state === null) {
    badge.hidden = true;
    delete badge.dataset.state;
    delete badge.dataset.tone;
    badge.removeAttribute("aria-label");
    badge.removeAttribute("title");
    badge.textContent = "";
    return;
  }
  const [label, description, tone] = agentHeaderStates[state];
  badge.dataset.state = state;
  badge.dataset.tone = tone;
  badge.title = description;
  badge.setAttribute("aria-label", description);
  badge.textContent = label;
  badge.hidden = false;
}

function createSplitCard(pane) {
  const article = element("section");
  article.className = "split-pane";
  article.dataset.pane = pane.id;
  const title = element("header");
  const focus = button("", () => {
    setPane(pane.id);
    focusTerminalCapture();
  }, "terminal.snapshot");
  focus.className = "split-pane-focus";
  focus.dataset.role = pane.role;
  const status = element("span");
  status.className = "split-pane-status";
  title.append(focus, status);
  if (pane.role === "agent") {
    const badge = element("span");
    badge.className = "terminal-agent-status";
    badge.id = "split-agent-status-" + pane.id;
    badge.setAttribute("role", "status");
    badge.setAttribute("aria-live", "off");
    badge.hidden = true;
    focus.setAttribute("aria-describedby", badge.id);
    title.append(badge);
  }
  const view = element("pre", "Loading terminal…");
  view.setAttribute("aria-label", "Terminal output");
  view.tabIndex = 0;
  const footer = element("footer");
  footer.className = "terminal-footer";
  footer.hidden = true;
  article.append(title, view, footer);
  return article;
}

document.addEventListener("workbench:workspace", renderSplitLayout);
document.addEventListener("workbench:labels", renderSplitLayout);

function refreshSplitPanes() {
  const area = byId("split-terminals");
  if (area.hidden || document.hidden) return;
  const workspace = session.workspaceId;
  const generation = session.workspaceGeneration;
  for (const card of area.querySelectorAll(".split-pane")) {
    if (!splitFlights.has(card)) void refreshSplitPane(card, workspace, generation);
  }
}

async function refreshSplitPane(card, workspace, generation) {
  const target = card.dataset.pane;
  const previous = splitPaneCache.get(target);
  const isCurrent = () => card.isConnected && !byId("split-terminals").hidden && target !== session.paneId &&
    workspace === session.workspaceId && generation === session.workspaceGeneration;
  splitFlights.add(card);
  try {
    const update = await execute("terminal.updates", { pane_id: target, after: previous?.seq ?? null });
    if (!isCurrent()) return;
    const grid = mergeTerminalGrid(update.snapshot ?? previous, update.deltas);
    if (!grid && update.deltas.length) {
      releaseTerminalImages(card.querySelector("pre"));
      splitPaneCache.delete(target);
      return;
    }
    if (grid && (previous !== grid || !card.previewed)) {
      const view = card.querySelector("pre");
      const selection = getSelection();
      if (selection && !selection.isCollapsed && selection.containsNode(view, true)) return;
      if (!card.previewed) view.textContent = "";
      reconcileTerminalRows(view, grid.rows_data, view);
      card.querySelector(".terminal-footer").hidden = false;
      card.previewed = true;
      updateSplitDimension(card);
      const { seq, cols, rows, rows_data } = grid;
      splitPaneCache.set(target, update.deltas.length ? { seq, cols, rows, rows_data } : grid);
    }
  } catch {
    if (!isCurrent()) return;
    const view = card.querySelector("pre");
    if (releaseTerminalImages(view, previous?.rows_data)) splitPaneCache.delete(target);
    if (!previous) view.textContent = "Terminal output unavailable.";
  } finally { splitFlights.delete(card); }
}
function updateSplitDimension(card) {
  if (!card.previewed) return;
  const size = terminalViewportSize(card.querySelector("pre"));
  if (!size) return;
  const footer = card.querySelector(".terminal-footer");
  const text = terminalGridSize(size);
  if (footer.textContent !== text) footer.textContent = text;
}

function updateSplitDimensions() {
  const panes = byId("split-terminals");
  if (panes.hidden) return;
  for (const card of panes.querySelectorAll(".split-pane")) updateSplitDimension(card);
}

setInterval(() => void refreshSplitPanes(), 1100);

function queueSplitWrite(key, value) {
  const workspace = session.workspaceId;
  if (!workspace || splitHolder.dataset.split !== "true" || byId("terminals-view").hidden ||
    currentSplitValues()[key] === value) return;
  if (terminalTasks.active()) return terminalTasks.resize(Math.round(value / 10));
  let queue = splitWrites.get(workspace);
  const started = !queue;
  if (!queue) {
    queue = { pending: {}, values: {} };
    splitWrites.set(workspace, queue);
  }
  queue.pending[key] = queue.values[key] = value;
  drawSplitValues(currentSplitValues());
  if (started) void flushSplitWrites(workspace, queue);
}

async function flushSplitWrites(workspace, queue) {
  try {
    while (Object.keys(queue.pending).length) {
      const updates = queue.pending;
      queue.pending = {};
      const state = sharedLayout.cachedSettingsState(workspace);
      if (!state) break;
      const document = structuredClone(state.document);
      const values = readSplitValues(document.layout);
      const desired = readSplitValues({ splits: { ...values, ...updates } });
      if (Object.hasOwn(updates, "lower") && !Object.hasOwn(updates, "upper")) {
        desired.lower = clampSplit(updates.lower, ...splitRange("lower", values));
      }
      document.layout.splits ??= {};
      let changed = false;
      for (const key of Object.keys(updates)) {
        if (desired[key] === values[key]) continue;
        document.layout.splits[key] = desired[key];
        changed = true;
      }
      const result = changed
        ? await execute("settings.update", { workspace_id: workspace, revision: state.revision, document, scope: "layout" })
        : null;
      for (const key of Object.keys(updates)) {
        if (!Object.hasOwn(queue.pending, key)) delete queue.values[key];
      }
      if (!result) continue;
      const conflict = result.WorkbenchConflict;
      sharedLayout.recordSettings(workspace, conflict ?? rpc(result, "Workbench"));
      if (conflict && workspace === session.workspaceId) {
        announce("The shared layout changed. Adjust the divider again to save its position.", true);
      }
    }
  } catch (error) {
    if (workspace === session.workspaceId) announce(error.message, true);
  } finally {
    splitWrites.delete(workspace);
    if (workspace === session.workspaceId) renderSplitLayout();
  }
}

function splitDragExtent(key) {
  if (terminalTasks.active()) {
    const size = columnSplit(key) ? "width" : "height";
    return splitHolder.getBoundingClientRect()[size] - splitHandles[0].getBoundingClientRect()[size];
  }
  const slot = (role) => (splitHolder.dataset.activeSlot === role
    ? byId("terminal-area")
    : splitHolder.querySelector('#split-terminals > [data-slot="' + role + '"]')
  )?.getBoundingClientRect();
  const agent = slot("agent");
  const service = slot("service");
  if (key === "column") return (agent?.width ?? 0) + (service?.width ?? 0);
  const runner = slot("runner");
  return (key === "right_row" ? 0 : agent?.height ?? 0) + (service?.height ?? 0) + (runner?.height ?? 0);
}

function activeSplitDrag(event) {
  return splitDrag?.handle === event.currentTarget && splitDrag.pointer === event.pointerId &&
    splitDrag.workspace === session.workspaceId && splitDrag.generation === session.workspaceGeneration &&
    splitHolder.dataset.split === "true" && !byId("terminals-view").hidden;
}

for (const handle of splitHandles) {
  handle.addEventListener("keydown", (event) => {
    const key = handle.dataset.splitKey;
    const decrement = columnSplit(key) ? "ArrowLeft" : "ArrowUp";
    const increment = columnSplit(key) ? "ArrowRight" : "ArrowDown";
    if (![decrement, increment, "Home", "End"].includes(event.key)) return;
    event.preventDefault();
    stopSplitDrag();
    const values = currentSplitValues();
    const [min, max] = splitRange(key, values);
    const step = event.shiftKey ? 100 : 25;
    const value = { [decrement]: values[key] - step, [increment]: values[key] + step, Home: min, End: max }[event.key];
    queueSplitWrite(key, clampSplit(value, min, max));
  });
  handle.addEventListener("pointerdown", (event) => {
    if (event.button !== 0 || splitDrag) return;
    const key = handle.dataset.splitKey;
    const extent = splitDragExtent(key);
    if (extent <= 0) return;
    handle.setPointerCapture(event.pointerId);
    handle.focus({ preventScroll: true });
    const value = currentSplitValues()[key];
    splitDrag = {
      handle, key, task: terminalTasks.active(), workspace: session.workspaceId, generation: session.workspaceGeneration, pointer: event.pointerId,
      start: columnSplit(key) ? event.clientX : event.clientY, extent, initial: value, value,
    };
  });
  handle.addEventListener("pointermove", (event) => {
    if (!activeSplitDrag(event)) return;
    const { key, start, extent, initial } = splitDrag;
    const pointer = columnSplit(key) ? event.clientX : event.clientY;
    const [min, max] = splitRange(key, currentSplitValues());
    splitDrag.value = clampSplit(initial + (pointer - start) * 1000 / extent, min, max);
    drawSplitValues(currentSplitValues());
  });
  handle.addEventListener("pointerup", (event) => {
    if (!activeSplitDrag(event)) return;
    const { key, initial, value } = splitDrag;
    stopSplitDrag();
    if (value !== initial) queueSplitWrite(key, value);
  });
  handle.addEventListener("lostpointercapture", (event) => {
    if (!activeSplitDrag(event)) return;
    stopSplitDrag();
    drawSplitValues(currentSplitValues());
  });
}

const splitSizeObserver = new ResizeObserver(() => {
  if (splitHolder.dataset.tree) updateSplitDimensions();
  else if (splitHolder.dataset.split === "true") syncSplitHandles(true);
});
splitSizeObserver.observe(splitHolder);
splitSizeObserver.observe(byId("terminal-measure"));

export {
  cancelTreeDrag, clearSplitPaneCache, currentSplitPercent, currentSplitValues, drawSplitValues, renderSplitLayout,
  startSplitLayout, stopSplitDrag, workspaceSplitSelection,
};
