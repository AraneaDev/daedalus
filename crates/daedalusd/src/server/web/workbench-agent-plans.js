import { closeResultDetails } from "./workbench-agent-activity.js";
import {
  boardActions, boardDestination, boardSetupStep, boardStatus, clearBoardStatus, currentBoardView, isCurrentBoard,
  leaveAgentBoard, openBoardSetup, writeBoard,
} from "./workbench-agent-board.js";
import { readNonEmpty, requiredSelect, requiredText, updateRequiredOptions } from "./workbench-agent-forms.js";
import { focusAttention, renderAttention } from "./workbench-agent-attention.js";
import { requireBoard } from "./workbench-agent-model.js";
import { closeBoardOperation, openBoardOperation, updateBoardOperationOptions } from "./workbench-agent-operations.js";
import { availableAgentPanes, registrationFields, renderMembers } from "./workbench-agent-participants.js";
import { closeTaskDetails, updateBoardPanel } from "./workbench-agent-tasks.js";
import { localClipboardWrite } from "./workbench-client-local.js";
import { fillSelect, paneOptions } from "./workbench-agent-picker.js";
import {
  button, byId, element, labeledInput, on, stableList, textInput, valueOf,
} from "./workbench-ui.js";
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
  if (view.state && view.section === "participants") renderMembers(view, boardActions);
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

function planAttentionItems(plans, item) {
  const active = plans?.active;
  const reviews = [];
  if (active?.status === "awaiting_approval") {
    reviews.push(item("revision", [active.id, active.revision], active.goal, "Revision " + active.revision + " awaits approval.",
      "Review revision", { planId: active.id }));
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
      const reason = planTaskStatus[status] + " · " + active.goal +
        (hold ? " · Previous write terminal must stop before recovery" : "");
      reviews.push(item("recovery", [active.id, spec.id, attempt.id], spec.goal, reason,
        "Review recovery", { planId: active.id, taskId: spec.id }));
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
      can_confirm ? "Confirm terminal stopped" : "Open terminal", { pane, canConfirm: can_confirm, disabled }));
  }
  return { reviews, writerHolds };
}

function openAttentionPlan(view, target, origin) {
  closeBoardOperation(view, false);
  closeTaskDetails(view, false);
  const taskKey = target.kind === "recovery" ? target.planId + "/" + target.taskId : null;
  view.attentionPlan = { planId: target.planId, taskKey, origin };
  view.planSelection.expandedPlan = target.planId;
  view.planSelection.expandedTask = taskKey;
  updatePlanBoard(view);
  focusPlanControl(taskKey ?? target.planId, taskKey ? "task-details" : "plan-details");
}

function closeAttentionPlan(view, { focus = true, hidePlan = false } = {}) {
  const { origin, taskKey } = view.attentionPlan;
  view.attentionPlan = null;
  if (taskKey) view.planSelection.expandedTask = null;
  if (!taskKey || hidePlan) view.planSelection.expandedPlan = null;
  updatePlanBoard(view);
  if (focus) focusAttention(view, origin);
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
  const update = { plan_id: plan.id, revision: plan.revision };
  const approve = button("Approve revision " + plan.revision, () => {
    void writeBoard(view, "agent.plan.apply", () => planCommand(view, { kind: "approve", ...update }),
      () => "Revision " + plan.revision + " approved.");
  }, "agent.plan.apply");
  approve.className = "approve-action";
  actions.append(approve, button("Send back", () => {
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
  }, "agent.plan.apply"));
  return actions;
}

function cancelPlanButton(view, plan) {
  return button("Cancel plan", () => openPlanOperation(view, "Cancel plan", "Cancel plan", (fields) => {
    fields.append(element("p", "Cancellation stops new claims. Use the terminal controls to stop any running processes."));
    requiredText(fields, "plan-cancel-reason", "Reason", 2048);
  }, () => ({ kind: "cancel", plan_id: plan.id, revision: plan.revision, reason: valueOf("plan-cancel-reason").trim() }),
  "Plan cancelled."), "agent.plan.apply");
}

function clearPlanSelection(view) {
  view.attentionPlan = null;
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
  if (open && view.attentionPlan?.taskKey === key) return closeAttentionPlan(view);
  if (view.attentionPlan?.taskKey) view.attentionPlan = null;
  view.planSelection.expandedTask = open ? null : key;
  updatePlanBoard(view);
}

function togglePlanDetails(view, plan, open) {
  if (open && view.attentionPlan?.planId === plan.id) return closeAttentionPlan(view, { focus: true, hidePlan: true });
  if (open) return closePlanDetail(view, { hidePlan: true });
  view.attentionPlan = null;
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

function renderPlanBoard(view, actions) {
  renderAttention(view, boardActions);
  const { plans, planError, planOverview } = view;
  const { expandedPlan, expandedTask, showPlanHistory } = view.planSelection;
  renderGoalEntry(view);
  updateBoardOperationOptions(view);
  const panel = byId("board-plan");
  panel.toggleAttribute("data-overview", planOverview);
  const reviewing = plans?.active?.id === expandedPlan && plans?.active?.status === "awaiting_approval";
  panel.toggleAttribute("data-review", reviewing);
  byId("agent-board").toggleAttribute("data-revision-review", reviewing);
  const showGoalEntry = planOverview && plans && !plans.active && !planError;
  const goalSetup = showGoalEntry && !canCreateGoal(view) ? boardSetupStep(view, true) : null;
  stableList(panel, JSON.stringify([plans, planError, planOverview, expandedPlan, expandedTask, showPlanHistory, view.goalHandoff,
    Boolean(view.state), session.activeWorkspace?.panes.map(({ id }) => id), goalSetup]), () => {
    if (!plans) return [element("p", planError ? "Goal plans unavailable · " + planError : "Loading goal plan…")];
    const overview = button(planOverview ? "Back" : "Goals",
      () => actions.setPlanOverview(view, !planOverview), null, planOverview ? "chevron-left" : "board");
    overview.id = "board-plan-overview";
    overview.dataset.focusKey = "plan-overview";
    const nodes = [];
    if (planOverview) {
      const header = element("header");
      header.className = "plan-detail-bar";
      overview.setAttribute("aria-label", "Back to tasks");
      header.append(element("h2", "Goals"), overview);
      nodes.push(header);
    } else nodes.push(overview);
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
      else nodes.push(button("New goal", (event) => actions.beginGoalDraft(view, event.currentTarget)));
    }
    return nodes;
  }, 'button, summary, [data-focus-key="goal-heading"]');
  const attention = byId("board-attention");
  if (panel.querySelector(".plan-overview[data-expanded]")) {
    if (panel.nextElementSibling !== attention) panel.after(attention);
  } else if (panel.previousElementSibling !== attention) panel.before(attention);
}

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

function canCreateGoal(view) {
  return view.plans && !view.planError && !view.plans.active &&
    Boolean(planOnlineMembers(view).length || availableAgentPanes(view).length);
}

function renderGoalEntry(view) {
  const entry = byId("board-new-goal");
  const hadFocus = document.activeElement === entry;
  const drafting = Boolean(view.operation?.goalDraft);
  entry.hidden = view.section !== "tasks" || (!drafting && !canCreateGoal(view));
  entry.disabled = entry.hidden || drafting;
  if (hadFocus && entry.hidden) boardDestination(view)?.focus({ preventScroll: true });
  byId("board-new-goal-status").textContent = view.planError ? "Goal plans are unavailable." : "";
}

function openGoalDraft(view, draft) {
  let lead, teammates, issue, addTerminal;
  function updateDraft() {
    const online = planOnlineMembers(view).map(({ name }) => name);
    const missingLead = draft.lead && !online.includes(draft.lead);
    const missingTeammates = [...draft.team].filter((name) => !online.includes(name));
    const options = [["", "Choose a lead"], ...online.map((name) => [name, name])];
    if (missingLead) options.push([draft.lead, draft.lead + " · offline", true]);
    fillSelect(lead, options, draft.lead);

    const choices = [...new Set([...online, ...missingTeammates])].filter((name) => name !== draft.lead);
    stableList(teammates, JSON.stringify([choices, missingTeammates, [...draft.team]]), () => choices.map((name) => {
      const label = element("label");
      label.className = "checkbox";
      const choice = element("input");
      choice.type = "checkbox";
      choice.value = name;
      choice.dataset.focusKey = name;
      choice.checked = draft.team.has(name);
      choice.addEventListener("change", () => {
        if (choice.checked) draft.team.add(name);
        else draft.team.delete(name);
        updateDraft();
      });
      label.append(choice, document.createTextNode(" " + name + (online.includes(name) ? "" : " · offline")));
      return label;
    }));
    teammates.parentElement.hidden = !choices.length;
    const unavailable = [...(missingLead ? [draft.lead] : []), ...missingTeammates];
    issue.textContent = view.planError ? "Goal plans could not refresh. Refresh board to continue." :
      view.plans?.active ? "Another goal is active in this workspace." :
      unavailable.length ? unavailable.join(", ") + (unavailable.length === 1 ? " is" : " are") +
        " offline. Update your goal roles to continue." : "";
    byId("board-operation-submit").disabled = Boolean(issue.textContent) || !draft.lead;
    addTerminal.hidden = !availableAgentPanes(view).length;
  }

  openBoardOperation(view, "New goal", "Create goal", "agent.plan.apply", (fields) => {
    const guidance = element("p", "The lead will submit a plan for you to review before tasks can start.");
    guidance.className = "plan-meta";
    fields.append(guidance);
    const goal = requiredText(fields, "plan-goal", "Goal", 4096, draft.goal, 1);
    goal.addEventListener("input", () => { draft.goal = goal.value; });
    lead = requiredSelect(fields, "plan-lead", "Lead", [], "");
    lead.addEventListener("change", () => {
      draft.lead = lead.value;
      draft.team.delete(draft.lead);
      updateDraft();
    });
    const team = element("fieldset");
    teammates = element("div");
    team.append(element("legend", "Teammates"), teammates);
    addTerminal = button("Add existing terminal", () => openGoalRegistration(view, draft, () => openGoalDraft(view, draft)));
    issue = element("p");
    issue.className = "plan-meta";
    issue.setAttribute("role", "status");
    fields.append(team, addTerminal, issue);
  }, () => {
    requireBoard(!view.planError && view.plans, "Goal plans could not refresh. Refresh board to continue.");
    const goal = readNonEmpty("plan-goal", "Enter a goal.");
    return planCommand(view, { kind: "create", plan_id: draft.planId, goal, lead: draft.lead, team: [...draft.team] });
  }, ({ board }, selected) => {
    if (board.active?.id !== draft.planId) return "The daemon did not confirm this goal.";
    if (selected) showGoalHandoff(view, draft.planId);
    return "Goal submitted.";
  }, updateDraft, {
    goalDraft: draft,
    origin: draft.origin,
    shouldClose: ({ board }) => board.active?.id === draft.planId,
  });
  if (reconcileGoalCreate(view)) updatePlanBoard(view);
}

function reconcileGoalCreate(view) {
  const operation = view.operation;
  const draft = operation?.goalDraft;
  const planId = draft?.unconfirmedCreate;
  if (operation?.action !== "agent.plan.apply" || !planId || view.planError || !view.plans) return false;
  const active = view.plans.active?.id === planId;
  const archived = active ? null : view.plans.history.find(({ id }) => id === planId);
  if (!active && !archived) return false;
  delete draft.unconfirmedCreate;
  if (view.requireCheck === "plan") view.requireCheck = false;
  closeBoardOperation(view, false);
  if (archived) {
    clearPlanSelection(view);
    view.planSelection.showPlanHistory = true;
    view.planSelection.expandedPlan = planId;
    const status = archived.status === "cancelled" ? "cancelled" : "complete";
    boardStatus("Goal was submitted and is now " + status + ".");
    focusGoalHeading(view, planId);
  } else {
    boardStatus("Goal submitted.");
    showGoalHandoff(view, planId);
  }
  return true;
}

function showGoalHandoff(view, planId) {
  view.goalHandoff = planId;
  focusGoalHeading(view, planId);
}

function focusGoalHeading(view, planId) {
  queueMicrotask(() => {
    if (isCurrentBoard(view) && view.section === "tasks" && !view.operation) {
      byId("board-plan").querySelector('.plan-overview[data-focus-group="' + CSS.escape(planId) + '"] > h3')?.focus();
    }
  });
}

function openGoalRegistration(view, draft, reopenDraft) {
  openBoardOperation(view, "Add existing terminal", "Register participant", "agent.join", (fields) => {
    requiredSelect(fields, "goal-terminal", "Agent terminal", [], "");
    const name = textInput();
    name.required = true;
    name.maxLength = 64;
    labeledInput(fields, "Participant name", "goal-participant", name);
  }, () => registrationFields(view, valueOf("goal-participant").trim(), valueOf("goal-terminal")),
  (_, selected) => {
    if (selected) reopenDraft();
    return "Participant registered.";
  }, () => updateRequiredOptions("goal-terminal", paneOptions(availableAgentPanes(view)), "Choose a terminal"), {
    goalDraft: draft,
    back: reopenDraft,
  });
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

on("board-new-goal", "click", (event) => {
  const view = currentBoardView();
  if (view && !event.currentTarget.disabled) beginGoalDraft(view, event.currentTarget);
});

function beginGoalDraft(view, opener) {
  if (!isCurrentBoard(view) || !canCreateGoal(view) || view.operation?.goalDraft) return;
  closeTaskDetails(view, false);
  const online = planOnlineMembers(view);
  const preferred = view.plans.lead ?? view.state?.orchestrator;
  const lead = online.find(({ name }) => name === preferred)?.name ?? online[0]?.name ?? "";
  const team = new Set(online.map(({ name }) => name).filter((name) => name !== lead));
  openGoalDraft(view, { planId: crypto.randomUUID(), goal: "", lead, team, origin: opener });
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
  applyPlanWriteReply, closeAttentionPlan, closePlanDetail, collapsePlanSelection, openAttentionPlan, openStopConfirmation,
  planAttentionItems, planSelection, readPlanBoard, renderGoalEntry, setPlanOverview, updatePlanBoard,
};
