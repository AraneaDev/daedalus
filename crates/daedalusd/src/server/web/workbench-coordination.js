import { stringifyWorkbenchJson } from "./workbench-json.js";
import {
  cachedSettingsState, captureSettingsSectionVisit, currentDefinition, currentSettingsView,
  isCurrentSettingsView, readTomlFile, recordSettings, recordSettingsConflict, replaceSettingsDraft, revealSettingsFocus,
  showSettings, showSettingsSection,
} from "./workbench-settings.js";
import { workspaceSplitSelection } from "./workbench-split-layout.js";
import {
  button, byId, downloadToml, element, on, setValue, stableList, storageGet, storageSet, valueOf,
} from "./workbench-ui.js";
import {
  actionRpc, announce, captureTerminalHistoryRequest, captureTerminalNavigation, chooseWorkspace,
  currentTerminalGrid, execute, focusTerminalCapture, inDialog, paneSessionName, paneSummary, refreshWorkspace,
  roleLabels, rpc, screen, session, setPane, showDialog, showTerminalRow, showTerminalSurface, viewport,
} from "./workbench.js";

let sharingTarget;
let sharingReview;
let sharingGeneration = 0;
let sharingOpening = 0;
let sharingPreservesSettingsDraft = false;
let sharingBack;

function sharingWorkspaceLabel(target) {
  const workspace = session.activeWorkspace?.id === target ? session.activeWorkspace : null;
  return workspace ? [workspace.name, workspace.root_dir].filter(Boolean).join(" · ") : target ? "Current workspace" : "";
}

function syncSharingControls() {
  const create = valueOf("sharing-target") === "new";
  const repository = document.querySelector('input[name="sharing-source"]:checked').value === "repo";
  byId("sharing-new-root").hidden = !create;
  byId("sharing-root").required = create;
  const destination = byId("sharing-current-workspace");
  destination.textContent = create ? "" : sharingWorkspaceLabel(sharingTarget);
  destination.hidden = !destination.textContent;
  byId("sharing-file-field").hidden = repository;
  byId("sharing-linked-label").hidden = !repository;
  byId("sharing-preview").dataset.agentAction = create ? "sharing.preview_creation" : "sharing.preview_import";
}
function clearSharingReview(returnFocus = false) {
  const status = byId("sharing-status");
  const restore = returnFocus && document.activeElement === status;
  sharingGeneration++;
  sharingReview = null;
  byId("sharing-review").hidden = true;
  byId("sharing-reviewed-source").textContent = "";
  byId("sharing-reviewed-destination").textContent = "";
  status.textContent = "";
  byId("sharing-conflicts").replaceChildren();
  byId("sharing-comparison").replaceChildren();
  byId("sharing-review-items").replaceChildren();
  if (restore) byId("sharing-preview").focus();
}
function showSharing(opener, previousControl) {
  const settings = byId("settings");
  if (settings.dataset.busy) return;
  const current = settings.querySelector("#settings-sections [aria-current=true]");
  if (!settings.open || current?.dataset.settingsSection !== "sharing") {
    const section = settings.open ? current?.dataset.settingsSection : null;
    sharingBack = {
      section: section || (session.workspaceId ? "widgets" : "preferences"),
      control: previousControl || (settings.open && section ? current : null),
    };
  }
  sharingOpening++;
  sharingPreservesSettingsDraft = settings.open;
  sharingTarget = session.workspaceId;
  byId("sharing-form").reset();
  byId("sharing-target").options[0].disabled = !sharingTarget;
  setValue("sharing-target", sharingTarget ? "current" : "new");
  byId("sharing-export-workspace").textContent = sharingWorkspaceLabel(sharingTarget);
  byId("export-workspace").disabled = !sharingTarget;
  byId("export-workspace").title = sharingTarget ? "" : "Open a workspace to export its settings.";
  byId("sharing-repo-status").textContent = sharingTarget ? "Checking repository configuration…" : "";
  clearSharingReview();
  syncSharingControls();
  void showSettings("sharing", opener);
  byId("settings-content").scrollTop = 0;
  const heading = byId("sharing-heading");
  heading.focus({ preventScroll: true });
  revealSettingsFocus(heading, "start");
  if (sharingTarget) void refreshRepoStatus(sharingTarget);
}
function captureSharingView(target, reviewScoped = false) {
  const opening = sharingOpening;
  const generation = sharingGeneration;
  const selection = session.workspaceGeneration;
  const sectionIsCurrent = captureSettingsSectionVisit("sharing");
  return () => sectionIsCurrent() && sharingTarget === target && session.workspaceId === target &&
    sharingOpening === opening && session.workspaceGeneration === selection &&
    (!reviewScoped || sharingGeneration === generation);
}
function inSharing(trigger, run, pendingMessage = "") {
  const isCurrent = captureSharingView(sharingTarget);
  return inDialog("settings", "sharing-status", trigger, async () => {
    try { await run(); }
    catch (error) { if (isCurrent()) throw error; }
    finally {
      const status = byId("sharing-status");
      if (!isCurrent() && status.textContent === pendingMessage) status.textContent = "";
    }
  }, pendingMessage);
}
async function refreshRepoStatus(target, isCurrent = captureSharingView(target)) {
  try {
    const status = await actionRpc("sharing.repo_status", { workspace_id: target }, "WorkspaceRepoStatus");
    if (!isCurrent()) return;
    byId("sharing-repo-status").textContent = status === null ? "No workspace TOML found in this repository." :
      status ? "Repository configuration is available to review." : "Repository configuration is up to date.";
  } catch {
    if (isCurrent()) byId("sharing-repo-status").textContent = "Repository configuration status is unavailable.";
  }
}
on("open-sharing", "click", () => showSharing());
on("open-settings-sharing", "click", (event) => showSharing(undefined, event.currentTarget));
on("workspace-menu-sharing", "click", () => showSharing("workspace-menu"));
on("sharing-back", "click", () => {
  const section = sharingBack?.section || (session.workspaceId ? "shared" : "preferences");
  void showSettings(section);
  const control = sharingBack?.control ?? (section === "widgets" ? byId("open-settings-sharing") :
    byId("settings-sections").querySelector('[data-settings-section="' + section + '"]'));
  control?.focus();
});
on("sharing-form", "input", () => {
  clearSharingReview();
  syncSharingControls();
});
on("export-workspace", "click", (event) => {
  const target = sharingTarget;
  const isCurrent = captureSharingView(target);
  void inSharing(event.currentTarget, async () => {
    if (!target || target !== session.workspaceId) throw new Error("Open Sharing in the workspace you want to export.");
    const text = await actionRpc("sharing.export", { workspace_id: target }, "WorkbenchToml");
    if (isCurrent()) downloadToml(text, "daedalus-workspace.toml");
  });
});
on("sharing-form", "submit", (event) => {
  event.preventDefault();
  if (byId("settings").dataset.busy) return;
  const data = new FormData(event.currentTarget);
  clearSharingReview();
  const target = sharingTarget;
  const isCurrent = captureSharingView(target, true);
  void inSharing(event.submitter, async () => {
    const repository = data.get("sharing-source") === "repo";
    const file = byId("sharing-file");
    const sourceLabel = repository ? "Repository configuration" : file.files[0]?.name;
    const workspaceLabel = sharingWorkspaceLabel(target);
    const linked = repository && byId("sharing-linked").checked;
    const create = valueOf("sharing-target") === "new";
    const root = valueOf("sharing-root").trim();
    const source = repository ? "Repo" : { Text: await readTomlFile(file, "Choose a workspace TOML file.") };
    if (!isCurrent()) return;
    let preview;
    if (create) {
      if (!root) throw new Error("Enter the directory on the daemon host.");
      preview = await actionRpc("sharing.preview_creation", { root_dir: root, source, linked }, "WorkspaceCreationPreview");
    } else {
      if (!target) throw new Error("Open Sharing in the workspace you want to update.");
      preview = await actionRpc("sharing.preview_import", { workspace_id: target, source, linked }, "WorkspaceImportPreview");
    }
    if (!isCurrent()) return;
    if (!create && preview.workspace_id !== target) throw new Error("The workspace changed. Preview the import again.");
    const destinationLabel = create ? "New workspace · " + preview.root_dir : workspaceLabel;
    sharingReview = { create, preview, sourceLabel, destinationLabel, choices: Object.create(null) };
    renderSharingReview();
    byId("sharing-review").querySelector("input:not(:disabled), button:not([hidden]):not(:disabled)")?.focus();
  });
});
function compareDocuments(current, proposed) {
  const columns = [];
  for (const [label, document] of [["Current", current], ["Proposed", proposed]]) {
    if (!document) continue;
    const item = element("div");
    item.append(element("h3", label));
    const content = element("pre", stringifyWorkbenchJson(document, 2));
    content.tabIndex = 0;
    item.append(content);
    columns.push(item);
  }
  return columns;
}

function sharingReviewItems(current, proposed) {
  const rows = [];
  function append(label, value, notes = []) {
    const body = element("dd");
    body.append(value);
    if (notes.length) body.append(element("p", notes.join(" · ")));
    rows.push(element("dt", label), body);
  }
  function command(label, { argv, env, timeout_seconds: timeout }, trigger) {
    const notes = [trigger];
    if (env?.length) notes.push("Environment names · " + env.join(", "));
    if (timeout != null) notes.push("Timeout · " + timeout + "s");
    append(label, element("code", stringifyWorkbenchJson(argv)), notes);
  }
  if (!current || stringifyWorkbenchJson(current.layout) !== stringifyWorkbenchJson(proposed.layout)) {
    append("Layout", proposed.layout?.split_view ? "Split view" : "Focused agent");
  }
  for (const assignment of proposed.assignments ?? []) {
    append(assignment.name, element("code", stringifyWorkbenchJson(assignment.argv)));
  }
  for (const widget of proposed.widgets ?? []) {
    const definition = currentDefinition(proposed, widget);
    for (const source of definition?.sources ?? []) {
      if (source.kind !== "command") continue;
      const { interval_seconds: interval, on_runner_completion: onCompletion } = source.refresh ?? {};
      const trigger = interval != null ? "Every " + interval + "s" + (onCompletion ? " and on runner completion" : "")
        : onCompletion ? "On runner completion" : "Manual refresh";
      command(widget.name + " · " + source.id, source.command, trigger);
    }
    for (const action of definition?.actions ?? []) {
      if (action.kind === "command") {
        command(widget.name + " · " + action.label, action.command, action.run_in_runner ? "Manual runner launch" : "Manual action");
      }
    }
  }
  return rows;
}

function renderSharingReview() {
  const { create, preview, choices, sourceLabel, destinationLabel } = sharingReview;
  byId("sharing-reviewed-source").textContent = sourceLabel;
  byId("sharing-reviewed-destination").textContent = destinationLabel;
  const conflicts = preview.conflicts ?? [];
  const target = create ? preview.incoming : preview.proposed;
  const commandCount = target.assignments?.length ?? 0;
  const widgetCount = target.widgets?.length ?? 0;
  const templateCount = target.templates?.length ?? 0;
  byId("sharing-review").hidden = false;
  byId("sharing-summary").textContent =
    target.name + " · " + commandCount + (commandCount === 1 ? " launch assignment" : " launch assignments") +
    " · " + widgetCount + (widgetCount === 1 ? " widget" : " widgets") +
    " · " + templateCount + (templateCount === 1 ? " template" : " templates") +
    (create ? " · " + preview.root_dir : "") + (preview.linked ? " · Linked to repository" : "");
  const reviewItems = sharingReviewItems(preview.current, target);
  byId("sharing-review-items").replaceChildren(...reviewItems);
  byId("sharing-review-proposed").hidden = reviewItems.length === 0;
  byId("sharing-comparison").replaceChildren(...compareDocuments(preview.current, target));
  byId("apply-sharing").disabled = Boolean(conflicts.length);
  byId("apply-sharing").dataset.agentAction = create ? "sharing.apply_creation" : "sharing.apply_import";
  byId("apply-sharing").textContent = create ? "Create reviewed workspace" : "Apply reviewed import";
  byId("resolve-sharing").hidden = conflicts.length === 0;
  byId("sharing-conflicts").replaceChildren(...conflicts.map((conflict, index) => {
    const field = element("fieldset");
    field.className = "import-conflict";
    field.append(element("legend", conflict.path));
    const pair = element("div");
    pair.className = "sharing-conflict-choices";
    for (const [value, label] of [["local", "Keep local"], ["incoming", "Use incoming"]]) {
      const radio = element("input");
      radio.type = "radio";
      radio.name = "conflict-choice-" + index;
      radio.value = value;
      radio.checked = choices[conflict.path] === value;
      radio.addEventListener("change", () => { choices[conflict.path] = value; });
      const option = element("label");
      option.className = "checkbox";
      option.append(radio, document.createTextNode(" " + label));
      const column = element("div");
      column.append(option, element("pre", conflict[value] ?? "No value"));
      pair.append(column);
    }
    const base = element("details");
    base.append(element("summary", "Previous shared value"), element("pre", conflict.base ?? "No value"));
    field.append(pair, base);
    return field;
  }));
  byId("sharing-status").textContent = conflicts.length ? "A choice is required for each conflict." :
    create ? "Review complete. Create the proposed workspace." : "Review complete. Apply the proposed workspace settings.";
}
function applyImportFields(review) {
  const { preview, choices } = review;
  if (preview.workspace_id !== session.workspaceId) throw new Error("The workspace changed. Preview the import again.");
  return {
    workspace_id: preview.workspace_id, revision: preview.revision, incoming: preview.incoming,
    linked: preview.linked, resolutions: choices,
  };
}
on("resolve-sharing", "click", (event) => {
  const isCurrent = captureSharingView(sharingTarget, true);
  void inSharing(event.currentTarget, async () => {
    const review = sharingReview;
    if (!review?.preview.conflicts.every(({ path }) => Object.hasOwn(review.choices, path))) {
      throw new Error("Choose a local or incoming value for each conflict.");
    }
    try {
      const resolved = await actionRpc("sharing.resolve_import", applyImportFields(review), "WorkspaceImportPreview");
      if (!isCurrent()) return;
      review.preview = resolved;
      renderSharingReview();
      if (document.activeElement === byId("sharing-status")) byId("apply-sharing").focus();
    } catch (error) {
      if (!isCurrent()) return;
      if (error.code === "invalid_request") {
        clearSharingReview(true);
        throw new Error("The workspace or repository changed. Preview the import again.");
      }
      throw error;
    }
  }, "Reviewing resolutions…");
});
on("apply-sharing", "click", (event) => {
  void inSharing(event.currentTarget, async () => {
    const review = sharingReview;
    if (!review || review.preview.conflicts?.length) throw new Error("Review the proposed changes before applying the import.");
    if (review.create) {
      const isCurrent = captureSharingView(sharingTarget, true);
      const opening = sharingOpening;
      const sectionIsCurrent = captureSettingsSectionVisit("sharing");
      try {
        const workspace = await actionRpc("sharing.apply_creation", { preview: review.preview }, "WorkbenchCreated");
        if (!isCurrent()) return;
        clearSharingReview();
        await chooseWorkspace(workspace.id);
        if (!sectionIsCurrent() || sharingOpening !== opening || session.workspaceId !== workspace.id) return;
        if (!sharingTarget) sharingBack = { section: "widgets", control: byId("open-settings-sharing") };
        sharingTarget = workspace.id;
        void showSettings("sharing");
        byId("sharing-target").options[0].disabled = false;
        byId("sharing-export-workspace").textContent = sharingWorkspaceLabel(workspace.id);
        byId("export-workspace").disabled = false;
        byId("sharing-status").textContent = "Workspace created from the reviewed settings.";
        byId("sharing-preview").focus();
      } catch (error) {
        if (!isCurrent()) return;
        if (error.code === "invalid_request") {
          clearSharingReview(true);
          throw new Error("Review the workspace and repository configuration again before creating it.");
        }
        throw error;
      }
      return;
    }
    const target = review.preview.workspace_id;
    const isCurrent = captureSharingView(target, true);
    let result;
    try {
      result = await execute("sharing.apply_import", {
        ...applyImportFields(review),
        expected_assignments: review.preview.current.assignments,
      });
    } catch (error) {
      if (!isCurrent()) return;
      if (error.code === "invalid_request" && review.preview.linked) {
        clearSharingReview(true);
        throw new Error("Repository configuration changed. Preview the import again.");
      }
      throw error;
    }
    const conflict = result.WorkbenchConflict;
    const state = conflict ?? rpc(result, "Workbench");
    recordSettings(target, state);
    if (!isCurrent()) return;
    clearSharingReview(true);
    if (conflict) throw new Error("Workspace settings changed. Preview the import again.");
    if (!sharingPreservesSettingsDraft) replaceSettingsDraft(cachedSettingsState(target));
    else recordSettingsConflict(state);
    const canShowFeedback = captureSharingView(target, true);
    await refreshWorkspace(true);
    if (!canShowFeedback()) return;
    byId("sharing-status").textContent = "Workspace settings imported.";
    void refreshRepoStatus(target, canShowFeedback);
  }, "Applying reviewed import…");
});

function eligibleAgentPanes(workspace = session.activeWorkspace) {
  return workspace?.panes.filter(({ role, status }) => role === "agent" && typeof status === "string") ?? [];
}

function paneOptions(panes) {
  return panes.map((pane, index) => [pane.id, paneSessionName(pane) ?? (pane.launch_preset ?? "Agent") + " " + (index + 1)]);
}

function fillSelect(select, options, preferred = select.value) {
  const signature = JSON.stringify(options);
  if (select.dataset.options !== signature) {
    select.dataset.options = signature;
    select.replaceChildren(...options.map(([value, label, disabled]) => {
      const option = new Option(label, value);
      option.disabled = Boolean(disabled);
      return option;
    }));
  }
  select.value = options.some(([value]) => value === preferred) ? preferred : options[0]?.[0] ?? "";
}

function resetAgentPicker(id) {
  const control = byId(id);
  delete control.dataset.unavailableAgent;
  control.value = "";
}

function updateAgentPicker(id, options, placeholder = "Choose an Agent terminal") {
  const control = byId(id);
  const prior = control.value;
  if (prior) {
    if (options.some(([pane]) => pane === prior)) delete control.dataset.unavailableAgent;
    else control.dataset.unavailableAgent = control.selectedOptions[0]?.textContent ?? prior;
  }
  const unavailable = control.dataset.unavailableAgent;
  fillSelect(control, [["", unavailable ? unavailable + " · unavailable" : placeholder, true], ...options], prior);
  return Boolean(control.value);
}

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
  const statuses = session.activeWorkspace.external_statuses;
  const parent = byId("clear-status-controls");
  stableList(parent, JSON.stringify(statuses), () => {
    const clear = (source, label) => {
      const control = button(label, () => clearWorkspaceStatus(source), "status.clear", "close");
      control.dataset.focusKey = source ?? "";
      return control;
    };
    return statuses.length
      ? [...statuses.map(({ source, label }) => clear(source, "Clear " + label + " · " + source)), clear(null, "Clear all external statuses")]
      : [element("p", "No external status has been published.")];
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

const journalReplays = new Map();
let journal;
let journalSelection;
function isCurrentJournal(view) {
  return view === journal && view.workspace === session.workspaceId &&
    view.generation === session.workspaceGeneration && byId("workspace-journal").open;
}
function renderJournal(view) {
  const list = byId("journal-list");
  const { cursor, entries } = view.replay;
  const rows = entries.slice().reverse().map((entry) => {
    const [kind, data] = activityKind(entry);
    return {
      entry, kind, data,
      key: JSON.stringify([cursor?.epoch, entry.seq]),
      canOpen: Boolean(data?.pane_id && paneSummary(data.pane_id)),
    };
  });
  const active = document.activeElement;
  const focusedRow = list.contains(active) && active.matches("button");
  const signature = JSON.stringify([view.workspace, rows.map(({ key, canOpen }) => [key, canOpen])]);
  stableList(list, signature, () => rows.map((row) => activityRow(view, row)),
    "button", rows.length ? list : byId("refresh-journal"));
  if (active === list && !rows.length) byId("refresh-journal").focus();
  const replacement = document.activeElement;
  if (focusedRow && replacement !== active && list.contains(replacement) && replacement.matches("button")) {
    replacement.scrollIntoView({ block: "nearest" });
  }
}
function journalReplay(workspace) {
  let replay = journalReplays.get(workspace);
  if (!replay) {
    replay = { cursor: null, entries: [], seed: null };
    journalReplays.set(workspace, replay);
  }
  return replay;
}
async function readJournalPage(workspace, after) {
  const page = await actionRpc("workspace.activity", { workspace_id: workspace, after }, "Activity");
  if (page.workspace_id !== workspace || !page.cursor) throw new Error("Unexpected workspace activity response. Try again.");
  return page;
}
function seedJournalCursor(workspace, replay) {
  replay.seed ??= readJournalPage(workspace, null).then(({ cursor }) => {
    replay.cursor = cursor;
    return cursor;
  }).finally(() => { replay.seed = null; });
  return replay.seed;
}
function observeJournalWorkspace(workspace) {
  const replay = journalReplay(workspace);
  if (!replay.cursor && !replay.seed) {
    void seedJournalCursor(workspace, replay).catch(() => {
      // A later observation or an explicit Activity read can retry.
    });
  }
}
function showJournal() {
  if (!session.workspaceId) return;
  const replay = journalReplay(session.workspaceId);
  journal = { workspace: session.workspaceId, generation: session.workspaceGeneration, replay, loading: false };
  delete byId("journal-list").dataset.signature;
  renderJournal(journal);
  byId("journal-status").textContent = "Loading workspace activity…";
  showDialog("workspace-journal");
  void refreshJournal();
}
on("open-activity", "click", showJournal);
on("refresh-journal", "click", () => void refreshJournal());
async function refreshJournal() {
  const expected = journal;
  if (!expected || !isCurrentJournal(expected) || expected.loading) return;
  const { replay } = expected;
  expected.loading = true;
  try {
    const replayFromBaseline = Boolean(replay.cursor || replay.seed);
    if (!replay.cursor) await seedJournalCursor(expected.workspace, replay);
    if (!isCurrentJournal(expected)) return;
    let gap = false;
    if (replayFromBaseline) {
      const page = await readJournalPage(expected.workspace, replay.cursor);
      if (!isCurrentJournal(expected)) return;
      gap = page.gap;
      replay.cursor = page.cursor;
      replay.entries = [...(gap ? [] : replay.entries), ...page.entries].slice(-250);
    }
    renderJournal(expected);
    byId("journal-status").textContent = gap ? "Earlier activity is no longer available. Showing the latest retained entries." :
      !replay.entries.length ? "This workspace has no recorded activity." : "";
  } catch (error) {
    if (isCurrentJournal(expected)) byId("journal-status").textContent = error.message;
  } finally { expected.loading = false; }
}
function describeActivity(kind, data) {
  switch (kind) {
    case "AgentOutput": return "Agent output · Row " + (data.abs_row + 1);
    case "Agent": return "Agent state · " + data.state.replaceAll("_", " ");
    case "Command": return roleLabels[data.role] + " command · exit " + data.exit_code;
    case "Exit": return roleLabels[data.role] + " exited" + (data.exit_code == null ? "" : " · exit " + data.exit_code);
    case "Ports": return "Bound ports · " + data.bound;
    case "Containers": return "Containers · " + data.total + " total, " + data.unhealthy + " unhealthy";
    case "Git": return "Git status changed";
    case "External": return "External status · " + data.level;
    case "ExternalCleared": return "External status cleared";
    default: return "Workspace updated";
  }
}

const recapCursors = new Map();
let recapVisit;
function recapCursorKey(workspace) {
  return "daedalus.browser.recap." + workspace;
}
function recapCursor(workspace) {
  if (recapCursors.has(workspace)) return recapCursors.get(workspace);
  try {
    const cursor = JSON.parse(storageGet(localStorage, recapCursorKey(workspace)));
    if (typeof cursor?.epoch === "string" && Number.isSafeInteger(cursor.seq) && cursor.seq >= 0) return cursor;
  } catch { /* An unreadable cursor can be re-established on this visit. */ }
  return null;
}
function isCurrentRecap(visit) {
  return recapVisit === visit && session.activeWorkspace?.id === visit.workspace && session.workspaceId === visit.workspace &&
    session.workspaceGeneration === visit.generation && session.daemonEpoch === visit.epoch && !document.hidden && document.hasFocus();
}
function syncWorkspaceRecap(workspace) {
  const section = byId("workspace-recap");
  if (!workspace || workspace.id !== session.workspaceId) {
    recapVisit = null;
    section.hidden = true;
    return;
  }
  if (document.hidden || !document.hasFocus()) {
    recapVisit = null;
    section.hidden = section.dataset.workspace !== workspace.id;
    return;
  }
  if (!recapVisit || !isCurrentRecap(recapVisit)) {
    recapVisit = { workspace: workspace.id, generation: session.workspaceGeneration, epoch: session.daemonEpoch,
      cursor: recapCursor(workspace.id), initial: true, loading: false, nextRead: 0, updates: 0 };
    byId("workspace-recap-entries").replaceChildren();
    byId("workspace-recap-status").textContent = "Reading workspace activity…";
    section.dataset.workspace = workspace.id;
    section.hidden = false;
  }
  if (!recapVisit.loading && performance.now() >= recapVisit.nextRead) void refreshWorkspaceRecap(recapVisit);
}
async function refreshWorkspaceRecap(visit) {
  visit.loading = true;
  try {
    const first = !visit.cursor;
    const replay = journalReplay(visit.workspace);
    // Both surfaces can share the first read. Each advances its own cursor afterwards.
    const page = first ? {
      cursor: replay.cursor ?? await seedJournalCursor(visit.workspace, replay), entries: [], gap: false,
    } : await readJournalPage(visit.workspace, visit.cursor);
    if (!isCurrentRecap(visit)) return;
    if (visit.initial || page.gap) {
      renderWorkspaceRecap(visit, page, first);
      visit.updates = 0;
    } else {
      visit.updates += page.entries.length;
    }
    visit.initial = false;
    visit.cursor = page.cursor;
    recapCursors.set(visit.workspace, page.cursor);
    storageSet(localStorage, recapCursorKey(visit.workspace), JSON.stringify(page.cursor));
    byId("workspace-recap-status").textContent = visit.updates ? "New activity · " + visit.updates + " updates" : "";
  } catch {
    if (isCurrentRecap(visit)) byId("workspace-recap-status").textContent = "Activity unavailable · will retry";
  } finally {
    visit.loading = false;
    visit.nextRead = performance.now() + 5000;
  }
}
function activityKind(entry) {
  return typeof entry.kind === "string" ? [entry.kind, {}] : Object.entries(entry.kind)[0];
}
function describeRecap(kind, data) {
  if (kind === "AgentOutput") return "Agent pane produced output";
  if (kind === "Agent") return ({
    idle: "Agent became idle", thinking: "Agent started thinking",
    waiting_for_approval: "Check agent · approval signal", error: "Agent reported an error",
  })[data.state] ?? describeActivity(kind, data);
  if (kind === "Ports") return "Ports changed · " + data.bound + " bound";
  if (kind === "Exit") return roleLabels[data.role] + " exited" + (data.exit_code == null ? "" : " · code " + data.exit_code);
  if (kind === "Containers") return "Containers · " + data.total + " reported, " + data.unhealthy + " unhealthy";
  return describeActivity(kind, data);
}
function renderWorkspaceRecap(visit, { entries, gap }, first) {
  const latest = entries.slice().reverse().map(activityKind);
  const output = latest.find(([kind]) => kind === "AgentOutput");
  const rows = gap ? [element("li", "Update gap · partial history")] : [];
  const seen = new Set();
  for (const [kind, data] of [...(output ? [output] : []), ...latest.filter(([kind]) => kind !== "AgentOutput")]) {
    const label = describeRecap(kind, data);
    const key = JSON.stringify([label, data.pane_id]);
    if (seen.has(key)) continue;
    seen.add(key);
    const item = element("li");
    if (data.pane_id && paneSummary(data.pane_id)) {
      const opener = button(label, () => {
        if (isCurrentRecap(visit)) openRecordedActivity(visit.workspace, kind, data);
      }, "terminal.scrollback");
      opener.className = "rail-icon";
      opener.dataset.icon = "activity";
      item.append(opener);
    } else {
      item.textContent = label;
    }
    rows.push(item);
    if (seen.size === 4) break;
  }
  if (!rows.length) rows.push(element("li", first ? "First visit" : "No changes observed while away"));
  byId("workspace-recap-entries").replaceChildren(...rows);
}
function activityRow(view, { entry, kind, data, key, canOpen }) {
  const item = element("li");
  const time = element("time", new Date(entry.at_ms).toLocaleString());
  time.dateTime = new Date(entry.at_ms).toISOString();
  item.append(time, document.createTextNode(" · " + describeActivity(kind, data)));
  if (canOpen) {
    const action = button(kind === "AgentOutput" ? "View recorded output" : "Focus terminal", () => {
      if (!isCurrentJournal(view) || !paneSummary(data.pane_id)) return;
      byId("workspace-journal").close();
      openRecordedActivity(view.workspace, kind, data);
    }, "terminal.scrollback");
    action.dataset.focusKey = key;
    item.append(document.createTextNode(" "), action);
  }
  return item;
}
function openRecordedActivity(workspace, kind, data) {
  if (workspace !== session.workspaceId || !paneSummary(data.pane_id)) return;
  showTerminalSurface();
  setPane(data.pane_id);
  journalSelection = kind === "AgentOutput" ? {
    target: data.pane_id, row: data.abs_row, history: data.history_generation,
    isCurrent: captureTerminalNavigation(workspace),
  } : null;
  void applyJournalSelection();
  focusTerminalCapture();
}
async function applyJournalSelection() {
  const selected = journalSelection;
  if (!selected) return;
  if (!selected.isCurrent() || selected.target !== session.paneId) {
    journalSelection = null;
    return;
  }
  const grid = currentTerminalGrid();
  if (!grid) return;
  journalSelection = null;
  if (selected.history !== grid.history_generation) {
    announce("The terminal no longer retains that output.", true);
    return;
  }
  const isCurrent = () => selected.isCurrent() && session.paneId === selected.target && currentTerminalGrid()?.history_generation === selected.history;
  const showing = showTerminalRow(selected.row, isCurrent, true);
  const historyRequestIsCurrent = captureTerminalHistoryRequest();
  if (!(await showing) || !isCurrent() || !historyRequestIsCurrent()) return;
  const row = screen.querySelector('[data-row="' + selected.row + '"]');
  if (row) {
    const bounds = row.getBoundingClientRect();
    viewport.scrollTop += bounds.top - viewport.getBoundingClientRect().top -
      (viewport.clientHeight - bounds.height) / 2;
  }
}
document.addEventListener("workbench:grid", applyJournalSelection);
document.addEventListener("workbench:pane", () => {
  if (journalSelection && !journalSelection.isCurrent()) journalSelection = null;
});
document.addEventListener("workbench:workspace", ({ detail }) => {
  if (detail?.id === session.workspaceId && session.workspaceId) observeJournalWorkspace(session.workspaceId);
  syncWorkspaceRecap(detail);
  if (journal && byId("workspace-journal").open) {
    if (isCurrentJournal(journal)) renderJournal(journal);
    else byId("workspace-journal").close();
  }
});
document.addEventListener("visibilitychange", () => syncWorkspaceRecap(session.activeWorkspace));
window.addEventListener("focus", () => syncWorkspaceRecap(session.activeWorkspace));
window.addEventListener("blur", () => { recapVisit = null; });

export {
  clearSharingReview, eligibleAgentPanes, fillSelect, paneOptions, resetAgentPicker, resetStatusEditor,
  showSharing, syncWorkspaceRecap, updateAgentPicker,
};
