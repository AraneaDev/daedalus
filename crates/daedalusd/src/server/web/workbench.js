import {
  actionRpc, captureConnection, connectionReplyIsCurrent, daemonEpoch, execute, observeConnectionEpoch,
  request, rpc, sessionId,
} from "./workbench-connection.js";
import { createTerminalInput } from "./workbench-terminal-input.js";
import {
  reconcileTerminalRows, selectedTerminalText, terminalPalettes, terminalSelectionRange,
} from "./workbench-terminal-rendering.js";
import {
  argumentLines, button, byId, element, markCurrent, on, scrollViewportWithKey, storageGet, storageSet,
  terminalRunnerLabels,
} from "./workbench-ui.js";

import {
  focusWorkspaceRailControl, renderWorkspaces, workspaceCheckLabel, workspaceChecks, workspaceInRail,
  workspaceRailLabel, workspaceRunner, workspaceToolRows,
} from "./workbench-workspace-rail.js";

let features;

let workspaceId = new URLSearchParams(location.search).get("workspace");
let activeWorkspace = null;
let paneId = null;
let workspaceGeneration = 0;
let stateFlight;
let workspaceReadSequence = 0;
let workspacePublishedSequence = 0;
let eventCursor = null;
let actionEvents = [];
let eventsFlight;
let noticeExpiry = null;
const roleLabels = { agent: "Agent", service: "Service", runner: "Runner" };
const errorLabels = { spawn_failed: "Spawn failed", invalid_request: "Invalid request", io_error: "I/O error" };
function announce(message, error = false, widgetLevel = null) {
  clearTimeout(noticeExpiry?.timer);
  noticeExpiry = error || !message ? null : { remaining: 5000 };
  const status = byId("status");
  delete status.dataset.widgetActionError;
  if (widgetLevel === null) delete status.dataset.widgetLevel;
  else status.dataset.widgetLevel = widgetLevel;
  status.textContent = message;
  status.dataset.error = String(error);
  syncWorkspaceNoticeTimer();
}

function syncWorkspaceNoticeTimer() {
  const expiry = noticeExpiry;
  if (!expiry) return;
  if (document.querySelector("dialog[open]")) {
    if (expiry.timer !== undefined) {
      clearTimeout(expiry.timer);
      expiry.timer = undefined;
      expiry.remaining = Math.max(0, expiry.remaining - (performance.now() - expiry.startedAt));
    }
    return;
  }
  if (expiry.timer !== undefined) return;
  expiry.startedAt = performance.now();
  expiry.timer = setTimeout(() => {
    if (noticeExpiry !== expiry) return;
    if (document.querySelector("dialog[open]")) {
      syncWorkspaceNoticeTimer();
      return;
    }
    noticeExpiry = null;
    byId("status").textContent = "";
  }, expiry.remaining);
}

function updateConnectionNotice(id, message) {
  const notice = byId(id);
  if (notice.textContent !== message) notice.textContent = message;
  if (id === "workspace-connection-status") {
    const heading = byId("workspace-services-heading");
    const title = message ? "Last known services" : "Workspace services";
    if (heading.textContent !== title) heading.textContent = title;
  }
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

function showTerminalSurface() {
  features.board.leaveAgentBoard(null, false);
}

function chooseWorkspace(id) {
  if (workspaceId !== id) {
    workspaceGeneration++;
    workspaceId = id;
    activeWorkspace = null;
    document.dispatchEvent(new Event("workbench:workspace-pending"));
    setPane(null);
    updateUrl();
    byId("activity").hidden = true;
    byId("workspace-services").hidden = true;
    features.coordination.syncWorkspaceRecap(null);
  }
  return refreshWorkspace();
}

const terminalProcessDescriptions = { starting: "Starting", idle: "Idle", busy: "Busy" };
const agentTabAttention = new Map();
let agentTabEpoch = null;

function observeAgentTabs(workspaces, epoch) {
  if (epoch && agentTabEpoch !== epoch) {
    agentTabEpoch = epoch;
    agentTabAttention.clear();
  }
  const live = new Set();
  for (const workspace of workspaces) {
    for (const pane of workspace?.panes ?? []) {
      if (pane.role !== "agent") continue;
      live.add(pane.id);
      const sequence = pane.tab_activity?.attention_seq ?? 0;
      if (!Number.isSafeInteger(sequence) || sequence < 0) continue;
      const previous = agentTabAttention.get(pane.id);
      if (!previous) agentTabAttention.set(pane.id, { sequence, unread: false });
      else if (sequence > previous.sequence) {
        previous.sequence = sequence;
        previous.unread = true;
      }
    }
  }
  for (const id of agentTabAttention.keys()) {
    if (!live.has(id)) agentTabAttention.delete(id);
  }
}

function terminalIsVisible() {
  return !document.hidden && document.hasFocus() && !byId("terminals-view").hidden
    && !document.querySelector("dialog[open], #image-peek:not([hidden])");
}

function refreshVisitedAgentTab() {
  if (agentTabAttention.get(paneId)?.unread && terminalIsVisible()) {
    renderTerminalTabs(activeWorkspace);
  }
}

function agentTabMark(pane, status) {
  if (pane.role !== "agent") return null;
  if (agentTabAttention.get(pane.id)?.unread) return "●";
  if (status === "exited") return null;
  return pane.tab_activity ? pane.tab_activity.working_frame
    : pane.agent_state === "thinking" ? "•" : null;
}

function renderNavigation(id, entries, active, select) {
  const parent = byId(id);
  const signature = JSON.stringify(entries);
  if (parent.dataset.signature === signature) {
    markTerminalTab(active);
    return;
  }
  const geometry = JSON.stringify(entries.map(([id, label, exited]) => [id, label, exited]));
  const tabsReflowed = parent.dataset.geometry !== geometry;
  parent.dataset.geometry = geometry;
  const focused = parent.contains(document.activeElement) ? document.activeElement : null;
  const existing = new Map([...parent.children].map((group) => [group.firstElementChild.dataset.id, group]));
  entries.forEach(([id, label, exited, detail, role, failed, status, mark], index) => {
    let group = existing.get(id);
    if (!group) {
      group = element("span");
      group.className = "terminal-tab";
      const node = button("", () => select(id));
      node.className = "terminal-tab-select";
      node.dataset.id = id;
      node.dataset.testid = "terminal-" + id;
      const name = element("span");
      name.className = "terminal-tab-name";
      const state = element("span");
      state.className = "terminal-tab-status";
      const attention = element("span");
      attention.className = "terminal-tab-attention";
      attention.setAttribute("aria-hidden", "true");
      node.append(attention, state, name);
      const close = id === imageTabId ? button("", closeImagePeek)
        : button("", () => askCloseTerminal(id, undefined, name.textContent, close), "terminal.close");
      if (id === imageTabId) {
        group.classList.add("image-preview-tab");
        node.classList.add("dialog-icon");
        node.dataset.icon = "image";
        node.setAttribute("aria-controls", "image-peek");
        close.id = "close-image-peek";
      }
      close.className = "terminal-tab-close";
      close.hidden = true;
      group.append(node, close);
    }
    const [node, close] = group.children;
    const [attention, state, name] = node.children;
    if (name.textContent !== label) name.textContent = label;
    const statusText = exited ? exited + " · " : "";
    if (state.textContent !== statusText) state.textContent = statusText;
    state.hidden = !statusText;
    node.title = [label, detail].filter(Boolean).join(" · ");
    node.dataset.role = role;
    if (role !== "agent" && role !== "image") node.dataset.status = status;
    else delete node.dataset.status;
    attention.hidden = role !== "agent";
    if (mark) {
      attention.dataset.glyph = mark;
      attention.dataset.state = mark === "●" ? "unread" : "working";
    } else {
      delete attention.dataset.glyph;
      delete attention.dataset.state;
    }
    const description = mark ? (mark === "●" ? "Unread notification" : "Working")
      : role !== "agent" && Object.hasOwn(terminalProcessDescriptions, status)
        ? terminalProcessDescriptions[status] : null;
    if (description) node.setAttribute("aria-description", description);
    else node.removeAttribute("aria-description");
    if (failed) node.dataset.exit = "failed";
    else delete node.dataset.exit;
    close.title = id === imageTabId ? "Close image preview" : "Close " + statusText + label + " terminal";
    close.setAttribute("aria-label", close.title);
    if (parent.children[index] !== group) parent.insertBefore(group, parent.children[index] ?? null);
    existing.delete(id);
  });
  for (const group of existing.values()) group.remove();
  parent.dataset.signature = signature;
  markTerminalTab(active, tabsReflowed);
  if (focused && document.activeElement !== focused) {
    if (focused.matches(".terminal-tab-close")) terminalTabCloseFocus(focused)?.focus({ preventScroll: true });
    else {
      const targets = [...parent.querySelectorAll(".terminal-tab-select")];
      const target = targets.find((tab) => tab.dataset.id === focused.dataset.id) ??
        targets.find((tab) => tab.dataset.id === active);
      (target || (workspaceRail.hidden ? railToggle : byId("add-terminal"))).focus({ preventScroll: true });
    }
  }
}

function terminalTabCloseFocus(origin) {
  return [
    origin,
    origin.closest(".terminal-tab")?.querySelector(".terminal-tab-select"),
    byId("terminals").querySelector('[aria-current="true"]'),
    byId("workspace-actions"),
    railToggle,
  ].find((candidate) => candidate?.isConnected && candidate.getClientRects().length && !candidate.disabled);
}

function markTerminalTab(active, layoutChanged = false) {
  const strip = byId("terminals");
  if (!layoutChanged && strip.querySelector('[aria-current="true"]')?.dataset.id === active) return;
  const focused = strip.contains(document.activeElement) ? document.activeElement : null;
  markCurrent(strip, active);
  for (const group of strip.children) {
    const [tab, close] = group.children;
    close.hidden = tab.dataset.id !== imageTabId && tab.dataset.id !== active;
  }
  if (focused?.matches(".terminal-tab-close") && focused.hidden) {
    terminalTabCloseFocus(focused)?.focus({ preventScroll: true });
  }
  revealTerminalTab();
}

function revealTerminalTab() {
  const strip = byId("terminals");
  const tab = strip.querySelector('[aria-current="true"]')?.closest(".terminal-tab");
  if (!tab || !strip.clientWidth) return;
  const bounds = strip.getBoundingClientRect();
  const target = tab.getBoundingClientRect();
  if (target.left < bounds.left) strip.scrollLeft += target.left - bounds.left;
  else if (target.right > bounds.right) strip.scrollLeft += target.right - bounds.right;
}
new ResizeObserver(revealTerminalTab).observe(byId("terminals"));

function cycleNavigation(event, id, active, select) {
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

on("workspaces", "keydown", (event) => cycleNavigation(event, "workspaces", workspaceId, chooseWorkspace));
on("terminals", "keydown", (event) => cycleNavigation(event, "terminals", currentTerminalTab(), selectTerminalTab));

const railToggle = byId("toggle-workspaces");
const workspaceRail = byId("workspace-rail");
const workspaceLayout = workspaceRail.closest(".layout");
const compactWorkspace = matchMedia("(max-width: 780px)");
let railBeforeCompactBoard;
function setWorkspaceRail(visible) {
  const returnFocus = !visible && (workspaceRail.contains(document.activeElement) ||
    document.activeElement === byId("workspace-actions"));
  workspaceRail.hidden = !visible;
  workspaceLayout.dataset.rail = String(visible);
  railToggle.setAttribute("aria-expanded", String(visible));
  if (returnFocus) railToggle.focus();
}
setWorkspaceRail(storageGet(localStorage, "daedalus.browser.show-workspaces") !== "false");
function updateRailForBoard() {
  if (compactWorkspace.matches && !byId("agent-board").hidden) {
    if (railBeforeCompactBoard === undefined) {
      railBeforeCompactBoard = !workspaceRail.hidden;
      setWorkspaceRail(false);
    }
  } else if (railBeforeCompactBoard !== undefined) {
    setWorkspaceRail(railBeforeCompactBoard);
    railBeforeCompactBoard = undefined;
  }
}
compactWorkspace.addEventListener("change", updateRailForBoard);
document.addEventListener("workbench:view", updateRailForBoard);
on("toggle-workspaces", "click", () => {
  const visible = workspaceRail.hidden;
  setWorkspaceRail(visible);
  if (railBeforeCompactBoard === undefined) storageSet(localStorage, "daedalus.browser.show-workspaces", String(visible));
});

function paneSessionName(pane) {
  const name = pane?.session_name;
  return typeof name === "string" && name.trim() ? name : null;
}

const terminalAgentLabels = new Map([
  ["claude", "Claude"], ["codex", "Codex"], ["agy", "Antigravity"], ["shell", "Agent"],
]);

function terminalAgentPreset(pane) {
  if (pane.role !== "agent") return null;
  const preset = pane.launch_preset?.trim().toLowerCase();
  return terminalAgentLabels.has(preset) ? preset : "shell";
}

function labeledPanes(panes) {
  const bases = panes.map((pane) => terminalAgentLabels.get(terminalAgentPreset(pane)) ??
    (pane.role === "runner" ? terminalRunnerLabels.get(pane.launch_preset) : null) ?? roleLabels[pane.role]);
  const totals = new Map();
  const ordinals = new Map();
  for (const base of bases) totals.set(base, (totals.get(base) ?? 0) + 1);
  return panes.map((pane, index) => {
    const base = bases[index];
    const ordinal = (ordinals.get(base) ?? 0) + 1;
    ordinals.set(base, ordinal);
    return [pane, paneSessionName(pane) ?? (totals.get(base) > 1 ? base + " " + ordinal : base)];
  });
}

function renderWorkspaceEmptyState(kind) {
  const empty = byId("empty-state");
  if (empty.dataset.kind === kind) return;
  const focused = empty.contains(document.activeElement);
  empty.dataset.kind = kind;
  empty.hidden = kind === "ready";
  const states = {
    workspace: ["No workspaces open", "Choose Workspaces → + Workspace.", "empty-create-workspace"],
    terminal: ["No terminals open", "Choose Launch to start a session.", "empty-launch"],
    unavailable: ["Workspaces are unavailable", "Check that the daemon is running, then retry.", "empty-retry"],
  };
  const [heading, hint, action] = states[kind] ?? [];
  if (heading) byId("empty-heading").textContent = heading;
  const hintNode = byId("empty-hint");
  hintNode.textContent = hint ?? "";
  hintNode.hidden = !hint;
  for (const control of empty.querySelectorAll("button")) control.hidden = control.id !== action;
  if (focused) {
    const target = action ? byId(action) : byId("terminals").querySelector('[aria-current="true"]');
    (target?.getClientRects().length ? target : railToggle).focus({ preventScroll: true });
  }
}

function renderWorkspaceDetails(workspace) {
  const git = workspace.git_status;
  const rows = [
    workspace.root_dir && "Folder · " + workspace.root_dir,
    workspace.project?.repository && "Repository · " + workspace.project.repository,
    workspace.git_branch && "Git · " + workspace.git_branch + (git?.dirty ? " · Local changes" : "") +
      (git?.ahead ? " · Ahead " + git.ahead : "") + (git?.behind ? " · Behind " + git.behind : ""),
  ].filter(Boolean).map((text) => [text]);
  for (const text of workspaceToolRows(workspace)) rows.push([text]);
  const statuses = workspace.external_statuses ?? [];
  const formatStatus = (status) => status.label + " · " + status.level + (status.detail ? " · " + status.detail : "");
  const grouped = new Set();
  for (const [title, checks] of workspaceChecks(workspace)) {
    const items = checks.map(([key, status]) => {
      if (status) grouped.add(status);
      return workspaceCheckLabel(key, status) + (status?.detail ? " · " + status.detail : "");
    });
    rows.push([title, items]);
  }
  for (const status of statuses) {
    if (!grouped.has(status)) rows.push([formatStatus(status)]);
  }
  if (!rows.length) rows.push(["No additional workspace details."]);
  const details = byId("workspace-info");
  const signature = JSON.stringify(rows);
  if (details.dataset.signature === signature) return;
  details.dataset.signature = signature;
  details.replaceChildren(...rows.map(([text, items]) => {
    const row = element("li");
    row.append(element("span", text));
    if (!items?.length) return row;
    const list = element("ul");
    list.append(...items.map((item) => element("li", item)));
    row.append(list);
    return row;
  }));
}

function renderWorkspace(workspace) {
  byId("workspace-name").textContent = workspace?.name ?? "Daedalus";
  const branch = byId("workspace-branch");
  branch.textContent = workspace?.git_branch ?? "";
  branch.title = branch.textContent;
  branch.hidden = !workspace?.git_branch;
  for (const id of ["workspace-actions", "add-terminal", "workspace-details", "workspace-views", "open-activity"]) byId(id).hidden = !workspace;
  const hasRepo = Boolean(workspace?.project?.repository);
  byId("open-worktrees").disabled = !hasRepo;
  byId("quick-worktrees").hidden = !hasRepo;
  byId("provision").hidden = !workspace?.default_panes_pending;
  byId("workspace-services").hidden = !workspace;
  if (workspace) {
    const list = byId("workspace-service-observations");
    const services = [
      ...(workspace.containers ?? []).map((container) => (container.service ?? container.name) + " · " + (container.health ?? container.state)),
      ...(workspace.bound_ports ?? []).map((port) => (port.service ?? "Port") + " · bound :" + port.host_port),
    ];
    const serviceSignature = JSON.stringify(services);
    if (list.dataset.signature !== serviceSignature) {
      list.dataset.signature = serviceSignature;
      list.replaceChildren(...(services.length ? services : ["No service observations"]).map((line) => element("li", line)));
    }
    renderWorkspaceDetails(workspace);
  }
  if (!workspace?.panes.some(({ id }) => id === paneId)) {
    const preferred = workspace && storageGet(localStorage, "daedalus.browser.pane." + workspace.id);
    setPane(workspace?.panes.find(({ id }) => id === preferred)?.id ?? workspace?.panes[0]?.id ?? null, { automatic: true });
  }
  renderTerminalTabs(workspace);
  updateInputAvailability();
  renderWorkspaceEmptyState(paneId ? "ready" : workspace ? "terminal" : "workspace");
  document.dispatchEvent(new CustomEvent("workbench:workspace", { detail: workspace }));
}

function renderTerminalTabs(workspace) {
  const selected = agentTabAttention.get(paneId);
  if (selected?.unread && terminalIsVisible()) selected.unread = false;
  const entries = labeledPanes(workspace?.panes ?? []).map(([pane, name]) => {
    const status = typeof pane.status === "string" ? pane.status : "exited";
    const exitCode = pane.status?.exited?.code;
    const failed = status === "exited" && exitCode != null && exitCode !== 0;
    const exited = terminalExitLabel(pane);
    const detail = [pane.launch_preset, exited || status].filter(Boolean).join(" · ");
    return [pane.id, name, exited, detail, pane.role, failed, status, agentTabMark(pane, status)];
  });
  if (imageTab && imageTab.workspace === workspace?.id) {
    entries.push([imageTabId, imageTab.name, "", imageTab.path, "image"]);
  }
  renderNavigation("terminals", entries, currentTerminalTab(), selectTerminalTab);
}

function beginWorkspaceRead() {
  return { sequence: ++workspaceReadSequence, generation: workspaceGeneration, connection: captureConnection() };
}
function workspaceReadIsCurrent(read, replyEpoch) {
  return read.generation === workspaceGeneration && read.sequence >= workspacePublishedSequence &&
    connectionReplyIsCurrent(read.connection, replyEpoch);
}
async function loadWorkspace(read, recoveryEpoch) {
  const list = await execute("workspace.list", {}, { includeEpoch: true });
  if (!workspaceReadIsCurrent(read, list.epoch) || (recoveryEpoch && list.epoch !== recoveryEpoch)) return false;
  const entries = rpc(list.value, "Workspaces");
  const next = entries.some(({ id }) => id === workspaceId) ? workspaceId : entries[0]?.id ?? null;
  // Publish current workspace membership while the selected workspace loads.
  workspacePublishedSequence = read.sequence;
  renderWorkspaces(entries, next, { chooseWorkspace, confirmWorkspaceClose, inspectWorkspaceFailure },
    dialogs, dialogOrigins);
  if (closingWorkspace) updateWorkspaceCloseReview(workspaceInRail(closingWorkspace.id));
  const state = next ? await execute("workspace.state", { workspace_id: next }, { includeEpoch: true }) : null;
  const replyEpoch = state?.epoch ?? list.epoch;
  if (!workspaceReadIsCurrent(read, replyEpoch)) return false;
  if (recoveryEpoch && (eventCursor?.epoch !== recoveryEpoch || (state && state.epoch !== recoveryEpoch))) return false;
  if (list.epoch && state?.epoch && state.epoch !== list.epoch) {
    throw new Error("The daemon connection changed while reading the workspace. Refresh to try again.");
  }
  const workspace = state ? rpc(state.value, "WorkspaceResolved") : null;
  observeConnectionEpoch(read.connection, replyEpoch);
  if (workspaceId !== next) {
    workspaceId = next;
    setPane(null);
    updateUrl();
  }
  markCurrent(byId("workspaces"), workspaceId);
  updateConnectionNotice("workspace-connection-status", "");
  activeWorkspace = workspace;
  observeAgentTabs([...entries.filter(({ id }) => id !== next), workspace], daemonEpoch);
  renderWorkspace(workspace);
  renderActivity();
  return true;
}

function reconcileWorkspace(epoch) {
  return loadWorkspace(beginWorkspaceRead(), epoch);
}

function refreshWorkspace(force = false) {
  const generation = workspaceGeneration;
  if (stateFlight?.generation === generation) {
    return stateFlight.promise.then(() => force && generation === workspaceGeneration ? refreshWorkspace() : undefined);
  }
  const read = beginWorkspaceRead();
  const promise = loadWorkspace(read).catch((error) => {
    if (workspaceReadIsCurrent(read) && error.code !== "workspace_not_found") {
      updateConnectionNotice("workspace-connection-status", error.message);
      if (!activeWorkspace) {
        renderWorkspaceEmptyState("unavailable");
        document.dispatchEvent(new Event("workbench:workspace-unavailable"));
      }
    }
  }).finally(() => {
    if (stateFlight?.promise !== promise) return;
    stateFlight = null;
    byId("workspaces").setAttribute("aria-busy", "false");
  });
  stateFlight = { generation, promise };
  return promise;
}

const actionLabels = {
  "workspace.create_manual": "Opened workspace", "workspace.create": "Opened workspace",
  "workspace.create_and_provision": "Created workspace",
  "workspace.close": "Closed workspace", "workspace.provision": "Started default terminals",
  "worktree.create": "Opened worktree", "setup.save_and_launch": "Saved terminal setup",
  "setup.launch_assignment": "Started saved terminal",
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
  const connection = captureConnection();
  const after = eventCursor ? "?epoch=" + eventCursor.epoch + "&after=" + eventCursor.sequence : "";
  eventsFlight = request("/api/v2/events" + after).then((page) => {
    const events = [...(page.gap ? [] : actionEvents), ...page.events].slice(-256);
    if (!observeConnectionEpoch(connection, page.cursor?.epoch)) {
      throw new Error("The daemon connection changed while reading activity.");
    }
    eventCursor = page.cursor;
    actionEvents = events;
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
  const generation = workspaceGeneration;
  return () => workspaceId === workspace && workspaceGeneration === generation && terminal.navigation === navigation;
}

function updateInputAvailability() {
  capture.readOnly = typeof paneSummary()?.status !== "string";
}

function setPane(id, { automatic = false } = {}) {
  if (!automatic) {
    terminal.paneSelection++;
    imageRequest++;
    if (imageTabSelected) selectImageTab(false);
  }
  if (paneId === id) {
    refreshVisitedAgentTab();
    return;
  }
  const hadFocus = document.activeElement === capture || byId("terminal-area").contains(document.activeElement);
  const previewHadFocus = byId("image-peek").contains(document.activeElement);
  if (automatic) imageRequest++;
  if (!id || (imageTab && imageTab.workspace !== workspaceId)) {
    imageTab = null;
    imageTabSelected = false;
    imagePeek.hidden = true;
  }
  paneId = id;
  updateInputAvailability();
  if (paneId && workspaceId) storageSet(localStorage, "daedalus.browser.pane." + workspaceId, paneId);
  Object.assign(terminal, {
    generation: terminal.generation + 1, grid: null, owner: null, history: null, historyPage: null, historyOffset: 0,
    revealCursor: false,
  });
  terminalInput.resetPane();
  terminal.historyRequest++;
  clearFindResults();
  terminal.navigation++;
  resizeAttempt = null;
  renderDeferred = false;
  byId("pane-id").textContent = id ?? "";
  byId("terminal-layout").hidden = !id;
  byId("terminal-input").value = "";
  byId("search").value = "";
  screen.replaceChildren();
  viewport.scrollTo(0, 0);
  renderTerminalTabs(activeWorkspace);
  refreshVisitedAgentTab();
  updateTerminalMeta();
  if (!id && hadFocus) {
    const create = activeWorkspace ? "add-terminal" : "new-workspace";
    (workspaceRail.hidden ? railToggle : byId(create)).focus();
  }
  if (id && previewHadFocus) focusTerminalCapture();
  if (id) void pollTerminal();
  document.dispatchEvent(new CustomEvent("workbench:pane"));
}

function drawTerminal() {
  const grid = terminal.grid;
  if (!grid) return;
  if (terminalSelectionRange(screen)) {
    renderDeferred = true;
    return;
  }
  renderDeferred = false;
  const rows = terminal.history ?? grid.rows_data;
  const highlights = terminal.matches.length ? new Map(rows.filter(Boolean).map((row) => [row.abs_row, []])) : null;
  if (highlights) {
    terminal.matches.forEach((match, index) => {
      for (const span of [match, ...(match.continuations ?? [])]) {
        highlights.get(span.abs_row)?.push([span.start_col, span.end_col, index === terminal.matchIndex]);
      }
    });
  }
  reconcileTerminalRows(screen, rows, capture, terminal.history ? null : grid.cursor, highlights);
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

document.addEventListener("selectionchange", () => {
  if (renderDeferred && !terminalSelectionRange(screen)) drawTerminal();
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
    : paneId && !grid ? "Loading terminal…" : "";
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

function pollTerminal() {
  const target = paneId;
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
  if (!paneId || !grid) return false;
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
  return showOffsetHistory(grid, paneId, offset, isCurrent, page?.count ?? pageSize);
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
  const epoch = eventCursor?.epoch ?? daemonEpoch;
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
  const target = paneId;
  if (!target || !grid || stillNavigating?.() === false) return false;
  if (hasLiveRow(row)) {
    followLive();
    return true;
  }
  const historyRequest = ++terminal.historyRequest;
  const epoch = eventCursor?.epoch ?? daemonEpoch;
  const isCurrent = () => historyRequest === terminal.historyRequest && paneId === target &&
    terminal.grid?.history_generation === grid.history_generation && (eventCursor?.epoch ?? daemonEpoch) === epoch &&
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

function toggleSearch(open = byId("search-form").hidden, restoreFocus = true) {
  if (!paneId) return;
  if (open === byId("search-form").hidden) changeFindScope();
  if (open && imageTabSelected) selectImageTab(false);
  byId("search-form").hidden = !open;
  byId("toggle-search").setAttribute("aria-expanded", String(open));
  if (restoreFocus) (open ? byId("search") : byId("toggle-search")).focus();
}
on("toggle-search", "click", () => toggleSearch());
on("search", "input", changeFindScope);
on("case-sensitive", "change", changeFindScope);
on("search-form", "keydown", (event) => {
  if (event.key === "Escape") {
    event.stopPropagation();
    toggleSearch(false);
  } else if (event.key === "F4" && !event.isComposing && !event.ctrlKey &&
      !event.altKey && !event.metaKey && !event.shiftKey) {
    event.preventDefault();
    byId("case-sensitive").click();
  } else if (event.target === byId("search") && event.key === "Enter"
      && !event.isComposing && !event.ctrlKey && !event.altKey && !event.metaKey
      && terminal.matches.length) {
    event.preventDefault();
    moveFindMatch(event.shiftKey ? -1 : 1);
  }
});
function updateSearchButtons() {
  for (const id of ["previous-match", "next-match"]) byId(id).disabled = terminal.matches.length < 2;
}
function setFindStatus(message, compact = "") {
  const status = byId("search-result");
  status.textContent = message;
  status.toggleAttribute("data-compact", Boolean(compact));
  const position = byId("search-position");
  position.textContent = compact;
  position.hidden = !compact;
  position.title = compact ? message : "";
}
function clearFindResults() {
  terminal.searchRequest++;
  terminal.matches = [];
  terminal.matchIndex = -1;
  setFindStatus("");
  updateSearchButtons();
}
function changeFindScope() {
  terminal.navigation++;
  clearFindResults();
  drawTerminal();
}
function captureFindScope() {
  const { searchRequest } = terminal;
  const stillNavigating = captureTerminalNavigation(workspaceId);
  return () => searchRequest === terminal.searchRequest && stillNavigating() && !byId("search-form").hidden;
}
async function showMatch(index, isCurrent = captureFindScope()) {
  const count = terminal.matches.length;
  if (!count || !isCurrent()) return;
  terminal.matchIndex = (index + count) % count;
  const match = terminal.matches[terminal.matchIndex];
  const current = terminal.matchIndex + 1;
  const message = count + (count === 1 ? " match · row " : " matches · row ") +
    (match.abs_row + 1) + (count > 1 ? " · " + current + " of " + count : "");
  setFindStatus(message, `(${current}/${count})`);
  const showing = showTerminalRow(match.abs_row, isCurrent);
  const { historyRequest } = terminal;
  if (!(await showing) || !isCurrent() || historyRequest !== terminal.historyRequest) return;
  const highlighted = screen.querySelector(".terminal-match-active");
  if (highlighted) {
    const view = viewport.getBoundingClientRect();
    const range = highlighted.getBoundingClientRect();
    if (range.left < view.left || range.right > view.right) viewport.scrollLeft += range.left - view.left - 24;
    if (range.top < view.top || range.bottom > view.bottom) viewport.scrollTop += range.top - view.top - 24;
  }
}
function moveFindMatch(step) {
  terminal.navigation++;
  void showMatch(terminal.matchIndex + step);
}
on("previous-match", "click", () => moveFindMatch(-1));
on("next-match", "click", () => moveFindMatch(1));
on("search-form", "submit", async (event) => {
  event.preventDefault();
  if (!paneId || byId("search-form").hidden) return;
  changeFindScope();
  const isCurrent = captureFindScope();
  const { historyRequest } = terminal;
  const canPublish = () => {
    if (!isCurrent()) return false;
    if (historyRequest === terminal.historyRequest) return true;
    setFindStatus("");
    return false;
  };
  setFindStatus("Searching…");
  let result;
  try {
    result = rpc(await execute("terminal.search", {
      pane_id: paneId, query: byId("search").value, case_sensitive: byId("case-sensitive").checked,
    }), "SearchMatches");
  } catch (error) {
    if (canPublish()) setFindStatus(error.message);
    return;
  }
  if (!canPublish()) return;
  terminal.matches = result.matches;
  updateSearchButtons();
  if (result.matches.length) await showMatch(0, isCurrent);
  else setFindStatus("No matching terminal text.", "No matches");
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
  const target = paneId;
  if (!target || terminal.owner !== sessionId || !terminal.grid || resizeFlights.has(target)) return;
  const size = terminalSize();
  if (resizeAttempt?.target !== target || !sameTerminalSize(resizeAttempt, size)) {
    resizeAttempt = { target, ...size, count: 0, acknowledged: false };
  }
  const attempt = resizeAttempt;
  if (attempt.acknowledged || attempt.count >= maxResizeAttempts || sameTerminalSize(size, terminal.grid)) return;
  const isCurrent = () => resizeAttempt === attempt && paneId === target &&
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
    if (paneId === target && terminal.owner === sessionId) {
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
  const id = paneId;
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
        !dialogs.some((dialog) => dialog.open) && byId("agent-board").hidden) {
      if (take.disabled) focusTerminalCapture();
      else take.focus({ preventScroll: true });
    }
  }
});

const terminalInput = createTerminalInput({
  screen, viewport, capture,
  currentPane: () => paneId,
  currentGrid: () => terminal.grid,
  historyOffset: () => terminal.historyOffset,
  execute, announce, pollTerminal, followLiveForInput, scrollHistory, metrics,
  openSearch: () => toggleSearch(true),
  focusTerminalCapture, selectedTerminalText: () => selectedTerminalText(screen), hasTerminalSelection: () => Boolean(terminalSelectionRange(screen)),
  writeClipboard: (text) => features.clipboard.localClipboardWrite(text),
});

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
const dialogs = [...document.querySelectorAll("dialog")];
const noticeVisibility = new MutationObserver(syncWorkspaceNoticeTimer);
for (const dialog of dialogs) noticeVisibility.observe(dialog, { attributeFilter: ["open"] });
const dialogOrigins = new WeakMap();
window.addEventListener("resize", () => {
  if (dialogs.some((dialog) => dialog.open)) {
    const root = document.documentElement;
    root.toggleAttribute("data-modal-scroll-gutter", root.scrollHeight > root.clientHeight);
  }
});

function showDialog(id, origin = document.activeElement) {
  const dialog = byId(id);
  if (dialog.open) return;
  if (!dialogs.some((item) => item.open)) {
    // Locking page scroll should not change the terminal viewport width.
    const root = document.documentElement;
    root.toggleAttribute("data-modal-scroll-gutter", innerWidth > root.clientWidth);
  }
  dialogOrigins.set(dialog, origin);
  dialog.showModal();
}
function swapDialog(from, to) {
  const dialog = byId(from);
  const origin = dialogOrigins.get(dialog);
  dialog.close();
  showDialog(to, origin);
}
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

for (const dialog of dialogs) {
  dialog.addEventListener("cancel", (event) => {
    if (dialog.dataset.busy) event.preventDefault();
  });
  dialog.addEventListener("close", () => {
    if (dialogs.some((dialog) => dialog.open)) return;
    document.documentElement.removeAttribute("data-modal-scroll-gutter");
    const origin = dialogOrigins.get(dialog);
    const target = origin?.matches(".terminal-tab-close") ? terminalTabCloseFocus(origin) : origin;
    const focused = document.activeElement;
    if (target?.isConnected && target.getClientRects().length && !target.disabled &&
        (focused === document.body || focused === origin || dialog.contains(focused))) {
      focusWorkspaceRailControl(target);
    }
  });
  for (const cancel of dialog.querySelectorAll("[data-close]")) {
    cancel.addEventListener("click", () => { if (!dialog.dataset.busy) dialog.close(); });
  }
}
async function inDialog(id, statusId, trigger, run, pendingMessage = "") {
  const dialog = byId(id);
  if (dialog.dataset.busy) return;
  const status = byId(statusId);
  const moveFocus = pendingMessage && trigger === document.activeElement;
  dialog.dataset.busy = "true";
  if (!pendingMessage) dialog.setAttribute("aria-busy", "true");
  status.textContent = pendingMessage;
  if (trigger) trigger.disabled = true;
  if (moveFocus) status.focus({ preventScroll: true });
  try {
    await run();
  } catch (error) {
    status.textContent = error.message;
  } finally {
    delete dialog.dataset.busy;
    dialog.removeAttribute("aria-busy");
    if (trigger) trigger.disabled = false;
    if (moveFocus && dialog.open && document.activeElement === status && trigger.isConnected) {
      trigger.focus({ preventScroll: true });
    }
  }
}

const savedRunnerPicker = byId("saved-runner-picker");
const workspaceChoicePicker = byId("workspace-choice-picker");
let workspaceActionScope;
let savedRunnerReturn;
let workspaceChoiceView;

function currentSavedRunners() {
  return (activeWorkspace?.setup ?? []).filter(({ role }) => role === "runner");
}

function savedRunnerButton(label, { target, generation }, assignment, dialog) {
  return button(label, () => {
    savedRunnerReturn = null;
    dialog.close();
    void features.setup.launchSavedRunner(target, generation, assignment);
  }, "setup.launch_runner", "launch");
}

function openSavedRunnerPicker(scope, menuOpener) {
  const choices = scope.runners.map((assignment) => savedRunnerButton(assignment.name, scope, assignment, savedRunnerPicker));
  byId("saved-runner-options").replaceChildren(...choices);
  savedRunnerReturn = menuOpener ? { target: scope.target, generation: scope.generation, menuOpener } : null;
  if (menuOpener) swapDialog("workspace-menu", "saved-runner-picker");
  else showDialog("saved-runner-picker", dialogOrigins.get(byId("commands")));
  choices[0].focus();
}

function dismissSavedRunnerPicker() {
  const parent = savedRunnerReturn;
  savedRunnerReturn = null;
  if (parent && parent.target === workspaceId && parent.generation === workspaceGeneration) {
    swapDialog("saved-runner-picker", "workspace-menu");
    parent.menuOpener.focus();
  } else {
    savedRunnerPicker.close();
  }
}

function runSavedTests(scope = workspaceMenuScope(), opener) {
  if (!scope.runners.length) announce("No saved runners are available for this workspace.", true);
  else if (scope.runners.length === 1) {
    if (opener) byId("workspace-menu").close();
    void features.setup.launchSavedRunner(scope.target, scope.generation, scope.runners[0]);
  } else openSavedRunnerPicker(scope, opener);
}

on("choose-saved-runners", "click", (event) => runSavedTests(workspaceActionScope, event.currentTarget));
on("dismiss-saved-runners", "click", dismissSavedRunnerPicker);
on("saved-runner-picker", "cancel", (event) => {
  event.preventDefault();
  dismissSavedRunnerPicker();
});
function navigateChoiceRows(event, selector) {
  if (event.isComposing || event.altKey || event.ctrlKey || event.metaKey ||
      !["ArrowUp", "ArrowDown", "Home", "End"].includes(event.key)) return;
  const rows = [...event.currentTarget.querySelectorAll(selector)]
    .filter((control) => control.getClientRects().length);
  if (!rows.length) return;
  const active = rows.indexOf(document.activeElement);
  const positions = {
    Home: 0,
    End: rows.length - 1,
    ArrowUp: active <= 0 ? rows.length - 1 : active - 1,
    ArrowDown: (active + 1) % rows.length,
  };
  event.preventDefault();
  rows[positions[event.key]].focus();
}
for (const dialog of [savedRunnerPicker, workspaceChoicePicker, byId("workspace-menu")]) {
  dialog.addEventListener("keydown", (event) => {
    navigateChoiceRows(event, ".workspace-picker-body button:not(:disabled)");
  });
}

function workspaceMenuScope() {
  return {
    target: activeWorkspace?.id, generation: workspaceGeneration,
    actions: structuredClone(activeWorkspace?.manifest?.actions ?? []), runners: structuredClone(currentSavedRunners()),
  };
}
function workspaceMenuIsCurrent(scope) {
  return scope?.target && activeWorkspace?.id === scope.target && workspaceId === scope.target &&
    workspaceGeneration === scope.generation;
}
byId("workspace-menu").addEventListener("click", (event) => {
  if (!event.target.closest("#workspace-menu-content button") || workspaceMenuIsCurrent(workspaceActionScope)) return;
  event.stopImmediatePropagation();
  event.currentTarget.close();
  announce("The workspace changed. Open Launch again.", true);
}, { capture: true });

function openWorkspaceChoice(scope, opener, title, group, hint, rows) {
  const heading = byId("workspace-choice-heading");
  heading.textContent = title;
  heading.dataset.icon = title === "Workspace sessions" ? "split" : "launch";
  byId("workspace-choice-hint").textContent = hint;
  const options = byId("workspace-choice-options");
  options.setAttribute("aria-label", group);
  workspaceChoiceView = { scope, opener };
  options.replaceChildren(...rows.map(([label, run, action]) => button(label, () => {
    if (!workspaceMenuIsCurrent(scope)) {
      workspaceChoicePicker.close();
      announce("The workspace changed. Open Launch again.", true);
      return;
    }
    void run();
  }, action, commandIcons[action])));
  if (opener) swapDialog("workspace-menu", workspaceChoicePicker.id);
  else showDialog(workspaceChoicePicker.id, dialogOrigins.get(byId("commands")));
  (options.querySelector("button") ?? byId("dismiss-workspace-choice")).focus();
}

function dismissWorkspaceChoice() {
  const view = workspaceChoiceView;
  workspaceChoiceView = null;
  if (view?.opener && workspaceMenuIsCurrent(view.scope)) {
    swapDialog(workspaceChoicePicker.id, "workspace-menu");
    view.opener.focus();
  } else {
    workspaceChoicePicker.close();
  }
}
on("dismiss-workspace-choice", "click", dismissWorkspaceChoice);
on("workspace-choice-picker", "cancel", (event) => {
  event.preventDefault();
  dismissWorkspaceChoice();
});

async function launchWorkspaceSession(scope, assignment) {
  workspaceChoicePicker.close();
  if (assignment.role === "runner") {
    await features.setup.launchSavedRunner(scope.target, scope.generation, assignment);
    return;
  }
  const canSelect = captureTerminalNavigation(scope.target);
  const { paneSelection } = terminal;
  try {
    const current = activeWorkspace.setup?.find(({ id }) => id === assignment.id);
    if (!features.setup.matchesSavedAssignment(current, assignment)) {
      throw new Error("This saved assignment changed. Open Launch again.");
    }
    const pane = await actionRpc("setup.launch_assignment", {
      workspace_id: scope.target, expected: assignment, ...terminalSize(),
    }, "PaneSpawned");
    await refreshWorkspace(true);
    if (canSelect() && paneSelection === terminal.paneSelection && paneSummary(pane.id)) setPane(pane.id);
    announce("Terminal started.");
  } catch (error) { announce(error.message, true); }
}

function openWorkspaceSessions(scope, opener) {
  if (!workspaceMenuIsCurrent(scope)) return;
  const saved = structuredClone(activeWorkspace.setup ?? []);
  const rows = saved.length ? saved.map((assignment) => [
    "Launch " + assignment.name + " · " + assignment.role,
    () => launchWorkspaceSession(scope, assignment), assignment.role === "runner" ? "setup.launch_runner" : "setup.launch_assignment",
  ]) : [["Add terminal", () => openPaneForm(false, null, workspaceChoicePicker.id), "terminal.spawn"]];
  for (const [pane, name] of labeledPanes(activeWorkspace.panes)) {
    if (typeof pane.status === "string") {
      rows.push(["Stop " + name, () => askCloseTerminal(pane.id, workspaceChoicePicker.id, name), "terminal.close"]);
    }
    if (pane.role === "runner" && pane.has_failure_trace) {
      rows.push(["View failure · " + name, () => inspectWorkspaceFailure(scope.target, pane.id, workspaceChoicePicker.id),
        "terminal.failure_trace"]);
    }
  }
  openWorkspaceChoice(scope, opener, "Workspace sessions", "Session choices", "↑↓ choose · Enter confirms · Esc", rows);
}

async function runProjectAction(scope, action) {
  workspaceChoicePicker.close();
  const current = activeWorkspace.manifest?.actions?.find(({ id }) => id === action.id);
  if (!current || ["label", "target", "command", "shortcut"].some((key) => current[key] !== action[key])) {
    announce("This project action changed. Open Launch again.", true);
    return;
  }
  try {
    await execute("workspace.run_manifest_action", { workspace_id: scope.target, action_id: action.id });
    await refreshWorkspace(true);
    announce("Project action sent to its terminal.");
  } catch (error) { announce(error.message, true); }
}

function openProjectActions(scope, opener) {
  if (!workspaceMenuIsCurrent(scope) || !scope.actions.length) return;
  const rows = scope.actions.map((action) => [action.label, () => runProjectAction(scope, action), "workspace.run_manifest_action"]);
  openWorkspaceChoice(scope, opener, "Project actions", "Project action choices", "↑↓ choose · Enter runs · Esc", rows);
}

on("open-workspace-sessions", "click", (event) => openWorkspaceSessions(workspaceActionScope, event.currentTarget));
on("open-project-actions", "click", (event) => openProjectActions(workspaceActionScope, event.currentTarget));
on("workspace-menu-settings", "click", () => void features.settings.showSettings(undefined, "workspace-menu"));

function openWorkspaceActions() {
  if (!activeWorkspace || byId("workspace-menu").open) return;
  workspaceActionScope = workspaceMenuScope();
  const runner = byId("choose-saved-runners");
  runner.hidden = !workspaceActionScope.runners.length;
  if (workspaceActionScope.runners.length > 1) runner.setAttribute("aria-haspopup", "dialog");
  else runner.removeAttribute("aria-haspopup");
  byId("open-project-actions").hidden = !workspaceActionScope.actions.length;
  showDialog("workspace-menu");
  byId("open-workspace-sessions").focus();
}
on("workspace-actions", "click", openWorkspaceActions);
on("empty-launch", "click", openWorkspaceActions);

const persistenceDescriptions = {
  TemporarySnapshotRejected: "Workspace changes are temporary. Repair the rejected snapshot and restart the daemon.",
  Durable: "Workspace changes are saved.",
  NotConfigured: "Workspace persistence is not configured.",
};
let sessionInspectionSequence = 0;
let persistenceConnection;

async function inspectSession() {
  const sequence = ++sessionInspectionSequence;
  const { value, epoch } = await execute("session.inspect", {}, { includeEpoch: true });
  return { session: value, epoch, sequence };
}

function getPersistenceConnection(epoch) {
  if (persistenceConnection?.epoch !== epoch) {
    persistenceConnection = { epoch, published: 0, loading: false, retryAfter: 0 };
  }
  return persistenceConnection;
}

function observePersistence({ session, epoch, sequence }) {
  if (!epoch || eventCursor?.epoch !== epoch) return;
  const connection = getPersistenceConnection(epoch);
  if (sequence < connection.published) return;
  connection.published = sequence;
  const health = session.persistence_health;
  if (health === "TemporarySnapshotRejected") {
    updateConnectionNotice("persistence-status", persistenceDescriptions[health]);
  } else if (health === undefined || health === "Durable" || health === "NotConfigured") {
    updateConnectionNotice("persistence-status", "");
  }
}

async function refreshPersistence(epoch, force) {
  if (!epoch) return;
  const connection = getPersistenceConnection(epoch);
  if (connection.loading || (!force && (connection.published || Date.now() < connection.retryAfter))) return;
  connection.loading = true;
  try {
    const inspection = await inspectSession();
    if (inspection.epoch === epoch) observePersistence(inspection);
    else connection.retryAfter = Date.now() + 10000;
  } catch {
    connection.retryAfter = Date.now() + 10000;
  } finally {
    connection.loading = false;
  }
}

let diagnosticsRequest = 0;
let diagnosticsReport;
const diagnosticsRefreshMessage = "The daemon connection changed while reading diagnostics. Refresh diagnostics to try again.";
const diagnosticsWorkspaceMessage = "The workspace changed. Refresh diagnostics to try again.";

function showDiagnostics() {
  void features.settings.showSettings("diagnostics", byId("workspace-menu").open ? "workspace-menu" : undefined);
}

function diagnosticsSections(session, state) {
  const sections = [];
  if (state) {
    const { workspace, board } = state;
    sections.push(["Workspace", [
      [workspace.name, workspace.root_dir].filter(Boolean).join(" · "),
      "Workspace ID · " + workspace.id,
      "Workbench revision · " + state.workbench_revision,
      "Open terminals · " + workspace.panes.length,
      "Agent board · " + board.participants + " participants, " + board.proposals + " proposals, " + board.tasks + " tasks",
    ], "folder"]);
  }
  const sessionLines = [
    "Connection · Connected",
    "Session origin · " + (originLabels[session.origin] ?? "Unknown"),
    "Session ID · " + session.session_id,
  ];
  if (Object.hasOwn(persistenceDescriptions, session.persistence_health)) {
    sessionLines.push(persistenceDescriptions[session.persistence_health]);
  }
  sections.push(["Daemon session", sessionLines, "activity"]);
  if (state) {
    const activityLines = actionEvents.filter((event) => event.workspace_id === state.workspace.id)
      .slice(-10).reverse().map(({ action, origin }) => (actionLabels[action] ?? action) + " · " + (originLabels[origin] ?? "Unknown"));
    sections.push(["Recent workspace activity", activityLines.length ? activityLines : ["No workbench activity has been recorded."], "history"]);
  }
  return sections;
}

function clearDiagnosticsReport() {
  diagnosticsReport = null;
  const copy = byId("diagnostics-copy");
  const results = byId("diagnostic-results");
  if (document.activeElement === copy || results.contains(document.activeElement)) {
    byId("diagnostics-refresh").focus({ preventScroll: true });
  }
  copy.disabled = true;
  results.removeAttribute("tabindex");
  results.replaceChildren();
}

async function refreshDiagnostics() {
  const dialog = byId("settings");
  if (!dialog.open || byId("settings-diagnostics").hidden) return;
  const settingsPanelIsCurrent = features.settings.captureSettingsPanel();
  const target = workspaceId;
  const generation = workspaceGeneration;
  const ticket = ++diagnosticsRequest;
  const isCurrentPanel = () => settingsPanelIsCurrent() && ticket === diagnosticsRequest;
  const isCurrentWorkspace = () => target === workspaceId && generation === workspaceGeneration;
  const isCurrent = () => isCurrentPanel() && isCurrentWorkspace();
  const startingEpoch = eventCursor?.epoch;
  const connectionChanged = (...replyEpochs) => new Set([startingEpoch, eventCursor?.epoch, ...replyEpochs].filter(Boolean)).size > 1;
  const results = byId("diagnostic-results");
  const status = byId("diagnostics-status");
  byId("diagnostics-workspace-status").disabled = !target;
  clearDiagnosticsReport();
  results.setAttribute("aria-busy", "true");
  status.textContent = "Loading diagnostics…";
  try {
    const [inspection, workspace] = await Promise.all([
      inspectSession(),
      target ? execute("workspace.inspect", { workspace_id: target }, { includeEpoch: true }) : null,
    ]);
    if (!isCurrent()) return;
    const coherent = () => !connectionChanged(inspection.epoch, workspace?.epoch);
    if (!coherent()) {
      status.textContent = diagnosticsRefreshMessage;
      return;
    }
    observePersistence(inspection);
    const sections = diagnosticsSections(inspection.session, workspace?.value);
    results.replaceChildren(...sections.map(([title, lines, icon], index) => {
      const section = element("section");
      const heading = element("h3", title);
      heading.className = "dialog-icon";
      heading.dataset.icon = icon;
      heading.id = "diagnostics-section-" + index;
      section.setAttribute("aria-labelledby", heading.id);
      const list = element("ul");
      list.replaceChildren(...lines.map((line) => element("li", line)));
      section.append(heading, list);
      return section;
    }));
    diagnosticsReport = {
      text: sections.map(([title, lines]) => [title, ...lines].join("\n")).join("\n\n"),
      isCurrent: () => isCurrent() && coherent(),
      isCurrentWorkspace,
    };
    results.tabIndex = 0;
    byId("diagnostics-copy").disabled = false;
    status.textContent = "";
  } catch (error) {
    if (isCurrent()) status.textContent = connectionChanged() ? diagnosticsRefreshMessage : error.message;
  } finally {
    if (isCurrentPanel()) {
      results.removeAttribute("aria-busy");
      if (!isCurrentWorkspace()) status.textContent = diagnosticsWorkspaceMessage;
    }
  }
}

function invalidateDiagnosticsReport() {
  if (!byId("settings").open || byId("settings-diagnostics").hidden || !diagnosticsReport || diagnosticsReport.isCurrent()) return;
  const message = diagnosticsReport.isCurrentWorkspace() ? diagnosticsRefreshMessage : diagnosticsWorkspaceMessage;
  clearDiagnosticsReport();
  byId("diagnostics-status").textContent = message;
}

async function copyDiagnostics() {
  invalidateDiagnosticsReport();
  const report = diagnosticsReport;
  if (!report?.isCurrent()) return;
  let message = "Copied diagnostics to clipboard.";
  try {
    await features.clipboard.localClipboardWrite(report.text);
  } catch {
    message = "Could not copy diagnostics to the clipboard.";
  }
  if (report.isCurrent()) byId("diagnostics-status").textContent = message;
}

on("workspace-diagnostics", "click", showDiagnostics);
on("diagnostics-refresh", "click", () => void refreshDiagnostics());
on("diagnostics-copy", "click", () => void copyDiagnostics());
document.addEventListener("workbench:events", invalidateDiagnosticsReport);
document.addEventListener("workbench:workspace", invalidateDiagnosticsReport);

let worktreeView;
function showWorktrees(event) {
  const repo = activeWorkspace?.project?.repository;
  if (!repo || byId("worktrees").open) return;
  const view = { repo, workspace: workspaceId, generation: workspaceGeneration };
  worktreeView = view;
  byId("worktree-form").reset();
  byId("worktree-root").textContent = repo;
  byId("worktree-status").textContent = "";
  if (byId("workspace-menu").open) swapDialog("workspace-menu", "worktrees");
  else showDialog("worktrees", event.currentTarget);
  void listWorktrees(view);
}
on("open-worktrees", "click", showWorktrees);
on("quick-worktrees", "click", showWorktrees);
function isCurrentWorktrees(view) {
  return view === worktreeView && byId("worktrees").open && view.workspace === workspaceId &&
    view.generation === workspaceGeneration && activeWorkspace?.project?.repository === view.repo;
}
async function listWorktrees(view) {
  if (!isCurrentWorktrees(view)) return;
  const target = byId("worktree-list");
  const hadFocus = target.contains(document.activeElement);
  const pending = element("p", "Discovering worktrees…");
  pending.setAttribute("role", "status");
  pending.tabIndex = -1;
  view.listRequest = pending;
  const connection = captureConnection();
  const isCurrent = () => isCurrentWorktrees(view) && view.listRequest === pending;
  target.replaceChildren(pending);
  if (hadFocus) pending.focus();
  const finish = (nodes, next) => {
    const restoreFocus = document.activeElement === pending;
    target.replaceChildren(...nodes);
    if (restoreFocus) next.focus();
  };
  try {
    const reply = await execute("worktree.list", { repo_dir: view.repo }, { includeEpoch: true });
    if (!isCurrent()) return;
    const result = rpc(reply.value, "Worktrees");
    if (!observeConnectionEpoch(connection, reply.epoch) || !isCurrent()) return;
    const controls = result.map(({ branch, path, is_primary: primary, head }) => {
      const label = (branch ?? ("Detached HEAD · " + head.slice(0, 8))) + (primary ? " · Primary checkout" : "") + " · " + path;
      const control = button(null, (event) => void inDialog("worktrees", "worktree-status", event.currentTarget, async () => {
        if (!isCurrent()) throw new Error("The workspace changed. Reopen Worktrees to continue.");
        const openingConnection = captureConnection();
        const reply = await execute("workspace.list", {}, { includeEpoch: true });
        const entries = rpc(reply.value, "Workspaces");
        if (!observeConnectionEpoch(openingConnection, reply.epoch) || !isCurrent()) {
          throw new Error("The checkout list changed. Select a current checkout.");
        }
        const workspace = entries.find(({ root_dir: root }) => root === path) ?? await features.setup.createManual(branch ?? head.slice(0, 8), path);
        if (!isCurrent()) throw new Error("The checkout list changed. Select a current checkout.");
        byId("worktrees").close();
        await chooseWorkspace(workspace.id);
      }, "Opening checkout…"), "workspace.create_manual", "chevron-right");
      control.append(element("span", label));
      control.title = label;
      return control;
    });
    if (controls.length) finish(controls, controls[0]);
    else {
      const empty = element("p", "No worktrees found.");
      empty.tabIndex = -1;
      finish([empty], empty);
    }
  } catch (error) {
    if (isCurrent()) {
      const status = element("p", error.message);
      status.setAttribute("role", "status");
      const retry = button("Retry loading checkouts", () => void listWorktrees(view), "worktree.list", "refresh");
      finish([status, retry], retry);
    }
  }
}

function refreshWorktreesAfterReconnect() {
  if (!byId("worktrees").open) return;
  if (worktreeView && isCurrentWorktrees(worktreeView)) void listWorktrees(worktreeView);
  else byId("worktree-list").replaceChildren();
}

on("worktree-form", "submit", (event) => {
  event.preventDefault();
  const branch = byId("branch").value.trim();
  const intent = new FormData(event.currentTarget).get("branch-intent");
  const view = worktreeView;
  void inDialog("worktrees", "worktree-status", event.submitter, async () => {
    if (!view || !isCurrentWorktrees(view)) throw new Error("The workspace changed. Reopen Worktrees to continue.");
    const connection = captureConnection();
    const reply = await execute("worktree.create", {
      repo_dir: view.repo, branch, intent, options: features.setup.provisionOptions(),
    }, { includeEpoch: true });
    if (!isCurrentWorktrees(view) || !observeConnectionEpoch(connection, reply.epoch)) {
      throw new Error("The worktree view changed. Refresh the workspace to see whether it was created.");
    }
    const result = reply.value;
    byId("worktrees").close();
    await chooseWorkspace(result.workspace_id);
    features.setup.reportProvision(result, "Worktree opened.");
  }, "Creating worktree…");
});

let closingWorkspace;
function composeTeardownAvailable(workspace) {
  return workspace.compose_teardown_available ?? Boolean(workspace.compose_project_name);
}
function updateComposeCloseOption(workspace) {
  const available = composeTeardownAvailable(workspace);
  byId("compose-option").hidden = !available;
  byId("compose-close-unavailable").hidden = available;
  const checkbox = byId("compose-down");
  checkbox.disabled = !available;
  if (!available) checkbox.checked = false;
}
function renderWorkspaceCloseTarget(workspace) {
  const name = byId("close-workspace-name");
  const label = workspaceRailLabel(workspace);
  if (name.textContent !== label) name.textContent = label;
  const branch = byId("close-workspace-branch");
  const branchName = workspace.git_branch ?? "";
  if (branch.textContent !== branchName) branch.textContent = branchName;
  branch.hidden = !branchName;
}
function confirmWorkspaceClose(workspace, origin) {
  if (!workspace) return;
  closingWorkspace = workspace;
  renderWorkspaceCloseTarget(workspace);
  byId("workspace-close-status").textContent = "";
  byId("workspace-close-form").reset();
  updateComposeCloseOption(closingWorkspace);
  byId("remove-worktree-option").hidden = !closingWorkspace.git_status?.is_worktree;
  updateForceOption();
  if (byId("workspace-menu").open) swapDialog("workspace-menu", "workspace-close-dialog");
  else showDialog("workspace-close-dialog", origin);
}
on("close-workspace", "click", (event) => confirmWorkspaceClose(activeWorkspace, event.currentTarget));
function updateWorkspaceCloseReview(detail) {
  const dialog = byId("workspace-close-dialog");
  if (!dialog.open || !closingWorkspace) return;
  if (!detail) {
    if (!dialog.dataset.busy) {
      dialog.close();
      announce("This workspace is no longer available.", true);
    }
    return;
  }
  if (detail.id !== closingWorkspace.id) return;
  const focused = document.activeElement;
  const previous = closingWorkspace;
  closingWorkspace = detail;
  renderWorkspaceCloseTarget(detail);
  updateComposeCloseOption(detail);
  const isWorktree = Boolean(detail.git_status?.is_worktree);
  byId("remove-worktree-option").hidden = !isWorktree;
  if (!isWorktree) byId("remove-worktree").checked = false;
  if (Boolean(previous.git_status?.is_worktree) !== isWorktree ||
      Boolean(previous.git_status?.dirty) !== Boolean(detail.git_status?.dirty) ||
      previous.git_branch !== detail.git_branch) updateForceOption();
  if (dialog.contains(focused) && !focused.getClientRects().length) dialog.querySelector("[data-close]").focus();
}
document.addEventListener("workbench:workspace", ({ detail }) => {
  if (detail) updateWorkspaceCloseReview(detail);
});
function updateForceOption() {
  const dirty = Boolean(closingWorkspace?.git_status?.dirty);
  byId("close-workspace-dirty").hidden = !dirty;
  byId("workspace-close-dialog").setAttribute("aria-describedby",
    dirty ? "close-workspace-target close-workspace-dirty" : "close-workspace-target");
  byId("force-worktree").checked = false;
  byId("force-worktree-option").hidden = !(byId("remove-worktree").checked && dirty);
}
on("remove-worktree", "change", updateForceOption);
on("workspace-close-form", "submit", (event) => {
  event.preventDefault();
  const target = closingWorkspace;
  void inDialog("workspace-close-dialog", "workspace-close-status", event.submitter, async () => {
    if (!target || !workspaceInRail(target.id)) throw new Error("This workspace is no longer available.");
    if (!byId("force-worktree-option").hidden && !byId("force-worktree").checked) {
      throw new Error("Confirm removal of the worktree with local changes before closing.");
    }
    const cleanups = {
      compose_down: composeTeardownAvailable(activeWorkspace?.id === target.id ? activeWorkspace : target) &&
        !byId("compose-option").hidden && byId("compose-down").checked,
      remove_worktree: byId("remove-worktree").checked,
      force_remove_worktree: !byId("force-worktree-option").hidden && byId("force-worktree").checked,
    };
    const options = byId("workspace-close-options");
    options.disabled = true;
    try {
      await execute("workspace.close", { workspace_id: target.id, ...cleanups });
    } catch (error) {
      if (!cleanups.remove_worktree || cleanups.force_remove_worktree) throw error;
      try {
        const reviewed = rpc(await execute("workspace.state", { workspace_id: target.id }), "WorkspaceResolved");
        updateWorkspaceCloseReview(reviewed);
      } catch { throw error; }
      if (!closingWorkspace.git_status?.dirty) throw error;
      updateForceOption();
      throw new Error("Confirm removal of the worktree with local changes before closing.");
    } finally {
      options.disabled = false;
    }
    byId("workspace-close-dialog").close();
    await refreshWorkspace(true);
    announce("Workspace closed.");
  }, "Closing workspace…");
});

let paneRequest;
function openPaneForm(replace = false, reviewedPane = null, from, { agentOnly = false, opener } = {}) {
  if (!activeWorkspace) return;
  const oldPane = replace ? paneSummary(reviewedPane) : null;
  if (replace && (reviewedPane !== paneId || oldPane?.role !== "agent")) {
    byId("terminal-menu").close();
    announce("The terminal selection changed. Reopen terminal actions.", true);
    return;
  }
  const assignments = new Map();
  paneRequest = { workspace: activeWorkspace.id, generation: workspaceGeneration, oldPane: oldPane?.id, replace, agentOnly, assignments };
  byId("pane-dialog-heading").textContent = replace ? "Replace agent" : agentOnly ? "Add agent" : "Add terminal";
  byId("pane-form").reset();
  byId("pane-advanced").hidden = replace;
  byId("pane-form").dataset.agentAction = replace ? "terminal.replace_agent" : "terminal.spawn";
  byId("pane-status").textContent = "";
  const presets = byId("pane-preset");
  for (const option of [...presets.options]) {
    if (option.value.startsWith("saved:")) option.remove();
  }
  for (const assignment of activeWorkspace.setup ?? []) {
    if ((replace || agentOnly) && assignment.role !== "agent") continue;
    const value = "saved:" + assignment.id;
    assignments.set(value, structuredClone(assignment));
    presets.add(new Option(assignment.name + " · Saved", value));
  }
  if (agentOnly) {
    byId("pane-role").value = "agent";
    const preferred = features.settings.readBrowserPreference("default-agent", "shell");
    if (["shell", "codex", "claude", "agy"].includes(preferred)) presets.value = preferred;
  } else if (!replace && paneSummary()) byId("pane-role").value = paneSummary().role;
  if (replace && ["shell", "codex", "claude", "agy"].includes(oldPane?.launch_preset)) presets.value = oldPane.launch_preset;
  updatePaneForm();
  if (replace) swapDialog("terminal-menu", "pane-dialog");
  else if (from) swapDialog(from, "pane-dialog");
  else showDialog("pane-dialog", opener);
}
function updatePaneForm() {
  const preset = byId("pane-preset").value;
  byId("pane-custom").hidden = preset !== "custom";
  byId("pane-command").required = preset === "custom";
  const saved = paneRequest?.assignments.get(preset);
  if (saved) byId("pane-role").value = saved.role;
  byId("pane-role").disabled = paneRequest?.replace || paneRequest?.agentOnly || Boolean(saved);
}
on("add-terminal", "click", () => openPaneForm());
for (const id of ["terminal-add-agent", "board-start-agent"]) {
  on(id, "click", (event) => openPaneForm(false, null, null, { agentOnly: true, opener: event.currentTarget }));
}
document.addEventListener("workbench:board-open-agent", ({ detail: opener }) => {
  if (opener instanceof HTMLButtonElement && opener.closest("#agent-board") && opener.getClientRects().length) {
    openPaneForm(false, null, null, { agentOnly: true, opener });
  }
});
on("replace-agent", "click", () => openPaneForm(true, terminalMenuIsCurrent() ? menuPane : null));
on("pane-preset", "change", updatePaneForm);
function launchCommand(preset, reviewed) {
  if (preset === "shell") return null;
  if (preset === "custom") return [byId("pane-command").value.trim(), ...argumentLines(byId("pane-arguments").value)];
  if (preset.startsWith("saved:")) {
    const current = activeWorkspace.setup?.find(({ id }) => id === reviewed?.id);
    if (!features.setup.matchesSavedAssignment(current, reviewed)) {
      throw new Error("This saved assignment changed. Reopen the terminal dialog.");
    }
    if (reviewed.role === "agent" && /^manifest-agent-*$/.test(reviewed.id) &&
        reviewed.argv.length === 1 && reviewed.argv[0].toLowerCase() === "shell") return null;
    return reviewed.argv;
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
    if (!saved || saved.workspace !== workspaceId || saved.generation !== workspaceGeneration || (saved.replace && saved.oldPane !== paneId)) {
      throw new Error("The terminal selection changed. Reopen the dialog to continue.");
    }
    const preset = byId("pane-preset").value;
    const assignment = saved.assignments.get(preset);
    const command = launchCommand(preset, assignment);
    const target = { workspace_id: saved.workspace, ...terminalSize() };
    const fields = { ...target, command };
    if (saved.replace) fields.old_pane_id = saved.oldPane ?? null;
    else Object.assign(fields, {
      role: saved.agentOnly ? "agent" : byId("pane-role").value,
      shell: byId("pane-shell").value.trim() || null,
      env: parseEnvironment(byId("pane-env").value),
    });
    const plainSavedLaunch = assignment && !saved.replace && !fields.shell && !Object.keys(fields.env).length;
    const action = plainSavedLaunch ? (assignment.role === "runner" ? "setup.launch_runner" : "setup.launch_assignment")
      : saved.replace ? "terminal.replace_agent" : "terminal.spawn";
    const { paneSelection } = terminal;
    const pane = await actionRpc(action, plainSavedLaunch ? { ...target, expected: assignment } : fields, "PaneSpawned");
    byId("pane-dialog").close();
    await refreshWorkspace(true);
    if (workspaceId === saved.workspace && workspaceGeneration === saved.generation && terminal.paneSelection === paneSelection && paneSummary(pane.id)) {
      setPane(pane.id);
    }
    announce(saved.replace ? "Agent replaced." : "Terminal started.");
  });
});

let menuPane;
let menuNavigation;
let menuSelection;
let terminalMenuOpening = 0;
function terminalMenuIsCurrent() {
  return byId("terminal-menu").open && paneId === menuPane && menuNavigation?.() && Boolean(paneSummary());
}

function rejectStaleTerminalMenu() {
  if (terminalMenuIsCurrent()) return false;
  byId("terminal-menu").close();
  announce("The terminal selection changed. Open Terminal actions again.", true);
  return true;
}

const terminalMenuChoices = byId("terminal-menu").querySelector(".button-list");
const terminalMenuTools = [...terminalMenuChoices.querySelectorAll("[data-terminal-tool]")];
const terminalMenuRowSelector = "button:not([hidden], :disabled)";
terminalMenuChoices.addEventListener("keydown", (event) => navigateChoiceRows(event, terminalMenuRowSelector));
for (const row of terminalMenuTools) {
  row.addEventListener("click", () => {
    if (rejectStaleTerminalMenu()) return;
    const tool = byId(row.dataset.terminalTool);
    if (tool.hidden || tool.disabled) return;
    byId("terminal-menu").close();
    tool.click();
  });
}

function showTerminalMenu() {
  const pane = paneSummary();
  if (!pane || byId("terminal-menu").open) return;
  terminalMenuOpening++;
  menuPane = pane.id;
  menuNavigation = captureTerminalNavigation(workspaceId);
  const text = selectedTerminalText(screen);
  menuSelection = text === null ? null : { text, isCurrent: menuNavigation };
  byId("copy-selection").disabled = !menuSelection;
  const exited = typeof pane.status !== "string";
  byId("interrupt").disabled = exited;
  byId("paste-clipboard").disabled = exited;
  byId("replace-agent").hidden = pane.role !== "agent";
  byId("show-failure").hidden = pane.role !== "runner";
  byId("terminal-input-form").hidden = exited;
  byId("terminal-input-status").textContent = "";
  for (const row of terminalMenuTools) {
    const tool = byId(row.dataset.terminalTool);
    row.hidden = tool.hidden || tool.disabled;
  }
  showDialog("terminal-menu");
  terminalMenuChoices.querySelector(terminalMenuRowSelector)?.focus();
}
on("terminal-tools", "click", showTerminalMenu);
on("interrupt", "click", () => {
  if (rejectStaleTerminalMenu()) return;
  byId("terminal-menu").close();
  if (typeof paneSummary()?.status === "string") terminalInput.interrupt(menuPane);
});
on("copy-selection", "click", () => {
  if (menuSelection?.isCurrent()) void terminalInput.copy(menuSelection.text);
  byId("terminal-menu").close();
});
on("paste-clipboard", "click", async () => {
  if (rejectStaleTerminalMenu()) return;
  const isCurrent = menuNavigation;
  byId("terminal-menu").close();
  try {
    const text = await features.clipboard.localClipboardRead();
    if (isCurrent() && !capture.readOnly) terminalInput.paste(text);
    else announce("The selected terminal changed or is unavailable. Open Terminal actions to paste again.", true);
  } catch {
    if (isCurrent()) announce("Clipboard access was denied. Paste directly into the terminal using your browser’s paste command.", true);
  }
});
on("terminal-input-form", "submit", (event) => {
  event.preventDefault();
  const target = menuPane;
  const generation = terminal.generation;
  const opening = terminalMenuOpening;
  const stillNavigating = menuNavigation;
  const isCurrent = () => target === paneId && generation === terminal.generation && stillNavigating?.();
  void inDialog("terminal-menu", "terminal-input-status", event.submitter, async () => {
    if (!isCurrent()) throw new Error("The terminal selection changed. Reopen Terminal actions to continue.");
    const draft = byId("terminal-input");
    const submitted = draft.value;
    await terminalInput.submit(submitted, target, isCurrent);
    if (!isCurrent()) return;
    followLiveForInput();
    void pollTerminal();
    if (opening !== terminalMenuOpening) return;
    if (draft.value === submitted) {
      draft.value = "";
      byId("terminal-menu").close();
    } else if (byId("terminal-menu").open) {
      byId("terminal-input-status").textContent = "Text sent. Your newer draft is ready to send.";
    }
  });
});

function terminalExitLabel(pane) {
  if (!pane || typeof pane.status === "string") return "";
  const code = pane.status?.exited?.code;
  return code == null ? "Exited" : "Exited " + code;
}

let closingPane;
function renderTerminalCloseTarget(pane, fallbackName) {
  const name = labeledPanes(activeWorkspace?.panes ?? []).find(([candidate]) => candidate.id === pane?.id)?.[1] ??
    fallbackName;
  const exited = terminalExitLabel(pane);
  const summary = byId("close-pane-summary");
  const notice = exited ? "This terminal has already exited." : "The daemon will stop this terminal’s process.";
  if (summary.textContent !== notice) summary.textContent = notice;
  const target = byId("close-pane-target");
  const label = name ? [exited, name].filter(Boolean).join(" · ") : "";
  if (target.textContent !== label) target.textContent = label;
}

function askCloseTerminal(target = paneId, from, name, origin) {
  const pane = paneSummary(target);
  if (!target || (origin && !pane) || (from && typeof pane?.status !== "string")) {
    if (from) announce("This terminal is no longer running.", true);
    return;
  }
  closingPane = { id: target, workspace: workspaceId, generation: workspaceGeneration, running: Boolean(from), inline: Boolean(origin) };
  renderTerminalCloseTarget(pane, name);
  byId("close-pane-status").textContent = "";
  if (from) swapDialog(from, "confirm-close");
  else if (byId("terminal-menu").open) swapDialog("terminal-menu", "confirm-close");
  else showDialog("confirm-close", origin);
}
document.addEventListener("workbench:workspace", ({ detail }) => {
  if (!byId("confirm-close").open || !closingPane || closingPane.workspace !== detail?.id ||
      closingPane.generation !== workspaceGeneration) return;
  const pane = paneSummary(closingPane.id);
  if (pane) renderTerminalCloseTarget(pane);
});
on("close-pane", "click", () => {
  if (!rejectStaleTerminalMenu()) askCloseTerminal();
});
on("confirm-close", "keydown", (event) => {
  if (event.isComposing || event.altKey || event.ctrlKey || event.metaKey ||
      !event.target.matches(".dialog-actions button") || !["ArrowLeft", "ArrowRight"].includes(event.key)) return;
  const target = event.key === "ArrowLeft" ? event.currentTarget.querySelector("[data-close]") : byId("submit-close");
  if (target.disabled) return;
  event.preventDefault();
  target.focus();
});
on("submit-close", "click", (event) => {
  const target = closingPane;
  void inDialog("confirm-close", "close-pane-status", event.currentTarget, async () => {
    const pane = target.workspace === workspaceId && target.generation === workspaceGeneration
      ? paneSummary(target.id) : null;
    if (target.running && typeof pane?.status !== "string") {
      throw new Error("The selected terminal changed. Open Launch again.");
    }
    if (!pane) throw new Error("This terminal is no longer available.");
    await execute("terminal.close", { pane_id: target.id });
    if (target.inline) await refreshWorkspace(true);
    byId("confirm-close").close();
    if (!target.inline) await refreshWorkspace(true);
    announce("Terminal closed.");
  }, "Closing terminal…");
});

let failureView;
function currentFailure(view) {
  return view && failureView === view && byId("failure-dialog").open &&
    paneId === view.runner && view.stillNavigating();
}

function renderFailureAvailability() {
  const dialog = byId("failure-dialog");
  if (!dialog.open) return;
  const select = byId("failure-agent");
  const forward = byId("forward-failure");
  const available = currentFailure(failureView) && failureView.ready;
  const busy = Boolean(dialog.dataset.busy);
  const hasChoices = Array.from(select.options).some((option) => !option.disabled);
  const notice = byId("failure-recipient-status");
  const message = available && !hasChoices ? "Start an Agent to forward this failure." : "";
  if (notice.textContent !== message) notice.textContent = message;
  const focused = document.activeElement;
  select.disabled = !available || !hasChoices || busy;
  forward.disabled = select.disabled || !select.value;
  if ((focused === forward && forward.disabled) || (focused === select && select.disabled)) {
    (select.disabled ? dialog.querySelector("[data-close]") : select).focus({ preventScroll: true });
  }
}

function updateFailureAgents(workspace, initial = false) {
  const agents = features.coordination.eligibleAgentPanes(workspace);
  features.coordination.updateAgentPicker("failure-agent", features.coordination.paneOptions(agents));
  if (initial && agents.length === 1) byId("failure-agent").value = agents[0].id;
  renderFailureAvailability();
}
async function inspectWorkspaceFailure(workspace, runner, from) {
  if (from) {
    if (workspace !== workspaceId || paneSummary(runner)?.role !== "runner" || !paneSummary(runner)?.has_failure_trace) {
      announce("This Runner failure is no longer available.", true);
      return;
    }
    showTerminalSurface();
    setPane(runner);
    await showFailure(from);
    return;
  }
  showTerminalSurface();
  const refresh = chooseWorkspace(workspace);
  const generation = workspaceGeneration;
  const { paneSelection } = terminal;
  const boardIsCurrent = features.board.captureBoardVisit();
  await refresh;
  if (generation !== workspaceGeneration || paneSelection !== terminal.paneSelection ||
      !boardIsCurrent() || dialogs.some((dialog) => dialog.open)) return;
  if (activeWorkspace?.id !== workspace || workspaceRunner(activeWorkspace)[0] !== runner) {
    announce("This Runner failure is no longer available.", true);
    return;
  }
  setPane(runner);
  await showFailure();
}
async function showFailure(from) {
  const dialog = byId("failure-dialog");
  if (dialog.open || !paneId || paneSummary()?.role !== "runner") return;
  const target = paneId;
  const view = { runner: target, workspace: workspaceId, stillNavigating: captureTerminalNavigation(workspaceId), ready: false };
  failureView = view;
  byId("failure-status").textContent = "Loading failure trace…";
  byId("failure-forward-status").textContent = "";
  byId("failure-metadata").hidden = true;
  byId("failure-output-section").hidden = true;
  byId("failure-diff-section").hidden = true;
  features.coordination.resetAgentPicker("failure-agent");
  features.coordination.fillSelect(byId("failure-agent"), []);
  if (from) swapDialog(from, "failure-dialog");
  else if (byId("terminal-menu").open) swapDialog("terminal-menu", "failure-dialog");
  else showDialog("failure-dialog");
  if (getComputedStyle(dialog).overflowY === "auto") {
    byId("failure-heading").focus({ preventScroll: true });
    dialog.scrollTop = 0;
  }
  renderFailureAvailability();
  try {
    const trace = rpc(await execute("terminal.failure_trace", { pane_id: target }), "FailureTrace");
    if (!currentFailure(view)) return;
    if (!trace) {
      byId("failure-status").textContent = "There is no recorded failure in this runner.";
      return;
    }
    const metadata = byId("failure-metadata");
    const entries = [
      ["Exit status", trace.exit_code], ["Command", trace.command],
      ["Working directory", trace.cwd], ["Branch", trace.git_branch],
    ].filter(([, value]) => value != null && value !== "");
    metadata.replaceChildren(...entries.flatMap(([label, value]) => [element("dt", label), element("dd", String(value))]));
    metadata.hidden = false;
    for (const [id, value] of [["failure-output", trace.output], ["failure-diff", trace.git_diff_stat]]) {
      byId(id).textContent = value ?? "";
      byId(id + "-section").hidden = !value;
    }
    view.ready = true;
    updateFailureAgents(activeWorkspace, true);
    byId("failure-status").textContent = "";
  } catch (error) {
    if (currentFailure(view)) byId("failure-status").textContent = error.message;
  }
}
on("show-failure", "click", () => {
  if (!rejectStaleTerminalMenu()) void showFailure();
});
on("failure-agent", "change", renderFailureAvailability);
for (const id of ["failure-dialog", "widget-result-dialog"]) {
  on(id, "keydown", (event) => {
    const { key, target } = event;
    if (event.defaultPrevented || event.isComposing || event.altKey || event.ctrlKey ||
        event.metaKey || event.shiftKey || !target.matches("button, #failure-heading") ||
        !["ArrowUp", "ArrowDown", "Home", "End", "PageUp", "PageDown"].includes(key)) return;
    const dialog = event.currentTarget;
    const body = dialog.querySelector(".tool-output-content");
    const viewport = getComputedStyle(body).overflowY === "auto" ? body : dialog;
    if (viewport.scrollHeight <= viewport.clientHeight) return;
    event.preventDefault();
    scrollViewportWithKey(viewport, key, 22);
  });
}
document.addEventListener("workbench:workspace", ({ detail }) => {
  if (currentFailure(failureView) && failureView.ready) updateFailureAgents(detail);
  else renderFailureAvailability();
});
on("failure-form", "submit", (event) => {
  event.preventDefault();
  const view = failureView;
  const agent = byId("failure-agent").value;
  if (!currentFailure(view) || !view.ready || !agent || byId("forward-failure").disabled) return;
  void inDialog("failure-dialog", "failure-forward-status", null, async () => {
    renderFailureAvailability();
    const workspace = await actionRpc("workspace.state", { workspace_id: view.workspace }, "WorkspaceResolved");
    if (!currentFailure(view) || workspace.id !== view.workspace) return;
    updateFailureAgents(workspace);
    if (!workspace.panes.some(({ id, role }) => id === view.runner && role === "runner")) {
      view.ready = false;
      throw new Error("The Runner is no longer available.");
    }
    if (byId("failure-agent").value !== agent || !features.coordination.eligibleAgentPanes(workspace).some(({ id }) => id === agent)) {
      throw new Error("Select an available Agent terminal.");
    }
    await execute("terminal.forward_failure", { runner_pane_id: view.runner, agent_pane_id: agent });
    if (!currentFailure(view)) return;
    byId("failure-dialog").close();
    if (features.coordination.eligibleAgentPanes().some(({ id }) => id === agent)) setPane(agent);
    announce("Failure forwarded to the agent.");
  }).finally(renderFailureAvailability);
});

const imagePeek = byId("image-peek");
const imageTabId = "image-preview";
const imageTargetChanged = "The terminal changed before the image opened.";
let imageRequest = 0;
let imageTab = null;
let imageTabSelected = false;

function currentTerminalTab() {
  return imageTabSelected ? imageTabId : paneId;
}

function selectTerminalTab(id) {
  if (id === imageTabId) {
    terminal.paneSelection++;
    imageRequest++;
    selectImageTab(true);
  } else setPane(id);
}

function selectImageTab(selected) {
  if (selected && !imageTab) return;
  if (selected && !byId("search-form").hidden) toggleSearch(false, false);
  imageTabSelected = selected;
  imagePeek.hidden = !selected;
  renderTerminalTabs(activeWorkspace);
}

function imagePreviewTarget(isCurrent) {
  const workspace = workspaceId;
  const generation = terminal.generation;
  const request = ++imageRequest;
  return { workspace, request, isCurrent: () => request === imageRequest && workspace === workspaceId
    && generation === terminal.generation && (!isCurrent || isCurrent()) };
}

async function readImagePreview(target, path) {
  if (!target?.isCurrent()) throw new Error(imageTargetChanged);
  const image = rpc(await execute("terminal.preview_image", {
    workspace_id: target.workspace, path,
  }), "ImagePreview");
  if (!target.isCurrent()) throw new Error(imageTargetChanged);
  return image;
}

function showImagePreview(image, origin) {
  const canvas = byId("image-preview");
  canvas.width = image.width;
  canvas.height = image.height;
  canvas.style.setProperty("--image-preview-width", image.width * 2 + "px");
  canvas.getContext("2d").putImageData(new ImageData(Uint8ClampedArray.from(image.rgba), image.width, image.height), 0, 0);
  const name = origin.path.split("/").at(-1);
  imageTab = { ...origin, workspace: workspaceId, name };
  selectImageTab(true);
  byId("close-image-peek")?.focus({ preventScroll: true });
}

document.addEventListener("click", async (event) => {
  const link = event.target instanceof Element && event.target.closest("a[data-preview-image]");
  if (!link || event.defaultPrevented) return;
  event.preventDefault();
  const targetPane = link.closest(".split-pane")?.dataset.pane ?? paneId;
  if (!targetPane || !paneSummary(targetPane)) return;
  const { previewImage: path, column } = link.dataset;
  const origin = { path, column, pane: targetPane, row: link.closest(".terminal-row")?.dataset.row };
  if (targetPane !== paneId) setPane(targetPane);
  else terminal.paneSelection++;
  const target = imagePreviewTarget(captureTerminalNavigation(workspaceId));
  try {
    showImagePreview(await readImagePreview(target, path), origin);
  } catch (error) {
    if (target.isCurrent()) announce(error.message, true);
  }
});

function closeImagePeek() {
  const origin = imageTab;
  const wasSelected = imageTabSelected;
  imageTab = null;
  imageRequest++;
  selectImageTab(false);
  if (!wasSelected) {
    byId("terminals").querySelector('[aria-current="true"]')?.focus({ preventScroll: true });
    return;
  }
  const link = origin?.pane === paneId && [...screen.querySelectorAll("a[data-preview-image]")].find((candidate) =>
    candidate.dataset.previewImage === origin.path && candidate.dataset.column === origin.column
    && candidate.closest(".terminal-row")?.dataset.row === origin.row);
  if (link) link.focus({ preventScroll: true });
  else focusTerminalCapture();
}
on("terminal-area", "keydown", (event) => {
  if (event.key !== "Escape" || !imageTabSelected) return;
  event.preventDefault();
  event.stopPropagation();
  closeImagePeek();
});

function setUtilityAction(control, icon, label) {
  if (control.dataset.icon === icon) return;
  control.dataset.icon = icon;
  byId(control.getAttribute("aria-labelledby")).textContent = label;
}

for (const control of document.querySelectorAll(".icon-control")) {
  const resetTooltip = () => {
    if (!control.matches(":hover, :focus-within")) delete control.dataset.tooltipDismissed;
  };
  control.addEventListener("pointerleave", resetTooltip);
  control.addEventListener("focusout", resetTooltip);
}
document.addEventListener("keydown", (event) => {
  if (event.key !== "Escape") return;
  for (const control of document.querySelectorAll(".icon-control:is(:hover, :focus-within)")) {
    control.dataset.tooltipDismissed = "";
  }
}, { capture: true });

function setTheme(theme) {
  const value = theme === "system" ? (matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark") :
    theme === "light" ? "light" : "dark";
  document.documentElement.dataset.theme = value;
  byId("diagnostics-theme").textContent = "Theme · daedalus-" + value;
  if (value === "light") setUtilityAction(byId("theme"), "moon", "Switch to dark theme");
  else setUtilityAction(byId("theme"), "sun", "Switch to light theme");
  terminalPalettes[value].forEach((color, index) => document.documentElement.style.setProperty("--ansi-" + index, color));
  storageSet(localStorage, "daedalus.theme", theme);
}
setTheme(storageGet(localStorage, "daedalus.theme") || "system");
matchMedia("(prefers-color-scheme: light)").addEventListener("change", () => {
  if (storageGet(localStorage, "daedalus.theme") === "system") setTheme("system");
});
const toggleTheme = () => setTheme(document.documentElement.dataset.theme === "light" ? "dark" : "light");
on("theme", "click", toggleTheme);
on("diagnostics-theme", "click", () => {
  toggleTheme();
  features.settings.syncBrowserPreferences();
});

async function refreshAll(forcePersistence = false) {
  const eventRead = refreshEvents().then((page) => {
    void refreshPersistence(page.cursor.epoch, forcePersistence);
    return page;
  });
  const [events] = await Promise.allSettled([eventRead, refreshWorkspace(true)]);
  if (events.status === "fulfilled" && events.value.gap) {
    terminal.grid = null;
    resetHistory();
  }
  void pollTerminal();
}
on("refresh", "click", () => void refreshAll(true));
on("empty-retry", "click", () => void refreshAll(true));
on("empty-create-workspace", "click", () => void features.setup.askWorkspace());

const commands = byId("commands");
const commandQuery = byId("command-query");
const commandResults = byId("command-results");
const commandIcons = {
  "workspace.create_manual": "folder",
  "workspace.state": "refresh",
  "settings.get": "settings",
  "session.inspect": "activity",
  "sharing.repo_status": "sharing",
  "agent.board": "board",
  "workspace.activity": "history",
  "workspace.run_manifest_action": "launch",
  "setup.launch_runner": "launch",
  "setup.launch_assignment": "launch",
  "terminal.spawn": "launch",
  "terminal.send_bytes": "focus",
  "terminal.failure_trace": "warning",
  "terminal.search": "search",
  "terminal.close": "close",
};
function renderCommands() {
  const query = commandQuery.value.trim().toLowerCase();
  const terminalView = !byId("terminals-view").hidden;
  const entries = [
    ["New workspace", features.setup.askWorkspace, true, "workspace.create_manual"],
    ["Refresh workspace", refreshAll, true, "workspace.state"],
    [byId("theme-tooltip").textContent, toggleTheme, true, null, "change theme", byId("theme").dataset.icon],
    ["Diagnostics", showDiagnostics, true, "session.inspect"],
    ["Workspace settings", () => byId("open-settings").click(), true, "settings.get"],
    ["Sharing", () => byId("open-sharing").click(), true, "sharing.repo_status"],
    ["Agent Board", () => byId("open-board").click(), Boolean(activeWorkspace), "agent.board"],
    ["Terminals", () => byId("back-to-terminals").click(), !terminalView, null],
    ["Activity", () => byId("open-activity").click(), Boolean(activeWorkspace), "workspace.activity"],
    ["Workspace actions", () => byId("workspace-actions").click(), Boolean(activeWorkspace), null, "", "launch"],
    ["Launch or stop sessions", () => openWorkspaceSessions(workspaceMenuScope()), Boolean(activeWorkspace), null, "", "split"],
    ["Run saved tests", runSavedTests, currentSavedRunners().length > 0, "setup.launch_runner", "run tests saved runners"],
    ["Project actions", () => openProjectActions(workspaceMenuScope()), Boolean(activeWorkspace?.manifest?.actions?.length), null, "", "launch"],
    ["Add terminal", () => openPaneForm(), Boolean(activeWorkspace), "terminal.spawn"],
    ["Focus terminal", focusTerminalCapture, terminalView && Boolean(paneId), "terminal.send_bytes"],
    ["Search terminal", () => toggleSearch(true), terminalView && Boolean(paneId), "terminal.search", "find terminal text"],
    ["Show image preview", () => {
      selectTerminalTab(imageTabId);
      byId("terminals").querySelector('[aria-current="true"]')?.focus({ preventScroll: true });
    }, terminalView && imageTab != null, null, "", "image"],
    ["Terminal actions", showTerminalMenu, terminalView && Boolean(paneId), null, "", "terminal-actions"],
    ["Close terminal", askCloseTerminal, terminalView && Boolean(paneId), "terminal.close"],
    ["Inspect runner failure", showFailure, terminalView && paneSummary()?.role === "runner", "terminal.failure_trace"],
  ];
  const matches = entries.filter(([label, , available, , keywords = ""]) =>
    available && `${label} ${keywords}`.toLowerCase().includes(query));
  commandResults.replaceChildren(...(matches.length
    ? matches.map(([label, run, , action, , icon = commandIcons[action]]) =>
      button(label, () => { commands.close(); void run(); }, action, icon))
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
  if (event.isComposing) return;
  if (event.key === "Escape") {
    event.preventDefault();
    commands.close();
    return;
  }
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
  if (event.isComposing) return;
  if (event.key.toLowerCase() === "k" && (event.ctrlKey || event.metaKey) && !event.altKey &&
      (event.target !== capture || event.metaKey || event.shiftKey)) {
    event.preventDefault();
    if (!event.repeat) toggleCommands();
  }
});
function startWorkbench(services) {
  features = services;
  window.addEventListener("focus", refreshVisitedAgentTab);
  capture.addEventListener("focus", refreshVisitedAgentTab);
  document.addEventListener("close", refreshVisitedAgentTab, true);
  document.addEventListener("visibilitychange", () => {
    refreshVisitedAgentTab();
    if (!document.hidden) void refreshAll();
  });
  setInterval(() => { if (!document.hidden) void refreshAll(); }, 1250);
  setInterval(() => { void pollTerminal(); }, 220);
  void refreshAll();
}

export {
  activeWorkspace, announce, captureTerminalHistoryRequest, captureTerminalNavigation, chooseWorkspace,
  currentTerminalGrid, dialogOrigins, dialogs, errorLabels, eventCursor, focusTerminalCapture, inDialog,
  invalidateTerminalNavigation, labeledPanes, originLabels, paneId, paneRequest, paneSessionName, paneSummary,
  parseEnvironment, reconcileWorkspace, refreshDiagnostics, refreshEvents,
  refreshWorkspace, refreshWorktreesAfterReconnect, revealTerminalTab, roleLabels, scheduleResize, screen, setPane, setTheme,
  setUtilityAction, showDialog, showTerminalRow, showTerminalSurface, startWorkbench, swapDialog, terminalGridSize, terminalSize,
  terminalTabCloseFocus, terminalViewportSize, viewport, workspaceGeneration, workspaceId,
};
