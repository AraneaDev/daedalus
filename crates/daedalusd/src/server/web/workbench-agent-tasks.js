import {
  boardActions, boardDestination, boardListAnchor, currentBoardView, isCurrentBoard, restoreBoardListAnchor,
} from "./workbench-agent-board.js";
import { focusAttention, renderAttention } from "./workbench-agent-attention.js";
import { member, onlineMembers, orchestrator, proposalById, requireBoard, taskById } from "./workbench-agent-model.js";
import { button, byId, element, on, stableList } from "./workbench-ui.js";

// The Tasks tab: standalone task lists, claim controls and the task inspector.
let operationActions;
let paneSummary;

function startAgentTasks(operations, workbench) {
  operationActions = operations;
  paneSummary = workbench.paneSummary;
}

function hasStandaloneWorkToClaim(view, name) {
  const assigned = view.state.tasks.filter(({ to }) => to === name);
  return member(view, name)?.online && assigned.some(({ claimed }) => !claimed) && !assigned.some(({ claimed }) => claimed);
}

function managedClaimBlocker(view, name) {
  return view.state.managed_busy?.includes(name) ? name + " has a managed task to finish or recover." : "";
}

function renderTasks(view, actions) {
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
      const next = element("p", view.filter
        ? "Choose All participants to see every task, or use Propose task to assign one."
        : "Use Propose task to assign work to a participant.");
      next.className = "board-meta";
      return [element("p", view.filter ? "No standalone tasks for " + view.filter + "." : "No standalone tasks yet."), next];
    }
    // A stage with no tasks would only add an empty heading or an empty column, so the
    // stage that has tasks takes the full width.
    return groups.filter(([, , items]) => items.length).map(([label, , items]) => {
      const group = element("section");
      group.className = "board-task-group";
      group.setAttribute("aria-label", label);
      const heading = element("h3", label);
      const count = element("span", " · " + items.length);
      count.className = "board-count";
      heading.append(count);
      group.append(heading);
      for (const task of items) {
        const card = element("article");
        card.className = "board-task-card";
        card.dataset.focusGroup = task.id;
        const inspect = button(task.goal, () => actions.showTaskDetails(view, task.id));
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
    return button("Claim next · " + name, () => void actions.writeBoard(view, "agent.claim", () => {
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

function updateBoardPanel() {
  const boardView = currentBoardView();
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
// On a wide board Propose task and New goal end the tabs' row. On a phone that row is full,
// so they join Refresh in the context row rather than adding a row of their own.
function placeBoardTaskActions() {
  const taskActions = byId("board-task-actions");
  const focused = taskActions.contains(document.activeElement) ? document.activeElement : null;
  const target = wideBoardHeader.matches ? byId("board-nav-row") : byId("board-header-actions");
  if (taskActions.parentElement === target) return;
  target.append(taskActions);
  focused?.focus({ preventScroll: true });
}
wideBoardHeader.addEventListener("change", placeBoardRefresh);
function placeBoardRefresh() {
  placeBoardTaskActions();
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
  renderAttention(view, boardActions);
  renderTasks(view, boardActions);
  renderTaskDetails(view, boardActions);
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
    renderAttention(view, boardActions);
    renderTasks(view, boardActions);
  }
  if (focus) restoreBoardListAnchor(anchor);
  if (focus && origin) focusAttention(view, origin);
  else if (focus) {
    const card = [...byId("board-task-list").querySelectorAll("[data-focus-group]")].find((item) => item.dataset.focusGroup === id);
    (card?.querySelector("button") ?? boardDestination(view))?.focus();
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
      ...(!online ? [element("p", "The recipient is offline. Reconnect them in Participants to keep the assignment.")] : []), controls];
  }, "button, #board-task-heading", byId("board-detail-back"));
  byId("board-detail").hidden = false;
  updateBoardPanel();
}

export {
  boardBrief, closeTaskDetails, renderTaskDetails, renderTasks, setBoardDraftControls, showTaskDetails, startAgentTasks,
  updateBoardPanel,
};
