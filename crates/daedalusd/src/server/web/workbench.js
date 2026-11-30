"use strict";

const byId = (id) => document.getElementById(id);
const on = (id, type, listener) => byId(id).addEventListener(type, listener);
const element = (tag, text) => {
  const node = document.createElement(tag);
  if (text != null) node.textContent = text;
  return node;
};
function button(label, run, action) {
  const node = element("button", label);
  node.type = "button";
  if (action) node.dataset.agentAction = action;
  node.addEventListener("click", run);
  return node;
}

function storageGet(storage, key) {
  try { return storage.getItem(key); } catch { return null; }
}

function storageSet(storage, key, value) {
  try { storage.setItem(key, value); } catch { /* Storage may be disabled. */ }
}

const suppliedToken = location.hash.slice(1);
let token = storageGet(sessionStorage, "daedalus.web-token");
if (/^[0-9a-f]{32}$/.test(suppliedToken)) {
  token = suppliedToken;
  storageSet(sessionStorage, "daedalus.web-token", token);
  history.replaceState(null, "", location.pathname + location.search);
}

const sessionId = crypto.randomUUID();
let workspaceId = new URLSearchParams(location.search).get("workspace");
let activeWorkspace = null;
let paneId = null;
let workspaceGeneration = 0;
let stateFlight;
let eventCursor = null;
let daemonEpoch = null;
let actionEvents = [];
let eventsFlight;
let noticeTimer;
const roleLabels = { agent: "Agent", service: "Service", runner: "Runner" };
const reviewLabels = { agent: "Coding agent", service: "Development server", runner: "Tests" };
const errorLabels = { spawn_failed: "Spawn failed", invalid_request: "Invalid request", io_error: "I/O error" };
const knownReads = new Set([
  "workspace.list", "workspace.state", "workspace.inspect", "workspace.recent", "session.inspect",
  "worktree.list", "setup.inspect",
  "terminal.snapshot", "terminal.updates", "terminal.scrollback", "terminal.search",
  "terminal.failure_trace", "terminal.preview_image",
  "settings.get", "widget.preview", "widget.results", "widget.template.list", "widget.template.decode", "widget.template.encode",
  "sharing.preview_import", "sharing.resolve_import", "sharing.export", "sharing.preview_creation", "sharing.repo_status",
  "agent.list", "agent.board", "agent.inbox", "agent.timeline", "agent.plan.get", "workspace.activity",
]);

function announce(message, error = false) {
  clearTimeout(noticeTimer);
  const status = byId("status");
  status.textContent = message;
  status.dataset.error = String(error);
  if (!error) noticeTimer = setTimeout(() => { status.textContent = ""; }, 5000);
}

async function request(path, payload, mutates = false) {
  if (!token) throw new Error("Open the workbench link printed by the daemon to connect.");
  const headers = { Authorization: "Bearer " + token };
  const options = { headers, signal: AbortSignal.timeout(mutates ? 120000 : 6000) };
  if (payload) {
    options.method = "POST";
    headers["Content-Type"] = "application/json";
    options.body = JSON.stringify(payload);
    if (new TextEncoder().encode(options.body).length > 2 * 1024 * 1024) {
      throw new Error("This action exceeds the daemon’s 2 MiB request limit.");
    }
  }
  let response;
  try {
    response = await fetch(path, options);
  } catch {
    const error = new Error(mutates
      ? "The daemon did not confirm the action. Refresh to see whether it took effect."
      : "Cannot reach the daemon. Check that it is running, then refresh.");
    error.unconfirmed = mutates;
    throw error;
  }
  const body = await response.json().catch(() => null);
  if (!response.ok || !body) {
    const error = new Error(body?.error?.message || "Unexpected response. Refresh and try again.");
    error.code = body?.error?.code;
    error.unconfirmed = mutates && (!body || [502, 504].includes(response.status));
    throw error;
  }
  return body;
}

async function execute(action, fields = {}, { replayUnconfirmed = true } = {}) {
  const mutates = !knownReads.has(action);
  const path = "/api/v2/actions/" + action;
  const payload = { request_id: mutates ? crypto.randomUUID() : null, session_id: sessionId, request: { action, ...fields } };
  const epoch = daemonEpoch;
  let reply;
  try {
    reply = await request(path, payload, mutates);
  } catch (error) {
    if (!replayUnconfirmed || !error.unconfirmed || !epoch) throw error;
    // Reconcile through read endpoints before replaying the same request ID.
    // A daemon restart loses the original deduplication record.
    try {
      const page = await refreshEvents();
      if (page.cursor.epoch !== epoch) throw error;
      await loadWorkspace();
      if (daemonEpoch !== epoch) throw error;
    } catch {
      throw error;
    }
    reply = await request(path, payload, mutates);
  }
  daemonEpoch = reply.cursor.epoch;
  return reply.result.value;
}

function rpc(result, key) {
  if (result && Object.hasOwn(result, key)) return result[key];
  throw new Error("Unexpected response. Refresh and try again.");
}

function updateUrl() {
  const url = new URL(location.href);
  if (workspaceId) url.searchParams.set("workspace", workspaceId);
  else url.searchParams.delete("workspace");
  history.replaceState(null, "", url);
}

function paneSummary(id = paneId) {
  return activeWorkspace?.panes.find((pane) => pane.id === id);
}

function chooseWorkspace(id) {
  if (workspaceId !== id) {
    workspaceGeneration++;
    workspaceId = id;
    activeWorkspace = null;
    setPane(null);
    updateUrl();
    byId("activity").hidden = true;
  }
  return refreshWorkspace();
}

function markCurrent(parent, active) {
  for (const node of parent.children) {
    if (node.dataset.id === active) node.setAttribute("aria-current", "true");
    else node.removeAttribute("aria-current");
  }
}

function renderNavigation(id, entries, active, select) {
  const parent = byId(id);
  const signature = JSON.stringify(entries);
  if (parent.dataset.signature !== signature) {
    const focused = parent.contains(document.activeElement) ? document.activeElement.dataset.id : null;
    parent.replaceChildren(...entries.map(([id, label, detail, role]) => {
      const node = button(label, () => select(id));
      node.dataset.id = id;
      node.dataset.testid = (parent.id === "workspaces" ? "workspace-" : "terminal-") + id;
      if (detail && parent.id === "workspaces") {
        const branch = element("span", detail);
        branch.className = "workspace-card-branch";
        node.append(branch);
      } else if (detail) node.title = detail;
      if (role) node.dataset.role = role;
      return node;
    }));
    parent.dataset.signature = signature;
    if (focused) {
      const target = [...parent.children].find((node) => node.dataset.id === (entries.some(([id]) => id === focused) ? focused : active));
      (target || byId(parent.id === "workspaces" ? "new-workspace" : "add-terminal")).focus({ preventScroll: true });
    }
  }
  markCurrent(parent, active);
}

function cycleNavigation(event, id, active, select) {
  const parent = byId(id);
  const keys = id === "workspaces" ? ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"] : ["ArrowLeft", "ArrowRight"];
  if (!keys.includes(event.key) || !parent.contains(event.target)) return;
  const nodes = [...parent.children].filter((node) => node.dataset.id);
  if (!nodes.length) return;
  event.preventDefault();
  const index = nodes.indexOf(event.target);
  const next = nodes[(index + (["ArrowDown", "ArrowRight"].includes(event.key) ? 1 : -1) + nodes.length) % nodes.length];
  if (active !== next.dataset.id) select(next.dataset.id);
  next.focus();
}

on("workspaces", "keydown", (event) => cycleNavigation(event, "workspaces", workspaceId, chooseWorkspace));
on("terminals", "keydown", (event) => cycleNavigation(event, "terminals", paneId, setPane));

const railToggle = byId("toggle-workspaces");
const workspaceRail = byId("workspace-rail");
function setWorkspaceRail(visible) {
  const returnFocus = !visible && workspaceRail.contains(document.activeElement);
  workspaceRail.hidden = !visible;
  workspaceRail.parentElement.dataset.rail = String(visible);
  railToggle.setAttribute("aria-expanded", String(visible));
  if (returnFocus) railToggle.focus();
}
setWorkspaceRail(storageGet(localStorage, "daedalus.browser.show-workspaces") !== "false");
on("toggle-workspaces", "click", () => {
  const visible = workspaceRail.hidden;
  setWorkspaceRail(visible);
  storageSet(localStorage, "daedalus.browser.show-workspaces", String(visible));
});

function labeledPanes(panes) {
  const roleCounts = new Map();
  return panes.map((pane) => {
    const count = (roleCounts.get(pane.role) ?? 0) + 1;
    roleCounts.set(pane.role, count);
    return [pane, roleLabels[pane.role] + (count > 1 ? " " + count : "")];
  });
}

function renderWorkspace(workspace) {
  const empty = byId("empty-state");
  byId("workspace-name").textContent = workspace?.name ?? "Daedalus";
  for (const [id, label] of [["workspace-branch", workspace?.git_branch], ["workspace-path", workspace?.root_dir]]) {
    const node = byId(id);
    node.textContent = label ?? "";
    node.title = label ?? "";
    node.hidden = !label;
  }
  for (const id of ["workspace-actions", "add-terminal", "workspace-details", "open-board", "open-activity"]) byId(id).hidden = !workspace;
  const hasRepo = Boolean(workspace?.project?.repository);
  byId("open-worktrees").disabled = !hasRepo;
  byId("quick-worktrees").hidden = !hasRepo;
  byId("provision").hidden = !workspace?.default_panes_pending;
  if (workspace) {
    const git = workspace.git_status;
    const lines = [
      workspace.project?.repository ? "Repository · " + workspace.project.repository : null,
      workspace.git_branch ? "Git · " + workspace.git_branch + (git?.dirty ? " · Local changes" : "") +
        (git?.ahead ? " · Ahead " + git.ahead : "") + (git?.behind ? " · Behind " + git.behind : "") : null,
      ...workspace.bound_ports.map((port) => "Port " + port.host_port + (port.service ? " · " + port.service : "")),
      ...workspace.containers.map((container) => container.name + " · " + (container.health ?? container.state)),
      ...workspace.external_statuses.map((status) => status.label + " · " + status.level + (status.detail ? " · " + status.detail : "")),
    ].filter(Boolean);
    const list = byId("workspace-info");
    const signature = JSON.stringify(lines);
    if (list.dataset.signature !== signature) {
      list.dataset.signature = signature;
      list.replaceChildren(...(lines.length ? lines : ["No additional workspace details."]).map((line) => element("li", line)));
    }
  }
  if (!workspace?.panes.some(({ id }) => id === paneId)) {
    const preferred = workspace && storageGet(localStorage, "daedalus.browser.pane." + workspace.id);
    setPane(workspace?.panes.find(({ id }) => id === preferred)?.id ?? workspace?.panes[0]?.id ?? null);
  }
  renderNavigation("terminals", labeledPanes(workspace?.panes ?? []).map(([pane, name]) => {
    const status = typeof pane.status === "string" ? pane.status : "exited";
    return [pane.id, name + (status === "exited" ? " · exited" : ""), [pane.launch_preset, status].filter(Boolean).join(" · "), pane.role];
  }), paneId, setPane);
  const currentPane = paneSummary();
  if (currentPane) byId("terminal-capture").readOnly = typeof currentPane.status !== "string";
  empty.hidden = Boolean(paneId);
  if (!paneId) empty.textContent = workspace ? "This workspace has no open terminals." : "No open workspaces. Create a workspace to get started.";
  document.dispatchEvent(new CustomEvent("workbench:workspace", { detail: workspace }));
}

async function loadWorkspace() {
  const generation = workspaceGeneration;
  const entries = rpc(await execute("workspace.list"), "Workspaces");
  if (generation !== workspaceGeneration) return;
  const next = entries.some(({ id }) => id === workspaceId) ? workspaceId : entries[0]?.id ?? null;
  if (workspaceId !== next) {
    workspaceId = next;
    setPane(null);
    updateUrl();
  }
  renderNavigation("workspaces", entries.map(({ id, name, git_branch: branch }) => [id, name, branch]), workspaceId, chooseWorkspace);
  const workspace = workspaceId ? rpc(await execute("workspace.state", { workspace_id: workspaceId }), "WorkspaceResolved") : null;
  if (generation !== workspaceGeneration) return;
  activeWorkspace = workspace;
  renderWorkspace(workspace);
  renderActivity();
}

function refreshWorkspace(force = false) {
  if (stateFlight) {
    const needsReload = force || workspaceGeneration !== stateFlightGeneration;
    return stateFlight.then(() => needsReload ? refreshWorkspace() : undefined);
  }
  stateFlightGeneration = workspaceGeneration;
  stateFlight = loadWorkspace().catch((error) => {
    if (error.code !== "workspace_not_found") {
      announce(error.message, true);
      if (!activeWorkspace) byId("empty-state").textContent = error.message;
    }
  }).finally(() => {
    stateFlight = null;
    byId("workspaces").setAttribute("aria-busy", "false");
  });
  return stateFlight;
}
let stateFlightGeneration = -1;

const actionLabels = {
  "workspace.create_manual": "Opened workspace", "workspace.create": "Opened workspace",
  "workspace.create_and_provision": "Created workspace",
  "workspace.close": "Closed workspace", "workspace.provision": "Started default terminals",
  "worktree.create": "Opened worktree", "setup.save_and_launch": "Saved terminal setup",
  "setup.launch_reviewed": "Launched terminal assignments", "setup.launch_runner": "Started saved runner",
  "setup.install": "Started installer",
  "terminal.spawn": "Started terminal", "terminal.close": "Closed terminal",
  "terminal.input": "Sent terminal input", "terminal.send_bytes": "Sent terminal input",
  "terminal.paste": "Pasted terminal input", "terminal.resize": "Resized terminal",
  "terminal.take_resize_ownership": "Took control of terminal size", "terminal.replace_agent": "Replaced agent",
  "terminal.forward_failure": "Forwarded failure", "workspace.run_manifest_action": "Ran project action",
  "settings.update": "Updated shared settings",
  "widget.create": "Added widget", "widget.update": "Updated widget", "widget.duplicate": "Duplicated widget",
  "widget.remove": "Removed widget", "widget.move": "Moved widget", "widget.pin": "Changed widget pin",
  "widget.refresh": "Refreshed widget", "widget.activate": "Ran widget action", "widget.invoke": "Ran widget action",
  "widget.template.update": "Updated widget templates",
  "sharing.apply_import": "Imported workspace settings", "sharing.apply_creation": "Created workspace from shared settings",
  "agent.join": "Registered participant", "agent.leave": "Removed participant",
  "agent.select_orchestrator": "Selected orchestrator", "agent.set_approval_mode": "Updated approval mode",
  "agent.dispatch": "Requested task", "agent.dispatch_checked": "Requested task",
  "agent.approve": "Approved task", "agent.reject": "Rejected task",
  "agent.claim": "Claimed task", "agent.finish": "Finished task", "agent.cancel": "Canceled task", "agent.send": "Sent agent message",
  "agent.plan.apply": "Updated goal plan",
  "status.publish": "Published external status", "status.clear": "Cleared external status", "status.set_agent": "Updated agent state",
};
const originLabels = {
  daemon_rpc: "Daemon RPC", desktop_declared: "Desktop (declared)", cli_declared: "CLI (declared)",
  http: "HTTP", human_authenticated: "Human (authenticated)",
  automation_authenticated: "Automation (authenticated)", daemon_background: "Daemon (background)",
};

function renderActivity() {
  const items = actionEvents.filter((event) => event.workspace_id === workspaceId).slice(-10).reverse();
  const list = byId("events");
  const key = items.map(({ cursor }) => cursor.epoch + "/" + cursor.sequence).join(",");
  byId("activity").hidden = !items.length;
  if (list.dataset.cursor === key) return;
  list.dataset.cursor = key;
  list.replaceChildren(...items.map(({ action, origin }) =>
    element("li", (actionLabels[action] ?? action) + " · " + (originLabels[origin] ?? "Unknown"))));
}

function refreshEvents() {
  if (eventsFlight) return eventsFlight;
  const after = eventCursor ? "?epoch=" + eventCursor.epoch + "&after=" + eventCursor.sequence : "";
  eventsFlight = request("/api/v2/events" + after).then((page) => {
    eventCursor = page.cursor;
    actionEvents = [...(page.gap ? [] : actionEvents), ...page.events].slice(-256);
    renderActivity();
    document.dispatchEvent(new CustomEvent("workbench:events", { detail: page }));
    return page;
  }).finally(() => { eventsFlight = null; });
  return eventsFlight;
}

// One view follows the active pane. The daemon owns the VT, its grid and history.
const screen = byId("screen");
const viewport = byId("terminal-viewport");
const capture = byId("terminal-capture");
const encoder = new TextEncoder();
const terminal = {
  generation: 0, grid: null, owner: null, history: null, historyOffset: 0, historyRequest: 0,
  matches: [], matchIndex: -1, searchRequest: 0, pressedMouse: null, mouseCell: "",
};
let terminalFlight = false;
let resizeTimer;
let resizeFlight = false;
let lastResize;
let renderDeferred = false;

function setPane(id) {
  if (paneId === id) return;
  const hadFocus = document.activeElement === capture || byId("terminal-area").contains(document.activeElement);
  paneId = id;
  if (paneId && workspaceId) storageSet(localStorage, "daedalus.browser.pane." + workspaceId, paneId);
  Object.assign(terminal, {
    generation: terminal.generation + 1, grid: null, owner: null, history: null, historyOffset: 0,
    matches: [], matchIndex: -1, pressedMouse: null, mouseCell: "",
  });
  terminal.historyRequest++;
  terminal.searchRequest++;
  lastResize = null;
  renderDeferred = false;
  byId("pane-id").textContent = id ?? "";
  byId("terminal-layout").hidden = !id;
  byId("terminal-input").value = "";
  byId("search-result").textContent = "";
  byId("search").value = "";
  capture.value = "";
  screen.replaceChildren();
  viewport.scrollTo(0, 0);
  markCurrent(byId("terminals"), id);
  updateSearchButtons();
  updateTerminalMeta();
  if (!id && hadFocus) {
    const create = workspaceRail.hidden ? railToggle : byId("new-workspace");
    (activeWorkspace ? byId("add-terminal") : create).focus();
  }
  if (id) void pollTerminal();
  document.dispatchEvent(new CustomEvent("workbench:pane"));
}

const ansiDark = [
  "#101419", "#f48e86", "#a4d68d", "#f5cf7b", "#a3bcff", "#e9a6f0", "#8cddd8", "#d2d9e3",
  "#8595a8", "#ffc0b6", "#c5f3ab", "#ffe398", "#bcd4ff", "#f6c4ff", "#adf9f3", "#f9fbfd",
];
const ansiLight = [
  "#162330", "#a1322b", "#2c6323", "#74510c", "#2c4994", "#80458c", "#1b6365", "#526476",
  "#566879", "#9f3931", "#336b24", "#775711", "#335bac", "#895294", "#256e70", "#243043",
];
function terminalColor(color, fallback) {
  if (!color || color === "Default") return fallback;
  if (color.Rgb) return "rgb(" + color.Rgb.join(" ") + ")";
  const index = color.Indexed;
  if (index < 16) return "var(--ansi-" + index + ")";
  if (index < 232) {
    const value = index - 16;
    const channel = (component) => component === 0 ? 0 : 55 + 40 * component;
    return "rgb(" + [Math.floor(value / 36), Math.floor(value / 6) % 6, value % 6].map(channel).join(" ") + ")";
  }
  const gray = 8 + (index - 232) * 10;
  return "rgb(" + [gray, gray, gray].join(" ") + ")";
}

function safeTerminalLink(url) {
  try {
    const link = new URL(url);
    return ["http:", "https:"].includes(link.protocol) ? link.href : null;
  } catch { return null; }
}

function rowNode(row, cursor, match) {
  const node = element("span");
  node.className = "terminal-row";
  node.dataset.row = row.abs_row;
  const runs = [];
  for (let col = 0; col < row.cells.length; col++) {
    const cell = row.cells[col];
    if (!cell.width) continue;
    const flags = new Set(typeof cell.flags === "string" ? cell.flags.split(" | ") : []);
    let fg = terminalColor(cell.fg, "var(--text)");
    let bg = terminalColor(cell.bg, "var(--well)");
    if (flags.has("INVERSE")) [fg, bg] = [bg, fg];
    const url = row.links?.find(({ start, end }) => start <= col && col < end)?.url;
    const isCursor = cursor != null && col <= cursor && cursor < col + cell.width;
    const highlighted = match && col + cell.width > match.start_col && col < match.end_col;
    const key = JSON.stringify([cell.flags, fg, bg, url, isCursor, highlighted, cell.width]);
    const previous = runs.at(-1);
    if (previous?.key === key && cell.width === 1) {
      previous.text += cell.text || " ";
    } else {
      runs.push({ key, col, fg, bg, flags, url, isCursor, highlighted, width: cell.width, text: cell.text || " " });
    }
  }
  for (const run of runs) {
    const href = run.url && safeTerminalLink(run.url);
    const part = element(href ? "a" : "span", run.text);
    part.className = "terminal-cells";
    if (href) {
      part.href = href;
      part.dataset.column = run.col;
      part.target = "_blank";
      part.rel = "noopener noreferrer";
      part.title = href;
    }
    if (run.width > 1) {
      part.classList.add("fixed-cell");
      part.style.setProperty("--cells", run.width);
    }
    if (run.isCursor) part.classList.add("terminal-cursor");
    if (run.highlighted) part.classList.add("terminal-match");
    if (run.fg !== "var(--text)") part.style.color = run.fg;
    if (run.bg !== "var(--well)") part.style.backgroundColor = run.bg;
    if (run.flags.has("BOLD")) part.style.fontWeight = "bold";
    if (run.flags.has("ITALIC")) part.style.fontStyle = "italic";
    const decoration = [run.flags.has("UNDERLINE") || href ? "underline" : "", run.flags.has("STRIKETHROUGH") ? "line-through" : ""].filter(Boolean);
    if (decoration.length) part.style.textDecoration = decoration.join(" ");
    if (run.flags.has("DIM")) part.style.opacity = ".65";
    node.append(part);
  }
  return node;
}

function selectedTerminalText() {
  const selection = getSelection();
  if (!selection?.isCollapsed && screen.contains(selection.anchorNode) && screen.contains(selection.focusNode)) return selection.toString();
  return "";
}

function drawTerminal() {
  const grid = terminal.grid;
  if (!grid) return;
  if (selectedTerminalText()) {
    renderDeferred = true;
    return;
  }
  renderDeferred = false;
  const rows = terminal.history ?? grid.rows_data;
  const match = terminal.matches[terminal.matchIndex];
  rows.forEach((row, index) => {
    if (!row) return;
    const cursor = !terminal.history && grid.cursor.visible && index === grid.cursor.row ? grid.cursor.col : null;
    const highlight = match?.abs_row === row.abs_row ? match : null;
    const old = screen.children[index];
    if (old?.row === row && old.cursor === cursor && old.highlight === highlight) return;
    const node = rowNode(row, cursor, highlight);
    Object.assign(node, { row, cursor, highlight });
    const focused = document.activeElement;
    const restoreLink = focused instanceof HTMLAnchorElement && old?.contains(focused);
    const replacement = restoreLink && old.row?.abs_row === row.abs_row
      ? [...node.querySelectorAll("a")].find((link) => link.href === focused.href && link.dataset.column === focused.dataset.column)
      : null;
    if (old) old.replaceWith(node);
    else screen.append(node);
    if (restoreLink) (replacement ?? byId("terminal-capture")).focus({ preventScroll: true });
  });
  while (screen.children.length > rows.length) {
    const discarded = screen.lastElementChild;
    const restoresFocus = discarded.contains(document.activeElement);
    discarded.remove();
    if (restoresFocus) byId("terminal-capture").focus({ preventScroll: true });
  }
}

document.addEventListener("selectionchange", () => {
  if (renderDeferred && !selectedTerminalText()) drawTerminal();
});
screen.addEventListener("copy", (event) => {
  const text = selectedTerminalText();
  if (!text || !event.clipboardData) return;
  event.preventDefault();
  event.clipboardData.setData("text/plain", text);
});

function updateTerminalMeta() {
  const grid = terminal.grid;
  const own = terminal.owner === sessionId;
  const take = byId("take-size");
  const before = byId("older-output");
  const back = byId("live-output");
  screen.dataset.mouse = String(Boolean(grid?.terminal_modes?.mouse && grid.terminal_modes.mouse !== "Off"));
  take.disabled = !grid || own;
  take.textContent = own ? "Controlling size" : "Take control of size";
  before.disabled = !grid || grid.scrollback_len <= terminal.historyOffset;
  back.hidden = !terminal.historyOffset;
  byId("terminal-meta").textContent = grid
    ? grid.cols + " × " + grid.rows + (grid.activity?.title ? " · " + grid.activity.title : "") +
      (terminal.historyOffset ? " · History" : "") + (terminal.owner && !own ? " · Size controlled by another session" : "")
    : paneId ? "Loading terminal…" : "";
}

function followLive() {
  terminal.historyRequest++;
  terminal.historyOffset = 0;
  terminal.history = null;
  updateTerminalMeta();
  drawTerminal();
}

function resetHistory() {
  terminal.matches = [];
  terminal.matchIndex = -1;
  terminal.searchRequest++;
  byId("search-result").textContent = "";
  updateSearchButtons();
  followLive();
}

function applyTerminalUpdate(update) {
  if (terminal.owner !== update.resize_owner) {
    terminal.owner = update.resize_owner;
    lastResize = null;
    if (terminal.owner === sessionId) scheduleResize();
  }
  let grid = terminal.grid;
  if (update.snapshot) grid = update.snapshot;
  for (const delta of update.deltas) {
    if (!grid || delta.seq !== grid.seq + 1) {
      terminal.grid = null;
      return;
    }
    const rows = grid.rows_data.slice(0, delta.rows);
    for (const row of delta.dirty_rows) rows[row.row_index] = row;
    const { dirty_rows, ...metadata } = delta;
    grid = { ...metadata, rows_data: rows, scrollback_len: delta.scrollback_len ?? grid.scrollback_len };
  }
  if (grid && terminal.grid?.history_generation !== grid.history_generation && terminal.grid) resetHistory();
  terminal.grid = grid;
  updateTerminalMeta();
  if (update.snapshot || update.deltas.length) {
    drawTerminal();
    document.dispatchEvent(new CustomEvent("workbench:grid"));
  }
}

async function pollTerminal() {
  if (!paneId || terminalFlight || document.hidden) return;
  const target = paneId;
  const generation = terminal.generation;
  terminalFlight = true;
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
      if (error.code === "pane_not_found") void refreshWorkspace();
      else if (!terminal.grid) byId("terminal-meta").textContent = error.message;
    }
  } finally {
    terminalFlight = false;
    if (generation !== terminal.generation) void pollTerminal();
  }
}

async function showHistory(offset) {
  const grid = terminal.grid;
  if (!paneId || !grid) return;
  const clamped = Math.max(0, Math.min(grid.scrollback_len, offset));
  if (!clamped) { followLive(); return; }
  const historyRequest = ++terminal.historyRequest;
  const target = paneId;
  try {
    const result = rpc(await execute("terminal.scrollback", {
      pane_id: target, offset_from_bottom: clamped, count: Math.min(200, grid.rows),
    }), "ScrollbackRows");
    if (historyRequest !== terminal.historyRequest) return;
    terminal.history = result.rows;
    terminal.historyOffset = Math.min(result.total_scrollback, clamped);
    updateTerminalMeta();
    drawTerminal();
  } catch (error) {
    if (historyRequest === terminal.historyRequest) announce(error.message, true);
  }
}

on("older-output", "click", () => void showHistory(terminal.historyOffset + (terminal.grid?.rows ?? 0)));
on("live-output", "click", () => {
  followLive();
  capture.focus({ preventScroll: true });
});

function toggleSearch(open = byId("search-form").hidden) {
  if (!paneId) return;
  byId("search-form").hidden = !open;
  byId("toggle-search").setAttribute("aria-expanded", String(open));
  (open ? byId("search") : byId("toggle-search")).focus();
}
on("toggle-search", "click", () => toggleSearch());
on("search-form", "keydown", (event) => {
  if (event.key === "Escape") {
    event.stopPropagation();
    toggleSearch(false);
  }
});
function updateSearchButtons() {
  for (const id of ["previous-match", "next-match"]) byId(id).disabled = terminal.matches.length < 2;
}
async function showMatch(index) {
  const count = terminal.matches.length;
  if (!count) return;
  terminal.matchIndex = (index + count) % count;
  const match = terminal.matches[terminal.matchIndex];
  byId("search-result").textContent = count + (count === 1 ? " match · row " : " matches · row ") +
    (match.abs_row + 1) + (count > 1 ? " · " + (terminal.matchIndex + 1) + " of " + count : "");
  const bottom = terminal.grid?.rows_data.at(-1)?.abs_row;
  if (bottom != null && !terminal.grid.rows_data.some(({ abs_row }) => abs_row === match.abs_row)) {
    await showHistory(bottom - match.abs_row - Math.floor(terminal.grid.rows / 2));
  } else followLive();
  const highlighted = screen.querySelector(".terminal-match");
  if (highlighted) {
    const view = viewport.getBoundingClientRect();
    const range = highlighted.getBoundingClientRect();
    if (range.left < view.left || range.right > view.right) viewport.scrollLeft += range.left - view.left - 24;
    if (range.top < view.top || range.bottom > view.bottom) viewport.scrollTop += range.top - view.top - 24;
  }
}
on("previous-match", "click", () => void showMatch(terminal.matchIndex - 1));
on("next-match", "click", () => void showMatch(terminal.matchIndex + 1));
on("search-form", "submit", async (event) => {
  event.preventDefault();
  if (!paneId) return;
  const searchRequest = ++terminal.searchRequest;
  byId("search-result").textContent = "Searching…";
  try {
    const result = rpc(await execute("terminal.search", {
      pane_id: paneId, query: byId("search").value, case_sensitive: byId("case-sensitive").checked,
    }), "SearchMatches");
    if (searchRequest !== terminal.searchRequest) return;
    terminal.matches = result.matches;
    terminal.matchIndex = -1;
    updateSearchButtons();
    if (!result.matches.length) {
      byId("search-result").textContent = "No matching terminal text.";
      drawTerminal();
      return;
    }
    await showMatch(0);
  } catch (error) {
    if (searchRequest === terminal.searchRequest) byId("search-result").textContent = error.message;
  }
});

function metrics() {
  const measured = byId("terminal-measure").getBoundingClientRect();
  return { cell: measured.width, line: measured.height };
}
function terminalSize() {
  const base = terminal.grid ?? { cols: 120, rows: 40 };
  if (viewport.hidden || !viewport.clientWidth) return { cols: base.cols, rows: base.rows };
  const { cell, line } = metrics();
  const css = getComputedStyle(viewport);
  return {
    cols: Math.max(12, Math.min(300, Math.floor((viewport.clientWidth - parseFloat(css.paddingLeft) - parseFloat(css.paddingRight)) / cell))),
    rows: Math.max(4, Math.min(120, Math.floor((viewport.clientHeight - parseFloat(css.paddingTop) - parseFloat(css.paddingBottom)) / line))),
  };
}
function scheduleResize() {
  clearTimeout(resizeTimer);
  resizeTimer = setTimeout(() => void resizeOwnedTerminal(), 90);
}
async function resizeOwnedTerminal() {
  if (!paneId || terminal.owner !== sessionId || !terminal.grid || resizeFlight) return;
  const target = paneId;
  const size = terminalSize();
  const signature = [target, size.cols, size.rows].join("/");
  if (signature === lastResize) return;
  if (size.cols === terminal.grid.cols && size.rows === terminal.grid.rows) return;
  resizeFlight = true;
  lastResize = signature;
  try {
    await execute("terminal.resize", { pane_id: target, ...size });
  } catch (error) {
    if (paneId === target) {
      announce(error.message, true);
      void pollTerminal();
    }
  } finally {
    resizeFlight = false;
    if (paneId !== target || JSON.stringify(size) !== JSON.stringify(terminalSize())) scheduleResize();
  }
}
new ResizeObserver(scheduleResize).observe(viewport);
on("take-size", "click", async () => {
  const id = paneId;
  const take = byId("take-size");
  take.disabled = true;
  try {
    const result = await execute("terminal.take_resize_ownership", { pane_id: id });
    if (paneId !== id) return;
    terminal.owner = result.owner;
    lastResize = null;
    scheduleResize();
  } catch (error) {
    announce(error.message, true);
  } finally {
    updateTerminalMeta();
  }
});

let pendingWrites = [];
let writeTimer;
let sendingWrites = false;

function sendTerminal(action, field, value, target = paneId) {
  if (!target || (target === paneId && capture.readOnly)) return;
  const tail = pendingWrites.at(-1);
  if (tail?.target === target && tail.action === action && action !== "terminal.paste" && tail.value.length + value.length <= 4096) {
    tail.value = tail.value.concat(value);
  } else {
    pendingWrites.push({ action, field, value, target });
  }
  if (!sendingWrites && !writeTimer) writeTimer = setTimeout(() => void flushTerminalWrites(), 24);
}

async function flushTerminalWrites() {
  writeTimer = null;
  sendingWrites = true;
  try {
    while (pendingWrites.length) {
      const write = pendingWrites.shift();
      const fields = { pane_id: write.target, [write.field]: write.value };
      if (write.action === "terminal.input") fields.submit = false;
      try {
        await execute(write.action, fields);
        if (write.target === paneId) void pollTerminal();
      } catch (error) {
        announce(error.message, true);
        if (error.unconfirmed) pendingWrites = pendingWrites.filter(({ target }) => target !== write.target);
      }
    }
  } finally {
    sendingWrites = false;
  }
}

const raw = (data) => sendTerminal("terminal.send_bytes", "data", typeof data === "string" ? [...encoder.encode(data)] : data);
const sendText = (text, target) => sendTerminal("terminal.input", "text", text, target);
function sendPaste(text) {
  if (!text) return;
  if (encoder.encode(text).length > 256 * 1024) {
    announce("Clipboard text is too large. Paste up to 256 KiB at a time.", true);
    return;
  }
  followLive();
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
  if (cursorKeys[key]) return escapePrefix + "[" + (modifier === 1 ? "" : "1;" + modifier) + cursorKeys[key];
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

let composition;
let finalComposition = null;
capture.addEventListener("compositionstart", () => {
  composition = { target: paneId };
  finalComposition = null;
});
capture.addEventListener("compositionend", (event) => {
  const target = composition?.target;
  composition = null;
  finalComposition = event.data;
  capture.value = "";
  if (event.data && target && target === paneId) {
    followLive();
    sendText(event.data, target);
  }
});
capture.addEventListener("input", (event) => {
  if (event.isComposing || composition) return;
  const text = event.data ?? capture.value;
  capture.value = "";
  if (event.inputType === "insertCompositionText" && text === finalComposition) {
    finalComposition = null;
    return;
  }
  finalComposition = null;
  if (text) {
    followLive();
    if (event.inputType === "insertFromPaste") sendPaste(text);
    else sendText(text);
  }
});
capture.addEventListener("keydown", (event) => {
  if (event.isComposing || event.keyCode === 229 || capture.readOnly) return;
  const shortcut = (event.ctrlKey || event.metaKey) && !event.altKey;
  const control = event.key.toLowerCase();
  if (shortcut && control === "k" && event.shiftKey) return;
  if (shortcut && control === "f") {
    event.preventDefault();
    event.stopPropagation();
    toggleSearch(true);
    return;
  }
  if (shortcut && control === "c" && (event.shiftKey || selectedTerminalText())) {
    const text = selectedTerminalText();
    if (text) {
      event.preventDefault();
      void copyText(text);
    }
    return;
  }
  if (event.metaKey || (shortcut && control === "v") || (event.shiftKey && event.key === "Tab")) return;
  if (event.shiftKey && ["PageUp", "PageDown"].includes(event.key)) {
    event.preventDefault();
    void showHistory(terminal.historyOffset + (event.key === "PageUp" ? 1 : -1) * (terminal.grid?.rows ?? 0));
    return;
  }
  const data = keySequence(event);
  if (data != null) {
    event.preventDefault();
    event.stopPropagation();
    followLive();
    raw(data);
  }
});

function onPaste(event) {
  const data = event.clipboardData;
  if (!data) return;
  event.preventDefault();
  sendPaste(data.getData("text/plain"));
}
capture.addEventListener("paste", onPaste);
screen.addEventListener("paste", onPaste);

function mouseModes() {
  const modes = terminal.grid?.terminal_modes;
  return modes && modes.mouse !== "Off" && terminal.historyOffset === 0 && !capture.readOnly ? modes : null;
}

function cellAtPointer(event, clamp = false) {
  const grid = terminal.grid;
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
  if (event.target.closest("a") && (event.ctrlKey || event.metaKey)) return;
  if (event.pointerType !== "mouse" || event.shiftKey || ![0, 1, 2].includes(event.button)) return;
  if (!mouseReport(event, event.button, "down")) return;
  event.preventDefault();
  terminal.pressedMouse = { button: event.button, pointer: event.pointerId };
  viewport.setPointerCapture(event.pointerId);
  focusTerminalCapture(event);
});
viewport.addEventListener("pointermove", (event) => {
  if (event.pointerType !== "mouse" || event.shiftKey) return;
  const mouse = mouseModes()?.mouse;
  if (mouse !== "Any" && !(mouse === "Drag" && terminal.pressedMouse)) return;
  const point = cellAtPointer(event);
  if (!point) return;
  const cell = point.x + "/" + point.y;
  if (terminal.mouseCell === cell) return;
  terminal.mouseCell = cell;
  mouseReport(event, 32 + (terminal.pressedMouse?.button ?? 3), "move");
});
function endMouse(event) {
  const press = terminal.pressedMouse;
  terminal.mouseCell = "";
  if (!press || press.pointer !== event.pointerId) return;
  if (event.type === "pointerup" && event.button !== press.button) return;
  if (mouseModes()?.mouse !== "Press") mouseReport(event, press.button, "up", true);
  terminal.pressedMouse = null;
}
viewport.addEventListener("pointerup", (event) => {
  if (terminal.pressedMouse) {
    endMouse(event);
  } else if (event.button === 0 && !selectedTerminalText() && !event.target.closest("a")) {
    focusTerminalCapture(event);
  }
});
viewport.addEventListener("pointercancel", endMouse);
viewport.addEventListener("lostpointercapture", endMouse);
viewport.addEventListener("contextmenu", (event) => {
  if (mouseModes() && !event.shiftKey) event.preventDefault();
});
viewport.addEventListener("wheel", (event) => {
  if (!terminal.grid || event.deltaY === 0 || event.ctrlKey || Math.abs(event.deltaX) > Math.abs(event.deltaY)) return;
  const modes = mouseModes();
  if (modes && !event.shiftKey && mouseReport(event, event.deltaY < 0 ? 64 : 65, "wheel")) {
    event.preventDefault();
    return;
  }
  if ((event.deltaY < 0 && viewport.scrollTop > 0) ||
      (event.deltaY > 0 && viewport.scrollTop < viewport.scrollHeight - viewport.clientHeight)) return;
  if (!terminal.historyOffset && event.deltaY > 0) return;
  event.preventDefault();
  const magnitude = event.deltaMode === WheelEvent.DOM_DELTA_PIXEL ? Math.ceil(Math.abs(event.deltaY) / metrics().line) : Math.abs(event.deltaY);
  void showHistory(terminal.historyOffset + Math.min(terminal.grid.rows, Math.max(1, magnitude)) * -Math.sign(event.deltaY));
}, { passive: false });

function focusTerminalCapture(event) {
  if (paneId) {
    if (event) {
      const rect = viewport.getBoundingClientRect();
      capture.style.left = Math.max(0, event.clientX - rect.left + viewport.scrollLeft) + "px";
      capture.style.top = Math.max(0, event.clientY - rect.top + viewport.scrollTop) + "px";
    }
    capture.focus({ preventScroll: true });
  }
}
async function copyText(text) {
  try {
    await localClipboardWrite(text);
    announce("Terminal selection copied.");
  } catch {
    announce("Clipboard access was denied. Use your browser’s copy command on the selection.", true);
  }
}

const dialogs = [...document.querySelectorAll("dialog")];
const dialogOrigins = new WeakMap();
function showDialog(id, origin = document.activeElement) {
  const dialog = byId(id);
  if (dialog.open) return;
  dialogOrigins.set(dialog, origin);
  dialog.showModal();
}
function swapDialog(from, to) {
  const dialog = byId(from);
  const origin = dialogOrigins.get(dialog);
  dialog.close();
  showDialog(to, origin);
}
for (const dialog of dialogs) {
  dialog.addEventListener("cancel", (event) => {
    if (dialog.dataset.busy) event.preventDefault();
  });
  dialog.addEventListener("close", () => {
    const origin = dialogOrigins.get(dialog);
    const focused = document.activeElement;
    if (!dialogs.some((dialog) => dialog.open) && origin?.isConnected && origin.getClientRects().length && !origin.disabled &&
        (focused === document.body || focused === origin || dialog.contains(focused))) {
      origin.focus({ preventScroll: true });
    }
  });
  for (const cancel of dialog.querySelectorAll("[data-close]")) {
    cancel.addEventListener("click", () => { if (!dialog.dataset.busy) dialog.close(); });
  }
}
async function inDialog(id, statusId, trigger, run) {
  const dialog = byId(id);
  if (dialog.dataset.busy) return;
  dialog.dataset.busy = "true";
  dialog.setAttribute("aria-busy", "true");
  byId(statusId).textContent = "";
  if (trigger) trigger.disabled = true;
  try {
    await run();
  } catch (error) {
    byId(statusId).textContent = error.message;
  } finally {
    delete dialog.dataset.busy;
    dialog.removeAttribute("aria-busy");
    if (trigger) trigger.disabled = false;
  }
}

const initialSize = { cols: 120, rows: 40 };
function provisionOptions(agent = "shell", launchProjectCommands = false) {
  return { agent, ...initialSize, launch_project_commands: launchProjectCommands };
}
function reportProvision(result, success) {
  const failed = result.outcomes.filter(({ state }) => state === "failed");
  const fallback = result.outcomes.filter(({ state }) => state === "started_fallback_shell");
  if (failed.length) announce("Could not start " + failed.map(({ role }) => roleLabels[role]).join(", ") + ". Use Start default terminals to retry.", true);
  else if (fallback.length) announce(success + " A shell was started for " + fallback.map(({ role }) => roleLabels[role]).join(", ") + ".");
  else announce(success);
}

function setupInspection(root, executables) {
  return execute("setup.inspect", { root_dir: root, executables }).then((result) => rpc(result, "SetupInspection"));
}

async function askWorkspace() {
  const list = byId("recent-list");
  byId("create-status").textContent = "";
  byId("new-agent").value = storageGet(localStorage, "daedalus.browser.default-agent") || "shell";
  list.textContent = "Loading recent projects…";
  showDialog("create-workspace");
  try {
    const projects = rpc(await execute("workspace.recent"), "RecentProjects");
    const nodes = projects.map(({ name, root_dir: root, has_setup: saved }) => {
      const node = button(name + (saved ? " · Open saved setup" : ""), (event) => {
        if (saved) {
          void inDialog("create-workspace", "create-status", event.currentTarget, async () => {
            const inspection = await setupInspection(root, setupTools);
            const entries = rpc(await execute("workspace.list"), "Workspaces");
            const opened = entries.find(({ root_dir: directory }) => directory === root) ?? await createManual(name, root);
            const workspace = rpc(await execute("workspace.state", { workspace_id: opened.id }), "WorkspaceResolved");
            await chooseWorkspace(workspace.id);
            startReview({ workspace, name, root, preset: byId("new-agent").value, inspection, from: "create-workspace" });
          });
          return;
        }
        byId("new-name").value = name;
        byId("new-directory").value = root;
        byId("submit-create").focus();
      });
      node.title = root;
      return node;
    });
    list.replaceChildren(...(nodes.length ? nodes : [element("p", "No recent projects.")]));
  } catch (error) {
    list.textContent = error.message;
  }
}

let review;
const setupTools = ["codex", "claude", "agy", "sh", "cmd", "npm", "node", "brew"];
function defaultAssignments(inspection, preset) {
  const suggestions = new Map(inspection.commands);
  const defaultShell = !suggestions.has("agent") && preset === "shell";
  if (!suggestions.has("agent")) suggestions.set("agent", [preset]);
  return ["agent", "service", "runner"].flatMap((role) => suggestions.has(role)
    ? [{ id: defaultShell && role === "agent" ? "manifest-agent" : "setup-" + role, name: reviewLabels[role], role, argv: suggestions.get(role) }]
    : []);
}
function currentReviewBaseline(workspace) {
  return { assignments: workspace?.setup ?? null };
}
function startReview({ workspace, name, root, preset, inspection, from }) {
  const baseline = currentReviewBaseline(workspace);
  review = { workspace, name, root, inspection, preset, baseline, conflict: null, failed: [], from, fieldSequence: 0 };
  byId("review-context").textContent = inspection.host + " · " + root;
  byId("review-status").textContent = "";
  byId("review-back").hidden = from !== "create-workspace" || Boolean(workspace);
  byId("load-baseline").hidden = true;
  setReviewOutcomes([]);
  populateReview(baseline.assignments ?? defaultAssignments(inspection, preset));
  if (from) swapDialog(from, "setup-review");
  else showDialog("setup-review");
}
function populateReview(assignments) {
  byId("review-fields").replaceChildren();
  assignments.forEach((assignment) => addAssignment(assignment, assignment.role === "agent"));
  byId("launch-saved").hidden = !review.baseline.assignments?.length;
  updateSetupTools();
}

function labeledInput(parent, label, id, input) {
  const node = element("label", label);
  node.htmlFor = id;
  input.id = id;
  parent.append(node, input);
  return [node, input];
}

function addAssignment(assignment = {}, launch = false) {
  const fieldId = "assignment-" + ++review.fieldSequence;
  const field = element("fieldset");
  Object.assign(field.dataset, { id: assignment.id ?? crypto.randomUUID() });
  field.className = "assignment";
  const role = element("select");
  for (const [value, label] of Object.entries(reviewLabels)) role.add(new Option(label, value));
  role.value = assignment.role ?? "runner";

  const legend = element("legend", reviewLabels[role.value]);
  const title = element("input");
  title.required = true;
  title.value = assignment.name ?? "New assignment";
  const executable = element("input");
  executable.required = true;
  executable.value = assignment.argv?.[0] ?? "";
  const args = element("textarea");
  args.rows = 2;
  args.value = assignment.argv?.slice(1).join("\n") ?? "";
  const start = element("input");
  start.type = "checkbox";
  start.checked = launch;

  field.append(legend);
  const [roleLabel] = labeledInput(field, "Role", fieldId + "-role", role);
  const [titleLabel] = labeledInput(field, "Assignment name", fieldId + "-name", title);
  const [exeLabel] = labeledInput(field, "", fieldId + "-exe", executable);
  const [argsLabel] = labeledInput(field, "", fieldId + "-args", args);
  args.setAttribute("aria-describedby", fieldId + "-help");
  const help = element("small", "Enter one argument per line. A blank line adds an empty argument.");
  help.id = fieldId + "-help";
  const footer = element("div");
  footer.className = "assignment-footer";
  const check = element("label");
  check.className = "checkbox";
  const checkText = element("span");
  const availability = element("span");
  availability.className = "assignment-status";
  check.append(start, checkText);
  footer.append(check, availability, button("Remove", () => {
    field.remove();
    byId("add-assignment").focus();
    updateSetupTools();
  }));
  field.append(help, footer);
  function updateRole() {
    const label = reviewLabels[role.value];
    legend.textContent = label;
    roleLabel.textContent = label + " role";
    titleLabel.textContent = label + " assignment name";
    exeLabel.textContent = label + " executable";
    argsLabel.textContent = label + " arguments";
    checkText.textContent = "Start " + label.toLowerCase();
  }
  role.addEventListener("change", updateRole);
  executable.addEventListener("input", updateSetupTools);
  field.inputs = { title, role, executable, args, start, availability };
  updateRole();
  byId("review-fields").append(field);
  return title;
}

function argumentLines(value) {
  return value ? value.split("\n") : [];
}
function readAssignments() {
  return [...byId("review-fields").children].map((field) => {
    const { title, role, executable, args, start } = field.inputs;
    return {
      assignment: { id: field.dataset.id, name: title.value.trim(), role: role.value, argv: [executable.value.trim(), ...argumentLines(args.value)] },
      launch: start.checked,
    };
  });
}

const installers = {
  codex: ["npm", "install", "-g", "@openai/codex"],
  claude: ["npm", "install", "-g", "@anthropic-ai/claude-code"],
  node: ["brew", "install", "node"],
  npm: ["brew", "install", "node"],
};
const guides = {
  codex: "https://developers.openai.com/codex/cli/",
  claude: "https://code.claude.com/docs/en/setup",
  agy: "https://antigravity.google/docs/cli/tutorial/",
  cargo: "https://rust-lang.org/install",
  rustc: "https://rust-lang.org/install",
  npm: "https://nodejs.org/en/download",
  node: "https://nodejs.org/en/download",
  docker: "https://docs.docker.com/get-started/get-docker/",
  composer: "https://getcomposer.org/download/",
  python: "https://www.python.org/downloads/",
  python3: "https://www.python.org/downloads/",
  make: "https://www.gnu.org/software/make/",
};

function updateSetupTools() {
  if (!review) return;
  const available = new Set(review.inspection.available);
  const missing = new Set();
  const checked = new Set(review.checked ?? [...setupTools, ...review.inspection.commands.map(([, argv]) => argv[0])]);
  for (const field of byId("review-fields").children) {
    const { executable, availability } = field.inputs;
    const name = executable.value.trim();
    const defaultShell = name === "shell" && /^manifest-agent-*$/.test(field.dataset.id) && field.inputs.role.value === "agent" && !field.inputs.args.value;
    availability.textContent = !name ? "Enter executable" : defaultShell ? "Default shell" : available.has(name) ? "Available on daemon host" : checked.has(name) ? "Missing on daemon host" : "Availability not checked";
    if (name && !defaultShell && checked.has(name) && !available.has(name)) missing.add(name);
  }
  const items = [];
  const dependencies = review.inspection.dependency_install;
  if (dependencies && available.has(dependencies[0])) {
    items.push(installButton("Install project dependencies", dependencies));
  }
  for (const tool of missing) {
    const command = Object.hasOwn(installers, tool) && installers[tool];
    if (command && available.has(command[0]) && (command[0] !== "brew" || review.inspection.platform === "macos")) {
      items.push(installButton("Install " + tool, command));
    }
    if (Object.hasOwn(guides, tool)) {
      const link = element("a", "Official " + tool + " setup guide");
      link.href = guides[tool];
      link.target = "_blank";
      link.rel = "noopener noreferrer";
      items.push(element("p"));
      items.at(-1).append(link);
    }
  }
  byId("setup-installers").replaceChildren(...items);
}
function installButton(label, argv) {
  const node = button(label + " · " + argv.join(" "), () => {
    void inDialog("setup-review", "review-status", node, async () => {
      const workspace = await ensureReviewWorkspace(review);
      const pane = rpc(await execute("setup.install", { workspace_id: workspace.id, argv, ...initialSize }), "PaneSpawned");
      await chooseWorkspace(workspace.id);
      setPane(pane.id);
      byId("review-status").textContent = "Installer started in a terminal. Close this review to see its output, then review saved setup and check again.";
    });
  }, "setup.install");
  return node;
}

function createManual(name, root) {
  return execute("workspace.create_manual", { name, root_dir: root }).then((result) => rpc(result, "WorkspaceCreated"));
}
async function ensureReviewWorkspace(target) {
  if (!target.workspace) {
    target.workspace = await createManual(target.name, target.root);
    await chooseWorkspace(target.workspace.id);
  }
  return target.workspace;
}

on("new-workspace", "click", () => void askWorkspace());
on("workspace-form", "submit", (event) => {
  event.preventDefault();
  void inDialog("create-workspace", "create-status", event.submitter, async () => {
    const name = byId("new-name").value.trim();
    const root = byId("new-directory").value.trim();
    const preset = byId("new-agent").value;
    if (!name || !root) throw new Error("Enter a workspace name and directory.");
    if (event.submitter === byId("create-empty")) {
      const workspace = await createManual(name, root);
      byId("create-workspace").close();
      await chooseWorkspace(workspace.id);
    } else if (event.submitter === byId("create-pending")) {
      const env = parseEnvironment(byId("workspace-env").value);
      const workspace = rpc(await execute("workspace.create", { name, root_dir: root, env }), "WorkspaceCreated");
      byId("workspace-env").value = "";
      byId("create-workspace").close();
      await chooseWorkspace(workspace.id);
    } else if (event.submitter === byId("create-defaults")) {
      const options = provisionOptions(preset);
      const result = await execute("workspace.create_and_provision", { name, root_dir: root, options });
      storageSet(sessionStorage, "daedalus.provision." + result.workspace_id, JSON.stringify(options));
      byId("create-workspace").close();
      await chooseWorkspace(result.workspace_id);
      reportProvision(result, "Workspace opened.");
    } else {
      const inspection = await setupInspection(root, setupTools);
      startReview({ name, root, preset, inspection, from: "create-workspace" });
    }
  });
});
on("review-back", "click", () => {
  if (!byId("setup-review").dataset.busy && review?.from === "create-workspace" && !review.workspace) {
    swapDialog("setup-review", "create-workspace");
  }
});
on("add-assignment", "click", () => { addAssignment().focus(); updateSetupTools(); });
on("check-tools", "click", (event) => {
  void inDialog("setup-review", "review-status", event.currentTarget, async () => {
    const tools = [...new Set([...setupTools, ...readAssignments().map(({ assignment }) => assignment.argv[0]).filter(Boolean)])];
    review.inspection = await setupInspection(review.root, tools);
    review.checked = tools;
    updateSetupTools();
    byId("review-status").textContent = "Executable availability updated.";
  });
});

function setReviewOutcomes(outcomes) {
  const list = byId("launch-outcomes");
  list.replaceChildren(...outcomes.map(({ role, pane, error_code: code }) =>
    element("li", reviewLabels[role] + " · " + (pane ? "Running" : errorLabels[code] ?? code ?? "Launch failed"))));
  list.hidden = !outcomes.length;
  byId("retry-launches").hidden = !outcomes.some(({ pane }) => !pane);
}
function hideStaleControls() {
  byId("load-baseline").hidden = true;
  byId("save-and-launch").disabled = false;
  byId("launch-saved").hidden = !review.baseline.assignments?.length;
}
on("load-baseline", "click", () => {
  if (!review.conflict) return;
  review.baseline = review.conflict;
  review.conflict = null;
  review.failed = [];
  setReviewOutcomes([]);
  populateReview(review.baseline.assignments ?? defaultAssignments(review.inspection, review.preset));
  hideStaleControls();
  byId("review-status").textContent = "Current setup loaded. Review the commands and select which to start.";
  byId("review-fields").querySelector("select")?.focus();
});

async function launchReviewed(action, assignments, launch) {
  const target = review;
  if (target.conflict) {
    byId("review-status").textContent = "Load the current setup before saving again.";
    return;
  }
  const workspace = await ensureReviewWorkspace(target);
  byId("review-back").hidden = true;
  const result = await execute(action, {
    workspace_id: workspace.id, expected: target.baseline, ...(assignments ? { assignments } : {}), launch, ...initialSize,
  });
  target.failed = [];
  setReviewOutcomes([]);
  await refreshWorkspace(true);
  if (!result.committed) {
    target.conflict = result.baseline;
    byId("load-baseline").hidden = false;
    byId("load-baseline").focus();
    byId("review-status").textContent = "Setup changed since you reviewed it. Load the current setup and review again.";
    return;
  }
  target.baseline = result.baseline;
  target.failed = result.outcomes.filter(({ pane }) => !pane).map(({ assignment_id: id }) => id);
  if (target.failed.length) {
    setReviewOutcomes(result.outcomes);
    byId("review-status").textContent = "Setup saved. Retry failed launches or edit the assignments before saving again.";
    byId("retry-launches").focus();
    return;
  }
  byId("setup-review").close();
  announce(launch.length ? "Terminal setup started." : "Terminal setup saved.");
}
on("review-form", "submit", (event) => {
  event.preventDefault();
  void inDialog("setup-review", "review-status", event.submitter, async () => {
    const rows = readAssignments();
    await launchReviewed("setup.save_and_launch", rows.map(({ assignment }) => assignment),
      rows.filter(({ launch }) => launch).map(({ assignment }) => assignment.id));
  });
});
on("launch-saved", "click", (event) => {
  void inDialog("setup-review", "review-status", event.currentTarget, () => {
    const saved = new Set((review.baseline.assignments ?? []).map(({ id }) => id));
    const launch = readAssignments().filter(({ launch, assignment }) => launch && saved.has(assignment.id))
      .map(({ assignment }) => assignment.id);
    if (!launch.length) throw new Error("Select at least one saved assignment to launch.");
    return launchReviewed("setup.launch_reviewed", null, launch);
  });
});
on("retry-launches", "click", (event) => {
  void inDialog("setup-review", "review-status", event.currentTarget, () => launchReviewed("setup.launch_reviewed", null, review.failed));
});

on("workspace-actions", "click", () => {
  if (!activeWorkspace) return;
  const target = activeWorkspace.id;
  const actions = (activeWorkspace.manifest?.actions ?? []).map(({ id, label }) =>
    button(label, async () => {
      byId("workspace-menu").close();
      try {
        await execute("workspace.run_manifest_action", { workspace_id: target, action_id: id });
        await refreshWorkspace(true);
        announce("Project action sent to its terminal.");
      } catch (error) { announce(error.message, true); }
    }, "workspace.run_manifest_action"));
  byId("manifest-actions").replaceChildren(...actions);
  const runners = (activeWorkspace.setup ?? []).filter(({ role }) => role === "runner");
  byId("saved-runners").replaceChildren(...runners.map((assignment) =>
    button("Run saved tests · " + assignment.name, async () => {
      byId("workspace-menu").close();
      try {
        const pane = rpc(await execute("setup.launch_runner", { workspace_id: target, expected: assignment, ...terminalSize() }), "PaneSpawned");
        await refreshWorkspace(true);
        if (workspaceId === target && paneSummary(pane.id)) setPane(pane.id);
        announce("Saved tests started.");
      } catch (error) { announce(error.message, true); }
    }, "setup.launch_runner")));
  showDialog("workspace-menu");
});
on("open-setup", "click", async (event) => {
  const control = event.currentTarget;
  const workspace = activeWorkspace;
  if (!workspace || control.disabled) return;
  control.disabled = true;
  try {
    const inspection = await setupInspection(workspace.root_dir, [...new Set([...setupTools, ...(workspace.setup ?? []).map(({ argv }) => argv[0])])]);
    if (workspaceId === workspace.id && byId("workspace-menu").open) {
      startReview({ workspace, name: workspace.name, root: workspace.root_dir, preset: "shell", inspection, from: "workspace-menu" });
    }
  } catch (error) { announce(error.message, true); }
  finally { control.disabled = false; }
});
on("provision", "click", async (event) => {
  const workspace = activeWorkspace;
  if (!workspace) return;
  const control = event.currentTarget;
  control.disabled = true;
  byId("workspace-menu").close();
  try {
    const rawOptions = storageGet(sessionStorage, "daedalus.provision." + workspace.id);
    const options = rawOptions ? JSON.parse(rawOptions) : provisionOptions();
    const result = await execute("workspace.provision", { workspace_id: workspace.id, options });
    await refreshWorkspace(true);
    reportProvision(result, "Default terminals ready.");
  } catch (error) { announce(error.message, true); }
  finally { control.disabled = false; }
});

async function showDiagnostics() {
  const target = workspaceId;
  const results = byId("diagnostic-results");
  const status = byId("diagnostics-status");
  results.replaceChildren();
  status.textContent = "Loading diagnostics…";
  if (byId("workspace-menu").open) swapDialog("workspace-menu", "diagnostics");
  else showDialog("diagnostics");
  try {
    const [session, state] = await Promise.all([
      execute("session.inspect"),
      target ? execute("workspace.inspect", { workspace_id: target }) : null,
    ]);
    if (!byId("diagnostics").open || target !== workspaceId) return;
    const lines = [
      "Session origin · " + (originLabels[session.origin] ?? "Unknown"),
      "Session ID · " + session.session_id,
    ];
    if (state) lines.push(
      "Workspace ID · " + state.workspace.id,
      "Workbench revision · " + state.workbench_revision,
      "Open terminals · " + state.workspace.panes.length,
      "Agent board · " + state.board.participants + " participants, " + state.board.tasks + " tasks",
    );
    results.replaceChildren(...lines.map((line) => element("li", line)));
    status.textContent = "";
  } catch (error) { status.textContent = error.message; }
}
on("workspace-diagnostics", "click", () => void showDiagnostics());

let worktreeRoot;
function showWorktrees(event) {
  worktreeRoot = activeWorkspace?.project?.repository;
  if (!worktreeRoot) return;
  byId("worktree-form").reset();
  byId("worktree-root").textContent = worktreeRoot;
  byId("worktree-status").textContent = "";
  byId("worktree-list").textContent = "Discovering worktrees…";
  if (byId("workspace-menu").open) swapDialog("workspace-menu", "worktrees");
  else showDialog("worktrees", event.currentTarget);
  void listWorktrees(worktreeRoot);
}
on("open-worktrees", "click", showWorktrees);
on("quick-worktrees", "click", showWorktrees);
async function listWorktrees(repoDir) {
  const target = byId("worktree-list");
  try {
    const result = rpc(await execute("worktree.list", { repo_dir: repoDir }), "Worktrees");
    if (repoDir !== worktreeRoot || !byId("worktrees").open) return;
    const controls = result.map(({ branch, path, is_primary: primary, head }) => button(
      (branch ?? head.slice(0, 8)) + (primary ? " · Primary checkout" : "") + " · " + path,
      (event) => void inDialog("worktrees", "worktree-status", event.currentTarget, async () => {
        const entries = rpc(await execute("workspace.list"), "Workspaces");
        const workspace = entries.find(({ root_dir: root }) => root === path) ?? await createManual(branch ?? head.slice(0, 8), path);
        byId("worktrees").close();
        await chooseWorkspace(workspace.id);
      }), "workspace.create_manual"));
    target.replaceChildren(...(controls.length ? controls : [element("p", "No worktrees found.")]));
  } catch (error) {
    target.textContent = error.message;
  }
}
on("worktree-form", "submit", (event) => {
  event.preventDefault();
  const branch = byId("branch").value.trim();
  const intent = new FormData(event.currentTarget).get("branch-intent");
  void inDialog("worktrees", "worktree-status", event.submitter, async () => {
    const result = await execute("worktree.create", { repo_dir: worktreeRoot, branch, intent, options: provisionOptions() });
    byId("worktrees").close();
    await chooseWorkspace(result.workspace_id);
    reportProvision(result, "Worktree opened.");
  });
});

let closingWorkspace;
on("close-workspace", "click", () => {
  closingWorkspace = activeWorkspace;
  if (!closingWorkspace) return;
  byId("close-workspace-name").textContent = "Stop the terminals in " + closingWorkspace.name + ".";
  byId("workspace-close-status").textContent = "";
  byId("workspace-close-form").reset();
  byId("compose-option").hidden = !closingWorkspace.compose_project_name;
  byId("remove-worktree-option").hidden = !closingWorkspace.git_status?.is_worktree;
  byId("force-worktree-option").hidden = true;
  swapDialog("workspace-menu", "workspace-close-dialog");
});
function updateForceOption() {
  byId("force-worktree").checked = false;
  byId("force-worktree-option").hidden = !(byId("remove-worktree").checked && closingWorkspace?.git_status?.dirty);
}
on("remove-worktree", "change", updateForceOption);
on("workspace-close-form", "submit", (event) => {
  event.preventDefault();
  const target = closingWorkspace;
  void inDialog("workspace-close-dialog", "workspace-close-status", event.submitter, async () => {
    if (!target) return;
    if (!byId("force-worktree-option").hidden && !byId("force-worktree").checked) {
      throw new Error("Confirm removal of the worktree with local changes before closing.");
    }
    try {
      await execute("workspace.close", {
        workspace_id: target.id,
        compose_down: !byId("compose-option").hidden && byId("compose-down").checked,
        remove_worktree: byId("remove-worktree").checked,
        force_remove_worktree: !byId("force-worktree-option").hidden && byId("force-worktree").checked,
      });
    } catch (error) {
      if (!byId("remove-worktree").checked || !byId("force-worktree-option").hidden) throw error;
      try {
        closingWorkspace = rpc(await execute("workspace.state", { workspace_id: target.id }), "WorkspaceResolved");
      } catch { throw error; }
      if (!closingWorkspace.git_status?.dirty) throw error;
      updateForceOption();
      throw new Error("Confirm removal of the worktree with local changes before closing.");
    }
    byId("workspace-close-dialog").close();
    await refreshWorkspace(true);
    announce("Workspace closed.");
  });
});

let paneRequest;
function openPaneForm(replace = false, reviewedPane = null) {
  if (!activeWorkspace) return;
  const oldPane = replace ? paneSummary(reviewedPane) : null;
  if (replace && (reviewedPane !== paneId || oldPane?.role !== "agent")) {
    byId("terminal-menu").close();
    announce("The terminal selection changed. Reopen terminal actions.", true);
    return;
  }
  paneRequest = { workspace: activeWorkspace.id, oldPane: oldPane?.id, replace };
  byId("pane-dialog-heading").textContent = replace ? "Replace agent" : "Add terminal";
  byId("pane-form").reset();
  byId("pane-role").disabled = replace;
  byId("pane-advanced").hidden = replace;
  byId("pane-form").dataset.agentAction = replace ? "terminal.replace_agent" : "terminal.spawn";
  byId("pane-status").textContent = "";
  const presets = byId("pane-preset");
  for (const option of [...presets.options]) {
    if (option.value.startsWith("saved:")) option.remove();
  }
  for (const assignment of activeWorkspace.setup ?? []) {
    if (!replace || assignment.role === "agent") presets.add(new Option(assignment.name + " · Saved", "saved:" + assignment.id));
  }
  if (!replace && paneSummary()) byId("pane-role").value = paneSummary().role;
  if (replace && ["shell", "codex", "claude", "agy"].includes(oldPane?.launch_preset)) presets.value = oldPane.launch_preset;
  updatePaneForm();
  if (replace) swapDialog("terminal-menu", "pane-dialog");
  else showDialog("pane-dialog");
}
function updatePaneForm() {
  const preset = byId("pane-preset").value;
  byId("pane-custom").hidden = preset !== "custom";
  byId("pane-command").required = preset === "custom";
  const saved = (activeWorkspace?.setup ?? []).find(({ id }) => preset === "saved:" + id);
  if (saved) byId("pane-role").value = saved.role;
  byId("pane-role").disabled = paneRequest?.replace || Boolean(saved);
}
on("add-terminal", "click", () => openPaneForm());
on("replace-agent", "click", () => openPaneForm(true, menuPane));
on("pane-preset", "change", updatePaneForm);
function launchCommand(preset) {
  if (preset === "shell") return null;
  if (preset === "custom") return [byId("pane-command").value.trim(), ...argumentLines(byId("pane-arguments").value)];
  if (preset.startsWith("saved:")) {
    const assignment = activeWorkspace.setup?.find(({ id }) => preset === "saved:" + id);
    if (!assignment) throw new Error("This saved assignment changed. Reopen the terminal dialog.");
    if (assignment.role === "agent" && /^manifest-agent-*$/.test(assignment.id) &&
        assignment.argv.length === 1 && assignment.argv[0].toLowerCase() === "shell") return null;
    return assignment.argv;
  }
  return [preset];
}
function parseEnvironment(value) {
  const env = Object.create(null);
  for (const line of value.split("\n")) {
    if (!line.trim()) continue;
    const delimiter = line.indexOf("=");
    if (delimiter < 1 || !/^[a-z_][a-z_0-9]*$/i.test(line.slice(0, delimiter))) {
      throw new Error("Enter each environment variable as NAME=value.");
    }
    env[line.slice(0, delimiter)] = line.slice(delimiter + 1);
  }
  return env;
}
on("pane-form", "submit", (event) => {
  event.preventDefault();
  const saved = paneRequest;
  void inDialog("pane-dialog", "pane-status", event.submitter, async () => {
    if (saved?.workspace !== workspaceId || (saved.replace && saved.oldPane !== paneId)) {
      throw new Error("The terminal selection changed. Reopen the dialog to continue.");
    }
    const command = launchCommand(byId("pane-preset").value);
    const fields = { workspace_id: saved.workspace, command, ...terminalSize() };
    if (saved.replace) fields.old_pane_id = saved.oldPane ?? null;
    else Object.assign(fields, {
      role: byId("pane-role").value,
      shell: byId("pane-shell").value.trim() || null,
      env: parseEnvironment(byId("pane-env").value),
    });
    const pane = rpc(await execute(saved.replace ? "terminal.replace_agent" : "terminal.spawn", fields), "PaneSpawned");
    byId("pane-dialog").close();
    await refreshWorkspace(true);
    if (workspaceId === saved.workspace && paneSummary(pane.id)) setPane(pane.id);
    announce(saved.replace ? "Agent replaced." : "Terminal started.");
  });
});

let menuPane;
let menuSelection;
function showTerminalMenu() {
  const pane = paneSummary();
  if (!pane) return;
  menuPane = pane.id;
  menuSelection = selectedTerminalText();
  byId("copy-selection").disabled = !menuSelection;
  const exited = typeof pane.status !== "string";
  byId("interrupt").disabled = exited;
  byId("paste-clipboard").disabled = exited;
  byId("replace-agent").hidden = pane.role !== "agent";
  byId("show-failure").hidden = pane.role !== "runner";
  byId("terminal-input-form").hidden = exited;
  byId("terminal-input-status").textContent = "";
  showDialog("terminal-menu");
}
on("terminal-tools", "click", showTerminalMenu);
on("interrupt", "click", () => {
  byId("terminal-menu").close();
  if (!menuPane) return;
  if (menuPane === paneId) followLive();
  sendTerminal("terminal.send_bytes", "data", [3], menuPane);
});
on("copy-selection", "click", () => {
  if (menuSelection) void copyText(menuSelection);
  byId("terminal-menu").close();
});
on("paste-clipboard", "click", async () => {
  const target = menuPane;
  byId("terminal-menu").close();
  try {
    const text = await localClipboardRead();
    if (target === paneId) sendPaste(text);
    else announce("The terminal selection changed. Open Terminal actions and paste again.", true);
  } catch {
    announce("Clipboard access was denied. Paste directly into the terminal using your browser’s paste command.", true);
  }
});
on("terminal-input-form", "submit", (event) => {
  event.preventDefault();
  const target = menuPane;
  void inDialog("terminal-menu", "terminal-input-status", event.submitter, async () => {
    if (target !== paneId) throw new Error("The terminal selection changed. Reopen Terminal actions to continue.");
    await execute("terminal.input", { pane_id: target, text: byId("terminal-input").value, submit: true });
    byId("terminal-input").value = "";
    byId("terminal-menu").close();
    followLive();
    void pollTerminal();
  });
});

let closingPane;
function askCloseTerminal() {
  if (!paneId) return;
  closingPane = paneId;
  byId("close-pane-status").textContent = "";
  if (byId("terminal-menu").open) swapDialog("terminal-menu", "confirm-close");
  else showDialog("confirm-close");
}
on("close-pane", "click", () => {
  if (menuPane !== paneId) {
    byId("terminal-menu").close();
    announce("The terminal selection changed. Open Terminal actions again.", true);
    return;
  }
  askCloseTerminal();
});
on("submit-close", "click", (event) => {
  const target = closingPane;
  void inDialog("confirm-close", "close-pane-status", event.currentTarget, async () => {
    await execute("terminal.close", { pane_id: target });
    byId("confirm-close").close();
    await refreshWorkspace(true);
    announce("Terminal closed.");
  });
});

let traceTarget;
async function showFailure() {
  if (!paneId || paneSummary()?.role !== "runner") return;
  const target = paneId;
  traceTarget = null;
  byId("failure-status").textContent = "Loading failure trace…";
  byId("failure-output").textContent = "";
  byId("failure-agent").replaceChildren();
  byId("forward-failure").disabled = true;
  if (byId("terminal-menu").open) swapDialog("terminal-menu", "failure-dialog");
  else showDialog("failure-dialog");
  try {
    const trace = rpc(await execute("terminal.failure_trace", { pane_id: target }), "FailureTrace");
    if (paneId !== target || !byId("failure-dialog").open) return;
    if (!trace) {
      byId("failure-status").textContent = "There is no recorded failure in this runner.";
      return;
    }
    traceTarget = target;
    byId("failure-output").textContent = [trace.command, trace.cwd, trace.git_branch, trace.output, trace.git_diff_stat].filter(Boolean).join("\n\n");
    const agents = activeWorkspace.panes.filter((pane) => pane.role === "agent" && typeof pane.status === "string");
    agents.forEach((agent, index) => byId("failure-agent").add(new Option((agent.launch_preset ?? "Agent") + " " + (index + 1), agent.id)));
    byId("forward-failure").disabled = !agents.length;
    byId("failure-status").textContent = "Exit code " + trace.exit_code + (agents.length ? "" : " · Start an agent to forward this failure.");
  } catch (error) {
    byId("failure-status").textContent = error.message;
  }
}
on("show-failure", "click", () => void showFailure());
on("failure-form", "submit", (event) => {
  event.preventDefault();
  void inDialog("failure-dialog", "failure-status", event.submitter, async () => {
    const agent = byId("failure-agent").value;
    if (!traceTarget || !agent || !paneSummary(agent)) throw new Error("Select an available agent to receive the failure.");
    await execute("terminal.forward_failure", { runner_pane_id: traceTarget, agent_pane_id: agent });
    byId("failure-dialog").close();
    setPane(agent);
    announce("Failure forwarded to the agent.");
  });
});

let imageWorkspace;
on("open-image", "click", () => {
  imageWorkspace = workspaceId;
  byId("image-form").reset();
  byId("image-status").textContent = "";
  byId("image-preview").hidden = true;
  swapDialog("terminal-menu", "image-dialog");
});
on("image-form", "submit", (event) => {
  event.preventDefault();
  void inDialog("image-dialog", "image-status", event.submitter, async () => {
    const canvas = byId("image-preview");
    canvas.hidden = true;
    const image = rpc(await execute("terminal.preview_image", {
      workspace_id: imageWorkspace, path: byId("image-path").value,
    }), "ImagePreview");
    canvas.width = image.width;
    canvas.height = image.height;
    canvas.getContext("2d").putImageData(new ImageData(Uint8ClampedArray.from(image.rgba), image.width, image.height), 0, 0);
    canvas.hidden = false;
  });
});

function setTheme(theme) {
  const value = theme === "system" ? (matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark") :
    theme === "light" ? "light" : "dark";
  document.documentElement.dataset.theme = value;
  byId("theme").textContent = value === "light" ? "Dark theme" : "Light theme";
  (value === "light" ? ansiLight : ansiDark).forEach((color, index) => document.documentElement.style.setProperty("--ansi-" + index, color));
  storageSet(localStorage, "daedalus.theme", theme);
}
setTheme(storageGet(localStorage, "daedalus.theme") || "system");
matchMedia("(prefers-color-scheme: light)").addEventListener("change", () => {
  if (storageGet(localStorage, "daedalus.theme") === "system") setTheme("system");
});
const toggleTheme = () => setTheme(document.documentElement.dataset.theme === "light" ? "dark" : "light");
on("theme", "click", toggleTheme);

async function refreshAll() {
  const [events] = await Promise.allSettled([refreshEvents(), refreshWorkspace(true)]);
  if (events.status === "fulfilled" && events.value.gap) {
    terminal.grid = null;
    resetHistory();
  }
  void pollTerminal();
}
on("refresh", "click", () => void refreshAll());

const commands = byId("commands");
const commandQuery = byId("command-query");
const commandResults = byId("command-results");
function renderCommands() {
  const query = commandQuery.value.trim().toLowerCase();
  const entries = [
    ["New workspace", askWorkspace, true, "workspace.create_manual"],
    ["Refresh workspace", refreshAll, true, "workspace.state"],
    ["Change theme", toggleTheme, true],
    ["Diagnostics", showDiagnostics, true, "session.inspect"],
    ["Settings", () => byId("open-settings").click(), true, "settings.get"],
    ["Sharing", () => byId("open-sharing").click(), true, "sharing.repo_status"],
    ["Agent Board", () => byId("open-board").click(), Boolean(activeWorkspace), "agent.board"],
    ["Activity", () => byId("open-activity").click(), Boolean(activeWorkspace), "workspace.activity"],
    ["Workspace actions", () => byId("workspace-actions").click(), Boolean(activeWorkspace)],
    ["Add terminal", () => openPaneForm(), Boolean(activeWorkspace), "terminal.spawn"],
    ["Focus terminal", focusTerminalCapture, Boolean(paneId), "terminal.send_bytes"],
    ["Find terminal text", () => toggleSearch(true), Boolean(paneId), "terminal.search"],
    ["Terminal actions", showTerminalMenu, Boolean(paneId)],
    ["Close terminal", askCloseTerminal, Boolean(paneId), "terminal.close"],
    ["Inspect runner failure", showFailure, paneSummary()?.role === "runner", "terminal.failure_trace"],
  ];
  const matches = entries.filter(([label, , available]) => available && label.toLowerCase().includes(query));
  commandResults.replaceChildren(...(matches.length
    ? matches.map(([label, run, , action]) => button(label, () => { commands.close(); void run(); }, action))
    : [element("p", "No matching commands.")]));
}

function toggleCommands() {
  if (commands.open) {
    commands.close();
    return;
  }
  if (dialogs.some((dialog) => dialog.open)) return;
  commandQuery.value = "";
  renderCommands();
  showDialog("commands");
}

on("open-commands", "click", toggleCommands);
on("dismiss-commands", "click", () => commands.close());
on("command-query", "input", renderCommands);
on("commands", "keydown", (event) => {
  const matches = [...commandResults.querySelectorAll("button")];
  if (!matches.length) return;
  const index = matches.indexOf(document.activeElement);
  if (event.key === "ArrowDown" || event.key === "ArrowUp") {
    event.preventDefault();
    const direction = event.key === "ArrowDown" ? 1 : -1;
    matches[index < 0 ? (direction > 0 ? 0 : matches.length - 1) : (index + direction + matches.length) % matches.length].focus();
  } else if (event.key === "Enter" && document.activeElement === commandQuery) {
    event.preventDefault();
    matches[0].click();
  }
});
document.addEventListener("keydown", (event) => {
  if (event.key.toLowerCase() === "k" && (event.ctrlKey || event.metaKey) && !event.altKey &&
      (event.target !== capture || event.metaKey || event.shiftKey)) {
    event.preventDefault();
    if (!event.repeat) toggleCommands();
  }
});
document.addEventListener("visibilitychange", () => { if (!document.hidden) void refreshAll(); });
setInterval(() => { if (!document.hidden) void refreshAll(); }, 1250);
setInterval(() => { void pollTerminal(); }, 220);
void refreshAll();
