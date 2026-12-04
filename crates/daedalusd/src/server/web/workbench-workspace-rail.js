import { button, byId, element, markCurrent } from "./workbench-ui.js";

function workspacePathSuffixes(path) {
  const separators = /^[A-Za-z]:|^\\\\/.test(path) ? /[\\/]/g : /\//g;
  return [...path.matchAll(separators)].reverse()
    .map(({ index }) => path.slice(index + 1)).filter(Boolean);
}

function workspaceGroups(entries) {
  const repositories = new Map();
  for (const workspace of entries) {
    const repository = workspace.project?.repository ?? "";
    if (!repositories.has(repository)) repositories.set(repository, []);
    repositories.get(repository).push(workspace);
  }
  const suffixCounts = new Map();
  const suffixes = new Map();
  for (const repository of repositories.keys()) {
    if (!repository) continue;
    const candidates = workspacePathSuffixes(repository);
    suffixes.set(repository, candidates);
    for (const suffix of candidates) suffixCounts.set(suffix, (suffixCounts.get(suffix) ?? 0) + 1);
  }
  return [...repositories].map(([repository, group]) => {
    const suffix = suffixes.get(repository)?.find((candidate) => suffixCounts.get(candidate) === 1);
    const label = repository ? suffix ?? repository : (suffixes.size ? "Other workspaces" : "");
    const safeLabel = /^"|[\x00-\x1f\x7f]/.test(label) ? JSON.stringify(label) : label;
    return [entries.length === 1 && group[0].name === safeLabel ? "" : safeLabel, group];
  });
}

function workspaceBranch(workspace) {
  const git = workspace.git_status;
  const slot = workspace.slot_index > 0 ? "wt" + workspace.slot_index : "";
  const name = [slot, workspace.git_branch].filter(Boolean).join(" · ");
  const flags = [git?.dirty && "*", git?.ahead && "↑" + git.ahead, git?.behind && "↓" + git.behind];
  return { name, suffix: name ? flags.filter(Boolean).join(" ") : "" };
}

const workspaceAgentLabels = {
  starting: ["Starting", "accent"], busy: ["Busy", "warning"], idle: ["Idle", "success"],
  thinking: ["Thinking", "accent"], waiting_for_approval: ["Needs reply", "warning"], error: ["Error", "danger"],
};

function workspaceAgent(workspace) {
  const agents = (workspace.panes ?? []).filter(({ role }) => role === "agent");
  if (agents.some((pane) => typeof pane.status === "string" && pane.agent_state === "waiting_for_approval")) {
    return workspaceAgentLabels.waiting_for_approval;
  }
  const latest = agents.at(-1);
  if (!latest) return ["No Agent terminal", "muted"];
  const state = latest.agent_state === "waiting_for_approval" ? latest.status : latest.agent_state ?? latest.status;
  return Object.hasOwn(workspaceAgentLabels, state) ? workspaceAgentLabels[state] : ["Exited", "muted"];
}

export function workspaceRunner(workspace) {
  const runners = (workspace.panes ?? []).filter(({ role }) => role === "runner").reverse();
  const exitCode = (pane) => pane.status?.exited?.code ?? pane.last_exit_code;
  if (runners[0] && exitCode(runners[0]) === 0) return [null, true];
  const failed = runners.find((pane) => exitCode(pane) == null ? pane.has_failure_trace : exitCode(pane) !== 0);
  return [failed?.id ?? null, false];
}

function workspaceLabel(workspace, workspaces) {
  const duplicate = workspaces.filter(({ name }) => name === workspace.name);
  if (duplicate.length < 2) return workspace.name;
  const sameFolder = duplicate.filter(({ root_dir }) => root_dir === workspace.root_dir).length > 1;
  return [workspace.name, workspace.root_dir, sameFolder ? workspace.id : null].filter(Boolean).join(" · ");
}

function workspaceLocation(workspace, workspaces) {
  const others = workspaces.filter(({ id, name }) => id !== workspace.id && name === workspace.name);
  if (!others.length) return "";

  const id = workspace.id.replaceAll("-", "");
  const otherIds = others.map(({ id }) => id.replaceAll("-", ""));
  let prefix = id.slice(0, 8);
  while (prefix.length < id.length && otherIds.some((other) => other.startsWith(prefix))) {
    prefix = id.slice(0, prefix.length + 1);
  }
  const shortId = "#" + prefix;
  if (others.some(({ root_dir }) => root_dir === workspace.root_dir)) return shortId;

  const otherSuffixes = new Set(others.flatMap(({ root_dir }) => [root_dir, ...workspacePathSuffixes(root_dir ?? "")]));
  const root = workspace.root_dir ?? "";
  const suffix = workspacePathSuffixes(root).find((candidate) => !otherSuffixes.has(candidate)) ?? root;
  if (!suffix) return shortId;
  return [...suffix].length > 24 ? shortId + " · " + suffix : suffix;
}

function workspaceRowModel(workspace, workspaces) {
  const branch = workspaceBranch(workspace);
  const [agent, tone] = workspaceAgent(workspace);
  const ports = new Set((workspace.bound_ports ?? []).map(({ host_port }) => host_port)).size;
  const state = ports ? agent + " · " + ports + (ports === 1 ? " port" : " ports") : agent;
  const [failed, passed] = workspaceRunner(workspace);
  const label = workspaceLabel(workspace, workspaces);
  return { id: workspace.id, name: workspace.name, label, location: workspaceLocation(workspace, workspaces), branch, state, tone, failed, passed };
}

const workspaceStatusLevels = { info: "Info", ok: "OK", warn: "Warning", error: "Error" };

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

function workspacePublisherTag(source) {
  const name = source.trim();
  if (name.toLowerCase() === "phrourion") return "[PHR]";
  if (name.toLowerCase() === "cassandra") return "[CAS]";
  const short = [...name.replace(/\s/gu, "")].slice(0, 3).join("").toUpperCase();
  return "[" + (short || "EXT") + "]";
}

function updateWorkspacePublishers(row, workspace, isActive) {
  const statuses = workspace.external_statuses ?? [];
  const reports = statuses.slice(-2).map(({ source, label, level }) => [source, label, level]);
  const latestDetail = statuses.findLast(({ detail }) => detail?.trim());
  const detail = latestDetail && [latestDetail.source, latestDetail.detail.trim()];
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

export function workspaceToolRows(workspace) {
  const tools = workspace.project?.tools ?? [];
  const rows = [];
  for (let i = 0; i < tools.length; i += 2) rows.push(tools.slice(i, i + 2).join(" · "));
  return rows;
}

export function workspaceChecks(workspace) {
  const statuses = workspace.external_statuses ?? [];
  return (workspace.manifest?.sidebar_widgets ?? []).map(({ title, provider, statuses: keys }) =>
    [title, keys.map((key) => [key, statuses.find(({ source }) => source === provider + "." + key)])]);
}

export function workspaceCheckLabel(key, status) {
  if (!status) return key + " · No report";
  return (workspaceStatusLevels[status.level] ?? status.level) + " · " + key + " · " + status.label;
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

let sidebarWorkspaces = new Map();
function renderWorkspaceRow(model, { chooseWorkspace, confirmWorkspaceClose, inspectWorkspaceFailure }) {
  const { id, name, label, location, branch, state, tone, failed, passed } = model;
  const row = element("div");
  row.className = "workspace-row";
  row.dataset.workspaceRow = id;
  const open = button("", () => chooseWorkspace(id));
  open.className = "workspace-row-open";
  open.dataset.id = id;
  open.dataset.testid = "workspace-" + id;
  open.setAttribute("aria-label", label);
  const title = element("span");
  title.className = "workspace-row-name rail-icon";
  title.dataset.icon = "folder";
  title.title = label;
  title.append(element("span", name));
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
      ? button("Failed", () => void inspectWorkspaceFailure(id, failed), undefined, "chevron-right")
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
  const close = button("", (event) => confirmWorkspaceClose(sidebarWorkspaces.get(id), event.currentTarget));
  close.className = "workspace-row-close rail-icon";
  close.dataset.icon = "close";
  close.dataset.rowAction = "close";
  close.title = "Close " + label;
  close.setAttribute("aria-label", close.title);
  row.append(close);
  return row;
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

function replacementWorkspaceControl(parent, control, active) {
  const previous = control.closest(".workspace-row")?.dataset.workspaceRow;
  const stillPresent = sidebarWorkspaces.has(previous);
  const id = stillPresent ? previous : active;
  const row = [...parent.querySelectorAll(".workspace-row")].find((item) => item.dataset.workspaceRow === id);
  const action = stillPresent ? control.dataset.rowAction : null;
  const target = action && row?.querySelector(`[data-row-action="${action}"]`);
  return target || row?.querySelector("[data-id]") || (byId("workspace-rail").hidden ? byId("toggle-workspaces") : byId("new-workspace"));
}

export function focusWorkspaceRailControl(control) {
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

export function renderWorkspaces(entries, active, actions, dialogs, dialogOrigins) {
  sidebarWorkspaces = new Map(entries.map((workspace) => [workspace.id, workspace]));
  const parent = byId("workspaces");
  const groups = workspaceGroups(entries).map(([label, group]) =>
    [label, group.map((workspace) => workspaceRowModel(workspace, entries))]);
  const signature = JSON.stringify(groups);
  if (parent.dataset.signature !== signature) {
    const focused = document.activeElement;
    const restoreFocus = parent.contains(focused);
    const origins = dialogs.filter((dialog) => dialog.open).map((dialog) => [dialog, dialogOrigins.get(dialog)])
      .filter(([, origin]) => origin && parent.contains(origin));
    parent.replaceChildren(...groups.flatMap(([label, workspaces]) => {
      const rows = workspaces.flatMap((model) => [renderWorkspaceRow(model, actions), workspaceChecksList(model)]);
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
      dialogOrigins.set(dialog, replacementWorkspaceControl(parent, origin, active));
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
}

export function workspaceInRail(id) {
  return sidebarWorkspaces.get(id);
}

export function workspaceRailLabel(workspace) {
  return workspaceLabel(workspace, [...sidebarWorkspaces.values()]);
}
