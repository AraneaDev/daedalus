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
      const card = renderWidgetStripItem(widget.name, currentDefinition(state.document, widget), results.get(widget.id),
        (id) => void invokeWidget(widget.id, state.revision, id, workspace));
      card.dataset.focusGroup = `${workspace}:${widget.id}`;
      return card;
    }));
  }

  function renderWidgetStripItem(name, definition, result, invoke) {
    const card = element("article");
    const display = definition?.display ?? {};
    const appearance = display.appearance ?? {};
    card.className = "widget-strip-item";
    card.dataset.style = display.style ?? "badge";
    card.dataset.surface = appearance.surface ?? "automatic";
    card.dataset.density = appearance.density ?? "standard";
    if (/^#[0-9a-f]{6}$/i.test(appearance.accent ?? "")) card.style.setProperty("--widget-accent", appearance.accent);
    if (appearance.width) {
      card.style.setProperty("--widget-width", appearance.width + "px");
      card.dataset.preferredWidth = "true";
    }

    const elements = display.elements ?? [];
    const actions = definition?.actions ?? [];
    const primary = actions.find(({ id }) => id === display.primary_action);
    const presentation = appearance.status ?? "light_and_text";
    if (!elements.length && primary) {
      const chip = createWidgetAction(primary, invoke);
      chip.replaceChildren();
      chip.className = "widget-strip-chip";
      const label = element("span", name === primary.label ? name : name + " · " + primary.label);
      chip.setAttribute("aria-label", label.textContent);
      label.className = "widget-strip-label";
      if (display.icon) prependWidgetIcon(label, display.icon);
      const repeatsAction = display.style === "button" && presentation === "light_and_text" &&
        result?.level === "info" && result.label === name && primary.label === name && !result.details?.length;
      if (!repeatsAction) {
        const statusText = result ? widgetStatusText(result) : "Widget status unavailable.";
        const status = renderWidgetStatus(statusText, result?.level ?? "info", result ? presentation : "text");
        status.id = "widget-chip-status-" + crypto.randomUUID();
        chip.setAttribute("aria-describedby", status.id);
        chip.title = label.textContent + " · " + statusText;
        chip.append(status);
      } else {
        chip.title = label.textContent;
      }
      chip.append(label);
      card.dataset.layout = "standalone";
      card.append(chip);
      if (result?.details?.length) {
        const details = renderWidgetDetails(result.details);
        details.className = "widget-chip-details";
        card.append(details);
      }
      return card;
    }

    card.dataset.layout = elements.length ? "composed" : "readout";
    const customTitle = elements.find(({ kind, text }) => kind === "label" && text === name);
    const actionIsTitle = !customTitle && ["button", "led"].includes(display.style) && primary?.label === name;
    const title = element("h3", name);
    title.className = customTitle || actionIsTitle ? "sr-only" : "widget-strip-label";
    card.append(title);
    if (display.icon && !customTitle && !actionIsTitle) prependWidgetIcon(title, display.icon);

    let statusShown = !elements.some(({ kind }) => kind === "status");
    if (statusShown) card.append(renderWidgetResult(result, presentation));
    const handled = new Set();
    function addWidgetAction(id) {
      const action = actions.find((candidate) => candidate.id === id);
      if (!action || handled.has(action.id)) return;
      handled.add(action.id);
      const control = createWidgetAction(action, invoke);
      control.className = "widget-strip-action";
      if (display.style === "button" && action === primary) control.dataset.primary = "true";
      if (actionIsTitle && action === primary && display.icon) prependWidgetIcon(control, display.icon);
      sizeWidgetCell(control, action.label, 46);
      card.append(control);
    }
    for (const entry of elements) {
      switch (entry.kind) {
        case "button": addWidgetAction(entry.action); break;
        case "label": {
          const label = element("span", entry.text);
          label.className = "widget-strip-label";
          if (entry === customTitle && display.icon) prependWidgetIcon(label, display.icon);
          sizeWidgetCell(label, label.textContent, 24);
          card.append(label);
          break;
        }
        case "status": {
          const status = renderWidgetResult(result, presentation, !statusShown);
          const statusAllowance = presentation === "light" ? "" : "0".repeat(18);
          sizeWidgetCell(status, statusAllowance, 24);
          card.append(status);
          statusShown = true;
          break;
        }
        case "counter":
        case "progress":
          card.append(renderWidgetMetric(entry, result?.element_values?.[entry.source]?.[entry.field]));
          break;
      }
    }
    if (display.primary_action) addWidgetAction(display.primary_action);
    return card;
  }

  function createWidgetAction(action, invoke) {
    const control = invoke
      ? button(action.label, () => invoke(action.id), "widget.activate")
      : element("button", action.label);
    control.type = "button";
    control.disabled = !invoke;
    control.dataset.focusKey = action.id;
    return control;
  }

  function sizeWidgetCell(node, text, minimum) {
    // Reserve fixed widths from configured labels, as the desktop footer does.
    node.classList.add("widget-strip-cell");
    node.style.setProperty("--widget-cell-ink-width", Array.from(text).length * 9 + "px");
    node.style.setProperty("--widget-cell-min", minimum + "px");
  }

  function prependWidgetIcon(label, icon) {
    const node = element("span", icon + " ");
    node.className = "widget-strip-icon";
    node.setAttribute("aria-hidden", "true");
    label.prepend(node);
  }

  function renderWidgetMetric(entry, value) {
    const label = entry.label ?? entry.field;
    const metric = element("div");
    metric.className = "widget-strip-metric";
    const maximum = Number(entry.max);
    const showProgress = entry.kind === "progress" && value != null && Number.isFinite(Number(value)) && maximum > 0;
    const text = element("p", label + ": ");
    const reading = element("span", showProgress ? value + "/" + entry.max : value ?? "Unavailable");
    reading.className = "widget-strip-value";
    text.append(reading);
    metric.append(text);
    if (entry.kind === "progress") {
      sizeWidgetCell(metric, label + ": " + entry.max + "/" + entry.max, 66);
      metric.classList.add("widget-strip-progress");
    } else {
      sizeWidgetCell(metric, label + ": 00000", 24);
      metric.classList.add("widget-strip-counter");
    }
    if (showProgress) {
      const progress = element("progress");
      progress.max = maximum;
      progress.value = Math.max(0, Math.min(maximum, Number(value)));
      progress.setAttribute("aria-label", label);
      metric.append(progress);
    }
    return metric;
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
      const level = insight.phase === "Failed" || insight.failed ? "error"
        : insight.phase === "Passed" && !insight.warnings ? "ok"
          : insight.warnings ? "warn" : "info";
      nodes.push(renderWidgetStatus(details.join(" · "), level));
    }
    if (cargo) {
      for (const [command, label] of [["test", "Cargo Test"], ["check", "Cargo Check"]]) {
        if (!config["hide_cargo_" + command]) {
          const control = button(label, (event) => void launchCargo(workspace.id, command, event.currentTarget), "terminal.spawn");
          control.className = "widget-strip-action";
          nodes.push(control);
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

  return { renderPinnedWidgets, renderPaneSummary, renderWidgetStripItem, invokeWidget };
}
