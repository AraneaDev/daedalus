import { button, byId, element, stableList, terminalRunnerLabels } from "./workbench-ui.js";

// The widget name for a runner preset when neither the config nor the pane names one.
const runnerWidgetNames = new Map([["cargo-test", "Workspace tests"], ["cargo-check", "Compiler"]]);

// The footer shows when either of its rows has content: pinned widgets or Cargo shortcuts.
export function syncFooter() {
  byId("workbench-footer").hidden = byId("pinned-widgets").hidden && byId("cargo-shortcuts").hidden;
}

// The active pane's widget summary and the Cargo launch shortcuts in the workbench footer.
export function createPaneFooter({
  actionRpc, announce, captureTerminalNavigation, dialogs, invalidateTerminalNavigation, labeledPanes,
  paneSessionName, paneSummary, refreshWorkspace, renderWidgetStatus, roleLabels, session, setPane, terminalSize,
}) {
  const cargoShortcuts = byId("cargo-shortcuts");
  const pendingCargo = new Set();

  function inferredPanePreset(workspace, pane) {
    if (terminalRunnerLabels.has(pane.launch_preset)) return pane.launch_preset;
    const [program, first, second] = workspace.manifest?.[pane.role + "_command"] ?? [];
    const executable = program?.split(/[/\\]/).at(-1).toLowerCase();
    if (executable !== "cargo" && executable !== "cargo.exe") return null;
    const subcommand = first?.startsWith("+") && first.length > 1 ? second : first;
    const key = "cargo-" + subcommand;
    return terminalRunnerLabels.has(key) ? key : null;
  }

  function paneWidgetSummary(workspace, pane, config, insight) {
    const role = pane?.role;
    if ((role !== "runner" && role !== "service") || config[role + "_enabled"] === false) return null;
    const saved = config[role];
    const defaults = workspace.manifest?.[role + "_widget"];
    const preset = saved?.preset ?? defaults?.preset ?? inferredPanePreset(workspace, pane);
    const name = saved?.label?.trim() || defaults?.label?.trim() || paneSessionName(pane) ||
      terminalRunnerLabels.get(pane.launch_preset) ||
      (runnerWidgetNames.get(preset) ?? roleLabels[role]);
    const exited = typeof pane.status !== "string";
    const code = pane.status?.exited?.code;
    const status = exited ? (code == null ? "Stopped" : code === 0 ? "Completed" : "Failed")
      : { starting: "Starting", idle: "Idle", busy: "Running" }[pane.status];
    const phase = !exited && role === "runner" && insight?.phase &&
      (preset !== "command" || ["Failed", "Passed", "Stopped"].includes(insight.phase))
      ? insight.phase : status;
    const details = [name, phase];
    const extra = [];
    let warnings = 0;
    let failed = 0;
    if (role === "runner") {
      const counts = preset === "command" ? extra : details;
      if (insight?.passed > 0) counts.push(insight.passed + " passed");
      if (insight?.failed > 0) counts.push(insight.failed + " failed");
      failed = preset !== "command" && insight?.failed;
      const showWarnings = saved?.show_warnings ?? defaults?.show_warnings;
      if (showWarnings !== false && insight?.warnings > 0) {
        const inline = preset !== "command" && (showWarnings === true || preset !== "cargo-test");
        (inline ? details : extra).push(insight.warnings + " warnings");
        warnings = inline ? insight.warnings : 0;
      }
    } else {
      const port = workspace.bound_ports?.[0]?.host_port;
      if (!exited && preset !== "command" && port != null) details.push("workspace :" + port);
      if (!exited && insight?.phase && insight.phase !== status) extra.push(insight.phase);
    }
    if ((saved?.show_duration ?? defaults?.show_duration) !== false && insight?.elapsed_secs > 0) {
      details.push(insight.elapsed_secs + "s");
    }
    if (role === "runner" && status === "Failed" && details.length === 2 && !extra.length &&
        config.runner_enabled !== true && ![saved, defaults].some((entry) =>
          entry && Object.values(entry).some((value) => value != null)) &&
        labeledPanes(workspace.panes).some(([candidate, label]) => candidate.id === pane.id && label === name)) {
      return null;
    }
    const level = phase === "Failed" || (!exited && failed) ? "error"
      : warnings ? "warn" : phase === "Completed" || phase === "Passed" ? "ok" : "info";
    return { label: details.join(" · "), level, extra: extra.join(" · ") };
  }

  function renderPaneSummary({ workspace, config, pane, insight }) {
    const parent = byId("pane-widget-summary");
    const summary = paneWidgetSummary(workspace, pane, config, insight);
    const signature = JSON.stringify([pane?.id, summary]);
    const wasOpen = parent.dataset.pane === pane?.id && Boolean(parent.querySelector("details[open]"));
    parent.dataset.pane = pane?.id ?? "";
    parent.hidden = !summary;
    stableList(parent, signature, () => {
      if (!summary) return [];
      const status = renderWidgetStatus(summary.label, summary.level);
      if (!summary.extra) return [status];
      const details = element("details");
      details.open = wasOpen;
      details.append(element("summary", "Run details"), element("p", summary.extra));
      return [status, details];
    }, "summary", byId("terminal-capture"));
  }

  function syncCargoPending() {
    for (const control of cargoShortcuts.querySelectorAll("button")) {
      if (pendingCargo.has(control.dataset.cargoLaunch)) control.setAttribute("aria-disabled", "true");
      else control.removeAttribute("aria-disabled");
    }
  }

  function renderCargoShortcuts(workspace, config) {
    const generation = session.workspaceGeneration;
    const commands = workspace?.project?.tools?.some((tool) => tool.toLowerCase() === "cargo")
      ? [...terminalRunnerLabels].map(([preset, label]) => [preset.replace(/^cargo-/, ""), label])
        .filter(([command]) => !config["hide_cargo_" + command])
      : [];
    cargoShortcuts.hidden = !commands.length;
    syncFooter();
    const signature = JSON.stringify([workspace?.id, generation, commands]);
    stableList(cargoShortcuts, signature, () => commands.map(([command, label]) => {
      const key = generation + ":" + workspace.id + ":" + command;
      const control = button(label, () => void launchCargo(workspace.id, generation, command, label, key), "terminal.spawn");
      control.dataset.cargoLaunch = key;
      return control;
    }), "button", session.paneId ? byId("terminal-capture") : byId("toggle-workspaces"));
    syncCargoPending();
  }

  async function launchCargo(workspace, generation, command, label, key) {
    if (workspace !== session.workspaceId || workspace !== session.activeWorkspace?.id ||
        generation !== session.workspaceGeneration || pendingCargo.has(key)) return;
    invalidateTerminalNavigation();
    const canSelect = captureTerminalNavigation(workspace);
    const canPublish = () => canSelect() && !dialogs.some((dialog) => dialog.open) && byId("agent-board").hidden;
    pendingCargo.add(key);
    syncCargoPending();
    try {
      const pane = await actionRpc("terminal.spawn", {
        workspace_id: workspace, role: "runner", command: ["cargo", command], shell: null, env: {}, ...terminalSize(),
      }, "PaneSpawned");
      if (workspace === session.workspaceId) await refreshWorkspace(true);
      if (canPublish()) {
        if (paneSummary(pane.id)) setPane(pane.id);
        announce(label + " started.");
      }
    } catch (error) {
      if (canPublish()) announce(error.message, true);
    } finally {
      pendingCargo.delete(key);
      syncCargoPending();
    }
  }
  return { renderCargoShortcuts, renderPaneSummary };
}
