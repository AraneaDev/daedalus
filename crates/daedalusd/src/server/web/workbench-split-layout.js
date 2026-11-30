"use strict";

const splitBoundary = { min: 25, max: 75, initial: 55 };
const splitPaneCache = new Map();
function clearSplitPaneCache() { splitPaneCache.clear(); }
const splitFlights = new WeakSet();
const splitWrites = new Map();
let splitDrag;
function clampSplit(value) { return Math.round(Math.max(splitBoundary.min, Math.min(splitBoundary.max, value))); }
function currentSplitPercent(layout) { return clampSplit((layout?.splits?.column ?? splitBoundary.initial * 10) / 10); }
function drawSplitFraction(value) {
  const holder = byId("terminal-layout");
  byId("terminal-divider").setAttribute("aria-valuenow", String(value));
  holder.style.setProperty("--terminal-column", value + "fr");
  holder.style.setProperty("--secondary-column", (100 - value) + "fr");
}
let layoutOverride;
on("toggle-split", "click", () => {
  const state = cachedSettingsState(workspaceId);
  layoutOverride = {
    workspace: workspaceId,
    savedSplit: Boolean(state?.document.layout?.split_view),
    visible: byId("terminal-layout").dataset.split !== "true",
  };
  renderSplitLayout();
});

function renderSplitLayout() {
  const holder = byId("terminal-layout");
  const paneArea = byId("split-terminals");
  const focused = paneArea.contains(document.activeElement) ? document.activeElement : null;
  const state = cachedSettingsState(workspaceId);
  const panes = labeledPanes(activeWorkspace?.panes ?? []).filter(([pane]) => pane.id !== paneId);
  const savedSplit = Boolean(state?.document.layout?.split_view);
  if (layoutOverride && (layoutOverride.workspace !== workspaceId || (state && layoutOverride.savedSplit !== savedSplit))) {
    layoutOverride = undefined;
  }
  if (splitDrag && (splitDrag.workspace !== workspaceId || splitDrag.generation !== workspaceGeneration)) splitDrag = null;
  const canSplit = Boolean(state && paneId && panes.length);
  const active = canSplit && (layoutOverride?.visible ?? savedSplit);
  const starting = paneArea.hidden && active;
  const toggle = byId("toggle-split");
  toggle.parentElement.hidden = !canSplit;
  toggle.setAttribute("aria-expanded", String(active));
  if (active) setUtilityAction(toggle, "focus", "Focus terminal");
  else setUtilityAction(toggle, "split", "Split terminals");
  holder.dataset.split = String(active);
  byId("terminal-divider").hidden = !active;
  paneArea.hidden = !active;
  if (!active) {
    if (focused) (canSplit ? toggle : paneId ? byId("terminal-capture") : byId("workbench")).focus({ preventScroll: true });
    return;
  }
  const activeIds = new Set(panes.map(([pane]) => pane.id));
  for (const id of splitPaneCache.keys()) {
    if (!activeIds.has(id)) splitPaneCache.delete(id);
  }
  drawSplitFraction(splitDrag?.value ?? splitWrites.get(workspaceId)?.value ?? currentSplitPercent(state.document.layout));
  const roleStack = panes.length === 2 && panes.some(([pane]) => pane.role === "service") &&
    panes.some(([pane]) => pane.role === "runner");
  paneArea.classList.toggle("role-stack", roleStack);
  if (roleStack) {
    if (panes[0][0].role === "runner") panes.reverse();
    const service = Math.min(850, Math.max(150, state.document.layout.splits?.right_row ?? 500));
    paneArea.style.setProperty("--service-row", `${service}fr`);
    paneArea.style.setProperty("--runner-row", `${1000 - service}fr`);
  }
  const headers = panes.map(([pane, name]) => splitPaneHeader(pane, name, state.document.pane_widgets));
  const signature = JSON.stringify([workspaceId, workspaceGeneration, headers]);
  const changed = paneArea.dataset.signature !== signature;
  if (changed) {
    paneArea.dataset.signature = signature;
    const selection = JSON.stringify([workspaceId, workspaceGeneration]);
    if (paneArea.dataset.workspace !== selection) {
      paneArea.dataset.workspace = selection;
      paneArea.replaceChildren();
    }
    const cards = new Map([...paneArea.children].map((card) => [card.dataset.pane, card]));
    for (const [id, card] of cards) if (!activeIds.has(id)) card.remove();
    panes.forEach(([pane], index) => {
      const { name, status, statusLabel } = headers[index];
      const card = cards.get(pane.id) ?? createSplitCard(pane);
      card.setAttribute("aria-label", name + " terminal");
      const action = card.querySelector("button");
      action.textContent = name;
      action.setAttribute("aria-label", "Focus " + name + " terminal");
      action.dataset.status = status;
      card.querySelector(".split-pane-status").textContent = "· " + statusLabel;
      if (paneArea.children[index] !== card) paneArea.insertBefore(card, paneArea.children[index] ?? null);
    });
    if (focused && document.activeElement !== focused) {
      (paneArea.contains(focused) ? focused : toggle).focus({ preventScroll: true });
    }
  }
  if (starting || changed) void refreshSplitPanes();
}

function splitPaneHeader(pane, fallback, preferences) {
  const role = pane.role;
  const override = preferences?.[role]?.label?.trim();
  const manifest = activeWorkspace?.manifest?.[role + "_widget"]?.label?.trim();
  const name = preferences?.[role + "_enabled"] === false ? fallback : override || manifest || fallback;
  const status = typeof pane.status === "string" ? pane.status : "exited";
  const exitCode = pane.status?.exited?.code;
  const statusLabel = { idle: "Idle", busy: "Running", starting: "Starting" }[status] ??
    (exitCode == null ? "Exited" : "Exited " + exitCode);
  return { id: pane.id, name, status, statusLabel };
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
  focus.dataset.role = pane.role;
  const status = element("span");
  status.className = "split-pane-status";
  title.append(focus, status);
  const view = element("pre", "Loading terminal…");
  view.setAttribute("aria-label", "Terminal output");
  view.tabIndex = 0;
  article.append(title, view);
  return article;
}

document.addEventListener("workbench:workspace", renderSplitLayout);

function refreshSplitPanes() {
  const area = byId("split-terminals");
  if (area.hidden || document.hidden) return;
  const workspace = workspaceId;
  const generation = workspaceGeneration;
  for (const card of area.children) {
    if (!splitFlights.has(card)) void refreshSplitPane(card, workspace, generation);
  }
}

async function refreshSplitPane(card, workspace, generation) {
  const target = card.dataset.pane;
  const previous = splitPaneCache.get(target);
  const isCurrent = () => card.isConnected && workspace === workspaceId && generation === workspaceGeneration;
  splitFlights.add(card);
  try {
    const update = await execute("terminal.updates", { pane_id: target, after: previous?.seq ?? null });
    if (!isCurrent()) return;
    let grid = update.snapshot ?? previous;
    for (const delta of update.deltas) {
      if (!grid || delta.seq !== grid.seq + 1) {
        splitPaneCache.delete(target);
        return;
      }
      const rows = grid.rows_data.slice(0, delta.rows);
      for (const row of delta.dirty_rows) rows[row.row_index] = row;
      grid = { seq: delta.seq, rows_data: rows };
    }
    if (grid && (previous !== grid || !card.previewed)) {
      const view = card.querySelector("pre");
      const selection = getSelection();
      if (selection && !selection.isCollapsed && selection.containsNode(view, true)) return;
      if (!card.previewed) view.textContent = "";
      reconcileTerminalRows(view, grid.rows_data, view);
      card.previewed = true;
      splitPaneCache.set(target, grid);
    }
  } catch {
    if (isCurrent() && !previous) card.querySelector("pre").textContent = "Terminal output unavailable.";
  } finally { splitFlights.delete(card); }
}
setInterval(() => void refreshSplitPanes(), 1100);

function queueSplitWrite(value) {
  const workspace = workspaceId;
  if (!workspace || byId("terminal-divider").hidden) return;
  const column = clampSplit(value);
  drawSplitFraction(column);
  const queue = splitWrites.get(workspace);
  if (queue) {
    queue.pending = queue.value = column;
  } else {
    const next = { pending: column, value: column };
    splitWrites.set(workspace, next);
    void flushSplitWrites(workspace, next);
  }
}
async function flushSplitWrites(workspace, queue) {
  try {
    while (queue.pending != null) {
      const value = queue.pending;
      queue.pending = null;
      const state = cachedSettingsState(workspace);
      if (!state) break;
      const document = structuredClone(state.document);
      document.layout.splits.column = value * 10;
      const result = await execute("settings.update", { workspace_id: workspace, revision: state.revision, document, scope: "layout" });
      if (result.WorkbenchConflict) {
        recordSettings(workspace, result.WorkbenchConflict);
        if (workspace === workspaceId) {
          announce("The shared layout changed. Adjust the current divider to save a new width.", true);
        }
        break;
      }
      recordSettings(workspace, rpc(result, "Workbench"));
    }
  } catch (error) {
    if (workspace === workspaceId) announce(error.message, true);
  } finally {
    splitWrites.delete(workspace);
    if (workspace === workspaceId) renderSplitLayout();
  }
}
on("terminal-divider", "keydown", (event) => {
  if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return;
  event.preventDefault();
  const current = Number(event.currentTarget.getAttribute("aria-valuenow"));
  const step = event.shiftKey ? 10 : 2;
  const next = { ArrowLeft: current - step, ArrowRight: current + step, Home: splitBoundary.min, End: splitBoundary.max }[event.key];
  queueSplitWrite(next);
});
on("terminal-divider", "pointerdown", (event) => {
  if (event.button !== 0) return;
  event.currentTarget.setPointerCapture(event.pointerId);
  splitDrag = {
    workspace: workspaceId, generation: workspaceGeneration, pointer: event.pointerId,
    value: Number(event.currentTarget.getAttribute("aria-valuenow")),
  };
});
on("terminal-divider", "pointermove", (event) => {
  if (splitDrag?.pointer !== event.pointerId || splitDrag.workspace !== workspaceId || splitDrag.generation !== workspaceGeneration) return;
  const bounds = byId("terminal-layout").getBoundingClientRect();
  splitDrag.value = clampSplit((event.clientX - bounds.left) * 100 / bounds.width);
  drawSplitFraction(splitDrag.value);
});
on("terminal-divider", "pointerup", (event) => {
  if (splitDrag?.pointer !== event.pointerId || splitDrag.workspace !== workspaceId || splitDrag.generation !== workspaceGeneration) return;
  const { value } = splitDrag;
  splitDrag = null;
  queueSplitWrite(value);
});
on("terminal-divider", "lostpointercapture", () => {
  if (!splitDrag) return;
  splitDrag = null;
  renderSplitLayout();
});
