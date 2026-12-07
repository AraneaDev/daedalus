import { readBrowserPreference } from "./workbench-browser-preferences.js";
import {
  activityLabel, originLabels, persistenceDescriptions, recentWorkspaceActions,
} from "./workbench-diagnostics-report.js";
import { createWorkbenchDialogs } from "./workbench-dialogs.js";
import { createCommandPalette } from "./workbench-command-palette.js";
import { createFailureView } from "./workbench-failure.js";
import { createTerminalMenu } from "./workbench-terminal-menu.js";
import { createPaneForm } from "./workbench-pane-form.js";
import { createWorkspaceClose } from "./workbench-workspace-close.js";
import { createWorkspaceTools } from "./workbench-workspace-tools.js";
import { createWorkspaceRail } from "./workbench-workspace-rail.js";
import {
  distinctWorkspacePath, workspaceCheckLabel, workspaceChecks, workspaceLabel, workspaceRunner, workspaceToolRows,
} from "./workbench-workspace-rail-model.js";
import { createPickers } from "./workbench-pickers.js";
import { createSession } from "./workbench-session.js";
import { createImagePreview, imageTabId } from "./workbench-image-preview.js";
import { createTerminalFind } from "./workbench-terminal-find.js";
import { parseWorkbenchJson, stringifyWorkbenchJson } from "./workbench-json.js";
import { createTransport } from "./workbench-transport.js";
import { createTerminalInput } from "./workbench-terminal-input.js";
import { safeTerminalLink } from "./workbench-terminal-links.js";
import { refreshAdaptiveTerminalInk } from "./workbench-terminal-render.js";
import {
  ansiDark, ansiLight, ansiThemePresets, createTerminalView,
} from "./workbench-terminal-view.js";
import {
  argumentLines, button, byId, element, enhanceFilePickers, on, scrollViewportWithKey, storageGet, storageSet,
  terminalRunnerLabels,
} from "./workbench-ui.js";

let features;

function initialToken() {
  const suppliedToken = location.hash.slice(1);
  if (!/^[0-9a-f]{32}$/.test(suppliedToken)) return storageGet(sessionStorage, "daedalus.web-token");
  storageSet(sessionStorage, "daedalus.web-token", suppliedToken);
  history.replaceState(null, "", location.pathname + location.search);
  return suppliedToken;
}

const session = createSession({
  token: initialToken(),
  workspaceId: new URLSearchParams(location.search).get("workspace"),
});
const sessionId = crypto.randomUUID();
let activeWorkspaceEpoch = null;
let stateFlight;
let workspaceReadSequence = 0;
let workspacePublishedSequence = 0;
const {
  actionRpc, captureConnection, connectionReplyIsCurrent, execute, observeConnectionEpoch, request, rpc,
} = createTransport({ session, sessionId, reconcile: reconcileUnconfirmed });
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
  if (session.workspaceId) url.searchParams.set("workspace", session.workspaceId);
  else url.searchParams.delete("workspace");
  history.replaceState(null, "", url);
}

function paneSummary(id = session.paneId) {
  return session.activeWorkspace?.panes.find((pane) => pane.id === id);
}

function showTerminalSurface() {
  features.board.leaveAgentBoard(null, false);
}

function chooseWorkspace(id, { fromRail = false } = {}) {
  const collapseRail = fromRail && compactWorkspace.matches &&
    storageGet(localStorage, "daedalus.browser.show-workspaces") !== "true";
  const focusTerminalOnSwitch = collapseRail && workspaceRail.contains(document.activeElement) &&
    byId("agent-board").hidden;
  if (collapseRail) setWorkspaceRail(false);
  if (session.workspaceId !== id) {
    session.switchWorkspace(id);
    activeWorkspaceEpoch = null;
    document.dispatchEvent(new Event("workbench:workspace-pending"));
    setPane(null);
    updateUrl();
    byId("activity").hidden = true;
    byId("workspace-services").hidden = true;
    features.coordination.syncWorkspaceRecap(null);
  }
  const selectedGeneration = session.workspaceGeneration;
  return refreshWorkspace().then((result) => {
    if (focusTerminalOnSwitch && session.workspaceId === id && session.workspaceGeneration === selectedGeneration &&
        session.paneId && document.activeElement === railToggle && byId("agent-board").hidden &&
        !dialogs.some((dialog) => dialog.open)) {
      focusTerminalCapture();
    }
    return result;
  });
}

function markCurrent(parent, active) {
  for (const node of parent.querySelectorAll("button[data-id]")) {
    if (node.dataset.id === active) node.setAttribute("aria-current", "true");
    else node.removeAttribute("aria-current");
  }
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
  if (agentTabAttention.get(session.paneId)?.unread && terminalIsVisible()) {
    renderTerminalTabs(session.activeWorkspace);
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
      const close = id === imageTabId ? button("", () => imagePreview.closeImagePeek())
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

on("workspaces", "keydown", (event) => cycleNavigation(event, "workspaces", session.workspaceId, chooseWorkspace));
on("terminals", "keydown", (event) => cycleNavigation(event, "terminals", currentTerminalTab(), selectTerminalTab));

const {
  compactWorkspace, focusWorkspaceRailControl, railToggle, renderWorkspaces, setWorkspaceRail, sidebarWorkspaces,
  workspaceRail,
} = createWorkspaceRail({
  dialogs: () => dialogs,
  dialogOrigin: (dialog) => dialogOrigin(dialog),
  setDialogOrigin: (dialog, origin) => setDialogOrigin(dialog, origin),
  markCurrent,
  onChoose: (id) => chooseWorkspace(id, { fromRail: true }),
  onInspectFailure: (...args) => inspectWorkspaceFailure(...args),
  onClose: (...args) => confirmWorkspaceClose(...args),
  closingWorkspace: () => closingWorkspace(),
  updateCloseReview: (...args) => updateWorkspaceCloseReview(...args),
});

function paneSessionName(pane) {
  const name = pane?.session_name;
  return typeof name === "string" && name.trim() ? name : null;
}

const terminalAgentNames = { claude: "Claude", codex: "Codex", agy: "Antigravity" };
const terminalAgentLabels = new Map([...Object.entries(terminalAgentNames), ["shell", "Agent"]]);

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
  const name = byId("workspace-name");
  name.textContent = workspace?.name ?? "Daedalus";
  name.title = name.textContent;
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
  if (!workspace?.panes.some(({ id }) => id === session.paneId)) {
    const preferred = workspace && storageGet(localStorage, "daedalus.browser.pane." + workspace.id);
    setPane(workspace?.panes.find(({ id }) => id === preferred)?.id ?? workspace?.panes[0]?.id ?? null, { automatic: true });
  }
  renderTerminalTabs(workspace);
  updateInputAvailability();
  renderWorkspaceEmptyState(session.paneId ? "ready" : workspace ? "terminal" : "workspace");
  document.dispatchEvent(new CustomEvent("workbench:workspace", { detail: workspace }));
}

// The tab strip selects through the injected action, so rendering never names setPane.
function createTerminalTabs({ select }) {
  return function renderTerminalTabs(workspace) {
    const selected = agentTabAttention.get(session.paneId);
    if (selected?.unread && terminalIsVisible()) selected.unread = false;
    const entries = labeledPanes(workspace?.panes ?? []).map(([pane, name]) => {
      const status = typeof pane.status === "string" ? pane.status : "exited";
      const exitCode = pane.status?.exited?.code;
      const failed = status === "exited" && exitCode != null && exitCode !== 0;
      const exited = terminalExitLabel(pane);
      const detail = [pane.launch_preset, exited || status].filter(Boolean).join(" · ");
      return [pane.id, name, exited, detail, pane.role, failed, status, agentTabMark(pane, status)];
    });
    const imageTab = imagePreview.tab();
    if (imageTab && imageTab.workspace === workspace?.id) {
      entries.push([imageTabId, imageTab.name, "", imageTab.path, "image"]);
    }
    renderNavigation("terminals", entries, currentTerminalTab(), select);
  };
}
const renderTerminalTabs = createTerminalTabs({ select: selectTerminalTab });

function beginWorkspaceRead() {
  return { sequence: ++workspaceReadSequence, generation: session.workspaceGeneration, connection: captureConnection() };
}
function workspaceReadIsCurrent(read, epoch) {
  return read.generation === session.workspaceGeneration && read.sequence >= workspacePublishedSequence &&
    connectionReplyIsCurrent(read.connection, epoch);
}
async function loadWorkspace(read, { recoveryEpoch, background } = {}) {
  const list = await execute("workspace.list", {}, { includeEpoch: true });
  if (!workspaceReadIsCurrent(read, list.epoch) || (recoveryEpoch && list.epoch !== recoveryEpoch)) return false;
  const entries = rpc(list.value, "Workspaces");
  const selected = entries.find(({ id }) => id === session.workspaceId);
  const next = selected?.id ?? entries[0]?.id ?? null;
  // The list includes pane summaries and setup, so a stable background poll
  // can publish that snapshot directly. Read state for switches and reconnects.
  const snapshot = background && selected && selected.id === session.activeWorkspace?.id &&
    list.epoch && list.epoch === activeWorkspaceEpoch ? selected : null;
  workspacePublishedSequence = read.sequence;
  renderWorkspaces(entries, next);
  const state = next && !snapshot ? await execute("workspace.state", { workspace_id: next }, { includeEpoch: true }) : null;
  const replyEpoch = state?.epoch ?? list.epoch;
  if (!workspaceReadIsCurrent(read, replyEpoch)) return false;
  if (recoveryEpoch && (session.eventCursor?.epoch !== recoveryEpoch || (state && state.epoch !== recoveryEpoch))) return false;
  if (list.epoch && state?.epoch && state.epoch !== list.epoch) {
    throw new Error("The daemon connection changed while reading the workspace. Refresh to try again.");
  }
  const workspace = state ? rpc(state.value, "WorkspaceResolved") : snapshot;
  observeConnectionEpoch(read.connection, replyEpoch);
  if (session.workspaceId !== next) {
    session.selectWorkspaceId(next);
    setPane(null);
    updateUrl();
  }
  markCurrent(byId("workspaces"), session.workspaceId);
  updateConnectionNotice("workspace-connection-status", "");
  session.publishWorkspace(workspace);
  activeWorkspaceEpoch = workspace ? (state?.epoch ?? list.epoch ?? null) : null;
  observeAgentTabs([...entries.filter(({ id }) => id !== next), workspace], session.daemonEpoch);
  renderWorkspace(workspace);
  renderActivity();
  return true;
}

// Reads the daemon back after an unconfirmed action. The transport replays the
// action only when the events and the workspace still come from the same connection.
async function reconcileUnconfirmed(epoch, connection) {
  const page = await refreshEvents();
  if (page.cursor.epoch !== epoch || !connectionReplyIsCurrent(connection, epoch)) return false;
  return await loadWorkspace(beginWorkspaceRead(), { recoveryEpoch: epoch }) &&
    connectionReplyIsCurrent(connection, epoch);
}

function refreshWorkspace(force = false, { background = false } = {}) {
  const generation = session.workspaceGeneration;
  if (stateFlight?.generation === generation) {
    return stateFlight.promise.then(() => force && generation === session.workspaceGeneration ? refreshWorkspace() : undefined);
  }
  const read = beginWorkspaceRead();
  const promise = loadWorkspace(read, { background }).catch((error) => {
    if (workspaceReadIsCurrent(read) && error.code !== "workspace_not_found") {
      updateConnectionNotice("workspace-connection-status", error.message);
      if (!session.activeWorkspace) {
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

function renderActivity() {
  const items = recentWorkspaceActions(session.actionEvents, session.workspaceId);
  const list = byId("events");
  const key = items.map(({ cursor }) => cursor.epoch + "/" + cursor.sequence).join(",");
  byId("activity").hidden = !items.length;
  if (list.dataset.cursor === key) return;
  list.dataset.cursor = key;
  list.replaceChildren(...items.map((item) => element("li", activityLabel(item))));
}

function refreshEvents() {
  if (eventsFlight) return eventsFlight;
  const connection = captureConnection();
  const after = session.eventCursor ? "?epoch=" + session.eventCursor.epoch + "&after=" + session.eventCursor.sequence : "";
  eventsFlight = request("/api/v2/events" + after).then((page) => {
    if (!observeConnectionEpoch(connection, page.cursor?.epoch)) {
      throw new Error("The daemon connection changed while reading activity.");
    }
    session.recordEvents(page);
    renderActivity();
    document.dispatchEvent(new CustomEvent("workbench:events", { detail: page }));
    return page;
  }).finally(() => { eventsFlight = null; });
  return eventsFlight;
}

const screen = byId("screen");
const viewport = byId("terminal-viewport");
const capture = byId("terminal-capture");
const {
  terminal, currentTerminalGrid, invalidateTerminalNavigation, captureTerminalHistoryRequest,
  captureTerminalNavigation, resetPaneState, terminalSelectionRange, selectedTerminalText, drawTerminal,
  reconcileTerminalRows, terminalGridSize, updateTerminalMeta, followLive, followLiveForInput, resetHistory,
  pollTerminal, scrollHistory, showTerminalRow, metrics, terminalViewportSize, terminalSize, scheduleResize,
  resizeOwnedTerminal,
} = createTerminalView({
  session, sessionId, screen, viewport, capture, execute, rpc, request, announce, refreshWorkspace,
  focusTerminalCapture,
  clearFindResults: () => clearFindResults(),
  dialogs: () => dialogs,
});

function updateInputAvailability() {
  capture.readOnly = typeof paneSummary()?.status !== "string";
}

function setPane(id, { automatic = false } = {}) {
  if (!automatic) {
    terminal.paneSelection++;
    imagePreview.cancelRead();
    if (imagePreview.selected()) imagePreview.selectImageTab(false);
  }
  if (session.paneId === id) {
    refreshVisitedAgentTab();
    return;
  }
  const hadFocus = document.activeElement === capture || byId("terminal-area").contains(document.activeElement);
  const previewHadFocus = byId("image-peek").contains(document.activeElement);
  const outputHadFocus = automatic && screen.contains(document.activeElement);
  if (automatic) imagePreview.cancelRead();
  const imageTab = imagePreview.tab();
  if (!id || (imageTab && imageTab.workspace !== session.workspaceId)) imagePreview.discardTab();
  session.selectPane(id);
  byId("case-sensitive").checked = savedCaseSensitive(session.workspaceId);
  updateInputAvailability();
  if (session.paneId && session.workspaceId) storageSet(localStorage, "daedalus.browser.pane." + session.workspaceId, session.paneId);
  Object.assign(terminal, {
    generation: terminal.generation + 1, grid: null, owner: null, history: null, historyPage: null, historyOffset: 0,
    revealCursor: false,
  });
  terminalInput.resetPane();
  terminal.historyRequest++;
  clearFindResults();
  terminal.navigation++;
  resetPaneState();
  byId("pane-id").textContent = id ?? "";
  byId("terminal-layout").hidden = !id;
  byId("terminal-input").value = "";
  byId("search").value = "";
  screen.replaceChildren();
  viewport.scrollTo(0, 0);
  renderTerminalTabs(session.activeWorkspace);
  refreshVisitedAgentTab();
  updateTerminalMeta();
  if (!id && hadFocus) {
    const create = session.activeWorkspace ? "add-terminal" : "new-workspace";
    (workspaceRail.hidden ? railToggle : byId(create)).focus();
  }
  if (id && previewHadFocus) focusTerminalCapture();
  else if (id && outputHadFocus && document.activeElement === document.body) {
    byId("terminals").querySelector('.terminal-tab-select[aria-current="true"]')?.focus({ preventScroll: true });
  }
  if (id) void pollTerminal();
  document.dispatchEvent(new CustomEvent("workbench:pane"));
}

const { toggleSearch, clearFindResults, savedCaseSensitive } = createTerminalFind({
  currentPane: () => session.paneId,
  currentWorkspaceId: () => session.workspaceId,
  terminal, screen, viewport, execute, rpc, drawTerminal, captureTerminalNavigation, showTerminalRow,
  imagePreviewSelected: () => imagePreview.selected(),
  closeImagePreviewTab: () => imagePreview.selectImageTab(false),
});

const terminalInput = createTerminalInput({
  screen, viewport, capture,
  currentPane: () => session.paneId,
  currentGrid: () => terminal.grid,
  historyOffset: () => terminal.historyOffset,
  execute, announce, pollTerminal, followLiveForInput, scrollHistory, metrics,
  returnToLive: () => followLive(true),
  openSearch: () => toggleSearch(true),
  focusTerminalCapture, selectedTerminalText, hasTerminalSelection: () => Boolean(terminalSelectionRange()),
  writeClipboard: (text) => features.clipboard.localClipboardWrite(text),
});

function focusTerminalCapture(event) {
  if (session.paneId) {
    if (event) {
      const rect = viewport.getBoundingClientRect();
      capture.style.left = Math.max(0, event.clientX - rect.left + viewport.scrollLeft) + "px";
      capture.style.top = Math.max(0, event.clientY - rect.top + viewport.scrollTop) + "px";
    }
    capture.focus({ preventScroll: true });
  }
}
const { dialogOrigin, dialogs, forgetDialogOrigin, inDialog, setDialogOrigin, showDialog, swapDialog } =
  createWorkbenchDialogs({ focusWorkspaceRailControl, terminalTabCloseFocus });
const noticeVisibility = new MutationObserver(syncWorkspaceNoticeTimer);
for (const dialog of dialogs) noticeVisibility.observe(dialog, { attributeFilter: ["open"] });
enhanceFilePickers();

const { currentSavedRunners, runSavedTests, navigateChoiceRows, workspaceMenuScope, openWorkspaceSessions, openProjectActions } = createPickers({
  activeWorkspace: () => session.activeWorkspace,
  workspaceId: () => session.workspaceId,
  workspaceGeneration: () => session.workspaceGeneration,
  features: () => features,
  commandIcons: () => commandIcons,
  actionRpc,
  announce,
  askCloseTerminal: (...args) => askCloseTerminal(...args),
  captureTerminalNavigation,
  dialogOrigin,
  execute,
  inspectWorkspaceFailure: (...args) => inspectWorkspaceFailure(...args),
  labeledPanes,
  openPaneForm: (...args) => openPaneForm(...args),
  paneSummary,
  refreshWorkspace,
  setPane,
  showDialog,
  swapDialog,
  terminal,
  terminalSize,
});
const { inspectSession, observePersistence, refreshPersistence, showDiagnostics } = createWorkspaceTools({
  eventCursor: () => session.eventCursor,
  activeWorkspace: () => session.activeWorkspace,
  workspaceId: () => session.workspaceId,
  workspaceGeneration: () => session.workspaceGeneration,
  features: () => features,
  chooseWorkspace,
  execute,
  inDialog,
  rpc,
  showDialog,
  swapDialog,
  updateConnectionNotice,
});
const { closingWorkspace, confirmWorkspaceClose, updateWorkspaceCloseReview } = createWorkspaceClose({
  activeWorkspace: () => session.activeWorkspace,
  sidebarWorkspaces,
  announce,
  execute,
  inDialog,
  refreshWorkspace,
  rpc,
  showDialog,
  swapDialog,
  workspaceLabel,
});
const { paneRequest, openPaneForm, parseEnvironment } = createPaneForm({
  activeWorkspace: () => session.activeWorkspace,
  workspaceId: () => session.workspaceId,
  workspaceGeneration: () => session.workspaceGeneration,
  features: () => features,
  paneId: () => session.paneId,
  menuPane: () => menuPane(),
  actionRpc,
  announce,
  inDialog,
  labeledPanes,
  paneSummary,
  refreshWorkspace,
  setPane,
  showDialog,
  swapDialog,
  terminal,
  terminalMenuIsCurrent: (...args) => terminalMenuIsCurrent(...args),
  terminalSize,
});
const { menuPane, terminalMenuIsCurrent, rejectStaleTerminalMenu, showTerminalMenu, terminalExitLabel, askCloseTerminal } = createTerminalMenu({
  paneId: () => session.paneId,
  workspaceId: () => session.workspaceId,
  workspaceGeneration: () => session.workspaceGeneration,
  activeWorkspace: () => session.activeWorkspace,
  features: () => features,
  announce,
  capture,
  captureTerminalNavigation,
  execute,
  followLiveForInput,
  inDialog,
  labeledPanes,
  navigateChoiceRows,
  paneSummary,
  pollTerminal,
  refreshWorkspace,
  selectedTerminalText,
  showDialog,
  swapDialog,
  terminal,
  terminalInput,
});
const { inspectWorkspaceFailure, showFailure } = createFailureView({
  paneId: () => session.paneId,
  activeWorkspace: () => session.activeWorkspace,
  workspaceId: () => session.workspaceId,
  workspaceGeneration: () => session.workspaceGeneration,
  features: () => features,
  actionRpc,
  announce,
  captureTerminalNavigation,
  chooseWorkspace,
  currentSavedRunners,
  dialogs,
  execute,
  inDialog,
  paneSummary,
  rejectStaleTerminalMenu,
  rpc,
  setPane,
  showDialog,
  showTerminalSurface,
  swapDialog,
  terminal,
  workspaceRunner,
});
const imagePreview = createImagePreview({
  currentPane: () => session.paneId,
  currentWorkspace: () => session.activeWorkspace,
  currentWorkspaceId: () => session.workspaceId,
  terminal, screen, execute, rpc, announce, paneSummary, setPane, captureTerminalNavigation,
  toggleSearch, renderTerminalTabs, focusTerminalCapture,
});

function currentTerminalTab() {
  return imagePreview.selected() ? imageTabId : session.paneId;
}

function selectTerminalTab(id) {
  if (id === imageTabId) {
    terminal.paneSelection++;
    imagePreview.cancelRead();
    imagePreview.selectImageTab(true);
  } else setPane(id);
}

function closeSelectedTerminal() {
  if (imagePreview.selected()) imagePreview.closeImagePeek();
  else askCloseTerminal();
}

on("terminal-area", "keydown", (event) => {
  if (event.key !== "Escape" || !imagePreview.selected()) return;
  event.preventDefault();
  event.stopPropagation();
  imagePreview.closeImagePeek();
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
  const light = theme === "light" || theme === "solarized-light" ||
    (theme === "system" && matchMedia("(prefers-color-scheme: light)").matches);
  const preset = Object.hasOwn(ansiThemePresets, theme);
  const root = document.documentElement;
  root.dataset.theme = light ? "light" : "dark";
  if (preset) root.dataset.palette = theme;
  else delete root.dataset.palette;
  if (light) setUtilityAction(byId("theme"), "moon", "Switch to dark theme");
  else setUtilityAction(byId("theme"), "sun", "Switch to light theme");
  const colors = preset ? ansiThemePresets[theme] : (light ? ansiLight : ansiDark);
  colors.forEach((color, index) => root.style.setProperty("--ansi-" + index, color));
  refreshAdaptiveTerminalInk(root, colors);
  storageSet(localStorage, "daedalus.theme", theme);
  document.dispatchEvent(new Event("workbench:theme"));
}
setTheme(storageGet(localStorage, "daedalus.theme") || "system");
matchMedia("(prefers-color-scheme: light)").addEventListener("change", () => {
  if (storageGet(localStorage, "daedalus.theme") === "system") setTheme("system");
});
const toggleTheme = () => setTheme(document.documentElement.dataset.theme === "light" ? "dark" : "light");
on("theme", "click", toggleTheme);

async function refreshAll({ forcePersistence = false, background = false } = {}) {
  const eventRead = refreshEvents().then((page) => {
    void refreshPersistence(page.cursor.epoch, forcePersistence);
    return page;
  });
  const [events] = await Promise.allSettled([eventRead, refreshWorkspace(!background, { background })]);
  if (events.status === "fulfilled" && events.value.gap) {
    terminal.grid = null;
    resetHistory();
  }
  void pollTerminal();
}
on("refresh", "click", () => void refreshAll({ forcePersistence: true }));
on("empty-retry", "click", () => void refreshAll({ forcePersistence: true }));
on("empty-create-workspace", "click", () => void features.setup.askWorkspace());

const { commandIcons } = createCommandPalette({
  activeWorkspace: () => session.activeWorkspace,
  paneId: () => session.paneId,
  features: () => features,
  capture,
  closeSelectedTerminal,
  currentSavedRunners,
  dialogs,
  focusTerminalCapture,
  imagePreview,
  openPaneForm,
  openProjectActions,
  openWorkspaceSessions,
  paneSummary,
  refreshAll,
  runSavedTests,
  selectTerminalTab,
  showDiagnostics,
  showDialog,
  showFailure,
  showTerminalMenu,
  toggleSearch,
  toggleTheme,
  workspaceMenuScope,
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
  setInterval(() => { if (!document.hidden) void refreshAll({ background: true }); }, 1250);
  setInterval(() => { void pollTerminal(); }, 220);
  void refreshAll();
}

export {
  actionRpc, announce, captureConnection, captureTerminalHistoryRequest, captureTerminalNavigation,
  chooseWorkspace, currentTerminalGrid, distinctWorkspacePath,
  dialogOrigin, dialogs, errorLabels, execute, focusTerminalCapture, inDialog, inspectSession, invalidateTerminalNavigation, labeledPanes,
  forgetDialogOrigin, observePersistence, originLabels, paneRequest as currentPaneRequest, paneSessionName, paneSummary, parseEnvironment, parseWorkbenchJson,
  reconcileTerminalRows, refreshWorkspace, request, revealTerminalTab, roleLabels, rpc,
  safeTerminalLink, scheduleResize, screen, session, sessionId, setDialogOrigin, setPane, setTheme, setUtilityAction, showDialog,
  showTerminalRow, showTerminalSurface, startWorkbench, stringifyWorkbenchJson, swapDialog, terminalGridSize,
  terminalSize, terminalTabCloseFocus, terminalViewportSize, viewport,
};
