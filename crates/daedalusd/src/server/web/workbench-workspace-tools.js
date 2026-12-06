import { persistenceDescriptions } from "./workbench-diagnostics-report.js";
import { button, byId, element, on } from "./workbench-ui.js";

export function createWorkspaceTools({
  eventCursor, activeWorkspace, workspaceId, workspaceGeneration, features, chooseWorkspace, execute, inDialog, rpc, showDialog, swapDialog, updateConnectionNotice,
}) {
  let sessionInspectionSequence = 0;
  let persistenceConnection;

  async function inspectSession() {
    const sequence = ++sessionInspectionSequence;
    const { value, epoch } = await execute("session.inspect", {}, { includeEpoch: true });
    return { session: value, epoch, sequence };
  }

  function getPersistenceConnection(epoch) {
    if (persistenceConnection?.epoch !== epoch) {
      persistenceConnection = { epoch, published: 0, loading: false, retryAfter: 0 };
    }
    return persistenceConnection;
  }

  function observePersistence({ session, epoch, sequence }) {
    if (!epoch || eventCursor()?.epoch !== epoch) return;
    const connection = getPersistenceConnection(epoch);
    if (sequence < connection.published) return;
    connection.published = sequence;
    const health = session.persistence_health;
    if (health === "TemporarySnapshotRejected") {
      updateConnectionNotice("persistence-status", persistenceDescriptions[health]);
    } else if (health === undefined || health === "Durable" || health === "NotConfigured") {
      updateConnectionNotice("persistence-status", "");
    }
  }

  async function refreshPersistence(epoch, force) {
    if (!epoch) return;
    const connection = getPersistenceConnection(epoch);
    if (connection.loading || (!force && (connection.published || Date.now() < connection.retryAfter))) return;
    connection.loading = true;
    try {
      const inspection = await inspectSession();
      if (inspection.epoch === epoch) observePersistence(inspection);
      else connection.retryAfter = Date.now() + 10000;
    } catch {
      connection.retryAfter = Date.now() + 10000;
    } finally {
      connection.loading = false;
    }
  }

  function showDiagnostics() {
    void features().settings.showSettings("diagnostics", byId("workspace-menu").open ? "workspace-menu" : undefined);
  }

  on("workspace-diagnostics", "click", showDiagnostics);

  let worktreeView;
  function showWorktrees(event) {
    const repo = activeWorkspace()?.project?.repository;
    if (!repo || byId("worktrees").open) return;
    const view = { repo, workspace: workspaceId(), generation: workspaceGeneration() };
    worktreeView = view;
    byId("worktree-form").reset();
    const branch = activeWorkspace().git_branch;
    const source = branch ? "Current branch " + branch + " · " + repo : repo;
    byId("worktree-root").textContent = source;
    byId("worktree-root").title = source;
    byId("worktree-status").textContent = "";
    if (byId("workspace-menu").open) swapDialog("workspace-menu", "worktrees");
    else showDialog("worktrees", event.currentTarget);
    void listWorktrees(view);
  }
  on("open-worktrees", "click", showWorktrees);
  on("quick-worktrees", "click", showWorktrees);
  function isCurrentWorktrees(view) {
    return view === worktreeView && byId("worktrees").open && view.workspace === workspaceId() &&
      view.generation === workspaceGeneration() && activeWorkspace()?.project?.repository === view.repo;
  }
  async function listWorktrees(view) {
    if (!isCurrentWorktrees(view)) return;
    const target = byId("worktree-list");
    const hadFocus = target.contains(document.activeElement);
    const pending = element("p", "Discovering worktrees…");
    pending.setAttribute("role", "status");
    pending.tabIndex = -1;
    target.replaceChildren(pending);
    if (hadFocus) pending.focus();
    const finish = (nodes, next) => {
      const restoreFocus = document.activeElement === pending;
      target.replaceChildren(...nodes);
      if (restoreFocus) next.focus();
    };
    try {
      const result = rpc(await execute("worktree.list", { repo_dir: view.repo }), "Worktrees");
      if (!isCurrentWorktrees(view)) return;
      const controls = result.map(({ branch, path, is_primary: primary, head }) => {
        const label = (branch ?? ("Detached HEAD · " + head.slice(0, 8))) + (primary ? " · Primary checkout" : "") + " · " + path;
        const control = button(null, (event) => void inDialog("worktrees", "worktree-status", event.currentTarget, async () => {
          if (!isCurrentWorktrees(view)) throw new Error("The workspace changed. Reopen Worktrees to continue.");
          const entries = rpc(await execute("workspace.list"), "Workspaces");
          if (!isCurrentWorktrees(view)) return;
          const workspace = entries.find(({ root_dir: root }) => root === path) ?? await features().setup.createManual(branch ?? head.slice(0, 8), path);
          if (!isCurrentWorktrees(view)) return;
          byId("worktrees").close();
          await chooseWorkspace(workspace.id);
        }, "Opening checkout…"), "workspace.create_manual", "chevron-right");
        control.append(element("span", label));
        control.setAttribute("aria-label", "Open checkout · " + label);
        control.title = label;
        return control;
      });
      if (controls.length) finish(controls, controls[0]);
      else {
        const empty = element("p", "No worktrees found.");
        empty.tabIndex = -1;
        finish([empty], empty);
      }
    } catch (error) {
      if (isCurrentWorktrees(view)) {
        const status = element("p", error.message);
        status.setAttribute("role", "status");
        const retry = button("Retry loading checkouts", () => void listWorktrees(view), "worktree.list", "refresh");
        finish([status, retry], retry);
      }
    }
  }
  on("worktree-form", "submit", (event) => {
    event.preventDefault();
    const branch = byId("branch").value.trim();
    const intent = new FormData(event.currentTarget).get("branch-intent");
    const view = worktreeView;
    void inDialog("worktrees", "worktree-status", event.submitter, async () => {
      if (!view || !isCurrentWorktrees(view)) throw new Error("The workspace changed. Reopen Worktrees to continue.");
      const result = await execute("worktree.create", { repo_dir: view.repo, branch, intent, options: features().setup.provisionOptions() });
      byId("worktrees").close();
      await chooseWorkspace(result.workspace_id);
      const checkout = activeWorkspace()?.id === result.workspace_id && activeWorkspace().root_dir;
      features().setup.reportProvision(result, checkout ? "Worktree opened · " + checkout : "Worktree opened.");
    }, "Creating worktree…");
  });

  return { inspectSession, observePersistence, refreshPersistence, showDiagnostics };
}
