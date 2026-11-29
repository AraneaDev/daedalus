"use strict";

const actionRpc = async (action, fields, key) => rpc(await execute(action, fields), key);
const sharedStates = new Map();
const browserSettings = { workspace: null, baseline: null, conflict: null, library: null, section: "shared", launch: null };
const settingsTabs = ["preferences", "shared", "widgets", "templates"];
const splitBoundary = { min: 25, max: 75, initial: 55 };
let widgetResults = new Map();
let editorState;
let surfaceRequest = 0;
let surfaceWorkspace = null;
let surfaceLastRead = 0;

function valueOf(id) { return byId(id).value; }
function setValue(id, value) { byId(id).value = value ?? ""; }
function textInput(placeholder = "") {
  const input = element("input");
  input.type = "text";
  input.placeholder = placeholder;
  return input;
}
function selectOptions(options, value) {
  const select = element("select");
  for (const [key, label] of options) select.add(new Option(label, key));
  if (value != null) select.value = value;
  return select;
}
function labeledArea(parent, id, label, value = "", rows = 2) {
  const area = element("textarea");
  area.rows = rows;
  area.value = value;
  labeledInput(parent, label, id, area);
  return area;
}
function loadSettingsState(workspace) {
  return actionRpc("settings.get", { workspace_id: workspace }, "Workbench");
}
function recordSettings(workspace, state) {
  if ((sharedStates.get(workspace)?.revision ?? -1) > state.revision) return;
  sharedStates.set(workspace, state);
  if (workspace === workspaceId) renderWorkspaceSurfaces();
}
function settingsStatus(text) { byId("settings-status").textContent = text; }

function readBrowserPreference(key, fallback) {
  return storageGet(localStorage, "daedalus.browser." + key) ?? fallback;
}
function writeBrowserPreference(key, value) {
  storageSet(localStorage, "daedalus.browser." + key, value);
}
function syncBrowserPreferences() {
  const size = Math.max(11, Math.min(22, Number(readBrowserPreference("terminal-font", "13")) || 13));
  const theme = storageGet(localStorage, "daedalus.theme") || "system";
  setValue("preference-theme", theme);
  setValue("preference-agent", readBrowserPreference("default-agent", "shell"));
  setValue("preference-font", size);
  byId("preference-font-value").textContent = size + " px";
  document.documentElement.style.setProperty("--terminal-font-size", size + "px");
  byId("preference-details").checked = readBrowserPreference("open-details", "false") === "true";
  byId("preference-activity").checked = readBrowserPreference("open-activity", "false") === "true";
  byId("workspace-details").open = byId("preference-details").checked;
  byId("activity").open = byId("preference-activity").checked;
}
syncBrowserPreferences();
on("preference-theme", "change", () => setTheme(valueOf("preference-theme")));
on("preference-agent", "change", () => writeBrowserPreference("default-agent", valueOf("preference-agent")));
on("preference-font", "input", () => {
  writeBrowserPreference("terminal-font", valueOf("preference-font"));
  syncBrowserPreferences();
  scheduleResize();
});
on("preference-details", "change", () => {
  writeBrowserPreference("open-details", String(byId("preference-details").checked));
  syncBrowserPreferences();
});
on("preference-activity", "change", () => {
  writeBrowserPreference("open-activity", String(byId("preference-activity").checked));
  syncBrowserPreferences();
});

function showSettingsSection(section) {
  browserSettings.section = section;
  for (const name of settingsTabs) byId("settings-" + name).hidden = name !== section || (name === "shared" && !browserSettings.baseline);
  for (const control of byId("settings-sections").querySelectorAll("button")) {
    if (control.dataset.settingsSection === section) control.setAttribute("aria-current", "true");
    else control.removeAttribute("aria-current");
  }
  byId("load-settings-current").hidden = !browserSettings.conflict || !["shared", "widgets"].includes(section);
  if (section === "widgets") renderWidgetSettings();
  if (section === "templates") void refreshLibrary();
}
for (const control of byId("settings-sections").querySelectorAll("button")) {
  control.addEventListener("click", () => showSettingsSection(control.dataset.settingsSection));
}

async function showSettings() {
  const workspace = workspaceId;
  Object.assign(browserSettings, { workspace, baseline: null, conflict: null, launch: null });
  byId("settings-save").disabled = true;
  byId("settings-save-launch").disabled = true;
  byId("new-widget").disabled = true;
  for (const section of ["shared", "widgets"]) {
    byId("settings-sections").querySelector('[data-settings-section="' + section + '"]').disabled = !workspace;
  }
  clearSettingsLaunch();
  syncBrowserPreferences();
  showSettingsSection(workspace ? "shared" : "preferences");
  showDialog("settings");
  settingsStatus(workspace ? "Loading workspace settings…" : "");
  if (!workspace) return;
  try {
    const state = await loadSettingsState(workspace);
    if (!byId("settings").open || browserSettings.workspace !== workspace) return;
    replaceSettingsDraft(state);
    settingsStatus("");
  } catch (error) { settingsStatus(error.message); }
}
on("open-settings", "click", () => void showSettings());

function replaceSettingsDraft(state) {
  browserSettings.baseline = state;
  browserSettings.conflict = null;
  byId("load-settings-current").hidden = true;
  byId("settings-save").disabled = false;
  byId("settings-save-launch").disabled = false;
  byId("settings-shared").hidden = browserSettings.section !== "shared";
  byId("new-widget").disabled = false;
  const doc = state.document;
  browserSettings.reviewedSetup = structuredClone(state.revision > 0
    ? doc.assignments : activeWorkspace?.setup ?? null);
  setValue("settings-workspace-name", doc.name);
  byId("settings-split-view").checked = doc.layout.split_view;
  setValue("settings-split-width", currentSplitPercent(doc.layout));
  const assignments = byId("assignment-settings");
  assignments.replaceChildren();
  (doc.assignments ?? []).forEach((assignment) => addSettingsAssignment(assignment));
  populatePaneWidgetSettings(doc.pane_widgets);
  renderWidgetSettings();
}
on("load-settings-current", "click", () => {
  if (!browserSettings.conflict) return;
  replaceSettingsDraft(browserSettings.conflict);
  settingsStatus("Current settings loaded. Review your edits before saving.");
  if (browserSettings.section === "shared") byId("settings-workspace-name").focus();
  else byId("new-widget").focus();
});

function addSettingsAssignment(assignment = {}) {
  const container = byId("assignment-settings");
  const field = element("fieldset");
  const identity = "saved-assignment-" + crypto.randomUUID();
  field.dataset.id = assignment.id ?? crypto.randomUUID();
  field.append(element("legend", assignment.name ?? "Launch assignment"));
  const name = textInput();
  name.required = true;
  name.value = assignment.name ?? "";
  labeledInput(field, "Assignment name", identity + "-name", name);
  const role = selectOptions(Object.entries(roleLabels), assignment.role ?? "agent");
  labeledInput(field, "Role", identity + "-role", role);
  const executable = textInput();
  executable.required = true;
  executable.value = assignment.argv?.[0] ?? "";
  labeledInput(field, "Executable", identity + "-executable", executable);
  const preset = selectOptions([["", "Custom executable"], ["codex", "Codex"], ["claude", "Claude"], ["agy", "Antigravity"], ["cargo", "Cargo"]], "");
  preset.addEventListener("change", () => {
    if (preset.value) executable.value = preset.value;
  });
  labeledInput(field, "Executable preset", identity + "-preset", preset);
  const args = labeledArea(field, identity + "-arguments", "Arguments, one per line", assignment.argv?.slice(1).join("\n"));
  const launch = element("input");
  launch.type = "checkbox";
  const label = element("label");
  label.className = "checkbox";
  label.append(launch, document.createTextNode(" Launch after saving"));
  const controls = element("div");
  controls.className = "controls";
  controls.append(label, button("Remove assignment", () => {
    field.remove();
    byId("new-settings-assignment").focus();
  }));
  field.append(controls);
  field.inputs = { name, role, executable, args, launch };
  container.append(field);
  return name;
}
on("new-settings-assignment", "click", () => addSettingsAssignment().focus());

const triStateOptions = [["default", "Project default"], ["true", "Show"], ["false", "Hide"]];
function populatePaneWidgetSettings(value = {}) {
  value ??= {};
  const parent = byId("pane-widget-fields");
  parent.replaceChildren();
  for (const role of ["service", "runner"]) {
    const config = value[role] ?? {};
    const field = element("fieldset");
    field.append(element("legend", roleLabels[role]));
    const id = "pane-setting-" + role;
    labeledInput(field, "Enabled", id + "-enabled", selectOptions(triStateOptions, String(value[role + "_enabled"] ?? "default")));
    const label = textInput();
    label.value = config.label ?? "";
    labeledInput(field, "Label", id + "-label", label);
    const preset = textInput();
    preset.value = config.preset ?? "";
    labeledInput(field, "Preset", id + "-preset", preset);
    labeledInput(field, "Show duration", id + "-duration", selectOptions(triStateOptions, String(config.show_duration ?? "default")));
    labeledInput(field, "Show warnings", id + "-warnings", selectOptions(triStateOptions, String(config.show_warnings ?? "default")));
    parent.append(field);
  }
  byId("show-cargo-test").checked = !value.hide_cargo_test;
  byId("show-cargo-check").checked = !value.hide_cargo_check;
}

function readPaneWidgets() {
  const field = (role, name) => valueOf("pane-setting-" + role + "-" + name);
  const tri = (value) => value === "default" ? null : value === "true";
  const config = (role) => ({
    preset: field(role, "preset").trim() || null,
    label: field(role, "label").trim() || null,
    show_duration: tri(field(role, "duration")),
    show_warnings: tri(field(role, "warnings")),
  });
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
  if (width !== currentSplitPercent(document.layout)) document.layout.splits.column = width * 10;
  document.layout.split_view = byId("settings-split-view").checked;
  const paneWidgets = readPaneWidgets();
  if (document.pane_widgets || Object.values(paneWidgets).some((value) =>
    value && (typeof value !== "object" || Object.values(value).some((item) => item !== null)))) document.pane_widgets = paneWidgets;
  const launch = [];
  document.assignments = [...byId("assignment-settings").children].map((field) => {
    const { name, role, executable, args, launch: selected } = field.inputs;
    const id = field.dataset.id;
    if (selected.checked) launch.push(id);
    return { id, name: name.value.trim(), role: role.value, argv: [executable.value.trim(), ...argumentLines(args.value)] };
  });
  return { document, launch };
}

function adoptSettingsReply(result, owner, conflictMessage) {
  if (result.WorkbenchConflict) {
    browserSettings.conflict = result.WorkbenchConflict;
    recordSettings(owner, result.WorkbenchConflict);
    byId("load-settings-current").hidden = false;
    settingsStatus(conflictMessage);
    return null;
  }
  const state = rpc(result, "Workbench");
  recordSettings(owner, state);
  browserSettings.baseline = state;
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
  void inDialog("settings", "settings-status", event.submitter, async () => {
    const target = currentSettingsWorkspace();
    const { document, launch } = buildSettingsDraft();
    const baseline = browserSettings.baseline;
    const assignments = document.assignments;
    const starting = event.submitter === byId("settings-save-launch") ? launch : [];
    let expected = { assignments: browserSettings.reviewedSetup };
    document.assignments = baseline.document.assignments;
    const setupChanged = JSON.stringify(assignments) !== JSON.stringify(document.assignments);
    if (JSON.stringify(document) !== JSON.stringify(baseline.document) || (!setupChanged && !starting.length)) {
      const result = await execute("settings.update", { workspace_id: target, revision: baseline.revision, document, scope: null });
      const state = adoptSettingsReply(result, target, "Workspace settings changed since you opened Settings. Your draft is available for review.");
      if (!state) return;
      expected = { assignments: state.revision > 0 ? state.document.assignments : expected.assignments };
    }
    clearSettingsLaunch();
    if (setupChanged || starting.length) {
      const result = await execute("setup.save_and_launch", {
        workspace_id: target, expected, assignments, launch: starting, ...terminalSize(),
      });
      await refreshWorkspace(true);
      if (result.committed) {
        replaceSettingsDraft(await loadSettingsState(target));
        if (!starting.length) {
          settingsStatus("Shared settings saved.");
          return;
        }
      }
      await showSettingsLaunchResult(target, result);
    } else {
      await refreshWorkspace(true);
      settingsStatus("Shared settings saved.");
    }
  });
});

function clearSettingsLaunch() {
  browserSettings.launch = null;
  byId("settings-launch-outcomes").replaceChildren();
  byId("settings-launch-outcomes").hidden = true;
  byId("settings-retry-launch").hidden = true;
}
async function runSettingsLaunch(target, expected, launch) {
  const result = await execute("setup.launch_reviewed", { workspace_id: target, expected, launch, ...terminalSize() });
  await refreshWorkspace(true);
  await showSettingsLaunchResult(target, result);
}

async function showSettingsLaunchResult(target, result) {
  if (!result.committed) {
    clearSettingsLaunch();
    browserSettings.conflict = await loadSettingsState(target);
    byId("load-settings-current").hidden = false;
    settingsStatus("Launch assignments changed. Load the current settings and review which to start.");
    return;
  }
  const failed = result.outcomes.filter(({ pane }) => !pane);
  if (!failed.length) {
    clearSettingsLaunch();
    settingsStatus("Shared settings saved and selected terminals started.");
    return;
  }
  browserSettings.launch = { expected: result.baseline, pending: failed.map(({ assignment_id: id }) => id) };
  byId("settings-launch-outcomes").replaceChildren(...result.outcomes.map(({ role, pane, error_code: code }) =>
    element("li", roleLabels[role] + " · " + (pane
      ? (typeof pane.status === "string" ? "Running" : "Exited")
      : errorLabels[code] ?? "Launch failed"))));
  byId("settings-launch-outcomes").hidden = false;
  byId("settings-retry-launch").hidden = false;
  settingsStatus("Shared settings saved. Some terminals failed to start.");
}
on("settings-retry-launch", "click", (event) => {
  void inDialog("settings", "settings-status", event.currentTarget, async () => {
    const target = currentSettingsWorkspace();
    const launch = browserSettings.launch;
    if (launch) await runSettingsLaunch(target, launch.expected, launch.pending);
  });
});

const widgetLevels = { info: "Status", ok: "OK", warn: "Warning", error: "Error" };
function renderWidgetResult(result, presentation = "light_and_text", showDetails = true) {
  const block = element("div");
  block.className = "widget-result";
  if (!result) {
    block.textContent = "Widget status unavailable.";
    return block;
  }
  block.dataset.level = result.level;
  const status = element("p");
  if (presentation !== "text") {
    const light = element("span", "●");
    light.className = "widget-indicator";
    light.setAttribute("aria-hidden", "true");
    status.append(light);
  }
  const statusLabel = element("span", (widgetLevels[result.level] ?? "Status") + " · " + result.label);
  if (presentation === "light") statusLabel.className = "sr-only";
  status.append(statusLabel);
  block.append(status);
  if (showDetails && result.details?.length) {
    const details = element("details");
    details.append(element("summary", "Details"));
    const list = element("dl");
    for (const [label, value] of result.details) list.append(element("dt", label), element("dd", value));
    details.append(list);
    block.append(details);
  }
  return block;
}

function currentDefinition(document, widget) {
  return widget.definition ?? document.templates.find(({ id }) => id === widget.template)?.definition;
}

function stableList(parent, signature, render) {
  if (parent.dataset.signature === signature) return;
  const selector = "button, input, select, a[href], summary";
  const active = document.activeElement;
  const focused = parent.contains(active) && active.matches(selector);
  const key = (control) => JSON.stringify([
    control.closest("[data-focus-group]")?.dataset.focusGroup,
    control.dataset.agentAction,
    control.dataset.focusKey ?? control.getAttribute("aria-label") ?? control.textContent,
  ]);
  const focusedKey = focused ? key(active) : null;
  parent.dataset.signature = signature;
  parent.replaceChildren(...render());
  if (focusedKey) {
    const replacement = [...parent.querySelectorAll(selector)]
      .find((control) => !control.disabled && key(control) === focusedKey);
    if (replacement) replacement.focus({ preventScroll: true });
    else {
      parent.tabIndex = -1;
      parent.focus({ preventScroll: true });
    }
  }
}

function renderWidgetSettings() {
  const state = browserSettings.baseline;
  const parent = byId("widget-settings-list");
  if (!state) {
    parent.textContent = "Load workspace settings to manage widgets.";
    parent.dataset.signature = "";
    return;
  }
  const widgets = state.document.widgets;
  const signature = JSON.stringify([state.revision, widgets, [...widgetResults]]);
  stableList(parent, signature, () => widgets.length ? widgets.map((widget, index) => {
    const card = element("article");
    card.dataset.focusGroup = widget.id;
    card.append(element("h3", widget.name));
    card.append(element("p", widget.id + (widget.pinned ? " · Pinned" : "")));
    card.append(renderWidgetResult(widgetResults.get(widget.id)));
    const controls = element("div");
    controls.className = "controls";
    const move = (position) => (event) => widgetOperation("widget.move", { widget_id: widget.id, position }, event.currentTarget, "Widget moved.");
    const earlier = button("Move earlier", move(index), "widget.move");
    earlier.disabled = index === 0;
    const later = button("Move later", move(index + 2), "widget.move");
    later.disabled = index === widgets.length - 1;
    const definition = currentDefinition(state.document, widget);
    controls.append(
      button("Edit widget", () => openWidgetEditor("widget", widget, definition), "widget.update"),
      button("Duplicate", (event) => widgetOperation("widget.duplicate", { widget_id: widget.id, new_id: crypto.randomUUID() }, event.currentTarget, "Widget duplicated."), "widget.duplicate"),
      button(widget.pinned ? "Unpin" : "Pin", (event) =>
        widgetOperation("widget.pin", { widget_id: widget.id, pinned: !widget.pinned }, event.currentTarget, widget.pinned ? "Widget unpinned." : "Widget pinned."), "widget.pin"),
      earlier, later,
      button("Refresh result", (event) => void inDialog("settings", "settings-status", event.currentTarget, async () => {
        const workspace = currentSettingsWorkspace();
        const results = await actionRpc("widget.refresh", { workspace_id: workspace, widget: widget.id }, "WidgetResults");
        adoptWidgetResults(workspace, results, false);
        settingsStatus("Widget result refreshed.");
      }), "widget.refresh"),
      button("Save as template", () => openWidgetEditor("template", { name: widget.name, definition }), "widget.template.update"),
      button("Remove widget", (event) => widgetOperation("widget.remove", { widget_id: widget.id }, event.currentTarget, "Widget removed."), "widget.remove"),
    );
    if (definition?.actions?.length) {
      const displayed = displayedWidgetActions(definition.display);
      const direct = element("details");
      direct.append(element("summary", "Other declared actions"));
      const list = element("div");
      list.className = "button-list";
      for (const action of definition.actions) {
        if (displayed.has(action.id)) {
          controls.append(button(action.label, () => void invokeWidget(widget, state.revision, action.id, browserSettings.workspace), "widget.activate"));
        } else {
          list.append(button(action.label, () => void invokeWidget(widget, state.revision, action.id, browserSettings.workspace, true), "widget.invoke"));
        }
      }
      if (list.children.length) {
        direct.append(list);
        card.append(direct);
      }
    }
    card.append(controls);
    return card;
  }) : [element("p", "This workspace has no widgets.")]);
}

function widgetOperation(action, fields, trigger, message) {
  void inDialog("settings", "settings-status", trigger, async () => {
    const workspace = currentSettingsWorkspace();
    const result = await execute(action, { workspace_id: workspace, revision: browserSettings.baseline.revision, ...fields });
    const committed = adoptSettingsReply(result, workspace, "Workspace settings changed. Load the current widgets before trying again.");
    if (!committed) return;
    renderWidgetSettings();
    settingsStatus(message);
    void refreshWorkspaceSurface(workspace, true);
  });
}
on("new-widget", "click", () => openWidgetEditor("widget"));
on("load-widget-results", "click", (event) => {
  void inDialog("settings", "settings-status", event.currentTarget, async () => {
    const target = currentSettingsWorkspace();
    const state = await loadSettingsState(target);
    if (state.revision !== browserSettings.baseline.revision) {
      browserSettings.conflict = state;
      recordSettings(target, state);
      byId("load-settings-current").hidden = false;
      settingsStatus("Workspace settings changed. Load current settings to review the new widgets.");
      return;
    }
    await readWidgetResults(target);
    settingsStatus("Widget results loaded.");
  });
});

function emptyDefinition() {
  return { sources: [], rules: [], actions: [], display: { summary: [], details: [], elements: [] } };
}
async function openWidgetEditor(kind, item, definition = item?.definition) {
  let baseline = browserSettings.baseline;
  if (kind === "template") {
    try {
      browserSettings.library ??= await readLibrary();
      baseline = browserSettings.library;
    } catch (error) {
      settingsStatus(error.message);
      return;
    }
  }
  const existing = kind === "template" ? baseline?.templates.some(({ id }) => id === item?.id) : Boolean(item?.id);
  editorState = {
    kind, item, existing, originalId: existing ? item.id : null,
    workspace: browserSettings.workspace, revision: baseline?.revision, conflict: null,
  };
  const title = kind === "template" ? "template" : "widget";
  byId("widget-editor-heading").textContent = (existing ? "Edit " : "New ") + title;
  byId("save-widget-editor").textContent = "Save " + title;
  byId("save-widget-editor").dataset.agentAction = kind === "template" ? "widget.template.update" : existing ? "widget.update" : "widget.create";
  byId("widget-pinned-label").hidden = kind === "template";
  byId("preview-widget-editor").disabled = !editorState.workspace;
  byId("preview-widget-editor").title = editorState.workspace ? "" : "Open a workspace to preview a widget.";
  populateEditor(item, definition);
  byId("widget-editor-reload").hidden = true;
  byId("widget-editor-status").textContent = item?.template && kind === "widget" ? "Saving this definition will customize the widget." : "";
  byId("widget-preview-result").replaceChildren();
  if (byId("settings").open) swapDialog("settings", "widget-editor");
  else showDialog("widget-editor");
}
function populateEditor(item, defined) {
  const definition = defined ?? emptyDefinition();
  const { display = {}, sources = [], rules = [], actions = [] } = definition;
  const appearance = display.appearance ?? {};
  setValue("widget-id", item?.id ?? (editorState.kind === "template" ? "template-" : "widget-") + crypto.randomUUID());
  byId("widget-id").readOnly = editorState.existing;
  setValue("widget-name", item?.name ?? "");
  byId("widget-pinned").checked = Boolean(item?.pinned);
  setValue("widget-style", display.style ?? "badge");
  setValue("widget-icon", display.icon);
  setValue("widget-primary-action", display.primary_action);
  setValue("widget-accent", appearance.accent);
  setValue("widget-width", appearance.width);
  setValue("widget-density", appearance.density ?? "standard");
  setValue("widget-surface", appearance.surface ?? "automatic");
  setValue("widget-status-option", appearance.status ?? "light_and_text");
  for (const [id, value] of Object.entries({
    sources, rules, actions, summary: display.summary ?? [], details: display.details ?? [],
  })) setValue("widget-" + id, JSON.stringify(value, null, 2));
  byId("widget-elements").replaceChildren();
  (display.elements ?? []).forEach((entry) => addWidgetElement(entry));
}

const widgetElementOptions = [["label", "Label"], ["status", "Status"], ["counter", "Counter"], ["progress", "Progress"], ["button", "Button"]];
function addWidgetElement(entry = { kind: "label" }) {
  const id = "element-" + crypto.randomUUID();
  const group = element("fieldset");
  group.className = "widget-element";
  const legend = element("legend");
  group.append(legend);
  const type = selectOptions(widgetElementOptions, entry.kind);
  labeledInput(group, "Element type", id + "-type", type);
  const fields = element("div");
  group.append(fields);
  const controls = element("div");
  controls.className = "controls";
  function move(direction) {
    const other = direction < 0 ? group.previousElementSibling : group.nextElementSibling;
    if (other) {
      group.parentElement.insertBefore(direction < 0 ? group : other, direction < 0 ? other : group);
      updateElementOrder();
      (direction < 0 ? up : down).focus();
    }
  }
  const up = button("Move up", () => move(-1));
  const down = button("Move down", () => move(1));
  controls.append(up, down, button("Remove element", () => {
    group.remove();
    updateElementOrder();
    byId("add-widget-element").focus();
  }));
  group.append(controls);
  group.reorder = { legend, up, down };

  function renderFields(value) {
    fields.replaceChildren();
    const inputs = {};
    const add = (key, label, fieldValue, fieldType = "text") => {
      const input = textInput();
      input.type = fieldType;
      input.value = fieldValue ?? "";
      if (fieldType === "number") input.min = "1";
      input.required = key !== "label";
      labeledInput(fields, label, id + "-" + key, input);
      inputs[key] = input;
    };
    if (type.value === "label") add("text", "Label text", value.text);
    if (type.value === "button") add("action", "Action ID", value.action);
    if (["counter", "progress"].includes(type.value)) {
      add("source", "Source ID", value.source);
      add("field", "Field", value.field);
      add("label", "Field label", value.label);
      if (type.value === "progress") add("max", "Maximum", value.max ?? 100, "number");
    }
    group.elementData = () => ({
      kind: type.value,
      ...Object.fromEntries(Object.entries(inputs).map(([key, input]) => [key, input.type === "number" ? Number(input.value) : input.value.trim() || null])),
    });
  }
  type.addEventListener("change", () => renderFields({}));
  renderFields(entry);
  byId("widget-elements").append(group);
  updateElementOrder();
  return group.querySelector("input") ?? type;
}
function updateElementOrder() {
  const rows = [...byId("widget-elements").children];
  rows.forEach((row, index) => {
    const { legend, up, down } = row.reorder;
    legend.textContent = "Element " + (index + 1);
    up.disabled = index === 0;
    down.disabled = index === rows.length - 1;
  });
}
on("add-widget-element", "click", () => addWidgetElement().focus());

function readJsonArray(id, label) {
  try {
    const value = JSON.parse(valueOf(id));
    if (Array.isArray(value)) return value;
  } catch { /* The label below locates the invalid field. */ }
  throw new Error(label + " must be a JSON array.");
}
function editorDefinition() {
  return {
    sources: readJsonArray("widget-sources", "Sources"),
    rules: readJsonArray("widget-rules", "Rules"),
    actions: readJsonArray("widget-actions", "Actions"),
    display: {
      icon: valueOf("widget-icon").trim() || null,
      style: valueOf("widget-style"),
      primary_action: valueOf("widget-primary-action").trim() || null,
      summary: readJsonArray("widget-summary", "Summary fields"),
      details: readJsonArray("widget-details", "Detail fields"),
      elements: [...byId("widget-elements").children].map((node) => node.elementData()),
      appearance: {
        accent: valueOf("widget-accent").trim() || null,
        width: valueOf("widget-width") ? Number(valueOf("widget-width")) : null,
        density: valueOf("widget-density"), surface: valueOf("widget-surface"), status: valueOf("widget-status-option"),
      },
    },
  };
}
on("preview-widget-editor", "click", (event) => {
  if (!byId("widget-form").reportValidity()) return;
  void inDialog("widget-editor", "widget-editor-status", event.currentTarget, async () => {
    if (editorState.workspace !== workspaceId) throw new Error("Select the original workspace before previewing.");
    const result = await actionRpc("widget.preview", {
      workspace_id: editorState.workspace, name: valueOf("widget-name").trim(), definition: editorDefinition(),
    }, "WidgetResult");
    byId("widget-preview-result").replaceChildren(renderWidgetResult(result));
  });
});

function returnToSettings() {
  swapDialog("widget-editor", "settings");
  if (browserSettings.section === "widgets") renderWidgetSettings();
  if (browserSettings.section === "templates") renderLibrary();
}
on("back-widget-editor", "click", () => {
  if (!byId("widget-editor").dataset.busy) returnToSettings();
});
on("widget-form", "submit", (event) => {
  event.preventDefault();
  void inDialog("widget-editor", "widget-editor-status", event.submitter, async () => {
    const previous = editorState;
    if (previous.conflict) throw new Error("Load the current definition before saving.");
    if (previous.workspace !== workspaceId) throw new Error("The workspace changed. Reopen Settings.");
    const item = { id: valueOf("widget-id").trim(), name: valueOf("widget-name").trim(), definition: editorDefinition() };
    if (!item.name || !item.id) throw new Error("Enter a name and ID.");
    if (previous.kind === "template") {
      const templates = [...browserSettings.library.templates.filter(({ id }) => id !== item.id), item];
      const result = await execute("widget.template.update", { revision: previous.revision, templates });
      if (result.WidgetLibraryConflict) {
        markEditorConflict(result.WidgetLibraryConflict);
        return;
      }
      browserSettings.library = rpc(result, "WidgetLibrary");
    } else {
      const widget = { ...item, pinned: byId("widget-pinned").checked };
      if (previous.item?.template) widget.template = previous.item.template;
      const result = await execute(previous.existing ? "widget.update" : "widget.create", {
        workspace_id: previous.workspace, revision: previous.revision, widget,
      });
      if (result.WorkbenchConflict) {
        recordSettings(previous.workspace, result.WorkbenchConflict);
        markEditorConflict(result.WorkbenchConflict);
        return;
      }
      browserSettings.baseline = rpc(result, "Workbench");
      recordSettings(previous.workspace, browserSettings.baseline);
    }
    returnToSettings();
    settingsStatus(previous.kind === "template" ? "Template saved." : "Widget saved.");
  });
});
function markEditorConflict(state) {
  editorState.conflict = state;
  byId("widget-editor-reload").hidden = false;
  byId("widget-editor-status").textContent = "The saved definitions changed. Your draft is available until you load the current definition.";
}
on("widget-editor-reload", "click", () => {
  const conflict = editorState.conflict;
  if (!conflict) return;
  const editorKind = editorState.kind;
  const entries = editorKind === "template" ? conflict.templates : conflict.document.widgets;
  const item = entries.find(({ id }) => id === editorState.originalId);
  if (editorKind === "template") browserSettings.library = conflict;
  else browserSettings.baseline = conflict;
  editorState = { ...editorState, item, existing: Boolean(item), revision: conflict.revision, conflict: null };
  if (item) populateEditor(item, editorKind === "template" ? item.definition : currentDefinition(conflict.document, item));
  else byId("widget-id").readOnly = false;
  byId("widget-editor-reload").hidden = true;
  byId("widget-editor-status").textContent = item ? "Current definition loaded." : "The original definition is unavailable. Saving creates a new definition.";
});

async function readLibrary() { return actionRpc("widget.template.list", {}, "WidgetLibrary"); }
async function refreshLibrary() {
  try {
    browserSettings.library = await readLibrary();
    renderLibrary();
  } catch (error) { settingsStatus(error.message); }
}
function renderLibrary() {
  const parent = byId("template-settings-list");
  const templates = browserSettings.library?.templates ?? [];
  const signature = JSON.stringify([browserSettings.library?.revision, templates, browserSettings.workspace]);
  stableList(parent, signature, () => templates.length ? templates.map((template) => {
    const card = element("article");
    card.append(element("h3", template.name), element("p", template.id));
    const controls = element("div");
    controls.className = "controls";
    const instantiate = button("Use template", (event) => widgetOperation("widget.create", {
      widget: { id: crypto.randomUUID(), name: template.name, pinned: false, template: template.id },
    }, event.currentTarget, "Template added to the workspace."), "widget.create");
    instantiate.disabled = !browserSettings.workspace || !browserSettings.baseline;
    controls.append(
      instantiate,
      button("Edit template", () => openWidgetEditor("template", template), "widget.template.update"),
      button("Export template TOML", (event) => void inDialog("settings", "settings-status", event.currentTarget, async () => {
        const text = await actionRpc("widget.template.encode", { template }, "WorkbenchToml");
        downloadToml(text, "daedalus-widget-template.toml");
      }), "widget.template.encode"),
      button("Remove template", (event) => void inDialog("settings", "settings-status", event.currentTarget, async () => {
        const library = browserSettings.library;
        const templates = library.templates.filter(({ id }) => id !== template.id);
        const reply = await execute("widget.template.update", { revision: library.revision, templates });
        browserSettings.library = reply.WidgetLibraryConflict ?? rpc(reply, "WidgetLibrary");
        renderLibrary();
        settingsStatus(reply.WidgetLibraryConflict ? "The library changed. Review current templates before removing one." : "Template removed.");
      }), "widget.template.update"),
    );
    card.append(controls);
    return card;
  }) : [element("p", "No widget templates are available.")]);
}
on("new-template", "click", () => {
  void inDialog("settings", "settings-status", null, () => openWidgetEditor("template"));
});
on("template-import-form", "submit", (event) => {
  event.preventDefault();
  void inDialog("settings", "settings-status", event.submitter, async () => {
    const text = await readTomlFile(byId("template-file"), "Choose a template file first.");
    const template = await actionRpc("widget.template.decode", { text }, "WidgetTemplate");
    await openWidgetEditor("template", template);
  });
});

async function readTomlFile(input, missing) {
  const file = input.files?.[0];
  if (!file) throw new Error(missing);
  return localReadToml(file, 2 * 1024 * 1024, false);
}
function downloadToml(text, name) {
  const url = URL.createObjectURL(new Blob([text], { type: "application/toml" }));
  const link = element("a");
  link.href = url;
  link.download = name;
  document.body.append(link);
  link.click();
  link.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

function adoptWidgetResults(workspace, results, replace) {
  if (workspace !== workspaceId) return;
  if (replace) widgetResults = new Map();
  for (const { id, result } of results) widgetResults.set(id, result);
  renderWorkspaceSurfaces();
  if (byId("settings").open && browserSettings.workspace === workspace && browserSettings.section === "widgets") renderWidgetSettings();
}
async function readWidgetResults(workspace) {
  const results = await actionRpc("widget.results", { workspace_id: workspace }, "WidgetResults");
  adoptWidgetResults(workspace, results, true);
}

async function refreshWorkspaceSurface(workspace, force = false) {
  const now = Date.now();
  const switched = workspace !== surfaceWorkspace;
  if (switched) {
    surfaceWorkspace = workspace;
    widgetResults = new Map();
    surfaceLastRead = 0;
    renderWorkspaceSurfaces();
  }
  if (!workspace || !(force || switched || now - surfaceLastRead > 12000)) return;
  const generation = ++surfaceRequest;
  surfaceLastRead = now;
  try {
    const state = await loadSettingsState(workspace);
    if (generation !== surfaceRequest || workspace !== workspaceId) return;
    if ((sharedStates.get(workspace)?.revision ?? -1) <= state.revision) recordSettings(workspace, state);
    if (state.document.widgets.length) await readWidgetResults(workspace);
  } catch {
    // The workbench still provides terminal controls while optional panels reconnect.
  }
}
document.addEventListener("workbench:workspace", ({ detail }) => {
  void refreshWorkspaceSurface(detail?.id ?? null);
});
document.addEventListener("workbench:events", ({ detail }) => {
  if (detail.gap) {
    sharedStates.clear();
    splitPaneCache.clear();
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
document.addEventListener("workbench:grid", () => renderPaneWidgetSummary());

function renderWorkspaceSurfaces() {
  renderSplitLayout();
  renderPinnedWidgets();
  renderPaneWidgetSummary();
}
function displayedWidgetActions(display = {}) {
  const actions = (display.elements ?? []).filter(({ kind }) => kind === "button").map(({ action }) => action);
  if (display.primary_action) actions.push(display.primary_action);
  return new Set(actions);
}
function renderPinnedWidgets() {
  const parent = byId("pinned-widgets");
  const state = sharedStates.get(workspaceId);
  const widgets = state?.document.widgets.filter(({ pinned }) => pinned) ?? [];
  const signature = JSON.stringify([workspaceId, state?.revision, widgets, [...widgetResults]]);
  parent.hidden = widgets.length === 0;
  stableList(parent, signature, () => widgets.map((widget) => {
    const card = element("article");
    const definition = currentDefinition(state.document, widget);
    const display = definition?.display ?? {};
    const appearance = display.appearance ?? {};
    const result = widgetResults.get(widget.id);
    const title = element("h3");
    if (display.icon) {
      const icon = element("span", display.icon + " ");
      icon.setAttribute("aria-hidden", "true");
      title.append(icon);
    }
    title.append(document.createTextNode(widget.name));
    card.append(title);
    const elements = display.elements ?? [];
    const presentation = appearance.status ?? (display.style === "led" ? "light" : "light_and_text");
    const hasStatus = elements.some(({ kind }) => kind === "status");
    if (!hasStatus) card.append(renderWidgetResult(result, presentation));
    if (appearance.accent && /^#[0-9a-f]{6}$/i.test(appearance.accent)) card.style.setProperty("--widget-accent", appearance.accent);
    if (appearance.width) card.style.setProperty("--widget-width", appearance.width + "px");
    card.dataset.surface = appearance.surface ?? "";
    card.dataset.density = appearance.density ?? "";
    const actions = definition?.actions ?? [];
    const handled = new Set();
    const addWidgetAction = (id) => {
      const action = actions.find((candidate) => candidate.id === id);
      if (!action || handled.has(action.id)) return;
      handled.add(action.id);
      const control = button(action.label, () => void invokeWidget(widget, state.revision, action.id, workspaceId), "widget.activate");
      if (display.style === "button" && id === display.primary_action) control.classList.add("primary");
      card.append(control);
    };
    let hasDetails = false;
    for (const entry of elements) {
      if (entry.kind === "button") addWidgetAction(entry.action);
      if (entry.kind === "label") card.append(element("p", entry.text));
      if (entry.kind === "status") {
        card.append(renderWidgetResult(result, presentation, !hasDetails));
        hasDetails = true;
      }
      if (["counter", "progress"].includes(entry.kind)) {
        const value = result?.element_values?.[entry.source]?.[entry.field];
        const label = entry.label ?? entry.field;
        card.append(element("p", label + " · " + (value ?? "Unavailable")));
        if (entry.kind === "progress" && Number.isFinite(Number(value)) && entry.max > 0) {
          const progress = element("progress");
          progress.max = entry.max;
          progress.value = Math.max(0, Math.min(entry.max, Number(value)));
          progress.setAttribute("aria-label", label);
          card.append(progress);
        }
      }
    }
    if (display.primary_action) addWidgetAction(display.primary_action);
    return card;
  }));
}
async function invokeWidget(widget, revision, action, workspace, direct = false) {
  try {
    if (workspace !== workspaceId) throw new Error("Select the original workspace before running this action.");
    const fields = { workspace_id: workspace, widget: widget.id, revision, action_id: action };
    const result = await actionRpc(direct ? "widget.invoke" : "widget.activate",
      direct ? fields : { ...fields, ...terminalSize() }, "WidgetAction");
    const pane = result.Pane ?? result.RunnerStarted?.id;
    if (pane) {
      if (byId("settings").open) byId("settings").close();
      await refreshWorkspace(true);
      if (workspaceId === workspace && paneSummary(pane)) setPane(pane);
      return;
    }
    const body = byId("widget-action-result");
    if (result.OpenUrl) {
      const href = safeTerminalLink(result.OpenUrl);
      if (!href) throw new Error("Open a supported HTTP or HTTPS address.");
      const link = element("a", "Open " + href);
      link.href = href;
      link.target = "_blank";
      link.rel = "noopener noreferrer";
      body.replaceChildren(link);
    } else if (result.Output) body.replaceChildren(renderWidgetResult(result.Output));
    if (byId("settings").open) swapDialog("settings", "widget-result-dialog");
    else showDialog("widget-result-dialog");
  } catch (error) {
    if (byId("settings").open) settingsStatus(error.message);
    else announce(error.message, true);
    if (workspaceId === workspace) void refreshWorkspaceSurface(workspace, true);
  }
}

function renderPaneWidgetSummary() {
  const parent = byId("pane-widget-summary");
  const workspace = activeWorkspace;
  const config = sharedStates.get(workspaceId)?.document.pane_widgets ?? {};
  const role = paneSummary()?.role;
  const insight = terminal.grid?.insight;
  const cargo = workspace?.project?.tools?.some((tool) => tool.toLowerCase() === "cargo");
  const signature = JSON.stringify([workspace?.id, role, insight, config, cargo]);
  const nodes = [];
  if (["service", "runner"].includes(role) && insight && config[role + "_enabled"] !== false) {
    const display = config[role] ?? {};
    const details = [display.label ?? roleLabels[role], insight.phase];
    if (role === "runner") {
      details.push(insight.passed + " passed", insight.failed + " failed");
      if (display.show_warnings !== false && insight.warnings) details.push(insight.warnings + " warnings");
    }
    if (display.show_duration !== false && insight.elapsed_secs) details.push(insight.elapsed_secs + "s");
    nodes.push(element("p", details.join(" · ")));
  }
  if (cargo) {
    for (const [command, label] of [["test", "Cargo Test"], ["check", "Cargo Check"]]) {
      if (!config["hide_cargo_" + command]) {
        nodes.push(button(label, (event) => void launchCargo(workspace.id, command, event.currentTarget), "terminal.spawn"));
      }
    }
  }
  parent.hidden = !nodes.length;
  stableList(parent, signature, () => nodes);
}
async function launchCargo(workspace, command, control) {
  control.disabled = true;
  try {
    const pane = await actionRpc("terminal.spawn", {
      workspace_id: workspace, role: "runner", command: ["cargo", command], shell: null, env: {}, ...terminalSize(),
    }, "PaneSpawned");
    await refreshWorkspace(true);
    if (workspace === workspaceId && paneSummary(pane.id)) setPane(pane.id);
  } catch (error) { announce(error.message, true); }
  finally { control.disabled = false; }
}

const splitPaneCache = new Map();
let splitFlight = false;
let splitPending;
let splitWrite = false;
let splitDrag;
function clampSplit(value) { return Math.round(Math.max(splitBoundary.min, Math.min(splitBoundary.max, value))); }
function currentSplitPercent(layout) { return clampSplit((layout?.splits?.column ?? splitBoundary.initial * 10) / 10); }
function drawSplitFraction(value) {
  const holder = byId("terminal-layout");
  byId("terminal-divider").setAttribute("aria-valuenow", String(value));
  holder.style.setProperty("--terminal-column", value + "fr");
  holder.style.setProperty("--secondary-column", (100 - value) + "fr");
}
let layoutOverride;
on("toggle-split", "click", () => {
  const state = sharedStates.get(workspaceId);
  layoutOverride = {
    workspace: workspaceId,
    savedSplit: Boolean(state?.document.layout?.split_view),
    visible: byId("terminal-layout").dataset.split !== "true",
  };
  renderSplitLayout();
});

function renderSplitLayout() {
  const holder = byId("terminal-layout");
  const paneArea = byId("split-terminals");
  const state = sharedStates.get(workspaceId);
  const panes = labeledPanes(activeWorkspace?.panes ?? []).filter(([pane]) => pane.id !== paneId);
  const savedSplit = Boolean(state?.document.layout?.split_view);
  if (layoutOverride && (layoutOverride.workspace !== workspaceId || (state && layoutOverride.savedSplit !== savedSplit))) {
    layoutOverride = undefined;
  }
  const canSplit = Boolean(state && paneId && panes.length);
  const active = canSplit && (layoutOverride?.visible ?? savedSplit);
  const toggle = byId("toggle-split");
  toggle.hidden = !canSplit;
  toggle.textContent = active ? "Focus" : "Split";
  holder.dataset.split = String(active);
  byId("terminal-divider").hidden = !active;
  paneArea.hidden = !active;
  if (!active) return;
  const activeIds = new Set(panes.map(([pane]) => pane.id));
  for (const id of splitPaneCache.keys()) {
    if (!activeIds.has(id)) splitPaneCache.delete(id);
  }
  if (!splitDrag && !splitPending && !splitWrite) drawSplitFraction(currentSplitPercent(state.document.layout));
  const signature = JSON.stringify([workspaceId, paneId, panes.map(([pane, name]) => [pane.id, name])]);
  stableList(paneArea, signature, () => panes.map(([pane, name]) => {
    const article = element("section");
    article.className = "split-pane";
    article.dataset.pane = pane.id;
    article.setAttribute("aria-label", name + " terminal");
    const title = element("header");
    const focus = button(name, () => {
      setPane(pane.id);
      focusTerminalCapture();
    }, "terminal.snapshot");
    focus.dataset.role = pane.role;
    focus.setAttribute("aria-label", "Focus " + name + " terminal");
    title.append(focus);
    const view = element("pre", "Loading terminal…");
    view.setAttribute("aria-label", "Terminal output");
    view.tabIndex = 0;
    article.append(title, view);
    return article;
  }));
  void refreshSplitPanes();
}
async function refreshSplitPanes() {
  const area = byId("split-terminals");
  if (splitFlight || area.hidden || document.hidden) return;
  const workspace = workspaceId;
  splitFlight = true;
  try {
    await Promise.all([...area.children].map(async (card) => {
      const target = card.dataset.pane;
      const previous = splitPaneCache.get(target);
      try {
        const update = await execute("terminal.updates", { pane_id: target, after: previous?.seq ?? null });
        if (!card.isConnected || workspace !== workspaceId) return;
        let grid = update.snapshot ?? previous;
        for (const delta of update.deltas) {
          if (!grid || delta.seq !== grid.seq + 1) {
            splitPaneCache.delete(target);
            return;
          }
          const rows = grid.rows_data.slice(0, delta.rows);
          for (const row of delta.dirty_rows) rows[row.row_index] = row;
          grid = { seq: delta.seq, rows_data: rows };
        }
        if (grid && (previous !== grid || !card.previewed)) {
          const view = card.querySelector("pre");
          const selection = getSelection();
          if (selection && !selection.isCollapsed && selection.containsNode(view, true)) return;
          view.replaceChildren(...grid.rows_data.map((row) => rowNode(row)));
          card.previewed = true;
          splitPaneCache.set(target, grid);
        }
      } catch {
        if (!previous) card.querySelector("pre").textContent = "Terminal output unavailable.";
      }
    }));
  } finally { splitFlight = false; }
}
setInterval(() => void refreshSplitPanes(), 1100);

function queueSplitWrite(value) {
  if (!workspaceId || byId("terminal-divider").hidden) return;
  splitPending = { workspace: workspaceId, value: clampSplit(value) };
  drawSplitFraction(splitPending.value);
  void flushSplitWrites();
}
async function flushSplitWrites() {
  if (splitWrite) return;
  splitWrite = true;
  try {
    while (splitPending) {
      const { workspace, value } = splitPending;
      splitPending = null;
      const state = sharedStates.get(workspace);
      if (!state || workspace !== workspaceId) continue;
      const document = structuredClone(state.document);
      document.layout.splits.column = value * 10;
      const result = await execute("settings.update", { workspace_id: workspace, revision: state.revision, document, scope: "layout" });
      if (result.WorkbenchConflict) {
        recordSettings(workspace, result.WorkbenchConflict);
        splitPending = null;
        announce("The shared layout changed. Adjust the current divider to save a new width.", true);
        break;
      }
      recordSettings(workspace, rpc(result, "Workbench"));
    }
  } catch (error) {
    splitPending = null;
    announce(error.message, true);
  } finally {
    splitWrite = false;
    renderSplitLayout();
  }
}
on("terminal-divider", "keydown", (event) => {
  if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return;
  event.preventDefault();
  const current = Number(event.currentTarget.getAttribute("aria-valuenow"));
  const step = event.shiftKey ? 10 : 2;
  const next = { ArrowLeft: current - step, ArrowRight: current + step, Home: splitBoundary.min, End: splitBoundary.max }[event.key];
  queueSplitWrite(next);
});
on("terminal-divider", "pointerdown", (event) => {
  if (event.button !== 0) return;
  event.currentTarget.setPointerCapture(event.pointerId);
  splitDrag = { pointer: event.pointerId, value: Number(event.currentTarget.getAttribute("aria-valuenow")) };
});
on("terminal-divider", "pointermove", (event) => {
  if (splitDrag?.pointer !== event.pointerId) return;
  const bounds = byId("terminal-layout").getBoundingClientRect();
  splitDrag.value = clampSplit((event.clientX - bounds.left) * 100 / bounds.width);
  drawSplitFraction(splitDrag.value);
});
on("terminal-divider", "pointerup", (event) => {
  if (splitDrag?.pointer !== event.pointerId) return;
  const { value } = splitDrag;
  splitDrag = null;
  queueSplitWrite(value);
});
on("terminal-divider", "lostpointercapture", () => {
  if (!splitDrag) return;
  splitDrag = null;
  renderSplitLayout();
});
