// Pure view models for the workspace rail: labels, groups and status rows built from workspace data.

function workspacePathSuffixes(path) {
  const separators = /^[A-Za-z]:|^\\\\/.test(path) ? /[\\/]/g : /\//g;
  return [...path.matchAll(separators)].reverse()
    .map(({ index }) => path.slice(index + 1)).filter(Boolean);
}

function distinctWorkspacePath(path, otherPaths) {
  const otherSuffixes = new Set(otherPaths.flatMap((other) => [other, ...workspacePathSuffixes(other)]));
  return workspacePathSuffixes(path).find((candidate) => !otherSuffixes.has(candidate)) ?? path;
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

// The full repository order after moving the active workspace's project one group up or
// down, or null when it is at that edge or belongs to no repository. Mirrors the desktop.
function movedProjectOrder(entries, activeId, up) {
  const order = [...new Set(entries.map((workspace) => workspace.project?.repository).filter(Boolean))];
  const active = entries.find(({ id }) => id === activeId)?.project?.repository;
  const index = active ? order.indexOf(active) : -1;
  const neighbour = index + (up ? -1 : 1);
  if (index < 0 || neighbour < 0 || neighbour >= order.length) return null;
  [order[index], order[neighbour]] = [order[neighbour], order[index]];
  return order;
}

function workspaceBranch(workspace) {
  const git = workspace.git_status;
  const slot = workspace.slot_index > 0 ? "wt" + workspace.slot_index : "";
  const name = [slot, workspace.git_branch].filter(Boolean).join(" · ");
  const flags = [git?.dirty && "*", git?.ahead && "↑" + git.ahead, git?.behind && "↓" + git.behind];
  return { name, suffix: name ? flags.filter(Boolean).join(" ") : "" };
}

const workspaceAgentLabels = {
  blocked: ["Blocked", "warning"], working: ["Working", "accent"], done: ["Done", "success"],
  starting: ["Starting", "accent"], busy: ["Busy", "warning"], idle: ["Idle", "success"],
  thinking: ["Thinking", "accent"], waiting_for_approval: ["Needs reply", "warning"], error: ["Error", "danger"],
};

function workspaceAgent(workspace) {
  // Mirrors the desktop rail: a stopped workspace says so until it is started again.
  if (workspace.stopped) return ["Stopped", "muted"];
  const agents = (workspace.panes ?? []).filter(({ role }) => role === "agent");
  for (const pane of agents) {
    const state = pane.program_status?.state ?? pane.agent_state;
    if (typeof pane.status === "string" && pane.status !== "exited" &&
        (state === "blocked" || state === "waiting_for_approval")) return workspaceAgentLabels[state];
  }
  const latest = agents.at(-1);
  if (!latest) return ["No Agent terminal", "muted"];
  const signal = latest.program_status?.state ?? latest.agent_state;
  const state = signal === "waiting_for_approval" || signal === "blocked" ? latest.status : signal ?? latest.status;
  return Object.hasOwn(workspaceAgentLabels, state) ? workspaceAgentLabels[state] : ["Exited", "muted"];
}

function workspaceRunner(workspace) {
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

  const root = workspace.root_dir ?? "";
  const suffix = distinctWorkspacePath(root, others.map(({ root_dir }) => root_dir ?? ""));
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

function workspacePublisherTag(source) {
  const name = source.trim();
  if (name.toLowerCase() === "phrourion") return "[PHR]";
  if (name.toLowerCase() === "cassandra") return "[CAS]";
  const short = [...name.replace(/\s/gu, "")].slice(0, 3).join("").toUpperCase();
  return "[" + (short || "EXT") + "]";
}

function workspaceToolRows(workspace) {
  const tools = workspace.project?.tools ?? [];
  const rows = [];
  for (let i = 0; i < tools.length; i += 2) rows.push(tools.slice(i, i + 2).join(" · "));
  return rows;
}

function statusScopePrefix(status) {
  if (status.pane_id) return "Pane " + status.pane_id.slice(0, 8) + " · ";
  return status.sequence == null ? "" : "Workspace · ";
}

function workspaceChecks(workspace) {
  const statuses = workspace.external_statuses ?? [];
  return (workspace.manifest?.sidebar_widgets ?? []).map(({ title, provider, statuses: keys }) =>
    [title, keys.flatMap((key) => {
      const matches = statuses.filter(({ source }) => source === provider + "." + key);
      return matches.length ? matches.map((status) => [key, status]) : [[key, undefined]];
    })]);
}

function workspaceCheckLabel(key, status) {
  if (!status) return key + " · No report";
  return (workspaceStatusLevels[status.level] ?? status.level) + " · " + key + " · " + statusScopePrefix(status) + status.label;
}

export {
  distinctWorkspacePath, movedProjectOrder, statusScopePrefix, workspaceAgent, workspaceBranch, workspaceCheckLabel, workspaceChecks, workspaceGroups,
  workspaceLabel, workspaceLocation, workspacePathSuffixes, workspacePublisherTag, workspaceRowModel, workspaceRunner,
  workspaceStatusLevels, workspaceToolRows,
};
