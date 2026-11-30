"use strict";

let sharingTarget;
let sharingReview;
let sharingGeneration = 0;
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
async function refreshRepoStatus(target) {
  try {
    const status = await actionRpc("sharing.repo_status", { workspace_id: target }, "WorkspaceRepoStatus");
    if (sharingTarget !== target || !byId("sharing").open) return;
    byId("sharing-repo-status").textContent = status === null ? "No workspace TOML found in this repository." :
      status ? "Repository configuration is available to review." : "Repository configuration is up to date.";
  } catch {
    byId("sharing-repo-status").textContent = "Repository configuration status is unavailable.";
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
    const content = element("pre", JSON.stringify(document, null, 2));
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
    let result;
    try {
      result = await execute("sharing.apply_import", {
        ...applyImportFields(review),
        expected_assignments: review.preview.current.assignments,
      });
    } catch (error) {
      if (error.code === "invalid_request" && review.preview.linked) {
        clearSharingReview();
        throw new Error("Repository configuration changed. Preview the import again.");
      }
      throw error;
    }
    if (result.WorkbenchConflict) {
      recordSettings(workspaceId, result.WorkbenchConflict);
      clearSharingReview();
      throw new Error("Workspace settings changed. Preview the import again.");
    }
    recordSettings(workspaceId, rpc(result, "Workbench"));
    clearSharingReview();
    await refreshWorkspace(true);
    byId("sharing-status").textContent = "Workspace settings imported.";
    if (sharingTarget) void refreshRepoStatus(sharingTarget);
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

let statusTarget;
on("open-status-editor", "click", () => {
  statusTarget = workspaceId;
  byId("publish-status-form").reset();
  byId("status-editor-feedback").textContent = "";
  renderStatusEditor();
  swapDialog("workspace-menu", "status-editor");
});
function renderStatusEditor() {
  if (statusTarget !== workspaceId || !activeWorkspace) return;
  const eligible = eligibleAgentPanes();
  const select = byId("status-agent-pane");
  fillSelect(select, paneOptions(eligible));
  byId("submit-agent-state").disabled = !eligible.length;
  const statuses = activeWorkspace.external_statuses;
  const parent = byId("clear-status-controls");
  stableList(parent, JSON.stringify(statuses), () => {
    const clear = (source, label) => button(label, (event) => {
      void inDialog("status-editor", "status-editor-feedback", event.currentTarget, async () => {
        if (statusTarget !== workspaceId) throw new Error("Open this form in the workspace that owns the status.");
        await execute("status.clear", { workspace_id: statusTarget, source });
        await refreshWorkspace(true);
        renderStatusEditor();
        byId("status-editor-feedback").textContent = "Status cleared.";
      });
    }, "status.clear");
    return statuses.length
      ? [...statuses.map(({ source, label }) => clear(source, "Clear " + label + " · " + source)), clear(null, "Clear all external statuses")]
      : [element("p", "No external status has been published.")];
  });
}
on("publish-status-form", "submit", (event) => {
  event.preventDefault();
  void inDialog("status-editor", "status-editor-feedback", event.submitter, async () => {
    if (statusTarget !== workspaceId) throw new Error("Open this form in the workspace that owns the status.");
    await execute("status.publish", {
      workspace_id: statusTarget, source: valueOf("external-status-source").trim(), level: valueOf("external-status-level"),
      label: valueOf("external-status-label").trim(), detail: valueOf("external-status-detail").trim() || null,
    });
    await refreshWorkspace(true);
    renderStatusEditor();
    byId("status-editor-feedback").textContent = "Status published.";
  });
});
on("agent-state-form", "submit", (event) => {
  event.preventDefault();
  void inDialog("status-editor", "status-editor-feedback", event.submitter, async () => {
    const pane = valueOf("status-agent-pane");
    if (statusTarget !== workspaceId || !eligibleAgentPanes().some(({ id }) => id === pane)) {
      throw new Error("Select an available agent terminal.");
    }
    await execute("status.set_agent", { pane_id: pane, state: valueOf("status-agent-state") });
    await refreshWorkspace(true);
    byId("status-editor-feedback").textContent = "Agent state updated.";
  });
});
document.addEventListener("workbench:workspace", () => {
  if (byId("status-editor").open) renderStatusEditor();
});

let journal;
let journalSelection;
function showJournal() {
  if (!workspaceId) return;
  journal = { workspace: workspaceId, cursor: null, entries: [], loading: false };
  byId("journal-list").replaceChildren();
  byId("journal-status").textContent = "Loading workspace activity…";
  showDialog("workspace-journal");
  void refreshJournal();
}
on("open-activity", "click", showJournal);
on("refresh-journal", "click", () => void refreshJournal());
async function refreshJournal() {
  const expected = journal;
  if (!expected || expected.workspace !== workspaceId || expected.loading) return;
  expected.loading = true;
  try {
    const page = await actionRpc("workspace.activity", { workspace_id: expected.workspace, after: expected.cursor }, "Activity");
    if (expected !== journal || expected.workspace !== workspaceId) return;
    expected.cursor = page.cursor;
    expected.entries = [...(page.gap ? [] : expected.entries), ...page.entries].slice(-250);
    byId("journal-list").replaceChildren(...expected.entries.slice().reverse().map(activityRow));
    byId("journal-status").textContent = page.gap ? "Earlier activity is no longer available. Showing the latest retained entries." :
      !expected.entries.length ? "This workspace has no recorded activity." : "";
  } catch (error) {
    if (expected === journal) byId("journal-status").textContent = error.message;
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
function activityRow(entry) {
  const [kind, data] = typeof entry.kind === "string" ? [entry.kind, {}] : Object.entries(entry.kind)[0];
  const item = element("li");
  const time = element("time", new Date(entry.at_ms).toLocaleString());
  time.dateTime = new Date(entry.at_ms).toISOString();
  item.append(time, document.createTextNode(" · " + describeActivity(kind, data)));
  if (data?.pane_id && paneSummary(data.pane_id)) {
    item.append(document.createTextNode(" "), button(kind === "AgentOutput" ? "View recorded output" : "Focus terminal", () => {
      byId("workspace-journal").close();
      journalSelection = kind === "AgentOutput" ? { target: data.pane_id, row: data.abs_row, history: data.history_generation } : null;
      setPane(data.pane_id);
      applyJournalSelection();
      focusTerminalCapture();
    }, "terminal.scrollback"));
  }
  return item;
}
async function applyJournalSelection() {
  const selected = journalSelection;
  const grid = terminal.grid;
  if (!selected || !grid || selected.target !== paneId) return;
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
  if (paneId !== selected.target || request !== terminal.historyRequest ||
      terminal.grid?.history_generation !== selected.history) return;
  const row = screen.querySelector('[data-row="' + selected.row + '"]');
  if (row) {
    const bounds = row.getBoundingClientRect();
    viewport.scrollTop += bounds.top - viewport.getBoundingClientRect().top -
      (viewport.clientHeight - bounds.height) / 2;
  }
}
document.addEventListener("workbench:grid", applyJournalSelection);
