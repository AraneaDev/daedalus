import {
  boardActions, boardListAnchor, boardRegionFocus, currentBoardView, isCurrentBoard, openDrawer, restoreBoardListAnchor,
} from "./workbench-agent-board.js";
import { focusAttention, renderAttention, syncSetupStep } from "./workbench-agent-attention.js";
import { member, orchestrator, proposalById, requireBoard, taskById } from "./workbench-agent-model.js";
import { renderWork } from "./workbench-agent-work.js";
import { button, byId, element, on, stableList } from "./workbench-ui.js";

// The task drawer, and the panel that shows whichever drawer is open.
let operationActions;
let paneSummary;

function startAgentTasks(operations, workbench) {
  operationActions = operations;
  paneSummary = workbench.paneSummary;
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

// Shows the drawer while one of its panels or the goals is open, and names what it shows.
function updateBoardPanel() {
  const boardView = currentBoardView();
  const content = byId("board-content");
  const drawer = !byId("board-operation").hidden ? "operation"
    : !byId("board-detail").hidden ? "task"
      : !byId("board-result-detail").hidden ? "result"
        : boardView?.planOverview ? "goal" : "";
  if (drawer === "operation") {
    const action = boardView.operation.action;
    content.dataset.panel = ["agent.dispatch", "agent.finish", "agent.join", "agent.send"].includes(action) ? "editor" : "inspector";
  } else if (drawer === "task" || drawer === "result") {
    content.dataset.panel = "inspector";
  } else {
    delete content.dataset.panel;
  }
  if (drawer) content.dataset.drawer = drawer;
  else delete content.dataset.drawer;
  // With an editor and the goals both open, the one opened last is in front.
  const goalInFront = Boolean(boardView?.planOverview) && (boardView.drawerFront === "goal" || !boardView.operation);
  content.toggleAttribute("data-goal-front", goalInFront);
  byId("board-drawer").hidden = !drawer;
  // The drawer covers Needs you, the work and the conversation, as on the native board; what it
  // covers leaves the tab order so focus never lands behind it. Team stays beside it.
  for (const id of ["board-needs", "board-flow"]) byId(id).inert = Boolean(drawer);
  byId("board-draft-controls").hidden = content.dataset.panel !== "editor" || Boolean(boardView.operation?.goalDraft);
  const overview = Boolean(boardView?.planOverview) && !boardView.operation;
  byId("agent-board").toggleAttribute("data-plan-overview", overview);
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
  renderTaskDetails(view, boardActions);
  byId("board-drawer").scrollTop = 0;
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
on("board-detail-back", "click", () => closeTaskDetails(currentBoardView()));

function renderTaskDetails(view, actions) {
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
        controls.append(button(label, () => void actions.writeBoard(view, action, () => {
          requireBoard(proposalById(view, task.id), "This proposal is no longer pending.");
          return { task: task.id };
        }, (_, selected) => {
          if (selected) actions.closeTaskDetails(view, byId("board-detail").contains(document.activeElement));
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
      if (current?.online && current.pane === terminal && isCurrentBoard(view)) actions.leaveAgentBoard(terminal);
    }, "terminal.snapshot", "launch"));
    const state = element("p", proposed ? "Needs approval" : task.claimed ? "In progress" : "Queued");
    state.className = "sr-only";
    return [title, state, boardBrief(task, { inspector: true }),
      ...(!online ? [element("p", "The recipient is offline. Reconnect them in Team to keep the assignment.")] : []), controls];
  }, "button, #board-task-heading", byId("board-detail-back"));
  byId("board-detail").hidden = false;
  updateBoardPanel();
}

export {
  boardBrief, closeTaskDetails, renderTaskDetails, setBoardDraftControls, showTaskDetails, startAgentTasks,
  updateBoardPanel,
};
