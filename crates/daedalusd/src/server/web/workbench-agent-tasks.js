import {
  APPROVE_TASK, ARTIFACTS, CANCEL_TASK, CLAIM_NEXT, DONE_WHEN, NO_ARTIFACTS, OFFLINE_ASSIGNMENT, OPEN_TERMINAL,
  REDISPATCH, REJECT_TASK, REPORT_RESULT, TASK_DETAILS, TASK_NO_LONGER_OPEN, offlineNote, taskDrawerMeta, taskPill,
} from "./workbench-agent-board-copy.js";
import {
  boardActions, boardListAnchor, boardRegionFocus, currentBoardView, isCurrentBoard, openDrawer, restoreBoardListAnchor,
} from "./workbench-agent-board.js";
import { focusDrawerClose, paintDrawer, registerDrawer } from "./workbench-agent-drawer.js";
import { boardEvents, member, proposalById, requireBoard, taskById } from "./workbench-agent-model.js";
import { claimNext, renderWork } from "./workbench-agent-work.js";
import { button, byId, element, on } from "./workbench-ui.js";

// The task drawer, and the panel that shows whichever drawer is open.
let operationActions;
let paneSummary;

// The attention band imports the team dialog, which imports this module, so its functions
// arrive at start.
let attention;
const focusAttention = (...args) => attention.focusAttention(...args);
const renderAttention = (...args) => attention.renderAttention(...args);
const syncSetupStep = (...args) => attention.syncSetupStep(...args);

function startAgentTasks(operations, workbench, attentionActions) {
  operationActions = operations;
  paneSummary = workbench.paneSummary;
  attention = attentionActions;
}

function boardBrief(task, { includeGoal = false, inspector = false } = {}) {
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

// Which drawer is in front: an editor, a task, a result, an agent or the goals. With an editor
// and the goals both open, the one opened last is in front.
function frontDrawer(view) {
  if (!view) return "";
  // The Start dialog's team modes; its New goal mode is the goal draft, an operation.
  if (view.startDialog && view.startDialog.mode !== "new_goal") return "start";
  const goalInFront = Boolean(view.planOverview) && (view.drawerFront === "goal" || !view.operation);
  if (view.operation && !goalInFront) return "operation";
  if (view.details) return "task";
  if (view.resultDetail !== null && view.resultDetail !== undefined) return "result";
  if (view.agentDrawer) return "agent";
  return view.planOverview ? "goal" : "";
}

// Direct writes share writeBoard's lock. Keep focus on the decision until the drawer closes.
function syncTaskWriteControls(view) {
  for (const control of document.querySelectorAll(":is(#board-drawer, #board-attention-list) button[data-agent-action]")) {
    if (!["agent.approve", "agent.reject", "agent.claim"].includes(control.dataset.agentAction)) continue;
    if (view?.writing) control.setAttribute("aria-disabled", "true");
    else control.removeAttribute("aria-disabled");
  }
}

// Shows the drawer while one is open, names what it shows and fills its frame.
function updateBoardPanel() {
  const boardView = currentBoardView();
  const content = byId("board-content");
  const drawer = frontDrawer(boardView);
  if (drawer === "operation") {
    const action = boardView.operation.action;
    content.dataset.panel = ["agent.dispatch", "agent.finish", "agent.join"].includes(action) ? "editor" : "inspector";
  } else if (drawer === "task" || drawer === "result" || drawer === "start") {
    content.dataset.panel = "inspector";
  } else {
    delete content.dataset.panel;
  }
  if (drawer) content.dataset.drawer = drawer;
  else delete content.dataset.drawer;
  const goalInFront = drawer === "goal";
  content.toggleAttribute("data-goal-front", goalInFront);
  content.dataset.goalView = goalInFront ? boardView.goalView?.kind ?? "history" : "";
  byId("board-operation").hidden = !boardView?.operation || drawer !== "operation";
  byId("board-start-dialog").hidden = drawer !== "start";
  byId("board-drawer").hidden = !drawer;
  // The drawer covers Needs you, the work and the conversation, as on the native board; what it
  // covers leaves the tab order so focus never lands behind it. Team stays beside it.
  for (const id of ["board-needs", "board-flow"]) byId(id).inert = Boolean(drawer);
  byId("board-draft-controls").hidden = content.dataset.panel !== "editor" || Boolean(boardView.operation?.goalDraft);
  const overview = Boolean(boardView?.planOverview) && !boardView.operation;
  byId("agent-board").toggleAttribute("data-plan-overview", overview);
  paintDrawer(boardView, drawer);
  syncTaskWriteControls(boardView);
  if (boardView) syncSetupStep(boardView);
}

function showTaskDetails(view, id, attentionOrigin = null) {
  if (!isCurrentBoard(view) || !taskById(view, id)) return;
  operationActions.closeBoardOperation(view, false);
  openDrawer(view, "task");
  if (!view.details) view.detailsAnchor = boardListAnchor();
  view.details = id;
  view.detailsAttentionOrigin = attentionOrigin;
  renderAttention(view, boardActions);
  renderWork(view, boardActions);
  updateBoardPanel();
  byId("board-drawer-body").scrollTop = 0;
  focusDrawerClose();
}
function closeTaskDetails(view, focus = true) {
  if (!view.details) return;
  const id = view.details;
  const origin = view.detailsAttentionOrigin;
  const anchor = view.detailsAnchor;
  view.detailsAnchor = null;
  view.details = null;
  view.detailsAttentionOrigin = null;
  updateBoardPanel();
  if (view.state) {
    renderAttention(view, boardActions);
    renderWork(view, boardActions);
  }
  if (focus) restoreBoardListAnchor(anchor);
  if (focus && origin) focusAttention(view, origin);
  else if (focus) {
    const card = [...byId("board-columns").querySelectorAll("[data-focus-group]")].find((item) => item.dataset.focusGroup === id);
    (card?.querySelector("button") ?? boardRegionFocus())?.focus();
  }
}

function section(text) {
  const heading = element("h3", text);
  heading.className = "board-drawer-section";
  return heading;
}

// The task drawer: the task's pill and goal, its route and age, "Done when", "Artifacts", the
// offline note and the way to its agent's terminal, with the decisions its stage allows in the
// footer, the primary one last. The browser mirror of the native `rows::details`.
function taskDrawer(view) {
  const id = view.details;
  const task = taskById(view, id);
  if (!task) {
    // As native: the retained brief's goal as the title, and Cancelled when the board's events
    // say so.
    const events = boardEvents(view);
    const retained = events.toReversed().find(({ kind, task }) =>
      (kind === "task_proposed" || kind === "task_dispatched") && task?.id === id)?.task;
    const cancelled = events.some(({ kind, task }) => kind === "task_cancelled" && task === id);
    return { label: TASK_DETAILS, pill: cancelled ? taskPill.cancelled : null, title: retained?.goal ?? TASK_DETAILS,
      actions: null, footer: null,
      content: { signature: "gone", render: () => [Object.assign(element("p", TASK_NO_LONGER_OPEN), { className: "board-drawer-note" })] } };
  }
  const stage = proposalById(view, id) ? "proposal" : task.claimed ? "claimed" : "queued";
  const recipient = member(view, task.to);
  const online = Boolean(recipient?.online);
  const terminal = online && paneSummary(recipient.pane)?.role === "agent" ? recipient.pane : null;
  const busy = Boolean(view.state.managed_busy?.includes(task.to));
  const nowMs = Date.now();
  const meta = taskDrawerMeta(task, nowMs);
  return {
    label: TASK_DETAILS,
    pill: taskPill.forStage(stage),
    title: task.goal,
    actions: null,
    content: {
      signature: [id, task, stage, online, terminal, meta],
      render: () => {
        const nodes = [Object.assign(element("p", meta), { className: "board-meta" })];
        if (!online) {
          const note = element("p", stage === "proposal" ? offlineNote(task.to) : OFFLINE_ASSIGNMENT);
          note.className = "board-drawer-note";
          nodes.push(note);
        }
        const done = element("p", task.done_when);
        done.className = "board-drawer-brief";
        nodes.push(section(DONE_WHEN), done, section(ARTIFACTS));
        if (task.artifacts.length) {
          const list = element("ul");
          list.className = "board-drawer-brief";
          list.append(...task.artifacts.map((artifact) => element("li", artifact)));
          nodes.push(list);
        } else nodes.push(Object.assign(element("p", NO_ARTIFACTS), { className: "board-drawer-brief" }));
        if (terminal) nodes.push(button(OPEN_TERMINAL, () => {
          const current = member(view, taskById(view, task.id)?.to);
          if (current?.online && current.pane === terminal && isCurrentBoard(view)) boardActions.leaveAgentBoard(terminal);
        }, "terminal.snapshot", "launch"));
        return nodes;
      },
    },
    footer: {
      signature: [id, stage, online, busy],
      render: () => {
        const decisions = [
          button(CANCEL_TASK, () => operationActions.openCancelTask(view, task, false), "agent.cancel", "close"),
        ];
        if (stage !== "claimed") {
          const redispatch = button(REDISPATCH, () => operationActions.openCancelTask(view, task, true), "agent.cancel", "forward");
          redispatch.dataset.focusKey = "redispatch";
          decisions.push(redispatch);
        }
        const primary = (control) => {
          control.classList.add("primary");
          decisions.push(control);
        };
        const decide = (action, label, message, icon) => button(label, () => void boardActions.writeBoard(view, action, () => {
          requireBoard(proposalById(view, task.id), "This proposal is no longer pending.");
          return { task: task.id };
        }, (_, selected) => {
          if (selected) boardActions.closeTaskDetails(view, byId("board-drawer").contains(document.activeElement));
          return message;
        }), action, icon);
        if (stage === "proposal") {
          decisions.push(decide("agent.reject", REJECT_TASK, "Task rejected.", "close"));
          primary(decide("agent.approve", APPROVE_TASK, "Task approved.", "check"));
        } else if (stage === "queued" && online && !busy) {
          primary(button(CLAIM_NEXT, () => claimNext(view, task.to, boardActions), "agent.claim", "forward"));
        } else if (stage === "claimed" && online) {
          primary(button(REPORT_RESULT, () => operationActions.openFinishTask(view, task), "agent.finish", "output"));
        }
        return decisions;
      },
    },
  };
}
registerDrawer("task", taskDrawer);

// The board re-reads its tasks: the open task drawer follows.
function renderTaskDetails() {
  updateBoardPanel();
}

export {
  boardBrief, closeTaskDetails, frontDrawer, renderTaskDetails, setBoardDraftControls, showTaskDetails,
  startAgentTasks, syncTaskWriteControls, updateBoardPanel,
};
