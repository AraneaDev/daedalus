import { readBrowserPreference } from "./workbench-browser-preferences.js";
import { argumentLines, byId, on } from "./workbench-ui.js";

// Checked against DefaultAgent by the embedded asset tests.
const agentPrograms = [
  ["shell", ">", ["interactive-shell"], null],
  ["codex", "X", ["openai-codex"], ["codex"]],
  ["claude", "C", ["claude-code"], ["claude"]],
  ["agy", "A", ["antigravity"], ["agy"]]
];
const agentPresetIds = agentPrograms.map(([id]) => id);

export function createPaneForm({
  terminalTasks, activeWorkspace, workspaceId, workspaceGeneration, features, paneId, menuPane, actionRpc, announce, inDialog, labeledPanes, paneSummary, refreshWorkspace, setPane, showDialog, swapDialog, terminal, terminalMenuIsCurrent, terminalSize,
}) {
  let paneRequest;
  function openPaneForm({ replace = false, reviewedPane = null, from, agentOnly = false, adjacent = false, opener } = {}) {
    if (!activeWorkspace()) return;
    const oldPane = replace ? paneSummary(reviewedPane) : null;
    if (replace && (reviewedPane !== paneId() || oldPane?.role !== "agent")) {
      byId("terminal-menu").close();
      announce("The terminal selection changed. Reopen terminal actions.", true);
      return;
    }
    const assignments = new Map();
    const programs = new Map();
    const focused = agentOnly && !replace && paneSummary()?.role === "agent" ? paneSummary() : null;
    paneRequest = { workspace: activeWorkspace().id, generation: workspaceGeneration(), oldPane: oldPane?.id,
      sibling: paneId(), tasks: terminalTasks.layout(), tab: terminalTasks.active()?.id,
      replacementTarget: focused?.id, selection: terminal.paneSelection, replace, agentOnly, assignments, programs };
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
      if (option.value.startsWith("saved:") || option.value.startsWith("program:")) option.remove();
      const entry = agentPrograms.find(([id]) => id === option.value);
      if (entry && !option.dataset.icon) {
        option.dataset.icon = entry[1];
        option.textContent = entry[1] + " · " + option.textContent;
        option.title = entry[2].join(", ");
      }
    }
    for (const program of activeWorkspace().manifest?.programs ?? []) {
      const value = "program:" + program.id;
      programs.set(value, structuredClone(program));
      const option = new Option(program.icon + " " + program.id + " · " + program.argv[0], value);
      option.title = program.aliases.join(", ");
      presets.add(option);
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
      const entry = agentPrograms.find(([id, , aliases]) => id === preferred || aliases.includes(preferred));
      if (entry) presets.value = entry[0];
    } else if (!replace && paneSummary()) byId("pane-role").value = paneSummary().role;
    if (adjacent) byId("pane-role").value = "agent";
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
    byId("pane-directory").hidden = !paneRequest.tasks || paneRequest.replace || preset !== "shell" ||
      byId("pane-role").value !== "agent" || !!byId("pane-shell").value.trim() || !!byId("pane-env").value.trim();
    byId("pane-cwd").placeholder = paneRequest.sibling ? "Inherit from selected terminal" : "Workspace directory";
    byId("pane-role").disabled = paneRequest?.replace || paneRequest?.agentOnly || Boolean(saved);
  }
  on("task-shell", "click", () => openPaneForm({ adjacent: true }));
  on("pane-role", "change", updatePaneForm);
  on("pane-shell", "input", updatePaneForm);
  on("pane-env", "input", updatePaneForm);
  on("add-terminal", "click", () => openPaneForm());
  on("terminal-add-agent", "click", (event) => openPaneForm({ agentOnly: true, opener: event.currentTarget }));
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
    if (preset.startsWith("program:")) {
      const program = paneRequest.programs.get(preset);
      const current = activeWorkspace().manifest?.programs?.find(({ id }) => id === program?.id);
      if (!current || JSON.stringify(current) !== JSON.stringify(program)) {
        throw new Error("The program changed. Reopen the terminal dialog.");
      }
      return program.argv.slice();
    }
    return agentPrograms.find(([id]) => id === preset)[3].slice();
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
      const adjacent = !byId("pane-directory").hidden;
      if (adjacent && (saved.selection !== terminal.paneSelection || saved.sibling !== paneId() ||
          saved.tasks !== terminalTasks.layout() || saved.tab !== terminalTasks.active()?.id)) {
        throw new Error("Terminal tasks changed. Reopen the terminal dialog to review the selection.");
      }
      if (adjacent && saved.tab && !terminalTasks.canAppendShell()) {
        throw new Error("Split depth limit reached. Flatten task splits before opening a shell.");
      }
      const size = adjacent && saved.tab ? features().taskShellSize(terminalSize) : terminalSize();
      const target = { workspace_id: saved.workspace, ...size };
      const fields = { ...target, command };
      if (saved.replace) fields.old_pane_id = saved.oldPane ?? null;
      else Object.assign(fields, {
        role: saved.agentOnly ? "agent" : byId("pane-role").value,
        shell: byId("pane-shell").value.trim() || null,
        env: parseEnvironment(byId("pane-env").value),
      });
      const plainSavedLaunch = assignment && !saved.replace && !fields.shell && !Object.keys(fields.env).length;
      const cwd = byId("pane-cwd").value || null;
      if (cwd && !adjacent && !assignment) throw new Error("Clear the directory or choose a default Agent shell.");
      const action = adjacent ? "terminal.new_shell" : plainSavedLaunch ? (assignment.role === "runner" ? "setup.launch_runner" : "setup.launch_assignment")
        : saved.replace ? "terminal.replace_agent" : "terminal.spawn";
      const { paneSelection } = terminal;
      const payload = adjacent ? { ...target, sibling: saved.sibling, cwd }
        : plainSavedLaunch ? { ...target, expected: assignment } : fields;
      const pane = await actionRpc(action, payload, "PaneSpawned");
      byId("pane-dialog").close();
      if (adjacent && saved.tab) {
        try {
          await terminalTasks.join(saved.tasks, saved.tab, pane.id);
        } catch (error) {
          await refreshWorkspace(true);
          announce("Shell opened. Check Organize for its location. " + error.message, true);
          return;
        }
      }
      await refreshWorkspace(true);
      if (workspaceId() === saved.workspace && workspaceGeneration() === saved.generation && terminal.paneSelection === paneSelection && paneSummary(pane.id)) {
        setPane(pane.id);
      }
      announce(saved.replace ? "Agent replaced." : "Terminal started.");
    }, saved?.replace ? "Replacing agent…" : "Starting terminal…");
  });

  return { paneRequest: () => paneRequest, openPaneForm, parseEnvironment };
}
