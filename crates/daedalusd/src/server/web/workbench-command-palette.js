import { personal } from "./workbench-personalization.js";
import { imageTabId } from "./workbench-image-preview.js";
import { button, byId, element, on } from "./workbench-ui.js";
import { movedProjectOrder } from "./workbench-workspace-rail-model.js";

export function createCommandPalette({
  activeWorkspace, announce, execute, paneId, features, capture, closeSelectedTerminal, currentSavedRunners, dialogs, focusTerminalCapture, imagePreview, inDialog, openPaneForm, openProjectActions, openWorkspaceSessions, paneSummary, refreshAll, runSavedTests, selectTerminalTab, showDiagnostics, showDialog, showFailure, showTerminalMenu, sidebarWorkspaces, toggleSearch, toggleTheme, workspaceLabel, workspaceMenuScope,
}) {
  const commands = byId("commands");
  const commandQuery = byId("command-query");
  const commandResults = byId("command-results");
  const commandIcons = {
    "workspace.create_manual": "folder",
    "workspace.state": "refresh",
    "settings.get": "settings",
    "session.inspect": "activity",
    "sharing.repo_status": "sharing",
    "agent.board": "board",
    "workspace.activity": "history",
    "workspace.run_manifest_action": "launch",
    "setup.launch_runner": "launch",
    "setup.launch_assignment": "launch",
    "terminal.spawn": "launch",
    "terminal.send_bytes": "focus",
    "terminal.failure_trace": "warning",
    "terminal.search": "search",
    "terminal.close": "warning",
  };
  const commandPrimaryModifier = /mac/i.test(navigator.userAgentData?.platform || navigator.platform)
    ? { visible: "Cmd", accessible: "Meta" }
    : { visible: "Ctrl", accessible: "Control" };
  let renderedCommandSignature = "";
  let renderedCommandPane;

  const command = (label, run, available, action, extra = {}) => ({ label, run, available, action, ...extra });

  const runningTerminals = (workspace) => (workspace?.panes ?? []).filter(({ status }) => !status?.exited).length;
  const runningContainers = (workspace) =>
    (workspace?.containers ?? []).filter(({ state }) => state?.toLowerCase() === "running").length;
  // Like the desktop: Stop applies while terminals or Compose containers are running.
  const stoppable = (workspace) => runningTerminals(workspace) > 0 || runningContainers(workspace) > 0;

  // Stop asks first, like the desktop: Cancel is focused, so Enter alone never stops anything.
  let stoppingWorkspace;
  function askStopWorkspace(workspace) {
    if (!workspace || !stoppable(workspace)) return;
    stoppingWorkspace = workspace.id;
    const count = runningTerminals(workspace);
    const terminals = count === 1 ? "1 running terminal" : count + " running terminals";
    const containerCount = runningContainers(workspace);
    const containers = containerCount === 1 ? "1 running container" : containerCount + " running containers";
    byId("stop-workspace-heading").textContent =
      "Stop " + workspaceLabel(workspace, [...sidebarWorkspaces().values()]) + "?";
    const kept = "Containers and volumes are kept. Stop deletes recovery entries and saved history.";
    byId("stop-workspace-summary").textContent = !workspace.compose_project_name
      ? (count ? "This stops " + terminals + ". Stop deletes recovery entries and saved history." : "Stop deletes recovery entries and saved history.")
      : count ? "This stops " + terminals + " and runs docker compose stop. " + kept
        : "This runs docker compose stop for " + containers + ". " + kept;
    byId("stop-workspace-status").textContent = "";
    showDialog("confirm-stop-workspace");
  }
  // The confirmation retires once stopping no longer applies to the workspace it names.
  document.addEventListener("workbench:workspace", ({ detail }) => {
    const dialog = byId("confirm-stop-workspace");
    if (!dialog.open || dialog.dataset.busy) return;
    if (detail?.id !== stoppingWorkspace || !stoppable(detail)) dialog.close();
  });
  on("confirm-stop-workspace", "keydown", (event) => {
    if (event.isComposing || event.altKey || event.ctrlKey || event.metaKey ||
        !event.target.matches(".dialog-actions button") || !["ArrowLeft", "ArrowRight"].includes(event.key)) return;
    const target = event.key === "ArrowLeft" ? event.currentTarget.querySelector("[data-close]") : byId("submit-stop-workspace");
    if (target.disabled) return;
    event.preventDefault();
    target.focus();
  });
  on("submit-stop-workspace", "click", (event) => {
    const workspaceId = stoppingWorkspace;
    void inDialog("confirm-stop-workspace", "stop-workspace-status", event.currentTarget, async () => {
      if (activeWorkspace()?.id !== workspaceId) throw new Error("The active workspace changed. Open Stop workspace again.");
      await execute("workspace.stop", { workspace_id: workspaceId });
      byId("confirm-stop-workspace").close();
      announce("Workspace stopped.");
      await refreshAll();
    }, "Stopping workspace…");
  });

  // Stop keeps the workspace listed with its containers; Start brings both back. Every window
  // learns the new state from the workspace list.
  function workspacePower() {
    const workspace = activeWorkspace();
    const connected = byId("empty-state").dataset.kind !== "unavailable";
    const running = runningTerminals(workspace) > 0;
    // Like the desktop: a workspace whose terminals are all gone or exited can start again.
    const startable = Boolean(workspace) && (workspace.stopped || (!running && !workspace.default_panes_pending));
    const stop = () => askStopWorkspace(workspace);
    const start = async () => {
      const { provisionOptions, reportProvision } = features().setup;
      try {
        const result = await execute("workspace.start", { workspace_id: workspace.id, options: provisionOptions("shell", true) });
        await refreshAll();
        reportProvision(result, "Workspace started.");
      } catch (error) {
        announce(error.message, true);
      }
    };
    return [
      command("Stop workspace", stop, connected && stoppable(workspace), "workspace.stop",
        { keywords: "docker compose stop containers terminals", icon: "interrupt",
          description: "Stops the terminals and Compose containers of this workspace after confirmation." }),
      command("Start workspace", start, connected && startable, "workspace.start",
        { keywords: "docker compose start containers terminals", icon: "launch" }),
    ];
  }

  // The daemon keeps the order and every window reads it back from the workspace list.
  function moveProject(up) {
    const connected = byId("empty-state").dataset.kind !== "unavailable";
    const repositories = connected && movedProjectOrder([...sidebarWorkspaces().values()], activeWorkspace()?.id, up);
    const run = async () => {
      try {
        await execute("workspace.set_project_order", { repositories });
        await refreshAll();
      } catch (error) {
        announce(error.message, true);
      }
    };
    return command(up ? "Move project up" : "Move project down", run, Boolean(repositories), "workspace.set_project_order",
      { icon: up ? "chevron-up" : "chevron-down" });
  }

  function commandGroups({ terminalView, hasWorkspace, hasTerminal }) {
    return {
      Workspace: [
        command("Terminals", () => byId("back-to-terminals").click(), !terminalView, null, { keywords: "back to terminal", icon: "terminal-actions" }),
        command("New workspace", features().setup.askWorkspace, true, "workspace.create_manual"),
        command("Workspace settings", () => byId("open-settings").click(), true, "settings.get"),
        command("Agent inbox", features().openInbox, true, null, { icon: "board", keywords: "waiting pending review approvals" }),
        command("Next agent", () => features().jumpAgent("next"), hasWorkspace, null, { icon: "board" }),
        command("Previous agent", () => features().jumpAgent("previous"), hasWorkspace, null, { icon: "board" }),
        command("Agent Board", () => byId("open-board").click(), hasWorkspace, "agent.board"),
        // Start a team or Add agents to the team, Add an agent and Stop team, as the board's team allows.
        ...(features().board.teamCommands?.() ?? []).map(({ label, run, available, action, icon }) =>
          command(label, run, available, action, { icon })),
        command("Refresh workspace", refreshAll, true, "workspace.state"),
        command("Sharing", () => byId("open-sharing").click(), true, "sharing.repo_status"),
        command("Activity", () => byId("open-activity").click(), hasWorkspace, "workspace.activity", { keywords: "workspace activity" }),
        command("Workspace actions", () => byId("workspace-actions").click(), hasWorkspace, null, { icon: "launch" }),
        command("Launch or stop sessions", () => openWorkspaceSessions(workspaceMenuScope()), hasWorkspace, null, { icon: "split" }),
        command("Run saved tests", runSavedTests, currentSavedRunners().length > 0, "setup.launch_runner", { keywords: "run tests saved runners" }),
        ...workspacePower(),
        moveProject(true),
        moveProject(false),
        command("Project actions", () => openProjectActions(workspaceMenuScope()), Boolean(activeWorkspace()?.manifest?.actions?.length), null, { icon: "launch" }),
      ],
      Terminal: [
        command("Search terminal", () => toggleSearch({ open: true }), hasTerminal, "terminal.search", { keywords: "find terminal text", shortcut: "F" }),
        command("Add terminal", () => openPaneForm(), hasWorkspace, "terminal.spawn"),
        command("Focus terminal", focusTerminalCapture, hasTerminal, "terminal.send_bytes"),
        command("Show image preview", () => {
          selectTerminalTab(imageTabId);
          byId("terminals").querySelector('[aria-current="true"]')?.focus({ preventScroll: true });
        }, terminalView && imagePreview.tab() != null, null, { icon: "image" }),
        command("Terminal actions", showTerminalMenu, hasTerminal, null, { icon: "terminal-actions" }),
        command("Inspect runner failure", showFailure, terminalView && paneSummary()?.role === "runner", "terminal.failure_trace"),
        command("Close terminal", closeSelectedTerminal, hasTerminal && !imagePreview.selected(), "terminal.close",
          { shortcut: "Shift+" + personal.keys.close.toUpperCase(), description: "Stops the selected terminal process after confirmation." }),
        command("Close image preview", closeSelectedTerminal, hasTerminal && imagePreview.selected(), null,
          { keywords: "close terminal", icon: "close", shortcut: "Shift+" + personal.keys.close.toUpperCase() }),
      ],
      App: [
        command(byId("theme-tooltip").textContent, toggleTheme, true, null, { keywords: "change theme", icon: byId("theme").dataset.icon }),
        command("Diagnostics", showDiagnostics, true, "session.inspect"),
      ],
    };
  }

  // One group's rows. `focusLabel` names the row that should take focus back, if any.
  function commandSection(group, matches, { first, focusLabel }) {
    const section = element("div");
    section.className = "command-group";
    section.setAttribute("role", "group");
    section.setAttribute("aria-label", group);
    const heading = element("div", group);
    heading.className = "command-group-heading";
    heading.setAttribute("aria-hidden", "true");
    section.append(heading);
    let focusRow;
    for (const [index, { label, run, action, icon = commandIcons[action], shortcut, description }] of matches.entries()) {
      const row = button(label, () => { commands.close(); void run(); }, action, icon);
      row.dataset.command = label;
      if (first && index === 0) row.dataset.firstCommand = "";
      if (shortcut) {
        row.setAttribute("aria-keyshortcuts", commandPrimaryModifier.accessible + "+" + shortcut);
        const key = element("kbd", commandPrimaryModifier.visible + "+" + shortcut);
        key.setAttribute("aria-hidden", "true");
        row.append(key);
      }
      if (description) {
        row.classList.add("command-danger");
        row.setAttribute("aria-description", description);
      }
      if (label === focusLabel) focusRow = row;
      section.append(row);
    }
    return { section, focusRow };
  }

  function renderCommands() {
    const query = commandQuery.value.trim().toLowerCase();
    const terminalView = !byId("terminals-view").hidden;
    const hasWorkspace = Boolean(activeWorkspace());
    const hasTerminal = terminalView && Boolean(paneId());
    const groups = commandGroups({ terminalView, hasWorkspace, hasTerminal });
    if (hasWorkspace && /^agent [1-9][0-9]*$/.test(query)) {
      const index = Number(query.slice(6));
      groups.Workspace.push(command("Agent " + index, () => features().jumpAgent(index), true, null, { icon: "board" }));
    }
    const order = hasTerminal ? ["Terminal", "Workspace", "App"] : ["Workspace", "Terminal", "App"];
    const matchedGroups = matchCommands(groups, order, query);
    const signature = JSON.stringify(matchedGroups.map(([group, matches]) => [group, matches.map(({ label }) => label)]));
    const paneChanged = renderedCommandPane !== paneId();
    if (signature === renderedCommandSignature && !paneChanged) return;
    renderedCommandSignature = signature;
    renderedCommandPane = paneId();

    const focused = document.activeElement;
    const focusedCommand = commandResults.contains(focused) ? focused.dataset.command : null;
    let nextFocus;
    const sections = matchedGroups.map(([group, matches], index) => {
      const focusLabel = paneChanged && group === "Terminal" ? null : focusedCommand;
      const { section, focusRow } = commandSection(group, matches, { first: index === 0, focusLabel });
      if (focusRow) nextFocus = focusRow;
      return section;
    });
    const scrollTop = commandResults.scrollTop;
    commandResults.replaceChildren(...(sections.length ? sections : [element("p", "No matching commands.")]));
    if (focusedCommand) (nextFocus || commandQuery).focus({ preventScroll: true });
    commandResults.scrollTop = nextFocus ? scrollTop : 0;
  }

  for (const event of ["workbench:pane", "workbench:view", "workbench:workspace",
    "workbench:theme", "workbench:workspace-pending", "workbench:workspace-unavailable"]) {
    document.addEventListener(event, () => { if (commands.open) renderCommands(); });
  }

  function toggleCommands() {
    if (commands.open) {
      commands.close();
      return;
    }
    if (dialogs.some((dialog) => dialog.open)) return;
    commandQuery.value = "";
    renderCommands();
    commandResults.scrollTop = 0;
    showDialog("commands");
  }

  on("open-commands", "click", toggleCommands);
  on("dismiss-commands", "click", () => commands.close());
  on("command-query", "input", renderCommands);
  on("commands", "keydown", (event) => {
    if (event.isComposing) return;
    if (event.key === "Escape") {
      event.preventDefault();
      commands.close();
      return;
    }
    const matches = [...commandResults.querySelectorAll("button")];
    if (!matches.length) return;
    const index = matches.indexOf(document.activeElement);
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const direction = event.key === "ArrowDown" ? 1 : -1;
      matches[index < 0 ? (direction > 0 ? 0 : matches.length - 1) : (index + direction + matches.length) % matches.length].focus();
    } else if (event.key === "Enter" && document.activeElement === commandQuery) {
      event.preventDefault();
      matches[0].click();
    }
  });
  document.addEventListener("keydown", (event) => {
    if (event.isComposing || event.keyCode === 229 || !event.shiftKey || event.altKey ||
        event.ctrlKey === event.metaKey) return;
    const key = event.key.toLowerCase();
    const target = event.target;
    if (key === personal.keys.commands && commands.open) {
      event.preventDefault();
      if (!event.repeat) toggleCommands();
      return;
    }
    if (dialogs.some((dialog) => dialog.open) ||
        (target !== capture && target instanceof Element && target.closest("input, textarea, select, [contenteditable]"))) return;
    const actions = {
      commands: toggleCommands, close: closeSelectedTerminal, find: () => toggleSearch({ open: true }),
      zoom: () => { if (!byId("toggle-split").parentElement.hidden) byId("toggle-split").click(); },
      actions: showTerminalMenu,
    };
    const action = Object.keys(actions).find((name) => personal.keys[name] === key);
    if (!action || (action !== "commands" && (!paneId() || byId("terminals-view").hidden))) return;
    event.preventDefault();
    event.stopPropagation();
    if (!event.repeat) actions[action]();
  }, { capture: true });

  document.addEventListener("keydown", (event) => {
    if (event.isComposing) return;
    if (!event.shiftKey && event.key.toLowerCase() === "k" && (event.ctrlKey || event.metaKey) && !event.altKey &&
        (event.target !== capture || event.metaKey || event.shiftKey)) {
      event.preventDefault();
      if (!event.repeat) toggleCommands();
    }
  });

  return { commandIcons };
}

// The available commands whose label or keywords contain `query`, as [group, matches] in `order`; empty groups dropped.
function matchCommands(groups, order, query) {
  return order.map((group) => [group, groups[group].filter(({ label, available, keywords = "" }) =>
    available && `${label} ${keywords}`.toLowerCase().includes(query))])
    .filter(([, matches]) => matches.length);
}
