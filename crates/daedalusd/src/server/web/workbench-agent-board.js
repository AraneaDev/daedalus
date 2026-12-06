import {
  eligibleAgentPanes, fillSelect, paneOptions, updateAgentPicker,
} from "./workbench-agent-picker.js";
import { readBrowserPreference, writeBrowserPreference } from "./workbench-browser-preferences.js";
import { syncWidgetActionProgress } from "./workbench-settings.js";
import { currentSplitValues, drawSplitValues, stopSplitDrag } from "./workbench-split-layout.js";
import {
  button, byId, element, labeledArea, labeledInput, on, scrollViewportWithKey,
  selectOptions, stableList, textInput, valueOf,
} from "./workbench-ui.js";
import {
  actionRpc, captureConnection, dialogs, execute, focusTerminalCapture, invalidateTerminalNavigation, paneSummary,
  request, rpc, session, setPane,
} from "./workbench.js";

const boardTabs = ["tasks", "participants", "inbox", "activity"];
const boardDestinations = [...byId("board-sections").querySelectorAll("[data-board-section]")];
let boardView;
let planActions;
let operationActions;
let activityActions;

function startAgentBoard(plans, operations, activity) {
  planActions = plans;
  operationActions = operations;
  activityActions = activity;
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
function clearBoardStatus(source) {
  if (byId("board-status").dataset.source === source) boardStatus("");
}
const boardParticipants = (view) => view.state?.participants ?? [];
const onlineMembers = (view) => boardParticipants(view).filter(({ online }) => online);
const participantOptions = (members) => members.map(({ name }) => [name, name]);
const member = (view, name) => boardParticipants(view).find((entry) => entry.name === name);
const orchestrator = (view) => member(view, view.state?.orchestrator);
const dispatchLabel = (mode) => mode === "auto_start" ? "Dispatch task" : "Propose task";
const policyLabel = (mode) => mode === "auto_start" ? "Direct dispatch" : "Require approval";
const policyDescription = (mode) => mode === "auto_start"
  ? "Direct dispatch queues work for the recipient to claim."
  : "Proposals need approval before the recipient can claim them.";
const requireBoard = (condition, error) => { if (!condition) throw new Error(error); };
const proposalById = (view, id) => view.state?.proposals.find((task) => task.id === id);
const activeTask = (view, id) => view.state?.tasks.find((task) => task.id === id);
const taskById = (view, id) => proposalById(view, id) ?? activeTask(view, id);
const emptyEventPage = () => ({ cursor: 0, events: [], gap: false });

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

function boardListAnchor() {
  const port = byId("board-destinations");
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
  const port = byId("board-destinations");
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
  const task = view.section === "tasks" && taskById(view, visit.task);
  if (task && (proposalById(view, task.id) || !view.filter || view.filter === task.to)) {
    const origin = proposalById(view, task.id) ? visit.attentionOrigin : null;
    showTaskDetails(view, task.id, origin);
    view.detailsAnchor = visit.anchor;
    byId("board-detail").scrollTop = visit.inspectorScroll;
    return;
  }
  if (visit.task && view.section === "tasks") {
    const filter = byId("board-task-filter");
    (filter.parentElement.hidden ? boardDestination(view) : filter).focus({ preventScroll: true });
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

function showAgentBoard(focus = true) {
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
    inbox: new Map(), inboxSelection: readBrowserPreference("inbox." + session.workspaceId, ""),
    timeline: emptyEventPage(), timelineResults: new Map(), activityType: "all", activityParticipant: "",
    filter: terminalReturn?.filter ?? "", details: null, resultDetail: null, operation: null,
    plans: null, planError: "", planOverview: false, planSelection: planActions.planSelection(session.workspaceId),
  };
  if (stopSplitDrag()) drawSplitValues(currentSplitValues());
  showWorkbenchView(true);
  byId("agent-board").removeAttribute("data-switching-workspace");
  invalidateTerminalNavigation();
  syncWidgetActionProgress();
  byId("board-lead").textContent = "";
  byId("board-approval").textContent = "";
  byId("board-guidance").hidden = true;
  byId("board-standalone-heading").hidden = true;
  byId("inbox-recipient-control").hidden = true;
  byId("board-approval-summary").hidden = true;
  renderDispatchEntry(view);
  for (const id of ["send-agent-message", "refresh-inbox"]) byId(id).disabled = true;
  byId("send-agent-message").hidden = true;
  byId("board-registration").hidden = true;
  byId("board-registration-empty").hidden = true;
  byId("board-start-agent").hidden = true;
  byId("reload-board").removeAttribute("aria-disabled");
  byId("refresh-participants").removeAttribute("aria-disabled");
  participantsStatus("");
  for (const id of ["board-task-list", "board-registration", "board-agent-list", "board-claim-controls", "inbox-chooser", "inbox-tasks", "inbox-list", "board-timeline-list", "board-detail-content", "board-result-content"]) {
    const list = byId(id);
    list.replaceChildren();
    delete list.dataset.signature;
  }
  renderApprovalPolicy(view);
  byId("inbox-thread").hidden = true;
  byId("inbox-status").textContent = "";
  byId("board-activity-filters").hidden = true;
  byId("timeline-status").textContent = "";
  byId("board-task-filter").parentElement.hidden = true;
  fillSelect(byId("board-task-filter"), [["", "All participants"]], "");
  byId("board-detail").hidden = true;
  byId("board-result-detail").hidden = true;
  byId("board-operation").hidden = true;
  byId("board-operation-fields").replaceChildren();
  byId("board-operation-submit").removeAttribute("aria-disabled");
  updateBoardPanel();
  planActions.renderPlanBoard(view);
  boardStatus("Loading Agent Board…");
  const saved = terminalReturn?.section ?? readBrowserPreference("board-section." + session.workspaceId, "tasks");
  const section = saved === "agents" ? "participants" : saved === "timeline" ? "activity" : saved;
  selectBoardSection(view, boardTabs.includes(section) ? section : "tasks", false);
  if (focus) byId("board-heading").focus();
  void refreshBoard(view, true);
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
      workspace: view.workspace, generation: view.generation, pane, section: view.section,
      filter: view.filter, task: view.details, attentionOrigin: view.detailsAttentionOrigin,
      anchor: view.detailsAnchor ?? boardListAnchor(),
      inspectorScroll: byId("board-detail").scrollTop,
      context: [participant, task?.to === participant ? task?.goal : ""].filter(Boolean).join(" · "),
    };
  }
  boardView = null;
  showWorkbenchView(false);
  if (!restoreFocus) return;
  if (pane && paneSummary(pane)) setPane(pane);
  renderTerminalBoardContext();
  if (session.paneId) focusTerminalCapture();
  else (session.activeWorkspace ? byId("back-to-terminals") : byId("new-workspace")).focus();
}

function boardDestination(view) {
  return boardDestinations.find((control) => control.dataset.boardSection === view.section);
}
function selectBoardSection(view, section, load = true) {
  if (view.planOverview && (view.section !== section || section === "tasks")) planActions.setPlanOverview(view, false, false);
  if (view.section !== section) {
    operationActions.closeBoardOperation(view, false);
    closeTaskDetails(view, false);
    activityActions.closeResultDetails(view, false);
    byId("board-destinations").scrollTop = 0;
  }
  view.section = section;
  writeBrowserPreference("board-section." + view.workspace, section);
  for (const name of boardTabs) byId("board-" + name).hidden = name !== section;
  for (const control of boardDestinations) {
    if (control.dataset.boardSection === section) control.setAttribute("aria-current", "true");
    else control.removeAttribute("aria-current");
  }
  renderBoardSetup(view);
  planActions.renderGoalEntry(view);
  if (!load) return;
  if (section === "participants") {
    if (view.state) renderMembers(view);
    void readAgentList(view);
  }
  if (section === "inbox") void activityActions.readInbox(view);
  if (section === "activity") void activityActions.readTimeline(view);
}
for (const control of boardDestinations) {
  control.addEventListener("click", () => selectBoardSection(boardView, control.dataset.boardSection));
}
on("agent-board", "keydown", (event) => {
  const { key, target } = event;
  if (event.defaultPrevented || event.isComposing || event.altKey || event.ctrlKey ||
      event.metaKey || event.shiftKey || !["PageUp", "PageDown", "Home", "End"].includes(key)) return;
  if (!boardView || !isCurrentBoard(boardView) || target.isContentEditable ||
      target.closest("input, select, textarea")) return;
  const destinations = byId("board-destinations");
  const fallback = destinations.clientHeight ? destinations
    : byId("board-content").querySelector(":is(#board-detail, #board-result-detail):not([hidden])");
  const viewport = target.closest("#board-operation") ? byId("board-operation-fields")
    : target.closest("#board-detail, #board-result-detail, #inbox-chooser") ?? fallback;
  if (!viewport?.clientHeight || viewport.scrollHeight <= viewport.clientHeight) return;
  event.preventDefault();
  scrollViewportWithKey(viewport, key);
});
on("board-setup", "click", (event) => {
  const view = boardView;
  if (!view?.state || orchestrator(view)?.online) return;
  openBoardSetup(view, event.currentTarget);
});

function openBoardSetup(view, opener, goal = false) {
  if (!isCurrentBoard(view)) return;
  const step = boardSetupStep(view, goal);
  if (step.kind === "open") {
    document.dispatchEvent(new CustomEvent("workbench:board-open-agent", { detail: opener }));
    return;
  }
  selectBoardSection(view, "participants");
  if (step.kind === "register") {
    openRegistration(view, step.pane);
  } else {
    const target = byId("board-agent-list").querySelector(step.kind === "choose"
      ? 'button[data-agent-action="agent.select_orchestrator"]'
      : 'button[data-agent-action="agent.join"]');
    (target ?? boardDestination(view)).focus();
  }
}

function readBoard(view) {
  if (view.read) return view.read;
  view.lastRead = Date.now();
  view.read = agentRead(view, "agent.board").then((state) => {
    if (isCurrentBoard(view)) {
      view.state = state;
      renderBoard(view);
      restoreTerminalBoardVisit(view);
    }
  }).finally(() => { view.read = null; });
  return view.read;
}

async function refreshBoard(view, explicit = false, fromButton = false) {
  if (!view || !isCurrentBoard(view) || view.writing) return;
  const checking = view.requireCheck;
  const refreshingTasks = fromButton && view.section === "tasks";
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
      if (!plansUpdated && !checking && view.section === "tasks") {
        boardStatus("Tasks refreshed. Could not refresh goal plans.", true, "plan-read");
        return;
      }
    }
    if (!isCurrentBoard(view) || view.writing) return;
    if (view.section === "activity") {
      const timeline = activityActions.readTimeline(view);
      if (fromButton) {
        const updated = await timeline;
        if (!isCurrentBoard(view) || view.writing) return;
        if (!updated && view.section === "activity") {
          boardStatus("Could not refresh activity.", true, "timeline-read");
          return;
        }
      }
    }
    if (explicit) {
      if (checking && view.requireCheck === checking) {
        boardStatus("Board refreshed. Check the current assignments before taking another action.");
        view.requireCheck = false;
      } else if (!checking && !view.requireCheck) {
        boardStatus(fromButton ? "Board refreshed." : "");
      }
    }
    if (view.section === "participants" && explicit) void readAgentList(view);
    if (view.section === "inbox") void activityActions.readInbox(view);
  } catch (error) {
    if (isCurrentBoard(view) && !view.writing && (fromButton || !view.requireCheck)) {
      boardStatus(fromButton ? "Could not refresh board. " + error.message : error.message, true, "board-read");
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
    await refreshBoard(view, true, true);
  } finally {
    view.refreshingFromButton = false;
    if (isCurrentBoard(view)) {
      byId("reload-board").removeAttribute("aria-disabled");
      if (byId("board-status").textContent === "Refreshing board…") boardStatus("");
    }
  }
});

function participantsStatus(message, failed = false) {
  const notice = byId("participants-status");
  notice.toggleAttribute("data-error", failed);
  notice.setAttribute("aria-live", failed ? "assertive" : "polite");
  if (notice.textContent !== message) notice.textContent = message;
}

function readAgentList(view, explicit = false) {
  if (view.writing || (!explicit && !view.state)) return;
  if (view.rosterRead) return view.rosterRead;
  const previous = view.state;
  const current = () => isCurrentBoard(view) && !view.writing && view.section === "participants";
  view.rosterRead = agentRead(view, "agent.list").then((roster) => {
    if (!current() || view.state !== previous) return false;
    if (previous) {
      view.state = { ...previous, participants: roster.participants, orchestrator: roster.orchestrator };
      renderBoard(view);
    } else {
      renderParticipantCards(view, roster);
    }
    clearBoardStatus("participants-read");
    return true;
  }).catch((error) => {
    if (current()) {
      if (view.refreshingParticipants) participantsStatus("Could not refresh participants. " + error.message, true);
      else boardStatus(error.message, true, "participants-read");
    }
    return false;
  }).finally(() => { view.rosterRead = null; });
  return view.rosterRead;
}
on("refresh-participants", "click", async () => {
  const view = boardView;
  if (!view || !isCurrentBoard(view) || view.section !== "participants" || view.writing || view.refreshingParticipants) return;
  const control = byId("refresh-participants");
  view.refreshingParticipants = true;
  control.setAttribute("aria-disabled", "true");
  participantsStatus("Refreshing participants…");
  const updated = await readAgentList(view, true);
  view.refreshingParticipants = false;
  if (isCurrentBoard(view)) {
    control.removeAttribute("aria-disabled");
    if (byId("participants-status").textContent === "Refreshing participants…") {
      participantsStatus(updated && view.section === "participants" ? "Participants refreshed." : "");
    }
  }
});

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

async function refreshAfterWrite(view, action, reply, message, section, sameSelection) {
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
  if (action === "agent.claim" && reply.task && section === "tasks" && !view.planOverview && sameSelection()) {
    showTaskDetails(view, reply.task.id);
  }
  if (view.section === "inbox") void activityActions.readInbox(view);
  if (view.section === "activity") void activityActions.readTimeline(view);
}

function restoreWriteControls(view, operation, progress, showBoardProgress) {
  view.writing = false;
  if (isCurrentBoard(view)) {
    if (showBoardProgress && byId("board-status").textContent === progress) boardStatus("");
    if (!showBoardProgress && view.operation === operation && byId("board-operation-status").textContent === progress) {
      boardWriteStatus(view, operation)("");
    }
    if (view.requireCheck) setBoardDraftControls(true);
    byId("board-operation-submit").removeAttribute("aria-disabled");
  }
}

async function writeBoard(view, action, fields, success, operation = null) {
  if (!isCurrentBoard(view) || view.writing) return;
  const status = boardWriteStatus(view, operation);
  if (view.requireCheck) {
    setBoardDraftControls(true);
    status("Refresh board and check the latest state before submitting.");
    return;
  }
  const planAction = action === "agent.plan.apply";
  const readCurrent = () => planAction ? planActions.readPlanBoard(view) : readBoard(view);
  const connection = captureConnection();
  const requireCurrentConnection = () => requireBoard(captureConnection() === connection,
    "The daemon connection changed. Review the current board and submit again.");
  const { section, details, resultDetail, operation: startingOperation } = view;
  const sameSelection = () => view.section === section && view.details === details &&
    view.resultDetail === resultDetail && view.operation === startingOperation;
  const submit = byId("board-operation-submit");
  const showBoardProgress = action === "agent.cancel" || !operation;
  const progress = action === "agent.cancel" ? "Canceling task…" :
    showBoardProgress ? "Applying change…" : "Submitting…";
  view.writing = true;
  submit.setAttribute("aria-disabled", "true");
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
    await refreshAfterWrite(view, action, reply, message, section, sameSelection);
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

function hasStandaloneWorkToClaim(view, name) {
  const assigned = view.state.tasks.filter(({ to }) => to === name);
  return member(view, name)?.online && assigned.some(({ claimed }) => !claimed) && !assigned.some(({ claimed }) => claimed);
}

function managedClaimBlocker(view, name) {
  return view.state.managed_busy?.includes(name) ? name + " has a managed task to finish or recover." : "";
}

function boardSetupStep(view, goal = false) {
  if (!goal && onlineMembers(view).length) return {
    kind: "choose", label: "Choose an orchestrator", detail: "Select an online orchestrator in Participants.",
  };
  const pane = availableAgentPanes(view)[0];
  if (pane) return {
    kind: "register", pane: pane.id, label: "Register a terminal", detail: "Register an open Agent terminal in Participants.",
  };
  if (view.state?.participants.length) return {
    kind: "reconnect", label: "Reconnect a participant", detail: "Reconnect a participant or open an Agent terminal.",
  };
  return {
    kind: "open", label: "Open an Agent", detail: "Open an Agent terminal, then register it in Participants.",
  };
}

function renderBoardSetup(view) {
  const guidance = byId("board-guidance");
  const hadFocus = guidance.contains(document.activeElement);
  guidance.hidden = !view.state || view.section === "participants" || Boolean(orchestrator(view)?.online);
  if (guidance.hidden) {
    if (hadFocus) boardDestination(view).focus({ preventScroll: true });
    return;
  }
  const step = boardSetupStep(view);
  byId("board-guidance-text").textContent = step.detail;
  byId("board-setup").textContent = step.label;
}

function renderDispatchEntry(view) {
  const entry = byId("dispatch-task");
  const hadFocus = document.activeElement === entry;
  const drafting = view.operation?.action === "agent.dispatch";
  entry.textContent = dispatchLabel(view.state?.mode);
  entry.title = "Send a standalone task to one participant.";
  entry.hidden = drafting || !orchestrator(view)?.online;
  entry.disabled = entry.hidden;
  if (hadFocus && entry.hidden && !drafting) boardDestination(view)?.focus({ preventScroll: true });
}

function renderBoard(view) {
  const state = view.state;
  const lead = orchestrator(view);
  renderDispatchEntry(view);
  byId("board-lead").textContent = state.orchestrator
    ? "Orchestrator · " + state.orchestrator + " · " + (lead?.online ? "Online" : "Offline")
    : "No orchestrator selected";
  byId("board-approval").textContent = policyLabel(state.mode);
  renderBoardSetup(view);

  const filter = byId("board-task-filter");
  fillSelect(filter, [["", "All participants"], ...participantOptions(state.participants)], view.filter);
  view.filter = filter.value;
  planActions.renderPlanBoard(view);
  renderTasks(view);
  renderMembers(view);
  renderTaskDetails(view);
}
on("board-task-filter", "change", () => {
  boardView.filter = valueOf("board-task-filter");
  if (boardView.details && !boardView.operation) closeTaskDetails(boardView, false);
  else renderTasks(boardView);
});

function attentionItems(view) {
  const { workspace, state } = view;
  const item = (kind, ids, label, reason, action, target = {}) => ({
    kind, key: JSON.stringify([workspace, kind, ...ids]), label, reason, action, ...target,
  });
  const approvals = (state?.proposals ?? []).map((proposal) =>
    item("task", [proposal.id], proposal.goal, "To " + proposal.to + " · Awaiting approval", "Review task", { taskId: proposal.id }));
  const { reviews, writerHolds } = planActions.planAttentionItems(view.plans, item);

  const assignments = new Map();
  const reconnects = [];
  for (const { to } of state?.tasks ?? []) assignments.set(to, (assignments.get(to) ?? 0) + 1);
  for (const { name, online } of boardParticipants(view)) {
    const count = assignments.get(name);
    if (!online && count) {
      reconnects.push(item("reconnect", [name], name, "Offline · " + count + " active assignment" + (count === 1 ? "" : "s"),
        "Reconnect", { participant: name }));
    }
  }

  return [...approvals, ...reviews, ...reconnects, ...writerHolds];
}

function attentionOrigin(list, control) {
  const key = control?.closest("[data-focus-group]")?.dataset.focusGroup;
  const keys = [...list.children].map((row) => row.dataset.focusGroup);
  const index = keys.indexOf(key);
  if (index === -1) return null;
  return { keys: [...keys.slice(index), ...keys.slice(0, index)] };
}

function focusAttention(view, origin) {
  const rows = [...byId("board-attention-list").children];
  const controls = new Map(rows.map((row) => [row.dataset.focusGroup, row.querySelector("button:enabled")]));
  const control = origin.keys.map((key) => controls.get(key)).find(Boolean) ??
    [...controls.values()].find(Boolean);
  (control ?? boardDestination(view))?.focus();
}

function renderAttention(view) {
  const list = byId("board-attention-list");
  const active = document.activeElement;
  const origin = list.contains(active) ? attentionOrigin(list, active) : null;
  const items = attentionItems(view);
  byId("board-attention").hidden = !items.length;
  stableList(list, JSON.stringify([items, view.details]), () => items.map((item, index) => {
    const row = element("article");
    row.dataset.focusGroup = item.key;
    row.dataset.attentionKind = item.kind;
    const title = element("h3", item.label);
    title.id = "board-attention-label-" + index;
    const reason = element("p", item.reason);
    reason.className = "board-meta";
    reason.id = "board-attention-reason-" + index;
    const action = button(item.action, (event) => openAttention(view, item.key, attentionOrigin(list, event.currentTarget)));
    action.dataset.focusKey = "attention";
    if (item.kind === "reconnect") action.setAttribute("aria-label", item.action + " · " + item.participant);
    action.setAttribute("aria-describedby", title.id + " " + reason.id);
    if (item.kind === "task" && view.details === item.taskId) action.setAttribute("aria-current", "true");
    action.disabled = Boolean(item.disabled);
    row.append(title, reason, action);
    return row;
  }));
  if (origin && !list.contains(document.activeElement.closest("button:enabled"))) {
    focusAttention(view, origin);
  }
  if (view.attentionPlan && !items.some(({ key }) => key === view.attentionPlan.origin.keys[0])) {
    planActions.closeAttentionPlan(view, { focus: byId("board-plan").contains(document.activeElement) });
  }
}

function openAttention(view, key, origin) {
  if (!isCurrentBoard(view) || view.section !== "tasks" || !origin) return;
  const target = attentionItems(view).find((item) => item.key === key);
  if (!target || target.disabled) return;
  if (target.kind === "task") {
    showTaskDetails(view, target.taskId, origin);
  } else if (target.kind === "revision" || target.kind === "recovery") {
    planActions.openAttentionPlan(view, target, origin);
  } else if (target.kind === "reconnect" || target.canConfirm) {
    if (target.kind === "reconnect") operationActions.openReconnect(view, member(view, target.participant));
    else planActions.openStopConfirmation(view, target.pane);
    view.operation.attentionOrigin = origin;
  } else {
    leaveAgentBoard(target.pane);
  }
}

function renderTasks(view) {
  const { proposals, tasks } = view.state;
  const assigned = ({ to }) => !view.filter || to === view.filter;
  const heading = byId("board-standalone-heading");
  heading.hidden = !view.filter && !tasks.length && !proposals.length && !orchestrator(view)?.online;
  const filter = byId("board-task-filter");
  const hadFilterFocus = document.activeElement === filter;
  filter.parentElement.hidden = heading.hidden || !view.state.participants.length;
  if (hadFilterFocus && filter.parentElement.hidden) boardDestination(view).focus({ preventScroll: true });
  const approvals = byId("board-approval-summary");
  if (!proposals.length && document.activeElement === approvals) boardDestination(view).focus({ preventScroll: true });
  approvals.hidden = !proposals.length;
  approvals.textContent = "Needs approval · " + proposals.length;
  const groups = [
    ["Queued", "No queued tasks", tasks.filter((task) => !task.claimed && assigned(task))],
    ["In progress", "No tasks in progress", tasks.filter((task) => task.claimed && assigned(task))],
  ];
  stableList(byId("board-task-list"), JSON.stringify([groups, view.details, heading.hidden]), () => {
    if (heading.hidden) return [];
    if (groups.every(([, , items]) => !items.length)) {
      return [element("p", view.filter ? "No standalone tasks for " + view.filter + "." : "No standalone tasks yet.")];
    }
    return groups.map(([label, empty, items]) => {
      const group = element("section");
      group.className = "board-task-group";
      group.setAttribute("aria-label", label);
      const heading = element("h3", label);
      const count = element("span", " · " + items.length);
      count.className = "board-count";
      heading.append(count);
      group.append(heading);
      if (!items.length) {
        const notice = element("p", empty);
        notice.className = "board-task-empty";
        group.append(notice);
      }
      for (const task of items) {
        const card = element("article");
        card.className = "board-task-card";
        card.dataset.focusGroup = task.id;
        const inspect = button(task.goal, () => showTaskDetails(view, task.id));
        inspect.setAttribute("aria-label", task.goal);
        inspect.setAttribute("aria-controls", "board-detail");
        if (view.details === task.id) inspect.setAttribute("aria-current", "true");
        const goal = element("span", task.goal);
        goal.className = "board-task-goal";
        const participant = element("span", "To " + task.to);
        participant.id = "task-recipient-" + task.id;
        participant.className = "board-task-recipient";
        inspect.setAttribute("aria-describedby", participant.id);
        inspect.replaceChildren(goal, participant);
        card.append(inspect);
        group.append(card);
      }
      return group;
    });
  }, "button", filter.parentElement.hidden ? boardDestination(view) : filter);
  const claims = onlineMembers(view).map(({ name }) => name).filter((name) =>
    (!view.filter || view.filter === name) && hasStandaloneWorkToClaim(view, name))
    .map((name) => [name, managedClaimBlocker(view, name)]);
  stableList(byId("board-claim-controls"), JSON.stringify(claims), () => claims.map(([name, blocker]) => {
    if (blocker) {
      const notice = element("p", blocker);
      notice.className = "board-meta";
      return notice;
    }
    return button("Claim next · " + name, () => void writeBoard(view, "agent.claim", () => {
      const latestBlocker = managedClaimBlocker(view, name);
      requireBoard(!latestBlocker, latestBlocker);
      requireBoard(hasStandaloneWorkToClaim(view, name), "The participant can no longer claim queued work.");
      return { name };
    }, ({ task }) => task ? "Claimed " + task.goal + "." : "No standalone task is ready to claim for " + name + "."), "agent.claim");
  }));
}
on("board-approval-summary", "click", () => {
  const list = byId("board-attention-list");
  const first = list.querySelector('[data-attention-kind="task"] button');
  if (first) first.focus();
});

function boardBrief(task, includeGoal = false, inspector = false) {
  const brief = element("dl");
  brief.className = "board-brief";
  const pair = (label, value) => {
    const term = element("dt", label);
    const definition = element("dd");
    definition.append(value);
    if (inspector) {
      const field = element("div");
      field.append(term, definition);
      brief.append(field);
    } else {
      brief.append(term, definition);
    }
  };
  if (includeGoal) pair("Goal", task.goal);
  pair("Done when", task.done_when);
  if (task.artifacts.length) {
    const list = element("ul");
    list.append(...task.artifacts.map((artifact) => element("li", artifact)));
    pair("Artifacts", list);
  } else {
    pair("Artifacts", "None");
  }
  if (inspector) {
    pair("From", task.from + " to " + task.to);
  } else {
    pair("Sender", task.from);
    pair("Recipient", task.to);
  }
  return brief;
}
function setBoardDraftControls(expanded) {
  const button = byId("board-draft-controls");
  button.setAttribute("aria-expanded", String(expanded));
  button.dataset.icon = expanded ? "chevron-up" : "chevron-down";
}
on("board-draft-controls", "click", (event) => {
  setBoardDraftControls(event.currentTarget.getAttribute("aria-expanded") !== "true");
});

function updateBoardPanel() {
  const content = byId("board-content");
  if (!byId("board-operation").hidden) {
    const action = boardView.operation.action;
    content.dataset.panel = ["agent.dispatch", "agent.finish", "agent.join", "agent.send"].includes(action) ? "editor" : "inspector";
  } else if (!byId("board-detail").hidden || !byId("board-result-detail").hidden) {
    content.dataset.panel = "inspector";
  } else {
    delete content.dataset.panel;
  }
  byId("board-draft-controls").hidden = content.dataset.panel !== "editor" || Boolean(boardView.operation?.goalDraft);
  const overview = boardView.planOverview && !boardView.operation;
  byId("agent-board").toggleAttribute("data-plan-overview", overview);
  placeBoardRefresh();
}

const wideBoardHeader = matchMedia("(min-width: 631px)");
wideBoardHeader.addEventListener("change", placeBoardRefresh);
function placeBoardRefresh() {
  const refresh = byId("reload-board");
  const heading = byId("board-heading");
  const actions = byId("board-header-actions");
  const focused = document.activeElement === refresh;
  if (wideBoardHeader.matches || byId("agent-board").hasAttribute("data-plan-overview")) {
    if (heading.nextElementSibling === refresh) return;
    heading.after(refresh);
  } else {
    if (refresh.parentElement === actions) return;
    actions.prepend(refresh);
  }
  if (focused) refresh.focus({ preventScroll: true });
}

function showTaskDetails(view, id, attentionOrigin = null) {
  if (!isCurrentBoard(view) || !taskById(view, id)) return;
  operationActions.closeBoardOperation(view, false);
  if (!view.details) view.detailsAnchor = boardListAnchor();
  view.details = id;
  view.detailsAttentionOrigin = attentionOrigin;
  renderAttention(view);
  renderTasks(view);
  renderTaskDetails(view);
  byId("board-detail").scrollTop = 0;
  byId("board-task-heading").focus();
}
function closeTaskDetails(view, focus = true) {
  if (!view.details) return;
  const id = view.details;
  const origin = view.detailsAttentionOrigin;
  const anchor = view.detailsAnchor;
  view.detailsAnchor = null;
  view.details = null;
  view.detailsAttentionOrigin = null;
  byId("board-detail").hidden = true;
  updateBoardPanel();
  if (view.state) {
    renderAttention(view);
    renderTasks(view);
  }
  if (focus) restoreBoardListAnchor(anchor);
  if (focus && origin) focusAttention(view, origin);
  else if (focus) {
    const card = [...byId("board-task-list").querySelectorAll("[data-focus-group]")].find((item) => item.dataset.focusGroup === id);
    (card?.querySelector("button") ?? boardDestination(view))?.focus();
  }
}
on("board-detail-back", "click", () => closeTaskDetails(boardView));

function renderTaskDetails(view) {
  if (view.operation || !view.details) return;
  const task = taskById(view, view.details);
  const proposed = Boolean(proposalById(view, view.details));
  const recipient = task && member(view, task.to);
  const online = Boolean(recipient?.online);
  const terminal = online && paneSummary(recipient.pane)?.role === "agent" ? recipient.pane : null;
  const canCancel = Boolean(orchestrator(view)?.online);
  const body = byId("board-detail-content");
  stableList(body, JSON.stringify([view.details, task, proposed, online, canCancel, terminal]), () => {
    if (!task) return [element("p", "This task is no longer active.")];
    const title = element("h2", task.goal);
    title.id = "board-task-heading";
    title.className = "board-inspector-goal";
    title.setAttribute("aria-label", task.goal);
    title.tabIndex = -1;
    const controls = element("div");
    controls.className = "controls";
    if (proposed) {
      for (const [action, label, message, icon] of [
        ["agent.approve", "Approve task", "Task approved.", "check"],
        ["agent.reject", "Reject task", "Task rejected.", "close"],
      ]) {
        controls.append(button(label, () => void writeBoard(view, action, () => {
          requireBoard(proposalById(view, task.id), "This proposal is no longer pending.");
          return { task: task.id };
        }, (_, selected) => {
          if (selected) closeTaskDetails(view, byId("board-detail").contains(document.activeElement));
          return message;
        }), action, icon));
      }
    }
    if (task.claimed && online) {
      const report = button("Report result", () => operationActions.openFinishTask(view, task), "agent.finish", "output");
      report.classList.add("primary");
      controls.append(report);
    }
    if (canCancel) {
      controls.append(button("Cancel task", () => operationActions.openCancelTask(view, task, false), "agent.cancel", "close"));
      if (!online) {
        controls.append(button("Cancel and redispatch", () => operationActions.openCancelTask(view, task, true), "agent.cancel", "forward"));
      }
    }
    if (terminal) controls.append(button("Open terminal", () => {
      const current = member(view, taskById(view, task.id)?.to);
      if (current?.online && current.pane === terminal && isCurrentBoard(view)) leaveAgentBoard(terminal);
    }, "terminal.snapshot", "launch"));
    const state = element("p", proposed ? "Needs approval" : task.claimed ? "In progress" : "Queued");
    state.className = "sr-only";
    return [title, state, boardBrief(task, false, true),
      ...(!online ? [element("p", "The recipient is offline. Reconnect them in Participants to keep the assignment.")] : []), controls];
  }, "button, #board-task-heading", byId("board-detail-back"));
  byId("board-detail").hidden = false;
  updateBoardPanel();
}

function availableAgentPanes(view, workspace = session.activeWorkspace) {
  const bound = new Set((view.state?.participants ?? view.plans?.participants ?? []).map(({ pane }) => pane));
  return eligibleAgentPanes(workspace).filter(({ id }) => !bound.has(id));
}
function registrationOptions(view, workspace = session.activeWorkspace) {
  const available = new Set(availableAgentPanes(view, workspace).map(({ id }) => id));
  return paneOptions(eligibleAgentPanes(workspace)).filter(([id]) => available.has(id));
}
function renderRegistrationEntries(view, workspace) {
  const list = byId("board-registration");
  const entries = registrationOptions(view, workspace);
  const fallback = view.section === "participants" ? byId("refresh-participants") : boardDestination(view);
  stableList(list, JSON.stringify(entries), () => entries.map(([pane, name]) => {
    const row = element("li");
    const control = button("Register participant", () => openRegistration(view, pane), "agent.join", "add");
    control.setAttribute("aria-label", "Register participant · " + name);
    control.dataset.focusKey = pane;
    row.append(element("span", name), control);
    return row;
  }), "button", fallback);
  list.hidden = entries.length === 0;
  const empty = byId("board-registration-empty");
  empty.hidden = view.state.participants.length > 0;
  byId("board-start-agent").hidden = empty.hidden || entries.length > 0;
  if (!empty.hidden) empty.textContent = entries.length
    ? "No participants are registered." : "Start an Agent terminal to register a participant.";
}
function renderParticipantCards(view, { participants, orchestrator }) {
  const active = view.plans?.active;
  stableList(byId("board-agent-list"), JSON.stringify([
    participants, orchestrator, view.state?.tasks, view.state?.proposals, active?.lead, active?.team,
  ]), () =>
    participants.map((entry) => {
      const { name, pane, online } = entry;
      const card = element("article");
      card.className = "board-participant";
      card.dataset.focusGroup = name;
      const heading = element("header");
      const assigned = view.state?.tasks.filter(({ to }) => to === name) ?? [];
      const queued = assigned.filter(({ claimed }) => !claimed).length;
      const active = assigned.length - queued;
      const proposed = view.state?.proposals.filter(({ to }) => to === name).length ?? 0;
      const workload = [
        queued && queued + " queued",
        active && active + " in progress",
        proposed && proposed + " awaiting approval",
      ].filter(Boolean).join(" · ") || "No assigned tasks";
      const summary = [orchestrator === name ? "Orchestrator" : "Participant", online ? "Online" : "Offline"];
      if (view.state) summary.push(workload);
      heading.append(element("h3", name), element("p", summary.join(" · ")));
      card.append(heading);
      if (!view.state) return card;
      const controls = element("div");
      controls.className = "controls";
      const primary = online
        ? button("Open terminal", () => leaveAgentBoard(pane), "terminal.snapshot", "launch")
        : button("Reconnect", () => operationActions.openReconnect(view, entry), "agent.join", "refresh");
      primary.classList.add("primary");
      primary.setAttribute("aria-label", (online ? "Open terminal" : "Reconnect participant") + " · " + name);
      controls.append(primary);
      const tasks = button("Tasks · " + assigned.length, () => {
        if (!isCurrentBoard(view) || view.section !== "participants" || !member(view, name)) return;
        selectBoardSection(view, "tasks");
        planActions.collapsePlanSelection(view);
        const filter = byId("board-task-filter");
        filter.value = view.filter = name;
        renderTasks(view);
        filter.focus();
      }, null, "tasks");
      tasks.setAttribute("aria-label", tasks.textContent + " for " + name);
      tasks.dataset.focusKey = "participant-tasks";
      controls.append(tasks, activityActions.inboxOpener(view, name, true));
      if (online && orchestrator !== name) {
        const lead = button("Set orchestrator", () =>
          void writeBoard(view, "agent.select_orchestrator", () => {
            requireBoard(member(view, name)?.online, "This participant is offline.");
            return { name };
          }, () => "Orchestrator selected."), "agent.select_orchestrator", "check");
        lead.classList.add("participant-admin");
        lead.setAttribute("aria-label", lead.textContent + " · " + name);
        controls.append(lead);
      }
      const leave = button("Remove", () => void writeBoard(view, "agent.leave", () => {
        requireBoard(member(view, name), "This participant is no longer registered.");
        const blocker = participantRemovalBlocker(view, name);
        requireBoard(!blocker, blocker);
        return { name };
      }, () => "Participant removed."), "agent.leave", "close");
      leave.classList.add("participant-admin");
      leave.setAttribute("aria-label", "Remove participant " + name);
      const blocker = participantRemovalBlocker(view, name);
      leave.disabled = Boolean(blocker);
      controls.append(leave);
      card.append(controls);
      if (blocker) {
        const reason = element("p", blocker);
        reason.className = "board-meta participant-removal-reason";
        reason.id = "participant-removal-reason-" + encodeURIComponent(name);
        leave.setAttribute("aria-describedby", reason.id);
        card.append(reason);
      }
      return card;
    }), "button", boardDestination(view));
}
function renderMembers(view) {
  const { participants } = view.state;
  renderApprovalPolicy(view);
  renderParticipantCards(view, view.state);
  renderRegistrationEntries(view);
  const compose = byId("send-agent-message");
  const focusedCompose = document.activeElement === compose;
  compose.disabled = !onlineMembers(view).length;
  compose.hidden = compose.disabled;
  const previousInbox = view.inboxSelection;
  const chooser = byId("inbox-chooser");
  const picker = byId("inbox-recipient");
  const focusedChoice = chooser.contains(document.activeElement);
  const focusedThread = byId("inbox-thread").contains(document.activeElement) || document.activeElement === picker;
  if (!member(view, previousInbox)) {
    const preference = "inbox." + view.workspace;
    if (previousInbox && readBrowserPreference(preference, "") === previousInbox) {
      writeBrowserPreference(preference, "");
    }
    view.inbox.delete(previousInbox);
    view.inboxSelection = participants[0]?.name ?? "";
    view.inboxRequest = null;
  }
  activityActions.renderInboxChooser(view);
  if (view.section === "inbox") {
    if (previousInbox !== view.inboxSelection) void activityActions.readInbox(view);
    if ((focusedCompose && compose.hidden) || (focusedChoice && document.activeElement === chooser) ||
        (focusedThread && !view.inboxSelection)) {
      const currentChoice = picker.getClientRects().length ? picker : chooser.querySelector('[aria-current="true"]');
      (currentChoice ?? boardDestination(view)).focus();
    }
  }
}
function participantRemovalBlocker(view, name) {
  const active = view.plans?.active;
  if (active && (active.lead === name || active.team.includes(name))) {
    return "Close the active goal before removing this participant.";
  }
  if ([...view.state.proposals, ...view.state.tasks].some(({ to }) => to === name)) {
    return "Finish or cancel this participant’s assignments before removing them.";
  }
  return "";
}
const boardPolicyOptions = [...document.querySelectorAll("[data-board-policy]")];
function renderApprovalPolicy(view) {
  const current = view.state?.mode;
  byId("board-policy").hidden = !current;
  if (view.policyDraft?.mode === current) view.policyDraft = null;
  const draft = view.policyDraft;
  const draftLabel = byId("board-policy-draft");
  draftLabel.hidden = !draft;
  draftLabel.textContent = draft ? `Unsaved: ${policyLabel(draft.mode)}` : "";
  const save = byId("save-approval-mode");
  const returnFocus = document.activeElement === save && !draft;
  for (const button of boardPolicyOptions) {
    const mode = button.dataset.boardPolicy;
    button.disabled = !current;
    button.setAttribute("aria-pressed", String(mode === (draft?.mode ?? current)));
    if (mode === draft?.mode) button.setAttribute("aria-describedby", draftLabel.id);
    else button.removeAttribute("aria-describedby");
    if (mode === current) button.setAttribute("aria-current", "true");
    else button.removeAttribute("aria-current");
  }
  save.hidden = !draft;
  if (returnFocus) boardPolicyOptions.find((button) => button.dataset.boardPolicy === current)?.focus();
}
for (const button of boardPolicyOptions) {
  button.addEventListener("click", () => {
    const view = boardView;
    if (!view || !isCurrentBoard(view) || !view.state || view.writing) return;
    const mode = button.dataset.boardPolicy;
    const reviewed = view.state.mode;
    view.policyDraft = mode === reviewed ? null : { mode, reviewed };
    renderApprovalPolicy(view);
  });
}
on("save-approval-mode", "click", () => {
  const view = boardView;
  const draft = view?.policyDraft;
  if (!draft) return;
  void writeBoard(view, "agent.set_approval_mode", () => {
    if (view.state?.mode === draft.mode) {
      boardStatus("Approval mode is already current.");
      return null;
    }
    requireBoard(view.policyDraft === draft && view.state.mode === draft.reviewed,
      "The approval policy changed. Review the current policy before saving.");
    return { mode: draft.mode };
  }, () => {
    if (view.policyDraft === draft) view.policyDraft = null;
    return "Approval mode updated.";
  });
});
async function requireAvailablePane(view, pane, updatePicker) {
  const workspace = await actionRpc("workspace.state", { workspace_id: view.workspace }, "WorkspaceResolved");
  if (isCurrentBoard(view)) updatePicker?.(workspace);
  requireBoard(availableAgentPanes(view, workspace).some(({ id }) => id === pane), "Choose an open, unbound Agent terminal.");
}
async function registrationFields(view, name, pane, updatePicker) {
  requireBoard(/^[A-Za-z0-9._-]{1,64}$/.test(name), "Use 1–64 letters, digits, dots, underscores, or hyphens.");
  requireBoard(!member(view, name), "This name is registered. Use Reconnect participant if it is offline.");
  await requireAvailablePane(view, pane, updatePicker);
  return { name, pane };
}
function openRegistration(view, pane) {
  if (!isCurrentBoard(view) || view.operation || !view.state || view.section !== "participants") return;
  const entries = registrationOptions(view);
  if (!entries.some(([id]) => id === pane)) return;
  let submitted;
  const readDraft = () => ({
    name: valueOf("join-agent-name").trim(), pane: valueOf("join-agent-pane"),
  });
  const sameDraft = ({ name, pane }) => name === valueOf("join-agent-name").trim() && pane === valueOf("join-agent-pane");
  const refreshPicker = (workspace) => {
    const confirm = byId("board-operation-submit");
    const hadFocus = document.activeElement === confirm;
    confirm.disabled = !updateAgentPicker("join-agent-pane", registrationOptions(view, workspace));
    if (hadFocus && confirm.disabled) byId("join-agent-pane").focus();
  };
  operationActions.openBoardOperation(view, "Register participant", "Register participant", "agent.join", (fields) => {
    const name = textInput();
    name.required = true;
    name.maxLength = 64;
    labeledInput(fields, "Participant name", "join-agent-name", name);
    const picker = requiredSelect(fields, "join-agent-pane", "Agent terminal", entries, pane);
    picker.addEventListener("change", () => refreshPicker());
  }, async (_, draft) => {
    requireBoard(draft.pane, "Choose an open, unbound Agent terminal.");
    const operation = view.operation;
    const values = await registrationFields(view, draft.name, draft.pane, (workspace) => {
      if (view.operation !== operation) return;
      renderRegistrationEntries(view, workspace);
      refreshPicker(workspace);
    });
    requireBoard(view.operation !== operation || sameDraft(draft), "The registration draft changed. Review it and submit again.");
    return values;
  }, () => "Participant registered.", refreshPicker, {
    registration: true,
    capture: () => (submitted = readDraft()),
    shouldClose: () => sameDraft(submitted),
    returnFocus: () => byId("board-registration").querySelector('[data-focus-key="' + CSS.escape(pane) + '"]') ??
      byId("refresh-participants"),
  });
}

function requiredText(parent, id, label, maximum, value = "", rows = 3) {
  const input = labeledArea(parent, id, label, value, rows);
  input.required = true;
  input.maxLength = maximum;
  return input;
}
function requiredSelect(parent, id, label, options, preferred) {
  const select = selectOptions(options, preferred);
  select.required = true;
  labeledInput(parent, label, id, select);
  return select;
}
function updateRequiredOptions(id, options, placeholder) {
  const control = byId(id);
  const prior = control.value;
  const choices = [["", placeholder], ...options];
  if (prior && !options.some(([id]) => id === prior)) {
    choices.push([prior, control.selectedOptions[0].textContent.replace(/ · unavailable$/, "") + " · unavailable", true]);
  }
  fillSelect(control, choices, prior);
}
function readNonEmpty(id, message) {
  const value = valueOf(id).trim();
  requireBoard(value, message);
  return value;
}

document.addEventListener("keydown", (event) => {
  const view = boardView;
  if (event.key !== "Escape" || event.isComposing || event.keyCode === 229 ||
      !view || !event.target.closest?.("#agent-board") || dialogs.some((dialog) => dialog.open)) return;
  event.preventDefault();
  if (!isCurrentBoard(view)) leaveAgentBoard();
  else if (view.operation) operationActions.backBoardOperation(view);
  else if (view.resultDetail !== null) activityActions.closeResultDetails(view);
  else if (view.details) closeTaskDetails(view);
  else if (view.attentionPlan && view.section === "tasks") planActions.closeAttentionPlan(view);
  else if (view.planSelection.expandedPlan && view.section === "tasks") planActions.closePlanDetail(view);
  else if (view.planOverview && view.section === "tasks") planActions.setPlanOverview(view, false);
  else leaveAgentBoard();
});
document.addEventListener("workbench:events", ({ detail }) => {
  const view = boardView;
  if (!view || !isCurrentBoard(view)) return;
  if (detail.gap || detail.events.some(({ workspace_id: workspace, action }) => workspace === view.workspace && action.startsWith("agent."))) {
    void refreshBoard(view);
  }
});
document.addEventListener("workbench:workspace", () => {
  const view = boardView;
  if (!view) return;
  if (!session.activeWorkspace) return leaveAgentBoard(null, false);
  if (!isCurrentBoard(view)) return showAgentBoard(false);
  if (view.state) {
    renderBoardSetup(view);
    renderMembers(view);
    planActions.renderPlanBoard(view);
  }
  if (Date.now() - view.lastRead > 4500) void refreshBoard(view);
});

export {
  activeTask, agentRead, availableAgentPanes, boardBrief, boardDestination, boardParticipants, boardSetupStep, boardStatus,
  captureBoardVisit, clearBoardStatus, closeTaskDetails, currentBoardView, dispatchLabel, emptyEventPage, focusAttention,
  isCurrentBoard, leaveAgentBoard, member, onlineMembers, openBoardSetup, orchestrator, participantOptions, policyDescription,
  policyLabel, proposalById, readNonEmpty, registrationFields, renderAttention, renderDispatchEntry, renderMembers,
  renderTaskDetails, requireAvailablePane, requireBoard, requiredSelect, requiredText, selectBoardSection,
  setBoardDraftControls, showAgentBoard, startAgentBoard, taskById, updateBoardPanel, updateRequiredOptions, writeBoard,
};
