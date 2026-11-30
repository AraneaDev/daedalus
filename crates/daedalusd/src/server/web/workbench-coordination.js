"use strict";

let sharingTarget;
let sharingReview;
let sharingGeneration = 0;
let sharingOpening = 0;
function syncSharingControls() {
  const create = valueOf("sharing-target") === "new";
  const repository = document.querySelector('input[name="sharing-source"]:checked').value === "repo";
  byId("sharing-new-root").hidden = !create;
  byId("sharing-root").required = create;
  byId("sharing-file").hidden = repository;
  byId("sharing-file").labels[0].hidden = repository;
  byId("sharing-file").required = !repository;
  byId("sharing-linked-label").hidden = !repository;
  byId("sharing-preview").dataset.agentAction = create ? "sharing.preview_creation" : "sharing.preview_import";
}
function clearSharingReview() {
  sharingGeneration++;
  sharingReview = null;
  byId("sharing-review").hidden = true;
  byId("sharing-status").textContent = "";
  byId("sharing-conflicts").replaceChildren();
  byId("sharing-comparison").replaceChildren();
}
async function showSharing() {
  sharingOpening++;
  sharingTarget = workspaceId;
  byId("sharing-form").reset();
  byId("sharing-target").options[0].disabled = !sharingTarget;
  setValue("sharing-target", sharingTarget ? "current" : "new");
  byId("export-workspace").disabled = !sharingTarget;
  byId("export-workspace").title = sharingTarget ? "" : "Open a workspace to export its settings.";
  byId("sharing-repo-status").textContent = sharingTarget ? "Checking repository configuration…" : "";
  clearSharingReview();
  syncSharingControls();
  showDialog("sharing");
  if (sharingTarget) await refreshRepoStatus(sharingTarget);
}
function captureSharingView(target, reviewScoped = false) {
  const opening = sharingOpening;
  const generation = sharingGeneration;
  const selection = workspaceGeneration;
  return () => byId("sharing").open && sharingTarget === target && workspaceId === target &&
    sharingOpening === opening && workspaceGeneration === selection && (!reviewScoped || sharingGeneration === generation);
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
on("open-sharing", "click", () => void showSharing());
on("sharing-form", "input", () => {
  clearSharingReview();
  syncSharingControls();
});
on("export-workspace", "click", (event) => {
  void inDialog("sharing", "sharing-status", event.currentTarget, async () => {
    if (!sharingTarget || sharingTarget !== workspaceId) throw new Error("Open Sharing in the workspace you want to export.");
    const text = await actionRpc("sharing.export", { workspace_id: sharingTarget }, "WorkbenchToml");
    downloadToml(text, "daedalus-workspace.toml");
  });
});
on("sharing-form", "submit", (event) => {
  event.preventDefault();
  const data = new FormData(event.currentTarget);
  clearSharingReview();
  const generation = sharingGeneration;
  void inDialog("sharing", "sharing-status", event.submitter, async () => {
    const repository = data.get("sharing-source") === "repo";
    const source = repository ? "Repo" : { Text: await readTomlFile(byId("sharing-file"), "Choose a workspace TOML file.") };
    const linked = repository && byId("sharing-linked").checked;
    const create = valueOf("sharing-target") === "new";
    let preview;
    if (create) {
      const root = valueOf("sharing-root").trim();
      if (!root) throw new Error("Enter the directory on the daemon host.");
      preview = await actionRpc("sharing.preview_creation", { root_dir: root, source, linked }, "WorkspaceCreationPreview");
    } else {
      if (!sharingTarget || sharingTarget !== workspaceId) throw new Error("Open Sharing in the workspace you want to update.");
      preview = await actionRpc("sharing.preview_import", { workspace_id: sharingTarget, source, linked }, "WorkspaceImportPreview");
    }
    if (generation !== sharingGeneration) return;
    sharingReview = { create, preview, choices: Object.create(null) };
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
function renderSharingReview() {
  const { create, preview, choices } = sharingReview;
  const conflicts = preview.conflicts ?? [];
  const target = create ? preview.incoming : preview.proposed;
  const commandCount = target.assignments?.length ?? 0;
  const widgetCount = target.widgets?.length ?? 0;
  byId("sharing-review").hidden = false;
  byId("sharing-summary").textContent =
    target.name + " · " + commandCount + (commandCount === 1 ? " launch assignment" : " launch assignments") +
    " · " + widgetCount + (widgetCount === 1 ? " widget" : " widgets") +
    (create ? " · " + preview.root_dir : "") + (preview.linked ? " · Linked to repository" : "");
  byId("sharing-comparison").replaceChildren(...compareDocuments(preview.current, target));
  byId("apply-sharing").disabled = Boolean(conflicts.length);
  byId("apply-sharing").dataset.agentAction = create ? "sharing.apply_creation" : "sharing.apply_import";
  byId("apply-sharing").textContent = create ? "Create reviewed workspace" : "Apply reviewed import";
  byId("resolve-sharing").hidden = conflicts.length === 0;
  byId("sharing-conflicts").replaceChildren(...conflicts.map((conflict, index) => {
    const field = element("fieldset");
    field.className = "import-conflict";
    field.append(element("legend", conflict.path));
    const base = element("details");
    base.append(element("summary", "Previous shared value"), element("pre", conflict.base ?? "No value"));
    field.append(base);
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
      field.append(option, element("pre", conflict[value] ?? "No value"));
    }
    return field;
  }));
  byId("sharing-status").textContent = conflicts.length ? "A choice is required for each conflict." :
    create ? "Review complete. Create the proposed workspace." : "Review complete. Apply the proposed workspace settings.";
}
function applyImportFields(review) {
  const { preview, choices } = review;
  if (preview.workspace_id !== workspaceId) throw new Error("The workspace changed. Preview the import again.");
  return {
    workspace_id: preview.workspace_id, revision: preview.revision, incoming: preview.incoming,
    linked: preview.linked, resolutions: choices,
  };
}
on("resolve-sharing", "click", (event) => {
  void inDialog("sharing", "sharing-status", event.currentTarget, async () => {
    const review = sharingReview;
    if (!review?.preview.conflicts.every(({ path }) => Object.hasOwn(review.choices, path))) {
      throw new Error("Choose a local or incoming value for each conflict.");
    }
    try {
      const resolved = await actionRpc("sharing.resolve_import", applyImportFields(review), "WorkspaceImportPreview");
      if (review !== sharingReview) return;
      review.preview = resolved;
      renderSharingReview();
      byId("apply-sharing").focus();
    } catch (error) {
      if (error.code === "invalid_request") {
        clearSharingReview();
        throw new Error("The workspace or repository changed. Preview the import again.");
      }
      throw error;
    }
  });
});
on("apply-sharing", "click", (event) => {
  void inDialog("sharing", "sharing-status", event.currentTarget, async () => {
    const review = sharingReview;
    if (!review || review.preview.conflicts?.length) throw new Error("Review the proposed changes before applying the import.");
    if (review.create) {
      try {
        const workspace = await actionRpc("sharing.apply_creation", { preview: review.preview }, "WorkbenchCreated");
        clearSharingReview();
        await chooseWorkspace(workspace.id);
        sharingTarget = workspace.id;
        byId("sharing-target").options[0].disabled = false;
        byId("export-workspace").disabled = false;
        byId("sharing-status").textContent = "Workspace created from the reviewed settings.";
      } catch (error) {
        if (error.code === "invalid_request") {
          clearSharingReview();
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
        clearSharingReview();
        throw new Error("Repository configuration changed. Preview the import again.");
      }
      throw error;
    }
    const conflict = result.WorkbenchConflict;
    recordSettings(target, conflict ?? rpc(result, "Workbench"));
    if (!isCurrent()) return;
    clearSharingReview();
    if (conflict) throw new Error("Workspace settings changed. Preview the import again.");
    const canShowFeedback = captureSharingView(target, true);
    await refreshWorkspace(true);
    if (!canShowFeedback()) return;
    byId("sharing-status").textContent = "Workspace settings imported.";
    void refreshRepoStatus(target, canShowFeedback);
  });
});

function eligibleAgentPanes(workspace = activeWorkspace) {
  return workspace?.panes.filter(({ role, status }) => role === "agent" && typeof status === "string") ?? [];
}

function paneOptions(panes) {
  return panes.map(({ id, launch_preset: preset }, index) => [id, (preset ?? "Agent") + " " + (index + 1)]);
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

function updateAgentPicker(id, panes) {
  const control = byId(id);
  const prior = control.value;
  const options = paneOptions(panes);
  if (prior) {
    if (options.some(([pane]) => pane === prior)) delete control.dataset.unavailableAgent;
    else control.dataset.unavailableAgent = control.selectedOptions[0]?.textContent ?? prior;
  }
  const unavailable = control.dataset.unavailableAgent;
  fillSelect(control, [["", unavailable ? unavailable + " · unavailable" : "Choose an Agent terminal", true], ...options], prior);
  return Boolean(control.value);
}

let statusTarget;
on("open-status-editor", "click", () => {
  statusTarget = { workspace: workspaceId, generation: workspaceGeneration };
  byId("publish-status-form").reset();
  resetAgentPicker("status-agent-pane");
  byId("status-editor-feedback").textContent = "";
  renderStatusEditor();
  swapDialog("workspace-menu", "status-editor");
});
function renderStatusEditor() {
  if (statusTarget?.workspace !== workspaceId || !activeWorkspace) return;
  renderStatusAgentPicker(activeWorkspace);
  const statuses = activeWorkspace.external_statuses;
  const parent = byId("clear-status-controls");
  stableList(parent, JSON.stringify(statuses), () => {
    const clear = (source, label) => button(label, (event) => {
      void inDialog("status-editor", "status-editor-feedback", event.currentTarget, async () => {
        if (statusTarget?.workspace !== workspaceId) throw new Error("Open this form in the workspace that owns the status.");
        await execute("status.clear", { workspace_id: statusTarget.workspace, source });
        await refreshWorkspace(true);
        renderStatusEditor();
        byId("status-editor-feedback").textContent = "Status cleared.";
      }).finally(updateStatusAgentSubmit);
    }, "status.clear");
    return statuses.length
      ? [...statuses.map(({ source, label }) => clear(source, "Clear " + label + " · " + source)), clear(null, "Clear all external statuses")]
      : [element("p", "No external status has been published.")];
  });
}
function renderStatusAgentPicker(workspace) {
  updateAgentPicker("status-agent-pane", eligibleAgentPanes(workspace));
  updateStatusAgentSubmit();
}
function updateStatusAgentSubmit() {
  byId("submit-agent-state").disabled = statusTarget?.workspace !== workspaceId ||
    statusTarget?.generation !== workspaceGeneration || !valueOf("status-agent-pane") ||
    Boolean(byId("status-editor").dataset.busy);
}
on("status-agent-pane", "change", () => {
  if (statusTarget?.workspace === workspaceId) renderStatusAgentPicker(activeWorkspace);
});
on("publish-status-form", "submit", (event) => {
  event.preventDefault();
  void inDialog("status-editor", "status-editor-feedback", event.submitter, async () => {
    if (statusTarget?.workspace !== workspaceId) throw new Error("Open this form in the workspace that owns the status.");
    await execute("status.publish", {
      workspace_id: statusTarget.workspace, source: valueOf("external-status-source").trim(), level: valueOf("external-status-level"),
      label: valueOf("external-status-label").trim(), detail: valueOf("external-status-detail").trim() || null,
    });
    await refreshWorkspace(true);
    renderStatusEditor();
    byId("status-editor-feedback").textContent = "Status published.";
  }).finally(updateStatusAgentSubmit);
});
on("agent-state-form", "submit", (event) => {
  event.preventDefault();
  const view = statusTarget;
  const pane = valueOf("status-agent-pane");
  const state = valueOf("status-agent-state");
  const isCurrent = () => view && statusTarget === view && workspaceId === view.workspace &&
    workspaceGeneration === view.generation &&
    byId("status-editor").open;
  void inDialog("status-editor", "status-editor-feedback", null, async () => {
    updateStatusAgentSubmit();
    try {
      if (!isCurrent()) return;
      if (!eligibleAgentPanes().some(({ id }) => id === pane)) throw new Error("Select an available agent terminal.");
      const workspace = await actionRpc("workspace.state", { workspace_id: view.workspace }, "WorkspaceResolved");
      if (!isCurrent() || workspace.id !== view.workspace) return;
      renderStatusAgentPicker(workspace);
      if (valueOf("status-agent-pane") !== pane || !eligibleAgentPanes(workspace).some(({ id }) => id === pane)) {
        throw new Error("Select an available agent terminal.");
      }
      await execute("status.set_agent", { pane_id: pane, state });
      await refreshWorkspace(true);
      if (isCurrent()) byId("status-editor-feedback").textContent = "Agent state updated.";
    } catch (error) {
      if (isCurrent()) throw error;
    }
  }).finally(updateStatusAgentSubmit);
});
document.addEventListener("workbench:workspace", () => {
  if (byId("status-editor").open) {
    renderStatusEditor();
    updateStatusAgentSubmit();
  }
});

const journalReplays = new Map();
let journal;
let journalSelection;
function isCurrentJournal(view) {
  return view === journal && view.workspace === workspaceId &&
    view.generation === workspaceGeneration && byId("workspace-journal").open;
}
function renderJournal(view) {
  byId("journal-list").replaceChildren(...view.replay.entries.slice().reverse().map((entry) => activityRow(view, entry)));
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
  if (!workspaceId) return;
  const replay = journalReplay(workspaceId);
  journal = { workspace: workspaceId, generation: workspaceGeneration, replay, loading: false };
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
    case "AgentOutput": return "Agent output";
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
function activityRow(view, entry) {
  const [kind, data] = typeof entry.kind === "string" ? [entry.kind, {}] : Object.entries(entry.kind)[0];
  const item = element("li");
  const time = element("time", new Date(entry.at_ms).toLocaleString());
  time.dateTime = new Date(entry.at_ms).toISOString();
  item.append(time, document.createTextNode(" · " + describeActivity(kind, data)));
  if (data?.pane_id && paneSummary(data.pane_id)) {
    item.append(document.createTextNode(" "), button(kind === "AgentOutput" ? "View recorded output" : "Focus terminal", () => {
      if (!isCurrentJournal(view) || !paneSummary(data.pane_id)) return;
      byId("workspace-journal").close();
      setPane(data.pane_id);
      journalSelection = kind === "AgentOutput" ? {
        target: data.pane_id, row: data.abs_row, history: data.history_generation,
        isCurrent: captureTerminalNavigation(view.workspace),
      } : null;
      void applyJournalSelection();
      focusTerminalCapture();
    }, "terminal.scrollback"));
  }
  return item;
}
async function applyJournalSelection() {
  const selected = journalSelection;
  if (!selected) return;
  if (!selected.isCurrent() || selected.target !== paneId) {
    journalSelection = null;
    return;
  }
  const grid = terminal.grid;
  if (!grid) return;
  journalSelection = null;
  if (selected.history !== grid.history_generation) {
    announce("The terminal no longer retains that output.", true);
    return;
  }
  const bottom = grid.rows_data.at(-1)?.abs_row;
  if (bottom == null || selected.row > bottom || bottom - selected.row >= grid.scrollback_len + grid.rows) {
    announce("The terminal no longer retains that output.", true);
    return;
  }
  const showing = showTerminalRow(selected.row);
  const request = terminal.historyRequest;
  await showing;
  if (!selected.isCurrent() || paneId !== selected.target || request !== terminal.historyRequest ||
      terminal.grid?.history_generation !== selected.history) return;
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
  if (detail?.id === workspaceId && workspaceId) observeJournalWorkspace(workspaceId);
  if (journal && byId("workspace-journal").open && !isCurrentJournal(journal)) byId("workspace-journal").close();
});
