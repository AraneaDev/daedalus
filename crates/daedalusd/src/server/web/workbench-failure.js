import { byId, element, on, scrollViewportWithKey } from "./workbench-ui.js";

export function createFailureView({
  paneId, activeWorkspace, workspaceId, workspaceGeneration, features, actionRpc, announce, captureTerminalNavigation, chooseWorkspace, currentSavedRunners, dialogs, execute, inDialog, paneSummary, rejectStaleTerminalMenu, rpc, setPane, showDialog, showTerminalSurface, swapDialog, terminal, workspaceRunner,
}) {
  let failureView;
  function currentFailure(view) {
    return view && failureView === view && byId("failure-dialog").open &&
      paneId() === view.runner && view.stillNavigating();
  }

  function reviewedFailureRunner(view) {
    const assignment = view?.runnerAssignment;
    if (!assignment || assignment.role !== "runner" || activeWorkspace()?.id !== view.workspace) return null;
    const current = currentSavedRunners().find(({ id }) => id === assignment.id);
    return features().setup.matchesSavedAssignment(current, assignment) ? assignment : null;
  }

  function renderFailureAvailability() {
    const dialog = byId("failure-dialog");
    if (!dialog.open) return;
    const select = byId("failure-agent");
    const forward = byId("forward-failure");
    const rerun = byId("rerun-failure");
    const available = currentFailure(failureView) && failureView.ready;
    const busy = Boolean(dialog.dataset.busy);
    const hasChoices = Array.from(select.options).some((option) => !option.disabled);
    const notice = byId("failure-recipient-status");
    const message = available && !hasChoices ? "Start an Agent to forward this failure." : "";
    if (notice.textContent !== message) notice.textContent = message;
    const focused = document.activeElement;
    select.disabled = !available || !hasChoices || busy;
    forward.disabled = select.disabled || !select.value;
    byId("failure-forward-scope").hidden = !available || !hasChoices;
    rerun.hidden = !available || !reviewedFailureRunner(failureView);
    rerun.disabled = busy || rerun.hidden;
    if ((focused === forward && forward.disabled) || (focused === select && select.disabled) ||
        (focused === rerun && rerun.disabled)) {
      (select.disabled ? dialog.querySelector("[data-close]") : select).focus({ preventScroll: true });
    }
  }

  function updateFailureAgents(workspace, initial = false) {
    const agents = features().coordination.eligibleAgentPanes(workspace);
    features().coordination.updateAgentPicker("failure-agent", features().coordination.paneOptions(agents));
    if (initial && agents.length === 1) byId("failure-agent").value = agents[0].id;
    renderFailureAvailability();
  }
  async function inspectWorkspaceFailure(workspace, runner, from) {
    if (from) {
      if (workspace !== workspaceId() || paneSummary(runner)?.role !== "runner" || !paneSummary(runner)?.has_failure_trace) {
        announce("This Runner failure is no longer available.", true);
        return;
      }
      showTerminalSurface();
      setPane(runner);
      if (paneId() === runner) await showFailure(from);
      return;
    }
    showTerminalSurface();
    const refresh = chooseWorkspace(workspace);
    const generation = workspaceGeneration();
    const { paneSelection } = terminal;
    const boardIsCurrent = features().board.captureBoardVisit();
    await refresh;
    if (generation !== workspaceGeneration() || paneSelection !== terminal.paneSelection ||
        !boardIsCurrent() || dialogs.some((dialog) => dialog.open)) return;
    if (activeWorkspace()?.id !== workspace || workspaceRunner(activeWorkspace())[0] !== runner) {
      announce("This Runner failure is no longer available.", true);
      return;
    }
    setPane(runner);
    if (paneId() === runner) await showFailure();
  }
  async function showFailure(from) {
    const dialog = byId("failure-dialog");
    if (dialog.open || !paneId() || paneSummary()?.role !== "runner") return;
    const target = paneId();
    const view = {
      runner: target, workspace: workspaceId(), generation: workspaceGeneration(),
      stillNavigating: captureTerminalNavigation(workspaceId()), ready: false,
    };
    failureView = view;
    byId("failure-status").textContent = "Loading failure trace…";
    byId("failure-forward-status").textContent = "";
    byId("failure-check").hidden = true;
    byId("failure-first-output").hidden = true;
    byId("failure-first-output").textContent = "";
    byId("failure-metadata").hidden = true;
    byId("failure-output-section").hidden = true;
    byId("failure-diff-section").hidden = true;
    features().coordination.resetAgentPicker("failure-agent");
    features().coordination.fillSelect(byId("failure-agent"), []);
    if (from) swapDialog(from, "failure-dialog");
    else if (byId("terminal-menu").open) swapDialog("terminal-menu", "failure-dialog");
    else showDialog("failure-dialog");
    if (getComputedStyle(dialog).overflowY === "auto") {
      byId("failure-heading").focus({ preventScroll: true });
      dialog.scrollTop = 0;
    }
    renderFailureAvailability();
    try {
      const trace = rpc(await execute("terminal.failure_trace", { pane_id: target }), "FailureTrace");
      if (!currentFailure(view)) return;
      if (!trace) {
        byId("failure-status").textContent = "There is no recorded failure in this runner.";
        return;
      }
      view.runnerAssignment = trace.runner_assignment;
      const check = byId("failure-check");
      const command = trace.command?.trim();
      const label = view.runnerAssignment?.name || command || "Runner command";
      check.textContent = label + " · Exit " + trace.exit_code;
      check.hidden = false;
      const usefulLines = (trace.output || "").split(/\r?\n/).map((line) => line.trim()).filter(Boolean);
      const excerpt = byId("failure-first-output");
      excerpt.hidden = usefulLines.length < 2;
      excerpt.textContent = excerpt.hidden ? "" : usefulLines[0].slice(0, 2048);
      const metadata = byId("failure-metadata");
      const entries = [
        ["Command", view.runnerAssignment?.name && command],
        ["Working directory", trace.cwd], ["Branch", trace.git_branch],
      ].filter(([, value]) => value != null && value !== "");
      metadata.replaceChildren(...entries.flatMap(([label, value]) => [element("dt", label), element("dd", String(value))]));
      metadata.hidden = false;
      for (const [id, value] of [["failure-output", trace.output], ["failure-diff", trace.git_diff_stat]]) {
        byId(id).textContent = value ?? "";
        byId(id + "-section").hidden = !value;
      }
      view.ready = true;
      updateFailureAgents(activeWorkspace(), true);
      byId("failure-status").textContent = "";
    } catch (error) {
      if (currentFailure(view)) byId("failure-status").textContent = error.message;
    }
  }
  on("show-failure", "click", () => {
    if (!rejectStaleTerminalMenu()) void showFailure();
  });
  on("failure-agent", "change", renderFailureAvailability);
  on("rerun-failure", "click", () => {
    const view = failureView;
    if (!currentFailure(view) || !view.ready || byId("rerun-failure").disabled) return;
    const assignment = reviewedFailureRunner(view);
    if (!assignment) {
      renderFailureAvailability();
      return;
    }
    byId("failure-dialog").close();
    void features().setup.launchSavedRunner(view.workspace, view.generation, assignment);
  });
  for (const id of ["failure-dialog", "widget-result-dialog"]) {
    on(id, "keydown", (event) => {
      const { key, target } = event;
      if (event.defaultPrevented || event.isComposing || event.altKey || event.ctrlKey ||
          event.metaKey || event.shiftKey || !target.matches("button, #failure-heading") ||
          !["ArrowUp", "ArrowDown", "Home", "End", "PageUp", "PageDown"].includes(key)) return;
      const dialog = event.currentTarget;
      const body = dialog.querySelector(".tool-output-content");
      const viewport = getComputedStyle(body).overflowY === "auto" ? body : dialog;
      if (viewport.scrollHeight <= viewport.clientHeight) return;
      event.preventDefault();
      scrollViewportWithKey(viewport, key, 22);
    });
  }
  document.addEventListener("workbench:workspace", ({ detail }) => {
    if (currentFailure(failureView) && failureView.ready) updateFailureAgents(detail);
    else renderFailureAvailability();
  });
  on("failure-form", "submit", (event) => {
    event.preventDefault();
    const view = failureView;
    const agent = byId("failure-agent").value;
    if (!currentFailure(view) || !view.ready || !agent || byId("forward-failure").disabled) return;
    void inDialog("failure-dialog", "failure-forward-status", null, async () => {
      renderFailureAvailability();
      const workspace = await actionRpc("workspace.state", { workspace_id: view.workspace }, "WorkspaceResolved");
      if (!currentFailure(view) || workspace.id !== view.workspace) return;
      updateFailureAgents(workspace);
      if (!workspace.panes.some(({ id, role }) => id === view.runner && role === "runner")) {
        view.ready = false;
        throw new Error("The Runner is no longer available.");
      }
      if (byId("failure-agent").value !== agent || !features().coordination.eligibleAgentPanes(workspace).some(({ id }) => id === agent)) {
        throw new Error("Select an available Agent terminal.");
      }
      await execute("terminal.forward_failure", { runner_pane_id: view.runner, agent_pane_id: agent });
      if (!currentFailure(view)) return;
      byId("failure-dialog").close();
      if (features().coordination.eligibleAgentPanes().some(({ id }) => id === agent)) setPane(agent);
      announce("Failure forwarded to the agent.");
    }).finally(renderFailureAvailability);
  });

  return { inspectWorkspaceFailure, showFailure };
}
