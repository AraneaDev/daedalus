import { workspaceTitle } from "./workbench-terminal-titles.js";
import { displayLabel } from "./workbench-labels.js";
import { button, byId, element, on, reorderControls, storageGet, storageSet } from "./workbench-ui.js";
import {
  statusScopePrefix, workspaceCheckLabel, workspaceChecks, workspaceGroups, workspacePublisherTag, workspaceRowModel, workspaceStatusLevels,
  workspaceToolRows,
} from "./workbench-workspace-rail-model.js";

function updateWorkspaceDocker(row, containers = []) {
  const total = containers.length;
  const up = containers.filter(({ state, health }) =>
    state.toLowerCase() === "running" && health !== "unhealthy").length;
  const label = total ? `${up}/${total} up${up === total ? "" : " !"}` : "";
  const badge = row.querySelector(".workspace-docker-badge");
  if (badge.textContent === label) return;
  badge.textContent = label;
  badge.hidden = !total;
  badge.dataset.tone = up === total ? "success" : "danger";
  row.querySelector(".workspace-docker-description").textContent =
    total ? `Docker: ${up} of ${total} containers up` : "";
}

function updateWorkspacePublishers(row, workspace, isActive) {
  const statuses = workspace.external_statuses ?? [];
  const reports = statuses.slice(-2).map((status) => [status.source, statusScopePrefix(status) + status.label, status.level]);
  const latestDetail = statuses.findLast(({ detail }) => detail?.trim());
  const detail = latestDetail && [latestDetail.source, statusScopePrefix(latestDetail) + latestDetail.detail.trim()];
  const signature = JSON.stringify([reports, detail, Boolean(detail && isActive)]);
  if (row.dataset.publisherSignature === signature) return false;
  row.dataset.publisherSignature = signature;
  const badges = row.querySelector(".workspace-publisher-badges");
  const preview = row.querySelector(".workspace-publisher-detail");
  const description = row.querySelector(".workspace-publisher-description");
  badges.hidden = !reports.length;
  const descriptions = [];
  badges.replaceChildren(...reports.map(([source, label, level]) => {
    const text = [source, workspaceStatusLevels[level] ?? level, label].filter(Boolean).join(" · ");
    const badge = element("span", workspacePublisherTag(source) + " " + label);
    badge.className = "workspace-publisher-badge";
    badge.dataset.tone = level;
    badge.title = text;
    descriptions.push(text);
    return badge;
  }));
  preview.hidden = !detail;
  preview.textContent = detail && isActive ? workspacePublisherTag(detail[0]) + " " + detail[1] : "";
  if (detail && isActive) descriptions.push(detail.join(" · "));
  description.textContent = descriptions.join(" · ");
  return true;
}

function updateWorkspaceChecks(list, workspace) {
  const rows = workspaceToolRows(workspace).map((text) => [text]);
  for (const [title, checks] of workspaceChecks(workspace)) {
    rows.push([title, "heading"]);
    for (const [key, status] of checks) rows.push([workspaceCheckLabel(key, status), status?.level]);
  }
  const signature = JSON.stringify(rows);
  if (list.dataset.signature === signature) return false;
  list.dataset.signature = signature;
  list.hidden = !rows.length;
  list.replaceChildren(...rows.map(([text, tone]) => {
    const row = element("li", text);
    if (tone) row.dataset.tone = tone;
    return row;
  }));
  return true;
}

function workspaceChecksList({ id, label }) {
  const list = element("ul");
  list.className = "workspace-checks";
  list.dataset.workspaceChecks = id;
  list.setAttribute("role", "list");
  list.setAttribute("aria-label", "Status details for " + label);
  list.hidden = true;
  return list;
}

// The rail renders rows and owns its toggle. Choosing, closing and inspecting a workspace
// go through the callbacks, so the rail never names the workbench controller.
export function createWorkspaceRail({
  dialogs, dialogOrigin, setDialogOrigin, markCurrent, onChoose, onInspectFailure, onClose, closingWorkspace, updateCloseReview,
}) {
  let sidebarWorkspaces = new Map();
  let activeId;
  const orderKey = (repository) => "daedalus.browser.workspace-order." + repository;
  function ordered(group) {
    const repo = group[0].project?.repository;
    if (!repo) return group;
    let order;
    try { order = JSON.parse(storageGet(sessionStorage, orderKey(repo))); } catch { return group; }
    if (!Array.isArray(order)) return group;
    const rank = new Map(order.map((id, i) => [id, i]));
    const index = (item) => rank.get(item.id) ?? order.length;
    return [...group].sort((a, b) => index(a) - index(b));
  }
  reorderControls(byId("workspaces"), {
    vertical: true,
    group: (id) => {
      const repo = sidebarWorkspaces.get(id)?.project?.repository;
      if (!repo) return null;
      const group = [...sidebarWorkspaces.values()].filter((item) => item.project?.repository === repo);
      return { base: repo, ids: ordered(group).map((item) => item.id) };
    },
    move: ({ base }, ids) => {
      storageSet(sessionStorage, orderKey(base), JSON.stringify(ids));
      renderWorkspaces([...sidebarWorkspaces.values()], activeId);
    },
  });
  function renderWorkspaceRow(model) {
    const { id, name, label, location, branch, state, tone, failed, passed } = model;
    const row = element("div");
    row.className = "workspace-row";
    row.dataset.workspaceRow = id;
    const open = button("", () => onChoose(id));
    open.className = "workspace-row-open";
    open.dataset.id = id;
    if (sidebarWorkspaces.get(id)?.project?.repository) {
      open.draggable = true;
      open.title = "Alt+Shift+↑/↓ to reorder in this repository";
      open.setAttribute("aria-keyshortcuts", "Alt+Shift+ArrowUp Alt+Shift+ArrowDown");
    }
    open.dataset.testid = "workspace-" + id;
    open.setAttribute("aria-label", label);
    const title = element("span");
    title.className = "workspace-row-name rail-icon";
    title.dataset.icon = "folder";
    title.title = label;
    title.append(element("span", model.custom ?? name));
    const branchLine = element("span");
    branchLine.className = branch.name ? "workspace-row-branch rail-icon" : "workspace-row-branch";
    branchLine.dataset.icon = "branch";
    branchLine.title = [branch.name, branch.suffix].filter(Boolean).join(" ");
    branchLine.id = "workspace-branch-" + id;
    branchLine.append(element("span", branch.name));
    if (branch.suffix) {
      const suffix = element("span", " " + branch.suffix);
      suffix.className = "workspace-row-branch-suffix";
      branchLine.append(suffix);
    }
    const status = element("span");
    status.className = "workspace-row-state";
    status.dataset.tone = tone;
    const statusLabel = element("span", state);
    statusLabel.className = "workspace-row-state-label";
    statusLabel.id = "workspace-state-" + id;
    const dockerBadge = element("span");
    dockerBadge.className = "workspace-docker-badge";
    dockerBadge.hidden = true;
    dockerBadge.setAttribute("aria-hidden", "true");
    status.append(statusLabel, dockerBadge);
    const dockerDescription = element("span");
    dockerDescription.className = "workspace-docker-description sr-only";
    dockerDescription.id = "workspace-docker-" + id;
    const publisherDescription = element("span");
    publisherDescription.className = "workspace-publisher-description sr-only";
    publisherDescription.id = "workspace-publishers-" + id;
    const description = [branch.name ? branchLine.id : null, statusLabel.id, dockerDescription.id, publisherDescription.id];
    const publisherBadges = element("span");
    publisherBadges.className = "workspace-publisher-badges";
    publisherBadges.hidden = true;
    const publisherDetail = element("span");
    publisherDetail.className = "workspace-publisher-detail";
    publisherDetail.hidden = true;
    if (model.custom) {
      branchLine.hidden = true;
      statusLabel.hidden = true;
    }
    open.append(title, branchLine, status, publisherBadges, publisherDetail);
    if (location) {
      const context = element("span", location);
      context.className = "workspace-row-location";
      context.setAttribute("aria-hidden", "true");
      open.append(context);
    }
    row.append(open, dockerDescription, publisherDescription);
    if (failed || passed) {
      const result = failed
        ? button("Failed", () => void onInspectFailure(id, failed), undefined, "chevron-right")
        : element("span", "Passed");
      result.classList.add("workspace-row-result");
      result.dataset.result = failed ? "failed" : "passed";
      if (failed) {
        result.dataset.rowAction = "failure";
        result.setAttribute("aria-label", result.textContent + " · Inspect runner failure in " + label);
      } else {
        result.id = "workspace-result-" + id;
        description.push(result.id);
      }
      row.append(result);
    }
    open.setAttribute("aria-describedby", description.filter(Boolean).join(" "));
    const close = button("", (event) => onClose(sidebarWorkspaces.get(id), event.currentTarget));
    close.className = "workspace-row-close rail-icon";
    close.dataset.icon = "close";
    close.dataset.rowAction = "close";
    close.title = "Close " + label;
    close.setAttribute("aria-label", close.title);
    row.append(close);
    return row;
  }

  function replacementWorkspaceControl(parent, control, active) {
    const previous = control.closest(".workspace-row")?.dataset.workspaceRow;
    const stillPresent = sidebarWorkspaces.has(previous);
    const id = stillPresent ? previous : active;
    const row = [...parent.querySelectorAll(".workspace-row")].find((item) => item.dataset.workspaceRow === id);
    const action = stillPresent ? control.dataset.rowAction : null;
    const target = action && row?.querySelector(`[data-row-action="${action}"]`);
    return target || row?.querySelector("[data-id]") || (workspaceRail.hidden ? railToggle : byId("new-workspace"));
  }

  function focusWorkspaceRailControl(control) {
    control.focus({ preventScroll: true });
    const rail = byId("workspace-rail");
    if (!rail.contains(control) || rail.scrollHeight <= rail.clientHeight) return;
    const top = rail.getBoundingClientRect().top + rail.clientTop;
    const bottom = top + rail.clientHeight;
    const row = control.closest(".workspace-row");
    const rect = row && row.offsetHeight <= rail.clientHeight
      ? row.getBoundingClientRect() : control.getBoundingClientRect();
    if (rect.top < top) rail.scrollTop += rect.top - top;
    else if (rect.bottom > bottom) rail.scrollTop += rect.bottom - bottom;
  }

  document.addEventListener("workbench:labels", () => renderWorkspaces([...sidebarWorkspaces.values()], activeId));

  function renderWorkspaces(entries, active) {
    activeId = active;
    sidebarWorkspaces = new Map(entries.map((workspace) => [workspace.id, workspace]));
    const parent = byId("workspaces");
    const groups = workspaceGroups(entries).map(([label, group]) =>
      [label, ordered(group).map((workspace) => {
        const model = workspaceRowModel(workspace, entries);
        const title = workspaceTitle(workspace);
        if (title !== workspace.name) {
          model.name = title + " · " + model.name;
          model.label = title + " · " + model.label;
        }
        model.custom = displayLabel("workspace", workspace, null, model.name, model.state);
        return model;
      })]);
    const signature = JSON.stringify(groups);
    if (parent.dataset.signature !== signature) {
      const focused = document.activeElement;
      const restoreFocus = parent.contains(focused);
      const origins = dialogs().filter((dialog) => dialog.open).map((dialog) => [dialog, dialogOrigin(dialog)])
        .filter(([, origin]) => origin && parent.contains(origin));
      parent.replaceChildren(...groups.flatMap(([label, workspaces]) => {
        const rows = workspaces.flatMap((model) => [renderWorkspaceRow(model), workspaceChecksList(model)]);
        if (!label) return rows;
        const heading = element("h2", label);
        heading.className = "workspace-repository rail-icon";
        heading.dataset.icon = "folder";
        heading.title = label;
        return [heading, ...rows];
      }));
      parent.dataset.signature = signature;
      if (restoreFocus) focusWorkspaceRailControl(replacementWorkspaceControl(parent, focused, active));
      for (const [dialog, origin] of origins) {
        setDialogOrigin(dialog, replacementWorkspaceControl(parent, origin, active));
      }
    }
    let rowsChanged = false;
    for (const row of parent.querySelectorAll(".workspace-row")) {
      const id = row.dataset.workspaceRow;
      const workspace = sidebarWorkspaces.get(id);
      updateWorkspaceDocker(row, workspace.containers);
      if (updateWorkspacePublishers(row, workspace, id === active)) rowsChanged = true;
    }
    for (const list of parent.querySelectorAll("[data-workspace-checks]")) {
      if (updateWorkspaceChecks(list, sidebarWorkspaces.get(list.dataset.workspaceChecks))) rowsChanged = true;
    }
    if (rowsChanged && parent.contains(document.activeElement)) focusWorkspaceRailControl(document.activeElement);
    markCurrent(parent, active);
    const target = closingWorkspace() && sidebarWorkspaces.get(closingWorkspace().id);
    if (closingWorkspace()) updateCloseReview(target);
  }

  const railToggle = byId("toggle-workspaces");
  const workspaceRail = byId("workspace-rail");
  const workspaceLayout = workspaceRail.closest(".layout");
  const compactWorkspace = matchMedia("(max-width: 780px)");
  let railBeforeCompactBoard;
  function setWorkspaceRail(visible) {
    const returnFocus = !visible && (workspaceRail.contains(document.activeElement) ||
      document.activeElement === byId("workspace-actions"));
    workspaceRail.hidden = !visible;
    workspaceLayout.dataset.rail = String(visible);
    railToggle.setAttribute("aria-expanded", String(visible));
    if (returnFocus) railToggle.focus();
  }
  setWorkspaceRail(storageGet(localStorage, "daedalus.browser.show-workspaces") !== "false");
  function updateRailForBoard() {
    if (compactWorkspace.matches && !byId("agent-board").hidden) {
      if (railBeforeCompactBoard === undefined) {
        railBeforeCompactBoard = !workspaceRail.hidden;
        setWorkspaceRail(false);
      }
    } else if (railBeforeCompactBoard !== undefined) {
      setWorkspaceRail(railBeforeCompactBoard);
      railBeforeCompactBoard = undefined;
    }
  }
  compactWorkspace.addEventListener("change", updateRailForBoard);
  document.addEventListener("workbench:view", updateRailForBoard);
  on("toggle-workspaces", "click", () => {
    const visible = workspaceRail.hidden;
    setWorkspaceRail(visible);
    if (railBeforeCompactBoard === undefined) storageSet(localStorage, "daedalus.browser.show-workspaces", String(visible));
  });

  return {
    compactWorkspace, focusWorkspaceRailControl, railToggle, renderWorkspaces, setWorkspaceRail,
    sidebarWorkspaces: () => sidebarWorkspaces, workspaceRail,
  };
}
