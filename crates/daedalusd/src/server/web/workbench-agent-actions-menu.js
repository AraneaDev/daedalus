// The menus of the board's actions: the agent drawer's "More actions" menu with the removal
// question it leads to, and the header's "More actions" menu that holds what a narrow board
// moves out of the header. The browser mirror of the native `agent_board::drawer` actions.
import {
  COPY_BRIEF, COPY_BRIEF_FAILED, KEEP, MAKE_ORCHESTRATOR, MORE_ACTIONS, PAUSE_NUDGES, REMOVE_FROM_BOARD, RESUME_NUDGES,
  removeAgent, removeQuestion,
} from "./workbench-agent-board-copy.js";
import { boardRegionFocus, boardStatus, writeBoard } from "./workbench-agent-board.js";
import { member, requireBoard } from "./workbench-agent-model.js";
import { localClipboardWrite } from "./workbench-client-local.js";
import { button, byId, element } from "./workbench-ui.js";

// What this module calls but cannot import, handed over at start: the drawer imports this
// module, and the team column and tasks modules import the drawer.
let late;
function startActionsMenu(hooks) {
  late = hooks;
}
const removalBlocker = (...args) => late.removalBlocker(...args);
const updateBoardPanel = (...args) => late.updateBoardPanel(...args);


// The brief the daemon last failed to type into the agent's pane, if it has not joined since.
function undeliveredBrief(events, name) {
  for (const event of [...events].reverse()) {
    if (event.kind === "brief_undelivered" && event.name === name) return event.brief;
    if (event.kind === "joined" && event.name === name) return null;
  }
  return null;
}

function muted(text, failed = false) {
  const line = element("p", text);
  line.className = "board-meta";
  if (failed) line.dataset.error = "";
  return line;
}

function menuItem(label, run, action, danger = false) {
  const item = button(label, run, action);
  item.setAttribute("role", "menuitem");
  item.dataset.focusKey = "menu-" + label;
  if (danger) item.classList.add("danger");
  return item;
}

// The open "More actions" menu, or the removal question it leads to.
function menuRows(view, entry, events) {
  const { name } = entry;
  const blocker = removalBlocker(view, name);
  if (!blocker && view.confirmLeave === name) {
    const question = element("p", removeQuestion(name));
    question.className = "board-drawer-question";
    const choices = element("div");
    choices.className = "controls";
    const remove = button(removeAgent(name), () => {
      view.confirmLeave = null;
      void writeBoard(view, "agent.leave", () => {
        requireBoard(member(view, name), "This agent is no longer registered.");
        const current = removalBlocker(view, name);
        requireBoard(!current, current);
        return { name };
      }, () => name + " removed from the board.");
    }, "agent.leave", "close");
    remove.classList.add("danger");
    remove.dataset.focusKey = "remove-agent";
    const keep = button(KEEP, () => {
      view.confirmLeave = null;
      updateBoardPanel();
      byId("board-agent-more")?.focus();
    });
    keep.dataset.focusKey = "keep";
    choices.append(remove, keep);
    return [question, choices];
  }
  if (!view.agentMenu) return [];
  const menu = element("div");
  menu.id = "board-agent-menu";
  menu.setAttribute("role", "menu");
  menu.setAttribute("aria-label", MORE_ACTIONS);
  const done = () => {
    view.agentMenu = false;
    updateBoardPanel();
    byId("board-agent-more")?.focus();
  };
  if (entry.online && view.state.orchestrator !== name) {
    menu.append(menuItem(MAKE_ORCHESTRATOR, () => {
      done();
      void writeBoard(view, "agent.select_orchestrator", () => {
        requireBoard(member(view, name)?.online, "This agent is offline.");
        return { name };
      }, () => "Orchestrator selected.");
    }, "agent.select_orchestrator"));
  }
  const nudgesOn = entry.nudges !== false;
  menu.append(menuItem(nudgesOn ? PAUSE_NUDGES : RESUME_NUDGES, () => {
    done();
    void writeBoard(view, "agent.set_nudges", () => {
      requireBoard(member(view, name), "This agent is no longer registered.");
      return { name, enabled: !nudgesOn };
    }, () => nudgesOn ? "Nudges paused." : "Nudges resumed.");
  }, "agent.set_nudges"));
  const brief = undeliveredBrief(events, name);
  if (brief) {
    menu.append(menuItem(COPY_BRIEF, async () => {
      done();
      try {
        await localClipboardWrite(brief);
        boardStatus("Brief copied.");
      } catch {
        boardStatus(COPY_BRIEF_FAILED, true);
      }
    }));
    menu.append(menuItem("Edit brief", () => {
      done();
      late.editBrief(view, brief);
    }));
  }
  const remove = menuItem(REMOVE_FROM_BOARD, () => {
    view.agentMenu = false;
    view.confirmLeave = name;
    updateBoardPanel();
    byId("board-drawer-content").querySelector('[data-focus-key="keep"]')?.focus();
  }, "agent.leave", true);
  menu.append(remove);
  const nodes = [menu];
  if (blocker) {
    remove.disabled = true;
    const reason = muted(blocker);
    reason.id = "board-agent-remove-reason";
    remove.setAttribute("aria-describedby", reason.id);
    nodes.push(reason);
  }
  return nodes;
}

// Escape inside the agent drawer closes its menu, then the removal question, before the drawer.
function dismissAgentMenu(view) {
  if (!view?.agentDrawer) return false;
  if (view.agentMenu) {
    view.agentMenu = false;
    updateBoardPanel();
    byId("board-agent-more")?.focus();
    return true;
  }
  if (view.confirmLeave) {
    view.confirmLeave = null;
    updateBoardPanel();
    byId("board-agent-more")?.focus();
    return true;
  }
  return false;
}

// Up and Down move through an open menu, wrapping, and Home and End go to its ends.
document.addEventListener("keydown", (event) => {
  const menu = event.target.closest?.("[role=menu]");
  if (!menu || !["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
  const items = [...menu.querySelectorAll("[role=menuitem]:not(:disabled)")];
  if (!items.length) return;
  event.preventDefault();
  const at = items.indexOf(event.target);
  const next = event.key === "Home" ? 0 : event.key === "End" ? items.length - 1
    : (at + (event.key === "ArrowDown" ? 1 : -1) + items.length) % items.length;
  items[next].focus();
});

// --- The header's "More actions" ---

// Under a 1200 px board, the header keeps its first two shown actions and the rest move into
// "More actions"; when nothing would move there is no menu.
const HEADER_MENU_WIDTH = 1200;
// In the native order: Propose task, New goal, the team actions, Refresh board.
const headerActions = [
  "dispatch-task", "board-new-goal", "board-start-team", "board-add-agent", "board-stop-team", "reload-board",
].map(byId);
const moreButton = byId("board-more-actions-button");
const moreMenu = byId("board-more-actions");
// Labelled like the native header's: "More actions", its chevron beside it.
moreButton.textContent = MORE_ACTIONS;
const actionLabel = (control) => control.getAttribute("aria-label") ?? control.textContent.trim();

// Sets only what changes: the layout observes these attributes, so writing the same value
// again would wake it again.
function setHidden(node, hidden) {
  if (node.hidden !== hidden) node.hidden = hidden;
}

function setHeaderMenu(open, focus = false) {
  setHidden(moreMenu, !open);
  if (moreButton.getAttribute("aria-expanded") !== String(open)) moreButton.setAttribute("aria-expanded", String(open));
  if (!open) {
    if (moreMenu.childElementCount) moreMenu.replaceChildren();
    return;
  }
  moreMenu.replaceChildren(...headerActions.filter((control) => control.hasAttribute("data-overflow")).map((control) => {
    const item = menuItem(actionLabel(control), () => {
      setHeaderMenu(false);
      moreButton.focus();
      control.click();
    }, control.dataset.agentAction);
    item.disabled = control.disabled;
    return item;
  }));
  if (focus) moreMenu.querySelector("[role=menuitem]")?.focus();
}

// An open menu's items follow their controls: a control that is disabled while the menu is open
// disables its item, and enables it again.
function syncHeaderMenu() {
  if (moreMenu.hidden) return;
  headerActions.filter((control) => control.hasAttribute("data-overflow")).forEach((control, index) => {
    const item = moreMenu.children[index];
    if (item && item.disabled !== control.disabled) item.disabled = control.disabled;
  });
}

function layoutHeaderActions() {
  const board = byId("agent-board");
  const narrow = !board.hidden && board.getBoundingClientRect().width < HEADER_MENU_WIDTH;
  const shown = headerActions.filter((control) => !control.hidden);
  const moved = narrow ? shown.slice(2) : [];
  const hadFocus = moved.includes(document.activeElement);
  for (const control of headerActions) {
    if (control.hasAttribute("data-overflow") !== moved.includes(control)) {
      control.toggleAttribute("data-overflow", moved.includes(control));
    }
  }
  const wasShown = !moreButton.hidden;
  setHidden(moreButton, !moved.length);
  if (moreButton.hidden && wasShown) {
    const inMenu = moreMenu.contains(document.activeElement) || document.activeElement === moreButton;
    setHeaderMenu(false);
    if (inMenu) boardRegionFocus().focus({ preventScroll: true });
  }
  if (hadFocus && moved.length) moreButton.focus({ preventScroll: true });
  syncHeaderMenu();
}
new ResizeObserver(layoutHeaderActions).observe(byId("agent-board"));
new MutationObserver(layoutHeaderActions).observe(byId("board-header-actions"), {
  attributes: true, attributeFilter: ["hidden", "disabled"], subtree: true,
});
moreButton.addEventListener("click", () => setHeaderMenu(moreMenu.hidden, true));

function dismissHeaderMenu() {
  if (moreMenu.hidden) return false;
  setHeaderMenu(false);
  moreButton.focus();
  return true;
}

// A press outside the header menu closes it. Focus stays where the press put it.
document.addEventListener("pointerdown", (event) => {
  if (!moreMenu.hidden && !byId("board-more-anchor").contains(event.target)) setHeaderMenu(false);
});

export { dismissAgentMenu, dismissHeaderMenu, menuRows, muted, startActionsMenu, undeliveredBrief };
