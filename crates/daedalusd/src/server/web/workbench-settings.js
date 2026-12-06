import { syncBrowserPreferences } from "./workbench-browser-preferences.js";
import { startDiagnostics } from "./workbench-diagnostics.js";
import { stringifyWorkbenchJson } from "./workbench-json.js";
import { localReadToml } from "./workbench-client-local.js";
import { assignmentArguments, assignmentFieldValue, presetEditorField } from "./workbench-setup.js";
import {
  clearSplitPaneCache, currentSplitPercent, renderSplitLayout,
} from "./workbench-split-layout.js";
import {
  button, byId, downloadToml, element, labeledInput, on, scrollViewportWithKey, selectOptions, setValue, stableList,
  terminalRunnerLabels, textInput, valueOf,
} from "./workbench-ui.js";
import { createWidgetEditor } from "./workbench-widget-editor.js";
import { createWidgetSurfaces, renderWidgetDetails, renderWidgetResult } from "./workbench-widget-surfaces.js";
import {
  currentLibraryConnection, libraryConnectionIsCurrent, readLibrary, syncLibraryConnection, updateLibrary,
} from "./workbench-widget-template-library.js";
import {
  actionRpc, currentTerminalGrid, errorLabels, execute, inDialog, paneSummary, refreshWorkspace, roleLabels, rpc,
  session, showDialog, swapDialog, terminalSize,
} from "./workbench.js";

const sharedStates = new Map();
const browserSettings = {
  workspace: null, baseline: null, conflict: null, section: "shared", sectionGeneration: 0,
  launch: null, showAllAssignments: true,
};
const settingsTabs = ["preferences", "widgets", "sharing", "diagnostics", "status-editor", "templates"];
const settingsDraftTabs = ["shared", "launch", "pane"];
const launchPresetPageSize = 4;
let widgetResultCache;
let surfaceRequest = 0;
let surfaceWorkspace = null;
let surfaceWorkspaceGeneration = -1;
let surfaceLastRead = 0;

function loadSettingsState(workspace) {
  return actionRpc("settings.get", { workspace_id: workspace }, "Workbench");
}
function cachedSettingsState(workspace) {
  return sharedStates.get(workspace);
}
function recordSettings(workspace, state) {
  const previous = sharedStates.get(workspace);
  if ((previous?.revision ?? -1) > state.revision) return;
  sharedStates.set(workspace, state);
  if (workspace !== session.workspaceId) return;
  if (previous && previous.revision !== state.revision) {
    const { results, orders, readAt } = currentWidgetResultCache();
    const widgets = new Map(state.document.widgets.map((widget) => [widget.id, widget]));
    for (const widget of previous.document.widgets) {
      const current = widgets.get(widget.id);
      if (!current || current.name !== widget.name ||
          stringifyWorkbenchJson(currentDefinition(previous.document, widget)) !== stringifyWorkbenchJson(currentDefinition(state.document, current))) {
        results.delete(widget.id);
        orders.delete(widget.id);
        readAt.delete(widget.id);
      }
    }
  }
  renderWorkspaceSurfaces();
}
function settingsStatus(text) {
  const status = byId("settings-status");
  delete status.dataset.widgetActionError;
  status.textContent = text;
}

let widgetSurfaces;
let navigation;
let refreshDiagnostics;

function startSettings(controls) {
  navigation = controls;
  refreshDiagnostics = startDiagnostics(captureSettingsPanel);
  widgetSurfaces = createWidgetSurfaces({
    actionRpc, currentDefinition, stableList, refreshWorkspaceSurface, settingsStatus,
    currentWidgetSettingsView, captureWidgetSettingsNavigation, openWidgetSettings,
    cachedSettingsState,
  });
}

const settingsActions = byId("settings-actions");
new ResizeObserver(() => {
  byId("settings").style.setProperty("--settings-actions-height", settingsActions.offsetHeight + "px");
}).observe(settingsActions);

function showSettingsDraft(section) {
  const visible = Boolean(browserSettings.baseline) && settingsDraftTabs.includes(section);
  byId("settings-shared").hidden = !visible;
  settingsActions.hidden = !visible;
  byId("settings-save-launch").hidden = section !== "launch";
  renderSettingsLaunchTargets();
  const notice = byId("settings-notice");
  if (visible && notice.parentElement !== settingsActions) settingsActions.prepend(notice);
  if (!visible && notice.parentElement === settingsActions) byId("settings-content").before(notice);
  for (const panel of byId("shared-settings-form").querySelectorAll("[data-settings-draft]")) {
    panel.hidden = panel.dataset.settingsDraft !== section;
  }
}

function showSettingsSection(section) {
  const changed = browserSettings.section !== section;
  if (changed) {
    browserSettings.sectionGeneration++;
    if (section !== "widgets") browserSettings.widgetReportToReveal = null;
    if (browserSettings.section === "sharing") navigation.clearSharingReview();
  }
  browserSettings.section = section;
  for (const name of settingsTabs) byId("settings-" + name).hidden = name !== section;
  showSettingsDraft(section);
  if (changed || !byId("settings").open) {
    byId("settings-content").scrollTop = 0;
    byId("settings").scrollTop = 0;
  }
  byId("diagnostics-footer").hidden = section !== "diagnostics" && section !== "status-editor";
  byId("status-editor-back").hidden = section !== "status-editor";
  byId("status-editor-feedback").hidden = section !== "status-editor";
  byId("sharing-footer").hidden = section !== "sharing";
  for (const control of settingsDestinations) {
    if (control.dataset.settingsSection === section) control.setAttribute("aria-current", "true");
    else control.removeAttribute("aria-current");
  }
  byId("load-settings-current").hidden = !browserSettings.conflict ||
    (section !== "widgets" && !settingsDraftTabs.includes(section));
  if (section === "widgets") renderWidgetSettings();
  widgetSurfaces.syncWidgetActionProgress();
  if (section === "diagnostics" && changed && byId("settings").open) void refreshDiagnostics();
  if (section === "status-editor" && (changed || !byId("settings").open)) navigation.resetStatusEditor();
  if (section === "templates") {
    if (changed || !byId("settings").open) byId("template-import-status").textContent = "";
    renderLibrary();
    void refreshLibrary();
  }
}
function revealSettingsFocus(control, block = "nearest") {
  const settings = byId("settings");
  const header = settings.querySelector(":scope > header");
  const bounds = control.getBoundingClientRect();
  if (bounds.top < header.getBoundingClientRect().bottom || bounds.bottom > settings.getBoundingClientRect().bottom) {
    control.scrollIntoView({ block });
  }
}
const settingsDestinations = byId("settings-sections").querySelectorAll("[data-settings-section]");
for (const control of settingsDestinations) {
  if (control.id === "settings-workspace-status") continue;
  control.addEventListener("click", (event) => {
    if (control.dataset.settingsSection === "sharing") {
      navigation.showSharing();
      return;
    }
    showSettingsSection(control.dataset.settingsSection);
    if (event.detail === 0 && document.activeElement === control) revealSettingsFocus(control);
  });
}
on("settings-open-board", "click", () => {
  if (!canOpenBoardFromSettings()) return;
  byId("settings").close();
  navigation.showAgentBoard();
});
const settingsBusyObserver = new MutationObserver(syncSettingsBoardShortcut);
settingsBusyObserver.observe(byId("settings"), { attributeFilter: ["data-busy"] });
byId("shared-settings-form").addEventListener("invalid", (event) => {
  const panel = event.target.closest("[data-settings-draft]");
  const firstInvalid = event.currentTarget.querySelector(":is(input, select, textarea):invalid");
  if (event.target !== firstInvalid) return;
  if (panel?.hidden) showSettingsSection(panel.dataset.settingsDraft);
  const assignment = event.target.closest("#assignment-settings > fieldset");
  if (assignment?.hidden) selectSettingsAssignment(assignment);
}, true);

function currentSettingsView() {
  return browserSettings.view;
}

function captureSettingsSectionVisit(section) {
  const { sectionGeneration } = browserSettings;
  return () => byId("settings").open && browserSettings.section === section &&
    browserSettings.sectionGeneration === sectionGeneration;
}

function captureSettingsPanel() {
  const view = currentSettingsView();
  const currentSection = captureSettingsSectionVisit(browserSettings.section);
  return () => currentSection() && currentSettingsView() === view;
}

function recordSettingsConflict(state) {
  if (browserSettings.baseline?.revision < state.revision) {
    browserSettings.conflict = state;
    settingsStatus("Workspace settings were imported. Load the current settings before saving a draft.");
  }
}

function syncWidgetActionProgress() {
  widgetSurfaces.syncWidgetActionProgress();
}

function isCurrentSettingsView(view) {
  return byId("settings").open && browserSettings.view === view &&
    view.workspace === session.workspaceId && view.generation === session.workspaceGeneration;
}

function canOpenBoardFromSettings() {
  const { view } = browserSettings;
  return Boolean(view?.workspace && session.activeWorkspace?.id === view.workspace &&
    isCurrentSettingsView(view) && !byId("settings").dataset.busy);
}

function syncSettingsBoardShortcut() {
  byId("settings-open-board").disabled = !canOpenBoardFromSettings();
}

function captureSettingsSection() {
  const { view, sectionGeneration } = browserSettings;
  return () => view && isCurrentSettingsView(view) && browserSettings.sectionGeneration === sectionGeneration;
}

function currentWidgetSettingsView() {
  const view = browserSettings.view;
  return view && browserSettings.section === "widgets" && isCurrentSettingsView(view) ? view : null;
}

let visibleSettingsWidget;
function captureWidgetSettingsNavigation(widgetId) {
  const inSection = captureSettingsSection();
  const selection = visibleSettingsWidget;
  return () => selection?.id === widgetId && selection === visibleSettingsWidget && inSection();
}

async function showSettings(section, opener) {
  const open = byId("settings").open;
  if (open && browserSettings.view && isCurrentSettingsView(browserSettings.view)) {
    if (section) showSettingsSection(section);
    return;
  }
  const workspace = session.workspaceId;
  const view = { workspace, generation: session.workspaceGeneration };
  if (browserSettings.workspace !== workspace) browserSettings.widgetSelection = null;
  Object.assign(browserSettings, {
    workspace, view, baseline: null, conflict: null, launch: null, assignmentId: null, showAllAssignments: true,
    widgetReportToReveal: null, templateSelection: null,
  });
  byId("settings-save").disabled = true;
  syncSettingsLaunchControls();
  byId("new-widget").disabled = true;
  for (const section of [...settingsDraftTabs, "widgets", "status-editor"]) {
    byId("settings-sections").querySelector('[data-settings-section="' + section + '"]').disabled = !workspace;
  }
  clearSettingsLaunch();
  syncBrowserPreferences();
  showSettingsSection(section ?? (workspace ? "shared" : "preferences"));
  if (!open) {
    if (typeof opener === "string") swapDialog(opener, "settings");
    else showDialog("settings", opener);
  }
  syncSettingsBoardShortcut();
  if (section === "diagnostics") void refreshDiagnostics();
  settingsStatus(workspace ? "Loading workspace settings…" : "");
  if (!workspace) return;
  try {
    const state = await loadSettingsState(workspace);
    if (!isCurrentSettingsView(view)) return;
    recordSettings(workspace, state);
    replaceSettingsDraft(cachedSettingsState(workspace));
    settingsStatus("");
  } catch (error) {
    if (isCurrentSettingsView(view)) settingsStatus(error.message);
  }
}
on("open-settings", "click", () => void showSettings());

function openWidgetSettings(widgetId, origin) {
  const opening = showSettings("widgets", origin);
  if (widgetId) {
    browserSettings.widgetSelection = widgetId;
    browserSettings.widgetReportToReveal = widgetId;
    renderWidgetSettings();
  }
  return opening;
}

on("settings", "keydown", (event) => {
  if (!browserSettings.view || !isCurrentSettingsView(browserSettings.view)) return;
  if (event.isComposing || event.keyCode === 229) return;
  if (event.ctrlKey !== event.metaKey && !event.altKey && !event.shiftKey &&
      event.key.toLowerCase() === "s" && !settingsActions.hidden) {
    event.preventDefault();
    const save = byId("settings-save");
    if (!event.repeat && !save.disabled && !event.currentTarget.dataset.busy) save.form.requestSubmit(save);
    return;
  }
  if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey ||
      !event.target.matches("button, summary")) return;
  const boundary = event.key === "Home" || event.key === "End";
  for (const area of [byId("settings-content"), event.currentTarget]) {
    if (getComputedStyle(area).overflowY !== "auto" || !scrollViewportWithKey(area, event.key)) continue;
    event.preventDefault();
    if (!boundary) return;
  }
});

function adoptSettingsBaseline(state) {
  browserSettings.baseline = state;
  browserSettings.reviewedSetup = structuredClone(state.revision > 0
    ? state.document.assignments : session.activeWorkspace?.setup ?? null);
}

function replaceSettingsDraft(state) {
  adoptSettingsBaseline(state);
  browserSettings.conflict = null;
  byId("load-settings-current").hidden = true;
  byId("settings-save").disabled = false;
  showSettingsDraft(browserSettings.section);
  byId("new-widget").disabled = false;
  const doc = state.document;
  setValue("settings-workspace-name", doc.name);
  byId("settings-split-view").checked = doc.layout.split_view;
  setValue("settings-split-width", currentSplitPercent(doc.layout));
  const assignments = byId("assignment-settings");
  assignments.replaceChildren();
  byId("settings-assignment-picker").replaceChildren();
  (doc.assignments ?? []).forEach((assignment) => addSettingsAssignment(assignment));
  const selected = [...assignments.children].find((field) => field.dataset.id === browserSettings.assignmentId);
  selectSettingsAssignment(selected ?? assignments.firstElementChild);
  populatePaneWidgetSettings(doc.pane_widgets);
  renderWidgetSettings();
  if (browserSettings.section === "templates") renderLibrary();
}
on("load-settings-current", "click", () => {
  if (!browserSettings.conflict) return;
  replaceSettingsDraft(browserSettings.conflict);
  settingsStatus("Current settings loaded. Review your edits before saving.");
  const section = browserSettings.section;
  if (section === "widgets") byId("new-widget").focus();
  else byId("settings-sections").querySelector(`[data-settings-section="${section}"]`).focus();
});

function selectSettingsAssignment(selected) {
  browserSettings.assignmentId = selected?.dataset.id ?? null;
  const fields = [...byId("assignment-settings").children];
  const index = fields.indexOf(selected);
  const pageStart = Math.floor(index / launchPresetPageSize) * launchPresetPageSize;
  const paged = fields.length > launchPresetPageSize;
  if (!paged) browserSettings.showAllAssignments = true;
  const showAll = browserSettings.showAllAssignments;
  for (const [offset, field] of fields.entries()) {
    field.hidden = field !== selected;
    field.pickerButton.hidden = !showAll && (offset < pageStart || offset >= pageStart + launchPresetPageSize);
    if (field.hidden) field.pickerButton.removeAttribute("aria-current");
    else field.pickerButton.setAttribute("aria-current", "true");
  }
  const navigation = byId("settings-preset-navigation");
  if (!paged && navigation.contains(document.activeElement)) {
    (selected?.pickerButton ?? byId("new-settings-assignment")).focus();
  }
  navigation.hidden = !paged;
  const disclosure = byId("settings-toggle-presets");
  disclosure.setAttribute("aria-expanded", String(showAll));
  disclosure.setAttribute("aria-label", showAll ? "Show fewer presets" : "Show all presets");
  disclosure.dataset.icon = showAll ? "chevron-up" : "chevron-down";
  disclosure.textContent = showAll ? "Show fewer" : "Show all";
  const position = byId("settings-launch-position");
  const label = selected ? `${index + 1} of ${fields.length}` : "No assignments";
  if (position.textContent !== label) position.textContent = label;
  byId("settings-launch-empty").hidden = Boolean(selected);
  byId("settings-launch-hint").hidden = !selected;
  syncSettingsLaunchControls();
}

function selectedSettingsAssignment() {
  return byId("assignment-settings").querySelector(":scope > fieldset:not([hidden])");
}

on("settings-previous-preset", "click", () => {
  const selected = selectedSettingsAssignment();
  if (selected) selectSettingsAssignment(selected.previousElementSibling ?? selected.parentElement.lastElementChild);
});
on("settings-next-preset", "click", () => {
  const selected = selectedSettingsAssignment();
  if (selected) selectSettingsAssignment(selected.nextElementSibling ?? selected.parentElement.firstElementChild);
});
on("settings-toggle-presets", "click", () => {
  const firstRevealed = byId("settings-assignment-picker").querySelector("button[hidden]");
  browserSettings.showAllAssignments = !browserSettings.showAllAssignments;
  selectSettingsAssignment(selectedSettingsAssignment());
  if (browserSettings.showAllAssignments) firstRevealed?.focus();
});

function syncSettingsLaunchControls() {
  const busy = Boolean(byId("settings").dataset.busy);
  const conflict = Boolean(browserSettings.conflict);
  const unavailable = !browserSettings.baseline || busy;
  if (!busy || conflict) byId("settings-save").disabled = !browserSettings.baseline || conflict;
  byId("settings-preset-create").disabled = unavailable;
  byId("settings-save-launch").disabled = unavailable || conflict || !browserSettings.assignmentId;
  renderSettingsLaunchTargets();
}

function settingsLaunchTargetFields() {
  const fields = [...byId("assignment-settings").children];
  const marked = fields.filter(({ inputs }) => inputs.launch.checked);
  return marked.length ? marked : [selectedSettingsAssignment()].filter(Boolean);
}

function renderSettingsLaunchTargets() {
  const summary = byId("settings-launch-targets");
  const primary = byId("settings-save-launch");
  const targets = settingsLaunchTargetFields();
  const names = targets.map(({ inputs }) => inputs.name.value.trim() || "Untitled preset");
  summary.hidden = primary.hidden || !targets.length;
  summary.replaceChildren(...targets.map(({ inputs }, index) => {
    const argv = [inputs.readExecutable(), ...inputs.args.read()]
      .map((arg) => /^[\w./:@=+-]+$/.test(arg) ? arg : JSON.stringify(arg)).join(" ");
    const row = element("li", names[index] + " · ");
    row.append(element("code", argv));
    return row;
  }));
  const suffix = names.length > 1 ? names.length + " presets" : names[0];
  const label = suffix ? "Save & launch " + suffix : "Save & launch";
  primary.setAttribute("aria-label", label);
  primary.querySelector(".dialog-action-full").textContent = label;
  primary.querySelector(".dialog-action-compact").textContent = suffix ? "Launch " + suffix : "Launch";
}

function addSettingsAssignment(assignment = {}) {
  const container = byId("assignment-settings");
  const field = element("fieldset");
  const identity = "saved-assignment-" + crypto.randomUUID();
  field.dataset.id = assignment.id ?? crypto.randomUUID();
  field.hidden = true;
  const heading = element("legend");
  heading.className = "sr-only";
  field.append(heading);
  const name = textInput();
  name.required = true;
  name.value = assignment.name ?? "";
  name.setAttribute("aria-label", "Assignment name");
  presetEditorField(field, "Name", identity + "-name", name);
  const role = selectOptions(Object.entries(roleLabels), assignment.role ?? "agent");
  presetEditorField(field, "Role", identity + "-role", role);
  const picker = button("", () => selectSettingsAssignment(field));
  picker.setAttribute("aria-controls", identity);
  field.id = identity;
  field.pickerButton = picker;
  const refreshPickerLabel = () => {
    heading.textContent = name.value.trim() || "Untitled preset";
    picker.textContent = heading.textContent + " · " + roleLabels[role.value];
  };
  name.addEventListener("input", refreshPickerLabel);
  name.addEventListener("input", renderSettingsLaunchTargets);
  role.addEventListener("change", refreshPickerLabel);
  refreshPickerLabel();
  const executable = textInput();
  executable.required = true;
  const executableValue = assignmentFieldValue(executable, assignment.argv?.[0], (value) => value.trim());
  presetEditorField(field, "Executable", identity + "-executable", executable);
  const preset = selectOptions([["", "Custom executable"], ["codex", "Codex"], ["claude", "Claude"], ["agy", "Antigravity"], ["cargo", "Cargo"]], "");
  const reflectExecutablePreset = () => {
    preset.value = executableValue.read();
    if (preset.selectedIndex < 0) preset.value = "";
  };
  reflectExecutablePreset();
  executable.addEventListener("input", reflectExecutablePreset);
  executable.addEventListener("input", renderSettingsLaunchTargets);
  preset.addEventListener("change", () => {
    if (preset.value) {
      executableValue.set(preset.value);
    } else {
      executable.focus();
      executable.select();
      reflectExecutablePreset();
    }
    renderSettingsLaunchTargets();
  });
  presetEditorField(field, "Executable preset", identity + "-preset", preset);
  const args = assignmentArguments(field, identity, () => "Argument ", assignment.argv?.slice(1),
    { compact: true, onChange: renderSettingsLaunchTargets });
  const launch = element("input");
  launch.type = "checkbox";
  launch.addEventListener("change", renderSettingsLaunchTargets);
  const label = element("label");
  label.className = "checkbox";
  label.append(launch, document.createTextNode(" Launch after saving"));
  const controls = element("div");
  controls.className = "controls";
  const remove = button("Remove assignment", () => {
    const next = field.nextElementSibling ?? field.previousElementSibling;
    field.remove();
    picker.remove();
    selectSettingsAssignment(next);
    (next?.pickerButton ?? byId("new-settings-assignment")).focus();
  }, null, "close");
  remove.classList.add("assignment-remove");
  controls.append(label, remove);
  field.append(controls);
  field.inputs = { name, role, readExecutable: executableValue.read, args, launch };
  container.append(field);
  byId("settings-assignment-picker").append(picker);
  return field;
}
for (const shortcut of byId("settings-preset-create").querySelectorAll("button[data-executable]")) {
  shortcut.addEventListener("click", () => {
    const executable = shortcut.dataset.executable;
    const field = addSettingsAssignment({
      name: executable,
      role: executable ? "agent" : "runner",
      argv: [executable],
    });
    selectSettingsAssignment(field);
    field.inputs.name.focus();
    field.inputs.name.select();
  });
}

const triStateOptions = [["default", "Project default"], ["true", "Show"], ["false", "Hide"]];
const paneWidgetPresets = {
  service: [["service", "Service"], ["command", "Command"]],
  runner: [...terminalRunnerLabels, ["command", "Command"]],
};

function paneWidgetField(group, label, id, input, fullWidth = false) {
  const field = element("div");
  if (fullWidth) field.classList.add("pane-widget-full-width");
  labeledInput(field, label, id, input);
  group.append(field);
  return field;
}

function populatePaneWidgetSettings(value = {}) {
  value ??= {};
  const parent = byId("pane-widget-fields");
  parent.replaceChildren();
  for (const role of ["service", "runner"]) {
    const config = value[role] ?? {};
    const field = element("fieldset");
    field.append(element("legend", roleLabels[role]));
    const id = "pane-setting-" + role;
    const enabled = selectOptions(triStateOptions, String(value[role + "_enabled"] ?? "default"));
    paneWidgetField(field, "Enabled", id + "-enabled", enabled);

    const namedPresets = paneWidgetPresets[role];
    const presetValue = config.preset ?? "";
    const knownPreset = !presetValue || namedPresets.some(([key]) => key === presetValue);
    const preset = selectOptions(
      [["", "Project default"], ...namedPresets, ["custom", "Custom"]],
      knownPreset ? presetValue : "custom",
    );
    paneWidgetField(field, "Preset", id + "-preset", preset);
    const customPreset = textInput();
    customPreset.value = knownPreset ? "" : presetValue;
    const customField = paneWidgetField(field, "Custom preset", id + "-custom-preset", customPreset, true);
    const syncCustom = () => { customField.hidden = preset.value !== "custom"; };
    preset.addEventListener("change", syncCustom);
    syncCustom();

    const label = textInput();
    label.value = config.label ?? "";
    paneWidgetField(field, "Label", id + "-label", label, true);
    const duration = selectOptions(triStateOptions, String(config.show_duration ?? "default"));
    const warnings = selectOptions(triStateOptions, String(config.show_warnings ?? "default"));
    paneWidgetField(field, "Show duration", id + "-duration", duration);
    paneWidgetField(field, "Show warnings", id + "-warnings", warnings);

    const isPresent = () => {
      if (enabled.value !== "default") return enabled.value === "true";
      const saved = browserSettings.baseline?.document.pane_widgets?.[role];
      return session.activeWorkspace?.panes.some((pane) => pane.role === role) ||
        Object.values(saved ?? {}).some((item) => item != null);
    };
    const action = button("", () => {
      const remove = isPresent();
      enabled.value = remove ? "false" : "true";
      if (remove) {
        preset.value = "";
        customPreset.value = "";
        label.value = "";
        duration.value = "default";
        warnings.value = "default";
        syncCustom();
      }
      field.syncWidgetAction();
    }, null, "add");
    action.classList.add("pane-widget-full-width");
    field.syncWidgetAction = () => {
      const remove = isPresent();
      const title = (remove ? "Remove " : "Add ") + role + " widget";
      if (action.textContent !== title) {
        action.textContent = title;
        action.dataset.icon = remove ? "close" : "add";
      }
    };
    enabled.addEventListener("change", field.syncWidgetAction);
    field.syncWidgetAction();
    field.append(action);
    parent.append(field);
  }
  byId("show-cargo-test").checked = !value.hide_cargo_test;
  byId("show-cargo-check").checked = !value.hide_cargo_check;
}

function syncPaneWidgetActions() {
  const view = browserSettings.view;
  if (!view || !isCurrentSettingsView(view)) return;
  for (const field of byId("pane-widget-fields").children) field.syncWidgetAction();
}

function readPaneWidgets() {
  const field = (role, name) => valueOf("pane-setting-" + role + "-" + name);
  const tri = (value) => value === "default" ? null : value === "true";
  const config = (role) => {
    const preset = field(role, "preset");
    return {
      preset: (preset === "custom" ? field(role, "custom-preset").trim() : preset) || null,
      label: field(role, "label").trim() || null,
      show_duration: tri(field(role, "duration")),
      show_warnings: tri(field(role, "warnings")),
    };
  };
  return {
    service: config("service"), runner: config("runner"),
    service_enabled: tri(field("service", "enabled")), runner_enabled: tri(field("runner", "enabled")),
    hide_cargo_test: !byId("show-cargo-test").checked, hide_cargo_check: !byId("show-cargo-check").checked,
  };
}
function buildSettingsDraft() {
  const document = structuredClone(browserSettings.baseline.document);
  document.name = valueOf("settings-workspace-name").trim();
  const width = Number(valueOf("settings-split-width"));
  if (width !== currentSplitPercent(document.layout)) document.layout.splits.column = Math.round(width * 10);
  document.layout.split_view = byId("settings-split-view").checked;
  const paneWidgets = readPaneWidgets();
  if (document.pane_widgets || paneWidgets.service_enabled != null || paneWidgets.runner_enabled != null ||
      paneWidgets.hide_cargo_test || paneWidgets.hide_cargo_check ||
      [paneWidgets.service, paneWidgets.runner].some((role) => Object.values(role).some((item) => item != null))) {
    document.pane_widgets = paneWidgets;
  }
  document.assignments = [...byId("assignment-settings").children].map((field) => {
    const { name, role, readExecutable, args } = field.inputs;
    const id = field.dataset.id;
    return { id, name: name.value.trim(), role: role.value, argv: [readExecutable(), ...args.read()] };
  });
  return document;
}

function offerCurrentSettings(state) {
  browserSettings.conflict = state;
  byId("load-settings-current").hidden = false;
  syncSettingsLaunchControls();
}

function adoptSettingsReply(result, owner, conflictMessage) {
  if (result.WorkbenchConflict) {
    offerCurrentSettings(result.WorkbenchConflict);
    recordSettings(owner, result.WorkbenchConflict);
    settingsStatus(conflictMessage);
    return null;
  }
  const state = rpc(result, "Workbench");
  recordSettings(owner, state);
  browserSettings.baseline = state;
  syncPaneWidgetActions();
  return state;
}
function currentSettingsWorkspace() {
  const target = browserSettings.workspace;
  if (!target || target !== session.workspaceId) throw new Error("The workspace changed. Reopen Settings to continue.");
  if (!browserSettings.baseline) throw new Error("Load workspace settings first.");
  if (browserSettings.conflict) throw new Error("Load the current settings before saving.");
  return target;
}
on("shared-settings-form", "submit", (event) => {
  event.preventDefault();
  const origin = document.activeElement;
  const form = event.currentTarget;
  const view = browserSettings.view;
  const launchSection = browserSettings.section === "launch";
  const inSection = captureSettingsSection();
  const fieldValues = () => stringifyWorkbenchJson([...form.querySelectorAll("input, select, textarea")]
    .map((field) => [field.id, field.type === "checkbox" ? field.checked : field.value]));
  let recoverLaunchFocus = true;
  void inDialog("settings", "settings-status", event.submitter, async () => {
    syncSettingsLaunchControls();
    const target = currentSettingsWorkspace();
    const submitted = fieldValues();
    const draft = buildSettingsDraft();
    const baseline = browserSettings.baseline;
    const assignments = draft.assignments;
    const starting = event.submitter === byId("settings-save-launch") ? settingsLaunchTargetFields().map(({ dataset }) => dataset.id) : [];
    const savedAssignments = baseline.document.assignments ?? [];
    draft.assignments = savedAssignments;
    const setupChanged = assignments.length !== savedAssignments.length || assignments.some((assignment, index) => {
      const saved = savedAssignments[index];
      return assignment.id !== saved.id || assignment.name !== saved.name || assignment.role !== saved.role ||
        JSON.stringify(assignment.argv) !== JSON.stringify(saved.argv);
    });
    if (stringifyWorkbenchJson(draft) !== stringifyWorkbenchJson(baseline.document) || (!setupChanged && !starting.length)) {
      const result = await execute("settings.update", { workspace_id: target, revision: baseline.revision, document: draft, scope: null });
      if (!isCurrentSettingsView(view)) return;
      const state = adoptSettingsReply(result, target, "Workspace settings changed since you opened Settings. Your draft is available for review.");
      if (!state) return;
      if (state.revision > 0) browserSettings.reviewedSetup = structuredClone(state.document.assignments);
    }
    clearSettingsLaunch();
    if (setupChanged || starting.length) {
      let focusSelection = false;
      let newerEdits = false;
      const result = await execute("setup.save_and_launch", {
        workspace_id: target, expected: { assignments: browserSettings.reviewedSetup },
        assignments, launch: starting, ...terminalSize(),
      });
      await refreshWorkspace(true);
      if (!isCurrentSettingsView(view)) return;
      if (result.committed) {
        const saved = await loadSettingsState(target);
        if (!isCurrentSettingsView(view)) return;
        newerEdits = fieldValues() !== submitted;
        if (newerEdits) {
          recordSettings(target, saved);
          adoptSettingsBaseline(saved);
          recoverLaunchFocus = false;
        } else {
          focusSelection = launchSection && canFocusPreset(inSection, origin);
          recoverLaunchFocus = focusSelection;
          const keepPresetFocus = launchSection && inSection() &&
            document.activeElement?.matches('#settings-assignment-picker button[aria-current="true"]');
          replaceSettingsDraft(saved);
          if (keepPresetFocus) focusCurrentPreset();
        }
        if (!starting.length) {
          showSettingsSaved(focusSelection, newerEdits);
          return;
        }
      }
      await showSettingsLaunchResult(target, result, focusSelection, newerEdits);
    } else {
      await refreshWorkspace(true);
      showSettingsSaved(launchSection && canFocusPreset(inSection, origin));
    }
  }).finally(() => {
    syncSettingsLaunchControls();
    if (browserSettings.conflict || (launchSection && recoverLaunchFocus)) {
      restoreSettingsActionFocus(inSection, origin);
    } else if (!launchSection && origin === event.submitter && inSection() && document.activeElement === document.body) {
      origin.focus({ preventScroll: true });
    }
  });
});

function clearSettingsLaunch() {
  browserSettings.launch = null;
  byId("settings-launch-outcomes").replaceChildren();
  byId("settings-launch-outcomes").hidden = true;
  byId("settings-retry-launch").hidden = true;
}
function canFocusPreset(inSection, origin) {
  return inSection() && (document.activeElement === document.body || document.activeElement === origin);
}

function restoreSettingsActionFocus(inSection, origin) {
  if (byId("settings").dataset.busy || !canFocusPreset(inSection, origin)) return;
  for (const id of ["load-settings-current", "settings-retry-launch"]) {
    const recovery = byId(id);
    if (!recovery.hidden && !recovery.disabled) {
      recovery.focus();
      return;
    }
  }
  origin?.focus({ preventScroll: true });
}

function focusCurrentPreset() {
  const current = byId("settings-assignment-picker").querySelector('[aria-current="true"]');
  (current ?? byId("settings-sections").querySelector('[data-settings-section="launch"]')).focus();
}

function settingsSavedStatus(text, newerEdits) {
  settingsStatus(newerEdits ? text + " Your newer edits are still in this draft." : text);
}

function showSettingsSaved(focusSelection, newerEdits = false) {
  settingsSavedStatus("Shared settings saved.", newerEdits);
  if (focusSelection) focusCurrentPreset();
}

async function showSettingsLaunchResult(target, result, focusSelection, newerEdits = false) {
  if (!result.committed) {
    clearSettingsLaunch();
    offerCurrentSettings(await loadSettingsState(target));
    settingsStatus("Launch assignments changed. Load the current settings and review which to start.");
    return;
  }
  const failed = result.outcomes.filter(({ pane }) => !pane);
  if (!failed.length) {
    clearSettingsLaunch();
    settingsSavedStatus("Shared settings saved and selected terminals started.", newerEdits);
    if (focusSelection) focusCurrentPreset();
    return;
  }
  browserSettings.launch = { expected: result.baseline, pending: failed.map(({ assignment_id: id }) => id) };
  byId("settings-launch-outcomes").replaceChildren(...result.outcomes.map(({ role, pane, error_code: code }) =>
    element("li", roleLabels[role] + " · " + (pane
      ? (typeof pane.status === "string" ? "Running" : "Exited")
      : errorLabels[code] ?? "Launch failed"))));
  byId("settings-launch-outcomes").hidden = false;
  byId("settings-retry-launch").hidden = false;
  settingsSavedStatus("Shared settings saved. Some terminals failed to start.", newerEdits);
}
on("settings-retry-launch", "click", (event) => {
  const inSection = captureSettingsSection();
  const trigger = event.currentTarget;
  void inDialog("settings", "settings-status", trigger, async () => {
    const target = currentSettingsWorkspace();
    const pending = browserSettings.launch;
    if (!pending) return;
    const result = await execute("setup.launch_reviewed", {
      workspace_id: target, expected: pending.expected, launch: pending.pending, ...terminalSize(),
    });
    await refreshWorkspace(true);
    await showSettingsLaunchResult(target, result, canFocusPreset(inSection, trigger));
  }).finally(() => restoreSettingsActionFocus(inSection, trigger));
});

function currentDefinition(document, widget) {
  return widget.definition ?? document.templates.find(({ id }) => id === widget.template)?.definition;
}

function renderWidgetSettings() {
  const state = browserSettings.baseline;
  const parent = byId("widget-settings-list");
  const picker = byId("widget-settings-picker");
  const widgets = state?.document.widgets ?? [];
  const selected = Math.max(0, widgets.findIndex(({ id }) => id === browserSettings.widgetSelection));
  const widget = widgets[selected];
  if (visibleSettingsWidget?.id !== widget?.id) visibleSettingsWidget = { id: widget?.id };
  widgetSurfaces.syncWidgetActionProgress();
  picker.hidden = !widget;
  const choices = widgets.map(({ id, name }) => [id, name]);
  stableList(picker, JSON.stringify(choices), () => choices.map(([id, name]) => {
    const choice = button(name, () => {
      if (browserSettings.widgetSelection !== id) {
        browserSettings.widgetReportToReveal = null;
        settingsStatus("");
      }
      browserSettings.widgetSelection = id;
      renderWidgetSettings();
    });
    choice.dataset.focusKey = id;
    choice.setAttribute("aria-controls", parent.id);
    return choice;
  }), "button", byId("new-widget"));
  if (!widget) {
    const message = state ? "This workspace has no widgets." : "Load workspace settings to manage widgets.";
    stableList(parent, message, () => [element("p", message)], undefined, byId("new-widget"));
    return;
  }
  browserSettings.widgetSelection = widget.id;
  for (const [index, control] of [...picker.children].entries()) {
    if (index === selected) control.setAttribute("aria-current", "true");
    else control.removeAttribute("aria-current");
  }
  const cache = currentWidgetResultCache();
  const results = browserSettings.workspace === cache.workspace &&
    cachedSettingsState(cache.workspace)?.revision === state.revision ? cache.results : null;
  const value = results?.get(widget.id);
  const elements = currentDefinition(state.document, widget)?.display?.elements ?? [];
  const signature = stringifyWorkbenchJson([state.revision, widget, selected, widgets.length]);
  stableList(parent, signature, () => {
    const card = element("article");
    card.dataset.focusGroup = widget.id;
    card.append(element("h3", widget.name));
    if (widget.pinned) card.append(element("p", "Pinned"));
    const result = element("div");
    result.className = "widget-result";
    card.append(result);
    const disclosure = element("details");
    disclosure.className = "widget-manage";
    disclosure.open = browserSettings.widgetReportToReveal !== widget.id;
    disclosure.append(element("summary", "Manage"));
    const management = element("div");
    management.className = "controls widget-management";
    management.setAttribute("role", "group");
    management.setAttribute("aria-label", "Manage widget");
    const controls = element("div");
    controls.className = "controls";
    const move = (position) => (event) => widgetOperation("widget.move", { widget_id: widget.id, position }, event.currentTarget, "Widget moved.");
    const earlier = button("Move earlier", move(selected), "widget.move", "chevron-up");
    earlier.dataset.focusKey = "move-earlier";
    earlier.disabled = selected === 0;
    const later = button("Move later", move(selected + 2), "widget.move", "chevron-down");
    later.dataset.focusKey = "move-later";
    later.disabled = selected === widgets.length - 1;
    const definition = currentDefinition(state.document, widget);
    management.append(
      button("Edit widget", () => openWidgetEditor("widget", widget, definition), "widget.update", "edit"),
      button("Duplicate", (event) => widgetOperation("widget.duplicate", { widget_id: widget.id, new_id: crypto.randomUUID() }, event.currentTarget, "Widget duplicated."), "widget.duplicate", "copy"),
      button(widget.pinned ? "Unpin" : "Pin to bar", (event) =>
        widgetOperation("widget.pin", { widget_id: widget.id, pinned: !widget.pinned }, event.currentTarget, widget.pinned ? "Widget unpinned." : "Widget pinned."), "widget.pin", "pin"),
      earlier, later,
      button("Save as template", () => openWidgetEditor("template", { name: widget.name, definition }), "widget.template.update", "save"),
      button("Remove widget", (event) => widgetOperation("widget.remove", { widget_id: widget.id }, event.currentTarget, "Widget removed."), "widget.remove", "close"),
    );
    disclosure.append(management);
    controls.append(button("Refresh result", () => void refreshSettingsWidgetResult(widget.id), "widget.refresh", "refresh"));
    if (definition?.actions?.length) {
      const { elements = [], primary_action: primary } = definition.display ?? {};
      const buttonActions = new Set(elements.filter(({ kind }) => kind === "button").map(({ action }) => action));
      const direct = element("details");
      direct.append(element("summary", "Other declared actions"));
      const list = element("div");
      list.className = "button-list";
      for (const action of definition.actions) {
        const elementAction = buttonActions.has(action.id);
        if (elementAction || action.id === primary) {
          controls.append(widgetSurfaces.bindActionWorkspace(button(action.label, () => void widgetSurfaces.invokeWidget(
            widget.id, state.revision, elementAction ? action.id : null, browserSettings.workspace
          ), "widget.activate"), browserSettings.workspace));
        } else {
          list.append(widgetSurfaces.bindActionWorkspace(button(action.label, () => void widgetSurfaces.invokeWidget(
            widget.id, state.revision, action.id, browserSettings.workspace, true
          ), "widget.invoke"), browserSettings.workspace));
        }
      }
      if (list.children.length) {
        direct.append(list);
        card.append(direct);
      }
    }
    const refreshStatus = element("p");
    refreshStatus.className = "widget-action-progress widget-refresh-status dialog-icon";
    refreshStatus.dataset.icon = "refresh";
    refreshStatus.setAttribute("role", "status");
    card.append(controls, refreshStatus, disclosure);
    return [card];
  }, undefined, picker.children[selected]);
  const refresh = parent.querySelector('[data-agent-action="widget.refresh"]');
  if (cache.manual) refresh.setAttribute("aria-disabled", "true");
  else refresh.removeAttribute("aria-disabled");
  const refreshStatus = parent.querySelector(".widget-refresh-status");
  const pending = cache.manual?.target === widget.id && cache.manual.revision === state.revision
    ? "Refreshing widget result…" : "";
  if (refreshStatus.textContent !== pending) refreshStatus.textContent = pending;
  const result = parent.querySelector(".widget-result");
  const open = result.querySelector("details")?.open;
  const readAt = results ? cache.readAt.get(widget.id) : null;
  stableList(result, stringifyWorkbenchJson([value, elements, readAt]), () => {
    const update = renderWidgetResult(value, "light_and_text", false);
    const freshness = element("p", "Last read · " + (readAt ?? "Unavailable"));
    freshness.className = "widget-result-freshness";
    update.append(freshness);
    const entries = [...widgetSurfaces.reportMetrics(elements, value), ...(value?.details ?? [])];
    if (entries.length) {
      const details = renderWidgetDetails(entries);
      details.open = Boolean(open);
      update.append(details);
    }
    return [...update.childNodes];
  }, "summary", parent.querySelector('[data-agent-action="widget.refresh"]:enabled') ?? picker.children[selected]);
  if (browserSettings.widgetReportToReveal === widget.id && currentWidgetSettingsView()) {
    const details = result.querySelector("details");
    if (details) {
      details.open = true;
      browserSettings.widgetReportToReveal = null;
    }
  }
}

async function refreshSettingsWidgetResult(widgetId) {
  if (!currentWidgetSettingsView() || byId("settings").dataset.busy || currentWidgetResultCache().manual) return;
  const stillSelected = captureWidgetSettingsNavigation(widgetId);
  let read;
  try {
    const workspace = currentSettingsWorkspace();
    read = beginWidgetResultRead(workspace, browserSettings.baseline, widgetId);
    if (!read) throw new Error("Widget definitions changed. Refresh the widget list first.");
    settingsStatus("");
    read.cache.manual = read;
    renderWidgetSettings();
    const results = await actionRpc("widget.refresh", { workspace_id: workspace, widget: widgetId }, "WidgetResults");
    const updated = adoptWidgetResults(read, results, false);
    if (stillSelected()) {
      if (updated) widgetSurfaces.clearSettingsActionOutput();
      settingsStatus(updated
        ? "Widget result refreshed."
        : "Widget definitions changed. Refresh the widget list first.");
    }
  } catch (error) {
    if (stillSelected()) settingsStatus(error.message);
  } finally {
    if (read && read.cache.manual === read) {
      read.cache.manual = null;
      if (currentWidgetSettingsView()) renderWidgetSettings();
    }
  }
}

function widgetOperation(action, fields, trigger, message) {
  const restoreFocus = document.activeElement === trigger;
  const canSelectCopy = action === "widget.duplicate" ? captureWidgetSettingsNavigation(fields.widget_id) : null;
  void inDialog("settings", "settings-status", trigger, async () => {
    const workspace = currentSettingsWorkspace();
    const result = await execute(action, { workspace_id: workspace, revision: browserSettings.baseline.revision, ...fields });
    const selectCopy = canSelectCopy?.();
    const committed = adoptSettingsReply(result, workspace, "Workspace settings changed. Load the current widgets before trying again.");
    if (!committed) return;
    if (selectCopy) browserSettings.widgetSelection = fields.new_id;
    renderWidgetSettings();
    if (restoreFocus && !trigger.isConnected && document.activeElement === document.body &&
        byId("settings").open && browserSettings.section === "widgets") {
      const selected = byId("widget-settings-picker").querySelector('[aria-current="true"]');
      const move = action === "widget.move" && browserSettings.widgetSelection === fields.widget_id
        ? [...byId("widget-settings-list").querySelectorAll("button[data-focus-key]:enabled")]
          .find((button) => button.dataset.focusKey === trigger.dataset.focusKey)
        : null;
      (move ?? selected ?? byId("new-widget")).focus({ preventScroll: true });
    }
    settingsStatus(message);
    void refreshWorkspaceSurface(workspace, true);
  });
}
on("new-widget", "click", () => openWidgetEditor("widget"));
on("load-widget-results", "click", (event) => {
  const inSection = captureSettingsSection();
  void inDialog("settings", "settings-status", event.currentTarget, async () => {
    const target = currentSettingsWorkspace();
    try {
      const state = await loadSettingsState(target);
      if (!inSection()) return;
      recordSettings(target, state);
      const reviewed = cachedSettingsState(target);
      if (reviewed.revision !== browserSettings.baseline.revision) {
        offerCurrentSettings(reviewed);
        settingsStatus("Workspace settings changed. Load current settings to review the new widgets.");
        return;
      }
      const updated = await readWidgetResults(target, reviewed);
      if (inSection()) settingsStatus(updated ? "Widget results loaded." : "Widget definitions changed. Refresh again.");
    } catch (error) {
      if (inSection()) throw error;
    }
  }, "Refreshing widget list…");
});

const { openWidgetEditor, syncWidgetEditorTemplates } = createWidgetEditor({
  cachedSettingsState, captureSettingsSection, currentDefinition, recordSettings, settingsStatus,
  renderWidgetStripItem: (name, definition, result) => widgetSurfaces.renderWidgetStripItem(name, definition, result),
  settingsSnapshot() {
    const { baseline, workspace } = browserSettings;
    return { baseline, workspace };
  },
  updateWidgetBaseline(state, widgetId) {
    browserSettings.baseline = state;
    if (widgetId !== undefined) browserSettings.widgetSelection = widgetId;
  },
  restoreSettings(savedTemplateId) {
    if (savedTemplateId !== undefined && browserSettings.section === "templates") browserSettings.templateSelection = savedTemplateId;
    swapDialog("widget-editor", "settings");
    if (browserSettings.section === "widgets") {
      renderWidgetSettings();
      const selected = byId("widget-settings-picker").querySelector('[aria-current="true"]');
      (selected ?? byId("new-widget")).focus();
    }
    if (browserSettings.section === "templates") {
      renderLibrary();
      byId("template-settings-picker").querySelector('[aria-current="true"]')?.focus({ preventScroll: true });
      if (!currentLibraryConnection().library) void refreshLibrary();
    }
  },
});

async function refreshLibrary() {
  const isCurrent = captureSettingsSection();
  const connection = currentLibraryConnection();
  try {
    if (await readLibrary(connection) && isCurrent() && libraryConnectionIsCurrent(connection)) renderLibrary();
  } catch (error) {
    if (isCurrent() && libraryConnectionIsCurrent(connection)) settingsStatus(error.message);
  }
}
function templateAction(key, label, run, action, icon, compactLabel = null) {
  const control = button(label, run, action, icon);
  control.dataset.focusKey = key;
  if (compactLabel) {
    const full = element("span", label);
    full.className = "template-action-full";
    const short = element("span", compactLabel);
    short.className = "template-action-short";
    short.setAttribute("aria-hidden", "true");
    control.setAttribute("aria-label", label);
    control.replaceChildren(full, short);
  }
  return control;
}

function renderLibrary() {
  const parent = byId("template-settings-list");
  const picker = byId("template-settings-picker");
  const templatesTab = byId("settings-sections").querySelector('[data-settings-section="templates"]');
  const connection = currentLibraryConnection();
  const templates = connection.library?.templates ?? [];
  const template = templates.find(({ id }) => id === browserSettings.templateSelection) ?? templates[0];
  const choices = templates.map(({ id, name }) => [id, name]);
  picker.hidden = !template;
  stableList(picker, stringifyWorkbenchJson(choices), () => choices.map(([id, name]) => {
    const choice = button(name, () => {
      browserSettings.templateSelection = id;
      renderLibrary();
    });
    choice.dataset.focusKey = id;
    choice.setAttribute("aria-controls", parent.id);
    choice.title = id;
    return choice;
  }), "button", templatesTab);
  for (const choice of picker.children) {
    if (choice.dataset.focusKey === template?.id) choice.setAttribute("aria-current", "true");
    else choice.removeAttribute("aria-current");
  }
  if (!template) {
    const message = connection.library ? "No widget templates are available." : "Loading widget templates…";
    stableList(parent, message, () => [element("p", message)], "button", templatesTab);
    return;
  }
  browserSettings.templateSelection = template.id;
  const canInstantiate = Boolean(browserSettings.workspace && browserSettings.baseline);
  const signature = stringifyWorkbenchJson([connection.epoch, connection.library.revision, template, browserSettings.workspace, canInstantiate]);
  stableList(parent, signature, () => {
    const controls = element("div");
    controls.className = "template-management";
    controls.setAttribute("role", "group");
    controls.setAttribute("aria-label", "Manage template");
    controls.dataset.focusGroup = template.id;
    const instantiate = templateAction("use", "Use template", (event) => widgetOperation("widget.create", {
      widget: { id: crypto.randomUUID(), name: template.name, pinned: false, template: template.id },
    }, event.currentTarget, "Template added to the workspace."), "widget.create", "add");
    instantiate.disabled = !canInstantiate;
    controls.append(
      instantiate,
      templateAction("edit", "Edit template", () => openWidgetEditor("template", template), "widget.template.update", "edit"),
      templateAction("export", "Export template TOML", (event) => void inDialog("settings", "settings-status", event.currentTarget, async () => {
        const text = await actionRpc("widget.template.encode", { template }, "WorkbenchToml");
        downloadToml(text, "daedalus-widget-template.toml");
      }), "widget.template.encode", "sharing", "Export TOML"),
      templateAction("remove", "Remove template", (event) => void inDialog("settings", "settings-status", event.currentTarget, async () => {
        const library = connection.library;
        const templates = library.templates.filter(({ id }) => id !== template.id);
        const { conflict } = await updateLibrary(connection, library.revision, templates,
          "The daemon reconnected. Review the current template library before removing a template.");
        renderLibrary();
        settingsStatus(conflict ? "The library changed. Review current templates before removing one." : "Template removed.");
      }), "widget.template.update", "close", "Remove"),
    );
    return [controls];
  }, "button", templatesTab);
}
on("new-template", "click", () => {
  void inDialog("settings", "settings-status", null, () => openWidgetEditor("template"));
});
on("template-file", "change", () => { byId("template-import-status").textContent = ""; });
on("template-import-form", "submit", (event) => {
  event.preventDefault();
  const input = byId("template-file");
  const selected = input.files?.[0];
  const currentSection = captureSettingsSection();
  const isCurrent = () => currentSection() && input.files?.[0] === selected;
  const notice = byId("template-import-status");
  void inDialog("settings", notice.id, event.submitter, async () => {
    try {
      const text = await readTomlFile(input, "Choose a template file first.");
      if (!isCurrent()) return;
      const template = await actionRpc("widget.template.decode", { text }, "WidgetTemplate");
      await openWidgetEditor("template", template, template.definition, isCurrent);
    } catch (error) {
      if (isCurrent()) throw error;
    }
  }).then(() => {
    const focused = document.activeElement;
    if (isCurrent() && notice.textContent && (focused === document.body || notice.closest("form").contains(focused))) {
      notice.scrollIntoView({ block: "nearest" });
    }
  });
});

async function readTomlFile(input, missing) {
  const file = input.files?.[0];
  if (!file) throw new Error(missing);
  return localReadToml(file, 2 * 1024 * 1024, false);
}

function currentWidgetResultCache() {
  if (widgetResultCache?.workspace !== session.workspaceId || widgetResultCache?.generation !== session.workspaceGeneration) {
    widgetResultCache = {
      workspace: session.workspaceId, generation: session.workspaceGeneration, results: new Map(), orders: new Map(),
      readAt: new Map(), sequence: 0, manual: null,
    };
  }
  return widgetResultCache;
}
function beginWidgetResultRead(workspace, state, target = null) {
  const cache = currentWidgetResultCache();
  if (cache.workspace !== workspace || cachedSettingsState(workspace)?.revision !== state.revision) return null;
  return { cache, revision: state.revision, ids: state.document.widgets.map(({ id }) => id), order: ++cache.sequence, target };
}
function adoptWidgetResults(read, snapshots, replace) {
  const { cache, revision, ids, order } = read;
  if (cache !== currentWidgetResultCache() || cachedSettingsState(cache.workspace)?.revision !== revision) return false;
  if (snapshots.some(({ workbench_revision: origin }) => origin != null && origin !== revision)) return false;
  const incoming = new Map(snapshots.map(({ id, result }) => [id, result]));
  for (const id of ids) {
    const forced = cache.manual === read && read.target === id;
    if (!forced && cache.manual?.target === id && cache.manual.revision === revision) continue;
    if (order <= (cache.orders.get(id) ?? 0) || (!replace && !incoming.has(id))) continue;
    if (incoming.has(id)) {
      cache.results.set(id, incoming.get(id));
      cache.readAt.set(id, new Date().toISOString().slice(11, 19) + " UTC");
    } else {
      cache.results.delete(id);
      cache.readAt.delete(id);
    }
    // Reads started while this forced refresh was pending may have sampled
    // the previous value. A later read may supersede the manual result.
    cache.orders.set(id, forced ? cache.sequence : order);
  }
  renderWorkspaceSurfaces();
  if (currentWidgetSettingsView()) renderWidgetSettings();
  if (read.target !== null && !incoming.has(read.target)) {
    throw new Error("The widget returned no result. Refresh again to retry.");
  }
  return true;
}
async function readWidgetResults(workspace, state) {
  const read = beginWidgetResultRead(workspace, state);
  if (!read) return false;
  const results = await actionRpc("widget.results", { workspace_id: workspace }, "WidgetResults");
  return adoptWidgetResults(read, results, true);
}

async function refreshWorkspaceSurface(workspace, force = false) {
  const now = Date.now();
  const selection = session.workspaceGeneration;
  const switched = workspace !== surfaceWorkspace || selection !== surfaceWorkspaceGeneration;
  if (switched) {
    surfaceWorkspace = workspace;
    surfaceWorkspaceGeneration = selection;
    surfaceLastRead = 0;
    renderWorkspaceSurfaces();
  }
  if (!workspace || !(force || switched || now - surfaceLastRead > 12000)) return;
  const generation = ++surfaceRequest;
  surfaceLastRead = now;
  try {
    const state = await loadSettingsState(workspace);
    if (generation !== surfaceRequest || workspace !== session.workspaceId || selection !== session.workspaceGeneration) return;
    recordSettings(workspace, state);
    const reviewed = cachedSettingsState(workspace);
    if (reviewed.document.widgets.length) await readWidgetResults(workspace, reviewed);
  } catch {
    // The workbench still provides terminal controls while optional panels reconnect.
  }
}
document.addEventListener("workbench:workspace", ({ detail }) => {
  renderPaneWidgetSummary();
  syncPaneWidgetActions();
  syncSettingsBoardShortcut();
  void refreshWorkspaceSurface(detail?.id ?? null);
});
document.addEventListener("workbench:events", ({ detail }) => {
  if (syncLibraryConnection()) {
    syncWidgetEditorTemplates();
    if (browserSettings.section === "templates" && browserSettings.view && isCurrentSettingsView(browserSettings.view)) {
      renderLibrary();
      void refreshLibrary();
    }
  }
  if (detail.gap) {
    sharedStates.clear();
    widgetResultCache = null;
    clearSplitPaneCache();
  }
  if (session.workspaceId && (detail.gap || detail.events.some(({ workspace_id: workspace, action }) => workspace === session.workspaceId &&
      /^(settings\.|widget\.|sharing\.|setup\.save_and_launch)/.test(action)))) {
    void refreshWorkspaceSurface(session.workspaceId, true);
  }
});
document.addEventListener("workbench:pane", () => {
  renderSplitLayout();
  renderPaneWidgetSummary();
});
document.addEventListener("workbench:grid", renderPaneWidgetSummary);

function renderWorkspaceSurfaces() {
  renderSplitLayout();
  const state = cachedSettingsState(session.workspaceId);
  widgetSurfaces.renderCargoShortcuts(session.activeWorkspace, state?.document.pane_widgets ?? {});
  widgetSurfaces.renderPinnedWidgets(session.workspaceId, state, currentWidgetResultCache().results);
  renderPaneWidgetSummary();
}

function renderPaneWidgetSummary() {
  const grid = currentTerminalGrid();
  widgetSurfaces.renderPaneSummary({
    workspace: session.activeWorkspace,
    config: cachedSettingsState(session.workspaceId)?.document.pane_widgets ?? {},
    pane: paneSummary(),
    insight: grid?.pane_id === session.paneId ? grid.insight : null,
  });
}

export {
  cachedSettingsState, captureSettingsPanel, captureSettingsSectionVisit, currentDefinition,
  currentSettingsView, isCurrentSettingsView, readTomlFile, recordSettings,
  recordSettingsConflict, replaceSettingsDraft, revealSettingsFocus, showSettings, showSettingsSection, startSettings,
  syncWidgetActionProgress,
};
export { readBrowserPreference, syncBrowserPreferences, writeBrowserPreference } from "./workbench-browser-preferences.js";
