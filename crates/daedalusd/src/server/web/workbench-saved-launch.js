import {
  actionRpc, announce, captureTerminalNavigation, execute, paneSummary, refreshWorkspace, roleLabels, rpc, session,
  setPane, terminalSize,
} from "./workbench.js";

const initialSize = { cols: 120, rows: 40 };
function provisionOptions(agent = "shell", launchProjectCommands = false) {
  return { agent, ...initialSize, launch_project_commands: launchProjectCommands };
}
function reportProvision(result, success) {
  const failed = result.outcomes.filter(({ state }) => state === "failed");
  const fallback = result.outcomes.filter(({ state }) => state === "started_fallback_shell");
  if (failed.length) announce("Could not start " + failed.map(({ role }) => roleLabels[role]).join(", ") + ". Use Start default terminals to retry.", true);
  else if (fallback.length) announce(success + " A shell was started for " + fallback.map(({ role }) => roleLabels[role]).join(", ") + ".");
  else announce(success);
}

function setupInspection(root, executables) {
  return execute("setup.inspect", { root_dir: root, executables }).then((result) => rpc(result, "SetupInspection"));
}

function matchesSavedAssignment(current, reviewed) {
  return Boolean(current && reviewed && current.id === reviewed.id && current.name === reviewed.name &&
    current.role === reviewed.role && current.argv.length === reviewed.argv.length &&
    current.argv.every((arg, index) => arg === reviewed.argv[index]));
}

async function launchSavedRunner(target, generation, assignment) {
  if (session.activeWorkspace?.id !== target || session.workspaceId !== target || session.workspaceGeneration !== generation) {
    announce("The workspace changed. Open Launch again.", true);
    return;
  }
  const current = session.activeWorkspace.setup?.find(({ id }) => id === assignment.id);
  if (current?.role !== "runner" || !matchesSavedAssignment(current, assignment)) {
    announce("This saved runner changed. Open Launch again.", true);
    return;
  }
  const canSelect = captureTerminalNavigation(target);
  try {
    const pane = await actionRpc("setup.launch_runner", {
      workspace_id: target, expected: assignment, ...terminalSize(),
    }, "PaneSpawned");
    await refreshWorkspace(true);
    if (canSelect() && paneSummary(pane.id)) setPane(pane.id);
    announce("Saved tests started.");
  } catch (error) {
    announce(error.message, true);
  }
}

export {
  initialSize, launchSavedRunner, matchesSavedAssignment, provisionOptions, reportProvision, setupInspection,
};
