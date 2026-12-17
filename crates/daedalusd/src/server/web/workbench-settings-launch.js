import { assignmentArguments, assignmentFieldValue, presetEditorField } from "./workbench-assignment-fields.js";
import { button, byId, element, on, selectOptions, textInput } from "./workbench-ui.js";
import { errorLabels, execute, inDialog, refreshWorkspace, roleLabels, terminalSize } from "./workbench.js";

const launchPresetPageSize = 4;
const executablePresetNames = { codex: "Codex", claude: "Claude", agy: "Antigravity" };

// The Launch presets tab of Settings: the preset picker and editor, the launch-target summary and the
// launch outcome. The shared submit handler stays in workbench-settings.js and calls into the result.
export function createLaunchPresets({
  state: browserSettings, captureSettingsSection, currentSettingsWorkspace, loadSettingsState, offerCurrentSettings,
  settingsStatus,
}) {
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
    const preset = selectOptions([["", "Custom executable"], ...Object.entries(executablePresetNames), ["cargo", "Cargo"]], "");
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
    if (browserSettings.conflict) text += " Settings changed again. Load the current settings before saving.";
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
    byId("settings-retry-launch").hidden = Boolean(browserSettings.conflict);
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

  return {
    addSettingsAssignment, canFocusPreset, clearSettingsLaunch, focusCurrentPreset, renderSettingsLaunchTargets,
    restoreSettingsActionFocus, selectSettingsAssignment, settingsLaunchTargetFields, showSettingsLaunchResult,
    showSettingsSaved, syncSettingsLaunchControls,
  };
}
