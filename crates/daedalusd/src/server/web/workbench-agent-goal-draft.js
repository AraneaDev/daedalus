import { boardRegionFocus, boardStatus, isCurrentBoard } from "./workbench-agent-board.js";
import { readNonEmpty, requiredSelect, requiredText, updateRequiredOptions } from "./workbench-agent-forms.js";
import { requireBoard } from "./workbench-agent-model.js";
import { closeBoardOperation, openBoardOperation } from "./workbench-agent-operations.js";
import { ADD_AN_OPEN_TERMINAL, ADD_TO_BOARD } from "./workbench-agent-board-copy.js";
import { availableAgentPanes, registrationFields } from "./workbench-agent-drawer.js";
import { closeTaskDetails } from "./workbench-agent-tasks.js";
import { fillSelect, paneOptions } from "./workbench-agent-picker.js";
import { button, byId, element, labeledInput, stableList, textInput, valueOf } from "./workbench-ui.js";

// The goal draft: the New goal entry, the draft form, adding an open terminal to it and the create reconciliation.
// The plan board passes in what it owns; this module never imports the plan board back.
let planBoard;

function startGoalDraft(board) {
  planBoard = board;
}

function canCreateGoal(view) {
  return view.plans && !view.planError && !view.plans.active &&
    Boolean(planBoard.planOnlineMembers(view).length || availableAgentPanes(view).length);
}

function renderGoalEntry(view) {
  const entry = byId("board-new-goal");
  const hadFocus = document.activeElement === entry;
  const drafting = Boolean(view.operation?.goalDraft);
  entry.hidden = !drafting && !canCreateGoal(view);
  entry.disabled = entry.hidden || drafting;
  if (hadFocus && entry.hidden) boardRegionFocus(view)?.focus({ preventScroll: true });
  byId("board-new-goal-status").textContent = view.planError ? "Goal plans are unavailable." : "";
}

function openGoalDraft(view, draft) {
  let lead, teammates, issue, addTerminal;
  function updateDraft() {
    const online = planBoard.planOnlineMembers(view).map(({ name }) => name);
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
    addTerminal = button(ADD_AN_OPEN_TERMINAL, () => openGoalRegistration(view, draft, () => openGoalDraft(view, draft)));
    issue = element("p");
    issue.className = "plan-meta";
    issue.setAttribute("role", "status");
    fields.append(team, addTerminal, issue);
  }, () => {
    requireBoard(!view.planError && view.plans, "Goal plans could not refresh. Refresh board to continue.");
    const goal = readNonEmpty("plan-goal", "Enter a goal.");
    return planBoard.planCommand(view, { kind: "create", plan_id: draft.planId, goal, lead: draft.lead, team: [...draft.team] });
  }, ({ board }, selected) => {
    if (board.active?.id !== draft.planId) return "The daemon did not confirm this goal.";
    if (selected) showGoalHandoff(view, draft.planId);
    return "Goal submitted.";
  }, updateDraft, {
    goalDraft: draft,
    origin: draft.origin,
    shouldClose: ({ board }) => board.active?.id === draft.planId,
  });
  if (reconcileGoalCreate(view)) planBoard.updatePlanBoard(view);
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
    planBoard.clearPlanSelection(view);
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
    if (isCurrentBoard(view) && !view.operation) {
      byId("board-plan").querySelector('.plan-overview[data-focus-group="' + CSS.escape(planId) + '"] > h3')?.focus();
    }
  });
}

function openGoalRegistration(view, draft, reopenDraft) {
  let submitted = "";
  openBoardOperation(view, ADD_AN_OPEN_TERMINAL, ADD_TO_BOARD, "agent.join", (fields) => {
    requiredSelect(fields, "goal-terminal", "Agent terminal", [], "");
    const name = textInput();
    name.required = true;
    name.maxLength = 64;
    labeledInput(fields, "Name", "goal-participant", name);
  }, () => registrationFields(view, submitted = valueOf("goal-participant").trim(), valueOf("goal-terminal")),
  (_, selected) => {
    if (selected) reopenDraft();
    return submitted + " registered.";
  }, () => updateRequiredOptions("goal-terminal", paneOptions(availableAgentPanes(view)), "Choose a terminal"), {
    goalDraft: draft,
    back: reopenDraft,
  });
}

// The Start dialog's New goal mode reopens a draft it kept aside while a team mode showed.
function resumeGoalDraft(view, draft) {
  if (isCurrentBoard(view) && canCreateGoal(view) && !view.operation?.goalDraft) openGoalDraft(view, draft);
}

function beginGoalDraft(view, opener) {
  if (!isCurrentBoard(view) || !canCreateGoal(view) || view.operation?.goalDraft) return;
  closeTaskDetails(view, false);
  const online = planBoard.planOnlineMembers(view);
  const preferred = view.plans.lead ?? view.state?.orchestrator;
  const lead = online.find(({ name }) => name === preferred)?.name ?? online[0]?.name ?? "";
  const team = new Set(online.map(({ name }) => name).filter((name) => name !== lead));
  openGoalDraft(view, { planId: crypto.randomUUID(), goal: "", lead, team, origin: opener });
}

export { beginGoalDraft, canCreateGoal, reconcileGoalCreate, renderGoalEntry, resumeGoalDraft, startGoalDraft };
