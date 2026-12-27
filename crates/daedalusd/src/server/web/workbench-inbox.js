import { attentionItems, openAttention } from "./workbench-agent-attention.js";
import { currentBoardView, showAgentBoard } from "./workbench-agent-board.js";
import { boardEvents, emptyEventPage } from "./workbench-agent-model.js";
import { openResultDetails } from "./workbench-agent-conversation.js";
import { clearAlerts, dismissAlert, syncAlerts } from "./workbench-inbox-alerts.js";
import { button, byId, element, on, stableList, storageGet, storageSet } from "./workbench-ui.js";
import { workspaceGroups, workspaceLabel } from "./workbench-workspace-rail-model.js";
import {
  announce, captureConnection, captureTerminalNavigation, execute, focusTerminalCapture, isCopyMode, labeledPanes, refreshWorkspace, request, rpc,
  selectInboxWorkspace, session, showDialog, sidebarWorkspaces, terminalTasks,
} from "./workbench.js";

const dialog = byId("agent-inbox");
const query = byId("inbox-query");
const list = byId("inbox-results");
const status = byId("inbox-status");
const back = button("Inbox", openInbox);
back.id = "back-to-inbox";
back.setAttribute("aria-controls", "agent-inbox");
const unavailable = "Agent is no longer available";
const boards = new Map();
const teams = new Map();
const collapsed = new Set();
let visit = 0;
let activeScan = null;
// Both an intentional read and a vanished target leave Enter unassigned.
// Only a target that vanished unexpectedly warrants a warning.
let clearedBy = null;
let membership = null;
let canPin = false;
let selected = null;
let visible = [];

// sessionStorage is scoped to this tab and daemon origin. Event receipts survive
// reloads and reconnects. A task UUID distinguishes reused sequence numbers.
const receiptKey = "daedalus.inbox.viewed";
function loadReceipts() {
  const receipts = new Map();
  try {
    const ids = JSON.parse(storageGet(sessionStorage, receiptKey));
    if (Array.isArray(ids)) {
      for (const pair of ids) {
        if (Array.isArray(pair) && pair.length === 2 && pair.every((id) => typeof id === "string")) {
          receipts.set(pair[0], pair[1]);
        }
      }
    }
  } catch { /* Ignore damaged session data. */ }
  return receipts;
}
const localReads = loadReceipts();
let viewed = localReads;
function saveReceipts() {
  if (viewed === localReads) storageSet(sessionStorage, receiptKey, JSON.stringify([...localReads]));
}

// Signed-in reads never touch session storage. Each change of account, daemon
// or mode retires all pending work, including any delayed authentication.
const keyField = byId("inbox-key");
const independent = byId("inbox-independent");
const syncStatus = byId("inbox-sync-status");
const loopback = window.isSecureContext && ["127.0.0.1", "[::1]", "localhost"].includes(location.hostname);
let personalKey = null;
let privateReads = new Map();
let sharing = null;
let readGeneration = 0;

function changeMode(message) {
  ++readGeneration;
  sharing?.controller.abort();
  sharing = null;
  viewed = personalKey ? privateReads : localReads;
  if (personalKey && !independent.checked) {
    sharing = { connection: captureConnection(), epoch: session.daemonEpoch, controller: new AbortController(), authenticated: false,
      pending: new Map(), reads: new Map(), busy: false, again: false };
    viewed = sharing.reads;
    void syncReads();
  }
  keyField.hidden = byId("inbox-connect").hidden = !!personalKey || !loopback;
  byId("inbox-disconnect").hidden = !personalKey;
  byId("inbox-mode").hidden = !personalKey;
  syncStatus.textContent = message;
  render();
}

function signOut(message = "Reads stay in this tab") {
  personalKey = null;
  privateReads = new Map();
  keyField.value = "";
  independent.checked = false;
  changeMode(loopback ? message : "Local reads only. Open the daemon’s loopback link to share.");
}

function signIn() {
  const value = keyField.value.trim();
  keyField.value = "";
  if (personalKey || !loopback || !session.token || !session.daemonEpoch) return;
  if (!/^dinbox\.[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(value)) {
    signOut("Local reads only. Check your personal inbox key.");
    return;
  }
  personalKey = value;
  independent.checked = false;
  changeMode("Checking shared reads…");
}

on("inbox-connect", "click", signIn);
keyField.addEventListener("keydown", (event) => {
  if (event.key === "Enter" && !event.isComposing) signIn();
});
dialog.addEventListener("close", () => { keyField.value = ""; });
on("inbox-disconnect", "click", () => signOut());
independent.addEventListener("change", () =>
  changeMode(independent.checked ? "Independent reads in this tab" : "Checking shared reads…"));

function receiptKeyFor(workspace, receipt) {
  if (receipt.kind === "board") return JSON.stringify([workspace, "completion", receipt.sequence, receipt.task_id]);
  if (receipt.kind === "done") return JSON.stringify([workspace, "pane", receipt.pane_id, "done", receipt.revision]);
  throw new Error("Unsupported inbox receipt");
}

function currentSync(sync) {
  return sync === sharing && sync.connection === captureConnection() && sync.epoch === session.daemonEpoch;
}

// An event poll cannot authorize later requests in a batch. Verify the
// current daemon immediately before each POST, even when retrying a mark.
// Separate HTTP requests still require a stable trusted loopback listener.
async function exchange(sync, workspace_id, mark, signal) {
  const cursor = session.eventCursor;
  const after = cursor ? "?epoch=" + cursor.epoch + "&after=" + cursor.sequence : "";
  const check = await fetch("/api/v2/events" + after, {
    mode: "same-origin", redirect: "error", cache: "no-store", signal,
    headers: { Authorization: "Bearer " + session.token },
  });
  if (!currentSync(sync) || signal.aborted) return;
  if ([401, 403].includes(check.status)) return signOut("Local reads only. Reopen the daemon link.");
  if (!check.ok) throw new Error("Unavailable");
  const page = await check.json();
  if (!currentSync(sync) || signal.aborted || !sidebarWorkspaces().has(workspace_id)) return;
  if (page.cursor?.epoch !== sync.epoch) return signOut("Daemon changed. Sign in again to share reads.");
  if (!navigator.onLine) throw new Error("Offline");

  const body = mark ? { action: "inbox.read.mark", workspace_id, receipt: mark.receipt }
    : { action: "inbox.read.list", workspace_id };
  const response = await fetch("/api/v2/inbox", {
    method: "POST", mode: "same-origin", redirect: "error", cache: "no-store", signal,
    headers: { Authorization: "Bearer " + session.token, "Content-Type": "application/json", "X-Daedalus-Inbox": personalKey },
    body: JSON.stringify(body),
  });
  if (!currentSync(sync) || signal.aborted) return;
  if ([401, 403].includes(response.status)) return signOut("Local reads only. Check your personal inbox key.");
  if ([404, 405].includes(response.status)) {
    const { error } = await response.json().catch(() => ({}));
    if (!currentSync(sync) || signal.aborted) return;
    if (error?.code === "workspace_not_found" ||
        (error?.code === "not_found" && error.message === "Workspace unavailable.")) {
      if (mark) sync.pending.delete(mark.key);
      return;
    }
    return signOut("Local reads only. Shared reads unavailable on this daemon.");
  }
  if (mark && response.status === 400) {
    sync.pending.delete(mark.key);
    sync.again = true;
    return;
  }
  if (!response.ok) throw new Error("Unavailable");
  const { receipts, revision } = await response.json();
  if (!currentSync(sync) || signal.aborted || !sidebarWorkspaces().has(workspace_id)) return;
  if (!Number.isSafeInteger(revision) || !Array.isArray(receipts)) {
    return signOut("Local reads only. Shared reads unavailable on this daemon.");
  }
  const keys = receipts.map((receipt) => receiptKeyFor(workspace_id, receipt));
  // Exchanges are serialized per workspace. A snapshot can remove receipts
  // as well as add them when completed tasks fall out of retained history.
  for (const [key, workspace] of sync.reads) if (workspace === workspace_id) sync.reads.delete(key);
  for (const key of keys) sync.reads.set(key, workspace_id);
  if (mark) sync.pending.delete(mark.key);
  sync.authenticated = true;
}

async function syncReads(background = false) {
  const sync = sharing;
  if (!sync || membership === null) return;
  if (sync.busy) {
    if (!background) sync.again = true;
    return;
  }
  sync.busy = true;
  const batch = new AbortController();
  const signal = AbortSignal.any([sync.controller.signal, batch.signal, AbortSignal.timeout(6000)]);
  const disconnect = () => batch.abort();
  window.addEventListener("offline", disconnect);
  try {
    if (!navigator.onLine) throw new Error("Offline");
    const workspaces = [...sidebarWorkspaces().keys()];
    for (const [key, mark] of sync.pending) if (!sidebarWorkspaces().has(mark.workspace)) sync.pending.delete(key);
    for (const [key, workspace] of sync.reads) if (!sidebarWorkspaces().has(workspace)) sync.reads.delete(key);
    async function worker() {
      while (currentSync(sync) && !signal.aborted && workspaces.length) {
        const workspace = workspaces.shift();
        // Only a successful list authenticates this generation. Queue explicit
        // reads made while checking access until that first list completes.
        const marks = sync.authenticated ? [...sync.pending.values()].filter((mark) => mark.workspace === workspace) : [];
        for (const mark of marks.length ? marks : [null]) {
          if (!currentSync(sync) || signal.aborted) return;
          await exchange(sync, workspace, mark, signal);
        }
      }
    }
    await Promise.all([worker(), worker(), worker()]);
    if (!currentSync(sync)) return;
    if (signal.aborted) throw new Error("Unavailable");
    if (sync.authenticated && sync.pending.size) sync.again = true;
    syncStatus.textContent = sync.authenticated ? "Shared reads" : "Waiting for a workspace";
  } catch {
    // Retire concurrent preflights too. A failed connection must never
    // release a key based on a delayed reply from this batch.
    batch.abort();
    sync.again = false;
    if (currentSync(sync)) syncStatus.textContent = "Cannot sync reads. Will retry on refresh.";
  } finally {
    window.removeEventListener("offline", disconnect);
    if (currentSync(sync)) {
      sync.busy = false;
      render();
      if (sync.again) {
        sync.again = false;
        void syncReads();
      }
    }
  }
}

function hasRead(key) {
  return viewed.has(key) || Boolean(sharing?.pending.has(key));
}

// Clearing a newer report can reveal an older Done revision in the same pane.
// Keep the last 256 reads per live pane, matching the terminal report limit.
function pruneReceipts(entries, retainedBoardKeys = null) {
  if (sharing || !viewed.size) return;
  const workspaces = new Map(entries.map((workspace) => [workspace.id, workspace]));
  const perPane = new Map();
  const before = viewed.size;
  for (const [key, workspace] of viewed) {
    const entry = workspaces.get(workspace);
    let target;
    try { target = JSON.parse(key); } catch { /* Discard malformed keys. */ }
    if (!entry || !Array.isArray(target) || target[0] !== workspace) {
      viewed.delete(key);
    } else if (target[1] === "pane") {
      const pane = entry.panes.find(({ id }) => id === target[2]);
      if (!pane) {
        viewed.delete(key);
        continue;
      }
      if (!perPane.has(pane)) perPane.set(pane, []);
      const keys = perPane.get(pane);
      keys.push(key);
      if (keys.length > 256) viewed.delete(keys.shift());
    } else if (retainedBoardKeys && boards.get(workspace)?.historyLoaded && !retainedBoardKeys.has(key)) {
      viewed.delete(key);
    }
  }
  if (viewed.size !== before) saveReceipts();
}

function markRead(item) {
  if (selected === item.key) {
    clearedBy = "read";
    selected = null;
  }
  dismissAlert(item.key);
  if (sharing && (item.kind === "completion" || Number.isSafeInteger(item.revision))) {
    const receipt = item.kind === "completion" ? { kind: "board", task_id: item.task, sequence: item.sequence }
      : { kind: "done", pane_id: item.pane, revision: item.revision };
    sharing.pending.set(item.key, { key: item.key, workspace: item.workspace, receipt });
    void syncReads();
    return;
  }
  viewed.set(item.key, item.workspace);
  if (item.kind === "pane") pruneReceipts(inboxWorkspaces());
  saveReceipts();
}

async function read(action, workspace, type, connection, fields = {}) {
  const reply = await execute(action, { workspace_id: workspace, ...fields }, { includeEpoch: true });
  if (connection !== captureConnection() || reply.epoch !== session.daemonEpoch) throw new Error(unavailable);
  return rpc(reply.value, type);
}

// Read a private Board view. Only the visible Board's navigation path installs
// it, after checking the identity a second time.
async function snapshot(workspace, connection) {
  const view = { workspace: workspace.id, panes: workspace.panes, timeline: emptyEventPage() };
  const fetchBus = (action, fields) => read(action, workspace.id, "AgentBus", connection, fields);
  const [board, plan] = await Promise.allSettled([
    fetchBus("agent.board"), read("agent.plan.get", workspace.id, "AgentPlan", connection),
  ]);
  view.state = board.value;
  view.plans = plan.value?.board;
  view.incomplete = !view.state || !view.plans;
  const latest = view.state?.recent?.at(-1)?.sequence ?? 0;
  try {
    while (view.timeline.cursor < latest && view.timeline.events.length < 512) {
      const after = view.timeline.cursor;
      const { page } = await fetchBus("agent.timeline", { after });
      if (page.cursor <= after) break;
      view.timeline = { ...page, events: [...(page.gap ? [] : view.timeline.events), ...page.events] };
    }
    view.historyLoaded = Boolean(view.state) && view.timeline.cursor >= latest;
  } catch {
    view.incomplete = true;
  }
  return view;
}

function paneItem(pane, label) {
  const report = pane.program_status;
  const exited = typeof pane.status !== "string" || pane.status === "exited";
  if (exited && !["done", "error"].includes(report?.state)) return null;
  if (!report && pane.role !== "agent") return null;
  const state = report?.state ?? pane.agent_state;
  if (!state) return null;
  const [rank, reason, alert] = {
    waiting_for_approval: [0, "Waiting for approval", "blocked"], blocked: [0, "Blocked", "blocked"],
    error: [1, "Error"], done: [2, "Done", "done"],
    thinking: [3, "Working"], working: [3, "Working"], idle: [4, "Idle"],
  }[state] ?? [4, "Idle"];
  return { kind: "pane", rank, label, reason, alert, exited, pane: pane.id, revision: report?.revision,
    key: JSON.stringify([pane.workspace_id, "pane", pane.id, state, report?.revision]) };
}

// Parent links are authoritative only inside their own workspace. Join names
// to tasks through the Board participant, never to another pane by its title.
function agentInfo(workspace, pane) {
  const team = teams.get(workspace);
  const member = team?.board?.participants?.find((member) => member.pane === pane);
  const link = team?.helpers.find((link) => link.helper === pane);
  const name = member?.name ?? link?.name ?? team?.helpers.find((link) => link.parent === pane)?.parent_name;
  const tasks = team?.board?.tasks?.filter((task) => task.to === name) ?? [];
  const task = tasks.find((task) => task.claimed) ?? tasks[0];
  return { name, goal: task?.goal, parent: link?.parent };
}

function agentGroups(items) {
  const byPane = new Map(items.map((item) => [item.pane, item]));
  const roots = new Map();
  const groups = new Map();
  for (const item of items) {
    // Follow the chain once. A repeated node becomes the root of its cycle.
    const path = new Set();
    let root = item;
    while (!roots.has(root) && !path.has(root) && byPane.has(root.parent)) {
      path.add(root);
      root = byPane.get(root.parent);
    }
    root = roots.get(root) ?? root;
    for (const node of path) roots.set(node, root);
    if (!groups.has(root)) groups.set(root, { root, rows: [] });
    groups.get(root).rows.push(item);
  }
  return [...groups.values()];
}

// An unrelated update may rebuild every button while workspace.state is
// pending. Validate the pane identity and status revision against live data.
function currentRailItem(item) {
  const workspace = inboxWorkspaces().find(({ id }) => id === item.workspace);
  return membership !== null && item.connection === captureConnection() &&
    workspace?.panes.some((pane) => pane.id === item.pane && paneItem(pane)?.key === item.key);
}

function renderRail() {
  const groups = [];
  if (membership !== null) {
    const entries = inboxWorkspaces();
    for (const workspace of entries) {
      const items = [];
      for (const [pane, label] of labeledPanes(workspace.panes)) {
        const item = paneItem(pane, label);
        if (!item || pane.workspace_id !== workspace.id) continue;
        items.push({ ...item, ...agentInfo(workspace.id, pane.id), pinned: Boolean(pane.pinned),
          workspace: workspace.id, source: workspaceLabel(workspace, entries), connection: captureConnection(),
          unseen: item.rank <= 2 && !hasRead(item.key) });
      }
      groups.push(...agentGroups(items));
    }
  }
  const order = (a, b) => a.rank - b.rank || Number(b.pinned) - Number(a.pinned);
  for (const group of groups) {
    group.rows.sort(order);
    group.key = JSON.stringify([group.root.workspace, group.root.pane]);
    group.folded = group.rows.length > 1 && collapsed.has(group.key);
  }
  groups.sort((a, b) => order(a.rows[0], b.rows[0]));
  byId("agent-rail").hidden = !groups.length;
  stableList(byId("agent-groups"), JSON.stringify(groups), () => groups.map(({ root, rows, key, folded }) => {
    const group = element("div");
    group.dataset.focusGroup = key;
    if (rows.length > 1) {
      const unseen = rows.filter((item) => item.unseen).length;
      const toggle = button([folded ? "▸" : "▾", root.name ?? root.label, "·", unseen, "unseen"].join(" "), () => {
        if (folded) collapsed.delete(key);
        else collapsed.add(key);
        renderRail();
      });
      toggle.dataset.focusKey = "toggle";
      toggle.setAttribute("aria-expanded", String(!folded));
      group.append(toggle);
    }
    for (const item of folded ? rows.slice(0, 1) : rows) {
      const name = (item.pinned ? "★ " : "") + (item.name ?? item.label);
      const open = button(name + " · " + item.reason, () => void activate(item, () => currentRailItem(item)));
      open.dataset.focusKey = item.key;
      if (item.rank < 2) open.dataset.urgent = "";
      open.append(element("small", [item.source, item.goal].filter(Boolean).join(" · ")));
      group.append(open);
    }
    return group;
  }));
}

function boardItems(view) {
  if (!view.state) return [];
  const items = attentionItems(view).filter(({ kind }) => kind !== "waiting")
    .map(({ key, kind, label, reason, pane }) => ({ key, kind, label, reason, pane, rank: 0 }));
  for (const event of boardEvents(view).reverse()) {
    if (event.kind !== "task_finished" || event.outcome !== "completed") continue;
    items.push({ kind: "completion", rank: 2, task: event.task, sequence: event.sequence, label: "Completed · " + event.name,
      reason: event.result.split("\n", 1)[0].slice(0, 180), key: JSON.stringify([view.workspace, "completion", event.sequence, event.task]) });
  }
  return items;
}

function inboxWorkspaces() {
  return [...sidebarWorkspaces().values()].map((workspace) =>
    workspace.id === session.activeWorkspace?.id ? session.activeWorkspace : workspace);
}

function rows({ alertsOnly = false, entries = inboxWorkspaces() } = {}) {
  if (membership === null) return [];
  const filter = alertsOnly ? "" : query.value.trim().toLowerCase();
  const result = [];
  for (const [project, group] of workspaceGroups(entries)) {
    for (const workspace of group) {
      const location = workspace.project?.repository ?? workspace.root_dir;
      const source = [project || location, workspaceLabel(workspace, entries)].filter(Boolean).join(" · ");
      const panes = labeledPanes(workspace.panes).filter(([pane]) => pane.workspace_id === workspace.id);
      const items = panes.map(([pane, label]) => paneItem(pane, label)).filter(Boolean);
      if (alertsOnly) {
        for (const item of items) {
          if (item.alert) result.push({ ...item, workspace: workspace.id, source, connection: captureConnection() });
        }
        continue;
      }
      items.unshift(...(boards.get(workspace.id)?.items ?? []));
      for (const item of items) {
        if (hasRead(item.key)) continue;
        const terminal = panes.find(([pane]) => pane.id === item.pane);
        const info = item.pane && agentInfo(workspace.id, item.pane);
        const search = [source, location, info?.name, info?.goal, item.label, item.reason, terminal?.[1], item.pane].join(" ");
        if (!search.toLowerCase().includes(filter)) continue;
        const context = item.kind === "pane" ? [info.name !== item.label && info.name, info.goal] : [];
        result.push({ ...item, workspace: workspace.id, source, connection: captureConnection(), readGeneration,
          label: [item.label, ...context].filter(Boolean).join(" · "),
          pinned: Boolean(terminal?.[0].pinned) });
      }
    }
  }
  return result.sort((a, b) => a.rank - b.rank || Number(b.pinned) - Number(a.pinned));
}

function renderRow(item, index) {
  const row = element("article");
  row.dataset.focusGroup = item.key;
  row.dataset.kind = item.kind;
  const open = button("", () => void activate(item));
  open.dataset.focusKey = "open";
  open.id = "inbox-open-" + index;
  open.append(element("small", item.source), element("strong", item.label), element("span", item.reason));
  if (item.pane) open.title = item.pane;
  row.append(open);
  if (item.kind === "completion" || item.alert === "done") {
    row.append(button("Mark read", () => {
      if (!current(item)) return;
      markRead(item);
      render();
    }));
  }
  if (canPin && item.kind === "pane" && !item.exited) {
    row.append(button(item.pinned ? "Unpin" : "Pin", () => void pin(item), "terminal.set_pinned"));
  }
  for (const action of [...row.children].slice(1)) action.setAttribute("aria-describedby", open.id);
  return row;
}

function highlight(key) {
  selected = key;
  for (const row of list.children) {
    if (row.dataset.focusGroup === key) row.firstElementChild.setAttribute("aria-current", "true");
    else row.firstElementChild.removeAttribute("aria-current");
  }
}

function loseSelection() {
  clearedBy = "removal";
  highlight(null);
  status.textContent = unavailable;
}

function render() {
  renderRail();
  if (!dialog.open) return;
  visible = rows();
  stableList(list, JSON.stringify([canPin, visible]), () => visible.map(renderRow), "button", query);
  if (selected && !visible.some(({ key }) => key === selected)) {
    if (hasRead(selected)) {
      clearedBy = "read";
      highlight(null);
    } else loseSelection();
  }
  if (!clearedBy) highlight(selected ?? visible[0]?.key);
  if (!dialog.dataset.busy && clearedBy !== "removal") {
    status.textContent = dialog.ariaBusy === "true" ? "Checking workspaces…" :
      visible.length ? "" : query.value ? "No matching agents" : "No agents need you";
  }
  const entries = [...sidebarWorkspaces().values()];
  byId("inbox-errors").replaceChildren(...entries.filter(({ id }) => boards.get(id)?.incomplete)
    .map((workspace) => element("div", workspaceLabel(workspace, entries) + " · Some Board items are unavailable")));
}

function current(item) {
  return dialog.open && item.readGeneration === readGeneration &&
    item.connection === captureConnection() && visible.some(({ key }) => key === item.key);
}

async function pin(item) {
  if (!current(item) || dialog.dataset.busy) return;
  dialog.dataset.busy = "true";
  try {
    await execute("terminal.set_pinned", { workspace_id: item.workspace, pane_id: item.pane, pinned: !item.pinned });
    await refreshWorkspace(true);
  } catch (error) {
    status.textContent = error.message;
  } finally {
    delete dialog.dataset.busy;
  }
}

function review(item, view) {
  showAgentBoard(false, view);
  const board = currentBoardView();
  if (item.kind === "completion") {
    openResultDetails(board, item.sequence);
    if (board.resultDetail === item.sequence) markRead(item);
  } else if (item.kind === "task" || item.kind === "revision" || item.kind === "recovery") {
    openAttention(board, item.key, { keys: [item.key] });
  } else {
    // Some primary actions dismiss a question or change state. Only focus them.
    const row = [...byId("board-attention-list").children].find((node) => node.dataset.focusGroup === item.key);
    (row?.querySelector("button:enabled") ?? byId("board-heading")).focus();
  }
}

async function activate(item, alertCurrent) {
  if (dialog.dataset.busy) return;
  dialog.dataset.busy = "true";
  const ticket = visit;
  const generation = readGeneration;
  const navigation = captureTerminalNavigation(session.workspaceId);
  const valid = () => alertCurrent ? alertCurrent() && navigation() && !document.querySelector("dialog[open]") &&
    item.connection === captureConnection() : current(item);
  try {
    if (!valid()) throw new Error(unavailable);
    const workspace = await read("workspace.state", item.workspace, "WorkspaceResolved", item.connection);
    if (workspace.id !== item.workspace) throw new Error(unavailable);
    const view = item.kind === "pane" ? null : await snapshot(workspace, item.connection);
    const matches = view ? view.state && boardItems(view).some(({ key, pane }) => key === item.key && pane === item.pane)
      : workspace.panes.some((pane) => pane.workspace_id === workspace.id && paneItem(pane)?.key === item.key);
    const prepared = !view && matches ? await terminalTasks.forSelection(item.workspace) : null;
    if (!matches || ticket !== visit || !valid() || !sidebarWorkspaces().has(item.workspace)) {
      throw new Error(unavailable);
    }
    if (prepared?.tasks?.parked.includes(item.pane)) {
      const message = "This terminal is parked. Restore it in Organize.";
      if (dialog.open) status.textContent = message;
      else announce(message, true);
      return;
    }
    selected = item.key;
    if (dialog.open) dialog.close();
    byId("workspace-views").append(back);
    if (!await selectInboxWorkspace(workspace, view ? null : item.pane, prepared)) return;
    if (generation !== readGeneration) return;
    if (view) review(item, view);
    else if (session.paneId === item.pane) {
      if (item.alert === "done") markRead(item);
      else dismissAlert(item.key);
      renderRail();
      focusTerminalCapture();
    }
  } catch {
    if (alertCurrent || !dialog.open) {
      announce("This pane or its status is no longer available.", true);
      void refreshWorkspace(true);
    } else if (dialog.open) {
      loseSelection();
      if (ticket === visit) void refreshWorkspace(true).then(() => scan());
    }
  } finally {
    delete dialog.dataset.busy;
  }
}

// Let a pass reach every workspace and finish pin discovery even when activity
// is continuous. A newer visit can start immediately and discards late replies.
function scan() {
  if (dialog.open) dialog.ariaBusy = "true";
  if (membership === null) return;
  if (activeScan?.visit === visit) {
    activeScan.again = true;
    return;
  }
  const pass = activeScan = { visit, again: false };
  void scanBoards(pass).finally(() => {
    if (pass !== activeScan || pass.visit !== visit) return;
    activeScan = null;
    if (pass.again) scan();
    else {
      dialog.ariaBusy = "false";
      render();
    }
  });
}

async function scanBoards(pass) {
  const connection = captureConnection();
  const valid = () => pass === activeScan && pass.visit === visit && connection === captureConnection();
  const pending = inboxWorkspaces();
  const supported = await request("/api/v2/actions").then(({ actions }) =>
    new Set(actions.map(({ id }) => id))).catch(() => new Set());
  async function worker() {
    while (pending.length && valid()) {
      const workspace = pending.shift();
      const full = dialog.open;
      // The persistent rail needs only current metadata. Reserve history and
      // plan reads for an explicit visit to the inbox.
      if (!full && !workspace.panes.some((pane) => paneItem(pane))) continue;
      const [view, automation] = await Promise.all([
        full ? snapshot(workspace, connection) : supported.has("agent.board")
          ? read("agent.board", workspace.id, "AgentBus", connection).then((state) => ({ state })).catch(() => ({})) : {},
        supported.has("automation.status") ? execute("automation.status", { workspace_id: workspace.id }).catch(() => null) : null,
      ]);
      if (!valid() || !sidebarWorkspaces().has(workspace.id)) continue;
      teams.set(workspace.id, { board: view.state && { participants: view.state.participants, tasks: view.state.tasks },
        helpers: automation?.helpers ?? [] });
      if (full && dialog.open) boards.set(workspace.id, { items: boardItems(view), incomplete: view.incomplete, historyLoaded: view.historyLoaded });
      render();
    }
  }
  await Promise.all([worker(), worker(), worker()]);
  if (!valid()) return;
  canPin = supported.has("terminal.set_pinned");
  const retained = new Set([...boards.values()].flatMap(({ items }) => items.map(({ key }) => key)));
  pruneReceipts(inboxWorkspaces(), retained);
  render();
}

export function jumpAgent(jump) {
  const agents = (dialog.open ? visible : rows()).filter(({ kind }) => kind === "pane");
  const currentIndex = agents.findIndex((item) => item.workspace === session.workspaceId && item.pane === session.paneId);
  let index;
  if (jump === "next") index = currentIndex + 1 === agents.length ? 0 : currentIndex + 1;
  else if (jump === "previous") index = currentIndex <= 0 ? agents.length - 1 : currentIndex - 1;
  else index = jump - 1;
  const item = agents[index];
  if (!item) {
    const message = agents.length ? "No agent at that position" : "No matching agents";
    if (dialog.open) status.textContent = message;
    else announce(message);
    return;
  }
  void activate(item, dialog.open ? null : () => currentRailItem(item));
}

document.addEventListener("keydown", (event) => {
  if (event.isComposing || event.keyCode === 229 || !event.altKey || !event.shiftKey || event.ctrlKey || event.metaKey ||
      (!dialog.open && (isCopyMode() || document.querySelector("dialog[open]"))) ||
      (event.target !== query && event.target !== byId("terminal-capture") &&
        event.target instanceof Element && event.target.closest("input, textarea, select, [contenteditable]"))) return;
  const jump = event.key === "PageDown" ? "next" : event.key === "PageUp" ? "previous" :
    /^Digit[1-9]$/.test(event.code) ? Number(event.code.at(-1)) : null;
  if (!jump) return;
  event.preventDefault();
  event.stopPropagation();
  if (!event.repeat) jumpAgent(jump);
}, { capture: true });

export function openInbox() {
  ++visit;
  if (clearedBy === "removal") clearedBy = null;
  showDialog("agent-inbox");
  query.focus();
  query.select();
  status.textContent = "";
  void scan();
  void syncReads();
  render();
}

on("inbox-query", "input", () => {
  clearedBy = null;
  selected = null;
  render();
});
on("inbox-results", "focusin", (event) => {
  if (clearedBy === "removal") status.textContent = "";
  clearedBy = null;
  highlight(event.target.closest("article").dataset.focusGroup);
});
dialog.addEventListener("keydown", (event) => {
  if (event.target === keyField || event.isComposing || event.altKey || event.ctrlKey || event.metaKey || !visible.length) return;
  if (event.key === "Enter" && event.target === query) {
    event.preventDefault();
    const item = visible.find(({ key }) => key === selected);
    if (item) void activate(item);
  }
  if (!["ArrowUp", "ArrowDown"].includes(event.key)) return;
  event.preventDefault();
  const index = visible.findIndex(({ key }) => key === selected);
  const down = event.key === "ArrowDown";
  const next = index < 0 ? (down ? 0 : visible.length - 1) : (index + (down ? 1 : -1) + visible.length) % visible.length;
  list.children[next].firstElementChild.focus();
});
document.addEventListener("workbench:workspace", () => {
  // Board availability also changes without an agent/team action, for
  // example when a terminal exits or starts waiting for approval.
  const entries = inboxWorkspaces();
  const signature = JSON.stringify(entries.map(({ id, panes }) =>
    [id, panes.filter((pane) => pane.role === "agent" || pane.program_status).map((pane) =>
      [pane.id, pane.agent_state, typeof pane.status === "string" && pane.status !== "exited"])]));
  if (membership !== signature) {
    membership = signature;
    for (const cache of [boards, teams]) {
      for (const id of cache.keys()) if (!sidebarWorkspaces().has(id)) cache.delete(id);
    }
    void scan();
  }
  pruneReceipts(entries);
  syncAlerts(entries, rows({ alertsOnly: true, entries }).filter((item) => !hasRead(item.key)), activate);
  render();
});
document.addEventListener("workbench:events", ({ detail }) => {
  if (detail.cursor?.epoch === session.daemonEpoch) void syncReads(true);
  if (detail.gap || detail.events.some(({ action }) => /^(agent|team|automation)\./.test(action))) void scan();
});
document.addEventListener("workbench:workspace-unavailable", () => {
  if (!dialog.open) return;
  dialog.ariaBusy = "false";
  status.textContent = "Cannot load workspaces. Check the daemon connection.";
});
document.addEventListener("workbench:connection", () => {
  ++visit;
  membership = null;
  boards.clear();
  teams.clear();
  clearAlerts();
  canPin = false;
  signOut(personalKey ? "Daemon changed. Sign in again to share reads." : undefined);
});
