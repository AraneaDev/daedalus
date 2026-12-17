import { byId, on } from "./workbench-ui.js";

export function createTerminalMenu({
  supportsImage, paneId, workspaceId, workspaceGeneration, activeWorkspace, features, announce, capture, captureTerminalNavigation, execute, followLiveForInput, inDialog, labeledPanes, navigateChoiceRows, paneSummary, pollTerminal, refreshWorkspace, selectedTerminalText, showDialog, swapDialog, terminal, terminalInput,
}) {
  let menuPane;
  let menuNavigation;
  let menuSelection;
  let sendRightClick;
  let terminalMenuOpening = 0;
  function terminalMenuIsCurrent() {
    return byId("terminal-menu").open && paneId() === menuPane && menuNavigation?.() && Boolean(paneSummary());
  }

  function rejectStaleTerminalMenu() {
    if (terminalMenuIsCurrent()) return false;
    byId("terminal-menu").close();
    announce("The terminal selection changed. Open Terminal actions again.", true);
    return true;
  }

  const terminalMenuChoices = byId("terminal-menu").querySelector(".button-list");
  const terminalMenuTools = [...terminalMenuChoices.querySelectorAll("[data-terminal-tool]")];
  const terminalMenuRowSelector = "button:not([hidden], :disabled)";
  terminalMenuChoices.addEventListener("keydown", (event) => navigateChoiceRows(event, terminalMenuRowSelector));
  for (const row of terminalMenuTools) {
    row.addEventListener("click", () => {
      if (rejectStaleTerminalMenu()) return;
      const tool = byId(row.dataset.terminalTool);
      if (tool.hidden || tool.disabled) return;
      byId("terminal-menu").close();
      tool.click();
    });
  }

  function showTerminalMenu() {
    const pane = paneSummary();
    if (!pane || byId("terminal-menu").open) return;
    terminalMenuOpening++;
    menuPane = pane.id;
    menuNavigation = captureTerminalNavigation(workspaceId());
    const text = selectedTerminalText();
    menuSelection = text === null ? null : { text, isCurrent: menuNavigation };
    sendRightClick = !terminalInput.rightClickProgram();
    byId("right-click-route").textContent = sendRightClick ? "Send right-click to program" : "Open menu on right-click";
    byId("copy-selection").disabled = !menuSelection;
    const exited = typeof pane.status !== "string";
    const inputBlocked = exited || terminalInput.isCopyMode();
    byId("interrupt").disabled = inputBlocked;
    byId("paste-image").hidden = !supportsImage() || exited;
    byId("paste-clipboard").disabled = inputBlocked;
    byId("replace-agent").hidden = pane.role !== "agent";
    byId("show-failure").hidden = pane.role !== "runner";
    byId("terminal-input-form").hidden = inputBlocked;
    byId("terminal-input-status").textContent = "";
    for (const row of terminalMenuTools) {
      const tool = byId(row.dataset.terminalTool);
      row.hidden = tool.hidden || tool.disabled;
    }
    showDialog("terminal-menu");
    terminalMenuChoices.querySelector(terminalMenuRowSelector)?.focus();
  }
  on("terminal-tools", "click", showTerminalMenu);
  on("right-click-route", "click", () => {
    if (rejectStaleTerminalMenu()) return;
    byId("terminal-menu").close();
    terminalInput.setRightClickProgram(sendRightClick);
  });
  on("interrupt", "click", () => {
    if (rejectStaleTerminalMenu()) return;
    byId("terminal-menu").close();
    if (typeof paneSummary()?.status === "string") terminalInput.interrupt(menuPane);
  });
  on("copy-selection", "click", () => {
    if (menuSelection?.isCurrent()) void terminalInput.copy(menuSelection.text);
    byId("terminal-menu").close();
  });
  on("paste-clipboard", "click", async () => {
    if (rejectStaleTerminalMenu()) return;
    const isCurrent = menuNavigation;
    byId("terminal-menu").close();
    try {
      const text = await features().clipboard.localClipboardRead();
      if (isCurrent() && !capture.readOnly) terminalInput.paste(text);
      else announce("The selected terminal changed or is unavailable. Open Terminal actions to paste again.", true);
    } catch {
      if (isCurrent()) announce("Clipboard access was denied. Paste directly into the terminal using your browser’s paste command.", true);
    }
  });
  // Keep pasted line breaks visible for validation while Enter still submits the form.
  on("terminal-input", "keydown", (event) => {
    if (event.key !== "Enter" || event.isComposing) return;
    event.preventDefault();
    const form = event.currentTarget.form;
    form.requestSubmit(form.querySelector('button[type="submit"]'));
  });
  on("terminal-input-form", "submit", (event) => {
    event.preventDefault();
    const target = menuPane;
    const generation = terminal.generation;
    const opening = terminalMenuOpening;
    const stillNavigating = menuNavigation;
    const isCurrent = () => target === paneId() && generation === terminal.generation && stillNavigating?.();
    void inDialog("terminal-menu", "terminal-input-status", event.submitter, async () => {
      if (!isCurrent()) throw new Error("The terminal selection changed. Reopen Terminal actions to continue.");
      const draft = byId("terminal-input");
      const submitted = draft.value;
      if (submitted.includes("\n")) throw new Error("Send one line at a time. Use Paste clipboard text for multiple lines.");
      if (Array.from(submitted).length > 4096) throw new Error("Terminal input exceeds 4096 characters.");
      await terminalInput.submit(submitted, target, isCurrent);
      if (!isCurrent()) return;
      followLiveForInput();
      void pollTerminal();
      if (opening !== terminalMenuOpening) return;
      if (draft.value === submitted) {
        draft.value = "";
        byId("terminal-menu").close();
      } else if (byId("terminal-menu").open) {
        byId("terminal-input-status").textContent = "Text sent. Your newer draft is ready to send.";
      }
    }).then(() => {
      const status = byId("terminal-input-status");
      const focused = document.activeElement;
      if (opening === terminalMenuOpening && byId("terminal-menu").open && isCurrent() && status.textContent &&
          (focused === document.body || status.closest("form").contains(focused))) {
        status.scrollIntoView({ block: "nearest" });
      }
    });
  });

  function terminalExitLabel(pane) {
    if (!pane || typeof pane.status === "string") return "";
    const code = pane.status?.exited?.code;
    return code == null ? "Exited" : "Exited " + code;
  }

  let closingPane;
  function renderTerminalCloseTarget(pane, fallbackName) {
    const name = labeledPanes(activeWorkspace()?.panes ?? []).find(([candidate]) => candidate.id === pane?.id)?.[1] ??
      fallbackName;
    const exited = terminalExitLabel(pane);
    const summary = byId("close-pane-summary");
    const notice = exited ? "This terminal has already exited." : "The daemon will stop this terminal’s process.";
    if (summary.textContent !== notice) summary.textContent = notice;
    const target = byId("close-pane-target");
    const label = name ? [exited, name].filter(Boolean).join(" · ") : "";
    if (target.textContent !== label) target.textContent = label;
  }

  function askCloseTerminal(target = paneId(), from, name, origin) {
    const pane = paneSummary(target);
    if (!target || (origin && !pane) || (from && typeof pane?.status !== "string")) {
      if (from) announce("This terminal is no longer running.", true);
      return;
    }
    closingPane = { id: target, workspace: workspaceId(), generation: workspaceGeneration(), running: Boolean(from), inline: Boolean(origin) };
    renderTerminalCloseTarget(pane, name);
    byId("close-pane-status").textContent = "";
    if (from) swapDialog(from, "confirm-close");
    else if (byId("terminal-menu").open) swapDialog("terminal-menu", "confirm-close");
    else showDialog("confirm-close", origin);
  }
  document.addEventListener("workbench:workspace", ({ detail }) => {
    if (!byId("confirm-close").open || !closingPane || closingPane.workspace !== detail?.id ||
        closingPane.generation !== workspaceGeneration()) return;
    const pane = paneSummary(closingPane.id);
    if (pane) renderTerminalCloseTarget(pane);
  });
  on("close-pane", "click", () => {
    if (!rejectStaleTerminalMenu()) askCloseTerminal();
  });
  on("confirm-close", "keydown", (event) => {
    if (event.isComposing || event.altKey || event.ctrlKey || event.metaKey ||
        !event.target.matches(".dialog-actions button") || !["ArrowLeft", "ArrowRight"].includes(event.key)) return;
    const target = event.key === "ArrowLeft" ? event.currentTarget.querySelector("[data-close]") : byId("submit-close");
    if (target.disabled) return;
    event.preventDefault();
    target.focus();
  });
  on("submit-close", "click", (event) => {
    const target = closingPane;
    void inDialog("confirm-close", "close-pane-status", event.currentTarget, async () => {
      const pane = target.workspace === workspaceId() && target.generation === workspaceGeneration()
        ? paneSummary(target.id) : null;
      if (target.running && typeof pane?.status !== "string") {
        throw new Error("The selected terminal changed. Open Launch again.");
      }
      if (!pane) throw new Error("This terminal is no longer available.");
      await execute("terminal.close", { pane_id: target.id });
      if (target.inline) await refreshWorkspace(true);
      byId("confirm-close").close();
      if (!target.inline) await refreshWorkspace(true);
      announce("Terminal closed.");
    }, "Closing terminal…");
  });

  return { menuPane: () => menuPane, terminalMenuIsCurrent, rejectStaleTerminalMenu, showTerminalMenu, terminalExitLabel, askCloseTerminal };
}
