import { workspaceCache } from "./workbench-session.js";
import { button, byId, element, on, stableList, storageGet, storageSet } from "./workbench-ui.js";
import {
  actionRpc, announce, captureTerminalHistoryRequest, captureTerminalNavigation, currentTerminalGrid,
  focusTerminalCapture, paneSummary, roleLabels, screen, session, setPane, showDialog, showTerminalRow,
  showTerminalSurface, viewport,
} from "./workbench.js";
import { workspaceStatusLevels } from "./workbench-workspace-rail-model.js";

const journalReplays = workspaceCache();
let journal;
let journalSelection;
function isCurrentJournal(view) {
  return view === journal && view.workspace === session.workspaceId &&
    view.generation === session.workspaceGeneration && byId("workspace-journal").open;
}
function renderJournal(view) {
  const list = byId("journal-list");
  const { cursor, entries } = view.replay;
  const rows = entries.slice().reverse().map((entry) => {
    const [kind, data] = activityKind(entry);
    return {
      entry, kind, data,
      key: JSON.stringify([cursor?.epoch, entry.seq]),
      canOpen: Boolean(data?.pane_id && paneSummary(data.pane_id)),
    };
  });
  const active = document.activeElement;
  const focusedRow = list.contains(active) && active.matches("button");
  const signature = JSON.stringify([view.workspace, rows.map(({ key, canOpen }) => [key, canOpen])]);
  stableList(list, signature, () => rows.map((row) => activityRow(view, row)),
    "button", rows.length ? list : byId("refresh-journal"));
  if (active === list && !rows.length) byId("refresh-journal").focus();
  const replacement = document.activeElement;
  if (focusedRow && replacement !== active && list.contains(replacement) && replacement.matches("button")) {
    replacement.scrollIntoView({ block: "nearest" });
  }
}
function journalReplay(workspace) {
  return journalReplays.getOrCreate(workspace, () => ({ cursor: null, entries: [], seed: null }));
}
async function readJournalPage(workspace, after) {
  const page = await actionRpc("workspace.activity", { workspace_id: workspace, after }, "Activity");
  if (page.workspace_id !== workspace || !page.cursor) throw new Error("Unexpected workspace activity response. Try again.");
  return page;
}
function seedJournalCursor(workspace, replay) {
  replay.seed ??= readJournalPage(workspace, null).then(({ cursor }) => {
    replay.cursor = cursor;
    return cursor;
  }).finally(() => { replay.seed = null; });
  return replay.seed;
}
function observeJournalWorkspace(workspace) {
  const replay = journalReplay(workspace);
  if (!replay.cursor && !replay.seed) {
    void seedJournalCursor(workspace, replay).catch(() => {
      // A later observation or an explicit Activity read can retry.
    });
  }
}
function showJournal() {
  if (!session.workspaceId) return;
  const replay = journalReplay(session.workspaceId);
  journal = { workspace: session.workspaceId, generation: session.workspaceGeneration, replay, loading: false };
  delete byId("journal-list").dataset.signature;
  renderJournal(journal);
  byId("journal-status").textContent = "Loading workspace activity…";
  showDialog("workspace-journal");
  void refreshJournal();
}
on("open-activity", "click", showJournal);
on("refresh-journal", "click", () => void refreshJournal());
async function refreshJournal() {
  const expected = journal;
  if (!expected || !isCurrentJournal(expected) || expected.loading) return;
  const { replay } = expected;
  expected.loading = true;
  try {
    const replayFromBaseline = Boolean(replay.cursor || replay.seed);
    if (!replay.cursor) await seedJournalCursor(expected.workspace, replay);
    if (!isCurrentJournal(expected)) return;
    let gap = false;
    if (replayFromBaseline) {
      const page = await readJournalPage(expected.workspace, replay.cursor);
      if (!isCurrentJournal(expected)) return;
      gap = page.gap;
      replay.cursor = page.cursor;
      replay.entries = [...(gap ? [] : replay.entries), ...page.entries].slice(-250);
    }
    renderJournal(expected);
    byId("journal-status").textContent = gap ? "Earlier activity is no longer available. Showing the latest retained entries." :
      !replay.entries.length ? "This workspace has no recorded activity." : "";
  } catch (error) {
    if (isCurrentJournal(expected)) byId("journal-status").textContent = error.message;
  } finally { expected.loading = false; }
}
// The journal and the recap word activity as the desktop does: proto `ActivityKind::journal_text`
// and its `Display`. Placeholders name fields of the entry; {role} and {level} show their labels.
const agentActivityLabels = {
  idle: "Agent became idle", thinking: "Agent started thinking",
  waiting_for_approval: "Check agent · approval signal", error: "Agent reported an error",
};
const journalActivityText = new Map([
  ["AgentOutput", "Agent output · Row {row}"],
  ["Command", "{role} command · exit {exit_code}"],
  ["Exit", "{role} exited · code {exit_code}"],
  ["ExitWithoutCode", "{role} exited"],
  ["Ports", "Bound ports · {bound}"],
  ["Containers", "Containers · {total} total, {unhealthy} unhealthy"],
  ["Git", "Git status changed"],
  ["External", "External status · {level}"],
  ["ExternalCleared", "External status cleared"]
]);
const recapActivityText = new Map([
  ["AgentOutput", "Agent pane produced output"],
  ["Ports", "Ports changed · {bound} bound"],
  ["Containers", "Containers · {total} reported, {unhealthy} unhealthy"]
]);
function activityText(templates, kind, data) {
  if (kind === "Agent") return agentActivityLabels[data.state] ?? "Agent state · " + data.state.replaceAll("_", " ");
  const key = kind === "Exit" && data.exit_code == null ? "ExitWithoutCode" : kind;
  const template = templates.get(key) ?? journalActivityText.get(key);
  if (template == null) return "Workspace updated";
  return template.replaceAll(/\{(\w+)\}/g, (_, field) => {
    if (field === "role") return roleLabels[data.role];
    if (field === "row") return String(data.abs_row + 1);
    if (field === "level") return workspaceStatusLevels[data.level] ?? data.level;
    return String(data[field]);
  });
}
function describeActivity(kind, data) {
  return activityText(journalActivityText, kind, data);
}

const recapCursors = workspaceCache();
let recapVisit;
function recapCursorKey(workspace) {
  return "daedalus.browser.recap." + workspace;
}
function recapCursor(workspace) {
  const cached = recapCursors.get(workspace);
  if (cached) return cached;
  try {
    const cursor = JSON.parse(storageGet(localStorage, recapCursorKey(workspace)));
    if (typeof cursor?.epoch === "string" && Number.isSafeInteger(cursor.seq) && cursor.seq >= 0) return cursor;
  } catch { /* An unreadable cursor can be re-established on this visit. */ }
  return null;
}
function isCurrentRecap(visit) {
  return recapVisit === visit && session.activeWorkspace?.id === visit.workspace && session.workspaceId === visit.workspace &&
    session.workspaceGeneration === visit.generation && session.daemonEpoch === visit.epoch && !document.hidden && document.hasFocus();
}
function syncWorkspaceRecap(workspace) {
  const section = byId("workspace-recap");
  if (!workspace || workspace.id !== session.workspaceId) {
    recapVisit = null;
    section.hidden = true;
    return;
  }
  if (document.hidden || !document.hasFocus()) {
    recapVisit = null;
    section.hidden = section.dataset.workspace !== workspace.id;
    return;
  }
  if (!recapVisit || !isCurrentRecap(recapVisit)) {
    recapVisit = { workspace: workspace.id, generation: session.workspaceGeneration, epoch: session.daemonEpoch,
      cursor: recapCursor(workspace.id), initial: true, loading: false, nextRead: 0, updates: 0 };
    byId("workspace-recap-entries").replaceChildren();
    byId("workspace-recap-status").textContent = "Reading workspace activity…";
    section.dataset.workspace = workspace.id;
    section.hidden = false;
  }
  if (!recapVisit.loading && performance.now() >= recapVisit.nextRead) void refreshWorkspaceRecap(recapVisit);
}
async function refreshWorkspaceRecap(visit) {
  visit.loading = true;
  try {
    const first = !visit.cursor;
    const replay = journalReplay(visit.workspace);
    // Both surfaces can share the first read. Each advances its own cursor afterwards.
    const page = first ? {
      cursor: replay.cursor ?? await seedJournalCursor(visit.workspace, replay), entries: [], gap: false,
    } : await readJournalPage(visit.workspace, visit.cursor);
    if (!isCurrentRecap(visit)) return;
    if (visit.initial || page.gap) {
      renderWorkspaceRecap(visit, page, first);
      visit.updates = 0;
    } else {
      visit.updates += page.entries.length;
    }
    visit.initial = false;
    visit.cursor = page.cursor;
    if (!recapCursors.set(visit.workspace, page.cursor)) return;
    storageSet(localStorage, recapCursorKey(visit.workspace), JSON.stringify(page.cursor));
    byId("workspace-recap-status").textContent = visit.updates ? "New activity · " + visit.updates + " updates" : "";
  } catch {
    if (isCurrentRecap(visit)) byId("workspace-recap-status").textContent = "Activity unavailable · will retry";
  } finally {
    visit.loading = false;
    visit.nextRead = performance.now() + 5000;
  }
}
function activityKind(entry) {
  return typeof entry.kind === "string" ? [entry.kind, {}] : Object.entries(entry.kind)[0];
}
function describeRecap(kind, data) {
  return activityText(recapActivityText, kind, data);
}
function renderWorkspaceRecap(visit, { entries, gap }, first) {
  const latest = entries.slice().reverse().map(activityKind);
  const output = latest.find(([kind]) => kind === "AgentOutput");
  const rows = gap ? [element("li", "Update gap · partial history")] : [];
  const seen = new Set();
  for (const [kind, data] of [...(output ? [output] : []), ...latest.filter(([kind]) => kind !== "AgentOutput")]) {
    const label = describeRecap(kind, data);
    const key = JSON.stringify([label, data.pane_id]);
    if (seen.has(key)) continue;
    seen.add(key);
    const item = element("li");
    if (data.pane_id && paneSummary(data.pane_id)) {
      const opener = button(label, () => {
        if (isCurrentRecap(visit)) openRecordedActivity(visit.workspace, kind, data);
      }, "terminal.scrollback");
      opener.className = "rail-icon";
      opener.dataset.icon = "activity";
      item.append(opener);
    } else {
      item.textContent = label;
    }
    rows.push(item);
    if (seen.size === 4) break;
  }
  if (!rows.length) rows.push(element("li", first ? "First visit" : "No changes observed while away"));
  byId("workspace-recap-entries").replaceChildren(...rows);
}
function activityRow(view, { entry, kind, data, key, canOpen }) {
  const item = element("li");
  const time = element("time", new Date(entry.at_ms).toLocaleString());
  time.dateTime = new Date(entry.at_ms).toISOString();
  item.append(time, document.createTextNode(" · " + describeActivity(kind, data)));
  if (canOpen) {
    const action = button(kind === "AgentOutput" ? "View recorded output" : "Focus terminal", () => {
      if (!isCurrentJournal(view) || !paneSummary(data.pane_id)) return;
      byId("workspace-journal").close();
      openRecordedActivity(view.workspace, kind, data);
    }, "terminal.scrollback");
    action.dataset.focusKey = key;
    item.append(document.createTextNode(" "), action);
  }
  return item;
}
function openRecordedActivity(workspace, kind, data) {
  if (workspace !== session.workspaceId || !paneSummary(data.pane_id)) return;
  showTerminalSurface();
  setPane(data.pane_id);
  if (session.paneId !== data.pane_id) return;
  journalSelection = kind === "AgentOutput" ? {
    target: data.pane_id, row: data.abs_row, history: data.history_generation,
    isCurrent: captureTerminalNavigation(workspace),
  } : null;
  void applyJournalSelection();
  focusTerminalCapture();
}
async function applyJournalSelection() {
  const selected = journalSelection;
  if (!selected) return;
  if (!selected.isCurrent() || selected.target !== session.paneId) {
    journalSelection = null;
    return;
  }
  const grid = currentTerminalGrid();
  if (!grid) return;
  journalSelection = null;
  if (selected.history !== grid.history_generation) {
    announce("The terminal no longer retains that output.", true);
    return;
  }
  const isCurrent = () => selected.isCurrent() && session.paneId === selected.target && currentTerminalGrid()?.history_generation === selected.history;
  const showing = showTerminalRow(selected.row, isCurrent, true);
  const historyRequestIsCurrent = captureTerminalHistoryRequest();
  if (!(await showing) || !isCurrent() || !historyRequestIsCurrent()) return;
  const row = screen.querySelector('[data-row="' + selected.row + '"]');
  if (row) {
    const bounds = row.getBoundingClientRect();
    viewport.scrollTop += bounds.top - viewport.getBoundingClientRect().top -
      (viewport.clientHeight - bounds.height) / 2;
  }
}
document.addEventListener("workbench:grid", applyJournalSelection);
document.addEventListener("workbench:pane", () => {
  if (journalSelection && !journalSelection.isCurrent()) journalSelection = null;
});
document.addEventListener("workbench:workspace", ({ detail }) => {
  if (detail?.id === session.workspaceId && session.workspaceId) observeJournalWorkspace(session.workspaceId);
  syncWorkspaceRecap(detail);
  if (journal && byId("workspace-journal").open) {
    if (isCurrentJournal(journal)) renderJournal(journal);
    else byId("workspace-journal").close();
  }
});
document.addEventListener("visibilitychange", () => syncWorkspaceRecap(session.activeWorkspace));
window.addEventListener("focus", () => syncWorkspaceRecap(session.activeWorkspace));
window.addEventListener("blur", () => { recapVisit = null; });

export { syncWorkspaceRecap };
