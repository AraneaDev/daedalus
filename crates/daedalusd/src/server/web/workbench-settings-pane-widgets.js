import { button, byId, element, labeledInput, selectOptions, terminalRunnerLabels, textInput, valueOf } from "./workbench-ui.js";
import { roleLabels, session } from "./workbench.js";

const triStateOptions = [["default", "Project default"], ["true", "Show"], ["false", "Hide"]];
const paneWidgetPresets = {
  service: [["service", "Service"], ["command", "Command"]],
  runner: [...terminalRunnerLabels, ["command", "Command"]],
};

// The Pane widgets tab of Settings: the per-role widget form, its add/remove actions and the values it reads
// back. workbench-settings.js fills it from the saved document and folds it into the draft it saves.
export function createPaneWidgetSettings({ state: browserSettings, isCurrentSettingsView }) {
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

  return { populate: populatePaneWidgetSettings, read: readPaneWidgets, syncActions: syncPaneWidgetActions };
}
