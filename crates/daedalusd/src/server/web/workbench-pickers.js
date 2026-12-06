import { button, byId, on } from "./workbench-ui.js";

export function createPickers({
  activeWorkspace, workspaceId, workspaceGeneration, features, commandIcons, actionRpc, announce, askCloseTerminal, captureTerminalNavigation, dialogOrigins, execute, inspectWorkspaceFailure, labeledPanes, openPaneForm, paneSummary, refreshWorkspace, setPane, showDialog, swapDialog, terminal, terminalSize,
}) {
  const savedRunnerPicker = byId("saved-runner-picker");
  const workspaceChoicePicker = byId("workspace-choice-picker");
  let workspaceActionScope;
  let savedRunnerReturn;
  let workspaceChoiceView;

  function currentSavedRunners() {
    return (activeWorkspace()?.setup ?? []).filter(({ role }) => role === "runner");
  }

  function savedRunnerButton(label, { target, generation }, assignment, dialog) {
    return button(label, () => {
      savedRunnerReturn = null;
      dialog.close();
      void features().setup.launchSavedRunner(target, generation, assignment);
    }, "setup.launch_runner", "launch");
  }

  function openSavedRunnerPicker(scope, menuOpener) {
    const choices = scope.runners.map((assignment) => savedRunnerButton(assignment.name, scope, assignment, savedRunnerPicker));
    byId("saved-runner-options").replaceChildren(...choices);
    savedRunnerReturn = menuOpener ? { target: scope.target, generation: scope.generation, menuOpener } : null;
    if (menuOpener) swapDialog("workspace-menu", "saved-runner-picker");
    else showDialog("saved-runner-picker", dialogOrigins.get(byId("commands")));
    choices[0].focus();
  }

  function dismissSavedRunnerPicker() {
    const parent = savedRunnerReturn;
    savedRunnerReturn = null;
    if (parent && parent.target === workspaceId() && parent.generation === workspaceGeneration()) {
      swapDialog("saved-runner-picker", "workspace-menu");
      parent.menuOpener.focus();
    } else {
      savedRunnerPicker.close();
    }
  }

  function runSavedTests(scope = workspaceMenuScope(), opener) {
    if (!scope.runners.length) announce("No saved runners are available for this workspace.", true);
    else if (scope.runners.length === 1) {
      if (opener) byId("workspace-menu").close();
      void features().setup.launchSavedRunner(scope.target, scope.generation, scope.runners[0]);
    } else openSavedRunnerPicker(scope, opener);
  }

  on("choose-saved-runners", "click", (event) => runSavedTests(workspaceActionScope, event.currentTarget));
  on("dismiss-saved-runners", "click", dismissSavedRunnerPicker);
  on("saved-runner-picker", "cancel", (event) => {
    event.preventDefault();
    dismissSavedRunnerPicker();
  });
  function navigateChoiceRows(event, selector) {
    if (event.isComposing || event.altKey || event.ctrlKey || event.metaKey ||
        !["ArrowUp", "ArrowDown", "Home", "End"].includes(event.key)) return;
    const rows = [...event.currentTarget.querySelectorAll(selector)]
      .filter((control) => control.getClientRects().length);
    if (!rows.length) return;
    const active = rows.indexOf(document.activeElement);
    const positions = {
      Home: 0,
      End: rows.length - 1,
      ArrowUp: active <= 0 ? rows.length - 1 : active - 1,
      ArrowDown: (active + 1) % rows.length,
    };
    event.preventDefault();
    rows[positions[event.key]].focus();
  }
  for (const dialog of [savedRunnerPicker, workspaceChoicePicker, byId("workspace-menu")]) {
    dialog.addEventListener("keydown", (event) => {
      navigateChoiceRows(event, ".workspace-picker-body button:not(:disabled)");
    });
  }

  function workspaceMenuScope() {
    return {
      target: activeWorkspace()?.id, generation: workspaceGeneration(),
      actions: structuredClone(activeWorkspace()?.manifest?.actions ?? []), runners: structuredClone(currentSavedRunners()),
    };
  }
  function workspaceMenuIsCurrent(scope) {
    return scope?.target && activeWorkspace()?.id === scope.target && workspaceId() === scope.target &&
      workspaceGeneration() === scope.generation;
  }
  byId("workspace-menu").addEventListener("click", (event) => {
    if (!event.target.closest("#workspace-menu-content button") || workspaceMenuIsCurrent(workspaceActionScope)) return;
    event.stopImmediatePropagation();
    event.currentTarget.close();
    announce("The workspace changed. Open Launch again.", true);
  }, { capture: true });

  function openWorkspaceChoice(scope, opener, title, group, hint, rows) {
    const heading = byId("workspace-choice-heading");
    heading.textContent = title;
    heading.dataset.icon = title === "Workspace sessions" ? "split" : "launch";
    byId("workspace-choice-hint").textContent = hint;
    const options = byId("workspace-choice-options");
    options.setAttribute("aria-label", group);
    workspaceChoiceView = { scope, opener };
    options.replaceChildren(...rows.map(([label, run, action]) => button(label, () => {
      if (!workspaceMenuIsCurrent(scope)) {
        workspaceChoicePicker.close();
        announce("The workspace changed. Open Launch again.", true);
        return;
      }
      void run();
    }, action, commandIcons()[action])));
    if (opener) swapDialog("workspace-menu", workspaceChoicePicker.id);
    else showDialog(workspaceChoicePicker.id, dialogOrigins.get(byId("commands")));
    (options.querySelector("button") ?? byId("dismiss-workspace-choice")).focus();
  }

  function dismissWorkspaceChoice() {
    const view = workspaceChoiceView;
    workspaceChoiceView = null;
    if (view?.opener && workspaceMenuIsCurrent(view.scope)) {
      swapDialog(workspaceChoicePicker.id, "workspace-menu");
      view.opener.focus();
    } else {
      workspaceChoicePicker.close();
    }
  }
  on("dismiss-workspace-choice", "click", dismissWorkspaceChoice);
  on("workspace-choice-picker", "cancel", (event) => {
    event.preventDefault();
    dismissWorkspaceChoice();
  });

  async function launchWorkspaceSession(scope, assignment) {
    workspaceChoicePicker.close();
    if (assignment.role === "runner") {
      await features().setup.launchSavedRunner(scope.target, scope.generation, assignment);
      return;
    }
    const canSelect = captureTerminalNavigation(scope.target);
    const { paneSelection } = terminal;
    try {
      const current = activeWorkspace().setup?.find(({ id }) => id === assignment.id);
      if (!features().setup.matchesSavedAssignment(current, assignment)) {
        throw new Error("This saved assignment changed. Open Launch again.");
      }
      const pane = await actionRpc("setup.launch_assignment", {
        workspace_id: scope.target, expected: assignment, ...terminalSize(),
      }, "PaneSpawned");
      await refreshWorkspace(true);
      if (canSelect() && paneSelection === terminal.paneSelection && paneSummary(pane.id)) setPane(pane.id);
      announce("Terminal started.");
    } catch (error) { announce(error.message, true); }
  }

  function openWorkspaceSessions(scope, opener) {
    if (!workspaceMenuIsCurrent(scope)) return;
    const saved = structuredClone(activeWorkspace().setup ?? []);
    const rows = saved.length ? saved.map((assignment) => [
      "Launch " + assignment.name + " · " + assignment.role,
      () => launchWorkspaceSession(scope, assignment), assignment.role === "runner" ? "setup.launch_runner" : "setup.launch_assignment",
    ]) : [["Add terminal", () => openPaneForm(false, null, workspaceChoicePicker.id), "terminal.spawn"]];
    for (const [pane, name] of labeledPanes(activeWorkspace().panes)) {
      if (typeof pane.status === "string") {
        rows.push(["Stop " + name, () => askCloseTerminal(pane.id, workspaceChoicePicker.id, name), "terminal.close"]);
      }
      if (pane.role === "runner" && pane.has_failure_trace) {
        rows.push(["View failure · " + name, () => inspectWorkspaceFailure(scope.target, pane.id, workspaceChoicePicker.id),
          "terminal.failure_trace"]);
      }
    }
    openWorkspaceChoice(scope, opener, "Workspace sessions", "Session choices", "↑↓ choose · Enter confirms · Esc", rows);
  }

  async function runProjectAction(scope, action) {
    workspaceChoicePicker.close();
    const current = activeWorkspace().manifest?.actions?.find(({ id }) => id === action.id);
    if (!current || ["label", "target", "command", "shortcut"].some((key) => current[key] !== action[key])) {
      announce("This project action changed. Open Launch again.", true);
      return;
    }
    try {
      await execute("workspace.run_manifest_action", { workspace_id: scope.target, action_id: action.id });
      await refreshWorkspace(true);
      announce("Project action sent to its terminal.");
    } catch (error) { announce(error.message, true); }
  }

  function openProjectActions(scope, opener) {
    if (!workspaceMenuIsCurrent(scope) || !scope.actions.length) return;
    const rows = scope.actions.map((action) => [action.label, () => runProjectAction(scope, action), "workspace.run_manifest_action"]);
    openWorkspaceChoice(scope, opener, "Project actions", "Project action choices", "↑↓ choose · Enter runs · Esc", rows);
  }

  on("open-workspace-sessions", "click", (event) => openWorkspaceSessions(workspaceActionScope, event.currentTarget));
  on("open-project-actions", "click", (event) => openProjectActions(workspaceActionScope, event.currentTarget));
  on("workspace-menu-settings", "click", () => void features().settings.showSettings(undefined, "workspace-menu"));

  function openWorkspaceActions() {
    if (!activeWorkspace() || byId("workspace-menu").open) return;
    workspaceActionScope = workspaceMenuScope();
    const runner = byId("choose-saved-runners");
    runner.hidden = !workspaceActionScope.runners.length;
    if (workspaceActionScope.runners.length > 1) runner.setAttribute("aria-haspopup", "dialog");
    else runner.removeAttribute("aria-haspopup");
    byId("open-project-actions").hidden = !workspaceActionScope.actions.length;
    showDialog("workspace-menu");
    byId("open-workspace-sessions").focus();
  }
  on("workspace-actions", "click", openWorkspaceActions);
  on("empty-launch", "click", openWorkspaceActions);

  return { currentSavedRunners, runSavedTests, navigateChoiceRows, workspaceMenuScope, openWorkspaceSessions, openProjectActions };
}
