import { readBrowserPreference } from "./workbench-browser-preferences.js";
import { setupInspection } from "./workbench-saved-launch.js";
import { createManual, review, setupTools, startReview } from "./workbench-setup.js";
import { button, byId, element, on, stableList } from "./workbench-ui.js";
import {
  chooseWorkspace, distinctWorkspacePath, execute, inDialog, rpc, showDialog, swapDialog,
} from "./workbench.js";

let recentProjectsOpening = 0;
async function askWorkspace() {
  const dialog = byId("create-workspace");
  if (dialog.open) return;
  byId("create-status").textContent = "";
  byId("new-agent").value = readBrowserPreference("default-agent") || "shell";
  showDialog("create-workspace");
  await listRecentProjects();
}
function recentProjectAge(lastUsed, now) {
  const timestamp = Number(lastUsed);
  if (lastUsed == null || !Number.isFinite(timestamp)) return "";
  const age = Math.max(0, now - timestamp);
  const count = (seconds, unit) => {
    const value = Math.floor(age / seconds);
    return value + " " + unit + (value === 1 ? "" : "s") + " ago";
  };
  if (age < 60) return "just now";
  if (age < 3600) return count(60, "minute");
  if (age < 86400) return count(3600, "hour");
  if (age < 172800) return "yesterday";
  return count(86400, "day");
}

function recentProjectRow(project, now, otherPaths) {
  const { name, root_dir: root, last_used: lastUsed, has_setup: saved } = project;
  const label = name + (saved ? " · Open saved setup" : "");
  const age = recentProjectAge(lastUsed, now);
  const node = button("", (event) => openRecentProject(project, event.currentTarget));
  node.className = "recent-project";
  const duplicate = otherPaths.length > 0;
  node.classList.toggle("recent-project-duplicate", duplicate);
  node.classList.toggle("recent-project-saved", saved);
  node.title = root;
  node.dataset.focusKey = root;
  node.setAttribute("aria-label", label);
  node.setAttribute("aria-description", age ? root + " · " + age : root);

  const nameText = element("span", duplicate ? name : label);
  nameText.className = "recent-project-name";
  const path = element("span");
  path.className = "recent-project-path";
  const isolatedPath = element("bdi", duplicate ? distinctWorkspacePath(root, otherPaths) : root);
  path.append(isolatedPath);
  const time = element("span", age);
  time.className = "recent-project-age";
  node.append(nameText, path, time);
  return node;
}

function openRecentProject({ name, root_dir: root, has_setup: saved }, trigger) {
  if (saved) {
    void inDialog("create-workspace", "create-status", trigger, async () => {
      const inspection = await setupInspection(root, setupTools);
      const entries = rpc(await execute("workspace.list"), "Workspaces");
      const opened = entries.find(({ root_dir: directory }) => directory === root) ?? await createManual(name, root);
      const workspace = rpc(await execute("workspace.state", { workspace_id: opened.id }), "WorkspaceResolved");
      await chooseWorkspace(workspace.id);
      startReview({ workspace, name, root, preset: byId("new-agent").value, inspection, from: "create-workspace" });
    }, "Checking project on the daemon host…");
    return;
  }
  byId("new-name").value = name;
  byId("new-directory").value = root;
  byId("submit-create").focus();
}

async function listRecentProjects() {
  const dialog = byId("create-workspace");
  const opening = ++recentProjectsOpening;
  const isCurrent = () => dialog.open && recentProjectsOpening === opening;
  const recent = byId("recent-projects");
  const list = byId("recent-list");
  const status = byId("recent-status");
  const retry = byId("retry-recent");
  if (document.activeElement === retry) byId("new-directory").focus({ preventScroll: true });
  retry.hidden = true;
  recent.hidden = false;
  status.textContent = "Loading recent projects…";
  try {
    const projects = rpc(await execute("workspace.recent"), "RecentProjects");
    if (!isCurrent()) return;
    const now = Math.floor(Date.now() / 1000);
    const signature = JSON.stringify(projects.map((project) => [project, recentProjectAge(project.last_used, now)]));
    stableList(list, signature, () => projects.map((project) => {
      const otherPaths = projects.filter(({ name, root_dir: root }) => name === project.name && root !== project.root_dir)
        .map(({ root_dir: root }) => root);
      return recentProjectRow(project, now, otherPaths);
    }), "button", byId("new-directory"));
    status.textContent = "";
    recent.hidden = projects.length === 0;
  } catch {
    if (isCurrent()) {
      status.textContent = "Could not load recent projects.";
      retry.hidden = false;
    }
  }
}

on("retry-recent", "click", () => void listRecentProjects());

on("recent-list", "keydown", (event) => {
  if (!["ArrowUp", "ArrowDown"].includes(event.key) || !event.target.matches("button")) return;
  event.preventDefault();
  const next = event.key === "ArrowUp" ? event.target.previousElementSibling : event.target.nextElementSibling;
  next?.focus();
});
on("new-workspace", "click", () => void askWorkspace());
on("review-back", "click", () => {
  if (!byId("setup-review").dataset.busy && review?.from === "create-workspace" && !review.workspace) {
    swapDialog("setup-review", "create-workspace");
    void listRecentProjects();
  }
});

export { askWorkspace };
