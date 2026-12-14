import { attentionItems, openAttention } from "./workbench-agent-attention.js";
import { currentBoardView, showAgentBoard } from "./workbench-agent-board.js";
import { boardEvents, emptyEventPage } from "./workbench-agent-model.js";
import { openResultDetails } from "./workbench-agent-conversation.js";
import { button, byId, element, on, stableList, storageGet, storageSet } from "./workbench-ui.js";
import { workspaceGroups, workspaceLabel } from "./workbench-workspace-rail-model.js";
import {
  captureConnection, execute, focusTerminalCapture, labeledPanes, refreshWorkspace, request, rpc,
  selectInboxWorkspace, session, showDialog, sidebarWorkspaces,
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
const viewed = loadReceipts();
function saveReceipts() {
  storageSet(sessionStorage, receiptKey, JSON.stringify([...viewed]));
}

function markRead(item) {
  if (selected === item.key) {
    clearedBy = "read";
    selected = null;
  }
  viewed.set(item.key, item.workspace);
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
  if (pane.role !== "agent" || typeof pane.status !== "string" || pane.status === "exited") return null;
  const state = pane.agent_state;
  if (!state) return null;
  const [rank, reason] = {
    waiting_for_approval: [0, "Waiting for approval"], error: [1, "Error"],
    thinking: [3, "Working"], idle: [4, "Idle"],
  }[state] ?? [4, "Idle"];
  return { kind: "pane", rank, label, reason, pane: pane.id,
    key: JSON.stringify([pane.workspace_id, "pane", pane.id, state]) };
}

function boardItems(view) {
  if (!view.state) return [];
  const items = attentionItems(view).filter(({ kind }) => kind !== "waiting")
    .map(({ key, kind, label, reason, pane }) => ({ key, kind, label, reason, pane, rank: 0 }));
  for (const event of boardEvents(view).reverse()) {
    if (event.kind !== "task_finished" || event.outcome !== "completed") continue;
    items.push({ kind: "completion", rank: 2, sequence: event.sequence, label: "Completed · " + event.name,
      reason: event.result.split("\n", 1)[0].slice(0, 180), key: JSON.stringify([view.workspace, "completion", event.sequence, event.task]) });
  }
  return items;
}

function rows() {
  if (membership === null) return [];
  const entries = [...sidebarWorkspaces().values()];
  const filter = query.value.trim().toLowerCase();
  const result = [];
  for (const [project, group] of workspaceGroups(entries)) {
    for (const workspace of group) {
      const location = workspace.project?.repository ?? workspace.root_dir;
      const source = [project || location, workspaceLabel(workspace, entries)].filter(Boolean).join(" · ");
      const panes = labeledPanes(workspace.panes).filter(([pane]) => pane.workspace_id === workspace.id);
      const items = panes.map(([pane, label]) => paneItem(pane, label)).filter(Boolean);
      for (const item of [...(boards.get(workspace.id)?.items ?? []), ...items]) {
        if (item.kind === "completion" && viewed.has(item.key)) continue;
        const terminal = panes.find(([pane]) => pane.id === item.pane);
        const search = [source, location, item.label, item.reason, terminal?.[1], item.pane].join(" ");
        if (!search.toLowerCase().includes(filter)) continue;
        result.push({ ...item, workspace: workspace.id, source, connection: captureConnection(),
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
  if (item.kind === "completion") {
    row.append(button("Mark read", () => {
      if (!current(item)) return;
      markRead(item);
      render();
    }));
  }
  if (canPin && item.kind === "pane") {
    row.append(button(item.pinned ? "Unpin" : "Pin", () => void pin(item), "terminal.set_pinned"));
  }
  if (row.children.length > 1) row.lastElementChild.setAttribute("aria-describedby", open.id);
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
  if (!dialog.open) return;
  visible = rows();
  stableList(list, JSON.stringify([canPin, visible]), () => visible.map(renderRow), "button", query);
  if (selected && !visible.some(({ key }) => key === selected)) loseSelection();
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
  return dialog.open && item.connection === captureConnection() && visible.some(({ key }) => key === item.key);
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

async function activate(item) {
  if (dialog.dataset.busy) return;
  dialog.dataset.busy = "true";
  const ticket = visit;
  try {
    if (!current(item)) throw new Error(unavailable);
    const workspace = await read("workspace.state", item.workspace, "WorkspaceResolved", item.connection);
    if (workspace.id !== item.workspace) throw new Error(unavailable);
    const view = item.kind === "pane" ? null : await snapshot(workspace, item.connection);
    const matches = view ? view.state && boardItems(view).some(({ key, pane }) => key === item.key && pane === item.pane)
      : workspace.panes.some((pane) => pane.workspace_id === workspace.id && paneItem(pane)?.key === item.key);
    if (!matches || ticket !== visit || !current(item) || !sidebarWorkspaces().has(item.workspace)) {
      throw new Error(unavailable);
    }
    selected = item.key;
    dialog.close();
    byId("workspace-views").append(back);
    selectInboxWorkspace(workspace, view ? null : item.pane);
    if (view) review(item, view);
    else focusTerminalCapture();
  } catch {
    if (dialog.open) {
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
  if (!dialog.open) return;
  dialog.ariaBusy = "true";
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
  const valid = () => dialog.open && pass === activeScan && pass.visit === visit && connection === captureConnection();
  const pending = [...sidebarWorkspaces().values()];
  const discovery = request("/api/v2/actions").then(({ actions }) =>
    actions.some(({ id }) => id === "terminal.set_pinned")).catch(() => false);
  async function worker() {
    while (pending.length && valid()) {
      const workspace = pending.shift();
      const view = await snapshot(workspace, connection);
      if (!valid() || !sidebarWorkspaces().has(workspace.id)) continue;
      boards.set(workspace.id, { items: boardItems(view), incomplete: view.incomplete, historyLoaded: view.historyLoaded });
      render();
    }
  }
  await Promise.all([worker(), worker(), worker()]);
  const supported = await discovery;
  if (!valid()) return;
  canPin = supported;
  const retained = new Set([...boards.values()].flatMap(({ items }) => items.map(({ key }) => key)));
  for (const [key, workspace] of viewed) {
    const board = boards.get(workspace);
    if (!sidebarWorkspaces().has(workspace) || (board?.historyLoaded && !retained.has(key))) viewed.delete(key);
  }
  saveReceipts();
  render();
}

export function openInbox() {
  ++visit;
  if (clearedBy === "removal") clearedBy = null;
  showDialog("agent-inbox");
  query.focus();
  query.select();
  status.textContent = "";
  void scan();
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
  if (event.isComposing || event.altKey || event.ctrlKey || event.metaKey || !visible.length) return;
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
  const signature = JSON.stringify([...sidebarWorkspaces().values()].map(({ id, panes }) =>
    [id, panes.filter((pane) => pane.role === "agent").map((pane) =>
      [pane.id, pane.agent_state, typeof pane.status === "string" && pane.status !== "exited"])]));
  if (membership !== signature) {
    membership = signature;
    for (const id of boards.keys()) if (!sidebarWorkspaces().has(id)) boards.delete(id);
    void scan();
  }
  render();
});
document.addEventListener("workbench:events", ({ detail }) => {
  if (detail.gap || detail.events.some(({ action }) => /^(agent|team)\./.test(action))) void scan();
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
  canPin = false;
  render();
});
