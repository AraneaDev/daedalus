import { storageGet } from "./workbench-ui.js";

// Titles come from compact pane metadata. Never use terminal output or command arguments.
export const workspaceKey = (id) => "daedalus.browser.workspace-title." + id;
export const taskKey = (ws, id) => "daedalus.browser.task-title." + ws + "." + id;

function working(pane) {
  return pane.status === "busy" || (pane.status === "idle" &&
    (pane.program_status?.state === "working" || pane.tab_activity?.working_frame));
}

export function activityTitle(pane, root, base) {
  if (!working(pane)) return base;
  const folder = pane.cwd !== root && pane.cwd?.split(/[\\/]/).filter(Boolean).at(-1);
  if (!folder || /[\p{Cc}\p{Cf}]/u.test(folder)) return base;
  return base + " · " + [...folder].slice(0, 40).join("");
}

function liveTitle(workspace, fallback, members) {
  const pane = workspace.panes.find((pane) => (!members || members.includes(pane.id)) && working(pane));
  if (!pane) return fallback;
  const role = { agent: "Agent", service: "Service", runner: "Runner" }[pane.role];
  return activityTitle(pane, workspace.root_dir, pane.session_name?.trim() || role) + " · Running";
}

export function savedWorkspaceTitle(workspaceId) {
  return storageGet(localStorage, workspaceKey(workspaceId));
}

export function workspaceTitle(workspace) {
  const saved = savedWorkspaceTitle(workspace.id);
  return saved === "" ? liveTitle(workspace, workspace.name) : saved ?? workspace.name;
}

// A rename by another viewer cancels the local automatic title.
export function automaticTaskTitle(workspaceId, task) {
  return storageGet(localStorage, taskKey(workspaceId, task.id)) === task.name;
}

export function taskTitle(workspaceId, workspace, task) {
  return automaticTaskTitle(workspaceId, task) ? liveTitle(workspace, task.name, task.panes) : task.name;
}
