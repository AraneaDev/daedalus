import { imageTabId } from "./workbench-image-preview.js";
import { button, byId, element, on } from "./workbench-ui.js";

export function createCommandPalette({
  activeWorkspace, paneId, features, capture, closeSelectedTerminal, currentSavedRunners, dialogs, focusTerminalCapture, imagePreview, openPaneForm, openProjectActions, openWorkspaceSessions, paneSummary, refreshAll, runSavedTests, selectTerminalTab, showDiagnostics, showDialog, showFailure, showTerminalMenu, toggleSearch, toggleTheme, workspaceMenuScope,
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

  function renderCommands() {
    const query = commandQuery.value.trim().toLowerCase();
    const terminalView = !byId("terminals-view").hidden;
    const hasWorkspace = Boolean(activeWorkspace());
    const hasTerminal = terminalView && Boolean(paneId());
    const groups = {
      Workspace: [
        ["Terminals", () => byId("back-to-terminals").click(), !terminalView, null, "back to terminal", "terminal-actions"],
        ["New workspace", features().setup.askWorkspace, true, "workspace.create_manual"],
        ["Workspace settings", () => byId("open-settings").click(), true, "settings.get"],
        ["Agent Board", () => byId("open-board").click(), hasWorkspace, "agent.board"],
        ["Refresh workspace", refreshAll, true, "workspace.state"],
        ["Sharing", () => byId("open-sharing").click(), true, "sharing.repo_status"],
        ["Activity", () => byId("open-activity").click(), hasWorkspace, "workspace.activity", "workspace activity"],
        ["Workspace actions", () => byId("workspace-actions").click(), hasWorkspace, null, "", "launch"],
        ["Launch or stop sessions", () => openWorkspaceSessions(workspaceMenuScope()), hasWorkspace, null, "", "split"],
        ["Run saved tests", runSavedTests, currentSavedRunners().length > 0, "setup.launch_runner", "run tests saved runners"],
        ["Project actions", () => openProjectActions(workspaceMenuScope()), Boolean(activeWorkspace()?.manifest?.actions?.length), null, "", "launch"],
      ],
      Terminal: [
        ["Search terminal", () => toggleSearch(true), hasTerminal, "terminal.search", "find terminal text", undefined, "F"],
        ["Add terminal", () => openPaneForm(), hasWorkspace, "terminal.spawn"],
        ["Focus terminal", focusTerminalCapture, hasTerminal, "terminal.send_bytes"],
        ["Show image preview", () => {
          selectTerminalTab(imageTabId);
          byId("terminals").querySelector('[aria-current="true"]')?.focus({ preventScroll: true });
        }, terminalView && imagePreview.tab() != null, null, "", "image"],
        ["Terminal actions", showTerminalMenu, hasTerminal, null, "", "terminal-actions"],
        ["Inspect runner failure", showFailure, terminalView && paneSummary()?.role === "runner", "terminal.failure_trace"],
        ["Close terminal", closeSelectedTerminal, hasTerminal && !imagePreview.selected(),
          "terminal.close", "", undefined, "Shift+X", "Stops the selected terminal process after confirmation."],
        ["Close image preview", closeSelectedTerminal, hasTerminal && imagePreview.selected(), null, "close terminal", "close", "Shift+X"],
      ],
      App: [
        [byId("theme-tooltip").textContent, toggleTheme, true, null, "change theme", byId("theme").dataset.icon],
        ["Diagnostics", showDiagnostics, true, "session.inspect"],
      ],
    };
    const order = hasTerminal ? ["Terminal", "Workspace", "App"] : ["Workspace", "Terminal", "App"];
    const matchedGroups = order.map((group) => [group, groups[group].filter(([label, , available, , keywords = ""]) =>
      available && `${label} ${keywords}`.toLowerCase().includes(query))])
      .filter(([, matches]) => matches.length);
    const signature = JSON.stringify(matchedGroups.map(([group, matches]) => [group, matches.map(([label]) => label)]));
    const paneChanged = renderedCommandPane !== paneId();
    if (signature === renderedCommandSignature && !paneChanged) return;
    renderedCommandSignature = signature;
    renderedCommandPane = paneId();

    const focused = document.activeElement;
    const focusedCommand = commandResults.contains(focused) ? focused.dataset.command : null;
    let nextFocus;
    let first = true;
    const sections = matchedGroups.map(([group, matches]) => {
      const section = element("div");
      section.className = "command-group";
      section.setAttribute("role", "group");
      section.setAttribute("aria-label", group);
      const heading = element("div", group);
      heading.className = "command-group-heading";
      heading.setAttribute("aria-hidden", "true");
      section.append(heading);
      for (const [label, run, , action, , icon = commandIcons[action], shortcut, description] of matches) {
        const row = button(label, () => { commands.close(); void run(); }, action, icon);
        row.dataset.command = label;
        if (first) row.dataset.firstCommand = "";
        first = false;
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
        if (label === focusedCommand && !(paneChanged && group === "Terminal")) nextFocus = row;
        section.append(row);
      }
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
        event.ctrlKey === event.metaKey || event.key.toLowerCase() !== "x" ||
        !paneId() || byId("terminals-view").hidden) return;
    const target = event.target;
    if (dialogs.some((dialog) => dialog.open) ||
        (target !== capture && target instanceof Element && target.closest("input, textarea, select, [contenteditable]"))) return;
    event.preventDefault();
    event.stopPropagation();
    if (!event.repeat) closeSelectedTerminal();
  }, { capture: true });

  document.addEventListener("keydown", (event) => {
    if (event.isComposing) return;
    if (event.key.toLowerCase() === "k" && (event.ctrlKey || event.metaKey) && !event.altKey &&
        (event.target !== capture || event.metaKey || event.shiftKey)) {
      event.preventDefault();
      if (!event.repeat) toggleCommands();
    }
  });

  return { commandIcons };
}
