import {
  boardActions, boardRegionFocus, currentBoardView, openerFocus, renderDispatchEntry, writeBoard,
} from "./workbench-agent-board.js";
import { byteLimitError, readNonEmpty, requiredSelect, requiredText, updateRequiredOptions } from "./workbench-agent-forms.js";
import {
  activeTask, dispatchLabel, member, onlineMembers, orchestrator, participantOptions, policyDescription,
  proposalById, requireBoard, taskById,
} from "./workbench-agent-model.js";
import {
  AGENT_CHANGED, AGENT_RECONNECTED, CANCEL_TASK, CLAIM_GONE, CONFIRM_CANCELLATION, RECONNECT_PARTICIPANT,
  REDISPATCH_RECONNECTED,
} from "./workbench-agent-board-copy.js";
import { availableAgentPanes, requireAvailablePane } from "./workbench-agent-drawer.js";
import { paneOptions } from "./workbench-agent-picker.js";
import {
  boardBrief, closeTaskDetails, renderTaskDetails, setBoardDraftControls, updateBoardPanel,
} from "./workbench-agent-tasks.js";
import { argumentLines, byId, element, labeledArea, on, valueOf } from "./workbench-ui.js";

let planActions;
let conversationActions;

// Moves focus back to the Needs you row an operation started from; handed over at start so
// this module need not import the attention band, which imports the team dialog.
let focusAttention;

function startAgentOperations(plans, conversation, focusRow) {
  planActions = plans;
  conversationActions = conversation;
  focusAttention = focusRow;
}

const boardOperationIcons = {
  "agent.dispatch": ["forward", "forward"],
  "agent.finish": ["output", "save"],
  "agent.cancel": [null, "close"],
  "agent.join": ["refresh", "refresh"],
};

function setBoardOperationIcon(control, icon) {
  control.classList.toggle("dialog-icon", Boolean(icon));
  if (icon) control.dataset.icon = icon;
  else delete control.dataset.icon;
}

function openBoardOperation(view, title, label, action, build, submit, success, refreshOptions, behavior = {}) {
  const fields = byId("board-operation-fields");
  fields.replaceChildren();
  build(fields);
  view.operation = { action, submit, success, refreshOptions, origin: document.activeElement, ...behavior };
  view.drawerFront = "operation";
  // The Start dialog follows: its New goal mode is this draft, and another editor takes its place.
  document.dispatchEvent(new Event("workbench:board-operation"));
  const operation = byId("board-operation");
  const isGoalDraft = action === "agent.plan.apply" && Boolean(behavior.goalDraft);
  operation.toggleAttribute("data-goal-draft", isGoalDraft);
  operation.toggleAttribute("data-registration", Boolean(behavior.registration));
  const back = byId("board-operation-back");
  back.textContent = behavior.registration ? "Cancel" : "Back";
  const heading = byId("board-operation-heading");
  if (isGoalDraft) byId("board-operation-header").append(back);
  else byId("board-operation-submit").before(back);
  heading.textContent = title;
  const confirm = byId("board-operation-submit");
  confirm.textContent = label;
  const addAction = isGoalDraft || (action === "agent.join" && (behavior.goalDraft || behavior.registration));
  const [headingIcon, confirmIcon] = addAction ? ["add", "add"] : boardOperationIcons[action] ?? [];
  setBoardOperationIcon(heading, headingIcon);
  setBoardOperationIcon(confirm, confirmIcon);
  setBoardOperationIcon(back, behavior.registration ? "close" : "chevron-left");
  confirm.disabled = false;
  confirm.hidden = false;
  if (action) confirm.dataset.agentAction = action;
  else delete confirm.dataset.agentAction;
  const status = byId("board-operation-status");
  status.removeAttribute("data-error");
  status.textContent = "";
  operation.hidden = false;
  setBoardDraftControls(!!view.requireCheck);
  updateBoardPanel();
  planActions.renderGoalEntry(view);
  updateBoardOperationOptions(view);
  renderDispatchEntry(view);
  byId("board-operation-heading").focus();
}
function closeBoardOperation(view, focus = true) {
  const operation = view.operation;
  if (!operation) return;
  view.operation = null;
  byId("board-operation").hidden = true;
  document.dispatchEvent(new Event("workbench:board-operation"));
  renderDispatchEntry(view);
  planActions.renderGoalEntry(view);
  if (view.state) renderTaskDetails(view, boardActions);
  conversationActions.renderResultDetails(view);
  if (focus && operation.attentionOrigin && !view.planOverview) focusAttention(view, operation.attentionOrigin);
  else if (focus) {
    let origin = operation.returnFocus?.() ?? operation.origin;
    // The drawer repaints its controls while an editor covers it: find the opener's successor.
    if (origin && !origin.isConnected) {
      origin = [...byId("board-drawer-panel").querySelectorAll("button")].find((node) =>
        node.textContent === origin.textContent && node.dataset.agentAction === origin.dataset.agentAction) ?? origin;
    }
    const fallback = view.planOverview || view.resultDetail !== null || view.details || view.agentDrawer
      ? byId("board-drawer-close") ?? byId("board-plan-overview") : boardRegionFocus();
    (openerFocus(origin) ?? fallback)?.focus();
  }
}
function updateBoardOperationOptions(view) {
  view.operation?.refreshOptions?.();
}

function renderDispatchPolicy(view) {
  const label = dispatchLabel(view.state.mode);
  byId("board-operation-heading").textContent = label;
  byId("board-operation-submit").textContent = label;
  const sender = orchestrator(view);
  byId("dispatch-policy").textContent = (sender?.online ? "From " + sender.name + ". " : "Select an online orchestrator in Team. ") +
    policyDescription(view.state.mode);
}
function openDispatch(view, brief = null, context = "") {
  let { mode, orchestrator: from } = view.state;
  const label = dispatchLabel(mode);
  const originalArtifacts = brief?.artifacts ?? [];
  let initialArtifactText;
  openBoardOperation(view, label, label, "agent.dispatch", (fields) => {
    const policy = element("p");
    policy.id = "dispatch-policy";
    fields.append(policy);
    if (context) {
      const result = element("p", context);
      result.className = "board-result";
      fields.append(element("h3", "Previous result"), result);
    }
    requiredSelect(fields, "dispatch-recipient", "Recipient", [["", "Choose an online recipient"]], "");
    requiredText(fields, "dispatch-goal", "Goal", 4096, brief?.goal, 2);
    requiredText(fields, "dispatch-done", "Done when", 2048, brief?.done_when, 2);
    const artifactField = labeledArea(
      fields, "dispatch-artifacts", "Artifact references, one per line", originalArtifacts.join("\n"), 2,
    );
    initialArtifactText = artifactField.value;
  }, (checkedDispatch) => {
    requireBoard(orchestrator(view)?.online, "Select an online orchestrator before submitting.");
    if (view.state.orchestrator !== from || view.state.mode !== mode) {
      ({ mode, orchestrator: from } = view.state);
      throw new Error("The orchestrator or approval policy changed. Review and submit the draft again.");
    }
    const to = valueOf("dispatch-recipient");
    requireBoard(member(view, to)?.online, "Choose an online recipient.");
    const artifactText = valueOf("dispatch-artifacts");
    const artifacts = artifactText === initialArtifactText ? originalArtifacts :
      argumentLines(artifactText).map((line) => line.trim()).filter(Boolean);
    requireBoard(artifacts.length <= 8 && artifacts.every((line) => !byteLimitError("Artifact reference", line, 512)),
      "Use up to eight artifact references of 512 UTF-8 bytes each.");
    return {
      from, to, goal: readNonEmpty("dispatch-goal", "Enter a task goal."),
      done_when: readNonEmpty("dispatch-done", "Enter a completion condition."), artifacts,
      ...(checkedDispatch ? { expected_mode: mode } : {}),
    };
  }, (reply) => reply.kind === "proposed" ? "Task proposed for approval." : "Task dispatched. The recipient can now claim it.", () => {
    renderDispatchPolicy(view);
    updateRequiredOptions("dispatch-recipient", participantOptions(onlineMembers(view)), "Choose an online recipient");
  }, {
    refreshReviewedMode: () => { mode = view.state.mode; },
  });
}
on("dispatch-task", "click", () => openDispatch(currentBoardView()));

function openFinishTask(view, task) {
  openBoardOperation(view, "Report result", "Save task outcome", "agent.finish", (fields) => {
    fields.append(boardBrief(task, { includeGoal: true }));
    requiredText(fields, "finish-result", "Result", 4096, "", 2);
    const choices = element("fieldset");
    choices.className = "board-outcome";
    const legend = element("legend", "Outcome");
    legend.className = "sr-only";
    choices.append(legend);
    for (const [value, text, icon] of [["completed", "Completed", "check"], ["blocked", "Blocked", "warning"]]) {
      const radio = element("input");
      radio.type = "radio";
      radio.name = "finish-outcome";
      radio.value = value;
      radio.required = true;
      radio.checked = value === "completed";
      radio.addEventListener("keydown", (event) => {
        if (event.key !== "Enter") return;
        event.preventDefault();
        if (!event.repeat) radio.click();
      });
      const caption = element("span", text);
      setBoardOperationIcon(caption, icon);
      const label = element("label");
      label.append(radio, caption);
      choices.append(label);
    }
    fields.append(choices);
  }, () => {
    requireBoard(activeTask(view, task.id)?.claimed && member(view, task.to)?.online,
      CLAIM_GONE);
    const outcome = new FormData(byId("board-operation-form")).get("finish-outcome");
    requireBoard(outcome === "completed" || outcome === "blocked", "Choose a task outcome.");
    return { name: task.to, task: task.id, outcome, result: readNonEmpty("finish-result", "Enter a result.") };
  }, (_, selected) => {
    if (selected) closeTaskDetails(view);
    return "Task finished.";
  });
}

// Why a task cannot be cancelled now, or null: it changed since it was shown, its agent came
// back for a redispatch, or no online orchestrator can cancel it. As the native
// `cancellation_blocker`.
function cancellationBlocker(view, task, stage, redispatch) {
  const current = taskById(view, task.id);
  const now = current && (proposalById(view, task.id) ? "proposal" : current.claimed ? "claimed" : "queued");
  if (now !== stage) return "The task changed. Return to review its current state.";
  if (redispatch && member(view, task.to)?.online) return REDISPATCH_RECONNECTED;
  if (!orchestrator(view)?.online) return "Select an online orchestrator in Team before canceling.";
  return null;
}

function openCancelTask(view, task, redispatch) {
  const title = redispatch ? "Cancel and redispatch" : CANCEL_TASK;
  const stage = proposalById(view, task.id) ? "proposal" : task.claimed ? "claimed" : "queued";
  const blocker = cancellationBlocker(view, task, stage, redispatch);
  openBoardOperation(view, title, CONFIRM_CANCELLATION, "agent.cancel", (fields) => {
    if (blocker) {
      const reason = element("p", blocker);
      reason.className = "board-meta";
      fields.append(reason);
    } else {
      fields.append(element("p", "Cancellation releases the assignment. The terminal process can continue."));
      if (redispatch) fields.append(element("p", "After cancellation, choose a recipient and submit a separate task."));
    }
    fields.append(boardBrief(task, { includeGoal: true }));
  }, () => {
    const current = taskById(view, task.id);
    const from = orchestrator(view);
    const wasProposal = stage === "proposal";
    requireBoard(current && Boolean(proposalById(view, task.id)) === wasProposal && current.claimed === task.claimed,
      "The task changed. Review its current details before canceling.");
    requireBoard(!redispatch || !member(view, task.to)?.online, REDISPATCH_RECONNECTED);
    requireBoard(from?.online, "Select an online orchestrator before canceling.");
    return { from: from.name, task: task.id };
  }, (_, selected) => {
    if (selected) {
      closeTaskDetails(view);
      if (redispatch) openDispatch(view, task);
    }
    return "Task canceled.";
  });
  // A cancellation that cannot go ahead says why, with nothing to confirm.
  byId("board-operation-submit").hidden = Boolean(blocker);
}

function openReconnect(view, entry) {
  const { name, pane: oldPane } = entry;
  openBoardOperation(view, RECONNECT_PARTICIPANT, RECONNECT_PARTICIPANT, "agent.join", (fields) => {
    fields.append(element("p", "Connect " + name + " to an Agent terminal and keep their existing assignments."));
    requiredSelect(fields, "reconnect-terminal", "Replacement Agent terminal", [], "");
  }, async () => {
    const current = member(view, name);
    requireBoard(current?.pane === oldPane && !current.online, AGENT_CHANGED);
    const pane = valueOf("reconnect-terminal");
    await requireAvailablePane(view, pane);
    return { name, pane, deliver_brief: true };
  }, () => AGENT_RECONNECTED, () =>
    updateRequiredOptions("reconnect-terminal", paneOptions(availableAgentPanes(view)), "Choose a replacement terminal"));
}
function backBoardOperation(view) {
  if (view.operation?.back) view.operation.back();
  else closeBoardOperation(view);
}
on("board-operation-back", "click", () => backBoardOperation(currentBoardView()));
on("board-operation-form", "submit", (event) => {
  event.preventDefault();
  const view = currentBoardView();
  const operation = view?.operation;
  if (!operation || view.writing) return;
  if (operation.localSubmit) {
    void operation.localSubmit();
    return;
  }
  const draft = operation.capture?.();
  void writeBoard(view, operation.action, (checked) => operation.submit(checked, draft), operation.success, operation);
});

export {
  backBoardOperation, closeBoardOperation, openBoardOperation, openCancelTask, openDispatch, openFinishTask, openReconnect,
  startAgentOperations, updateBoardOperationOptions,
};
