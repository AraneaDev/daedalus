import {
  DISPATCH_DESCRIPTION, REGION_CONVERSATION, REGION_DRAWER, REGION_NEEDS_YOU, REGION_TEAM, REGION_WORK, SETUP_STEPS,
  TEAM_REFRESHED, TEAM_REFRESHING, goalLine, teamRefreshFailed,
  ACTIVITY_REFRESH_FAILED, boardRefreshFailed,
} from "./workbench-agent-board-copy.js";
import {
  boardParticipants, dispatchLabel, emptyEventPage, member, onlineMembers, orchestrator, proposalById,
  requireBoard, taskById,
} from "./workbench-agent-model.js";
import { syncWidgetActionProgress } from "./workbench-settings.js";
import { cancelTreeDrag, currentSplitValues, drawSplitValues, stopSplitDrag } from "./workbench-split-layout.js";
import { byId, on, scrollViewportWithKey } from "./workbench-ui.js";
import {
  actionRpc, captureConnection, dialogs, execute, focusTerminalCapture, invalidateTerminalNavigation, paneSummary,
  request, rpc, session, setPane,
} from "./workbench.js";

// The region names and the drawer's name come from the board copy, like the native board's. Needs
// you and Team head their regions with a count ("Needs you · 2", "Agents · 3"), so those two
// regions carry their names themselves.
for (const [id, label] of [["board-needs", REGION_NEEDS_YOU], ["board-team", REGION_TEAM]]) {
  byId(id).setAttribute("aria-label", label);
}
for (const [id, label] of [
  ["board-attention-heading", REGION_NEEDS_YOU], ["board-team-heading", REGION_TEAM],
  ["board-work-heading", REGION_WORK], ["board-conversation-heading", REGION_CONVERSATION],
]) byId(id).textContent = label;
byId("board-drawer").setAttribute("aria-label", REGION_DRAWER);
let boardView;
let planActions;
let operationActions;
let conversationActions;
let drawerActions;
let taskActions;
let attentionActions;
let teamActions;
let workActions;
let addTerminalActions;
let teamDialogActions;
let firstRunActions;

function startAgentBoard(plans, operations, conversation, drawer, tasks, attention, team, work, addTerminal, teams, firstRun) {
  planActions = plans;
  operationActions = operations;
  conversationActions = conversation;
  drawerActions = drawer;
  taskActions = tasks;
  attentionActions = attention;
  teamActions = team;
  workActions = work;
  addTerminalActions = addTerminal;
  teamDialogActions = teams;
  firstRunActions = firstRun;
}

function currentBoardView() {
  return boardView;
}

function captureBoardVisit() {
  const visit = boardView;
  return () => visit === boardView;
}
const isCurrentBoard = (view) => view === boardView && view.workspace === session.workspaceId &&
  view.generation === session.workspaceGeneration;
const agentRead = (view, action, fields = {}) =>
  actionRpc(action, { workspace_id: view.workspace, ...fields }, "AgentBus");
function boardStatus(message, failed = false, source = "") {
  const notice = byId("board-status");
  notice.dataset.source = source;
  notice.toggleAttribute("data-error", failed);
  notice.setAttribute("aria-live", failed ? "assertive" : "polite");
  if (notice.textContent !== message) notice.textContent = message;
}
// A routine confirmation clears itself after a few seconds; errors and warnings stay until replaced.
const ROUTINE_NOTICE_MS = 5000;
let routineNoticeTimer = 0;
function fadeRoutineNotice(message) {
  clearTimeout(routineNoticeTimer);
  routineNoticeTimer = setTimeout(() => {
    if (byId("board-status").textContent === message) boardStatus("");
  }, ROUTINE_NOTICE_MS);
}
function clearBoardStatus(source) {
  if (byId("board-status").dataset.source === source) boardStatus("");
}

let terminalBoardVisit = null;

function isCurrentTerminalVisit(visit) {
  return visit && visit.workspace === session.workspaceId && visit.generation === session.workspaceGeneration;
}

function renderTerminalBoardContext() {
  const cue = byId("terminal-board-context");
  const visit = terminalBoardVisit;
  const text = isCurrentTerminalVisit(visit) && visit.pane === session.paneId && paneSummary()?.role === "agent"
    ? visit.context : "";
  cue.textContent = text;
  cue.title = text;
  cue.hidden = !text;
}

// The work region keeps its place while a task drawer or a terminal visit comes and goes.
function boardListAnchor() {
  const port = byId("board-work");
  const top = port.getBoundingClientRect().top;
  const entry = [...port.querySelectorAll("[data-focus-group]")].find((item) => {
    const rect = item.getBoundingClientRect();
    return rect.height > 0 && rect.bottom > top && rect.top < top + port.clientHeight;
  });
  return { key: entry?.dataset.focusGroup, offset: entry ? entry.getBoundingClientRect().top - top : 0,
    scroll: port.scrollTop };
}

function restoreBoardListAnchor(anchor) {
  if (!anchor) return;
  const port = byId("board-work");
  const entry = [...port.querySelectorAll("[data-focus-group]")].find((item) =>
    item.dataset.focusGroup === anchor.key && item.getClientRects().length);
  port.scrollTop = entry
    ? port.scrollTop + entry.getBoundingClientRect().top - port.getBoundingClientRect().top - anchor.offset
    : anchor.scroll;
}

function restoreTerminalBoardVisit(view) {
  const visit = view.terminalReturn;
  if (!visit || !isCurrentTerminalVisit(visit)) return;
  view.terminalReturn = null;
  restoreBoardListAnchor(visit.anchor);
  const task = taskById(view, visit.task);
  if (task && (proposalById(view, task.id) || !view.filter || view.filter === task.to)) {
    const origin = proposalById(view, task.id) ? visit.attentionOrigin : null;
    taskActions.showTaskDetails(view, task.id, origin);
    view.detailsAnchor = visit.anchor;
    byId("board-drawer-body").scrollTop = visit.inspectorScroll;
    return;
  }
  if (visit.task) {
    const card = byId("board-agent-cards").querySelector(`[data-focus-group="${CSS.escape(view.filter)}"] .board-card-body`);
    (view.filter && card ? card : boardRegionFocus()).focus({ preventScroll: true });
  }
}

document.addEventListener("workbench:pane", renderTerminalBoardContext);
document.addEventListener("workbench:workspace", renderTerminalBoardContext);

function showWorkbenchView(board) {
  byId("terminals-view").hidden = board;
  byId("agent-board").hidden = !board;
  for (const [id, current] of [["open-board", board], ["back-to-terminals", !board]]) {
    const control = byId(id);
    if (current) control.setAttribute("aria-current", "page");
    else control.removeAttribute("aria-current");
  }
  document.dispatchEvent(new Event("workbench:view"));
}

document.addEventListener("workbench:workspace-pending", () => {
  terminalBoardVisit = null;
  renderTerminalBoardContext();
  if (!boardView) return;
  byId("agent-board").setAttribute("data-switching-workspace", "");
  boardStatus("Switching workspace…");
});
document.addEventListener("workbench:workspace-unavailable", () => {
  if (boardView && !isCurrentBoard(boardView)) {
    boardStatus("Could not load the workspace. Select a workspace or refresh from the workspace rail.", true);
  }
});

function showAgentBoard(focus = true, snapshot = null) {
  if (!session.workspaceId || session.activeWorkspace?.id !== session.workspaceId) return;
  if (boardView && isCurrentBoard(boardView)) {
    if (focus) byId("board-heading").focus();
    return;
  }
  const terminalReturn = isCurrentTerminalVisit(terminalBoardVisit) ? terminalBoardVisit : null;
  terminalBoardVisit = null;
  renderTerminalBoardContext();
  const view = boardView = {
    terminalReturn,
    workspace: session.workspaceId, generation: session.workspaceGeneration, state: null,
    timeline: emptyEventPage(), timelineResults: new Map(), conversation: null,
    filter: terminalReturn?.filter ?? "", details: null, resultDetail: null, operation: null, agentDrawer: null,
    plans: null, planError: "", planOverview: false, planSelection: planActions.planSelection(session.workspaceId),
  };
  cancelTreeDrag();
  if (stopSplitDrag()) drawSplitValues(currentSplitValues());
  showWorkbenchView(true);
  byId("agent-board").removeAttribute("data-switching-workspace");
  invalidateTerminalNavigation();
  syncWidgetActionProgress();
  byId("board-lead").textContent = "";
  byId("board-policy-chip").textContent = "";
  for (const id of ["board-policy-popover", "board-more-actions", "board-first-run", "board-start-dialog"]) byId(id).hidden = true;
  byId("board-content").removeAttribute("data-first-run");
  teamDialogActions.resetTeamHeader();
  renderDispatchEntry(view);
  for (const id of ["board-team-empty", "board-team-next", "board-add-terminal", "board-work-filter", "board-worktrees"]) {
    byId(id).hidden = true;
  }
  byId("board-team-heading").textContent = REGION_TEAM;
  byId("reload-board").removeAttribute("aria-disabled");
  teamStatus("");
  const lists = [
    "board-attention-list", "board-agent-cards", "board-conversation-agents", "board-feed",
    "board-drawer-content", "board-drawer-footer", "board-drawer-actions", "board-worktrees",
  ].map(byId);
  for (const list of [...lists, ...byId("board-columns").querySelectorAll(".board-column-cards")]) {
    list.replaceChildren();
    delete list.dataset.signature;
  }
  for (const heading of byId("board-columns").querySelectorAll("h4")) heading.textContent = "";
  drawerActions.renderPolicy(view);
  // Each workspace's conversation starts empty: no draft, no refusal, no status.
  byId("board-compose-text").value = "";
  for (const id of ["board-compose-error", "board-conversation-next"]) byId(id).hidden = true;
  byId("board-conversation-status").textContent = "";
  byId("board-operation").hidden = true;
  byId("board-operation-fields").replaceChildren();
  byId("board-operation-submit").removeAttribute("aria-disabled");
  taskActions.updateBoardPanel();
  planActions.updatePlanBoard(view);
  boardStatus("Loading Agent Board…");
  byId("board-policy-chip").hidden = true;
  renderGoalLine(view);
  attentionActions.renderAttention(view, boardActions);
  planActions.renderGoalEntry(view);
  if (focus) byId("board-heading").focus();
  if (snapshot) {
    // The inbox has already re-read and matched the exact decision or result.
    view.state = snapshot.state;
    view.timeline = snapshot.timeline;
    view.plans = snapshot.plans;
    view.needsExpanded = true;
    renderBoard(view, boardActions);
  }
  void refreshBoard(view, { explicit: true });
}
on("open-board", "click", () => showAgentBoard());
on("back-to-terminals", "click", () => leaveAgentBoard());

function leaveAgentBoard(pane, restoreFocus = true) {
  const view = boardView;
  if (!view) return;
  if (restoreFocus && pane && isCurrentBoard(view) && paneSummary(pane)) {
    const participant = boardParticipants(view).find((member) => member.pane === pane)?.name;
    const task = taskById(view, view.details);
    terminalBoardVisit = {
      workspace: view.workspace, generation: view.generation, pane,
      filter: view.filter, task: view.details, attentionOrigin: view.detailsAttentionOrigin,
      anchor: view.detailsAnchor ?? boardListAnchor(),
      inspectorScroll: byId("board-drawer-body").scrollTop,
      context: [participant, task?.to === participant ? task?.goal : ""].filter(Boolean).join(" · "),
    };
  }
  boardView = null;
  showWorkbenchView(false);
  if (!restoreFocus) return;
  if (pane && paneSummary(pane)) setPane(pane);
  renderTerminalBoardContext();
  if (session.paneId && (!pane || pane === session.paneId)) focusTerminalCapture();
  else (session.activeWorkspace ? byId("back-to-terminals") : byId("new-workspace")).focus();
}

// Where focus returns to when a dialog or confirmation closes: its opener when it is laid out,
// or "More actions" when the opener waits in that closed menu. Null when neither shows.
function openerFocus(opener) {
  const shown = (node) => node?.isConnected && node.getClientRects().length > 0 && !node.disabled;
  const more = byId("board-more-actions-button");
  if (opener?.hasAttribute?.("data-overflow") && byId("board-header-actions").contains(opener) && shown(more)) return more;
  return shown(opener) ? opener : null;
}

// Where focus goes when what held it goes away: the goal line when the board has goals,
// otherwise Refresh board, like the native board's `region_focus`.
function boardRegionFocus() {
  const goal = byId("board-goal-line");
  if (!goal.hidden) return goal;
  // Refresh board, or More actions where a narrow board moved it there.
  const reload = byId("reload-board");
  return reload.hasAttribute("data-overflow") ? byId("board-more-actions-button") : reload;
}

function renderGoalLine(view) {
  const line = byId("board-goal-line");
  const hadFocus = document.activeElement === line;
  line.hidden = !view.plans;
  line.textContent = goalLine(view.plans?.active ?? null);
  line.setAttribute("aria-expanded", String(Boolean(view.planOverview)));
  if (hadFocus && line.hidden) boardRegionFocus().focus({ preventScroll: true });
}

// One drawer at a time: opening one closes the others. The goal and agent drawers remember
// their opener so closing returns there; the task and result drawers return to their rows.
// The goal drawer opens on the active plan, or on the goals when there is none.
function openDrawer(view, drawer, opener = null, goalView = null) {
  if (!isCurrentBoard(view)) return;
  // A drawer that replaces the one Review opened ends that return: only the Review that opened
  // the drawer in front is returned to (`openAttentionPlan` sets it again after this).
  view.drawerAttention = null;
  // The goals come to the front of a New goal draft and keep it; other drawers replace the team dialog.
  if (drawer !== "start" && view.startDialog?.mode !== "new_goal") teamDialogActions.closeStartDialog(view, false);
  if (drawer !== "task") taskActions.closeTaskDetails(view, false);
  if (drawer !== "result") conversationActions.closeResultDetails(view, false);
  if (drawer !== "agent") drawerActions.closeAgentDrawer(view, false);
  if (drawer !== "goal" && view.planOverview) planActions.setPlanOverview(view, false, false);
  if (drawer === "goal") {
    view.drawerOpener = opener;
    const active = view.plans?.active;
    view.goalView = goalView ?? (active ? { kind: "plan", planId: active.id } : { kind: "history" });
    // The goals come to the front; an editor already open waits behind them, its draft kept.
    view.drawerFront = "goal";
    planActions.setPlanOverview(view, true);
  }
}
on("board-goal-line", "click", (event) => {
  const view = boardView;
  if (!view || !isCurrentBoard(view)) return;
  if (view.planOverview && (view.drawerFront === "goal" || !view.operation)) closeDrawer(view);
  else openDrawer(view, "goal", event.currentTarget);
});

// Closes what the drawer shows in front and returns focus to what opened it.
function closeDrawer(view) {
  if (view.startDialog && !view.operation) teamDialogActions.closeStartDialog(view);
  else if (view.planOverview && (view.drawerFront === "goal" || !view.operation)) {
    const opener = view.drawerOpener;
    const attention = view.drawerAttention;
    view.drawerOpener = null;
    view.drawerAttention = null;
    view.drawerFront = view.operation ? "operation" : null;
    planActions.setPlanOverview(view, false, false);
    // A drawer opened from Needs you returns focus to that row, as native restore_attention_focus.
    if (attention) attentionActions.focusAttention(view, attention);
    else (opener?.isConnected && opener.getClientRects().length ? opener : boardRegionFocus()).focus();
  } else if (view.operation) operationActions.backBoardOperation(view);
  else if (view.resultDetail !== null) conversationActions.closeResultDetails(view);
  else if (view.details) taskActions.closeTaskDetails(view);
  else if (view.agentDrawer) drawerActions.closeAgentDrawer(view);
}

on("agent-board", "keydown", (event) => {
  const { key, target } = event;
  if (event.defaultPrevented || event.isComposing || event.altKey || event.ctrlKey ||
      event.metaKey || event.shiftKey || !["PageUp", "PageDown", "Home", "End"].includes(key)) return;
  if (!boardView || !isCurrentBoard(boardView) || target.isContentEditable ||
      target.closest("input, select, textarea")) return;
  // The nearest part of the board that scrolls: an editor's fields, a list, a region of its own
  // or the column it shares. From the header, the work, or the drawer where it covers the board.
  const board = byId("agent-board");
  const scrolls = (node) => node.clientHeight && node.scrollHeight > node.clientHeight &&
    /auto|scroll/.test(getComputedStyle(node).overflowY);
  const nearest = (node) => {
    while (node && node !== board && !scrolls(node)) node = node.parentElement;
    return node === board ? null : node;
  };
  const work = byId("board-work");
  const viewport = target.closest("#board-operation") ? byId("board-operation-fields")
    : target.closest("#board-drawer") ? nearest(target) ?? byId("board-drawer-body")
      : nearest(target) ?? nearest(work.getClientRects().length ? work : byId("board-drawer-body"));
  if (!viewport || !scrolls(viewport)) return;
  event.preventDefault();
  scrollViewportWithKey(viewport, key);
});
function openBoardSetup(view, opener, goal = false) {
  if (!isCurrentBoard(view)) return;
  const step = boardSetupStep(view, goal);
  if (step.kind === "open") {
    document.dispatchEvent(new CustomEvent("workbench:board-open-agent", { detail: opener }));
    return;
  }
  if (step.kind === "register") {
    addTerminalActions.openAddTerminal(view, step.pane);
  } else if (step.kind === "choose") {
    // As natively, choosing makes the first online agent the orchestrator.
    const name = onlineMembers(view)[0]?.name;
    if (name) void writeBoard(view, "agent.select_orchestrator", () => {
      requireBoard(member(view, name)?.online, "This agent is offline.");
      return { name };
    }, () => "Orchestrator selected.");
  } else {
    const target = byId("board-agent-cards").querySelector('button[data-agent-action="agent.join"]');
    (target ?? boardRegionFocus()).focus();
  }
}

// Shows one agent's work, or everyone's with an empty name. Focus stays on that agent's card.
function filterWork(view, name) {
  if (!isCurrentBoard(view) || (name && !member(view, name))) return;
  const previous = view.filter;
  view.filter = name;
  if (view.details && !view.operation) taskActions.closeTaskDetails(view, false);
  renderBoardRegions(view);
  const card = byId("board-agent-cards").querySelector(`[data-focus-group="${CSS.escape(name || previous)}"] .board-card-body`);
  (card ?? boardRegionFocus()).focus({ preventScroll: true });
}

// The regions that read the board's events: the cards' state, the Needs you rows and the work.
function renderBoardRegions(view) {
  if (!isCurrentBoard(view) || !view.state) return;
  attentionActions.renderAttention(view, boardActions);
  teamActions.renderTeamColumn(view, boardActions);
  workActions.renderWork(view, boardActions);
}

// The ages on cards and rows read in minutes, so the regions redraw once a minute while the
// board is on screen, as the native board recomputes them on every frame.
setInterval(() => {
  if (boardView && !byId("agent-board").hidden && !document.hidden) renderBoardRegions(boardView);
}, 60_000);

// What the board views may do. Views call these; they never name the controller directly.
const boardActions = {
  boardRegionFocus, filterWork, leaveAgentBoard, writeBoard,
  closeTaskDetails: (view, focus) => taskActions.closeTaskDetails(view, focus),
  openAttention: (view, key, origin) => attentionActions.openAttention(view, key, origin),
  openPlanTask: (view, plan, task, opener) => planActions.openPlanTask(view, plan, task, opener),
  openResultDetails: (view, sequence) => conversationActions.openResultDetails(view, sequence),
  openAgentDrawer: (view, name, opener) => drawerActions.openAgentDrawer(view, name, opener),
  showConversationResults: (view, name) => conversationActions.showResults(view, name),
  showTaskDetails: (view, id, attentionOrigin) => taskActions.showTaskDetails(view, id, attentionOrigin),
};

function readBoard(view) {
  if (view.read) return view.read;
  view.lastRead = Date.now();
  view.read = agentRead(view, "agent.board").then((state) => {
    if (isCurrentBoard(view)) {
      view.state = state;
      renderBoard(view, boardActions);
      restoreTerminalBoardVisit(view);
      teamActions.readTeamWorktrees(view);
    }
  }).finally(() => { view.read = null; });
  return view.read;
}

async function refreshBoard(view, { explicit = false, fromButton = false } = {}) {
  if (!view || !isCurrentBoard(view) || view.writing) return;
  const checking = view.requireCheck;
  const refreshingTasks = fromButton;
  const planRefresh = planActions.readPlanBoard(view).then(() => true, () => false);
  try {
    await readBoard(view);
    if (!isCurrentBoard(view) || view.writing) return;
    clearBoardStatus("board-read");
    if (explicit && (checking === "plan" || refreshingTasks)) {
      const plansUpdated = await planRefresh;
      if (!isCurrentBoard(view) || view.writing) return;
      if (!plansUpdated && checking === "plan") {
        if (fromButton) boardStatus("Could not refresh goal plans. Try Refresh board again.", true);
        return;
      }
      if (!plansUpdated && !checking) {
        boardStatus("Tasks refreshed. Could not refresh goal plans.", true, "plan-read");
        return;
      }
    }
    if (!isCurrentBoard(view) || view.writing) return;
    // The conversation is always on screen, so its timeline refreshes with the board.
    const timeline = conversationActions.readTimeline(view, { explicit: fromButton });
    if (fromButton) {
      const updated = await timeline;
      if (!isCurrentBoard(view) || view.writing) return;
      if (!updated) {
        boardStatus(ACTIVITY_REFRESH_FAILED, true, "timeline-read");
        return;
      }
    }
    if (explicit) {
      if (checking && view.requireCheck === checking) {
        boardStatus("Board refreshed. Check the current assignments before taking another action.");
        view.requireCheck = false;
      } else if (!checking && !view.requireCheck) {
        boardStatus(fromButton ? "Board refreshed." : "");
        if (fromButton) fadeRoutineNotice("Board refreshed.");
      }
    }
    if (explicit) void readAgentList(view);
  } catch (error) {
    if (isCurrentBoard(view) && !view.writing && (fromButton || !view.requireCheck)) {
      boardStatus(fromButton ? boardRefreshFailed(error.message) : error.message, true, "board-read");
      // Without a board the Team column still fills from the roster, like the native board's.
      if (fromButton && !view.state) await readTeam(view);
    }
  }
}
on("reload-board", "click", async () => {
  const view = boardView;
  if (!view || !isCurrentBoard(view) || view.writing || view.refreshingFromButton) return;
  view.refreshingFromButton = true;
  byId("reload-board").setAttribute("aria-disabled", "true");
  boardStatus("Refreshing board…");
  try {
    await refreshBoard(view, { explicit: true, fromButton: true });
  } finally {
    view.refreshingFromButton = false;
    if (isCurrentBoard(view)) {
      byId("reload-board").removeAttribute("aria-disabled");
      if (byId("board-status").textContent === "Refreshing board…") boardStatus("");
    }
  }
});

function teamStatus(message, failed = false) {
  const notice = byId("board-team-status");
  notice.toggleAttribute("data-error", failed);
  notice.setAttribute("aria-live", failed ? "assertive" : "polite");
  if (notice.textContent !== message) notice.textContent = message;
}

function readAgentList(view, explicit = false) {
  if (view.writing || (!explicit && !view.state)) return;
  if (view.rosterRead) return view.rosterRead;
  const previous = view.state;
  const current = () => isCurrentBoard(view) && !view.writing;
  view.rosterRead = agentRead(view, "agent.list").then((roster) => {
    if (!current() || view.state !== previous) return false;
    if (previous) {
      view.state = { ...previous, participants: roster.participants, orchestrator: roster.orchestrator };
      renderBoard(view, boardActions);
    } else {
      teamActions.renderTeamColumn(view, boardActions, roster);
    }
    clearBoardStatus("participants-read");
    return true;
  }).catch((error) => {
    if (current()) {
      if (view.refreshingTeam) teamStatus(teamRefreshFailed(error.message), true);
      else boardStatus(error.message, true, "participants-read");
    }
    return false;
  }).finally(() => { view.rosterRead = null; });
  return view.rosterRead;
}
// Reads the roster on its own, with its progress and outcome in the Team column.
async function readTeam(view) {
  if (view.refreshingTeam) return;
  view.refreshingTeam = true;
  teamStatus(TEAM_REFRESHING);
  const updated = await readAgentList(view, true);
  view.refreshingTeam = false;
  if (isCurrentBoard(view) && byId("board-team-status").textContent === TEAM_REFRESHING) {
    teamStatus(updated ? TEAM_REFRESHED : "");
  }
}

function boardWriteStatus(view, operation) {
  const operationStatus = byId("board-operation-status");
  return (message, failed = false) => {
    if (!isCurrentBoard(view)) return;
    if (operation && view.operation === operation) {
      operationStatus.toggleAttribute("data-error", failed);
      operationStatus.textContent = message;
    } else boardStatus(message, failed);
  };
}

// Only a dispatch probes for the checked variant. Every other action gets `false` without a promise,
// so its write reaches the pending-read wait without an extra await.
function resolveDispatchAction(action) {
  return action === "agent.dispatch" && request("/api/v2/actions")
    .then(({ actions }) => actions.some(({ id }) => id === "agent.dispatch_checked"));
}

async function dispatchBoardWrite(view, action, values, planAction, operation) {
  try {
    return rpc(await execute(action, {
      workspace_id: view.workspace, ...values,
    }, { replayUnconfirmed: false }), planAction ? "AgentPlan" : "AgentBus");
  } catch (error) {
    if (error.unconfirmed || !error.code) {
      const draft = operation?.goalDraft;
      if (isCurrentBoard(view) && draft && view.operation?.goalDraft === draft && values.command?.kind === "create") {
        draft.unconfirmedCreate = values.command.plan_id;
      }
      view.requireCheck = planAction ? "plan" : "tasks";
      throw new Error("The daemon did not confirm the action. Refresh board to check whether it took effect.");
    }
    throw error;
  }
}

async function refreshAfterWrite(view, action, reply, message, sameSelection) {
  const planAction = action === "agent.plan.apply";
  if (planAction) {
    planActions.applyPlanWriteReply(view, reply.board);
  } else {
    const pendingPlanRead = action === "agent.join" ? view.planRead : null;
    if (pendingPlanRead) {
      void pendingPlanRead.catch(() => {}).then(() => {
        if (isCurrentBoard(view)) return planActions.readPlanBoard(view);
      }).catch(() => {});
    } else {
      void planActions.readPlanBoard(view).catch(() => {});
    }
  }
  try {
    await (planAction ? planActions.readPlanBoard(view) : readBoard(view));
  } catch {
    if (isCurrentBoard(view)) {
      view.requireCheck = planAction ? "plan" : "tasks";
      boardStatus(message + " The board could not refresh. Use Refresh board to check the latest state.");
    }
    return;
  }
  if (!isCurrentBoard(view)) return;
  if (action === "agent.claim" && reply.task && !view.planOverview && sameSelection()) {
    taskActions.showTaskDetails(view, reply.task.id);
  }
  void conversationActions.readTimeline(view);
}

function restoreWriteControls(view, operation, progress, showBoardProgress) {
  const planWrite = view.writing === "plan";
  view.writing = false;
  const waiting = view.afterWrite;
  view.afterWrite = null;
  if (isCurrentBoard(view)) {
    if (planWrite && view.state) attentionActions.renderAttention(view, boardActions);
    if (showBoardProgress && byId("board-status").textContent === progress) boardStatus("");
    if (!showBoardProgress && view.operation === operation && byId("board-operation-status").textContent === progress) {
      boardWriteStatus(view, operation)("");
    }
    if (view.requireCheck) taskActions.setBoardDraftControls(true);
    byId("board-operation-submit").removeAttribute("aria-disabled");
    taskActions.syncTaskWriteControls(view);
  }
  // A send that waited for this write goes out now.
  waiting?.();
}

async function writeBoard(view, action, fields, success, operation = null) {
  if (!isCurrentBoard(view) || view.writing) return;
  const status = boardWriteStatus(view, operation);
  if (view.requireCheck) {
    taskActions.setBoardDraftControls(true);
    status("Refresh board and check the latest state before submitting.");
    return;
  }
  const planAction = action === "agent.plan.apply";
  const readCurrent = () => planAction ? planActions.readPlanBoard(view) : readBoard(view);
  const connection = captureConnection();
  const requireCurrentConnection = () => requireBoard(captureConnection() === connection,
    "The daemon connection changed. Review the current board and submit again.");
  const { details, resultDetail, operation: startingOperation } = view;
  const sameSelection = () => view.details === details &&
    view.resultDetail === resultDetail && view.operation === startingOperation;
  const submit = byId("board-operation-submit");
  const showBoardProgress = action === "agent.cancel" || !operation;
  const progress = action === "agent.cancel" ? "Canceling task…" :
    showBoardProgress ? "Applying change…" : "Submitting…";
  // A pending plan write withdraws "Approve revision" from Needs you, as on the native board.
  view.writing = planAction ? "plan" : true;
  if (planAction && view.state) attentionActions.renderAttention(view, boardActions);
  submit.setAttribute("aria-disabled", "true");
  taskActions.syncTaskWriteControls(view);
  if (showBoardProgress) {
    if (operation) status("");
    boardStatus(progress);
  } else status(progress);
  let dispatched = false;
  let confirmed = false;
  let checkedDispatch = false;
  try {
    const dispatchCheck = resolveDispatchAction(action);
    checkedDispatch = dispatchCheck && await dispatchCheck;
    const pendingRead = planAction ? view.planRead : view.read;
    if (pendingRead) await pendingRead.catch(() => {});
    if (!isCurrentBoard(view)) return;
    await readCurrent();
    if (!isCurrentBoard(view) || (operation && view.operation !== operation)) return;
    requireCurrentConnection();
    const values = await fields(checkedDispatch);
    // A preflight can confirm the requested state without a write.
    if (values === null || !isCurrentBoard(view) || (operation && view.operation !== operation)) return;
    requireCurrentConnection();
    dispatched = true;
    const reply = await dispatchBoardWrite(view, checkedDispatch ? "agent.dispatch_checked" : action, values, planAction, operation);
    confirmed = true;
    if (!isCurrentBoard(view)) return;
    const selected = sameSelection();
    if (operation && selected && operation.shouldClose?.(reply) !== false) operationActions.closeBoardOperation(view);
    const message = success(reply, selected);
    boardStatus(message);
    await refreshAfterWrite(view, action, reply, message, sameSelection);
  } catch (error) {
    if (!dispatched && operation && view.operation !== operation) return;
    // Only the daemon rejecting the write rethrows an error with a code. An unconfirmed write throws a new one.
    const checkedDispatchRejected = checkedDispatch && dispatched && !confirmed && Boolean(error.code);
    status(error.message, true);
    if (!confirmed && !view.requireCheck && isCurrentBoard(view)) {
      // Catch transitions made between preflight and the daemon applying the write.
      void readCurrent().then(() => {
        if (checkedDispatchRejected && isCurrentBoard(view) && sameSelection()) operation?.refreshReviewedMode?.();
      }).catch(() => {});
    }
  } finally {
    restoreWriteControls(view, operation, progress, showBoardProgress);
  }
}

function boardSetupStep(view, goal = false) {
  if (!goal && onlineMembers(view).length) return { kind: "choose", ...SETUP_STEPS.choose };
  const pane = drawerActions.availableAgentPanes(view)[0];
  if (pane) return { kind: "register", pane: pane.id, ...SETUP_STEPS.register };
  if (view.state?.participants.length) return { kind: "reconnect", ...SETUP_STEPS.reconnect };
  return { kind: "open", ...SETUP_STEPS.open };
}

function renderDispatchEntry(view) {
  const entry = byId("dispatch-task");
  const hadFocus = document.activeElement === entry;
  const drafting = view.operation?.action === "agent.dispatch";
  entry.textContent = dispatchLabel(view.state?.mode);
  entry.title = DISPATCH_DESCRIPTION;
  entry.hidden = drafting || !orchestrator(view)?.online;
  entry.disabled = entry.hidden;
  if (hadFocus && entry.hidden && !drafting) boardRegionFocus().focus({ preventScroll: true });
}

function renderBoard(view, actions) {
  const state = view.state;
  const lead = orchestrator(view);
  renderDispatchEntry(view);
  byId("board-lead").textContent = state.orchestrator
    ? "Orchestrator · " + state.orchestrator + " · " + (lead?.online ? "Online" : "Offline")
    : "No orchestrator selected";
  // A filter on an agent that left the board shows everyone's work again, and its drawer closes.
  if (view.filter && !member(view, view.filter)) view.filter = "";
  if (view.agentDrawer && !member(view, view.agentDrawer)) {
    const hadFocus = byId("board-drawer").contains(document.activeElement);
    drawerActions.closeAgentDrawer(view, false);
    if (hadFocus) boardRegionFocus().focus({ preventScroll: true });
  }
  planActions.updatePlanBoard(view);
  drawerActions.renderMembers(view, actions);
  teamDialogActions.renderTeamHeader(view);
  firstRunActions.renderFirstRun(view);
}

document.addEventListener("keydown", (event) => {
  const view = boardView;
  if (event.key !== "Escape" || event.isComposing || event.keyCode === 229 ||
      !view || !event.target.closest?.("#agent-board") || dialogs.some((dialog) => dialog.open)) return;
  event.preventDefault();
  if (!isCurrentBoard(view)) leaveAgentBoard();
  // Stop team's confirmation, then a worktree's removal confirmation, then the dialog's layers.
  else if (teamDialogActions.dismissStopConfirmation(view) || teamActions.dismissWorktreeRemoval(view) ||
    teamDialogActions.dismissTeamOverlay(view) || drawerActions.dismissOverlay(view)) return;
  else if (view.startDialog || view.operation || view.resultDetail !== null || view.details || view.agentDrawer) {
    closeDrawer(view);
  }
  else if (view.planOverview) closeDrawer(view);
  // A request's reason field, then Remove all clean's second step, wherever focus is.
  else if (attentionActions.cancelDecline(view) || teamActions.dismissWorktreeOverlay(view)) return;
  else leaveAgentBoard();
});
document.addEventListener("workbench:events", ({ detail }) => {
  const view = boardView;
  if (!view || !isCurrentBoard(view)) return;
  if (detail.gap || detail.events.some(({ workspace_id: workspace, action }) => workspace === view.workspace && /^(agent|team)\./.test(action))) {
    void refreshBoard(view);
  }
});
document.addEventListener("workbench:workspace", () => {
  const view = boardView;
  if (!view) return;
  if (!session.activeWorkspace) return leaveAgentBoard(null, false);
  if (!isCurrentBoard(view)) return showAgentBoard(false);
  if (view.state) {
    drawerActions.renderMembers(view, boardActions);
    planActions.updatePlanBoard(view);
  }
  if (Date.now() - view.lastRead > 4500) void refreshBoard(view);
});

export {
  agentRead, boardActions, boardListAnchor, boardRegionFocus, boardSetupStep, boardStatus, captureBoardVisit,
  clearBoardStatus, closeDrawer, currentBoardView, isCurrentBoard, leaveAgentBoard, openBoardSetup, openDrawer,
  openerFocus, refreshBoard, renderBoardRegions, renderDispatchEntry, renderGoalLine, restoreBoardListAnchor,
  showAgentBoard, startAgentBoard, writeBoard,
};
