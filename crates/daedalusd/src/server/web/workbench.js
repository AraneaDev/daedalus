import { readBrowserPreference } from "./workbench-browser-preferences.js";
import {
  activityLabel, originLabels, persistenceDescriptions, recentWorkspaceActions,
} from "./workbench-diagnostics-report.js";
import { createWorkbenchDialogs } from "./workbench-dialogs.js";
import { createCommandPalette } from "./workbench-command-palette.js";
import { createFailureView } from "./workbench-failure.js";
import { createTerminalMenu } from "./workbench-terminal-menu.js";
import { personal } from "./workbench-personalization.js";
import { createPaneForm } from "./workbench-pane-form.js";
import { createWorkspaceClose } from "./workbench-workspace-close.js";
import { createWorkspaceTools } from "./workbench-workspace-tools.js";
import { createWorkspaceRail } from "./workbench-workspace-rail.js";
import {
  distinctWorkspacePath, statusScopePrefix, workspaceCheckLabel, workspaceChecks, workspaceLabel, workspaceRunner, workspaceToolRows,
} from "./workbench-workspace-rail-model.js";
import { createPickers } from "./workbench-pickers.js";
import { createSession, publishWorkspaceList } from "./workbench-session.js";
import { createReview } from "./workbench-review.js";
import { startImageUpload } from "./workbench-image-upload.js";
import { createImagePreview, imageTabId } from "./workbench-image-preview.js";
import { createTerminalFind } from "./workbench-terminal-find.js";
import { parseWorkbenchJson, stringifyWorkbenchJson } from "./workbench-json.js";
import { createTransport } from "./workbench-transport.js";
import { createTerminalInput } from "./workbench-terminal-input.js";
import { createTerminalTasks } from "./workbench-terminal-tasks.js";
import { activityTitle, workspaceTitle } from "./workbench-terminal-titles.js";
import { createTerminalTabs } from "./workbench-terminal-tabs.js";
import { safeTerminalLink } from "./workbench-terminal-links.js";
import { refreshAdaptiveTerminalInk } from "./workbench-terminal-render.js";
import {
  ansiDark, ansiLight, ansiThemePresets, createTerminalView,
} from "./workbench-terminal-view.js";
import {
  argumentLines, button, byId, cycleNavigation, element, enhanceFilePickers, on, scrollViewportWithKey, storageGet,
  storageSet, terminalRunnerLabels,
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
let pendingSettingsOpen;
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
  switchWorkspace(id);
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

function switchWorkspace(id) {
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
}

// Publish the snapshot checked by the inbox without a second switch that could
// fall back to another workspace or the first pane while the request is in flight.
async function selectInboxWorkspace(workspace, pane, prepared) {
  showTerminalSurface();
  switchWorkspace(workspace.id);
  const generation = session.workspaceGeneration;
  const epoch = session.daemonEpoch;
  const selection = terminal.paneSelection;
  if (pane) terminalTasks.installSelection(workspace, prepared);
  else await terminalTasks.prepare(workspace);
  if (generation !== session.workspaceGeneration || epoch !== session.daemonEpoch ||
      selection !== terminal.paneSelection || workspace.id !== session.workspaceId) return false;
  workspacePublishedSequence = ++workspaceReadSequence;
  markCurrent(byId("workspaces"), workspace.id);
  session.publishWorkspace(workspace);
  activeWorkspaceEpoch = session.daemonEpoch;
  if (pane) setPane(pane);
  renderWorkspace(workspace);
  renderActivity();
  return true;
}

function markCurrent(parent, active) {
  for (const node of parent.querySelectorAll("button[data-id]")) {
    if (node.dataset.id === active) node.setAttribute("aria-current", "true");
    else node.removeAttribute("aria-current");
  }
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
const {
  observeAgentTabs, refreshVisitedAgentTab, renderTerminalTabs, revealTerminalTab, terminalTabCloseFocus,
} = createTerminalTabs({
  session,
  markCurrent,
  labeledPanes: (panes) => terminalTasks.visible(labeledPanes(panes)),
  terminalExitLabel: (pane) => terminalExitLabel(pane),
  imagePreview: () => imagePreview,
  askCloseTerminal: (...args) => askCloseTerminal(...args),
  current: currentTerminalTab,
  select: selectTerminalTab,
  workspaceRail,
  railToggle,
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
    return [pane, terminalTasks.layout()?.names[pane.id] ?? paneSessionName(pane) ??
      activityTitle(pane, session.activeWorkspace?.root_dir, totals.get(base) > 1 ? base + " " + ordinal : base)];
  });
}

function renderWorkspaceEmptyState(kind) {
  const empty = byId("empty-state");
  if (empty.dataset.kind === kind) return;
  const focused = empty.contains(document.activeElement);
  empty.dataset.kind = kind;
  empty.hidden = kind === "ready";
  const states = {
    workspace: ["No workspaces open", "Choose a project folder to set up your first terminal.", "empty-create-workspace"],
    emptyTask: ["No visible terminals", "Move a terminal into this task, restore a parked terminal or choose Shell to start a new one.", "empty-organize"],
    terminal: ["No terminals open", "Start a session or review saved terminals in Recovery.", "empty-launch"],
    unavailable: ["Workspaces are unavailable", "Check that the daemon is running, then retry.", "empty-retry"],
  };
  const [heading, hint, action] = states[kind] ?? [];
  if (heading) byId("empty-heading").textContent = heading;
  const hintNode = byId("empty-hint");
  hintNode.textContent = hint ?? "";
  hintNode.hidden = !hint;
  for (const control of empty.querySelectorAll("button")) control.hidden = control.id !== action;
  byId("empty-recovery").hidden = kind !== "terminal";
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
  const formatStatus = (status) => statusScopePrefix(status) + status.label + " · " + status.level + (status.detail ? " · " + status.detail : "");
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
  name.textContent = workspace ? workspaceTitle(workspace) : "Daedalus";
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
  terminalTasks.observe();
  if (!workspace?.panes.some(({ id }) => id === session.paneId && !terminalTasks.parked(id))) {
    const preferred = workspace && storageGet(localStorage, "daedalus.browser.pane." + workspace.id);
    const fallback = workspace?.panes.find(({ id }) => id === preferred)?.id ?? workspace?.panes[0]?.id ?? null;
    setPane(terminalTasks.fallback(fallback), { automatic: true });
  }
  review.sync();
  terminalTasks.drawTabs();
  renderTerminalTabs(workspace);
  updateInputAvailability();
  renderWorkspaceEmptyState(session.paneId ? "ready" : workspace?.panes.length ? "emptyTask" : workspace ? "terminal" : "workspace");
  document.dispatchEvent(new CustomEvent("workbench:workspace", { detail: workspace }));
}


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
  publishWorkspaceList(entries);
  session.moveDestinations = entries;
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
  await terminalTasks.prepare(workspace);
  if (!workspaceReadIsCurrent(read, replyEpoch)) return false;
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
    const open = pendingSettingsOpen;
    pendingSettingsOpen = null;
    if (open && !dialogs.some((dialog) => dialog.open)) open();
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
  pollTerminal, scrollHistory, copyHistoryPage, showTerminalRow, metrics, terminalViewportSize, terminalSize, scheduleResize,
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

function setPane(id, { automatic = false, persist = true } = {}) {
  if (id && terminalTasks.parked(id)) {
    announce("This terminal is parked. Restore it in Organize.", true);
    return;
  }
  terminalTasks.follow(id);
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
  // Remote closure must not transfer a partially typed command to another PTY.
  const lostCapture = automatic && session.paneId && document.activeElement === capture;
  // Blur can synchronously commit an IME range on the departing pane.
  terminalInput.resetPane();
  if (lostCapture) capture.blur();
  const outputHadFocus = automatic && screen.contains(document.activeElement);
  if (automatic) imagePreview.cancelRead();
  const imageTab = imagePreview.tab();
  if (!id || (imageTab && imageTab.workspace !== session.workspaceId)) imagePreview.discardTab();
  session.selectPane(id);
  review.sync();
  byId("case-sensitive").checked = savedCaseSensitive(session.workspaceId);
  updateInputAvailability();
  if (persist && session.paneId && session.workspaceId) storageSet(localStorage, "daedalus.browser.pane." + session.workspaceId, session.paneId);
  Object.assign(terminal, {
    generation: terminal.generation + 1, grid: null, owner: null, history: null, historyPage: null, historyOffset: 0,
    revealCursor: false,
  });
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
  else if (id && (lostCapture || (outputHadFocus && document.activeElement === document.body))) {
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
  terminal, drawTerminal, copyHistoryPage,
  openTerminalMenu: () => showTerminalMenu(),
  screen, viewport, capture,
  currentPane: () => session.paneId,
  currentGrid: () => terminal.grid,
  historyOffset: () => terminal.historyOffset,
  execute, announce, pollTerminal, followLiveForInput, scrollHistory, metrics,
  returnToLive: () => followLive(true),
  openSearch: () => toggleSearch({ open: true }),
  focusTerminalCapture, selectedTerminalText, hasTerminalSelection: () => Boolean(terminalSelectionRange()),
  writeClipboard: (text) => features.clipboard.localClipboardWrite(text),
  reviewClipboardImage: (file) => reviewClipboardImage(file),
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
const terminalTasks = createTerminalTasks({
  refreshWorkspace,
  captureTerminalNavigation,
  session, request, execute, actionRpc, announce, labeledPanes, setPane, showDialog, inDialog, focusTerminalCapture,
  render: () => renderWorkspace(session.activeWorkspace),
  redrawRail: () => renderWorkspaces([...sidebarWorkspaces().values()], session.workspaceId),
});
const { paneRequest, openPaneForm, parseEnvironment } = createPaneForm({
  terminalTasks,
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
export const isCopyMode = terminalInput.isCopyMode;
const supportsImage = () => !isCopyMode() && terminalTasks.supportsImage();
const { menuPane, terminalMenuIsCurrent, rejectStaleTerminalMenu, showTerminalMenu, terminalExitLabel, askCloseTerminal } = createTerminalMenu({
  supportsImage,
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
const reviewClipboardImage = startImageUpload({
  showDialog, supportsImage,
  session, terminal, paneSummary, labeledPanes, execute, inDialog, swapDialog,
  rejectStaleTerminalMenu, captureTerminalNavigation, captureConnection, announce,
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
const review = createReview({ session, execute, showDialog, supportsCommit: terminalTasks.supportsCommit, supportsFiles: terminalTasks.supportsFiles, supportsChanges: terminalTasks.supportsChanges });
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
  const colors = personal.palette ?? (preset ? ansiThemePresets[theme] : light ? ansiLight : ansiDark);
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
// These settings sections capture their target on entry. Keep only the latest
// request and its focus origin while the initial workspace selection is pending.
function afterInitialWorkspace(open) {
  const origin = document.activeElement;
  if (byId("workspaces").getAttribute("aria-busy") === "true") pendingSettingsOpen = () => open(origin);
  else open(origin);
}
on("open-settings", "click", () => afterInitialWorkspace((origin) => features.settings.showSettings(undefined, origin)));
on("empty-retry", "click", () => void refreshAll({ forcePersistence: true }));
on("empty-create-workspace", "click", () => void features.setup.askWorkspace());

const { commandIcons } = createCommandPalette({
  activeWorkspace: () => session.activeWorkspace,
  announce,
  execute,
  paneId: () => session.paneId,
  features: () => features,
  capture,
  closeSelectedTerminal,
  currentSavedRunners,
  dialogs,
  focusTerminalCapture,
  imagePreview,
  inDialog,
  openPaneForm,
  openProjectActions,
  openWorkspaceSessions,
  paneSummary,
  refreshAll,
  runSavedTests,
  selectTerminalTab,
  showDiagnostics: () => afterInitialWorkspace(showDiagnostics),
  showDialog,
  showFailure,
  showTerminalMenu,
  sidebarWorkspaces,
  toggleSearch,
  toggleTheme,
  workspaceLabel,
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
  actionRpc, afterInitialWorkspace, announce, captureConnection, captureTerminalHistoryRequest, captureTerminalNavigation,
  chooseWorkspace, selectInboxWorkspace, sidebarWorkspaces, currentTerminalGrid, distinctWorkspacePath,
  dialogOrigin, dialogs, errorLabels, execute, focusTerminalCapture, inDialog, inspectSession, invalidateTerminalNavigation, labeledPanes,
  forgetDialogOrigin, observePersistence, originLabels, paneRequest as currentPaneRequest, paneSessionName, paneSummary, parseEnvironment, parseWorkbenchJson,
  reconcileTerminalRows, refreshWorkspace, request, revealTerminalTab, roleLabels, rpc,
  safeTerminalLink, scheduleResize, screen, session, sessionId, setDialogOrigin, setPane, setTheme, setUtilityAction, showDialog,
  showTerminalRow, showTerminalSurface, startWorkbench, stringifyWorkbenchJson, swapDialog, terminalGridSize,
  terminalSize, terminalTabCloseFocus, terminalTasks, terminalViewportSize, viewport,
};
