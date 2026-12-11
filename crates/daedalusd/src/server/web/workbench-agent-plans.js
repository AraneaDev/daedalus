import { renderFirstRun } from "./workbench-agent-first-run.js";
import { openStartDialog } from "./workbench-agent-team.js";
import { MODES } from "./workbench-agent-team-model.js";
import { closeResultDetails } from "./workbench-agent-conversation.js";
import {
  BACK_TO_PLAN, CONFIRM_TERMINAL_STOPPED, GOAL_TABLE, HISTORY, OPEN_TERMINAL, REVIEW, REVIEW_RECOVERY, SEND_BACK,
  approveRevision, goalPill, markLabel, recoveryDetail, revisionChanges, revisionTitle,
} from "./workbench-agent-board-copy.js";
import {
  boardActions, boardSetupStep, boardStatus, clearBoardStatus, isCurrentBoard, leaveAgentBoard, openBoardSetup,
  openDrawer, renderGoalLine, writeBoard,
} from "./workbench-agent-board.js";
import { requiredSelect, requiredText } from "./workbench-agent-forms.js";
import { focusAttention, renderAttention } from "./workbench-agent-attention.js";
import {
  beginGoalDraft, canCreateGoal, reconcileGoalCreate, renderGoalEntry, startGoalDraft,
} from "./workbench-agent-goal-draft.js";
import { requireBoard } from "./workbench-agent-model.js";
import { closeBoardOperation, openBoardOperation, updateBoardOperationOptions } from "./workbench-agent-operations.js";
import { registerDrawer, renderMembers } from "./workbench-agent-drawer.js";
import { closeTaskDetails, updateBoardPanel } from "./workbench-agent-tasks.js";
import { localClipboardWrite } from "./workbench-client-local.js";
import { button, byId, element, stableList, valueOf } from "./workbench-ui.js";
import { actionRpc, originLabels, paneSummary, session } from "./workbench.js";

const planStatus = {
  waiting_for_plan: "Waiting for plan", awaiting_approval: "Awaiting approval", running: "In progress",
  completed: "Completed", cancelled: "Cancelled",
};
const planTaskStatus = {
  interrupted: "Interrupted", blocked: "Blocked", running: "In progress", ready: "Ready",
  waiting_on_prerequisites: "Waiting on prerequisites", waiting_for_assignee: "Waiting for assignee",
  waiting_for_writer: "Waiting for writer", done: "Done", cancelled: "Cancelled",
};
const planSelections = new Map();

function planSelection(workspace) {
  if (!planSelections.has(workspace)) planSelections.set(workspace, {});
  return planSelections.get(workspace);
}

function renderPlanSurfaces(view) {
  updatePlanBoard(view);
  if (view.state) renderMembers(view, boardActions);
}

function applyPlanWriteReply(view, board) {
  view.plans = board;
  renderPlanSurfaces(view);
}

function readPlanBoard(view) {
  if (view.planRead) return view.planRead;
  view.planRead = actionRpc("agent.plan.get", { workspace_id: view.workspace }, "AgentPlan")
    .then(({ board }) => {
      if (!isCurrentBoard(view)) return;
      view.plans = board;
      view.planError = "";
      clearBoardStatus("plan-read");
      reconcileGoalCreate(view);
      renderPlanSurfaces(view);
    }).catch((error) => {
      if (isCurrentBoard(view)) {
        view.planError = error.message;
        updatePlanBoard(view);
      }
      throw error;
    }).finally(() => { view.planRead = null; });
  return view.planRead;
}

function planText(label, value) {
  const row = element("div");
  row.append(element("dt", label), element("dd", value));
  return row;
}

function planTerminalRows(view, plan) {
  const people = element("ul");
  people.className = "plan-team";
  for (const name of new Set([plan.lead, ...plan.team])) {
    const agent = view.plans.participants.find((agent) => agent.name === name);
    const row = element("li");
    row.dataset.focusGroup = "plan-person-" + name;
    const role = name === plan.lead ? "Lead" : "Teammate";
    if (agent?.online) {
      const open = button(role + " · " + name + " · Open pane", () => {
        if (isCurrentBoard(view) && paneSummary(agent.pane)) leaveAgentBoard(agent.pane);
      }, "terminal.snapshot");
      open.disabled = !paneSummary(agent.pane);
      row.append(open);
    } else row.append(element("span", role + " · " + name + " · Offline"));
    people.append(row);
  }
  return people;
}

function planCli(view, plan) {
  const details = element("details");
  details.className = "plan-cli";
  details.open = view.planSelection.openPlanCli === plan.id;
  details.addEventListener("toggle", () => {
    if (details.isConnected && details.open) view.planSelection.openPlanCli = plan.id;
    else if (details.isConnected && view.planSelection.openPlanCli === plan.id) view.planSelection.openPlanCli = null;
  });
  const summary = element("summary", "Agent CLI");
  summary.dataset.focusKey = "agent-cli";
  details.append(summary);
  const claim = "claim " + plan.id + " ASSIGNEE";
  const report = "report " + plan.id + " TASK_ID ATTEMPT_ID ASSIGNEE ";
  const commands = [
    ["Lead checks the goal", "status"],
    ["Lead proposes tasks", "propose " + plan.id + " " + plan.revision + " " + plan.lead + " --file tasks.json"],
    ["Assignee claims ready work", claim],
    ["Assignee reports a result", report + "completed --file result.json"],
    ["Assignee reports a blocker", report + "blocked --file result.json"],
  ];
  const list = element("dl");
  for (const [label, command] of commands) {
    const entry = planText(label, "");
    entry.querySelector("dd").append(element("code", "daedalus-ctl agent plan " + command + " --workspace " + view.workspace));
    list.append(entry);
  }
  details.append(list);
  return details;
}

function appendPlanResult(parent, result) {
  parent.append(element("p", result.summary));
  if (!result.artifacts.length) return;
  const artifacts = element("ul");
  artifacts.setAttribute("aria-label", "Handoff artifacts");
  const labels = { git_commit: "Commit", workspace_path: "Path", test_summary: "Tests" };
  for (const { kind, value } of result.artifacts) {
    const item = element("li", (labels[kind] ?? kind) + " ");
    item.append(element("code", value));
    artifacts.append(item);
  }
  parent.append(artifacts);
}

function planTaskDetails(view, plan, task, active) {
  const { spec, attempts, recoveries, status } = task;
  const details = element("div");
  details.className = "plan-task-details";
  const facts = element("dl");
  const taskGoal = (id) => plan.tasks.find(({ spec }) => spec.id === id)?.spec.goal ?? id;
  facts.append(planText("Task ID", spec.id), planText("Done when", spec.done_when),
    planText("Prerequisites", spec.dependencies.map((id) => taskGoal(id) + " (" + id + ")").join(", ") || "None"));
  if (spec.expected_outputs.length) {
    const row = planText("Expected outputs", "");
    const list = element("ul");
    list.append(...spec.expected_outputs.map((output) => element("li", output)));
    row.querySelector("dd").append(list);
    facts.append(row);
  }
  details.append(facts);
  const handoffs = plan.tasks.filter(({ spec: prerequisite, status }) =>
    status === "done" && spec.dependencies.includes(prerequisite.id));
  if (handoffs.length) {
    details.append(element("h5", "Prerequisite results"));
    const results = element("ul");
    for (const prerequisite of handoffs) {
      const item = element("li");
      item.append(element("strong", prerequisite.spec.goal));
      const result = prerequisite.attempts.at(-1)?.result;
      if (result) appendPlanResult(item, result);
      results.append(item);
    }
    details.append(results);
  }
  if (attempts.length) {
    const log = element("ol");
    log.setAttribute("aria-label", "Attempt history");
    for (const [index, attempt] of attempts.entries()) {
      const row = element("li");
      const recovered = recoveries.filter(({ attempt_id }) => attempt_id === attempt.id);
      const outcome = attempt.outcome === "completed" ? "Done" : attempt.outcome === "blocked" ? "Blocked" :
        index < attempts.length - 1 || recovered.length ? "Interrupted" : planTaskStatus[status];
      row.append(element("strong", "Attempt " + (index + 1) + " · " + attempt.assignee + " · " + outcome));
      if (attempt.result) appendPlanResult(row, attempt.result);
      for (const recovery of recovered) {
        row.append(element("p", "Recovered for " + recovery.assignee + " · " + (originLabels[recovery.origin] ?? recovery.origin)));
      }
      log.append(row);
    }
    details.append(element("h5", "Attempt history"), log);
  }
  if (active && plan.status === "running" && ["blocked", "interrupted"].includes(status) && attempts.length) {
    const attempt = attempts.at(-1);
    const hold = spec.access === "write" && view.plans.write_holds.find(({ pane }) => pane === attempt.pane);
    if (hold) details.append(element("p", hold.can_confirm
      ? "The previous write terminal’s status is uncertain. Confirm that it stopped before recovering this task."
      : "Stop the previous write terminal or let it report a blocker before recovering this task."));
    const options = view.plans.participants.filter(({ name }) => plan.team.includes(name) || name === plan.lead);
    const controls = element("div");
    controls.className = "controls";
    const retry = button("Retry", () => openTaskRecovery(view, plan, task, attempt, [], hold), "agent.plan.apply");
    retry.disabled = (hold && !hold.can_confirm) || !options.some(({ name }) => name === spec.assignee);
    const others = options.filter(({ name }) => name !== spec.assignee);
    const reassign = button("Reassign", () => openTaskRecovery(view, plan, task, attempt, others, hold), "agent.plan.apply");
    reassign.disabled = (hold && !hold.can_confirm) || !others.length;
    controls.append(retry, reassign);
    details.append(controls);
  }
  return details;
}

function focusPlanControl(key, focusKey) {
  const card = [...byId("board-plan").querySelectorAll("[data-focus-group]")]
    .find((node) => node.dataset.focusGroup === key);
  card?.querySelector('[data-focus-key="' + focusKey + '"]')?.focus();
}

function planAttentionItems(view, item) {
  const plans = view.plans;
  const active = plans?.active;
  const revisions = [];
  const reviews = [];
  if (active?.status === "awaiting_approval") {
    revisions.push(item("revision", [active.id, active.revision],
      revisionTitle(active.revision, active.tasks.length, active.lead), active.goal, REVIEW, {
        planId: active.id,
        more: view.writing === "plan" ? []
          : [[approveRevision(active.revision), () => approvePlanRevision(view, active), "agent.plan.apply"]],
      }));
  }

  const holds = plans?.write_holds ?? [];
  const currentWriterPanes = new Set();
  if (active?.status === "running") {
    for (const { spec, status, attempts } of active.tasks) {
      const attempt = attempts.at(-1);
      if (!attempt) continue;
      const recovering = status === "blocked" || status === "interrupted";
      const hold = spec.access === "write" && holds.find(({ pane }) => pane === attempt.pane);
      if (hold && (recovering || status === "running")) currentWriterPanes.add(hold.pane);
      if (!recovering) continue;
      reviews.push(item("recovery", [active.id, spec.id, attempt.id], spec.goal,
        recoveryDetail(status === "interrupted", active.goal, Boolean(hold)), REVIEW_RECOVERY,
        { planId: active.id, taskId: spec.id }));
    }
  }

  const writerHolds = [];
  for (const { pane, can_confirm } of holds) {
    if (currentWriterPanes.has(pane)) continue;
    const terminal = paneSummary(pane);
    const participant = plans.participants.find((entry) => entry.pane === pane);
    const label = participant ? participant.name + " terminal" : "Terminal " + pane;
    const disabled = !can_confirm && !terminal;
    const reason = "Previous write terminal holds new write work.";
    writerHolds.push(item("writer", [pane], label, disabled ? "Terminal unavailable · " + reason : reason,
      can_confirm ? CONFIRM_TERMINAL_STOPPED : OPEN_TERMINAL, { pane, canConfirm: can_confirm, disabled }));
  }
  return { revisions, recoveries: reviews, writerHolds };
}

function approvePlanRevision(view, plan) {
  const update = { plan_id: plan.id, revision: plan.revision };
  void writeBoard(view, "agent.plan.apply", () => planCommand(view, { kind: "approve", ...update }),
    () => "Revision " + plan.revision + " approved.");
}

// Opens the goal drawer on one of its tasks, from a Work card.
function openPlanTask(view, planId, taskId, opener) {
  if (!isCurrentBoard(view)) return;
  openDrawer(view, "goal", opener, { kind: "task", planId, taskId });
}

// Review in Needs you opens the goal drawer, as natively: a revision on its plan with the
// decisions in the footer, a recovery on the interrupted task. Closing it returns focus to the
// Review that opened it.
function openAttentionPlan(view, target, origin) {
  if (!isCurrentBoard(view)) return;
  closeBoardOperation(view, false);
  const goalView = target.kind === "recovery"
    ? { kind: "task", planId: target.planId, taskId: target.taskId } : { kind: "plan", planId: target.planId };
  openDrawer(view, "goal", null, goalView);
  view.drawerAttention = origin;
}

function closePlanDetail(view, { hidePlan = false } = {}) {
  const { expandedTask, expandedPlan } = view.planSelection;
  const task = !hidePlan && expandedTask;
  if (!task) view.planSelection.expandedPlan = null;
  view.planSelection.expandedTask = null;
  updatePlanBoard(view);
  focusPlanControl(task || expandedPlan, task ? "task-details" : "plan-details");
}

function openStopConfirmation(view, pane) {
  openPlanOperation(view, "Confirm terminal stopped", "Confirm stopped", (fields) => {
    fields.append(element("p", "Confirm that the write process in terminal " + pane + " has stopped."));
  }, () => ({ kind: "confirm_stopped", pane }), "Write hold released.");
}

function planTaskCard(view, plan, task, active, actions) {
  const card = element("article");
  const key = plan.id + "/" + task.spec.id;
  card.dataset.focusGroup = key;
  const access = task.spec.access === "write" ? "Write" : "Read-only";
  const open = view.planSelection.expandedTask === key;
  card.className = "plan-task-row";
  const toggle = button(access + " · " + task.spec.assignee + " · " + task.spec.goal,
    () => actions.toggleTaskDetails(view, key, open));
  toggle.dataset.focusKey = "task-details";
  toggle.setAttribute("aria-expanded", String(open));
  card.append(toggle);
  if (open) {
    const details = planTaskDetails(view, plan, task, active);
    details.setAttribute("role", "region");
    details.setAttribute("aria-label", "Task details · " + task.spec.goal);
    details.prepend(element("h4", "Task details"));
    card.append(details);
  }
  return card;
}

function planTaskGroups(view, plan, active, actions, { expanded = false } = {}) {
  const groups = element("div");
  groups.className = "plan-task-groups";
  const summary = element("ul");
  summary.className = "plan-counts";
  summary.setAttribute("aria-label", "Task progress");
  for (const [state, label] of Object.entries(planTaskStatus)) {
    const tasks = plan.tasks.filter(({ status }) => status === state);
    if (!tasks.length) continue;
    const title = label + " (" + tasks.length + ")";
    if (expanded) {
      const group = element("section");
      const cards = element("div");
      cards.className = "product-list";
      cards.append(...tasks.map((task) => planTaskCard(view, plan, task, active, actions)));
      group.append(element("h3", title), cards);
      groups.append(group);
    } else summary.append(element("li", title));
  }
  return expanded ? groups : summary;
}

function nextGoalAction(plan) {
  if (plan.status === "waiting_for_plan") return plan.lead + " proposes a plan";
  if (plan.status === "awaiting_approval") return "Operator reviews revision " + plan.revision;
  if (plan.status !== "running") return "";
  const steps = [
    [["blocked", "interrupted"], () => "Operator reviews task recovery"],
    [["ready"], (task) => task.spec.assignee + " can start a task"],
    [["running"], (task) => task.spec.assignee + " is working"],
    [["waiting_for_assignee"], (task) => task.spec.assignee + " needs to reconnect"],
    [["waiting_for_writer"], () => "Waiting for a write terminal"],
    [["waiting_on_prerequisites"], () => "Waiting for prerequisite tasks"],
  ];
  for (const [statuses, describe] of steps) {
    const task = plan.tasks.find(({ status }) => statuses.includes(status));
    if (task) return describe(task);
  }
  return "";
}

function renderPlan(view, plan, active, actions) {
  const card = element("article");
  card.className = "plan-overview";
  card.dataset.focusGroup = plan.id;
  const open = view.planSelection.expandedPlan === plan.id;
  if (open) {
    card.dataset.expanded = "";
    card.setAttribute("role", "region");
    card.setAttribute("aria-label", "Goal details");
  }
  const reviewing = active && plan.status === "awaiting_approval";
  const status = element("p", planStatus[plan.status] + (open && plan.revision ? " · Revision " + plan.revision : ""));
  status.className = "plan-status";
  const heading = element("h3", plan.goal);
  heading.dataset.focusKey = "goal-heading";
  if (open) heading.tabIndex = -1;
  card.append(heading, status);
  if (!open && active) {
    const done = plan.tasks.filter(({ status }) => status === "done").length;
    card.append(element("p", done + "/" + plan.tasks.length + " done"));
    const next = nextGoalAction(plan);
    if (next) card.append(element("p", "Next · " + next));
  }
  if (active && view.goalHandoff === plan.id) {
    heading.id = "board-goal-handoff";
    heading.tabIndex = -1;
    card.append(planHandoff(view, plan));
  }
  card.append(...planSummary(view, plan, active, open));
  const expand = planExpandButton(view, plan, active, open, reviewing, actions);
  if (open) {
    const bar = element("header");
    bar.className = "plan-detail-bar";
    bar.append(element("h2", "Goal details"), expand);
    card.prepend(bar);
  } else if (!reviewing || view.planOverview || !view.state) card.append(expand);
  if (open) {
    if (reviewing) {
      card.dataset.review = "";
      card.append(revisionReview(view, plan, active, actions));
    } else {
      card.append(element("h3", "Team"), planTerminalRows(view, plan));
      if (plan.tasks.length) card.append(planTaskGroups(view, plan, active, actions, { expanded: true }));
    }
    if (active && !reviewing) card.append(planCli(view, plan), cancelPlanButton(view, plan));
  } else if (plan.tasks.length && !reviewing) card.append(planTaskGroups(view, plan, active, actions, { expanded: false }));
  return card;
}

function planSummary(view, plan, active, open) {
  const lines = [];
  const team = plan.team.filter((name) => name !== plan.lead);
  if (!open) lines.push(element("p", "Lead " + plan.lead + (team.length ? " · Team " + team.join(", ") : "")));
  if (plan.revision && (!open || plan.approval)) lines.push(element("p", "Revision " + plan.revision +
    (plan.approval ? " · Approved by " + (originLabels[plan.approval.origin] ?? plan.approval.origin) : "")));
  if (plan.feedback) lines.push(element("p", "Feedback · " + plan.feedback));
  if (plan.cancellation_reason) lines.push(element("p", "Reason · " + plan.cancellation_reason));
  if (active && plan.status === "waiting_for_plan") {
    const instruction = element("p");
    instruction.append(document.createTextNode("Lead checks the goal with "),
      element("code", "daedalus-ctl agent plan status --workspace " + view.workspace));
    lines.push(instruction);
  }
  return lines;
}

function planExpandButton(view, plan, active, open, reviewing, actions) {
  const expand = button(open ? "Hide plan details" : reviewing ? "Review revision " + plan.revision : "View plan details",
    () => actions.togglePlanDetails(view, plan, open));
  expand.setAttribute("aria-expanded", String(open));
  expand.dataset.focusKey = "plan-details";
  if (!active) expand.setAttribute("aria-label", expand.textContent + " · " + plan.goal);
  return expand;
}

function revisionReview(view, plan, active, actions) {
  const review = element("section");
  review.className = "plan-revision-review";
  review.setAttribute("aria-label", "Revision review");
  review.append(element("h3", "Revision " + plan.revision));
  const tasks = element("div");
  tasks.className = "product-list";
  const titles = new Map(plan.tasks.map(({ spec }) => [spec.id, spec.goal]));
  const online = new Set(view.plans.participants.filter(({ online }) => online).map(({ name }) => name));
  for (const task of plan.tasks) {
    const { spec } = task;
    const row = planTaskCard(view, plan, task, active, actions);
    const caption = element("p", (spec.access === "write" ? "Write" : "Read-only") +
      " · " + spec.assignee + " · " + (online.has(spec.assignee) ? "Online" : "Offline"));
    caption.className = "plan-meta";
    const dependencies = spec.dependencies.map((id) => titles.get(id) ?? id);
    const prerequisite = element("p", dependencies.length ? "Depends on " + dependencies.join(", ") : "No prerequisites");
    prerequisite.className = "plan-meta";
    const details = row.querySelector("button");
    details.textContent = "Details";
    details.setAttribute("aria-label", "Task details · " + spec.goal);
    row.prepend(element("h4", spec.goal), caption, prerequisite);
    tasks.append(row);
  }
  review.append(element("h3", "Proposed tasks"), tasks);
  const decision = revisionDecisionActions(view, plan);
  review.append(planCli(view, plan), cancelPlanButton(view, plan), decision);
  return review;
}

function revisionDecisionActions(view, plan) {
  const actions = element("div");
  actions.className = "controls plan-review-actions";
  actions.setAttribute("aria-label", "Revision decision");
  const approve = button(approveRevision(plan.revision), () => approvePlanRevision(view, plan), "agent.plan.apply");
  approve.className = "approve-action";
  actions.append(approve, button("Send back", () => openSendBack(view, plan), "agent.plan.apply"));
  return actions;
}

// Sending a revision back asks for the feedback, kept while the lead revises.
function openSendBack(view, plan) {
  const update = { plan_id: plan.id, revision: plan.revision };
  const draft = view.planFeedback?.planId === plan.id ? view.planFeedback : { planId: plan.id, note: "" };
  openBoardOperation(view, "Send back revision " + plan.revision, "Send back", "agent.plan.apply", (fields) => {
    const note = requiredText(fields, "plan-feedback", "Feedback", 2048, draft.note);
    note.addEventListener("input", () => {
      draft.note = note.value;
      view.planFeedback = draft;
    });
  }, () => planCommand(view, { kind: "send_back", ...update, note: valueOf("plan-feedback").trim() }), () => {
    if (view.planFeedback === draft) view.planFeedback = null;
    return "Revision sent back to the lead.";
  });
}

function cancelPlanButton(view, plan) {
  return button("Cancel plan", () => openPlanOperation(view, "Cancel plan", "Cancel plan", (fields) => {
    fields.append(element("p", "Cancellation stops new claims. Use the terminal controls to stop any running processes."));
    requiredText(fields, "plan-cancel-reason", "Reason", 2048);
  }, () => ({ kind: "cancel", plan_id: plan.id, revision: plan.revision, reason: valueOf("plan-cancel-reason").trim() }),
  "Plan cancelled."), "agent.plan.apply");
}

function clearPlanSelection(view) {
  view.planSelection.expandedPlan = null;
  view.planSelection.expandedTask = null;
}

function collapsePlanSelection(view) {
  if (!view.planSelection.expandedPlan) return;
  clearPlanSelection(view);
  updatePlanBoard(view);
}

function setPlanOverview(view, open, focus = true) {
  if (!isCurrentBoard(view)) return;
  if (open) {
    closeTaskDetails(view, false);
    closeResultDetails(view, false);
  }
  view.planOverview = open;
  clearPlanSelection(view);
  updatePlanBoard(view);
  updateBoardPanel();
  if (focus) byId("board-plan-overview")?.focus();
}

function toggleTaskDetails(view, key, open) {
  view.planSelection.expandedTask = open ? null : key;
  updatePlanBoard(view);
}

function togglePlanDetails(view, plan, open) {
  if (open) return closePlanDetail(view, { hidePlan: true });
  view.planSelection.expandedPlan = plan.id;
  view.planSelection.expandedTask = null;
  updatePlanBoard(view);
}

function setPlanHistory(view, show) {
  view.planSelection.showPlanHistory = show;
  updatePlanBoard(view);
}

// What the plan views may do. Views call these; they never name the controller directly.
const planActions = { beginGoalDraft, setPlanHistory, setPlanOverview, toggleTaskDetails, togglePlanDetails };

// The plan board's one render entry: controllers call this, never the view directly.
function updatePlanBoard(view) {
  renderPlanBoard(view, planActions);
}

startGoalDraft({ clearPlanSelection, planCommand, planOnlineMembers, updatePlanBoard });

function renderPlanBoard(view, actions) {
  renderAttention(view, boardActions);
  const { plans, planError, planOverview } = view;
  const { expandedPlan, expandedTask, showPlanHistory } = view.planSelection;
  renderGoalEntry(view);
  renderGoalLine(view);
  // An active goal, its holds and its participants are live work: they keep the regions.
  renderFirstRun(view);
  updateBoardOperationOptions(view);
  const panel = byId("board-plan");
  panel.toggleAttribute("data-overview", planOverview);
  // The goal drawer shows the goals over Work and Conversation; otherwise the plan sits in Work.
  if (planOverview && panel.parentElement.id !== "board-drawer-body") byId("board-drawer-content").after(panel);
  else if (!planOverview && panel.parentElement.id !== "board-work") byId("board-new-goal-status").after(panel);
  const reviewing = plans?.active?.id === expandedPlan && plans?.active?.status === "awaiting_approval";
  panel.toggleAttribute("data-review", reviewing);
  byId("agent-board").toggleAttribute("data-revision-review", reviewing);
  const showGoalEntry = planOverview && plans && !plans.active && !planError;
  const goalSetup = showGoalEntry && !canCreateGoal(view) ? boardSetupStep(view, true) : null;
  stableList(panel, JSON.stringify([plans, planError, planOverview, expandedPlan, expandedTask, showPlanHistory, view.goalHandoff,
    Boolean(view.state), session.activeWorkspace?.panes.map(({ id }) => id), goalSetup]), () => {
    if (!plans) return [element("p", planError ? "Goal plans unavailable · " + planError : "Loading goal plan…")];
    const nodes = [];
    if (planError) nodes.push(element("p", "Could not refresh goal plans · " + planError));
    if (plans.active) nodes.push(renderPlan(view, plans.active, true, actions));
    for (const hold of plans.write_holds) {
      const current = plans.active?.tasks.some(({ spec, attempts, status }) => spec.access === "write" &&
        ["running", "interrupted"].includes(status) && attempts.at(-1)?.pane === hold.pane);
      if (current) continue;
      const notice = element("div");
      notice.className = "plan-overview";
      notice.dataset.focusGroup = hold.pane;
      notice.append(element("p", hold.can_confirm
        ? "The previous write terminal’s status is uncertain. Confirm that it stopped to release new write tasks."
        : "A previous write terminal is still running. Stop it in the terminal controls to release new write tasks."));
      if (hold.can_confirm) notice.append(button("Confirm terminal stopped", () =>
        openStopConfirmation(view, hold.pane), "agent.plan.apply"));
      nodes.push(notice);
    }
    if (plans.history.length && planOverview) {
      nodes.push(element("h2", "Recent goals"), ...plans.history.map((plan) => renderPlan(view, plan, false, actions)));
    } else if (plans.history.length) {
      const history = button(showPlanHistory ? "Hide plan history" : "Plan history",
        () => actions.setPlanHistory(view, !showPlanHistory));
      history.dataset.focusKey = "plan-history";
      history.setAttribute("aria-expanded", String(showPlanHistory));
      nodes.push(history);
      if (showPlanHistory) nodes.push(...plans.history.map((plan) => renderPlan(view, plan, false, actions)));
    }
    if (planOverview && !planError && !plans.active && !plans.history.length && !plans.write_holds.length) {
      const empty = element("p", "No goals yet.");
      empty.className = "plan-meta";
      nodes.push(empty);
    }
    if (showGoalEntry) {
      if (goalSetup) nodes.push(element("p", goalSetup.detail),
        button(goalSetup.label, (event) => openBoardSetup(view, event.currentTarget, true)));
      // Every New goal opens the Start dialog in its New goal mode, with the mode switch.
      else nodes.push(button("New goal", (event) => openStartDialog(view, MODES.newGoal, event.currentTarget)));
    }
    return nodes;
  }, 'button, summary, [data-focus-key="goal-heading"]');
  updateBoardPanel();
}

// The goal pill's tone, by the plan's state.
const goalTones = {
  waiting_for_plan: "muted", awaiting_approval: "waiting", running: "working", completed: "accent", cancelled: "muted",
};
const accessLabel = (access) => access === "write" ? "Write" : "Read-only";
const findPlan = (plans, id) => plans && [plans.active, ...plans.history].find((plan) => plan?.id === id);

// The plan as a table: "#", "Task", "Agent", "Access", "After", each task marked "new" or
// "changed" against the revision before, with the changes summed up above it. A task's goal
// opens its details.
function planTable(view, plan) {
  const { marks, summary } = revisionChanges(plan.previous_tasks ?? [], plan.tasks.map(({ spec }) => spec),
    Math.max(0, plan.revision - 1));
  const nodes = [];
  if (summary) nodes.push(Object.assign(element("p", summary), { className: "board-drawer-note" }));
  const table = element("table");
  table.className = "board-goal-table";
  table.createTHead().insertRow().append(...GOAL_TABLE.map((text) => Object.assign(element("th", text), { scope: "col" })));
  const body = table.createTBody();
  const reviewing = plan.status === "awaiting_approval";
  plan.tasks.forEach((task, index) => {
    const { spec } = task;
    const after = spec.dependencies.map((id) => plan.tasks.findIndex((other) => other.spec.id === id))
      .filter((position) => position >= 0).map((position) => String(position + 1));
    const row = element("tr");
    row.dataset.focusGroup = "task-" + spec.id;
    const goal = element("td");
    const open = button(spec.goal, () => {
      view.goalView = { kind: "task", planId: plan.id, taskId: spec.id };
      updateBoardPanel();
      byId("board-drawer-body").scrollTop = 0;
      byId("board-drawer-title").focus();
    });
    open.dataset.focusKey = "task";
    goal.append(open);
    const mark = element("td");
    const text = markLabel(marks[index] ?? "none");
    if (text) mark.append(Object.assign(element("span", text), { className: "board-pill" }));
    row.append(element("td", String(index + 1)), goal, element("td", spec.assignee), element("td", accessLabel(spec.access)),
      element("td", after.join(", ")), mark);
    body.append(row);
    if (!reviewing) {
      const status = element("tr");
      status.className = "board-goal-status";
      const cell = element("td", planTaskStatus[task.status] ?? task.status);
      cell.colSpan = 5;
      status.append(element("td"), cell);
      body.append(status);
    }
  });
  nodes.push(table);
  return nodes;
}

// The goal drawer: a plan with its pill, its table and the review's decisions in the footer;
// one of its tasks; or the goals, active and past. The browser mirror of the native
// `plans::drawer_header` and `plans::view_rows`.
function goalDrawer(view) {
  const plans = view.plans;
  const active = plans?.active ?? null;
  const goalView = view.goalView ?? { kind: "history" };
  const plan = goalView.kind === "history" ? null : findPlan(plans, goalView.planId);
  const backToPlan = (planId) => ({
    signature: ["back", planId],
    render: () => {
      const back = button(BACK_TO_PLAN, () => {
        view.goalView = { kind: "plan", planId };
        updatePlanBoard(view);
        byId("board-drawer-title").focus();
      }, null, "chevron-left");
      back.dataset.focusKey = "back-to-plan";
      return [back];
    },
  });
  if (!plan) {
    return { label: "Goals", pill: null, title: "Goals", content: null, footer: null,
      actions: active ? backToPlan(active.id) : null };
  }
  const isActive = active?.id === plan.id;
  const reviewing = isActive && plan.status === "awaiting_approval";
  // The revision's decisions stay in the footer on the plan and on its tasks, as native
  // `revision_decisions`.
  const decisions = reviewing && view.writing !== "plan" ? {
    signature: [plan.id, plan.revision],
    render: () => {
      const approve = button(approveRevision(plan.revision), () => approvePlanRevision(view, plan), "agent.plan.apply");
      approve.classList.add("primary");
      return [button(SEND_BACK, () => openSendBack(view, plan), "agent.plan.apply"), approve];
    },
  } : null;
  // A failed read heads every view, as native `drawer_rows`.
  const readError = () => {
    if (!view.planError) return [];
    const note = element("p", "Could not refresh goal plans · " + view.planError);
    note.dataset.error = "";
    return [note];
  };
  if (goalView.kind === "task") {
    const task = plan.tasks.find(({ spec }) => spec.id === goalView.taskId);
    return {
      label: "Goals", pill: null, title: task?.spec.goal ?? "Task details", footer: decisions,
      actions: backToPlan(plan.id),
      content: {
        signature: [plan, goalView.taskId, view.state?.participants, session.activeWorkspace?.panes.map(({ id }) => id),
          view.planError],
        render: () => [...readError(),
          ...(task ? [planTaskDetails(view, plan, task, isActive)] : [element("p", "This task is no longer in the plan.")])],
      },
    };
  }
  return {
    label: "Goals",
    pill: { label: goalPill(plan), tone: goalTones[plan.status] ?? "muted" },
    title: plan.goal,
    actions: {
      signature: "history",
      render: () => {
        const history = button(HISTORY, () => {
          view.goalView = { kind: "history" };
          updatePlanBoard(view);
          byId("board-drawer-title").focus();
        });
        history.dataset.focusKey = "history";
        return [history];
      },
    },
    content: {
      signature: [plan, isActive, view.goalHandoff, view.state?.participants, plans.participants,
        session.activeWorkspace?.panes.map(({ id }) => id), view.writing === "plan", view.planError],
      render: () => {
        const status = element("p", planStatus[plan.status] + (plan.revision ? " · Revision " + plan.revision : ""));
        status.className = "plan-status";
        const nodes = [...readError(), status, ...planSummary(view, plan, isActive, true), ...planTable(view, plan)];
        if (!reviewing) nodes.push(Object.assign(element("h3", "Team"), { className: "board-drawer-section" }), planTerminalRows(view, plan));
        if (isActive) nodes.push(planCli(view, plan));
        if (isActive && view.writing !== "plan") nodes.push(cancelPlanButton(view, plan));
        return nodes;
      },
    },
    footer: decisions,
  };
}
registerDrawer("goal", goalDrawer);

function planOnlineMembers(view) {
  return view.plans?.participants.filter(({ online }) => online) ?? [];
}

function planCommand(view, command) {
  const { active, participants, write_holds: holds } = view.plans;
  const online = (name) => participants.some((member) => member.name === name && member.online);
  if (command.kind === "create") {
    requireBoard(!active, "Another goal is active in this workspace.");
    requireBoard(online(command.lead) && command.team.every(online),
      "The participant roster changed. Review your draft before creating the goal.");
  } else if (command.kind === "confirm_stopped") {
    requireBoard(holds.some(({ pane, can_confirm }) => pane === command.pane && can_confirm),
      "The terminal status changed. Review the latest plan before continuing.");
  } else {
    requireBoard(active?.id === command.plan_id,
      "The active goal changed. Review the latest plan before continuing.");
    if (command.kind === "recover") {
      const task = active.tasks.find(({ spec }) => spec.id === command.task_id);
      requireBoard(task?.attempts.at(-1)?.id === command.attempt_id &&
        ["blocked", "interrupted"].includes(task.status),
        "The task attempt changed. Review the latest plan before continuing.");
      const pane = task.attempts.at(-1).pane;
      const hold = task.spec.access === "write" && holds.find((entry) => entry.pane === pane);
      requireBoard(!hold || (hold.can_confirm && command.confirm_stopped),
        "Check the previous write terminal before recovering this task.");
    } else {
      requireBoard(active.revision === command.revision,
        "The plan revision changed. Review the latest plan before continuing.");
    }
  }
  return { command };
}

function openPlanOperation(view, title, label, build, command, message) {
  openBoardOperation(view, title, label, "agent.plan.apply", build,
    () => planCommand(view, command()), () => message);
}

function planHandoff(view, plan) {
  const controls = element("div");
  controls.className = "controls";
  const open = button("Open lead terminal", () => {
    const lead = planOnlineMembers(view).find(({ name }) => name === plan.lead);
    if (isCurrentBoard(view) && view.plans?.active?.id === plan.id && lead && paneSummary(lead.pane)) leaveAgentBoard(lead.pane);
  }, "terminal.snapshot");
  const lead = planOnlineMembers(view).find(({ name }) => name === plan.lead);
  open.disabled = !lead || !paneSummary(lead.pane);
  const copy = button("Copy lead brief", async () => {
    const brief = plan.goal + "\nWorkspace: " + view.workspace + "\nPlan: " + plan.id +
      "\n\ndaedalus-ctl agent plan status --workspace " + view.workspace;
    try {
      await localClipboardWrite(brief);
      if (isCurrentBoard(view)) boardStatus("Lead brief copied.");
    } catch {
      if (isCurrentBoard(view)) boardStatus("Could not copy the lead brief.", true);
    }
  });
  controls.append(open, copy);
  return controls;
}

function openTaskRecovery(view, plan, task, attempt, alternatives, hold) {
  const reassign = alternatives.length > 0;
  const verb = reassign ? "Reassign" : "Retry";
  openPlanOperation(view, verb + " task", verb, (fields) => {
    fields.append(element("p", task.spec.goal));
    if (reassign) requiredSelect(fields, "plan-reassign", "New assignee",
      alternatives.map(({ name, online }) => [name, name + (online ? "" : " · Offline")]));
    if (hold?.can_confirm) {
      const label = element("label");
      label.className = "checkbox";
      const confirm = element("input");
      confirm.id = "plan-confirm-stopped";
      confirm.type = "checkbox";
      confirm.required = true;
      label.append(confirm, document.createTextNode(" I confirm the previous write terminal has stopped."));
      fields.append(label);
    }
  }, () => ({
    kind: "recover", plan_id: plan.id, task_id: task.spec.id, attempt_id: attempt.id,
    assignee: reassign ? valueOf("plan-reassign") : null,
    confirm_stopped: Boolean(byId("plan-confirm-stopped")?.checked),
  }), reassign ? "Task reassigned." : "Task returned to the claim queue.");
}

export {
  applyPlanWriteReply, closePlanDetail, collapsePlanSelection, openAttentionPlan, openStopConfirmation,
  openPlanTask, planAttentionItems, planSelection, readPlanBoard, renderGoalEntry, setPlanOverview, updatePlanBoard,
};
