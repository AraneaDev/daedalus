"use strict";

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

function readPlanBoard(view) {
  if (view.planRead) return view.planRead;
  view.planRead = actionRpc("agent.plan.get", { workspace_id: view.workspace }, "AgentPlan")
    .then(({ board }) => {
      if (!isCurrentBoard(view)) return;
      view.plans = board;
      view.planError = "";
      renderPlanBoard(view);
    }).catch((error) => {
      if (isCurrentBoard(view)) {
        view.planError = error.message;
        renderPlanBoard(view);
      }
      throw error;
    }).finally(() => { view.planRead = null; });
  return view.planRead;
}

function planTerminalButton(view, agent) {
  const jump = button("Focus " + agent.name + " terminal", () => {
    if (isCurrentBoard(view) && paneSummary(agent.pane)) leaveAgentBoard(agent.pane);
  }, "terminal.snapshot");
  jump.disabled = !agent.online || !paneSummary(agent.pane);
  return jump;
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
    const role = name === plan.lead ? " · Lead" : "";
    row.append(element("span", name + role + " · " + (agent?.online ? "Online" : "Offline")));
    if (agent) row.append(planTerminalButton(view, agent));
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

function openAttentionPlan(view, target, origin) {
  closeBoardOperation(view, false);
  closeTaskDetails(view, false);
  const taskKey = target.kind === "recovery" ? target.planId + "/" + target.taskId : null;
  view.attentionPlan = { planId: target.planId, taskKey, origin };
  view.planSelection.expandedPlan = target.planId;
  view.planSelection.expandedTask = taskKey;
  renderPlanBoard(view);
  const key = taskKey ?? target.planId;
  const card = [...byId("board-plan").querySelectorAll("[data-focus-group]")]
    .find((node) => node.dataset.focusGroup === key);
  card?.querySelector("button")?.focus();
}

function closeAttentionPlan(view, focus = true, hidePlan = false) {
  const { origin, taskKey } = view.attentionPlan;
  view.attentionPlan = null;
  if (taskKey) view.planSelection.expandedTask = null;
  if (!taskKey || hidePlan) view.planSelection.expandedPlan = null;
  renderPlanBoard(view);
  if (focus) focusAttention(view, origin);
}

function openStopConfirmation(view, pane) {
  openPlanOperation(view, "Confirm terminal stopped", "Confirm stopped", (fields) => {
    fields.append(element("p", "Confirm that the write process in terminal " + pane + " has stopped."));
  }, () => ({ kind: "confirm_stopped", pane }), "Write hold released.");
}

function planTaskCard(view, plan, task, active, review = false) {
  const card = element("article");
  const key = plan.id + "/" + task.spec.id;
  card.dataset.focusGroup = key;
  card.append(element("h4", task.spec.goal));
  const meta = element("p");
  meta.className = "plan-meta";
  meta.append(document.createTextNode(task.spec.assignee + " · "),
    element("strong", task.spec.access === "write" ? "Write" : "Read-only"));
  card.append(meta);
  const open = view.planSelection.expandedTask === key;
  if (!review) {
    const toggle = button(open ? "Hide details" : "Task details", () => {
      if (open && view.attentionPlan?.taskKey === key) return closeAttentionPlan(view);
      view.attentionPlan = null;
      view.planSelection.expandedTask = open ? null : key;
      renderPlanBoard(view);
    });
    toggle.setAttribute("aria-label", "Task details · " + task.spec.goal);
    toggle.setAttribute("aria-expanded", String(open));
    card.append(toggle);
  }
  if (open || review) card.append(planTaskDetails(view, plan, task, active));
  return card;
}

function planTaskGroups(view, plan, active, expanded) {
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
      cards.append(...tasks.map((task) => planTaskCard(view, plan, task, active)));
      group.append(element("h3", title), cards);
      groups.append(group);
    } else summary.append(element("li", title));
  }
  return expanded ? groups : summary;
}

function renderPlan(view, plan, active) {
  const card = element("article");
  card.className = "plan-overview";
  card.dataset.focusGroup = plan.id;
  const open = view.planSelection.expandedPlan === plan.id;
  const reviewing = active && plan.status === "awaiting_approval";
  const status = element("p", planStatus[plan.status]);
  status.className = "plan-status";
  card.append(element("h3", plan.goal), status);
  const team = plan.team.filter((name) => name !== plan.lead);
  if (!open) card.append(element("p", "Lead " + plan.lead + (team.length ? " · Team " + team.join(", ") : "")));
  if (plan.revision) card.append(element("p", "Revision " + plan.revision +
    (plan.approval ? " · Approved by " + (originLabels[plan.approval.origin] ?? plan.approval.origin) : "")));
  if (plan.feedback) card.append(element("p", "Feedback · " + plan.feedback));
  if (plan.cancellation_reason) card.append(element("p", "Reason · " + plan.cancellation_reason));
  if (active && plan.status === "waiting_for_plan") {
    const instruction = element("p");
    instruction.append(document.createTextNode("Lead checks the goal with "),
      element("code", "daedalus-ctl agent plan status --workspace " + view.workspace));
    card.append(instruction);
  }
  const expand = button(open ? "Hide plan details" : reviewing ? "Review revision " + plan.revision : "View plan details", () => {
    if (open && view.attentionPlan?.planId === plan.id) return closeAttentionPlan(view, true, true);
    view.attentionPlan = null;
    view.planSelection.expandedPlan = open ? null : plan.id;
    renderPlanBoard(view);
  });
  expand.setAttribute("aria-expanded", String(open));
  expand.dataset.focusKey = "plan-details";
  if (!active) expand.setAttribute("aria-label", "Plan details · " + plan.goal);
  card.append(expand);
  if (open) {
    card.append(planTerminalRows(view, plan));
    if (reviewing) {
      const tasks = element("div");
      tasks.className = "product-list";
      tasks.append(...plan.tasks.map((task) => planTaskCard(view, plan, task, active, true)));
      card.append(tasks);
      const actions = element("div");
      actions.className = "controls";
      const update = { plan_id: plan.id, revision: plan.revision };
      const approve = button("Approve revision " + plan.revision, () => {
        void writeBoard(view, "agent.plan.apply", () => planCommand(view, { kind: "approve", ...update }),
          () => "Revision " + plan.revision + " approved.");
      }, "agent.plan.apply");
      approve.className = "primary";
      actions.append(approve, button("Send back", () => {
        openPlanOperation(view, "Send back revision " + plan.revision, "Send back", (fields) =>
          requiredText(fields, "plan-feedback", "Feedback", 2048),
        () => ({ kind: "send_back", ...update, note: valueOf("plan-feedback").trim() }), "Revision sent back to the lead.");
      }, "agent.plan.apply"));
      card.append(actions);
    } else if (plan.tasks.length) card.append(planTaskGroups(view, plan, active, true));
    if (active) {
      card.append(planCli(view, plan));
      card.append(button("Cancel plan", () => openPlanOperation(view, "Cancel plan", "Cancel plan", (fields) => {
        fields.append(element("p", "Cancellation stops new claims. Use the terminal controls to stop any running processes."));
        requiredText(fields, "plan-cancel-reason", "Reason", 2048);
      }, () => ({ kind: "cancel", plan_id: plan.id, revision: plan.revision, reason: valueOf("plan-cancel-reason").trim() }),
      "Plan cancelled."), "agent.plan.apply"));
    }
  } else if (plan.tasks.length && !reviewing) card.append(planTaskGroups(view, plan, active, false));
  return card;
}

function renderPlanBoard(view) {
  renderAttention(view);
  const { plans, planError } = view;
  const { expandedPlan, expandedTask, showPlanHistory } = view.planSelection;
  const online = planOnlineMembers(view);
  const newGoal = byId("board-new-goal");
  newGoal.disabled = !plans || Boolean(planError) || Boolean(plans.active) || !online.length;
  byId("board-new-goal-status").textContent = planError ? "Goal plans are unavailable." : !plans ? "" : plans.active
    ? "This workspace already has an active goal." : !online.length ? "Register an online participant to start a goal." : "";
  stableList(byId("board-plan"), JSON.stringify([plans, planError, expandedPlan, expandedTask, showPlanHistory,
    activeWorkspace?.panes.map(({ id }) => id)]), () => {
    if (!plans) return [element("p", planError ? "Goal plans unavailable · " + planError : "Loading goal plan…")];
    const nodes = plans.active ? [renderPlan(view, plans.active, true)] : [];
    if (planError) nodes.unshift(element("p", "Could not refresh goal plans · " + planError));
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
    if (plans.history.length) {
      const history = button(showPlanHistory ? "Hide plan history" : "Plan history", () => {
        view.planSelection.showPlanHistory = !showPlanHistory;
        renderPlanBoard(view);
      });
      history.dataset.focusKey = "plan-history";
      history.setAttribute("aria-expanded", String(showPlanHistory));
      nodes.push(history);
      if (showPlanHistory) nodes.push(...plans.history.map((plan) => renderPlan(view, plan, false)));
    }
    return nodes;
  });
}

function planOnlineMembers(view) {
  return view.plans?.participants.filter(({ online }) => online) ?? [];
}

function planCommand(view, command) {
  const { active, participants, write_holds: holds } = view.plans;
  const online = (name) => participants.some((member) => member.name === name && member.online);
  if (command.kind === "create") {
    requireBoard(!active && online(command.lead) && command.team.every(online),
      "The active goal or participants changed. Review the draft before submitting.");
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

on("board-new-goal", "click", () => {
  const view = boardView;
  const online = planOnlineMembers(view);
  if (!online.length || view.plans.active) return;
  const plan_id = crypto.randomUUID();
  const names = online.map(({ name }) => [name, name]);
  const preferred = view.plans.lead ?? view.state?.orchestrator;
  const teammates = [];
  let lead;
  openBoardOperation(view, "New goal", "Create goal", "agent.plan.apply", (fields) => {
    requiredText(fields, "plan-goal", "Goal", 4096);
    lead = requiredSelect(fields, "plan-lead", "Lead", names, preferred);
    const team = element("fieldset");
    team.append(element("legend", "Teammates"));
    for (const [name] of names) {
      const label = element("label");
      label.className = "checkbox";
      const choice = element("input");
      choice.type = "checkbox";
      choice.value = name;
      teammates.push(choice);
      label.append(choice, document.createTextNode(" " + name));
      team.append(label);
    }
    const updateChoices = () => {
      for (const choice of teammates) {
        choice.disabled = choice.value === lead.value;
        choice.closest("label").hidden = choice.disabled;
      }
      team.hidden = teammates.length < 2;
    };
    lead.addEventListener("change", updateChoices);
    updateChoices();
    fields.append(team);
  }, () => {
    const team = teammates.filter(({ checked, disabled }) => checked && !disabled).map(({ value }) => value);
    return planCommand(view, { kind: "create", plan_id, goal: valueOf("plan-goal").trim(), lead: lead.value, team });
  }, (_, selected) => {
    if (selected) {
      selectBoardSection(view, "tasks");
      byId("reload-board").focus({ preventScroll: true });
    }
    return "Goal submitted.";
  });
});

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
