import { readTomlFile } from "./workbench-client-local.js";
import { stringifyWorkbenchJson } from "./workbench-json.js";
import {
  cachedSettingsState, captureSettingsSectionVisit, currentDefinition, recordSettings,
  recordSettingsConflict, replaceSettingsDraft, revealSettingsFocus, showSettings,
} from "./workbench-settings.js";
import { byId, downloadToml, element, on, setValue, valueOf } from "./workbench-ui.js";
import {
  actionRpc, afterInitialWorkspace, chooseWorkspace, execute, inDialog, refreshWorkspace, rpc, session,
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
function captureSharingView(target, { reviewScoped = false } = {}) {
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
on("open-sharing", "click", () => afterInitialWorkspace(showSharing));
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
  const isCurrent = captureSharingView(target, { reviewScoped: true });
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
  const isCurrent = captureSharingView(sharingTarget, { reviewScoped: true });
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
      const isCurrent = captureSharingView(sharingTarget, { reviewScoped: true });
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
    const isCurrent = captureSharingView(target, { reviewScoped: true });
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
    const canShowFeedback = captureSharingView(target, { reviewScoped: true });
    await refreshWorkspace(true);
    if (!canShowFeedback()) return;
    byId("sharing-status").textContent = "Workspace settings imported.";
    void refreshRepoStatus(target, canShowFeedback);
  }, "Applying reviewed import…");
});

export { clearSharingReview, showSharing };
