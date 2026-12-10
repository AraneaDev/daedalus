import { byId, on } from "./workbench-ui.js";

export function createWorkspaceClose({
  activeWorkspace, sidebarWorkspaces, announce, execute, inDialog, refreshWorkspace, rpc, showDialog, swapDialog, workspaceLabel,
}) {
  let closingWorkspace;
  function composeTeardownAvailable(workspace) {
    return workspace.compose_teardown_available ?? Boolean(workspace.compose_project_name);
  }
  function updateComposeCloseOption(workspace) {
    const available = composeTeardownAvailable(workspace);
    byId("compose-option").hidden = !available;
    byId("compose-close-unavailable").hidden = available;
    const checkbox = byId("compose-down");
    checkbox.disabled = !available;
    if (!available) checkbox.checked = false;
  }
  function renderWorkspaceCloseTarget(workspace) {
    const name = byId("close-workspace-name");
    const label = workspaceLabel(workspace, [...sidebarWorkspaces().values()]);
    if (name.textContent !== label) name.textContent = label;
    const branch = byId("close-workspace-branch");
    const branchName = workspace.git_branch ?? "";
    if (branch.textContent !== branchName) branch.textContent = branchName;
    branch.hidden = !branchName;
    const root = byId("close-workspace-root");
    const path = workspace.root_dir ?? "";
    if (root.textContent !== path) root.textContent = path;
    root.hidden = !path;
  }
  function confirmWorkspaceClose(workspace, origin) {
    if (!workspace) return;
    closingWorkspace = workspace;
    renderWorkspaceCloseTarget(workspace);
    byId("workspace-close-status").textContent = "";
    byId("workspace-close-form").reset();
    updateComposeCloseOption(closingWorkspace);
    byId("remove-worktree-option").hidden = !closingWorkspace.git_status?.is_worktree;
    updateForceOption();
    if (byId("workspace-menu").open) swapDialog("workspace-menu", "workspace-close-dialog");
    else showDialog("workspace-close-dialog", origin);
  }
  on("close-workspace", "click", (event) => confirmWorkspaceClose(activeWorkspace(), event.currentTarget));
  function updateWorkspaceCloseReview(detail) {
    const dialog = byId("workspace-close-dialog");
    if (!dialog.open || !closingWorkspace) return;
    if (!detail) {
      if (!dialog.dataset.busy) {
        dialog.close();
        announce("This workspace is no longer available.", true);
      }
      return;
    }
    if (detail.id !== closingWorkspace.id) return;
    const focused = document.activeElement;
    const previous = closingWorkspace;
    closingWorkspace = detail;
    renderWorkspaceCloseTarget(detail);
    updateComposeCloseOption(detail);
    const isWorktree = Boolean(detail.git_status?.is_worktree);
    const checkoutChanged = previous.root_dir !== detail.root_dir;
    byId("remove-worktree-option").hidden = !isWorktree;
    if (!isWorktree || checkoutChanged) byId("remove-worktree").checked = false;
    if (checkoutChanged || Boolean(previous.git_status?.is_worktree) !== isWorktree ||
        Boolean(previous.git_status?.dirty) !== Boolean(detail.git_status?.dirty) ||
        previous.git_branch !== detail.git_branch) updateForceOption();
    else renderWorkspaceCloseImpact();
    if (dialog.contains(focused) && !focused.getClientRects().length) dialog.querySelector("[data-close]").focus();
  }
  document.addEventListener("workbench:workspace", ({ detail }) => {
    if (detail) updateWorkspaceCloseReview(detail);
  });
  function updateForceOption() {
    const dirty = Boolean(closingWorkspace?.git_status?.dirty);
    byId("close-workspace-dirty").hidden = !dirty;
    byId("workspace-close-dialog").setAttribute("aria-describedby",
      "close-workspace-target workspace-close-impact" + (dirty ? " close-workspace-dirty" : ""));
    byId("force-worktree").checked = false;
    byId("force-worktree-option").hidden = !(byId("remove-worktree").checked && dirty);
    renderWorkspaceCloseImpact();
  }
  function renderWorkspaceCloseImpact() {
    const impact = [byId("compose-down").checked ? "Stop Compose" : "Compose unchanged"];
    if (closingWorkspace?.git_status?.is_worktree) {
      const removing = byId("remove-worktree").checked;
      const dirty = closingWorkspace.git_status.dirty;
      impact.push(!removing ? "Keep checkout" : !dirty ? "Remove checkout" :
        byId("force-worktree").checked ? "Remove dirty checkout" : "Removal needs confirmation");
    }
    const summary = byId("workspace-close-impact");
    const text = impact.join(" · ");
    if (summary.textContent !== text) summary.textContent = text;
  }
  on("compose-down", "change", renderWorkspaceCloseImpact);
  on("remove-worktree", "change", updateForceOption);
  on("force-worktree", "change", renderWorkspaceCloseImpact);
  on("workspace-close-dialog", "keydown", (event) => {
    if (event.defaultPrevented || event.isComposing || event.repeat || event.ctrlKey || event.altKey ||
        event.metaKey || event.currentTarget.dataset.busy) return;
    const key = event.key.toUpperCase();
    const checkbox = [...byId("workspace-close-options").querySelectorAll("input[aria-keyshortcuts]")]
      .find((input) => input.getAttribute("aria-keyshortcuts") === key);
    if (!checkbox || checkbox.matches(":disabled") || checkbox.closest("label").hidden) return;
    event.preventDefault();
    checkbox.click();
  });
  on("workspace-close-form", "submit", (event) => {
    event.preventDefault();
    const target = closingWorkspace;
    void inDialog("workspace-close-dialog", "workspace-close-status", event.submitter, async () => {
      if (!target || !sidebarWorkspaces().has(target.id)) throw new Error("This workspace is no longer available.");
      if (!byId("force-worktree-option").hidden && !byId("force-worktree").checked) {
        throw new Error("Confirm removal of the worktree with local changes before closing.");
      }
      const cleanups = {
        compose_down: composeTeardownAvailable(activeWorkspace()?.id === target.id ? activeWorkspace() : target) &&
          !byId("compose-option").hidden && byId("compose-down").checked,
        remove_worktree: byId("remove-worktree").checked,
        force_remove_worktree: !byId("force-worktree-option").hidden && byId("force-worktree").checked,
        // The close dialog offers the team's clean worktrees once the team UI exists.
        remove_clean_team_worktrees: false,
      };
      const options = byId("workspace-close-options");
      options.disabled = true;
      try {
        await execute("workspace.close", { workspace_id: target.id, ...cleanups });
      } catch (error) {
        if (!cleanups.remove_worktree || cleanups.force_remove_worktree) throw error;
        try {
          const reviewed = rpc(await execute("workspace.state", { workspace_id: target.id }), "WorkspaceResolved");
          updateWorkspaceCloseReview(reviewed);
        } catch { throw error; }
        if (!closingWorkspace.git_status?.dirty) throw error;
        updateForceOption();
        throw new Error("Confirm removal of the worktree with local changes before closing.");
      } finally {
        options.disabled = false;
      }
      byId("workspace-close-dialog").close();
      await refreshWorkspace(true);
      announce("Workspace closed.");
    }, "Closing workspace…");
  });

  return { closingWorkspace: () => closingWorkspace, confirmWorkspaceClose, updateWorkspaceCloseReview };
}
