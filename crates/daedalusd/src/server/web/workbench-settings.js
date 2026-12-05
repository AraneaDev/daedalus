import { localReadToml } from "./workbench-client-local.js";
import { assignmentArguments, assignmentFieldValue, presetEditorField } from "./workbench-setup.js";
import {
  clearSplitPaneCache, currentSplitPercent, renderSplitLayout,
} from "./workbench-split-layout.js";
import {
  button, byId, downloadToml, element, labeledInput, on, scrollViewportWithKey, selectOptions, setValue, stableList,
  storageGet, storageSet, terminalRunnerLabels, textInput, valueOf,
} from "./workbench-ui.js";
import { createWidgetSurfaces } from "./workbench-widget-surfaces.js";
import {
  actionRpc, activeWorkspace, currentTerminalGrid, errorLabels, eventCursor, execute, inDialog, paneId, paneSummary,
  parseWorkbenchJson, refreshDiagnostics, refreshWorkspace, roleLabels, rpc, scheduleResize, setTheme,
  showDialog, stringifyWorkbenchJson, swapDialog, terminalSize, workspaceGeneration, workspaceId,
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
let editorState;
let editorOpening = 0;
let templateLibrary = { epoch: null, library: null, read: null };
const templateReconnectMessage = "The daemon reconnected. Reopen the template editor to continue.";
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
  if (workspace !== workspaceId) return;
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

function startSettings(controls) {
  navigation = controls;
  widgetSurfaces = createWidgetSurfaces({
    actionRpc, currentDefinition, renderWidgetResult, stableList, refreshWorkspaceSurface, settingsStatus,
    currentWidgetSettingsView, captureWidgetSettingsNavigation, openWidgetSettings,
    cachedSettingsState, renderWidgetDetails, renderWidgetStatus, widgetLevels, widgetStatusText,
  });
}

function readBrowserPreference(key, fallback) {
  return storageGet(localStorage, "daedalus.browser." + key) ?? fallback;
}
function writeBrowserPreference(key, value) {
  storageSet(localStorage, "daedalus.browser." + key, value);
}
function displayBrowserFont(size) {
  setValue("preference-font", size);
  setValue("preference-font-value", size);
  document.documentElement.style.setProperty("--terminal-font-size", size + "px");
}
function saveBrowserFont(size) {
  writeBrowserPreference("terminal-font", String(size));
  displayBrowserFont(size);
  scheduleResize();
}
function saveExactBrowserFont(input) {
  if (input.reportValidity()) saveBrowserFont(input.valueAsNumber);
}
function syncBrowserPreferences() {
  const font = byId("preference-font");
  const storedFont = readBrowserPreference("terminal-font", font.defaultValue);
  const number = Number(storedFont);
  const size = storedFont.trim() && Number.isFinite(number)
    ? Math.max(Number(font.min), Math.min(Number(font.max), number)) : Number(font.defaultValue);
  const theme = storageGet(localStorage, "daedalus.theme") || "system";
  setValue("preference-theme", theme);
  setValue("preference-agent", readBrowserPreference("default-agent", "shell"));
  displayBrowserFont(size);
  byId("preference-details").checked = readBrowserPreference("open-details", "false") === "true";
  byId("preference-activity").checked = readBrowserPreference("open-activity", "false") === "true";
  byId("workspace-details").open = byId("preference-details").checked;
  byId("activity").open = byId("preference-activity").checked;
}
syncBrowserPreferences();
on("preference-theme", "change", () => setTheme(valueOf("preference-theme")));
on("preference-agent", "change", () => writeBrowserPreference("default-agent", valueOf("preference-agent")));
on("preference-font", "input", ({ currentTarget }) => saveBrowserFont(currentTarget.valueAsNumber));
on("preference-font-value", "change", ({ currentTarget }) => saveExactBrowserFont(currentTarget));
on("preference-font-value", "keydown", (event) => {
  if (event.key !== "Enter" || event.isComposing) return;
  event.preventDefault();
  saveExactBrowserFont(event.currentTarget);
});
on("preference-details", "change", () => {
  writeBrowserPreference("open-details", String(byId("preference-details").checked));
  syncBrowserPreferences();
});
on("preference-activity", "change", () => {
  writeBrowserPreference("open-activity", String(byId("preference-activity").checked));
  syncBrowserPreferences();
});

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
    view.workspace === workspaceId && view.generation === workspaceGeneration;
}

function canOpenBoardFromSettings() {
  const { view } = browserSettings;
  return Boolean(view?.workspace && activeWorkspace?.id === view.workspace &&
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
  const workspace = workspaceId;
  const view = { workspace, generation: workspaceGeneration };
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
    ? state.document.assignments : activeWorkspace?.setup ?? null);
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
      return activeWorkspace?.panes.some((pane) => pane.role === role) ||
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
  if (!target || target !== workspaceId) throw new Error("The workspace changed. Reopen Settings to continue.");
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

const widgetLevels = { info: "Status", ok: "OK", warn: "Warning", error: "Error" };
function widgetStatusText(result) {
  return (widgetLevels[result.level] ?? "Status") + " · " + result.label;
}

function renderWidgetResult(result, presentation = "light_and_text", showDetails = true) {
  const block = element("div");
  block.className = "widget-result";
  if (!result) {
    block.textContent = "Widget status unavailable.";
    return block;
  }
  block.append(renderWidgetStatus(widgetStatusText(result), result.level, presentation));
  if (showDetails && result.details?.length) block.append(renderWidgetDetails(result.details));
  return block;
}

function renderWidgetDetails(entries) {
  const details = element("details");
  details.append(element("summary", "Details"));
  const list = element("dl");
  for (const [label, value] of entries) list.append(element("dt", label), element("dd", value));
  details.append(list);
  return details;
}

function renderWidgetStatus(label, level, presentation = "light_and_text") {
  const status = element("span");
  status.className = "widget-status-line";
  status.dataset.level = level;
  status.dataset.presentation = presentation;
  if (presentation !== "text") {
    const light = element("span");
    light.className = "widget-indicator";
    light.setAttribute("aria-hidden", "true");
    status.append(light);
  }
  const statusLabel = element("span", label);
  if (presentation === "light") statusLabel.className = "sr-only";
  status.append(statusLabel);
  return status;
}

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

function emptyDefinition() {
  return { sources: [], rules: [], actions: [], display: { summary: [], details: [], elements: [] } };
}
const widgetDefinitionEdits = new Set();
const widgetDefinitionJson = byId("widget-definition-json");
const widgetDraftDiscard = byId("widget-draft-discard");
const unappliedWidgetJson = "Apply the definition to the draft or discard JSON edits first.";
let widgetJsonBaseline = null;

function widgetJsonChanged() {
  return widgetJsonBaseline !== null && widgetDefinitionJson.value !== widgetJsonBaseline;
}
function setFullWidgetDefinition(text) {
  widgetJsonBaseline = text;
  widgetDefinitionJson.value = text ?? "";
  clearWidgetFieldError(widgetDefinitionJson);
  byId("widget-full-definition").hidden = text === null;
  byId("widget-full-definition-actions").hidden = text === null;
  byId("widget-definition-fields").hidden = text !== null;
}
function showUnappliedWidgetJson() {
  byId("widget-editor-status").textContent = unappliedWidgetJson;
  widgetDefinitionJson.focus();
}
const widgetFieldEditors = [["summary", "widget-bar-fields"], ["details", "widget-detail-fields"]];

function showWidgetEditorPage(page) {
  if (page !== "advanced" && widgetJsonChanged()) {
    showUnappliedWidgetJson();
    return;
  }
  if (page !== "advanced" && widgetJsonBaseline !== null) setFullWidgetDefinition(null);
  if (page === "advanced") {
    try { commitWidgetDefinitionEdits(); }
    catch (error) {
      byId("widget-editor-status").textContent = error.message;
      focusInvalidWidgetField(error);
      return;
    }
  }
  if (page === "definition" && !widgetDefinitionEdits.size) loadWidgetDefinitionFields();
  if (page === "appearance") renderWidgetAppearanceSample();
  if (page === "elements") {
    const actions = widgetElementActions();
    for (const row of byId("widget-elements").children) row.syncElementActions?.(actions);
  }
  renderWidgetEditorPage(page);
}
function renderWidgetEditorPage(page) {
  updateWidgetPreviewPlacement(page);
  const content = byId("widget-editor-content");
  for (const section of content.children) {
    section.hidden = section.dataset.widgetPage !== page;
  }
  const heading = byId("widget-editor-section-heading");
  const dialog = byId("widget-editor");
  for (const control of byId("widget-editor-pages").children) {
    if (control.dataset.widgetEditorPage === page) {
      if (control.getAttribute("aria-current") !== "true" || !dialog.open) {
        content.scrollTop = 0;
        dialog.scrollTop = 0;
      }
      control.setAttribute("aria-current", "true");
      heading.textContent = control.textContent;
      heading.dataset.icon = control.dataset.icon;
    } else {
      control.removeAttribute("aria-current");
    }
  }
}
for (const control of byId("widget-editor-pages").children) {
  control.addEventListener("click", () => showWidgetEditorPage(control.dataset.widgetEditorPage));
}
byId("widget-form").addEventListener("invalid", (event) => {
  const section = event.target.closest("[data-widget-page]");
  const firstInvalid = event.currentTarget.querySelector(":is(input, select, textarea):invalid");
  if (event.target !== firstInvalid) return;
  if (section?.hidden) showWidgetEditorPage(section.dataset.widgetPage);
  const card = event.target.closest(".widget-element");
  if (card) selectWidgetElement(card);

}, true);

async function openWidgetEditor(kind, item, definition = item?.definition, isCurrent = captureSettingsSection()) {
  if (!isCurrent()) return;
  const opening = ++editorOpening;
  const connection = kind === "template" ? currentLibraryConnection() : null;
  const canOpen = () => opening === editorOpening && isCurrent() && (!connection || libraryConnectionIsCurrent(connection));
  let baseline = browserSettings.baseline;
  if (kind === "template") {
    try {
      baseline = connection.library ?? await readLibrary(connection);
    } catch (error) {
      if (canOpen()) settingsStatus(error.message);
      return;
    }
    if (!baseline || !canOpen()) return;
  }
  const existing = kind === "template" ? baseline?.templates.some(({ id }) => id === item?.id) : Boolean(item?.id);
  editorState = {
    kind, item, existing, originalId: existing ? item.id : null,
    workspace: browserSettings.workspace, revision: baseline?.revision, conflict: null, connection,
    document: kind === "widget" ? baseline.document : null,
    templateId: item?.template ?? null, definitionVersion: 0,
    urlActionId: crypto.randomUUID(),
  };
  updateEditorMode();
  byId("widget-pinned-label").hidden = kind === "template";
  byId("widget-template-field").hidden = kind !== "widget";
  byId("save-template-from-widget").hidden = kind !== "widget";
  const preview = byId("preview-widget-editor");
  preview.disabled = !editorState.workspace;
  preview.title = preview.disabled ? "Open a workspace to preview a widget." : preview.getAttribute("aria-label");
  populateEditor(item, definition);
  showWidgetEditorPage("definition");
  editorState.savedDraft = editorDraft({ forExit: true });
  setWidgetDraftDiscard(false);
  byId("widget-editor-reload").hidden = true;
  byId("widget-editor-status").textContent = item?.template && kind === "widget" ? "Saving this definition will customize the widget." : "";
  clearWidgetPreview();
  if (byId("settings").open) swapDialog("settings", "widget-editor");
  else showDialog("widget-editor");
  if (kind === "widget") void loadWidgetTemplateChoices(editorState);
}
const widgetTemplateSelect = byId("widget-template");
function syncLoadWidgetTemplate() {
  const selected = widgetTemplateSelect.value;
  byId("load-widget-template").disabled = selected
    ? !editorState?.templateOptions?.has(selected) : !editorState?.templateId;
}
function renderWidgetTemplateChoices(editor, templates, preferred, emptyLabel) {
  const options = new Map(templates.map((template) => [template.id, template]));
  for (const template of editor.document.templates) options.set(template.id, template);
  editor.templateOptions = options;
  widgetTemplateSelect.replaceChildren(new Option(options.size || editor.templateId ? "No template" : emptyLabel, ""));
  for (const template of options.values()) widgetTemplateSelect.add(new Option(template.name, template.id));
  if (editor.templateId && !options.has(editor.templateId)) widgetTemplateSelect.add(new Option(editor.templateId, editor.templateId));
  widgetTemplateSelect.value = options.has(preferred) || preferred === "" ? preferred : editor.templateId ?? "";
  widgetTemplateSelect.disabled = !options.size && !editor.templateId;
  syncLoadWidgetTemplate();
}
async function loadWidgetTemplateChoices(editor, preferred = editor.templateId ?? "") {
  const connection = currentLibraryConnection();
  const generation = workspaceGeneration;
  editor.templateConnection = connection;
  renderWidgetTemplateChoices(editor, connection.library?.templates ?? [], preferred, "Loading templates…");
  const isCurrent = () => editorState === editor && byId("widget-editor").open &&
    editor.workspace === workspaceId && generation === workspaceGeneration && libraryConnectionIsCurrent(connection);
  try {
    const library = await readLibrary(connection);
    if (library && isCurrent()) {
      renderWidgetTemplateChoices(editor, library.templates, widgetTemplateSelect.value, "No templates available");
    }
  } catch {
    if (isCurrent()) renderWidgetTemplateChoices(editor, [], widgetTemplateSelect.value, "Templates unavailable");
  }
}
on("widget-template", "change", syncLoadWidgetTemplate);
on("load-widget-template", "click", () => {
  const editor = editorState;
  if (editor.workspace !== workspaceId || !libraryConnectionIsCurrent(editor.templateConnection)) return;
  const selected = widgetTemplateSelect.value;
  const template = editor.templateOptions.get(selected);
  if (selected && !template) return;
  editor.templateId = template?.id ?? null;
  editor.definitionVersion++;
  editor.appliedTemplate = null;
  if (template) {
    populateEditor({
      id: valueOf("widget-id"), name: template.name, pinned: byId("widget-pinned").checked,
    }, template.definition);
    editor.appliedTemplate = { template, definition: stringifyWorkbenchJson(editorDefinition()) };
  }
  clearWidgetPreview();
  byId("widget-editor-status").textContent = template ? "Template loaded. Review the draft before saving." : "Template link removed.";
  syncLoadWidgetTemplate();
  if (!template) widgetTemplateSelect.focus({ preventScroll: true });
});

function updateEditorMode() {
  const { kind, existing } = editorState;
  byId("widget-editor-heading").textContent = (existing ? "Edit " : "New ") + kind;
  const save = byId("save-widget-editor");
  const saveLabel = "Save " + kind;
  save.querySelector(".widget-editor-action-full").textContent = saveLabel;
  save.setAttribute("aria-label", saveLabel);
  save.title = saveLabel;
  save.dataset.agentAction = kind === "template" ? "widget.template.update" : existing ? "widget.update" : "widget.create";
  byId("widget-id").readOnly = existing;
}
function populateEditor(item, defined) {
  for (const field of byId("widget-form").querySelectorAll("[aria-invalid]")) clearWidgetFieldError(field);
  setValue("widget-id", item?.id ?? (editorState.kind === "template" ? "template-" : "widget-") + crypto.randomUUID());
  setValue("widget-name", item?.name ?? "");
  byId("widget-pinned").checked = Boolean(item?.pinned ?? (!item && editorState.kind === "widget"));
  setFullWidgetDefinition(null);
  populateWidgetDefinition(defined ?? emptyDefinition());
}
function populateWidgetDefinition({ display = {}, sources = [], rules = [], actions = [] }) {
  const appearance = display.appearance ?? {};
  widgetAppearanceOption("style").value = display.style ?? "badge";
  setValue("widget-icon", display.icon);
  setValue("widget-primary-action", display.primary_action);
  setValue("widget-accent", appearance.accent);
  setValue("widget-width", appearance.width);
  widgetAppearanceOption("density").value = appearance.density ?? "standard";
  widgetAppearanceOption("surface").value = appearance.surface ?? "automatic";
  widgetAppearanceOption("status-option").value = appearance.status ?? "light_and_text";
  for (const [id, value] of Object.entries({
    sources, rules, actions, summary: display.summary ?? [], details: display.details ?? [],
  })) setWidgetJsonArray(id, value);
  widgetDefinitionEdits.clear();
  loadWidgetDefinitionFields();
  if (editorState) editorState.observedKeys = null;
  renderObservedWidgetKeys();
  byId("widget-elements").replaceChildren();
  (display.elements ?? []).forEach((entry) => addWidgetElement(entry));
  selectedWidgetElement = byId("widget-elements").firstElementChild;
  showAllWidgetElements = byId("widget-elements").children.length > 1;
  updateElementOrder();
  renderWidgetAppearanceSample();
}

function widgetAppearanceOption(name) {
  return byId("widget-form").elements.namedItem("widget-" + name);
}
function widgetEditorAppearance() {
  return {
    icon: valueOf("widget-icon").trim() || null,
    style: widgetAppearanceOption("style").value,
    appearance: {
      accent: valueOf("widget-accent").trim() || null,
      width: valueOf("widget-width") ? Number(valueOf("widget-width")) : null,
      density: widgetAppearanceOption("density").value,
      surface: widgetAppearanceOption("surface").value,
      status: widgetAppearanceOption("status-option").value,
    },
  };
}
function renderWidgetAppearanceSample() {
  const name = valueOf("widget-name").trim() || "Widget";
  const display = widgetEditorAppearance();
  const actions = display.style === "button" ? [{ id: "sample", label: name }] : [];
  if (actions.length) display.primary_action = "sample";
  byId("widget-appearance-preview").replaceChildren(widgetSurfaces.renderWidgetStripItem(
    name, { display, actions }, { label: "Ready", level: "ok", details: [] }));
}
on("widget-editor-appearance", "input", renderWidgetAppearanceSample);

function availableWidgetEditorArray(name) {
  try { return readJsonArray("widget-" + name, name); }
  catch { return null; }
}
function loadWidgetDefinitionFields() {
  const sources = availableWidgetEditorArray("sources");
  const source = sources?.[0];
  const command = source?.kind === "command" && Array.isArray(source.command?.argv) ? source : null;
  const inlineValue = (value) => typeof value === "string" && value.trim() === value && !/[\r\n]/.test(value);
  const editable = Boolean(sources && (sources.length === 0 || (sources.length === 1 &&
    ((command && inlineValue(command.command.argv[0])) || (source?.kind === "published" && inlineValue(source.key))))));
  byId("widget-quick-source").hidden = !editable;
  byId("widget-quick-source").disabled = !editable;
  byId("widget-quick-source-note").hidden = editable;
  setValue("widget-source-type", source?.kind === "published" ? "published" : "command");
  showQuickWidgetSource();
  setValue("widget-executable", command?.command.argv[0]);
  setValue("widget-arguments", command ? stringifyWorkbenchJson(command.command.argv.slice(1)) : "");
  setValue("widget-published-key", source?.kind === "published" ? source.key : "");
  setValue("widget-refresh-seconds", command?.refresh?.interval_seconds);
  setValue("widget-command-output", command?.output?.kind ?? "exit_status");
  for (const [name, id] of widgetFieldEditors) {
    const fields = availableWidgetEditorArray(name);
    const simple = fields?.every((field) => typeof field?.source === "string" && typeof field.field === "string" &&
      !/[:,\r\n]/.test(field.source) && !/[,\r\n]/.test(field.field) && !field.field.startsWith('"') &&
      field.source.trim() === field.source && field.field.trim() === field.field);
    byId(id).disabled = !simple;
    byId(id).placeholder = simple ? "source:field" : "Edit in Advanced";
    setValue(id, simple ? fields.map(({ source, field }) => source + ":" + field).join(", ") : "");
  }
  const actions = availableWidgetEditorArray("actions");
  byId("widget-open-url").disabled = !actions;
  setValue("widget-open-url", actions?.find((action) => action?.kind === "open_url")?.url);
  setWidgetClickOptions(actions, valueOf("widget-primary-action"));
}
function widgetActionsWithUrl(actions) {
  const index = actions.findIndex((action) => action?.kind === "open_url");
  const url = valueOf("widget-open-url").trim();
  const updated = [...actions];
  if (index >= 0) {
    if (url) updated[index] = { ...updated[index], url };
    else updated.splice(index, 1);
  } else if (url) {
    updated.push({ id: editorState.urlActionId, label: "Open link", kind: "open_url", url });
  }
  return updated;
}
function setWidgetClickOptions(actions, selected) {
  const select = byId("widget-on-click");
  select.disabled = !actions;
  select.replaceChildren(new Option("View details", ""));
  for (const action of actions ?? []) {
    if (action?.id && action.label) select.add(new Option(action.label, action.id));
  }
  if (selected && ![...select.options].some(({ value }) => value === selected)) {
    select.add(new Option("Configured action · " + selected, selected));
  }
  select.value = selected;
}
function showQuickWidgetSource() {
  const type = valueOf("widget-source-type");
  for (const field of byId("widget-quick-source").querySelectorAll("[data-widget-source]")) {
    field.hidden = field.dataset.widgetSource !== type;
    field.querySelector("input, select").disabled = field.hidden;
  }
}
function editQuickWidgetSource() {
  widgetDefinitionEdits.add("sources");
  if (editorState) editorState.observedKeys = null;
  renderObservedWidgetKeys();
}
on("widget-quick-source", "input", editQuickWidgetSource);
on("widget-source-type", "change", () => {
  showQuickWidgetSource();
  editQuickWidgetSource();
  clearChangedWidgetPreview();
});
for (const [name, id] of widgetFieldEditors) on(id, "input", () => widgetDefinitionEdits.add(name));
on("widget-on-click", "input", () => widgetDefinitionEdits.add("click"));
on("widget-open-url", "input", () => {
  widgetDefinitionEdits.add("url");
  const actions = availableWidgetEditorArray("actions");
  if (!actions) return;
  const selected = valueOf("widget-on-click");
  const previous = actions.find((action) => action?.kind === "open_url")?.id ?? editorState.urlActionId;
  setWidgetClickOptions(widgetActionsWithUrl(actions), !valueOf("widget-open-url").trim() && selected === previous ? "" : selected);
});

function editWidgetSource(previous) {
  const id = previous?.id ?? "main";
  if (valueOf("widget-source-type") === "published") {
    const key = valueOf("widget-published-key").trim();
    return key ? [{ id, kind: "published", key }] : [];
  }
  const executable = valueOf("widget-executable").trim();
  const args = valueOf("widget-arguments").trim() ? readJsonArray("widget-arguments", "Arguments") : [];
  const interval = valueOf("widget-refresh-seconds");
  if (interval && (!Number.isInteger(Number(interval)) || !byId("widget-refresh-seconds").validity.valid)) {
    throw new Error("Use a positive refresh interval in seconds.");
  }
  const kind = valueOf("widget-command-output");
  if (!executable) {
    if (args.length || interval || kind !== "exit_status") throw new Error("Enter an executable for the command settings.");
    return [];
  }
  const source = previous?.kind === "command" ? previous : {};
  const refresh = { ...source.refresh };
  if (interval) refresh.interval_seconds = Number(interval);
  else delete refresh.interval_seconds;
  return [{
    ...source, id, kind: "command", command: { ...source.command, argv: [executable, ...args] },
    refresh, output: source.output?.kind === kind ? source.output : { kind },
  }];
}
function editWidgetFields(input, previous) {
  const retained = [...previous];
  return input.value.split(",").filter((entry) => entry.trim()).map((entry) => {
    const separator = entry.indexOf(":");
    const source = separator < 0 ? "" : entry.slice(0, separator).trim();
    const field = entry.slice(separator + 1).trim();
    if (!source || !field || field.startsWith('"')) {
      throw new WidgetFieldError(input, "Use comma-separated source:field selectors.");
    }
    const match = retained.findIndex((entry) => entry.source === source && entry.field === field);
    return match < 0 ? { source, field } : retained.splice(match, 1)[0];
  });
}
function widgetDefinitionFieldUpdates() {
  const values = new Map();
  const setJson = (name, value) => values.set("widget-" + name, stringifyWorkbenchJson(value, 2));
  if (widgetDefinitionEdits.has("sources")) {
    const [source] = readJsonArray("widget-sources", "Sources");
    setJson("sources", editWidgetSource(source));
  }
  if (widgetDefinitionEdits.has("url")) {
    if (!byId("widget-open-url").validity.valid) throw new Error("Enter a complete URL.");
    setJson("actions", widgetActionsWithUrl(readJsonArray("widget-actions", "Actions")));
  }
  for (const [name, id] of widgetFieldEditors) {
    if (widgetDefinitionEdits.has(name)) {
      setJson(name, editWidgetFields(byId(id), readJsonArray("widget-" + name, name)));
    }
  }
  if (widgetDefinitionEdits.has("click") || widgetDefinitionEdits.has("url")) {
    values.set("widget-primary-action", valueOf("widget-on-click"));
  }
  return values;
}
function commitWidgetDefinitionEdits() {
  for (const [id, value] of widgetDefinitionFieldUpdates()) {
    const field = byId(id);
    field.value = value;
    field.removeAttribute("aria-invalid");
  }
  widgetDefinitionEdits.clear();
}

const widgetElementOptions = [["label", "Label"], ["status", "Status"], ["counter", "Counter"], ["progress", "Progress"], ["button", "Button"]];
const widgetElementSelect = byId("widget-element-select");
const widgetElements = byId("widget-elements");
const widgetElementPrevious = byId("previous-widget-element");
const widgetElementNext = byId("next-widget-element");
const widgetElementToggle = byId("toggle-widget-elements");
let selectedWidgetElement = null;
let showAllWidgetElements = false;

function widgetElementField(parent, id, label, input) {
  input.id = id;
  const wrapper = element("label");
  wrapper.className = "workspace-composer-field";
  const caption = element("span", label);
  if (input.tagName === "SELECT") {
    caption.id = id + "-caption";
    input.setAttribute("aria-labelledby", caption.id);
  }
  wrapper.append(caption, input);
  parent.append(wrapper);
  return wrapper;
}

function widgetElementActions() {
  const actions = availableWidgetEditorArray("actions") ?? [];
  return widgetDefinitionEdits.has("url") ? widgetActionsWithUrl(actions) : actions;
}

function addWidgetElement(entry) {
  const id = "element-" + crypto.randomUUID();
  const group = element("fieldset");
  group.id = id;
  group.className = "widget-element";
  const legend = element("legend");
  group.append(legend);
  const type = selectOptions(widgetElementOptions, entry.kind);
  widgetElementField(group, id + "-type", "Element type", type);
  const fields = element("div");
  fields.className = "widget-element-fields";
  group.append(fields);
  const controls = element("div");
  controls.className = "controls";
  function move(direction) {
    const other = direction < 0 ? group.previousElementSibling : group.nextElementSibling;
    if (other) {
      group.parentElement.insertBefore(direction < 0 ? group : other, direction < 0 ? other : group);
      updateElementOrder();
      const moved = direction < 0 ? up : down;
      (moved.disabled ? (direction < 0 ? down : up) : moved).focus();
    }
  }
  const up = button("Move up", () => move(-1), null, "chevron-up");
  const down = button("Move down", () => move(1), null, "chevron-down");
  const remove = button("Remove element", () => {
    const next = group.nextElementSibling ?? group.previousElementSibling;
    group.remove();
    selectedWidgetElement = next;
    updateElementOrder();
    if (next) next.focusEditor();
    else byId("add-widget-element").focus();
  }, null, "close");
  for (const action of [up, down, remove]) {
    const label = action.textContent;
    action.title = label;
    action.setAttribute("aria-label", label);
    const full = element("span", label);
    full.className = "widget-element-action-full";
    action.replaceChildren(full);
  }
  const compactRemove = element("span", "Remove");
  compactRemove.className = "widget-element-action-compact";
  remove.append(compactRemove);
  controls.append(up, down, remove);
  group.append(controls);
  group.reorder = { legend, up, down, type };
  group.focusEditor = () => (byId(id + "-field") ?? fields.querySelector("input") ?? type).focus();

  function renderFields(value) {
    fields.replaceChildren();
    group.syncElementActions = null;
    const inputs = {};
    const add = (key, label, fieldValue, fieldType = "text") => {
      const input = textInput();
      input.type = fieldType;
      input.value = fieldValue ?? "";
      if (fieldType === "number") input.min = "1";
      input.required = key !== "label";
      widgetElementField(fields, id + "-" + key, label, input);
      inputs[key] = input;
    };
    if (type.value === "label") add("text", "Label text", value.text);
    if (type.value === "button") {
      const chooser = element("select");
      const row = widgetElementField(fields, id + "-pick-action", "Action", chooser);
      add("action", "Action ID", value.action);
      const input = inputs.action;
      const syncChoice = () => {
        const id = input.value.trim();
        chooser.value = [...chooser.options].some((option) => option.value === id) ? id : "";
      };
      group.syncElementActions = (actions) => {
        chooser.replaceChildren(new Option("Select an action", ""));
        for (const action of actions) {
          if (action?.id && action.label) chooser.add(new Option(action.label, action.id));
        }
        chooser.disabled = chooser.options.length === 1;
        row.hidden = chooser.disabled;
        syncChoice();
      };
      group.syncElementActions(widgetElementActions());
      chooser.addEventListener("change", () => {
        if (!chooser.value) {
          syncChoice();
          return;
        }
        input.value = chooser.value;
        input.dispatchEvent(new Event("input", { bubbles: true }));
      });
      input.addEventListener("input", syncChoice);
    }
    if (["counter", "progress"].includes(type.value)) {
      add("source", "Source ID", value.source);
      add("field", "Field", value.field);
      add("label", "Field label", value.label);
      if (type.value === "progress") add("max", "Maximum", value.max ?? 100, "number");
    }
    group.elementData = () => ({
      kind: type.value,
      ...Object.fromEntries(Object.entries(inputs).map(([key, input]) => [key, key === "max" ? readProgressMaximum(input.value) : input.value.trim() || null])),
    });
  }
  type.addEventListener("change", () => {
    const value = ["counter", "progress"].includes(type.value)
      ? Object.fromEntries(["source", "field", "label"].map((key) => [key, byId(id + "-" + key)?.value]))
      : {};
    renderFields(value);
    updateElementOrder();
  });
  renderFields(entry);
  widgetElements.append(group);
  return group;
}
function updateElementOrder() {
  const rows = [...widgetElements.children];
  const selected = widgetElementSelect.value;
  const options = [new Option("Choose element", "")];
  rows.forEach((row, index) => {
    const { legend, up, down, type } = row.reorder;
    legend.textContent = "Element " + (index + 1);
    up.disabled = index === 0;
    down.disabled = index === rows.length - 1;
    const kind = type.selectedOptions[0]?.textContent;
    options.push(new Option(kind ? legend.textContent + " · " + kind : legend.textContent, row.id));
  });
  widgetElementSelect.replaceChildren(...options);
  widgetElementSelect.value = rows.some((row) => row.id === selected) ? selected : "";
  byId("widget-element-navigation").hidden = rows.length < 2;
  syncWidgetElementNavigation();
  renderSelectedWidgetElement();
  clearChangedWidgetPreview();
}
function renderSelectedWidgetElement() {
  const rows = [...widgetElements.children];
  const index = rows.indexOf(selectedWidgetElement);
  widgetElements.classList.toggle("widget-elements-compact", !showAllWidgetElements);
  for (const row of rows) {
    row.hidden = !showAllWidgetElements && row !== selectedWidgetElement;
    row.reorder.legend.classList.toggle("sr-only", !showAllWidgetElements);
  }
  byId("widget-element-stepper").hidden = rows.length < 2;
  byId("widget-element-view").hidden = index < 0;
  widgetElementToggle.hidden = rows.length < 2;
  widgetElementPrevious.disabled = index <= 0;
  widgetElementNext.disabled = index < 0 || index === rows.length - 1;
  widgetElementToggle.textContent = showAllWidgetElements ? "Show selected element" : "Show all elements";
  const kind = selectedWidgetElement?.reorder.type.selectedOptions[0]?.textContent;
  byId("widget-element-position").textContent = kind ? kind + " · " + (index + 1) + " of " + rows.length : "";
  const outline = byId("widget-element-list");
  const entries = rows.map((row) => [row.id, row.reorder.type.selectedOptions[0]?.textContent]);
  stableList(outline, JSON.stringify([entries, index]), () => entries.map(([id, label], position) => {
    const choice = button(label + " element " + (position + 1), () => {
      const row = byId(id);
      selectWidgetElement(row);
      row.focusEditor();
    });
    choice.dataset.focusKey = id;
    if (position === index) choice.setAttribute("aria-current", "true");
    return choice;
  }));
}
function selectWidgetElement(row) {
  selectedWidgetElement = row;
  renderSelectedWidgetElement();
}
function stepWidgetElement(direction) {
  const row = direction < 0 ? selectedWidgetElement?.previousElementSibling : selectedWidgetElement?.nextElementSibling;
  if (!row) return;
  selectWidgetElement(row);
  const control = direction < 0 ? widgetElementPrevious : widgetElementNext;
  const other = direction < 0 ? widgetElementNext : widgetElementPrevious;
  if (control.disabled) other.focus();
  if (showAllWidgetElements) row.scrollIntoView({ block: "nearest" });
}
function syncWidgetElementNavigation() {
  byId("go-to-widget-element").disabled = !widgetElementSelect.value;
}
on("widget-element-select", "change", syncWidgetElementNavigation);
on("go-to-widget-element", "click", () => {
  const row = byId(widgetElementSelect.value);
  if (!row) return;
  selectWidgetElement(row);
  row.focusEditor();
});
on("previous-widget-element", "click", () => stepWidgetElement(-1));
on("next-widget-element", "click", () => stepWidgetElement(1));
on("toggle-widget-elements", "click", () => {
  showAllWidgetElements = !showAllWidgetElements;
  renderSelectedWidgetElement();
});
for (const shortcut of byId("widget-element-additions").querySelectorAll("[data-element-kind]")) {
  shortcut.addEventListener("click", () => {
    const kind = shortcut.dataset.elementKind;
    const entry = { kind };
    if (kind === "counter" || kind === "progress") {
      entry.source = availableWidgetEditorArray("sources")?.[0]?.id ?? "main";
      entry.field = "count";
    }
    if (kind === "button") {
      entry.action = widgetElementActions()[0]?.id;
    }
    const row = addWidgetElement(entry);
    selectedWidgetElement = row;
    updateElementOrder();
    row.focusEditor();
  });
}

function readProgressMaximum(value) {
  const invalid = "Progress maximum must be an integer from 1 to 9223372036854775807.";
  const decimal = /^(\d*)(?:\.(\d+))?(?:e([+-]?\d+))?$/i.exec(value);
  if (!decimal) throw new Error(invalid);
  const [, whole, fraction = "", exponent = 0] = decimal;
  const digits = (whole + fraction).replace(/^0+/, "");
  const length = digits.length + Number(exponent) - fraction.length;
  if (!digits || length < 1 || length > 19 || /[1-9]/.test(digits.slice(length))) throw new Error(invalid);
  const maximum = BigInt(digits.padEnd(length, "0").slice(0, length));
  if (maximum > 9223372036854775807n) throw new Error(invalid);
  return maximum <= Number.MAX_SAFE_INTEGER ? Number(maximum) : maximum;
}

class WidgetFieldError extends Error {
  constructor(field, message) {
    super(message);
    this.field = field;
  }
}
function isWidgetJsonObject(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}
function setWidgetJsonArray(name, value) {
  const field = byId("widget-" + name);
  field.value = stringifyWorkbenchJson(value, 2);
  field.removeAttribute("aria-invalid");
}
function readJsonArray(id, label) {
  const field = byId(id);
  const argumentList = id === "widget-arguments";
  try {
    const value = parseWorkbenchJson(field.value);
    if (Array.isArray(value) &&
      value.every(argumentList ? (entry) => typeof entry === "string" : isWidgetJsonObject)) return value;
  } catch { /* Preserve the input for correction. */ }
  throw new WidgetFieldError(field, label + " must be a JSON array of " + (argumentList ? "strings." : "objects."));
}
function clearWidgetFieldError(field) {
  field.removeAttribute("aria-invalid");
  field.removeAttribute("aria-errormessage");
  const status = byId("widget-editor-status");
  if (field.id && status.firstElementChild?.dataset.widgetInvalidField === field.id) {
    status.textContent = "";
  }
}
function showWidgetFieldError(field, message) {
  if (widgetJsonBaseline !== null && field !== widgetDefinitionJson) setFullWidgetDefinition(null);
  const section = field.closest("[data-widget-page]");
  if (section?.hidden) renderWidgetEditorPage(section.dataset.widgetPage);
  const disclosure = field.closest("details");
  if (disclosure) disclosure.open = true;
  const note = element("span", message);
  note.dataset.widgetInvalidField = field.id;
  byId("widget-editor-status").replaceChildren(note);
  field.setAttribute("aria-invalid", "true");
  field.setAttribute("aria-errormessage", "widget-editor-status");
  (field.closest(".widget-json-field") ?? field).scrollIntoView({ block: "nearest", inline: "nearest" });
  field.focus({ preventScroll: true });
}
function focusInvalidWidgetField(error) {
  if (error instanceof WidgetFieldError && byId("widget-editor").open) {
    showWidgetFieldError(error.field, error.message);
  }
}
function widgetRequiredFieldMessage(field) {
  return `Enter ${field.id === "widget-name" ? "a name" : "an ID"} for the ${editorState.kind}.`;
}
byId("widget-form").addEventListener("invalid", (event) => {
  event.preventDefault();
  const field = event.target;
  if (field !== event.currentTarget.querySelector(":is(input, select, textarea):invalid")) return;
  if (widgetJsonChanged()) {
    showUnappliedWidgetJson();
    return;
  }
  const message = field.matches("#widget-id, #widget-name") ? widgetRequiredFieldMessage(field) : field.validationMessage;
  showWidgetFieldError(field, message);
}, true);
function editorDefinition() {
  if (widgetJsonChanged()) {
    widgetDefinitionJson.focus();
    throw new Error(unappliedWidgetJson);
  }
  try {
    commitWidgetDefinitionEdits();
    return {
      sources: readJsonArray("widget-sources", "Sources"),
      rules: readJsonArray("widget-rules", "Rules"),
      actions: readJsonArray("widget-actions", "Actions"),
      display: {
        ...widgetEditorAppearance(),
        primary_action: valueOf("widget-primary-action").trim() || null,
        summary: readJsonArray("widget-summary", "Summary fields"),
        details: readJsonArray("widget-details", "Detail fields"),
        elements: [...byId("widget-elements").children].map((node) => node.elementData()),
      },
    };
  } catch (error) {
    focusInvalidWidgetField(error);
    throw error;
  }
}
function readFullWidgetDefinition() {
  let definition;
  try { definition = parseWorkbenchJson(widgetDefinitionJson.value); }
  catch { throw new Error("Enter valid widget definition JSON."); }
  const object = isWidgetJsonObject;
  if (!object(definition)) throw new Error("Enter a widget definition JSON object.");
  const { display = {}, sources = [], rules = [], actions = [] } = definition;
  if (!object(display) || (display.appearance !== undefined && !object(display.appearance))) {
    throw new Error("Display and Appearance must be JSON objects.");
  }
  const { appearance = {}, summary = [], details = [], elements = [] } = display;
  for (const [value, keys] of [
    [definition, ["sources", "display", "rules", "actions"]],
    [display, ["icon", "style", "primary_action", "summary", "details", "elements", "appearance"]],
    [appearance, ["accent", "width", "density", "surface", "status"]],
  ]) {
    const unknown = Object.keys(value).find((key) => !keys.includes(key));
    if (unknown) throw new Error("Unrecognized definition field: " + unknown + ".");
  }
  for (const [label, items] of Object.entries({ Sources: sources, Rules: rules, Actions: actions, Summary: summary, Details: details, Elements: elements })) {
    if (!Array.isArray(items) || !items.every(object)) throw new Error(label + " must be a JSON array of objects.");
  }
  for (const [options, value] of [["style", display.style], ["density", appearance.density],
    ["surface", appearance.surface], ["status-option", appearance.status]]) {
    if (value !== undefined && ![...widgetAppearanceOption(options)].some((input) => input.value === value)) {
      throw new Error("Select a supported " + options.replace("-", " ") + " in the definition.");
    }
  }
  if ([display.icon, display.primary_action, appearance.accent].some((value) => value != null && typeof value !== "string")) {
    throw new Error("Icon, primary action, and accent must be text.");
  }
  if (appearance.width != null && (!Number.isInteger(appearance.width) || appearance.width < 110 || appearance.width > 1024)) {
    throw new Error("Preferred width must be an integer from 110 to 1024.");
  }
  const required = { label: ["text"], status: [], counter: ["source", "field"], progress: ["source", "field"], button: ["action"] };
  for (const [index, entry] of elements.entries()) {
    if (!widgetElementOptions.some(([kind]) => kind === entry.kind) ||
      required[entry.kind].some((key) => typeof entry[key] !== "string") ||
      (entry.label != null && typeof entry.label !== "string")) {
      throw new Error("Check the kind and text fields of element " + (index + 1) + ".");
    }
    if (entry.kind === "progress") readProgressMaximum(String(entry.max ?? 100));
  }
  return definition;
}
on("edit-full-widget-definition", "click", () => {
  const status = byId("widget-editor-status");
  try {
    setFullWidgetDefinition(stringifyWorkbenchJson(editorDefinition(), 2));
    status.textContent = "";
    widgetDefinitionJson.focus();
    widgetDefinitionJson.setSelectionRange(0, 0);
    widgetDefinitionJson.scrollTop = 0;
    widgetDefinitionJson.scrollLeft = 0;
  } catch (error) {
    status.textContent = error.message;
  }
});
function closeFullWidgetDefinition() {
  setFullWidgetDefinition(null);
  byId("edit-full-widget-definition").focus();
}
on("discard-widget-definition", "click", () => {
  closeFullWidgetDefinition();
  byId("widget-editor-status").textContent = "JSON edits discarded.";
});
on("apply-widget-definition", "click", () => {
  const status = byId("widget-editor-status");
  try {
    populateWidgetDefinition(readFullWidgetDefinition());
    editorState.definitionVersion++;
    closeFullWidgetDefinition();
    clearWidgetPreview();
    status.textContent = "Definition applied to the draft.";
  } catch (error) {
    widgetDefinitionJson.setAttribute("aria-invalid", "true");
    status.textContent = error.message;
    widgetDefinitionJson.focus();
  }
});
on("widget-editor", "cancel", (event) => {
  if (event.currentTarget.dataset.busy) return;
  if (!widgetDraftDiscard.hidden) {
    event.preventDefault();
    keepWidgetDraft();
  } else if (guardWidgetDraftExit(document.activeElement)) {
    event.preventDefault();
  }
});
on("save-template-from-widget", "click", (event) => {
  const editor = editorState;
  if (editor?.kind !== "widget") return;
  const widgetId = byId("widget-id");
  // A new library template has its own ID.
  widgetId.required = false;
  const valid = byId("widget-form").reportValidity();
  widgetId.required = true;
  if (!valid) return;

  const generation = workspaceGeneration;
  const isCurrent = () => editorState === editor && byId("widget-editor").open &&
    editor.workspace === workspaceId && generation === workspaceGeneration;
  const status = byId("widget-editor-status");
  const reconnectMessage = "The daemon reconnected. Save as template again to use the current library.";
  void inDialog("widget-editor", "widget-editor-status", event.currentTarget, async () => {
    try {
      const name = valueOf("widget-name").trim();
      if (!name) throw new Error("Enter a template name.");
      const template = { id: "template-" + crypto.randomUUID(), name, definition: editorDefinition() };
      const connection = currentLibraryConnection();
      const baseline = connection.library ?? await readLibrary(connection);
      if (!isCurrent()) return;
      if (!baseline) throw new Error(reconnectMessage);
      const { library, conflict } = await updateLibrary(connection, baseline.revision,
        [...baseline.templates, template], reconnectMessage);
      if (!isCurrent()) return;
      editor.templateConnection = connection;
      renderWidgetTemplateChoices(editor, library.templates, widgetTemplateSelect.value, "No templates available");
      status.textContent = conflict ? "Template library changed. Save as template again to retry." : "Template saved.";
    } catch (error) {
      if (isCurrent()) throw error;
    }
  }, "Saving template…");
});

const widgetPreviewReady = "Preview ready.";
const widgetPreviewStale = "Preview is out of date. Preview again to check the current draft.";
const widgetPreviewError = "Preview reported an error.";

function renderObservedWidgetKeys() {
  const group = byId("widget-observed-fields");
  const select = byId("widget-observed-key");
  const keys = Object.entries(editorState?.observedKeys ?? {}).flatMap(([source, fields]) =>
    fields.map((field) => source + ":" + field)).filter((key) => !key.includes(","));
  group.hidden = !keys.length;
  const previous = select.value;
  select.replaceChildren(...keys.map((key) => {
    const option = element("option", key);
    option.value = key;
    return option;
  }));
  if (keys.includes(previous)) select.value = previous;
}
for (const [action, field] of [["widget-use-bar-key", "widget-bar-fields"], ["widget-use-detail-key", "widget-detail-fields"]]) {
  on(action, "click", () => {
    const key = valueOf("widget-observed-key");
    const input = byId(field);
    if (!key || input.disabled) return;
    const keys = input.value.split(",").map((value) => value.trim()).filter(Boolean);
    if (!keys.includes(key)) {
      keys.push(key);
      input.value = keys.join(", ");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    }
    byId("widget-manual-fields").open = true;
    input.focus();
  });
}

function updateWidgetPreviewPlacement(page) {
  const section = byId("widget-editor-elements");
  const preview = byId("widget-preview-result");
  const visible = page === "elements";
  if (visible) byId("widget-elements-preview").append(preview);
  else byId("widget-editor-status").after(preview);
  if (!visible) setCompactWidgetPreview(false);
}
function setCompactWidgetPreview(show) {
  byId("widget-elements-layout").toggleAttribute("data-preview", show);
  const control = byId("toggle-element-preview");
  control.setAttribute("aria-pressed", String(show));
  control.textContent = show ? "Show elements" : "Show preview";
}
on("toggle-element-preview", "click", (event) => {
  setCompactWidgetPreview(event.currentTarget.getAttribute("aria-pressed") !== "true");
});

function clearWidgetPreview() {
  byId("widget-preview-result").replaceChildren();
  const status = byId("widget-editor-status");
  if ([widgetPreviewReady, widgetPreviewError, widgetPreviewStale].includes(status.textContent)) status.textContent = "";
  if (editorState) editorState.previewDraft = null;
}
function clearChangedWidgetPreview() {
  if (editorState?.previewDraft != null && editorDraft() !== editorState.previewDraft) {
    clearWidgetPreview();
    byId("widget-editor-status").textContent = widgetPreviewStale;
  }
}
on("widget-form", "input", (event) => {
  clearWidgetFieldError(event.target);
  clearChangedWidgetPreview();
});
on("widget-form", "change", clearChangedWidgetPreview);

on("preview-widget-editor", "click", (event) => {
  if (!byId("widget-form").reportValidity()) return;
  const status = byId("widget-editor-status");
  const pending = "Previewing widget…";
  void inDialog("widget-editor", "widget-editor-status", event.currentTarget, async () => {
    if (editorState.workspace !== workspaceId) throw new Error("Select the original workspace before previewing.");
    const name = valueOf("widget-name").trim();
    const definition = editorDefinition();
    const editor = editorState;
    const version = editor.definitionVersion;
    const generation = workspaceGeneration;
    const draft = editorDraft();
    const isCurrent = () => editorState === editor && editor.definitionVersion === version &&
      editor.workspace === workspaceId && workspaceGeneration === generation && byId("widget-editor").open &&
      editorDraft() === draft;
    clearWidgetPreview();
    const result = await actionRpc("widget.preview", { workspace_id: editor.workspace, name, definition }, "WidgetResult")
      .catch((error) => { if (isCurrent()) throw error; });
    if (!isCurrent()) {
      if (editorState === editor && status.textContent === pending) status.textContent = widgetPreviewStale;
      return;
    }
    editor.previewDraft = draft;
    editor.observedKeys = result.observed_keys ?? null;
    renderObservedWidgetKeys();
    const card = widgetSurfaces.renderWidgetStripItem(name, definition, result);
    const requested = [...definition.display.summary, ...definition.display.details, ...definition.display.elements]
      .filter(({ source, field }) => source && field);
    const missing = editor.observedKeys ? [...new Set(requested.filter(({ source, field }) => !editor.observedKeys[source]?.includes(field))
      .map(({ source, field }) => source + ":" + field))] : [];
    const panel = byId("widget-preview-result");
    panel.replaceChildren(card);
    if (missing.length) panel.append(element("p", "Unavailable fields · " + missing.join(", ")));
    if (!byId("widget-editor-elements").hidden) setCompactWidgetPreview(true);
    status.textContent = result.level === "error" ? widgetPreviewError : widgetPreviewReady;
  }, pending);
});

function returnToSettings() {
  setWidgetDraftDiscard(false);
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
}
function setWidgetDraftDiscard(show) {
  widgetDraftDiscard.hidden = !show;
  byId("widget-editor-pages").inert = show;
  byId("widget-editor-content").inert = show;
  byId("widget-draft-discard-status").textContent = show ? "Discard unsaved changes?" : "";
}
function guardWidgetDraftExit(origin) {
  if (widgetJsonChanged()) {
    showUnappliedWidgetJson();
    return true;
  }
  if (!editorState || (editorDraft({ forExit: true }) === editorState.savedDraft &&
      !widgetHasUnsubmittedTemplate(editorState, editorState.submittedTemplate))) return false;
  editorState.discardOrigin = origin;
  setWidgetDraftDiscard(true);
  byId("keep-widget-draft").focus();
  return true;
}
function keepWidgetDraft() {
  const { discardOrigin } = editorState;
  editorState.discardOrigin = null;
  setWidgetDraftDiscard(false);
  const target = byId("widget-editor").contains(discardOrigin) &&
    discardOrigin.getClientRects().length && !discardOrigin.matches(":disabled")
    ? discardOrigin : byId("back-widget-editor");
  target.focus();
}
on("back-widget-editor", "click", (event) => {
  if (!byId("widget-editor").dataset.busy && !guardWidgetDraftExit(event.currentTarget)) returnToSettings();
});
on("keep-widget-draft", "click", keepWidgetDraft);
on("discard-widget-draft", "click", returnToSettings);
on("widget-draft-discard", "keydown", (event) => {
  if (event.key !== "Tab" || event.altKey || event.ctrlKey || event.metaKey) return;
  const keep = byId("keep-widget-draft");
  const discard = byId("discard-widget-draft");
  if (event.target !== (event.shiftKey ? keep : discard)) return;
  event.preventDefault();
  (event.shiftKey ? discard : keep).focus();
});
function editorDraft({ forExit = false } = {}) {
  // Retain every raw input when matching an in-flight save. Exit compares the
  // authoritative fields, with pending quick edits applied without mutating them.
  let projected;
  if (forExit) {
    if (widgetDefinitionEdits.has("sources") && byId("widget-refresh-seconds").validity.badInput) return null;
    try { projected = widgetDefinitionFieldUpdates(); }
    catch { return null; }
  }
  return JSON.stringify([editorState.templateId, widgetJsonChanged() ? widgetDefinitionJson.value : null,
    ...[...byId("widget-form").querySelectorAll("input, select, textarea")]
      .filter((field) => field !== widgetTemplateSelect && field !== widgetElementSelect && field !== widgetDefinitionJson &&
        (!forExit || !field.closest("[data-widget-derived-field]")))
      .map((field) => ["checkbox", "radio"].includes(field.type) ? field.checked :
        [projected?.get(field.id) ?? field.value, field.validity.badInput]),
  ]);
}
function widgetTemplateApplication(editor) {
  if (!editor.appliedTemplate) return null;
  const { template, definition } = editor.appliedTemplate;
  const embedded = editor.document.templates.find(({ id }) => id === template.id);
  return {
    template, definition, embed: !embedded,
    inherit: !embedded || stringifyWorkbenchJson(embedded.definition) === stringifyWorkbenchJson(template.definition),
  };
}
function widgetHasUnsubmittedTemplate(editor, submittedTemplate) {
  if (editor.appliedTemplate === submittedTemplate) return false;
  const application = widgetTemplateApplication(editor);
  return application && (application.embed || (application.inherit && editor.item?.definition != null));
}
function saveWidgetDraft(editor, widget) {
  const { workspace, revision, document } = editor;
  if (editor.templateId) widget.template = editor.templateId;
  const application = widgetTemplateApplication(editor);
  if (application) {
    const { template, definition, embed, inherit } = application;
    if (inherit && stringifyWorkbenchJson(widget.definition) === definition) delete widget.definition;
    if (embed) {
      // Save the reviewed template and widget together so library updates cannot change the reviewed definition.
      const widgets = editor.existing ? document.widgets.map((item) => item.id === widget.id ? widget : item)
        : [...document.widgets, widget];
      return execute("settings.update", {
        workspace_id: workspace, revision, scope: "widgets",
        document: { ...document, widgets, templates: [...document.templates, template] },
      });
    }
  }
  return execute(editor.existing ? "widget.update" : "widget.create", { workspace_id: workspace, revision, widget });
}
function revealDuplicateWidgetId(editor, entries) {
  const field = byId("widget-id");
  if (editor.existing || !entries.some(({ id }) => id === field.value.trim())) return false;
  const status = byId("widget-editor-status");
  const message = `A ${editor.kind} with that ID already exists. Choose a different ID.`;
  if (widgetJsonChanged()) {
    status.textContent = message;
    widgetDefinitionJson.focus();
    return true;
  }
  if (widgetJsonBaseline !== null) setFullWidgetDefinition(null);
  showWidgetEditorPage("advanced");
  if (!field.getClientRects().length) return true;
  showWidgetFieldError(field, message);
  field.select();
  return true;
}

on("widget-form", "submit", (event) => {
  event.preventDefault();
  if (!widgetDraftDiscard.hidden) return;
  void inDialog("widget-editor", "widget-editor-status", event.submitter, async () => {
    const previous = editorState;
    if (previous.conflict) throw new Error("Load the current definition before saving.");
    if (previous.workspace !== workspaceId) throw new Error("The workspace changed. Reopen Settings.");
    const generation = workspaceGeneration;
    const isCurrent = () => editorState === previous && byId("widget-editor").open && generation === workspaceGeneration;
    const item = { id: valueOf("widget-id").trim(), name: valueOf("widget-name").trim(), definition: editorDefinition() };
    const submitted = editorDraft();
    const savedDraft = editorDraft({ forExit: true });
    const submittedTemplate = previous.appliedTemplate;
    if (!item.name || !item.id) {
      const field = byId(!item.name ? "widget-name" : "widget-id");
      showWidgetFieldError(field, widgetRequiredFieldMessage(field));
      return;
    }
    let saved;
    if (previous.kind === "template") {
      const { connection } = previous;
      if (revealDuplicateWidgetId(previous, connection.library.templates)) return;
      const templates = [...connection.library.templates.filter(({ id }) => id !== item.id), item];
      const { library, conflict, committed } = await updateLibrary(connection, previous.revision, templates);
      if (!isCurrent()) return;
      if (conflict) {
        markEditorConflict(library);
        return;
      }
      saved = committed;
    } else {
      if (revealDuplicateWidgetId(previous, previous.document.widgets)) return;
      const widget = { ...item, pinned: byId("widget-pinned").checked };
      const result = await saveWidgetDraft(previous, widget);
      if (result.WorkbenchConflict) {
        recordSettings(previous.workspace, result.WorkbenchConflict);
        if (isCurrent()) markEditorConflict(result.WorkbenchConflict);
        return;
      }
      saved = rpc(result, "Workbench");
      recordSettings(previous.workspace, saved);
      if (!isCurrent()) return;
      browserSettings.baseline = saved;
      browserSettings.widgetSelection = item.id;
    }
    const message = previous.kind === "template" ? "Template saved." : "Widget saved.";
    if (editorDraft() !== submitted || widgetHasUnsubmittedTemplate(previous, submittedTemplate)) {
      const entries = previous.kind === "template" ? saved.templates : saved.document.widgets;
      const current = item.id === valueOf("widget-id").trim() ? entries.find(({ id }) => id === item.id) : undefined;
      editorState = {
        ...previous, item: current, existing: Boolean(current), originalId: current?.id ?? null, revision: saved.revision,
        document: saved.document ?? null, savedDraft, submittedTemplate,
      };
      updateEditorMode();
      byId("widget-editor-status").textContent = message + " Your newer edits are still in this draft.";
      return;
    }
    const fromTemplateLibrary = previous.kind === "template" && browserSettings.section === "templates";
    if (fromTemplateLibrary) browserSettings.templateSelection = item.id;
    returnToSettings();
    settingsStatus(message);
  }, editorState?.kind === "template" ? "Saving template…" : "Saving widget…");
});
function markEditorConflict(state) {
  editorState.conflict = state;
  const entries = editorState.kind === "template" ? state.templates : state.document.widgets;
  const hasSavedDefinition = entries.some(({ id }) => id === editorState.originalId);
  const reload = byId("widget-editor-reload");
  reload.textContent = hasSavedDefinition ? "Load current definition" : `Keep as new ${editorState.kind}`;
  reload.hidden = false;
  byId("widget-editor-status").textContent = hasSavedDefinition
    ? "The saved definition changed. Loading it replaces this draft."
    : `The saved definitions changed. You can keep this as a new ${editorState.kind}.`;
}
on("widget-editor-reload", "click", () => {
  let conflict = editorState.conflict;
  if (!conflict) return;
  const editorKind = editorState.kind;
  if (editorKind === "template") {
    conflict = recordLibrary(editorState.connection, conflict);
    if (!conflict) {
      byId("widget-editor-status").textContent = templateReconnectMessage;
      return;
    }
  } else {
    const latest = cachedSettingsState(editorState.workspace);
    if (latest && latest.revision >= conflict.revision) conflict = latest;
    browserSettings.baseline = conflict;
  }
  const entries = editorKind === "template" ? conflict.templates : conflict.document.widgets;
  const item = entries.find(({ id }) => id === editorState.originalId);
  editorState = { ...editorState, item, existing: Boolean(item), originalId: item?.id ?? null, revision: conflict.revision, conflict: null };
  updateEditorMode();
  if (item) {
    editorState.templateId = item.template ?? null;
    editorState.appliedTemplate = null;
    populateEditor(item, editorKind === "template" ? item.definition : currentDefinition(conflict.document, item));
  } else {
    // When the saved original no longer exists, this draft is the only copy.
    editorState.savedDraft = undefined;
  }
  if (editorKind === "widget") {
    editorState.document = conflict.document;
    void loadWidgetTemplateChoices(editorState);
  }
  byId("widget-editor-reload").hidden = true;
  const status = byId("widget-editor-status");
  status.textContent = item ? "Current definition loaded." : `Draft kept as a new ${editorKind}.`;
  if (item) {
    showWidgetEditorPage("definition");
    editorState.savedDraft = editorDraft({ forExit: true });
    byId("widget-name").focus();
  } else if (!revealDuplicateWidgetId(editorState, entries)) {
    status.focus();
  }
});

function currentLibraryConnection() {
  const epoch = eventCursor?.epoch;
  if (epoch && templateLibrary.epoch !== epoch) {
    if (templateLibrary.epoch) templateLibrary = { epoch, library: null, read: null };
    else templateLibrary.epoch = epoch;
  }
  return templateLibrary;
}

function libraryConnectionIsCurrent(connection, replyEpoch) {
  return connection === currentLibraryConnection() && (!replyEpoch || !connection.epoch || replyEpoch === connection.epoch);
}

function recordLibrary(connection, library, replyEpoch) {
  if (!libraryConnectionIsCurrent(connection, replyEpoch)) return null;
  if (replyEpoch && !connection.epoch) connection.epoch = replyEpoch;
  if (!connection.library || connection.library.revision <= library.revision) connection.library = library;
  return connection.library;
}

function readLibrary(connection) {
  connection.read ??= execute("widget.template.list", {}, { includeEpoch: true })
    .then(({ value, epoch }) => recordLibrary(connection, rpc(value, "WidgetLibrary"), epoch))
    .finally(() => { connection.read = null; });
  return connection.read;
}

async function updateLibrary(connection, revision, templates, reconnectMessage = templateReconnectMessage) {
  if (!libraryConnectionIsCurrent(connection)) throw new Error(reconnectMessage);
  let reply;
  try {
    reply = await execute("widget.template.update", { revision, templates }, { includeEpoch: true });
  } catch (error) {
    if (!libraryConnectionIsCurrent(connection)) throw new Error(reconnectMessage);
    throw error;
  }
  if (!libraryConnectionIsCurrent(connection, reply.epoch)) throw new Error(reconnectMessage);
  const conflict = reply.value.WidgetLibraryConflict;
  const committed = conflict ? null : rpc(reply.value, "WidgetLibrary");
  const library = recordLibrary(connection, conflict ?? committed, reply.epoch);
  return { library, conflict, committed };
}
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
  if (widgetResultCache?.workspace !== workspaceId || widgetResultCache?.generation !== workspaceGeneration) {
    widgetResultCache = {
      workspace: workspaceId, generation: workspaceGeneration, results: new Map(), orders: new Map(),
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
  const selection = workspaceGeneration;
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
    if (generation !== surfaceRequest || workspace !== workspaceId || selection !== workspaceGeneration) return;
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
  const previousLibraryConnection = templateLibrary;
  if (currentLibraryConnection() !== previousLibraryConnection) {
    if (byId("widget-editor").open && editorState?.kind === "widget" && editorState.workspace === workspaceId) {
      void loadWidgetTemplateChoices(editorState, widgetTemplateSelect.value);
    }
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
  if (workspaceId && (detail.gap || detail.events.some(({ workspace_id: workspace, action }) => workspace === workspaceId &&
      /^(settings\.|widget\.|sharing\.|setup\.save_and_launch)/.test(action)))) {
    void refreshWorkspaceSurface(workspaceId, true);
  }
});
document.addEventListener("workbench:pane", () => {
  renderSplitLayout();
  renderPaneWidgetSummary();
});
document.addEventListener("workbench:grid", renderPaneWidgetSummary);

function renderWorkspaceSurfaces() {
  renderSplitLayout();
  const state = cachedSettingsState(workspaceId);
  widgetSurfaces.renderCargoShortcuts(activeWorkspace, state?.document.pane_widgets ?? {});
  widgetSurfaces.renderPinnedWidgets(workspaceId, state, currentWidgetResultCache().results);
  renderPaneWidgetSummary();
}

function renderPaneWidgetSummary() {
  const grid = currentTerminalGrid();
  widgetSurfaces.renderPaneSummary({
    workspace: activeWorkspace,
    config: cachedSettingsState(workspaceId)?.document.pane_widgets ?? {},
    pane: paneSummary(),
    insight: grid?.pane_id === paneId ? grid.insight : null,
  });
}

export {
  cachedSettingsState, captureSettingsPanel, captureSettingsSectionVisit, currentDefinition,
  currentSettingsView, isCurrentSettingsView, readBrowserPreference, readTomlFile, recordSettings,
  recordSettingsConflict, replaceSettingsDraft, revealSettingsFocus, showSettings, showSettingsSection, startSettings,
  syncBrowserPreferences, syncWidgetActionProgress, writeBrowserPreference,
};
