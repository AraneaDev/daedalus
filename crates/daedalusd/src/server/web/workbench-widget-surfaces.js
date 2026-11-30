"use strict";

function createWidgetSurfaces({
  actionRpc, currentDefinition, renderWidgetResult, stableList, refreshWorkspaceSurface, settingsStatus, currentWidgetSettingsView,
}) {
  function renderPinnedWidgets(workspace, state, results) {
    const parent = byId("pinned-widgets");
    const widgets = state?.document.widgets.filter(({ pinned }) => pinned) ?? [];
    const signature = stringifyWorkbenchJson([workspace, state?.revision, widgets, [...results]]);
    parent.hidden = widgets.length === 0;
    stableList(parent, signature, () => widgets.map((widget) => {
      const card = element("article");
      const definition = currentDefinition(state.document, widget);
      const display = definition?.display ?? {};
      const appearance = display.appearance ?? {};
      const result = results.get(widget.id);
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
        const control = button(action.label, () => void invokeWidget(widget.id, state.revision, action.id, workspace), "widget.activate");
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
          const maximum = Number(entry.max);
          if (entry.kind === "progress" && Number.isFinite(Number(value)) && maximum > 0) {
            const progress = element("progress");
            progress.max = maximum;
            progress.value = Math.max(0, Math.min(maximum, Number(value)));
            progress.setAttribute("aria-label", label);
            card.append(progress);
          }
        }
      }
      if (display.primary_action) addWidgetAction(display.primary_action);
      return card;
    }));
  }

  async function invokeWidget(widgetId, revision, action, workspace, direct = false) {
    const settings = byId("settings");
    const view = currentWidgetSettingsView();
    const generation = workspaceGeneration;
    const isCurrent = () => workspace === workspaceId && generation === workspaceGeneration &&
      currentWidgetSettingsView() === view && dialogs.every((dialog) => !dialog.open || (dialog === settings && view));
    if (!isCurrent()) return;
    try {
      const fields = { workspace_id: workspace, widget: widgetId, revision, action_id: action };
      const result = await actionRpc(direct ? "widget.invoke" : "widget.activate",
        direct ? fields : { ...fields, ...terminalSize() }, "WidgetAction");
      const pane = result.Pane ?? result.RunnerStarted?.id;
      if (pane) {
        if (workspace === workspaceId) await refreshWorkspace(true);
        if (isCurrent() && paneSummary(pane)) {
          if (view) settings.close();
          setPane(pane);
        }
        return;
      }
      if (!isCurrent()) return;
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
      if (view) swapDialog("settings", "widget-result-dialog");
      else showDialog("widget-result-dialog");
    } catch (error) {
      if (isCurrent()) {
        if (view) settingsStatus(error.message);
        else announce(error.message, true);
      }
      if (workspaceId === workspace) void refreshWorkspaceSurface(workspace, true);
    }
  }

  function renderPaneSummary({ workspace, config, role, insight }) {
    const parent = byId("pane-widget-summary");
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
    const canSelect = captureTerminalNavigation(workspace);
    control.disabled = true;
    try {
      const pane = await actionRpc("terminal.spawn", {
        workspace_id: workspace, role: "runner", command: ["cargo", command], shell: null, env: {}, ...terminalSize(),
      }, "PaneSpawned");
      await refreshWorkspace(true);
      if (canSelect() && paneSummary(pane.id)) setPane(pane.id);
      if (workspace === workspaceId) announce(command === "check" ? "Cargo Check started." : "Cargo Test started.");
    } catch (error) { announce(error.message, true); }
    finally { control.disabled = false; }
  }

  return { renderPinnedWidgets, renderPaneSummary, invokeWidget };
}
