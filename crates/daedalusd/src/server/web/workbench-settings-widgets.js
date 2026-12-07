import { stringifyWorkbenchJson } from "./workbench-json.js";
import { button, byId, element, on, stableList } from "./workbench-ui.js";
import { createWidgetEditor } from "./workbench-widget-editor.js";
import {
  beginWidgetResultRead, currentWidgetResultCache, endManualWidgetRead, manualWidgetRead, startManualWidgetRead,
} from "./workbench-widget-results.js";
import { renderWidgetDetails, renderWidgetResult, renderWidgetStripItem, reportMetrics } from "./workbench-widget-cards.js";
import { currentLibraryConnection } from "./workbench-widget-template-library.js";

function renderWidgetPicker(picker, parent, widgets, widget, actions) {
  picker.hidden = !widget;
  const choices = widgets.map(({ id, name }) => [id, name]);
  stableList(picker, JSON.stringify(choices), () => choices.map(([id, name]) => {
    const choice = button(name, () => actions.select(id));
    choice.dataset.focusKey = id;
    choice.setAttribute("aria-controls", parent.id);
    return choice;
  }), "button", byId("new-widget"));
}

function widgetManagementControls(widget, definition, selected, count, actions) {
  const management = element("div");
  management.className = "controls widget-management";
  management.setAttribute("role", "group");
  management.setAttribute("aria-label", "Manage widget");
  const move = (position) => (event) => actions.operate("widget.move", { widget_id: widget.id, position }, event.currentTarget, "Widget moved.");
  const earlier = button("Move earlier", move(selected), "widget.move", "chevron-up");
  earlier.dataset.focusKey = "move-earlier";
  earlier.disabled = selected === 0;
  const later = button("Move later", move(selected + 2), "widget.move", "chevron-down");
  later.dataset.focusKey = "move-later";
  later.disabled = selected === count - 1;
  management.append(
    button("Edit widget", () => actions.edit("widget", widget, definition), "widget.update", "edit"),
    button("Duplicate", (event) => actions.operate("widget.duplicate", { widget_id: widget.id, new_id: crypto.randomUUID() }, event.currentTarget, "Widget duplicated."), "widget.duplicate", "copy"),
    button(widget.pinned ? "Unpin" : "Pin to bar", (event) =>
      actions.operate("widget.pin", { widget_id: widget.id, pinned: !widget.pinned }, event.currentTarget, widget.pinned ? "Widget unpinned." : "Widget pinned."), "widget.pin", "pin"),
    earlier, later,
    button("Save as template", () => actions.edit("template", { name: widget.name, definition }), "widget.template.update", "save"),
    button("Remove widget", (event) => actions.operate("widget.remove", { widget_id: widget.id }, event.currentTarget, "Widget removed."), "widget.remove", "close"),
  );
  return management;
}

function syncWidgetRefreshState(parent, cache, widget, revision) {
  const refresh = parent.querySelector('[data-agent-action="widget.refresh"]');
  if (cache.manual) refresh.setAttribute("aria-disabled", "true");
  else refresh.removeAttribute("aria-disabled");
  const refreshStatus = parent.querySelector(".widget-refresh-status");
  const pending = cache.manual?.target === widget.id && cache.manual.revision === revision
    ? "Refreshing widget result…" : "";
  if (refreshStatus.textContent !== pending) refreshStatus.textContent = pending;
}

// The Widgets tab of Settings. `render` is the tab's one entry: the views below build DOM and act only
// through `actions`, which the controller defines once and which re-render through `render`.
export function createWidgetSettings({
  browserSettings, actionRpc, adoptBaseline, adoptSettingsReply, cachedSettingsState, captureSettingsSection,
  currentDefinition, currentSettingsWorkspace, currentWidgetSettingsView, execute, inDialog, loadSettingsState,
  offerCurrentSettings, recordSettings, selectTemplate, settingsStatus, swapDialog, templateLibrary, widgetSurfaces,
  workspaceSurfaces,
}) {
  const widgetState = { visible: undefined, selection: null, reveal: null };

  const actions = {
    select(id) {
      if (widgetState.selection !== id) {
        widgetState.reveal = null;
        settingsStatus("");
      }
      widgetState.selection = id;
      render();
    },
    refreshResult: (widgetId) => void refreshSettingsWidgetResult(widgetId),
    operate: (action, fields, trigger, message) => widgetOperation(action, fields, trigger, message),
    edit: (kind, item, definition) => openWidgetEditor(kind, item, definition),
    invoke: (widgetId, revision, actionId, options) =>
      void widgetSurfaces().invokeWidget(widgetId, revision, actionId, browserSettings.workspace, options),
  };

  function captureNavigation(widgetId) {
    const inSection = captureSettingsSection();
    const selection = widgetState.visible;
    return () => selection?.id === widgetId && selection === widgetState.visible && inSection();
  }

  function render() {
    const state = browserSettings.baseline;
    const parent = byId("widget-settings-list");
    const picker = byId("widget-settings-picker");
    const widgets = state?.document.widgets ?? [];
    const selected = Math.max(0, widgets.findIndex(({ id }) => id === widgetState.selection));
    const widget = widgets[selected];
    if (widgetState.visible?.id !== widget?.id) widgetState.visible = { id: widget?.id };
    widgetSurfaces().syncWidgetActionProgress();
    renderWidgetPicker(picker, parent, widgets, widget, actions);
    if (!widget) {
      const message = state ? "This workspace has no widgets." : "Load workspace settings to manage widgets.";
      stableList(parent, message, () => [element("p", message)], undefined, byId("new-widget"));
      return;
    }
    widgetState.selection = widget.id;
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
      disclosure.open = widgetState.reveal !== widget.id;
      disclosure.append(element("summary", "Manage"));
      const definition = currentDefinition(state.document, widget);
      const management = widgetManagementControls(widget, definition, selected, widgets.length, actions);
      const controls = element("div");
      controls.className = "controls";
      disclosure.append(management);
      controls.append(button("Refresh result", () => actions.refreshResult(widget.id), "widget.refresh", "refresh"));
      declaredActionButtons(card, controls, widget, definition, state.revision);
      const refreshStatus = element("p");
      refreshStatus.className = "widget-action-progress widget-refresh-status dialog-icon";
      refreshStatus.dataset.icon = "refresh";
      refreshStatus.setAttribute("role", "status");
      card.append(controls, refreshStatus, disclosure);
      return [card];
    }, undefined, picker.children[selected]);
    syncWidgetRefreshState(parent, cache, widget, state.revision);
    const readAt = results ? cache.readAt.get(widget.id) : null;
    renderWidgetResultSection(parent, picker.children[selected], widget, value, elements, readAt);
  }

  function declaredActionButtons(card, controls, widget, definition, revision) {
    if (!definition?.actions?.length) return;
    const { elements = [], primary_action: primary } = definition.display ?? {};
    const buttonActions = new Set(elements.filter(({ kind }) => kind === "button").map(({ action }) => action));
    const direct = element("details");
    direct.append(element("summary", "Other declared actions"));
    const list = element("div");
    list.className = "button-list";
    for (const action of definition.actions) {
      const elementAction = buttonActions.has(action.id);
      if (elementAction || action.id === primary) {
        controls.append(widgetSurfaces().bindActionWorkspace(button(action.label, () => actions.invoke(
          widget.id, revision, elementAction ? action.id : null
        ), "widget.activate"), browserSettings.workspace));
      } else {
        list.append(widgetSurfaces().bindActionWorkspace(button(action.label, () => actions.invoke(
          widget.id, revision, action.id, { direct: true }
        ), "widget.invoke"), browserSettings.workspace));
      }
    }
    if (list.children.length) {
      direct.append(list);
      card.append(direct);
    }
  }

  function renderWidgetResultSection(parent, pickerChoice, widget, value, elements, readAt) {
    const result = parent.querySelector(".widget-result");
    const open = result.querySelector("details")?.open;
    stableList(result, stringifyWorkbenchJson([value, elements, readAt]), () => {
      const update = renderWidgetResult(value, "light_and_text", { showDetails: false });
      const freshness = element("p", "Last read · " + (readAt ?? "Unavailable"));
      freshness.className = "widget-result-freshness";
      update.append(freshness);
      const entries = [...reportMetrics(elements, value), ...(value?.details ?? [])];
      if (entries.length) {
        const details = renderWidgetDetails(entries);
        details.open = Boolean(open);
        update.append(details);
      }
      return [...update.childNodes];
    }, "summary", parent.querySelector('[data-agent-action="widget.refresh"]:enabled') ?? pickerChoice);
    if (widgetState.reveal === widget.id && currentWidgetSettingsView()) {
      const details = result.querySelector("details");
      if (details) {
        details.open = true;
        widgetState.reveal = null;
      }
    }
  }

  async function refreshSettingsWidgetResult(widgetId) {
    if (!currentWidgetSettingsView() || byId("settings").dataset.busy || manualWidgetRead()) return;
    const stillSelected = captureNavigation(widgetId);
    let read;
    try {
      const workspace = currentSettingsWorkspace();
      read = beginWidgetResultRead(workspace, browserSettings.baseline, widgetId);
      if (!read) throw new Error("Widget definitions changed. Refresh the widget list first.");
      settingsStatus("");
      startManualWidgetRead(read);
      render();
      const results = await actionRpc("widget.refresh", { workspace_id: workspace, widget: widgetId }, "WidgetResults");
      const updated = workspaceSurfaces().adoptWidgetResults(read, results, false);
      if (stillSelected()) {
        if (updated) widgetSurfaces().clearSettingsActionOutput();
        settingsStatus(updated
          ? "Widget result refreshed."
          : "Widget definitions changed. Refresh the widget list first.");
      }
    } catch (error) {
      if (stillSelected()) settingsStatus(error.message);
    } finally {
      if (read && endManualWidgetRead(read)) {
        if (currentWidgetSettingsView()) render();
      }
    }
  }

  function widgetOperation(action, fields, trigger, message) {
    const restoreFocus = document.activeElement === trigger;
    const canSelectCopy = action === "widget.duplicate" ? captureNavigation(fields.widget_id) : null;
    void inDialog("settings", "settings-status", trigger, async () => {
      const workspace = currentSettingsWorkspace();
      const result = await execute(action, { workspace_id: workspace, revision: browserSettings.baseline.revision, ...fields });
      const selectCopy = canSelectCopy?.();
      const committed = adoptSettingsReply(result, workspace, "Workspace settings changed. Load the current widgets before trying again.");
      if (!committed) return;
      if (selectCopy) widgetState.selection = fields.new_id;
      render();
      if (restoreFocus && !trigger.isConnected && document.activeElement === document.body &&
          byId("settings").open && browserSettings.section === "widgets") {
        const selected = byId("widget-settings-picker").querySelector('[aria-current="true"]');
        const move = action === "widget.move" && widgetState.selection === fields.widget_id
          ? [...byId("widget-settings-list").querySelectorAll("button[data-focus-key]:enabled")]
            .find((button) => button.dataset.focusKey === trigger.dataset.focusKey)
          : null;
        (move ?? selected ?? byId("new-widget")).focus({ preventScroll: true });
      }
      settingsStatus(message);
      void workspaceSurfaces().refreshWorkspaceSurface(workspace, true);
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
        const updated = await workspaceSurfaces().readWidgetResults(target, reviewed);
        if (inSection()) settingsStatus(updated ? "Widget results loaded." : "Widget definitions changed. Refresh again.");
      } catch (error) {
        if (inSection()) throw error;
      }
    }, "Refreshing widget list…");
  });

  const { openWidgetEditor, syncWidgetEditorTemplates } = createWidgetEditor({
    cachedSettingsState, captureSettingsSection, currentDefinition, recordSettings, settingsStatus,
    renderWidgetStripItem: (name, definition, result) => renderWidgetStripItem(name, definition, result),
    settingsSnapshot() {
      const { baseline, workspace } = browserSettings;
      return { baseline, workspace };
    },
    updateWidgetBaseline(state, widgetId) {
      adoptBaseline(state);
      if (widgetId !== undefined) widgetState.selection = widgetId;
    },
    restoreSettings(savedTemplateId) {
      if (savedTemplateId !== undefined && browserSettings.section === "templates") selectTemplate(savedTemplateId);
      swapDialog("widget-editor", "settings");
      if (browserSettings.section === "widgets") {
        render();
        const selected = byId("widget-settings-picker").querySelector('[aria-current="true"]');
        (selected ?? byId("new-widget")).focus();
      }
      if (browserSettings.section === "templates") {
        templateLibrary().renderLibrary();
        byId("template-settings-picker").querySelector('[aria-current="true"]')?.focus({ preventScroll: true });
        if (!currentLibraryConnection().library) void templateLibrary().refreshLibrary();
      }
    },
  });

  return {
    render,
    captureNavigation,
    // Opens the tab on one widget with its result report expanded.
    reveal(widgetId) {
      widgetState.selection = widgetId;
      widgetState.reveal = widgetId;
      render();
    },
    clearReveal() {
      widgetState.reveal = null;
    },
    forgetSelection() {
      widgetState.selection = null;
    },
    widgetOperation,
    openWidgetEditor,
    syncWidgetEditorTemplates,
  };
}
