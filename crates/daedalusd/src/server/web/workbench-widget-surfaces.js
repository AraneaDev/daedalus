"use strict";

function createWidgetSurfaces({
  actionRpc, currentDefinition, renderWidgetResult, stableList, refreshWorkspaceSurface, settingsStatus,
  currentWidgetSettingsView, captureWidgetSettingsNavigation, openWidgetSettings,
}) {
  const pinned = byId("pinned-widgets");
  const footer = byId("workbench-footer");
  const cargoShortcuts = byId("cargo-shortcuts");
  const pendingCargo = new Set();
  const outputDialog = byId("widget-result-dialog");
  const settingsOutput = byId("widget-settings-action-output");
  const settingsResultStatus = byId("widget-settings-output-status");
  const settingsResultBody = byId("widget-settings-output-body");
  const pendingActions = new Map();
  let pinnedOutputOrigin;
  let settingsOutputOwner;
  const progressMessage = "Running widget action…";
  const compact = matchMedia("(min-width: 781px) and (not (pointer: coarse))");
  const more = button("More widgets", () => openPinnedWidgetSettings(null, more));
  more.className = "widget-strip-more";
  more.setAttribute("aria-haspopup", "dialog");
  more.hidden = true;
  const observer = new ResizeObserver(layoutPinnedWidgets);
  observer.observe(pinned);
  compact.addEventListener("change", layoutPinnedWidgets);
  document.addEventListener("workbench:workspace", syncWidgetActionProgress);
  document.addEventListener("workbench:pane", syncWidgetActionProgress);
  byId("settings").addEventListener("close", syncWidgetActionProgress);
  outputDialog.addEventListener("close", () => {
    if (outputDialog.open || !pinnedOutputOrigin) return;
    const active = document.activeElement;
    if (pinned.contains(active) && pinned.scrollHeight > pinned.clientHeight) {
      const top = pinned.getBoundingClientRect().top + pinned.clientTop;
      const bottom = top + pinned.clientHeight;
      const rect = active.getBoundingClientRect();
      if (rect.top < top) pinned.scrollTop += rect.top - top;
      else if (rect.bottom > bottom) pinned.scrollTop += rect.bottom - bottom;
    }
    pinnedOutputOrigin = null;
  });

  function showActionPending(control) {
    if (pendingActions.has(control.dataset.widgetActionWorkspace)) control.setAttribute("aria-disabled", "true");
    else control.removeAttribute("aria-disabled");
  }

  function bindActionWorkspace(control, workspace) {
    control.dataset.widgetActionWorkspace = workspace;
    showActionPending(control);
    return control;
  }

  function syncWidgetActionProgress() {
    if (settingsOutputOwner && !settingsOutputOwner()) {
      settingsOutputOwner = null;
      settingsOutput.hidden = true;
      settingsResultStatus.replaceChildren();
      settingsResultBody.replaceChildren();
    }
    const active = pendingActions.get(workspaceId);
    const running = Boolean(active?.isCurrent());
    for (const [id, visible] of [
      ["widget-action-progress", running && !active.view],
      ["widget-settings-action-progress", running && active.view],
    ]) {
      const notice = byId(id);
      const message = visible ? progressMessage : "";
      if (notice.textContent !== message) notice.textContent = message;
    }
    for (const control of document.querySelectorAll("button[data-widget-action-workspace]")) showActionPending(control);
  }

  function pinnedCards() {
    return [...pinned.querySelectorAll(":scope > article")];
  }

  function resolvePinnedAction(origin) {
    if (!origin || origin.workspace !== workspaceId || origin.generation !== workspaceGeneration || pinned.hidden) return null;
    const card = pinnedCards().find((node) => node.dataset.focusGroup === origin.group);
    if (!card) return null;
    if (card.hidden) return more.hidden ? null : more;
    if (card.dataset.compactDisplay === "true") return card.querySelector(".widget-strip-compact");
    return [...card.querySelectorAll("button[data-focus-key]")]
      .find((button) => button.dataset.focusKey === origin.action) ?? null;
  }

  function updatePinnedOutputOrigin() {
    if (!outputDialog.open || !pinnedOutputOrigin) return;
    const terminal = byId("terminal-capture");
    const fallback = terminal.getClientRects().length && paneId ? terminal : byId("toggle-workspaces");
    dialogOrigins.set(outputDialog, resolvePinnedAction(pinnedOutputOrigin) ?? fallback);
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
      const replacement = card?.querySelector(".widget-strip-detail:not([hidden])");
      const fallback = more.hidden ? pinned.querySelector("article:not([hidden]) button") ?? pinned : more;
      (replacement ?? fallback).focus({ preventScroll: true });
    }, { once: true });
    void openWidgetSettings(widgetId, origin);
  }

  function layoutPinnedWidgets() {
    if (!pinned.clientWidth) {
      updatePinnedOutputOrigin();
      return;
    }
    const cards = pinnedCards();
    const active = document.activeElement;
    const firstHidden = cards.findIndex((card) => card.hidden);
    const focusedCard = cards.find((card) => card.contains(active));
    for (const card of cards) {
      card.hidden = false;
      card.style.removeProperty("--widget-slot-width");
      if (!compact.matches) showComposition(card, true);
    }
    let visible = cards.length;
    if (compact.matches && cards.length) {
      const style = getComputedStyle(pinned);
      const gap = parseFloat(style.columnGap);
      const room = pinned.clientWidth - parseFloat(style.paddingInlineStart) - parseFloat(style.paddingInlineEnd);
      const minimum = 110;
      const capacity = Math.max(1, Math.floor((room + gap) / (minimum + gap)));
      const overflow = capacity < cards.length;
      visible = overflow ? capacity - 1 : cards.length;
      const slots = cards.slice(0, visible).map((card) => ({
        card, width: minimum, preferred: Number(card.dataset.preferredWidth) || 0,
        full: Number(card.dataset.composedWidth) || 0,
      }));
      if (overflow) slots.push({ card: more, width: minimum, preferred: 0, full: 0 });
      let spare = Math.max(0, room - slots.length * minimum - (slots.length - 1) * gap);
      for (const slot of slots) {
        const extra = Math.max(0, slot.full - minimum);
        if (extra <= spare) {
          slot.width += extra;
          spare -= extra;
          showComposition(slot.card, true);
        } else {
          showComposition(slot.card, false);
          slot.full = 0;
        }
      }
      for (const slot of slots) {
        const extra = Math.min(spare, Math.max(0, slot.preferred - slot.width));
        slot.width += extra;
        spare -= extra;
      }
      const flexible = slots.filter(({ preferred, full }) => !preferred && !full);
      const flexWidth = Math.min(190, minimum + spare / Math.max(1, flexible.length));
      for (const slot of slots) {
        const width = slot.preferred || slot.full ? slot.width : flexWidth;
        slot.card.style.setProperty("--widget-slot-width", width + "px");
      }
    }
    more.hidden = visible === cards.length;
    for (const card of cards.slice(visible)) card.hidden = true;
    if (focusedCard?.hidden) more.focus({ preventScroll: true });
    else if (focusedCard && active.hidden) {
      focusedCard.querySelector("button:not([hidden])")?.focus({ preventScroll: true });
    }
    else if (active === more && more.hidden) {
      const next = cards.slice(Math.max(0, firstHidden)).find((card) => card.querySelector("button:not([hidden])"));
      (next?.querySelector("button:not([hidden])") ?? pinned).focus({ preventScroll: true });
    }
    updatePinnedOutputOrigin();
  }

  function showComposition(card, visible) {
    const shortcut = card.querySelector(".widget-strip-compact");
    if (!shortcut) return;
    card.dataset.compactDisplay = String(!visible);
    for (const child of card.children) child.hidden = child === shortcut ? visible : !visible;
  }

  function renderPinnedWidgets(workspace, state, results) {
    const widgets = state?.document.widgets.filter(({ pinned }) => pinned) ?? [];
    const signature = stringifyWorkbenchJson([workspace, state?.revision, widgets, [...results]]);
    pinned.hidden = widgets.length === 0;
    footer.hidden = pinned.hidden && cargoShortcuts.hidden;
    stableList(pinned, signature, () => [...widgets.map((widget) => {
      const canUse = () => workspace === workspaceId && cachedSettingsState(workspace)?.revision === state.revision;
      const card = renderWidgetStripItem(widget.name, currentDefinition(state.document, widget), results.get(widget.id),
        (id, origin) => { if (canUse()) void invokeWidget(widget.id, state.revision, id, workspace, false, origin); },
        (origin) => { if (canUse()) openPinnedWidgetSettings(widget.id, origin); });
      card.dataset.focusGroup = `${workspace}:${widget.id}`;
      for (const control of card.querySelectorAll('button[data-agent-action="widget.activate"]')) bindActionWorkspace(control, workspace);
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
      card.dataset.preferredWidth = String(appearance.width);
    }

    const elements = display.elements ?? [];
    const actions = definition?.actions ?? [];
    const primary = actions.find(({ id }) => id === display.primary_action);
    const presentation = appearance.status ?? "light_and_text";
    if (!elements.length && primary) {
      const chip = createWidgetAction(primary, invoke, null);
      chip.replaceChildren();
      chip.className = "widget-strip-chip";
      const label = element("span", primary.label);
      const description = name === primary.label ? name : name + " · " + primary.label;
      chip.setAttribute("aria-label", description);
      label.className = "widget-strip-label";
      if (display.icon) prependWidgetIcon(label, display.icon);
      const repeatsAction = result?.level === "info" && result.label === name && !result.details?.length;
      chip.append(label);
      if (!repeatsAction || presentation === "light") {
        const statusText = result ? widgetStatusText(result) : "Widget status unavailable.";
        const status = renderWidgetStatus(statusText, result?.level ?? "info", result ? presentation : "text");
        if (!result) status.classList.add("sr-only");
        status.id = "widget-chip-status-" + crypto.randomUUID();
        chip.setAttribute("aria-describedby", status.id);
        chip.title = description + " · " + statusText;
        chip.append(status);
      } else {
        chip.title = description;
      }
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
    if (elements.length && !title.classList.contains("sr-only")) sizeWidgetCell(title, title.textContent, 24);

    let statusShown = !elements.some(({ kind }) => kind === "status");
    if (statusShown) {
      const status = renderWidgetResult(result, presentation, !openDetails);
      if (elements.length && openDetails) sizeWidgetCell(status, presentation === "light" ? "" : "0".repeat(18), 24);
      card.append(status);
    }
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
    if (openDetails && elements.length) {
      const details = widgetStripDetails(name, openDetails);
      sizeWidgetCell(details, "Details", 46);
      card.append(details);
      const inset = { compact: 4, spacious: 9 }[card.dataset.density] ?? 6;
      const gap = { compact: 2, spacious: 5 }[card.dataset.density] ?? 3;
      const cells = [...card.children].filter((child) => child.classList.contains("widget-strip-cell"));
      card.dataset.composedWidth = String(cells.reduce((width, child) => width + gap + Math.max(
        parseFloat(child.style.getPropertyValue("--widget-cell-min")),
        parseFloat(child.style.getPropertyValue("--widget-cell-ink-width")) + 2 * inset,
      ), gap));
      const shortcut = widgetStripDetails(name, openDetails);
      shortcut.textContent = name;
      shortcut.classList.add("widget-strip-compact");
      shortcut.hidden = true;
      card.append(shortcut);
    }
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
      ? button(action.label, (event) => invoke(activationId, event.currentTarget), "widget.activate")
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

  function renderWidgetActionOutput(result, showSummary = true) {
    const output = document.createDocumentFragment();
    if (showSummary) output.append(renderWidgetResult(result, "light_and_text", false));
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

  async function invokeWidget(widgetId, revision, action, workspace, direct = false, trigger = null) {
    const settings = byId("settings");
    const view = currentWidgetSettingsView();
    const stillNavigating = captureTerminalNavigation(workspace);
    const stillEditing = view && captureWidgetSettingsNavigation(widgetId);
    const isCurrent = () => stillNavigating() && currentWidgetSettingsView() === view &&
      (view ? stillEditing() : byId("agent-board").hidden) &&
      dialogs.every((dialog) => !dialog.open || (dialog === settings && view));
    if (!isCurrent() || pendingActions.has(workspace)) return;
    const origin = trigger && {
      workspace, generation: workspaceGeneration,
      group: trigger.closest("[data-focus-group]")?.dataset.focusGroup,
      action: trigger.dataset.focusKey,
    };
    const notice = byId(view ? "settings-status" : "status");
    const noticeKey = () => JSON.stringify([workspace, widgetId, action, direct, notice.textContent]);
    if (notice.dataset.widgetActionError === noticeKey()) {
      if (view) settingsStatus("");
      else announce("");
    }
    const fields = { workspace_id: workspace, widget: widgetId, revision, action_id: action };
    const payload = direct ? fields : { ...fields, ...terminalSize() };
    pendingActions.set(workspace, { view, isCurrent });
    syncWidgetActionProgress();
    try {
      const result = await actionRpc(direct ? "widget.invoke" : "widget.activate", payload, "WidgetAction");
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
      if (result.Output && view) {
        const output = result.Output;
        settingsOutputOwner = stillEditing;
        settingsResultStatus.replaceChildren(renderWidgetStatus(widgetStatusText(output), output.level));
        settingsResultBody.replaceChildren(renderWidgetActionOutput(output, false));
        settingsOutput.hidden = !output.details?.length;
        return;
      }
      if (result.Output && !result.Output.details?.length) {
        const output = result.Output;
        announce(widgetStatusText(output), output.level === "error", output.level);
        if (output.level === "error") notice.dataset.widgetActionError = noticeKey();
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
      } else if (result.Output) body.replaceChildren(renderWidgetActionOutput(result.Output));
      else throw new Error("The widget did not return output.");
      body.scrollTop = 0;
      if (view) swapDialog("settings", "widget-result-dialog");
      else {
        pinnedOutputOrigin = origin;
        showDialog("widget-result-dialog", resolvePinnedAction(origin) ?? document.activeElement);
        updatePinnedOutputOrigin();
      }
    } catch (error) {
      if (isCurrent()) {
        if (view) settingsStatus(error.message);
        else announce(error.message, true, "error");
        notice.dataset.widgetActionError = noticeKey();
      }
      if (workspaceId === workspace) void refreshWorkspaceSurface(workspace, true);
    } finally {
      pendingActions.delete(workspace);
      syncWidgetActionProgress();
    }
  }

  function renderPaneSummary({ workspace, config, role, insight }) {
    const parent = byId("pane-widget-summary");
    const signature = JSON.stringify([workspace?.id, role, insight, config]);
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
    parent.hidden = !nodes.length;
    stableList(parent, signature, () => nodes);
  }

  function syncCargoPending() {
    for (const control of cargoShortcuts.querySelectorAll("button")) {
      if (pendingCargo.has(control.dataset.cargoLaunch)) control.setAttribute("aria-disabled", "true");
      else control.removeAttribute("aria-disabled");
    }
  }

  function renderCargoShortcuts(workspace, config) {
    const generation = workspaceGeneration;
    const commands = workspace?.project?.tools?.some((tool) => tool.toLowerCase() === "cargo")
      ? [["test", "Cargo Test"], ["check", "Cargo Check"]].filter(([command]) => !config["hide_cargo_" + command])
      : [];
    cargoShortcuts.hidden = !commands.length;
    footer.hidden = pinned.hidden && cargoShortcuts.hidden;
    const signature = JSON.stringify([workspace?.id, generation, commands]);
    stableList(cargoShortcuts, signature, () => commands.map(([command, label]) => {
      const key = generation + ":" + workspace.id + ":" + command;
      const control = button(label, () => void launchCargo(workspace.id, generation, command, label, key), "terminal.spawn");
      control.dataset.cargoLaunch = key;
      return control;
    }), "button", paneId ? byId("terminal-capture") : byId("toggle-workspaces"));
    syncCargoPending();
  }

  async function launchCargo(workspace, generation, command, label, key) {
    if (workspace !== workspaceId || workspace !== activeWorkspace?.id ||
        generation !== workspaceGeneration || pendingCargo.has(key)) return;
    terminal.navigation++;
    const canSelect = captureTerminalNavigation(workspace);
    const canPublish = () => canSelect() && !dialogs.some((dialog) => dialog.open) && byId("agent-board").hidden;
    pendingCargo.add(key);
    syncCargoPending();
    try {
      const pane = await actionRpc("terminal.spawn", {
        workspace_id: workspace, role: "runner", command: ["cargo", command], shell: null, env: {}, ...terminalSize(),
      }, "PaneSpawned");
      if (workspace === workspaceId) await refreshWorkspace(true);
      if (canPublish()) {
        if (paneSummary(pane.id)) setPane(pane.id);
        announce(label + " started.");
      }
    } catch (error) {
      if (canPublish()) announce(error.message, true);
    } finally {
      pendingCargo.delete(key);
      syncCargoPending();
    }
  }

  return { renderCargoShortcuts, renderPinnedWidgets, renderPaneSummary, renderWidgetStripItem, invokeWidget, bindActionWorkspace, syncWidgetActionProgress };
}
