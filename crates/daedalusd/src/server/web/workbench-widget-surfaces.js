"use strict";

function createWidgetSurfaces({
  actionRpc, currentDefinition, renderWidgetResult, stableList, refreshWorkspaceSurface, settingsStatus,
  currentWidgetSettingsView, openWidgetSettings,
}) {
  const pinned = byId("pinned-widgets");
  const compact = matchMedia("(min-width: 781px) and (not (pointer: coarse))");
  const more = button("More widgets", () => openPinnedWidgetSettings(null, more));
  more.className = "widget-strip-more";
  more.setAttribute("aria-haspopup", "dialog");
  more.hidden = true;
  const observer = new ResizeObserver(layoutPinnedWidgets);
  observer.observe(pinned);
  compact.addEventListener("change", layoutPinnedWidgets);

  function pinnedCards() {
    return [...pinned.querySelectorAll(":scope > article")];
  }

  function openPinnedWidgetSettings(widgetId, origin) {
    const workspace = workspaceId;
    const generation = workspaceGeneration;
    const focusGroup = origin.closest("[data-focus-group]")?.dataset.focusGroup;
    const settings = byId("settings");
    settings.addEventListener("close", () => {
      const focused = document.activeElement;
      if (workspace !== workspaceId || generation !== workspaceGeneration ||
          (focused !== document.body && !settings.contains(focused)) ||
          dialogs.some((dialog) => dialog.open) || !pinned.getClientRects().length) return;
      const card = pinnedCards().find((candidate) => !candidate.hidden && candidate.dataset.focusGroup === focusGroup);
      const replacement = card?.querySelector(".widget-strip-detail");
      const fallback = more.hidden ? pinned.querySelector("article:not([hidden]) button") ?? pinned : more;
      (replacement ?? fallback).focus({ preventScroll: true });
    }, { once: true });
    void openWidgetSettings(widgetId, origin);
  }

  function layoutPinnedWidgets() {
    if (!pinned.clientWidth) return;
    const cards = pinnedCards();
    const active = document.activeElement;
    const firstHidden = cards.findIndex((card) => card.hidden);
    const focusedCard = cards.find((card) => card.contains(active));
    for (const card of cards) card.hidden = false;
    let visible = cards.length;
    if (compact.matches && cards.length) {
      const style = getComputedStyle(pinned);
      const gap = parseFloat(style.columnGap);
      const room = pinned.clientWidth - parseFloat(style.paddingInlineStart) - parseFloat(style.paddingInlineEnd);
      const widths = cards.map((card) => card.getBoundingClientRect().width);
      const total = widths.reduce((sum, width) => sum + width + gap, -gap);
      if (total > room) {
        const allotted = room - parseFloat(getComputedStyle(more).minInlineSize);
        let used = 0;
        visible = 0;
        for (const width of widths) {
          if (used + width + gap > allotted) break;
          used += width + gap;
          visible += 1;
        }
        more.style.inlineSize = room - used + "px";
      }
    }
    more.hidden = visible === cards.length;
    for (const card of cards.slice(visible)) card.hidden = true;
    if (focusedCard?.hidden) more.focus({ preventScroll: true });
    else if (active === more && more.hidden) {
      const next = cards.slice(Math.max(0, firstHidden)).find((card) => card.querySelector("button"));
      (next?.querySelector("button") ?? pinned).focus({ preventScroll: true });
    }
  }

  function renderPinnedWidgets(workspace, state, results) {
    const widgets = state?.document.widgets.filter(({ pinned }) => pinned) ?? [];
    const signature = stringifyWorkbenchJson([workspace, state?.revision, widgets, [...results]]);
    pinned.hidden = widgets.length === 0;
    stableList(pinned, signature, () => [...widgets.map((widget) => {
      const canUse = () => workspace === workspaceId && cachedSettingsState(workspace)?.revision === state.revision;
      const card = renderWidgetStripItem(widget.name, currentDefinition(state.document, widget), results.get(widget.id),
        (id) => { if (canUse()) void invokeWidget(widget.id, state.revision, id, workspace); },
        (origin) => { if (canUse()) openPinnedWidgetSettings(widget.id, origin); });
      card.dataset.focusGroup = `${workspace}:${widget.id}`;
      return card;
    }), more], undefined, more.hidden ? pinned : more);
    layoutPinnedWidgets();
  }

  function renderWidgetStripItem(name, definition, result, invoke, openDetails) {
    const card = element("article");
    const display = definition?.display ?? {};
    const appearance = display.appearance ?? {};
    card.className = "widget-strip-item";
    card.dataset.style = display.style ?? "badge";
    card.dataset.surface = appearance.surface ?? "automatic";
    card.dataset.density = appearance.density ?? "standard";
    if (/^#[0-9a-f]{6}$/i.test(appearance.accent ?? "")) {
      card.style.setProperty("--widget-accent", appearance.accent);
      card.dataset.customAccent = "true";
    }
    if (appearance.width) {
      card.style.setProperty("--widget-width", appearance.width + "px");
      card.dataset.preferredWidth = "true";
    }

    const elements = display.elements ?? [];
    const actions = definition?.actions ?? [];
    const primary = actions.find(({ id }) => id === display.primary_action);
    const presentation = appearance.status ?? "light_and_text";
    if (!elements.length && primary) {
      const chip = createWidgetAction(primary, invoke, null);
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
        const details = openDetails ? widgetStripDetails(name, openDetails) : renderWidgetDetails(result.details);
        details.classList.add("widget-chip-details");
        card.append(details);
      }
      return card;
    }

    card.dataset.layout = elements.length ? "composed" : "readout";
    const customTitle = elements.find(({ kind, text }) => kind === "label" && text === name);
    const actionIsTitle = !customTitle && ["button", "led"].includes(display.style) && primary?.label === name;
    const title = element("h3", name);
    title.className = customTitle || actionIsTitle ? "sr-only" : "widget-strip-label";
    if (openDetails && !elements.length) {
      const control = widgetStripDetails(name, openDetails);
      control.textContent = name;
      control.removeAttribute("aria-label");
      title.replaceChildren(control);
    }
    card.append(title);
    if (display.icon && !customTitle && !actionIsTitle) prependWidgetIcon(title.firstElementChild ?? title, display.icon);

    let statusShown = !elements.some(({ kind }) => kind === "status");
    if (statusShown) card.append(renderWidgetResult(result, presentation, !openDetails));
    const handled = new Set();
    function addWidgetAction(id, activationId = id) {
      const action = actions.find((candidate) => candidate.id === id);
      if (!action || handled.has(action.id)) return;
      handled.add(action.id);
      const control = createWidgetAction(action, invoke, activationId);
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
          const status = renderWidgetResult(result, presentation, !openDetails && !statusShown);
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
    if (display.primary_action) addWidgetAction(display.primary_action, null);
    if (openDetails && elements.length && (!handled.size || result?.details?.length)) card.append(widgetStripDetails(name, openDetails));
    return card;
  }

  function widgetStripDetails(name, openDetails) {
    const control = button("Details", (event) => openDetails(event.currentTarget));
    control.className = "widget-strip-detail";
    control.setAttribute("aria-label", "Details for " + name);
    control.setAttribute("aria-haspopup", "dialog");
    return control;
  }

  function createWidgetAction(action, invoke, activationId) {
    const control = invoke
      ? button(action.label, () => invoke(activationId), "widget.activate")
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

  function renderWidgetActionOutput(result) {
    const output = document.createDocumentFragment();
    output.append(renderWidgetResult(result, "light_and_text", false));
    let metadata;
    for (const [index, [label, value]] of (result.details ?? []).entries()) {
      if (value.includes("\n")) {
        const heading = element("h3", label);
        heading.id = "widget-output-heading-" + index;
        const pre = element("pre", value);
        pre.tabIndex = 0;
        pre.setAttribute("aria-labelledby", heading.id);
        output.append(heading, pre);
        metadata = null;
      } else {
        if (!metadata) {
          metadata = element("dl");
          metadata.className = "output-metadata";
          output.append(metadata);
        }
        metadata.append(element("dt", label), element("dd", value));
      }
    }
    return output;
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
      } else if (result.Output) body.replaceChildren(renderWidgetActionOutput(result.Output));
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
