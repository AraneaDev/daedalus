import { byId, on, storageGet, storageSet } from "./workbench-ui.js";

const findCaseKey = (workspace) => "daedalus.browser.find-case." + workspace;

export function createTerminalFind({
  currentPane, currentWorkspaceId, terminal, screen, viewport, execute, rpc,
  drawTerminal, captureTerminalNavigation, showTerminalRow, imagePreviewSelected, closeImagePreviewTab,
}) {
  const findCasePreferences = new Map();

  function toggleSearch({ open = byId("search-form").hidden, restoreFocus = true } = {}) {
    if (!currentPane()) return;
    if (open === byId("search-form").hidden) changeFindScope();
    if (open && imagePreviewSelected()) closeImagePreviewTab();
    byId("search-form").hidden = !open;
    byId("toggle-search").setAttribute("aria-expanded", String(open));
    if (restoreFocus) (open ? byId("search") : byId("toggle-search")).focus();
  }
  on("toggle-search", "click", () => toggleSearch());
  on("search", "input", changeFindScope);
  on("case-sensitive", "change", (event) => {
    if (currentWorkspaceId()) {
      const checked = event.currentTarget.checked;
      findCasePreferences.set(currentWorkspaceId(), checked);
      storageSet(localStorage, findCaseKey(currentWorkspaceId()), String(checked));
    }
    changeFindScope();
  });
  on("search-form", "keydown", (event) => {
    if (event.key === "Escape") {
      event.stopPropagation();
      toggleSearch({ open: false });
    } else if (event.key === "F4" && !event.isComposing && !event.ctrlKey &&
        !event.altKey && !event.metaKey && !event.shiftKey) {
      event.preventDefault();
      byId("case-sensitive").click();
    } else if (event.target === byId("search") && event.key === "Enter"
        && !event.isComposing && !event.ctrlKey && !event.altKey && !event.metaKey
        && terminal.matches.length) {
      event.preventDefault();
      moveFindMatch(event.shiftKey ? -1 : 1);
    }
  });
  function updateSearchButtons() {
    for (const id of ["previous-match", "next-match"]) byId(id).disabled = terminal.matches.length < 2;
  }
  function setFindStatus(message, compact = "") {
    const status = byId("search-result");
    status.textContent = message;
    status.toggleAttribute("data-compact", Boolean(compact));
    const position = byId("search-position");
    position.textContent = compact;
    position.hidden = !compact;
    position.title = compact ? message : "";
  }
  function clearFindResults() {
    terminal.searchRequest++;
    terminal.matches = [];
    terminal.matchIndex = -1;
    setFindStatus("");
    updateSearchButtons();
  }
  function changeFindScope() {
    terminal.navigation++;
    clearFindResults();
    drawTerminal();
  }
  function captureFindScope() {
    const { searchRequest } = terminal;
    const stillNavigating = captureTerminalNavigation(currentWorkspaceId());
    return () => searchRequest === terminal.searchRequest && stillNavigating() && !byId("search-form").hidden;
  }
  async function showMatch(index, isCurrent = captureFindScope()) {
    const count = terminal.matches.length;
    if (!count || !isCurrent()) return;
    terminal.matchIndex = (index + count) % count;
    const match = terminal.matches[terminal.matchIndex];
    const current = terminal.matchIndex + 1;
    const message = count + (count === 1 ? " match · row " : " matches · row ") +
      (match.abs_row + 1) + (count > 1 ? " · " + current + " of " + count : "");
    setFindStatus(message, `(${current}/${count})`);
    const showing = showTerminalRow(match.abs_row, isCurrent);
    const { historyRequest } = terminal;
    if (!(await showing) || !isCurrent() || historyRequest !== terminal.historyRequest) return;
    const highlighted = screen.querySelector(".terminal-match-active");
    if (highlighted) {
      const view = viewport.getBoundingClientRect();
      const range = highlighted.getBoundingClientRect();
      if (range.left < view.left || range.right > view.right) viewport.scrollLeft += range.left - view.left - 24;
      if (range.top < view.top || range.bottom > view.bottom) viewport.scrollTop += range.top - view.top - 24;
    }
  }
  function moveFindMatch(step) {
    terminal.navigation++;
    void showMatch(terminal.matchIndex + step);
  }
  on("previous-match", "click", () => moveFindMatch(-1));
  on("next-match", "click", () => moveFindMatch(1));
  on("search-form", "submit", async (event) => {
    event.preventDefault();
    if (!currentPane() || byId("search-form").hidden) return;
    changeFindScope();
    const isCurrent = captureFindScope();
    const { historyRequest } = terminal;
    const canPublish = () => {
      if (!isCurrent()) return false;
      if (historyRequest === terminal.historyRequest) return true;
      setFindStatus("");
      return false;
    };
    setFindStatus("Searching…");
    let result;
    try {
      result = rpc(await execute("terminal.search", {
        pane_id: currentPane(), query: byId("search").value, case_sensitive: byId("case-sensitive").checked,
      }), "SearchMatches");
    } catch (error) {
      if (canPublish()) setFindStatus(error.message);
      return;
    }
    if (!canPublish()) return;
    terminal.matches = result.matches;
    updateSearchButtons();
    if (result.matches.length) await showMatch(0, isCurrent);
    else setFindStatus("No matching terminal text.", "No matches");
  });

  // The Match case setting saved for a workspace, or false without one.
  function savedCaseSensitive(workspace) {
    return workspace != null && (findCasePreferences.get(workspace) ??
      storageGet(localStorage, findCaseKey(workspace)) === "true");
  }

  return { toggleSearch, clearFindResults, savedCaseSensitive };
}
