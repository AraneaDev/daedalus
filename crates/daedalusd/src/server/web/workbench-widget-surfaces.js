import { stringifyWorkbenchJson } from "./workbench-json.js";
import { syncFooter } from "./workbench-pane-footer.js";
import { safeTerminalLink } from "./workbench-terminal-links.js";
import { button, byId, element } from "./workbench-ui.js";
import {
  announce, captureTerminalNavigation, dialogs, paneSummary, refreshWorkspace, session, setDialogOrigin, setPane,
  showDialog, swapDialog, terminalSize,
} from "./workbench.js";

const widgetLevels = { info: "Status", ok: "OK", warn: "Warning", error: "Error" };
function widgetStatusText(result) {
  return (widgetLevels[result.level] ?? "Status") + " · " + result.label;
}

export function renderWidgetResult(result, presentation = "light_and_text", { showDetails = true } = {}) {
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

export function renderWidgetDetails(entries) {
  const details = element("details");
  details.append(element("summary", "Details"));
  const list = element("dl");
  for (const [label, value] of entries) list.append(element("dt", label), element("dd", value));
  details.append(list);
  return details;
}

export function renderWidgetStatus(label, level, presentation = "light_and_text") {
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

/** Width a composed widget needs for its sized cells, with or without forced-colors ink. */
function composedWidth(cells, inset, gap, withForcedColors) {
  return cells.reduce((width, cell) => {
    const minimum = parseFloat(cell.style.getPropertyValue("--widget-cell-min"));
    const ink = (withForcedColors && cell.style.getPropertyValue("--widget-cell-forced-ink-width"))
      || cell.style.getPropertyValue("--widget-cell-ink-width");
    return width + gap + Math.max(minimum, parseFloat(ink) + 2 * inset);
  }, gap);
}

export function createWidgetSurfaces({
  actionRpc, currentDefinition, stableList, refreshWorkspaceSurface, settingsStatus,
  currentWidgetSettingsView, captureWidgetSettingsNavigation, openWidgetSettings,
  cachedSettingsState,
}) {
  const pinned = byId("pinned-widgets");
  const footer = byId("workbench-footer");
  const outputDialog = byId("widget-result-dialog");
  const outputStatus = byId("widget-action-status");
  const outputBody = byId("widget-action-result");
  const settingsContent = byId("settings-content");
  const settingsOutput = byId("widget-settings-action-output");
  const settingsResultStatus = byId("widget-settings-output-status");
  const settingsResultBody = byId("widget-settings-output-body");
  const pendingActions = new Map();
  let pinnedOutputOrigin;
  let settingsOutputOwner;
  const progressMessage = "Running widget action…";
  const touchControls = matchMedia("(max-width: 780px), (pointer: coarse)");
  const detailButtonWidth = 26;
  const forcedColors = matchMedia("(forced-colors: active)");
  const more = button("More widgets", () => openPinnedWidgetSettings(null, more), null, "board");
  more.classList.add("widget-strip-more");
  more.setAttribute("aria-haspopup", "dialog");
  more.hidden = true;
  const observer = new ResizeObserver(layoutPinnedWidgets);
  observer.observe(pinned);
  const notices = byId("workbench-notices");
  new ResizeObserver(syncFooterHeight).observe(footer);
  touchControls.addEventListener("change", layoutPinnedWidgets);
  forcedColors.addEventListener("change", layoutPinnedWidgets);
  document.addEventListener("workbench:workspace", syncWidgetActionProgress);
  document.addEventListener("workbench:pane", syncWidgetActionProgress);
  byId("settings").addEventListener("close", syncWidgetActionProgress);
  outputDialog.addEventListener("close", () => {
    if (outputDialog.open || !pinnedOutputOrigin) return;
    revealPinnedControl(document.activeElement);
    pinnedOutputOrigin = null;
  });

  function revealPinnedControl(control) {
    if (!pinned.contains(control) || pinned.scrollHeight <= pinned.clientHeight) return;
    const top = pinned.getBoundingClientRect().top + pinned.clientTop;
    const bottom = top + pinned.clientHeight;
    const rect = control.getBoundingClientRect();
    if (rect.top < top) pinned.scrollTop += rect.top - top;
    else if (rect.bottom > bottom) pinned.scrollTop += rect.bottom - bottom;
  }

  function showActionPending(control) {
    if (pendingActions.has(control.dataset.widgetActionWorkspace)) control.setAttribute("aria-disabled", "true");
    else control.removeAttribute("aria-disabled");
  }

  function bindActionWorkspace(control, workspace) {
    control.dataset.widgetActionWorkspace = workspace;
    showActionPending(control);
    return control;
  }

  function clearSettingsActionOutput() {
    settingsOutputOwner = null;
    settingsOutput.hidden = true;
    settingsResultStatus.replaceChildren();
    settingsResultBody.replaceChildren();
  }

  function syncFooterHeight() {
    notices.style.setProperty("--workbench-footer-height", footer.offsetHeight + "px");
  }

  function syncWidgetActionProgress() {
    if (settingsOutputOwner && !settingsOutputOwner()) clearSettingsActionOutput();
    const active = pendingActions.get(session.workspaceId);
    const running = Boolean(active?.isCurrent());
    for (const [id, visible] of [
      ["widget-action-progress", running && !active.view],
      ["widget-settings-action-progress", running && active.view],
    ]) {
      const notice = byId(id);
      const message = visible ? progressMessage : "";
      if (notice.textContent === message) continue;
      if (visible && !active.view) syncFooterHeight();
      notice.textContent = message;
    }
    for (const control of document.querySelectorAll("button[data-widget-action-workspace]")) showActionPending(control);
  }

  function pinnedCards() {
    return [...pinned.querySelectorAll(":scope > article")];
  }

  function resolvePinnedAction(origin) {
    if (!origin || origin.workspace !== session.workspaceId || origin.generation !== session.workspaceGeneration || pinned.hidden) return null;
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
    const fallback = terminal.getClientRects().length && session.paneId ? terminal : byId("toggle-workspaces");
    setDialogOrigin(outputDialog, resolvePinnedAction(pinnedOutputOrigin) ?? fallback);
  }

  function openPinnedWidgetSettings(widgetId, origin) {
    const workspace = session.workspaceId;
    const generation = session.workspaceGeneration;
    const focusGroup = origin.closest("[data-focus-group]")?.dataset.focusGroup;
    const settings = byId("settings");
    settings.addEventListener("close", () => {
      const focused = document.activeElement;
      if (workspace !== session.workspaceId || generation !== session.workspaceGeneration ||
          (focused !== document.body && focused !== origin && !settings.contains(focused)) ||
          dialogs.some((dialog) => dialog.open)) return;
      const terminal = byId("terminal-capture");
      let target = terminal.getClientRects().length && session.paneId ? terminal : byId("toggle-workspaces");
      if (pinned.getClientRects().length) {
        const card = pinnedCards().find((candidate) => candidate.dataset.focusGroup === focusGroup);
        if (card && !card.hidden) {
          target = card.querySelector(".widget-strip-detail:not([hidden])") ?? target;
        } else if (!more.hidden) {
          target = more;
        }
      }
      target.focus({ preventScroll: true });
      revealPinnedControl(target);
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
    }
    let visible = cards.length;
    if (cards.length) {
      const style = getComputedStyle(pinned);
      const gap = parseFloat(style.columnGap);
      const room = pinned.clientWidth - parseFloat(style.paddingInlineStart) - parseFloat(style.paddingInlineEnd);
      const minimum = Math.min(110, room);
      const capacity = Math.max(1, Math.floor((room + gap) / (minimum + gap)));
      const overflow = capacity < cards.length;
      visible = overflow ? capacity - 1 : cards.length;
      const touchReserve = touchControls.matches
        ? Math.max(0, parseFloat(style.getPropertyValue("--control-touch-height")) - detailButtonWidth) : 0;
      const slots = cards.slice(0, visible).map((card) => {
        const composed = Number(forcedColors.matches ? card.dataset.forcedComposedWidth : card.dataset.composedWidth);
        return {
          card, width: minimum, preferred: Number(card.dataset.preferredWidth) || 0,
          full: composed ? composed + touchReserve : 0,
        };
      });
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
      const details = focusedCard.querySelector(".widget-strip-detail:not([hidden])");
      (details ?? focusedCard.querySelector("button:not([hidden])"))?.focus({ preventScroll: true });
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
    syncFooter();
    stableList(pinned, signature, () => [...widgets.map((widget) => {
      const canUse = () => workspace === session.workspaceId && cachedSettingsState(workspace)?.revision === state.revision;
      const card = renderWidgetStripItem(widget.name, currentDefinition(state.document, widget), results.get(widget.id),
        (id, origin) => { if (canUse()) void invokeWidget(widget.id, state.revision, id, workspace, { trigger: origin }); },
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
    applyWidgetAppearance(card, display);

    const elements = display.elements ?? [];
    const actions = definition?.actions ?? [];
    const primary = actions.find(({ id }) => id === display.primary_action);
    const presentation = display.appearance?.status ?? "light_and_text";
    const item = { name, display, actions, primary, presentation, result, invoke, openDetails };
    if (!elements.length) return renderStandaloneWidget(card, item);

    renderComposedElements(card, elements, item);
    if (openDetails && elements.length) appendCompactShortcut(card, item);
    return card;
  }

  function applyWidgetAppearance(card, display) {
    const appearance = display.appearance ?? {};
    card.className = "widget-strip-item";
    card.dataset.style = display.style ?? "badge";
    card.dataset.surface = appearance.surface ?? "automatic";
    card.dataset.density = appearance.density ?? "standard";
    if (/^#[0-9a-f]{6}$/i.test(appearance.accent ?? "")) {
      card.style.setProperty("--widget-accent", appearance.accent);
    }
    if (appearance.width) {
      card.style.setProperty("--widget-width", appearance.width + "px");
      card.dataset.preferredWidth = String(appearance.width);
    }
  }

  function renderStandaloneWidget(card, { name, display, primary, presentation, result, invoke, openDetails }) {
    const chip = primary ? createWidgetAction(primary, invoke, null)
      : openDetails ? widgetStripDetails(name, openDetails) : element("h3");
    const label = primary?.label ?? name;
    if (chip.matches("button")) chip.setAttribute("aria-label", name === label ? name : name + " · " + label);
    fillWidgetChip(chip, { name, label, icon: display.icon, result, presentation });
    card.dataset.layout = "standalone";
    card.append(chip);
    if (result?.details?.length && (primary || !openDetails)) {
      const details = openDetails ? widgetStripDetails(name, openDetails, true) : renderWidgetDetails(result.details);
      details.classList.add("widget-chip-details");
      card.append(details);
    }
    return card;
  }

  function renderComposedElements(card, elements, { name, display, actions, primary, presentation, result, invoke, openDetails }) {
    card.dataset.layout = "composed";
    const customTitle = elements.find(({ kind, text }) => kind === "label" && text === name);
    const actionIsTitle = !customTitle && ["button", "led"].includes(display.style) && primary?.label === name;
    const title = element("h3", name);
    title.className = customTitle || actionIsTitle ? "sr-only" : "widget-strip-label";
    card.append(title);
    if (display.icon && !customTitle && !actionIsTitle) prependWidgetIcon(title.firstElementChild ?? title, display.icon);
    if (elements.length && !title.classList.contains("sr-only")) sizeWidgetCell(title, title.textContent, 24);

    let statusShown = !elements.some(({ kind }) => kind === "status");
    if (statusShown) {
      const status = renderWidgetResult(result, presentation, { showDetails: !openDetails });
      if (openDetails) sizeWidgetStatusCell(status, presentation);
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
          const status = renderWidgetResult(result, presentation, { showDetails: !openDetails && !statusShown });
          sizeWidgetStatusCell(status, presentation);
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
  }

  function appendCompactShortcut(card, { name, display, presentation, result, openDetails }) {
    const details = widgetStripDetails(name, openDetails, true);
    sizeWidgetCell(details, "", detailButtonWidth);
    card.append(details);
    const inset = { compact: 4, spacious: 9 }[card.dataset.density] ?? 6;
    const gap = { compact: 2, spacious: 5 }[card.dataset.density] ?? 3;
    const cells = [...card.children].filter((child) => child.classList.contains("widget-strip-cell"));
    card.dataset.composedWidth = String(composedWidth(cells, inset, gap, false));
    card.dataset.forcedComposedWidth = String(composedWidth(cells, inset, gap, true));
    const shortcut = widgetStripDetails(name, openDetails);
    fillWidgetChip(shortcut, {
      name, icon: display.icon, result, presentation,
    });
    shortcut.classList.add("widget-strip-compact");
    shortcut.hidden = true;
    card.append(shortcut);
  }

  function fillWidgetChip(chip, { name, label = name, icon, result, presentation }) {
    chip.replaceChildren();
    chip.classList.add("widget-strip-chip");
    const title = element("span", label);
    title.className = "widget-strip-label";
    if (icon) prependWidgetIcon(title, icon);
    chip.append(title);
    chip.title = chip.getAttribute("aria-label") ?? label;
    const repeatsLabel = result?.level === "info" && result.label === name && !result.details?.length;
    if (!presentation || (repeatsLabel && presentation !== "light")) return;
    const statusText = result ? widgetStatusText(result) : "Widget status unavailable.";
    const status = renderWidgetStatus(statusText, result?.level ?? "info", result ? presentation : "text");
    const light = status.querySelector(".widget-indicator");
    if (light) {
      chip.dataset.level = result.level;
      chip.prepend(light);
    }
    if (result && presentation !== "light" && ["warn", "error"].includes(result.level)) {
      const severity = element("span", widgetLevels[result.level]);
      severity.className = "widget-status-severity";
      const detail = element("span", " · " + result.label);
      detail.className = "widget-status-detail";
      status.replaceChildren(severity, detail);
      status.classList.add("widget-status-priority");
    }
    if (!result) status.classList.add("sr-only");
    status.id = "widget-chip-status-" + crypto.randomUUID();
    if (chip.matches("button")) chip.setAttribute("aria-describedby", status.id);
    chip.title += " · " + statusText;
    chip.append(status);
  }

  function widgetStripDetails(name, openDetails, iconOnly = false) {
    const control = button("Details", (event) => openDetails(event.currentTarget));
    control.className = "widget-strip-detail";
    const label = "Details for " + name;
    control.setAttribute("aria-label", label);
    if (iconOnly) {
      control.classList.add("widget-strip-detail-icon");
      control.title = label;
    }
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

  function sizeWidgetStatusCell(node, presentation) {
    const statusAllowance = "0".repeat(18);
    sizeWidgetCell(node, presentation === "light" ? "" : statusAllowance, 24);
    if (presentation === "light") {
      node.style.setProperty("--widget-cell-forced-ink-width", statusAllowance.length * 9 + "px");
    }
  }

  function prependWidgetIcon(label, icon) {
    const node = element("span", icon + " ");
    node.className = "widget-strip-icon";
    node.setAttribute("aria-hidden", "true");
    label.prepend(node);
  }

  function widgetMetricReading(entry, value) {
    const label = entry.label ?? entry.field;
    const isProgress = entry.kind === "progress";
    const maximum = Number(entry.max);
    const validMaximum = Number.isFinite(maximum) && maximum > 0;
    const progressText = isProgress ? String(value ?? "").trim() : "";
    // Number() alone also accepts blank strings and non-decimal prefixes.
    const progressValue = /^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?$/.test(progressText)
      ? Number(progressText) : NaN;
    const showProgress = Number.isFinite(progressValue) && validMaximum;
    const text = isProgress ? (showProgress ? progressText + "/" + entry.max : null) : value;
    return { label, text, isProgress, maximum, validMaximum, progressValue, showProgress };
  }

  function reportMetrics(elements, result) {
    return elements.filter(({ kind }) => kind === "counter" || kind === "progress").map((entry) => {
      const reading = widgetMetricReading(entry, result?.element_values?.[entry.source]?.[entry.field]);
      return [reading.label, reading.text ?? "Unavailable"];
    });
  }

  function renderWidgetMetric(entry, value) {
    const { label, text: valueText, isProgress, maximum, validMaximum, progressValue, showProgress } =
      widgetMetricReading(entry, value);
    const metric = element("div");
    metric.className = "widget-strip-metric";
    const unavailable = valueText == null;
    const text = element("p", label + ": ");
    const reading = element("span", valueText ?? "—");
    reading.className = "widget-strip-value";
    text.append(reading);
    if (unavailable) {
      reading.setAttribute("aria-hidden", "true");
      const description = element("span", "Unavailable");
      description.className = "sr-only";
      text.append(description);
    }
    metric.append(text);
    if (isProgress) {
      sizeWidgetCell(metric, label + ": " + entry.max + "/" + entry.max, 66);
      metric.classList.add("widget-strip-progress");
      const progress = element("progress");
      progress.max = validMaximum ? maximum : 1;
      progress.value = showProgress ? Math.max(0, Math.min(maximum, progressValue)) : 0;
      if (showProgress) progress.setAttribute("aria-label", label);
      else progress.setAttribute("aria-hidden", "true");
      metric.append(progress);
    } else {
      sizeWidgetCell(metric, label + ": 00000", 24);
      metric.classList.add("widget-strip-counter");
    }
    return metric;
  }

  function renderWidgetActionDetails(result) {
    const output = document.createDocumentFragment();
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

  // Builds the request now, so a runner launch reads the terminal size before
  // the progress notice can change the footer height.
  function callWidgetRpc(direct, fields) {
    const method = direct ? "widget.invoke" : "widget.activate";
    const payload = direct ? fields : { ...fields, ...terminalSize() };
    return () => actionRpc(method, payload, "WidgetAction");
  }

  // Shows a widget action's output; returns the element to scroll into view, if any.
  function showWidgetResult(result, { view, stillEditing, settingsViewport, notice, noticeKey, origin }) {
    const settings = byId("settings");
    if (result.Output && view) {
      const output = result.Output;
      const stayedAtAction = document.activeElement === settingsViewport.focus &&
        settings.scrollTop === settingsViewport.dialogTop && settingsContent.scrollTop === settingsViewport.contentTop;
      settingsOutputOwner = stillEditing;
      settingsResultStatus.replaceChildren(renderWidgetStatus(widgetStatusText(output), output.level));
      settingsResultBody.replaceChildren(renderWidgetActionDetails(output));
      settingsOutput.hidden = !output.details?.length;
      if (stayedAtAction) return settingsOutput.hidden ? settingsResultStatus : byId("widget-settings-output-heading");
      return undefined;
    }
    if (result.Output && !result.Output.details?.length) {
      const output = result.Output;
      announce(widgetStatusText(output), output.level === "error", output.level);
      if (output.level === "error") notice.dataset.widgetActionError = noticeKey();
      return undefined;
    }
    if (result.OpenUrl) {
      const href = safeTerminalLink(result.OpenUrl);
      if (!href) throw new Error("Open a supported HTTP or HTTPS address.");
      const link = element("a", "Open " + href);
      link.href = href;
      link.target = "_blank";
      link.rel = "noopener noreferrer";
      outputBody.replaceChildren(link);
      outputStatus.replaceChildren();
      outputStatus.hidden = true;
    } else if (result.Output) {
      const output = result.Output;
      outputStatus.replaceChildren(renderWidgetResult(output, "light_and_text", { showDetails: false }));
      outputStatus.hidden = false;
      outputStatus.scrollTop = 0;
      outputBody.replaceChildren(renderWidgetActionDetails(output));
    } else throw new Error("The widget did not return output.");
    outputBody.scrollTop = 0;
    if (view) swapDialog("settings", "widget-result-dialog");
    else {
      pinnedOutputOrigin = origin;
      showDialog("widget-result-dialog", resolvePinnedAction(origin) ?? document.activeElement);
      updatePinnedOutputOrigin();
    }
    return undefined;
  }

  async function invokeWidget(widgetId, revision, action, workspace, { direct = false, trigger = null } = {}) {
    const settings = byId("settings");
    const view = currentWidgetSettingsView();
    const stillNavigating = captureTerminalNavigation(workspace);
    const stillEditing = view && captureWidgetSettingsNavigation(widgetId);
    const isCurrent = () => stillNavigating() && currentWidgetSettingsView() === view &&
      (view ? stillEditing() : byId("agent-board").hidden) &&
      dialogs.every((dialog) => !dialog.open || (dialog === settings && view));
    if (!isCurrent() || pendingActions.has(workspace)) return;
    const origin = trigger && {
      workspace, generation: session.workspaceGeneration,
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
    const callRpc = callWidgetRpc(direct, fields);
    pendingActions.set(workspace, { view, isCurrent });
    syncWidgetActionProgress();
    const settingsViewport = view && {
      focus: document.activeElement, dialogTop: settings.scrollTop, contentTop: settingsContent.scrollTop,
    };
    let revealOutput;
    try {
      const result = await callRpc();
      const pane = result.Pane ?? result.RunnerStarted?.id;
      if (pane) {
        if (workspace === session.workspaceId) await refreshWorkspace(true);
        if (isCurrent() && paneSummary(pane)) {
          if (view) settings.close();
          setPane(pane);
        }
        return;
      }
      if (!isCurrent()) return;
      revealOutput = showWidgetResult(result, { view, stillEditing, settingsViewport, notice, noticeKey, origin });
    } catch (error) {
      if (isCurrent()) {
        if (view) settingsStatus(error.message);
        else announce(error.message, true, "error");
        notice.dataset.widgetActionError = noticeKey();
      }
      if (session.workspaceId === workspace) void refreshWorkspaceSurface(workspace, true);
    } finally {
      pendingActions.delete(workspace);
      syncWidgetActionProgress();
      // Clear the running message before scrolling to its replacement.
      revealOutput?.scrollIntoView({ block: "nearest", inline: "nearest" });
    }
  }

  return {
    renderPinnedWidgets, renderWidgetStripItem, reportMetrics,
    invokeWidget, bindActionWorkspace, clearSettingsActionOutput, syncWidgetActionProgress,
  };
}
