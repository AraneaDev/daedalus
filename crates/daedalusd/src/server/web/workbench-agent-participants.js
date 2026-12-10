import { boardDestination, boardStatus, currentBoardView, isCurrentBoard, writeBoard } from "./workbench-agent-board.js";
import { requiredSelect } from "./workbench-agent-forms.js";
import { member, onlineMembers, participantDetail, policyLabel, requireBoard } from "./workbench-agent-model.js";
import { eligibleAgentPanes, paneOptions, updateAgentPicker } from "./workbench-agent-picker.js";
import { readBrowserPreference, writeBrowserPreference } from "./workbench-browser-preferences.js";
import { button, byId, element, labeledInput, on, stableList, textInput, valueOf } from "./workbench-ui.js";

let operationActions;
let activityActions;
let actionRpc;
let session;

function startAgentParticipants(operations, activity, workbench) {
  operationActions = operations;
  activityActions = activity;
  ({ actionRpc, session } = workbench);
}

function availableAgentPanes(view, workspace = session.activeWorkspace) {
  const bound = new Set((view.state?.participants ?? view.plans?.participants ?? []).map(({ pane }) => pane));
  return eligibleAgentPanes(workspace).filter(({ id }) => !bound.has(id));
}
function registrationOptions(view, workspace = session.activeWorkspace) {
  const available = new Set(availableAgentPanes(view, workspace).map(({ id }) => id));
  return paneOptions(eligibleAgentPanes(workspace)).filter(([id]) => available.has(id));
}
function renderRegistrationEntries(view, workspace, actions) {
  const list = byId("board-registration");
  const entries = registrationOptions(view, workspace);
  const fallback = view.section === "participants" ? byId("refresh-participants") : boardDestination(view);
  stableList(list, JSON.stringify(entries), () => entries.map(([pane, name]) => {
    const row = element("li");
    const control = button("Register participant", () => actions.openRegistration(view, pane), "agent.join", "add");
    control.setAttribute("aria-label", "Register participant · " + name);
    control.dataset.focusKey = pane;
    row.append(element("span", name), control);
    return row;
  }), "button", fallback);
  list.hidden = entries.length === 0;
  const empty = byId("board-registration-empty");
  empty.hidden = view.state.participants.length > 0;
  byId("board-start-agent").hidden = empty.hidden || entries.length > 0;
  if (!empty.hidden) empty.textContent = entries.length
    ? "No participants are registered." : "Start an Agent terminal to register a participant.";
}
function renderParticipantCards(view, { participants, orchestrator }, actions) {
  const active = view.plans?.active;
  stableList(byId("board-agent-list"), JSON.stringify([
    participants, orchestrator, view.state?.tasks, view.state?.proposals, active?.lead, active?.team, view.confirmLeave,
  ]), () =>
    participants.map((entry) => {
      const { name, pane, online } = entry;
      const card = element("article");
      card.className = "board-participant";
      card.dataset.focusGroup = name;
      const heading = element("header");
      const assigned = view.state?.tasks.filter(({ to }) => to === name) ?? [];
      const queued = assigned.filter(({ claimed }) => !claimed).length;
      const active = assigned.length - queued;
      const proposed = view.state?.proposals.filter(({ to }) => to === name).length ?? 0;
      const workload = [
        queued && queued + " queued",
        active && active + " in progress",
        proposed && proposed + " awaiting approval",
      ].filter(Boolean).join(" · ") || "No assigned tasks";
      const summary = [participantDetail(entry, orchestrator === name ? "Orchestrator" : "Participant", Date.now())];
      if (view.state) summary.push(workload);
      heading.append(element("h3", name), element("p", summary.join(" · ")));
      card.append(heading);
      if (!view.state) return card;
      const controls = element("div");
      controls.className = "controls";
      const primary = online
        ? button("Open terminal", () => actions.leaveAgentBoard(pane), "terminal.snapshot", "launch")
        : button("Reconnect", () => operationActions.openReconnect(view, entry), "agent.join", "refresh");
      primary.classList.add("primary");
      primary.setAttribute("aria-label", (online ? "Open terminal" : "Reconnect participant") + " · " + name);
      controls.append(primary);
      const tasks = button("Tasks · " + assigned.length, () => actions.showParticipantTasks(view, name), null, "tasks");
      tasks.setAttribute("aria-label", tasks.textContent + " for " + name);
      tasks.dataset.focusKey = "participant-tasks";
      controls.append(tasks, activityActions.inboxOpener(view, name, actions, { fromParticipants: true }));
      // Orchestrator and removal changes are board administration: a quieter group at the row's end.
      const admin = element("div");
      admin.className = "participant-admin-group";
      if (online && orchestrator !== name) {
        const lead = button("Set orchestrator", () =>
          void actions.writeBoard(view, "agent.select_orchestrator", () => {
            requireBoard(member(view, name)?.online, "This participant is offline.");
            return { name };
          }, () => "Orchestrator selected."), "agent.select_orchestrator", "check");
        lead.classList.add("participant-admin");
        lead.setAttribute("aria-label", lead.textContent + " · " + name);
        admin.append(lead);
      }
      // The switch's label names what a click does.
      const nudgesOn = entry.nudges !== false;
      const nudges = button(nudgesOn ? "Pause nudges" : "Resume nudges", () =>
        void actions.writeBoard(view, "agent.set_nudges", () => {
          requireBoard(member(view, name), "This participant is no longer registered.");
          return { name, enabled: !nudgesOn };
        }, () => nudgesOn ? "Nudges paused." : "Nudges resumed."), "agent.set_nudges");
      nudges.classList.add("participant-admin");
      nudges.dataset.focusKey = "nudges";
      nudges.setAttribute("aria-label", nudges.textContent + " · " + name);
      admin.append(nudges);
      // Removal takes two steps: the first press only asks, so a stray click cannot drop a participant.
      const leave = button("Remove", () => {
        view.confirmLeave = name;
        renderParticipantCards(view, view.state, actions);
        byId("board-agent-list").querySelector('[data-focus-key="keep-participant"]')?.focus();
      }, "agent.leave", "close");
      leave.classList.add("participant-admin");
      leave.dataset.focusKey = "remove-participant";
      leave.setAttribute("aria-label", "Remove participant " + name);
      const blocker = participantRemovalBlocker(view, name);
      leave.disabled = Boolean(blocker);
      admin.append(leave);
      controls.append(admin);
      if (view.confirmLeave === name && !blocker) {
        card.append(removalConfirmation(view, name, actions));
        return card;
      }
      card.append(controls);
      if (blocker) {
        const reason = element("p", blocker);
        reason.className = "board-meta participant-removal-reason";
        reason.id = "participant-removal-reason-" + encodeURIComponent(name);
        leave.setAttribute("aria-describedby", reason.id);
        card.append(reason);
      }
      return card;
    }), "button", boardDestination(view));
}
function removalConfirmation(view, name, actions) {
  const confirm = element("div");
  confirm.className = "participant-confirm";
  confirm.setAttribute("role", "group");
  confirm.setAttribute("aria-label", "Remove " + name);
  const question = element("p", "Remove " + name + " from the board? It stops receiving tasks until it registers again.");
  const choices = element("div");
  choices.className = "controls";
  const keepFocusOn = (key) => byId("board-agent-list").querySelector(
    `[data-focus-group="${CSS.escape(name)}"] [data-focus-key="${key}"]`)?.focus();
  const remove = button("Remove participant", () => {
    view.confirmLeave = null;
    void actions.writeBoard(view, "agent.leave", () => {
      requireBoard(member(view, name), "This participant is no longer registered.");
      const blocker = participantRemovalBlocker(view, name);
      requireBoard(!blocker, blocker);
      return { name };
    }, () => "Participant removed.");
  }, "agent.leave", "close");
  remove.classList.add("danger");
  remove.setAttribute("aria-label", "Confirm removing " + name);
  const keep = button("Keep participant", () => {
    view.confirmLeave = null;
    renderParticipantCards(view, view.state, actions);
    keepFocusOn("remove-participant");
  }, null, "chevron-left");
  keep.dataset.focusKey = "keep-participant";
  choices.append(remove, keep);
  confirm.append(question, choices);
  return confirm;
}
function renderMembers(view, actions) {
  const { participants } = view.state;
  renderApprovalPolicy(view);
  renderParticipantCards(view, view.state, actions);
  renderRegistrationEntries(view, undefined, actions);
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
  if (view.section === "inbox") {
    if (previousInbox !== view.inboxSelection) void activityActions.readInbox(view);
    if ((focusedCompose && compose.hidden) || (focusedChoice && document.activeElement === chooser) ||
        (focusedThread && !view.inboxSelection)) {
      const currentChoice = picker.getClientRects().length ? picker : chooser.querySelector('[aria-current="true"]');
      (currentChoice ?? boardDestination(view)).focus();
    }
  }
}
function participantRemovalBlocker(view, name) {
  const active = view.plans?.active;
  if (active && (active.lead === name || active.team.includes(name))) {
    return "Close the active goal before removing this participant.";
  }
  if ([...view.state.proposals, ...view.state.tasks].some(({ to }) => to === name)) {
    return "Finish or cancel this participant’s assignments before removing them.";
  }
  return "";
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
function openRegistration(view, pane) {
  if (!isCurrentBoard(view) || view.operation || !view.state || view.section !== "participants") return;
  const entries = registrationOptions(view);
  if (!entries.some(([id]) => id === pane)) return;
  let submitted;
  const readDraft = () => ({
    name: valueOf("join-agent-name").trim(), pane: valueOf("join-agent-pane"),
  });
  const sameDraft = ({ name, pane }) => name === valueOf("join-agent-name").trim() && pane === valueOf("join-agent-pane");
  const refreshPicker = (workspace) => {
    const confirm = byId("board-operation-submit");
    const hadFocus = document.activeElement === confirm;
    confirm.disabled = !updateAgentPicker("join-agent-pane", registrationOptions(view, workspace));
    if (hadFocus && confirm.disabled) byId("join-agent-pane").focus();
  };
  operationActions.openBoardOperation(view, "Register participant", "Register participant", "agent.join", (fields) => {
    const name = textInput();
    name.required = true;
    name.maxLength = 64;
    labeledInput(fields, "Participant name", "join-agent-name", name);
    const picker = requiredSelect(fields, "join-agent-pane", "Agent terminal", entries, pane);
    picker.addEventListener("change", () => refreshPicker());
  }, async (_, draft) => {
    requireBoard(draft.pane, "Choose an open, unbound Agent terminal.");
    const operation = view.operation;
    const values = await registrationFields(view, draft.name, draft.pane, (workspace) => {
      if (view.operation !== operation) return;
      renderRegistrationEntries(view, workspace, { openRegistration });
      refreshPicker(workspace);
    });
    requireBoard(view.operation !== operation || sameDraft(draft), "The registration draft changed. Review it and submit again.");
    return values;
  }, () => "Participant registered.", refreshPicker, {
    registration: true,
    capture: () => (submitted = readDraft()),
    shouldClose: () => sameDraft(submitted),
    returnFocus: () => byId("board-registration").querySelector('[data-focus-key="' + CSS.escape(pane) + '"]') ??
      byId("refresh-participants"),
  });
}

export {
  availableAgentPanes, openRegistration, registrationFields, renderApprovalPolicy, renderMembers, renderParticipantCards,
  requireAvailablePane, startAgentParticipants,
};
