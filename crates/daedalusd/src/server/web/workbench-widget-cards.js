import { button, element } from "./workbench-ui.js";

// Widget cards and status lines, shared by the pinned strip, the widget editor and settings.

export const detailButtonWidth = 26;

const widgetLevels = { info: "Status", ok: "OK", warn: "Warning", error: "Error" };
export function widgetStatusText(result) {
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

export function renderWidgetStripItem(name, definition, result, invoke, openDetails) {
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

export function reportMetrics(elements, result) {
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

export function renderWidgetActionDetails(result) {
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
