import {
  ignoredFilesDeleted, isClean, removeCleanWorktrees, worktreeKept, worktreeLabels,
} from "./workbench-agent-team-model.js";
import { byId, element, on } from "./workbench-ui.js";

export function createWorkspaceClose({
  activeWorkspace, sidebarWorkspaces, announce, execute, inDialog, refreshWorkspace, rpc, showDialog, swapDialog, workspaceLabel,
}) {
  let closingWorkspace;
  // The team of the workspace being closed, read as the dialog opens: whether one runs and the
  // worktrees its teams made. `read` names the read the dialog waits for.
  let team = { read: null, running: false, worktrees: [] };
  const cleanTeamWorktrees = () => team.worktrees.filter(isClean);
  function teamNote() {
    if (team.read) return "Checking team status…";
    if (team.unavailable) return "Team status unavailable. Closing stops any running team.";
    if (team.worktreesUnavailable) return team.running ?
      "Stops the team. Worktrees could not be checked and will stay." :
      "Team worktrees could not be checked and will stay.";
    return team.running ? worktreeLabels.close_stops_team : "";
  }
  function renderCloseTeam() {
    const clean = cleanTeamWorktrees().length;
    const kept = team.worktrees.filter(({ uncommitted, ahead }) => uncommitted > 0 || ahead > 0)
      .map(({ agent, uncommitted, ahead, base_branch: base }) => worktreeKept(agent, uncommitted, ahead, base));
    const show = (id, text) => {
      const node = byId(id);
      node.hidden = !text;
      if (text && node.textContent !== text) node.textContent = text;
    };
    // The team stops first, then the clean worktrees may go, with their ignored files; the
    // ones with changes are kept, each named.
    show("close-team-note", teamNote());
    byId("workspace-close-form").querySelector('[type="submit"]').disabled = Boolean(team.read);
    byId("close-team-worktrees-option").hidden = clean === 0;
    show("close-team-worktrees-label", clean ? removeCleanWorktrees(clean) : "");
    show("close-team-ignored", clean ? ignoredFilesDeleted(clean) : "");
    const list = byId("close-team-kept");
    list.hidden = !kept.length;
    if (JSON.stringify([...list.children].map((item) => item.textContent)) !== JSON.stringify(kept)) {
      list.replaceChildren(...kept.map((line) => element("li", line)));
    }
    byId("close-team").hidden = byId("close-team-note").hidden && !clean && !kept.length;
    describeClose();
  }
  // Reads the team of the workspace being closed, not the board's: whether a team runs, and
  // its worktrees. A failed read offers nothing.
  async function readCloseTeam(workspace) {
    const read = {};
    team = { read, running: false, worktrees: [] };
    renderCloseTeam();
    const [board, worktrees] = await Promise.allSettled([
      execute("agent.board", { workspace_id: workspace.id }).then((value) => rpc(value, "AgentBus")),
      execute("team.worktrees", { workspace_id: workspace.id }).then((value) => rpc(value, "AgentTeam")),
    ]);
    if (team.read !== read || !byId("workspace-close-dialog").open || closingWorkspace?.id !== workspace.id) return;
    const listed = worktrees.status === "fulfilled" && worktrees.value?.kind === "worktrees" &&
      Array.isArray(worktrees.value.worktrees);
    team = {
      read: null,
      unavailable: board.status !== "fulfilled" || board.value?.kind !== "board",
      worktreesUnavailable: !listed,
      running: board.status === "fulfilled" && board.value?.team != null,
      worktrees: listed ? worktrees.value.worktrees : [],
    };
    renderCloseTeam();
  }
  function describeClose() {
    const dirty = Boolean(closingWorkspace?.git_status?.dirty);
    const ids = ["close-workspace-target", "workspace-close-impact", ...(dirty ? ["close-workspace-dirty"] : []),
      ...["close-team-note", "close-team-ignored"].filter((id) => !byId(id).hidden)];
    byId("workspace-close-dialog").setAttribute("aria-describedby", ids.join(" "));
  }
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
    void readCloseTeam(workspace);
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
    describeClose();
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
    if (team.read) return;
    const target = closingWorkspace;
    void inDialog("workspace-close-dialog", "workspace-close-status", event.submitter, async () => {
      if (!target || !sidebarWorkspaces().has(target.id)) throw new Error("This workspace is no longer available.");
      if (!byId("force-worktree-option").hidden && !byId("force-worktree").checked) {
        throw new Error("Confirm removal of the worktree with local changes before closing.");
      }
      const reviewed = byId("close-team-worktrees").checked ? cleanTeamWorktrees()
        .map(({ path, branch, base_branch, agent, created_at_ms = 0 }) => ({ path, branch, base_branch, agent, created_at_ms })) : [];
      const cleanups = {
        compose_down: composeTeardownAvailable(activeWorkspace()?.id === target.id ? activeWorkspace() : target) &&
          !byId("compose-option").hidden && byId("compose-down").checked,
        remove_worktree: byId("remove-worktree").checked,
        force_remove_worktree: !byId("force-worktree-option").hidden && byId("force-worktree").checked,
        // On by default; only when there are clean team worktrees to remove.
        remove_clean_team_worktrees: reviewed.length > 0,
        ...(reviewed.length ? { reviewed_team_worktrees: reviewed } : {}),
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
