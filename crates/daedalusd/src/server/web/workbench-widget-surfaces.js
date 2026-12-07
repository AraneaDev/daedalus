import { stringifyWorkbenchJson } from "./workbench-json.js";
import { syncFooter } from "./workbench-pane-footer.js";
import { safeTerminalLink } from "./workbench-terminal-links.js";
import { button, byId, element } from "./workbench-ui.js";
import {
  detailButtonWidth, renderWidgetActionDetails, renderWidgetResult, renderWidgetStatus, renderWidgetStripItem,
  widgetStatusText,
} from "./workbench-widget-cards.js";
import {
  announce, captureTerminalNavigation, dialogs, paneSummary, refreshWorkspace, session, setDialogOrigin, setPane,
  showDialog, swapDialog, terminalSize,
} from "./workbench.js";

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
    renderPinnedWidgets, invokeWidget, bindActionWorkspace, clearSettingsActionOutput, syncWidgetActionProgress,
  };
}
