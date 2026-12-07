import { readBrowserPreference } from "./workbench-browser-preferences.js";
import { argumentLines, byId, on } from "./workbench-ui.js";

const agentPresetIds = ["shell", "codex", "claude", "agy"];

export function createPaneForm({
  activeWorkspace, workspaceId, workspaceGeneration, features, paneId, menuPane, actionRpc, announce, inDialog, labeledPanes, paneSummary, refreshWorkspace, setPane, showDialog, swapDialog, terminal, terminalMenuIsCurrent, terminalSize,
}) {
  let paneRequest;
  function openPaneForm({ replace = false, reviewedPane = null, from, agentOnly = false, opener } = {}) {
    if (!activeWorkspace()) return;
    const oldPane = replace ? paneSummary(reviewedPane) : null;
    if (replace && (reviewedPane !== paneId() || oldPane?.role !== "agent")) {
      byId("terminal-menu").close();
      announce("The terminal selection changed. Reopen terminal actions.", true);
      return;
    }
    const assignments = new Map();
    const focused = agentOnly && !replace && paneSummary()?.role === "agent" ? paneSummary() : null;
    paneRequest = { workspace: activeWorkspace().id, generation: workspaceGeneration(), oldPane: oldPane?.id,
      replacementTarget: focused?.id, selection: terminal.paneSelection, replace, agentOnly, assignments };
    byId("pane-dialog-heading").textContent = replace ? "Replace agent" : agentOnly ? "Add agent" : "Add terminal";
    byId("pane-form").reset();
    byId("pane-role").closest(".workspace-composer-field").hidden = replace || agentOnly;
    const reviewed = oldPane ?? focused;
    const name = reviewed && (labeledPanes(activeWorkspace().panes).find(([pane]) => pane.id === reviewed.id)?.[1] ?? "Agent");
    const dialog = byId("pane-dialog");
    byId("pane-replacement-review").hidden = !reviewed;
    const action = byId("replace-focused-terminal");
    action.hidden = !focused;
    if (focused) action.textContent = "Replace focused terminal · " + name;
    byId("pane-replacement-impact").textContent = reviewed ? typeof reviewed.status === "string"
      ? "Replacing stops " + name + "’s process." : name + " has already exited." : "";
    if (reviewed) dialog.setAttribute("aria-describedby", "pane-replacement-impact");
    else dialog.removeAttribute("aria-describedby");
    byId("start-terminal").textContent = replace ? "Replace terminal" : "Start terminal";
    byId("pane-advanced").hidden = replace;
    byId("pane-form").dataset.agentAction = replace ? "terminal.replace_agent" : "terminal.spawn";
    byId("pane-status").textContent = "";
    const presets = byId("pane-preset");
    for (const option of [...presets.options]) {
      if (option.value.startsWith("saved:")) option.remove();
    }
    for (const assignment of activeWorkspace().setup ?? []) {
      if ((replace || agentOnly) && assignment.role !== "agent") continue;
      const value = "saved:" + assignment.id;
      assignments.set(value, structuredClone(assignment));
      presets.add(new Option(assignment.name + " · Saved", value));
    }
    if (agentOnly) {
      byId("pane-role").value = "agent";
      const preferred = readBrowserPreference("default-agent", "shell");
      if (agentPresetIds.includes(preferred)) presets.value = preferred;
    } else if (!replace && paneSummary()) byId("pane-role").value = paneSummary().role;
    if (replace && agentPresetIds.includes(oldPane?.launch_preset)) presets.value = oldPane.launch_preset;
    updatePaneForm();
    if (replace && dialog.open) presets.focus();
    else if (replace) swapDialog("terminal-menu", "pane-dialog");
    else if (from) swapDialog(from, "pane-dialog");
    else showDialog("pane-dialog", opener);
  }
  function updatePaneForm() {
    const preset = byId("pane-preset").value;
    byId("pane-custom").hidden = preset !== "custom";
    byId("pane-command").required = preset === "custom";
    const saved = paneRequest?.assignments.get(preset);
    if (saved) byId("pane-role").value = saved.role;
    byId("pane-role").disabled = paneRequest?.replace || paneRequest?.agentOnly || Boolean(saved);
  }
  on("add-terminal", "click", () => openPaneForm());
  for (const id of ["terminal-add-agent", "board-start-agent"]) {
    on(id, "click", (event) => openPaneForm({ agentOnly: true, opener: event.currentTarget }));
  }
  document.addEventListener("workbench:board-open-agent", ({ detail: opener }) => {
    if (opener instanceof HTMLButtonElement && opener.closest("#agent-board") && opener.getClientRects().length) {
      openPaneForm({ agentOnly: true, opener });
    }
  });
  on("replace-agent", "click", () => openPaneForm({ replace: true, reviewedPane: terminalMenuIsCurrent() ? menuPane() : null }));
  on("replace-focused-terminal", "click", () => {
    const previous = paneRequest;
    if (!previous?.replacementTarget || previous.selection !== terminal.paneSelection ||
        previous.replacementTarget !== paneId() || previous.workspace !== workspaceId() || previous.generation !== workspaceGeneration()) {
      byId("pane-status").textContent = "The terminal selection changed. Reopen the dialog to continue.";
      return;
    }
    openPaneForm({ replace: true, reviewedPane: previous.replacementTarget });
  });
  on("pane-preset", "change", updatePaneForm);
  function launchCommand(preset, reviewed) {
    if (preset === "shell") return null;
    if (preset === "custom") return [byId("pane-command").value.trim(), ...argumentLines(byId("pane-arguments").value)];
    if (preset.startsWith("saved:")) {
      const current = activeWorkspace().setup?.find(({ id }) => id === reviewed?.id);
      if (!features().setup.matchesSavedAssignment(current, reviewed)) {
        throw new Error("This saved assignment changed. Reopen the terminal dialog.");
      }
      if (reviewed.role === "agent" && /^manifest-agent-*$/.test(reviewed.id) &&
          reviewed.argv.length === 1 && reviewed.argv[0].toLowerCase() === "shell") return null;
      return reviewed.argv;
    }
    return [preset];
  }
  function parseEnvironment(value) {
    const env = Object.create(null);
    for (const line of value.split("\n")) {
      if (!line.trim()) continue;
      const delimiter = line.indexOf("=");
      if (delimiter < 1 || !/^[a-z_][a-z_0-9]*$/i.test(line.slice(0, delimiter))) {
        throw new Error("Enter each environment variable as NAME=value.");
      }
      env[line.slice(0, delimiter)] = line.slice(delimiter + 1);
    }
    return env;
  }
  on("pane-form", "submit", (event) => {
    event.preventDefault();
    const saved = paneRequest;
    void inDialog("pane-dialog", "pane-status", event.submitter, async () => {
      if (!saved || saved.workspace !== workspaceId() || saved.generation !== workspaceGeneration() ||
          (saved.replace && (saved.oldPane !== paneId() || saved.selection !== terminal.paneSelection || paneSummary(saved.oldPane)?.role !== "agent"))) {
        throw new Error("The terminal selection changed. Reopen the dialog to continue.");
      }
      const preset = byId("pane-preset").value;
      const assignment = saved.assignments.get(preset);
      const command = launchCommand(preset, assignment);
      const target = { workspace_id: saved.workspace, ...terminalSize() };
      const fields = { ...target, command };
      if (saved.replace) fields.old_pane_id = saved.oldPane ?? null;
      else Object.assign(fields, {
        role: saved.agentOnly ? "agent" : byId("pane-role").value,
        shell: byId("pane-shell").value.trim() || null,
        env: parseEnvironment(byId("pane-env").value),
      });
      const plainSavedLaunch = assignment && !saved.replace && !fields.shell && !Object.keys(fields.env).length;
      const action = plainSavedLaunch ? (assignment.role === "runner" ? "setup.launch_runner" : "setup.launch_assignment")
        : saved.replace ? "terminal.replace_agent" : "terminal.spawn";
      const { paneSelection } = terminal;
      const pane = await actionRpc(action, plainSavedLaunch ? { ...target, expected: assignment } : fields, "PaneSpawned");
      byId("pane-dialog").close();
      await refreshWorkspace(true);
      if (workspaceId() === saved.workspace && workspaceGeneration() === saved.generation && terminal.paneSelection === paneSelection && paneSummary(pane.id)) {
        setPane(pane.id);
      }
      announce(saved.replace ? "Agent replaced." : "Terminal started.");
    }, saved?.replace ? "Replacing agent…" : "Starting terminal…");
  });

  return { paneRequest: () => paneRequest, openPaneForm, parseEnvironment };
}
