// The Worktrees section at the bottom of the Team column: every worktree a team made in this
// workspace, collapsed while all of them are clean, with its removal confirmation and Remove
// all clean. The browser mirror of the native `agent_board::rows::worktrees` and the worktree
// half of `agent_coordination::team_answers`. Display text comes only from
// workbench-agent-team-model.js.
import { boardRegionFocus, boardStatus, currentBoardView, isCurrentBoard, refreshBoard } from "./workbench-agent-board.js";
import { worktreesKept, worktreesReadFailed } from "./workbench-agent-board-copy.js";
import { renderFirstRun } from "./workbench-agent-first-run.js";
import { teamRequest } from "./workbench-agent-team-requests.js";
import {
  closesAgentTerminal, dialogLabels, ignoredFilesDeleted, isClean, removeCleanWorktrees, removeWorktreeTitle, reviewedWorktree,
  uncommittedLost, unmergedBranch, worktreeDetail, worktreeLabels as labels, worktreePath, worktreesHeading,
} from "./workbench-agent-team-model.js";
import { localClipboardWrite } from "./workbench-client-local.js";
import { button, byId, element, stableList } from "./workbench-ui.js";

// The removal or Remove all clean on its way per workspace, kept apart from the board view so
// reopening the board never sends a second one.
const writes = new Set();

const listed = (view) => view.worktrees ?? [];
const listedAt = (view, path) => listed(view).find((status) => status.path === path) ?? null;
function reviewedStatus(view, removal) {
  const status = listedAt(view, removal.reviewed.path);
  return status && JSON.stringify(reviewedWorktree(status)) === JSON.stringify(removal.reviewed) ? status : null;
}
const allClean = (list) => list.every(isClean);
// The worktrees Remove all clean removes: clean, and their agent off the board.
const removable = (view) => listed(view).filter((status) => isClean(status) && !status.agent_on_board).length;
const currentView = (workspace) => {
  const view = currentBoardView();
  return view && isCurrentBoard(view) && view.workspace === workspace ? view : null;
};

// Reads the team's worktrees, quietly: after every board read, one read at a time.
async function readWorktrees(view) {
  if (!isCurrentBoard(view) || view.worktreesReading) return;
  view.worktreesReading = true;
  try {
    const reply = await teamRequest("team.worktrees", { workspace_id: view.workspace });
    if (reply.kind !== "worktrees") throw new Error(dialogLabels.unexpected_reply);
    if (isCurrentBoard(view)) applyWorktrees(view, reply.worktrees);
  } catch (error) {
    // A failed read keeps the list shown and says why; the same failure again changes nothing.
    if (isCurrentBoard(view) && view.worktreesError !== error.message) {
      view.worktreesError = error.message;
      renderWorktrees(view);
    }
  } finally {
    view.worktreesReading = false;
  }
}

// Shows a newly read list. The section opens by itself when a worktree has changes and closes
// when all are clean again; otherwise it stays as the person left it. An unchanged list changes
// nothing.
function applyWorktrees(view, worktrees) {
  const recovered = view.worktreesError != null;
  view.worktreesError = null;
  if (view.worktrees && JSON.stringify(view.worktrees) === JSON.stringify(worktrees)) {
    if (recovered) renderWorktrees(view);
    return;
  }
  if (!view.worktrees || allClean(view.worktrees) !== allClean(worktrees)) view.worktreesOpen = !allClean(worktrees);
  view.worktrees = worktrees;
  // A new registration at the same path needs its own confirmation.
  const removal = view.worktreeRemoval;
  let refocus = false;
  if (removal && !reviewedStatus(view, removal)) {
    refocus = byId("board-worktrees").querySelector('[role="dialog"]')?.contains(document.activeElement) ?? false;
    view.worktreeRemoval = null;
  }
  if (!worktrees.length) view.confirmRemoveClean = false;
  renderWorktrees(view);
  if (refocus) focusSection("toggle");
  // Worktrees a team left keep the regions in place of the first-run panel.
  renderFirstRun(view);
}

function focusSection(key) {
  byId("board-worktrees").querySelector(`[data-focus-key="${CSS.escape(key)}"]`)?.focus({ preventScroll: true });
}

// --- Writing ---

// Sends a removal; removed or refused, the list and the board are read again.
async function write(view, action, fields) {
  const workspace = view.workspace;
  if (writes.has(workspace)) return;
  writes.add(workspace);
  let failure = null;
  let kept = null;
  try {
    const reply = await teamRequest(action, { workspace_id: workspace, ...fields });
    if (reply.kind !== "removed") throw new Error(dialogLabels.unexpected_reply);
    // Remove all clean says what it kept, and why.
    kept = worktreesKept(reply.kept);
  } catch (error) {
    failure = error.message;
  } finally {
    writes.delete(workspace);
  }
  const current = currentView(workspace);
  if (!current) return;
  if (failure) boardStatus(failure, true);
  else if (kept) boardStatus(kept);
  void readWorktrees(current);
  void refreshBoard(current);
}

function openRemoval(view, path) {
  const status = listedAt(view, path);
  if (!status) return;
  view.confirmRemoveClean = false;
  view.worktreeRemoval = { reviewed: reviewedWorktree(status), deleteBranch: false, confirmUnmerged: false };
  renderWorktrees(view);
  // Cancel first, so a second Enter removes nothing.
  focusSection("removal-cancel");
}

function closeRemoval(view) {
  const removal = view.worktreeRemoval;
  if (!removal) return false;
  view.worktreeRemoval = null;
  renderWorktrees(view);
  byId("board-worktrees").querySelector(`[data-focus-group="${CSS.escape(removal.reviewed.path)}"] [data-focus-key="remove"]`)
    ?.focus({ preventScroll: true });
  return true;
}

function confirmRemoval(view) {
  const removal = view.worktreeRemoval;
  const status = removal && reviewedStatus(view, removal);
  if (!status) return;
  // An unmerged branch goes only once the person ticked that it may.
  if (removal.deleteBranch && !status.merged && !removal.confirmUnmerged) {
    focusSection("removal-unmerged");
    return;
  }
  if (writes.has(view.workspace)) return;
  view.worktreeRemoval = null;
  renderWorktrees(view);
  focusSection("toggle");
  // What the person saw is what the daemon checks: a list that changed since is refused.
  void write(view, "team.worktree.remove", {
    path: status.path, reviewed_worktree: removal.reviewed, confirmed_changes: status.changes, close_agent: status.agent_on_board,
    delete_branch: removal.deleteBranch, confirm_unmerged: removal.deleteBranch && removal.confirmUnmerged,
  });
}

function confirmRemoveClean(view) {
  if (!view.confirmRemoveClean || writes.has(view.workspace)) return;
  view.confirmRemoveClean = false;
  renderWorktrees(view);
  focusSection("toggle");
  void write(view, "team.worktree.remove_clean", {});
}

async function copyPath(view, path) {
  try {
    await localClipboardWrite(path);
    if (isCurrentBoard(view)) boardStatus(labels.path_copied);
  } catch (error) {
    if (isCurrentBoard(view)) boardStatus(error.message, true);
  }
}

// Escape closes the innermost worktree layer: the removal confirmation, then Remove all
// clean's second step. Returns whether it closed something.
function dismissWorktreeOverlay(view) {
  if (closeRemoval(view)) return true;
  if (!view.confirmRemoveClean) return false;
  view.confirmRemoveClean = false;
  renderWorktrees(view);
  focusSection("remove-all-clean");
  return true;
}

// --- Drawing ---

function checkbox(text, checked, focusKey, change) {
  const label = element("label");
  label.className = "checkbox";
  const input = element("input");
  input.type = "checkbox";
  input.checked = checked;
  input.dataset.focusKey = focusKey;
  input.addEventListener("change", () => change(input.checked));
  label.append(input, document.createTextNode(" " + text));
  return label;
}

function note(text) {
  const line = element("p", text);
  line.className = "board-meta";
  return line;
}

// The removal confirmation, under the worktree's buttons: what goes, the branch choices, then
// Cancel and Remove.
function removalConfirmation(view, status) {
  const removal = view.worktreeRemoval;
  const popover = element("div");
  popover.className = "board-worktree-removal";
  popover.setAttribute("role", "dialog");
  const title = element("h4", removeWorktreeTitle(status.agent));
  title.id = "board-worktree-removal-title";
  popover.setAttribute("aria-labelledby", title.id);
  popover.append(title);
  const lost = uncommittedLost(status.changes);
  if (lost) popover.append(note(lost));
  if (status.agent_on_board) popover.append(note(closesAgentTerminal(status.agent)));
  popover.append(note(ignoredFilesDeleted(1)));
  popover.append(checkbox(labels.also_delete_branch, removal.deleteBranch, "removal-branch", (checked) => {
    removal.deleteBranch = checked;
    removal.confirmUnmerged &&= checked;
    renderWorktrees(view);
  }));
  if (removal.deleteBranch && !status.merged) {
    popover.append(checkbox(unmergedBranch(status.branch, status.base_branch), removal.confirmUnmerged,
      "removal-unmerged", (checked) => {
        removal.confirmUnmerged = checked;
        renderWorktrees(view);
      }));
  }
  const cancel = button(dialogLabels.cancel, () => closeRemoval(view));
  cancel.dataset.focusKey = "removal-cancel";
  const remove = button(labels.remove, () => confirmRemoval(view), "team.worktree.remove");
  remove.classList.add("danger");
  remove.dataset.focusKey = "removal-remove";
  const controls = element("div");
  controls.className = "controls";
  controls.append(cancel, remove);
  popover.append(controls);
  // Escape closes it before anything else on the board.
  popover.addEventListener("keydown", (event) => {
    if (event.key !== "Escape" || event.isComposing) return;
    event.preventDefault();
    event.stopPropagation();
    closeRemoval(view);
  });
  return popover;
}

function worktreeEntry(view, status) {
  const entry = element("article");
  entry.className = "board-worktree";
  entry.dataset.focusGroup = status.path;
  const path = element("p", worktreePath(status.path));
  path.className = "board-meta mono";
  const copy = button(labels.copy_path, () => void copyPath(view, status.path));
  copy.dataset.focusKey = "copy";
  const remove = button(labels.remove, () => openRemoval(view, status.path), "team.worktree.remove");
  remove.dataset.focusKey = "remove";
  remove.setAttribute("aria-haspopup", "dialog");
  const removing = view.worktreeRemoval?.reviewed.path === status.path;
  remove.setAttribute("aria-expanded", String(removing));
  const controls = element("div");
  controls.className = "controls";
  controls.append(copy, remove);
  entry.append(element("p", worktreeDetail(status)), path, controls);
  if (removing) entry.append(removalConfirmation(view, status));
  return entry;
}

function sectionNodes(view) {
  const worktrees = listed(view);
  const error = view.worktreesError;
  const failure = () => {
    const line = element("p", worktreesReadFailed(error));
    line.className = "board-meta";
    line.dataset.error = "";
    return line;
  };
  if (!worktrees.length) {
    // A read that failed with nothing listed still says so, under the section's name.
    return error ? [Object.assign(element("h4", labels.worktrees), { className: "board-worktrees-heading" }), failure()] : [];
  }
  const toggle = button(worktreesHeading(worktrees.length), () => {
    view.worktreesOpen = !view.worktreesOpen;
    renderWorktrees(view);
  }, "team.worktrees");
  toggle.className = "board-worktrees-heading";
  toggle.dataset.focusKey = "toggle";
  toggle.setAttribute("aria-expanded", String(Boolean(view.worktreesOpen)));
  toggle.setAttribute("aria-controls", "board-worktrees-list");
  const nodes = [toggle];
  // The list shown is the last one read; a failed read since says so above it.
  if (error) nodes.push(failure());
  // The list the heading controls is always there: hidden and empty while collapsed.
  const list = element("div");
  list.id = "board-worktrees-list";
  list.hidden = !view.worktreesOpen;
  nodes.push(list);
  if (!view.worktreesOpen) return nodes;
  list.append(...worktrees.map((status) => worktreeEntry(view, status)));
  const count = removable(view);
  if (view.confirmRemoveClean && count > 0) {
    // The second step names what goes and what else goes with it.
    const cancel = button(dialogLabels.cancel, () => dismissWorktreeOverlay(view));
    cancel.dataset.focusKey = "remove-clean-cancel";
    const confirm = button(removeCleanWorktrees(count), () => confirmRemoveClean(view), "team.worktree.remove_clean");
    confirm.classList.add("danger");
    confirm.dataset.focusKey = "remove-clean-confirm";
    const controls = element("div");
    controls.className = "controls";
    controls.append(cancel, confirm);
    nodes.push(note(ignoredFilesDeleted(count)), controls);
  } else if (count > 0) {
    const removeAll = button(labels.remove_all_clean, () => {
      if (removable(view) === 0) return;
      view.worktreeRemoval = null;
      view.confirmRemoveClean = true;
      renderWorktrees(view);
      focusSection("remove-clean-cancel");
    }, "team.worktree.remove_clean");
    removeAll.dataset.focusKey = "remove-all-clean";
    const controls = element("div");
    controls.className = "controls";
    controls.append(removeAll);
    nodes.push(controls);
  }
  return nodes;
}

function renderWorktrees(view) {
  if (!isCurrentBoard(view)) return;
  const section = byId("board-worktrees");
  const worktrees = listed(view);
  section.hidden = !worktrees.length && !view.worktreesError;
  const signature = JSON.stringify([worktrees, view.worktreesError, Boolean(view.worktreesOpen), view.worktreeRemoval,
    Boolean(view.confirmRemoveClean)]);
  stableList(section, signature, () => sectionNodes(view), "button, input", boardRegionFocus());
}

// Escape on the section closes its second step too.
byId("board-worktrees").addEventListener("keydown", (event) => {
  if (event.key !== "Escape" || event.isComposing) return;
  const view = currentBoardView();
  if (!view || !isCurrentBoard(view) || !view.confirmRemoveClean) return;
  event.preventDefault();
  event.stopPropagation();
  dismissWorktreeOverlay(view);
});

export { closeRemoval as dismissWorktreeRemoval, dismissWorktreeOverlay, readWorktrees, renderWorktrees };
