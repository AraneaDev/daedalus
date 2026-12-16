import { eligibleAgentPanes, resetAgentPicker, updateAgentPicker } from "./workbench-agent-picker.js";
import {
  currentSettingsView, isCurrentSettingsView, showSettings, showSettingsSection,
} from "./workbench-settings.js";
import { workspaceSplitSelection } from "./workbench-split-layout.js";
import { button, byId, element, on, stableList, valueOf } from "./workbench-ui.js";
import { execute, paneSessionName, refreshWorkspace, rpc, session } from "./workbench.js";

let statusTarget;
let statusActionPending = false;

function isStatusEditorVisible() {
  return byId("settings").open && !byId("settings-status-editor").hidden;
}

function ownsStatusTarget(target) {
  const settings = target?.settings;
  return settings && target === statusTarget && settings === currentSettingsView() &&
    target.workspace === settings.workspace && target.generation === settings.generation &&
    target.workspace === session.workspaceId && target.generation === session.workspaceGeneration &&
    session.activeWorkspace?.id === target.workspace;
}

function showWorkspaceStatus() {
  if (!session.workspaceId) return;
  if (byId("settings").open && !isCurrentSettingsView(currentSettingsView())) {
    showSettingsSection("status-editor");
  } else {
    void showSettings("status-editor", byId("workspace-menu").open ? "workspace-menu" : undefined);
  }
  byId("external-status-source").focus();
}

function resetStatusEditor() {
  const settings = currentSettingsView();
  const sameSettings = settings && statusTarget?.settings === settings &&
    statusTarget.workspace === session.workspaceId && statusTarget.generation === session.workspaceGeneration;
  statusTarget = { workspace: session.workspaceId, generation: session.workspaceGeneration, settings,
    agentInitialized: Boolean(sameSettings && statusTarget.agentInitialized) };
  if (!sameSettings) {
    byId("publish-status-form").reset();
    byId("agent-state-form").reset();
    resetAgentPicker("status-agent-pane");
  }
  const feedback = byId("status-editor-feedback");
  feedback.textContent = statusActionPending ? "Waiting for the previous status update…" : "";
  delete feedback.dataset.error;
  renderStatusEditor();
}
on("open-status-editor", "click", showWorkspaceStatus);
on("settings-workspace-status", "click", showWorkspaceStatus);
on("status-editor-back", "click", () => {
  showSettingsSection("diagnostics");
  byId("settings-workspace-status").focus();
});

function renderStatusEditor() {
  if (!ownsStatusTarget(statusTarget)) {
    const settings = statusTarget?.settings;
    if (settings && (settings.workspace !== session.workspaceId || settings.generation !== session.workspaceGeneration)) {
      const feedback = byId("status-editor-feedback");
      const message = "Workspace changed. Reopen Settings to edit status.";
      if (feedback.textContent !== message) feedback.textContent = message;
      feedback.dataset.error = "true";
    }
    updateStatusControls();
    return;
  }
  updateStatusAgentPicker(session.activeWorkspace);
  const reports = session.activeWorkspace.external_statuses;
  const statuses = reports.filter(({ sequence }) => sequence == null);
  const hasScoped = statuses.length !== reports.length;
  const parent = byId("clear-status-controls");
  stableList(parent, JSON.stringify([statuses, hasScoped]), () => {
    const clear = (source, label) => {
      const control = button(label, () => clearWorkspaceStatus(source), "status.clear", "close");
      control.dataset.focusKey = source ?? "";
      return control;
    };
    return statuses.length
      ? [...statuses.map(({ source, label }) => clear(source, "Clear " + label + " · " + source)), clear(null, hasScoped ? "Clear all editable statuses" : "Clear all external statuses")]
      : [element("p", hasScoped ? "Only the publisher can clear these reports." : "No external status has been published.")];
  }, "button", byId("external-status-source"));
  updateStatusControls();
}

function updateStatusAgentPicker(workspace) {
  const agents = eligibleAgentPanes(workspace);
  const options = byId("status-agent-options");
  if (!agents.length && options.contains(document.activeElement)) {
    byId("external-status-source").focus();
  }
  const ids = agents.map(({ id }) => id.replaceAll("-", ""));
  const choices = agents.map((pane, index) => {
    const id = ids[index];
    let end = 8;
    while (end < id.length && ids.some((other, i) => i !== index && other.startsWith(id.slice(0, end)))) end++;
    return [pane.id, (paneSessionName(pane) ?? "Agent") + " · " + id.slice(0, end)];
  });
  updateAgentPicker("status-agent-pane", choices, "Choose an Agent");
  if (!statusTarget.agentInitialized && agents.length) {
    const active = workspace.panes.find(({ id, role }) => id === session.paneId && role === "agent");
    const remembered = workspaceSplitSelection(workspace.id)?.agent;
    const preferred = active ?? workspace.panes.find(({ id, role }) => id === remembered && role === "agent") ??
      workspace.panes.findLast(({ role }) => role === "agent");
    const agent = agents.find(({ id }) => id === preferred?.id) ?? agents[0];
    statusTarget.agentInitialized = true;
    byId("status-agent-pane").value = agent.id;
    loadStatusAgentDraft(agent);
  }
  options.hidden = !agents.length;
  const empty = byId("status-agent-empty");
  const message = agents.length ? "" : "No agent terminal available.";
  if (empty.textContent !== message) empty.textContent = message;
}

function loadStatusAgentDraft(agent) {
  const control = byId("status-agent-state");
  control.value = agent?.agent_state ?? "idle";
  if (!control.value) control.value = "idle";
}

function updateStatusControls() {
  const blocked = !ownsStatusTarget(statusTarget) || statusActionPending;
  const agent = byId("status-agent-pane");
  const selection = byId("status-agent-selection");
  const label = agent.selectedOptions[0]?.textContent ?? "";
  if (selection.textContent !== label) selection.textContent = label;
  byId("submit-external-status").disabled = blocked;
  byId("clear-external-status-source").disabled = blocked || !valueOf("external-status-source").trim();
  byId("submit-agent-state").disabled = blocked || !valueOf("status-agent-pane");
  for (const control of byId("clear-status-controls").querySelectorAll("button")) control.disabled = blocked;
  for (const id of ["publish-status-form", "agent-state-form", "clear-status-controls"]) {
    if (statusActionPending) byId(id).setAttribute("aria-busy", "true");
    else byId(id).removeAttribute("aria-busy");
  }
}

async function runStatusAction(run, focusField = "external-status-source") {
  const view = statusTarget;
  const isCurrent = () => isStatusEditorVisible() && ownsStatusTarget(view);
  if (!isCurrent() || statusActionPending) return;
  const epoch = session.eventCursor?.epoch ?? session.daemonEpoch;
  const checkConnection = (replyEpoch) => {
    if (epoch && [session.eventCursor?.epoch, session.daemonEpoch, replyEpoch].some((observed) => observed && observed !== epoch)) {
      throw new Error("Connection changed before the status update was confirmed. Check the current status before retrying.");
    }
  };
  const statusRequest = async (action, fields) => {
    checkConnection();
    const reply = await execute(action, fields, { includeEpoch: true });
    checkConnection(reply.epoch);
    return reply.value;
  };
  const feedback = byId("status-editor-feedback");
  const active = document.activeElement;
  if (active instanceof HTMLButtonElement && byId("settings-status-editor").contains(active)) {
    byId(focusField).focus({ preventScroll: true });
  }
  statusActionPending = true;
  feedback.textContent = "Updating workspace status…";
  delete feedback.dataset.error;
  updateStatusControls();
  try {
    const message = await run(view, isCurrent, statusRequest);
    if (isCurrent()) {
      checkConnection();
      feedback.textContent = message ?? "";
    }
  } catch (error) {
    if (isCurrent()) {
      feedback.textContent = error.message;
      feedback.dataset.error = "true";
    }
  } finally {
    statusActionPending = false;
    if (statusTarget !== view && ownsStatusTarget(statusTarget)) feedback.textContent = "";
    updateStatusControls();
  }
}

function clearWorkspaceStatus(source) {
  void runStatusAction(async ({ workspace }, _isCurrent, statusRequest) => {
    await statusRequest("status.clear", { workspace_id: workspace, source });
    await refreshWorkspace(true);
    return "Status cleared.";
  });
}
on("external-status-source", "input", updateStatusControls);
on("clear-external-status-source", "click", () => {
  const source = valueOf("external-status-source").trim();
  if (source) clearWorkspaceStatus(source);
});
on("status-agent-pane", "change", () => {
  const pane = valueOf("status-agent-pane");
  loadStatusAgentDraft(eligibleAgentPanes().find(({ id }) => id === pane));
  updateStatusControls();
});
on("publish-status-form", "submit", (event) => {
  event.preventDefault();
  void runStatusAction(async ({ workspace }, _isCurrent, statusRequest) => {
    await statusRequest("status.publish", {
      workspace_id: workspace, source: valueOf("external-status-source").trim(), level: valueOf("external-status-level"),
      label: valueOf("external-status-label").trim(), detail: valueOf("external-status-detail").trim() || null,
    });
    await refreshWorkspace(true);
    return "Status published.";
  });
});
on("agent-state-form", "submit", (event) => {
  event.preventDefault();
  const pane = valueOf("status-agent-pane");
  const state = valueOf("status-agent-state");
  void runStatusAction(async (view, isCurrent, statusRequest) => {
    if (!eligibleAgentPanes().some(({ id }) => id === pane)) throw new Error("Select an available agent terminal.");
    const workspace = rpc(await statusRequest("workspace.state", { workspace_id: view.workspace }), "WorkspaceResolved");
    if (!isCurrent() || workspace.id !== view.workspace) return;
    updateStatusAgentPicker(workspace);
    if (valueOf("status-agent-pane") !== pane || !eligibleAgentPanes(workspace).some(({ id }) => id === pane)) {
      throw new Error("Select an available agent terminal.");
    }
    await statusRequest("status.set_agent", { pane_id: pane, state });
    await refreshWorkspace(true);
    return "Agent state updated.";
  }, "status-agent-pane");
});
document.addEventListener("workbench:workspace", () => {
  if (isStatusEditorVisible()) renderStatusEditor();
});

export { resetStatusEditor };
