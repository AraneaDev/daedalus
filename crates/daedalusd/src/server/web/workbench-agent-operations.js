import { PERSON, party } from "./workbench-agent-board-copy.js";
import {
  boardActions, boardRegionFocus, currentBoardView, isCurrentBoard, renderDispatchEntry, writeBoard,
} from "./workbench-agent-board.js";
import { readNonEmpty, requiredSelect, requiredText, updateRequiredOptions } from "./workbench-agent-forms.js";
import { focusAttention } from "./workbench-agent-attention.js";
import {
  activeTask, boardParticipants, dispatchLabel, member, onlineMembers, orchestrator, participantOptions, policyDescription,
  proposalById, requireBoard, taskById,
} from "./workbench-agent-model.js";
import { availableAgentPanes, requireAvailablePane } from "./workbench-agent-participants.js";
import { paneOptions } from "./workbench-agent-picker.js";
import {
  boardBrief, closeTaskDetails, renderTaskDetails, setBoardDraftControls, updateBoardPanel,
} from "./workbench-agent-tasks.js";
import { argumentLines, byId, element, labeledArea, on, valueOf } from "./workbench-ui.js";

let planActions;
let activityActions;

function startAgentOperations(plans, activity) {
  planActions = plans;
  activityActions = activity;
}

const boardOperationIcons = {
  "agent.dispatch": ["forward", "forward"],
  "agent.finish": ["output", "save"],
  "agent.cancel": [null, "close"],
  "agent.join": ["refresh", "refresh"],
  "agent.send": ["forward", "forward"],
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
  confirm.dataset.agentAction = action;
  const status = byId("board-operation-status");
  status.removeAttribute("data-error");
  status.textContent = "";
  byId("board-detail").hidden = true;
  byId("board-result-detail").hidden = true;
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
  renderDispatchEntry(view);
  planActions.renderGoalEntry(view);
  if (view.state) renderTaskDetails(view, boardActions);
  activityActions.renderResultDetails(view);
  if (focus && operation.attentionOrigin && !view.planOverview) focusAttention(view, operation.attentionOrigin);
  else if (focus) {
    const origin = operation.returnFocus?.() ?? operation.origin;
    const fallback = view.planOverview ? byId("board-plan-overview") :
      view.resultDetail !== null ? byId("board-result-heading") : boardRegionFocus();
    (origin?.isConnected && origin.getClientRects().length && !origin.disabled ? origin : fallback)?.focus();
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
    requireBoard(artifacts.length <= 8 && artifacts.every((line) => line.length <= 512),
      "Use up to eight artifact references of 512 characters each.");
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
      "This participant is offline or the task is no longer claimed.");
    const outcome = new FormData(byId("board-operation-form")).get("finish-outcome");
    requireBoard(outcome === "completed" || outcome === "blocked", "Choose a task outcome.");
    return { name: task.to, task: task.id, outcome, result: readNonEmpty("finish-result", "Enter a result.") };
  }, (_, selected) => {
    if (selected) closeTaskDetails(view);
    return "Task finished.";
  });
}

function openCancelTask(view, task, redispatch) {
  const title = redispatch ? "Cancel and redispatch" : "Cancel task";
  const wasProposal = Boolean(proposalById(view, task.id));
  openBoardOperation(view, title, "Confirm cancellation", "agent.cancel", (fields) => {
    fields.append(element("p", "Cancellation releases the assignment. The terminal process can continue."));
    if (redispatch) fields.append(element("p", "After cancellation, choose a recipient and submit a separate task."));
    fields.append(boardBrief(task, { includeGoal: true }));
  }, () => {
    const current = taskById(view, task.id);
    const from = orchestrator(view);
    requireBoard(current && Boolean(proposalById(view, task.id)) === wasProposal && current.claimed === task.claimed,
      "The task changed. Review its current details before canceling.");
    requireBoard(!redispatch || !member(view, task.to)?.online, "The participant reconnected. Review the current assignment.");
    requireBoard(from?.online, "Select an online orchestrator before canceling.");
    return { from: from.name, task: task.id };
  }, (_, selected) => {
    if (selected) {
      closeTaskDetails(view);
      if (redispatch) openDispatch(view, task);
    }
    return "Task canceled.";
  });
}

function openReconnect(view, entry) {
  const { name, pane: oldPane } = entry;
  openBoardOperation(view, "Reconnect participant", "Reconnect participant", "agent.join", (fields) => {
    fields.append(element("p", "Connect " + name + " to an Agent terminal and keep their existing assignments."));
    requiredSelect(fields, "reconnect-terminal", "Replacement Agent terminal", [], "");
  }, async () => {
    const current = member(view, name);
    requireBoard(current?.pane === oldPane && !current.online, "This participant changed. Review the Team list.");
    const pane = valueOf("reconnect-terminal");
    await requireAvailablePane(view, pane);
    return { name, pane, deliver_brief: true };
  }, () => "Participant reconnected.", () =>
    updateRequiredOptions("reconnect-terminal", paneOptions(availableAgentPanes(view)), "Choose a replacement terminal"));
}
// A reply from the person offers the person as the sender, named the way the conversation names them.
function openSendMessage(view, reply = null) {
  const senders = () => [...(reply ? [[PERSON, party(PERSON)]] : []), ...participantOptions(onlineMembers(view))];
  openBoardOperation(view, "Send a message", "Send message", "agent.send", (fields) => {
    const lead = onlineMembers(view).find(({ name }) => name === view.state.orchestrator) ?? onlineMembers(view)[0];
    requiredSelect(fields, "message-from", "From", senders(), reply ? PERSON : lead?.name);
    requiredSelect(fields, "message-recipient", "Recipient", participantOptions(boardParticipants(view)),
      reply ?? view.inboxSelection);
    requiredText(fields, "message-text", "Message", 4096);
  }, () => {
    const from = valueOf("message-from");
    const to = valueOf("message-recipient");
    requireBoard((from === PERSON ? Boolean(reply) : member(view, from)?.online) && member(view, to),
      "Choose an online sender and a registered recipient.");
    return { from, to, text: readNonEmpty("message-text", "Enter a message.") };
  }, () => "Message sent.", () => {
    updateRequiredOptions("message-from", senders(), "Choose a sender");
    updateRequiredOptions("message-recipient", participantOptions(boardParticipants(view)), "Choose a recipient");
  });
  if (reply) byId("message-text").focus();
}
// Answers a question in Needs you: a message from the person to the agent that asked.
function openReply(view, name) {
  if (!isCurrentBoard(view) || view.operation || !member(view, name)) return;
  openSendMessage(view, name);
}
on("send-agent-message", "click", () => openSendMessage(currentBoardView()));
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
  const draft = operation.capture?.();
  void writeBoard(view, operation.action, (checked) => operation.submit(checked, draft), operation.success, operation);
});

export {
  backBoardOperation, closeBoardOperation, openBoardOperation, openCancelTask, openDispatch, openFinishTask, openReconnect,
  openReply,
  startAgentOperations, updateBoardOperationOptions,
};
