import { boardRegionFocus, boardStatus, currentBoardView, isCurrentBoard, writeBoard } from "./workbench-agent-board.js";
import { member, onlineMembers, policyLabel, requireBoard } from "./workbench-agent-model.js";
import { eligibleAgentPanes } from "./workbench-agent-picker.js";
import { renderTeamColumn } from "./workbench-agent-team-column.js";
import { renderWork } from "./workbench-agent-work.js";
import { readBrowserPreference, writeBrowserPreference } from "./workbench-browser-preferences.js";
import { byId, on } from "./workbench-ui.js";

// The approval policy, the agents' registration checks and the inbox that follows the roster.
let activityActions;
let actionRpc;
let session;

function startAgentParticipants(activity, workbench) {
  activityActions = activity;
  ({ actionRpc, session } = workbench);
}

function availableAgentPanes(view, workspace = session.activeWorkspace) {
  const bound = new Set((view.state?.participants ?? view.plans?.participants ?? []).map(({ pane }) => pane));
  return eligibleAgentPanes(workspace).filter(({ id }) => !bound.has(id));
}
function renderMembers(view, actions) {
  const { participants } = view.state;
  renderApprovalPolicy(view);
  renderTeamColumn(view, actions);
  renderWork(view, actions);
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
  activityActions.renderInboxChooser(view, actions);
  if (previousInbox !== view.inboxSelection) void activityActions.readInbox(view);
  if ((focusedCompose && compose.hidden) || (focusedChoice && document.activeElement === chooser) ||
      (focusedThread && !view.inboxSelection)) {
    const currentChoice = picker.getClientRects().length ? picker : chooser.querySelector('[aria-current="true"]');
    (currentChoice ?? boardRegionFocus()).focus();
  }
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
    const view = currentBoardView();
    if (!view || !isCurrentBoard(view) || !view.state || view.writing) return;
    const mode = button.dataset.boardPolicy;
    const reviewed = view.state.mode;
    view.policyDraft = mode === reviewed ? null : { mode, reviewed };
    renderApprovalPolicy(view);
  });
}
on("save-approval-mode", "click", () => {
  const view = currentBoardView();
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
  return { name, pane, deliver_brief: true };
}
export {
  availableAgentPanes, registrationFields, renderApprovalPolicy, renderMembers, requireAvailablePane,
  startAgentParticipants,
};
