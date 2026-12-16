import { displayLabel } from "./workbench-labels.js";
import { imageTabId } from "./workbench-image-preview.js";
import { button, byId, element } from "./workbench-ui.js";

const terminalProcessDescriptions = { starting: "Starting", idle: "Idle", busy: "Busy" };

// The tab strip selects through the injected action, so rendering never names setPane.
// Closing a terminal and reading the image preview go through callbacks for the same reason.
export function createTerminalTabs({
  session, markCurrent, labeledPanes, terminalExitLabel, imagePreview, askCloseTerminal, current, select,
  workspaceRail, railToggle,
}) {
  const agentTabAttention = new Map();
  let agentTabEpoch = null;

  function observeAgentTabs(workspaces, epoch) {
    if (epoch && agentTabEpoch !== epoch) {
      agentTabEpoch = epoch;
      agentTabAttention.clear();
    }
    const live = new Set();
    for (const workspace of workspaces) {
      for (const pane of workspace?.panes ?? []) {
        if (pane.role !== "agent") continue;
        live.add(pane.id);
        const sequence = pane.tab_activity?.attention_seq ?? 0;
        if (!Number.isSafeInteger(sequence) || sequence < 0) continue;
        const previous = agentTabAttention.get(pane.id);
        if (!previous) agentTabAttention.set(pane.id, { sequence, unread: false });
        else if (sequence > previous.sequence) {
          previous.sequence = sequence;
          previous.unread = true;
        }
      }
    }
    for (const id of agentTabAttention.keys()) {
      if (!live.has(id)) agentTabAttention.delete(id);
    }
  }

  function terminalIsVisible() {
    return !document.hidden && document.hasFocus() && !byId("terminals-view").hidden
      && !document.querySelector("dialog[open], #image-peek:not([hidden])");
  }

  function refreshVisitedAgentTab() {
    if (agentTabAttention.get(session.paneId)?.unread && terminalIsVisible()) {
      renderTerminalTabs(session.activeWorkspace);
    }
  }

  function agentTabMark(pane, status) {
    if (pane.role !== "agent") return null;
    if (agentTabAttention.get(pane.id)?.unread) return "●";
    if (status === "exited") return null;
    return pane.tab_activity ? pane.tab_activity.working_frame
      : pane.agent_state === "thinking" ? "•" : null;
  }

  function createTabGroup(id) {
    const group = element("span");
    group.className = "terminal-tab";
    const node = button("", () => select(id));
    node.className = "terminal-tab-select";
    node.dataset.id = id;
    node.dataset.testid = "terminal-" + id;
    const name = element("span");
    name.className = "terminal-tab-name";
    const state = element("span");
    state.className = "terminal-tab-status";
    const attention = element("span");
    attention.className = "terminal-tab-attention";
    attention.setAttribute("aria-hidden", "true");
    node.append(attention, state, name);
    const close = id === imageTabId ? button("", () => imagePreview().closeImagePeek())
      : button("", () => askCloseTerminal(id, undefined, name.textContent, close), "terminal.close");
    if (id === imageTabId) {
      group.classList.add("image-preview-tab");
      node.classList.add("dialog-icon");
      node.dataset.icon = "image";
      node.setAttribute("aria-controls", "image-peek");
      close.id = "close-image-peek";
    }
    close.className = "terminal-tab-close";
    close.hidden = true;
    group.append(node, close);
    return group;
  }

  function updateTabGroup(group, { id, label, exited, detail, role, failed, status, mark }) {
    const [node, close] = group.children;
    const [attention, state, name] = node.children;
    if (name.textContent !== label) name.textContent = label;
    const statusText = exited ? exited + " · " : "";
    if (state.textContent !== statusText) state.textContent = statusText;
    state.hidden = !statusText;
    node.title = [label, detail].filter(Boolean).join(" · ");
    node.dataset.role = role;
    if (role !== "agent" && role !== "image") node.dataset.status = status;
    else delete node.dataset.status;
    attention.hidden = role !== "agent";
    if (mark) {
      attention.dataset.glyph = mark;
      attention.dataset.state = mark === "●" ? "unread" : "working";
    } else {
      delete attention.dataset.glyph;
      delete attention.dataset.state;
    }
    const description = mark ? (mark === "●" ? "Unread notification" : "Working")
      : role !== "agent" && Object.hasOwn(terminalProcessDescriptions, status)
        ? terminalProcessDescriptions[status] : null;
    if (description) node.setAttribute("aria-description", description);
    else node.removeAttribute("aria-description");
    if (failed) node.dataset.exit = "failed";
    else delete node.dataset.exit;
    close.title = id === imageTabId ? "Close image preview" : "Close " + statusText + label + " terminal";
    close.setAttribute("aria-label", close.title);
  }

  // Focus that sat in the strip before a re-render returns to the same tab, or the nearest control.
  function restoreTabFocus(parent, focused, active) {
    if (!focused || document.activeElement === focused) return;
    if (focused.matches(".terminal-tab-close")) terminalTabCloseFocus(focused)?.focus({ preventScroll: true });
    else {
      const targets = [...parent.querySelectorAll(".terminal-tab-select")];
      const target = targets.find((tab) => tab.dataset.id === focused.dataset.id) ??
        targets.find((tab) => tab.dataset.id === active);
      (target || (workspaceRail.hidden ? railToggle : byId("add-terminal"))).focus({ preventScroll: true });
    }
  }

  function renderNavigation(id, entries, active) {
    const parent = byId(id);
    const signature = JSON.stringify(entries);
    if (parent.dataset.signature === signature) {
      markTerminalTab(active);
      return;
    }
    const geometry = JSON.stringify(entries.map(({ id, label, exited }) => [id, label, exited]));
    const tabsReflowed = parent.dataset.geometry !== geometry;
    parent.dataset.geometry = geometry;
    const focused = parent.contains(document.activeElement) ? document.activeElement : null;
    const existing = new Map([...parent.children].map((group) => [group.firstElementChild.dataset.id, group]));
    entries.forEach((entry, index) => {
      const group = existing.get(entry.id) ?? createTabGroup(entry.id);
      updateTabGroup(group, entry);
      if (parent.children[index] !== group) parent.insertBefore(group, parent.children[index] ?? null);
      existing.delete(entry.id);
    });
    for (const group of existing.values()) group.remove();
    parent.dataset.signature = signature;
    markTerminalTab(active, tabsReflowed);
    restoreTabFocus(parent, focused, active);
  }

  function terminalTabCloseFocus(origin) {
    return [
      origin,
      origin.closest(".terminal-tab")?.querySelector(".terminal-tab-select"),
      byId("terminals").querySelector('[aria-current="true"]'),
      byId("workspace-actions"),
      railToggle,
    ].find((candidate) => candidate?.isConnected && candidate.getClientRects().length && !candidate.disabled);
  }

  function markTerminalTab(active, layoutChanged = false) {
    const strip = byId("terminals");
    if (!layoutChanged && strip.querySelector('[aria-current="true"]')?.dataset.id === active) return;
    const focused = strip.contains(document.activeElement) ? document.activeElement : null;
    markCurrent(strip, active);
    for (const group of strip.children) {
      const [tab, close] = group.children;
      close.hidden = tab.dataset.id !== imageTabId && tab.dataset.id !== active;
    }
    if (focused?.matches(".terminal-tab-close") && focused.hidden) {
      terminalTabCloseFocus(focused)?.focus({ preventScroll: true });
    }
    revealTerminalTab();
  }

  function revealTerminalTab() {
    const strip = byId("terminals");
    const tab = strip.querySelector('[aria-current="true"]')?.closest(".terminal-tab");
    if (!tab || !strip.clientWidth) return;
    const bounds = strip.getBoundingClientRect();
    const target = tab.getBoundingClientRect();
    if (target.left < bounds.left) strip.scrollLeft += target.left - bounds.left;
    else if (target.right > bounds.right) strip.scrollLeft += target.right - bounds.right;
  }
  new ResizeObserver(revealTerminalTab).observe(byId("terminals"));

  document.addEventListener("workbench:labels", () => renderTerminalTabs(session.activeWorkspace));

  function renderTerminalTabs(workspace) {
    const selected = agentTabAttention.get(session.paneId);
    if (selected?.unread && terminalIsVisible()) selected.unread = false;
    let focusedName;
    const entries = labeledPanes(workspace?.panes ?? []).map(([pane, name]) => {
      if (pane.id === session.paneId) focusedName = name;
      const status = typeof pane.status === "string" ? pane.status : "exited";
      const exitCode = pane.status?.exited?.code;
      const failed = status === "exited" && exitCode != null && exitCode !== 0;
      const exited = terminalExitLabel(pane);
      const detail = [pane.launch_preset, exited || status].filter(Boolean).join(" · ");
      return { id: pane.id, label: displayLabel("tab", workspace, pane, name) ?? name, exited, detail, role: pane.role, failed, status, mark: agentTabMark(pane, status) };
    });
    const focused = workspace?.panes?.find(({ id }) => id === session.paneId);
    const title = displayLabel("title", workspace, focused, focusedName) ?? "Daedalus Workbench";
    if (document.title !== title) document.title = title;
    const caption = byId("pane-caption");
    const text = focused && displayLabel("pane", workspace, focused, focusedName);
    caption.hidden = !text;
    if (caption.textContent !== (text ?? "")) caption.textContent = text ?? "";
    const imageTab = imagePreview().tab();
    if (imageTab && imageTab.workspace === workspace?.id) {
      entries.push({ id: imageTabId, label: imageTab.name, exited: "", detail: imageTab.path, role: "image" });
    }
    renderNavigation("terminals", entries, current());
  }

  return { observeAgentTabs, refreshVisitedAgentTab, renderTerminalTabs, revealTerminalTab, terminalTabCloseFocus };
}
