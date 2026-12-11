// The first-run panel: with nobody on the board, no team and no live work, it stands in for
// the regions and names the first step. The browser mirror of the native
// `agent_board::first_run`.
import { openAddTerminal } from "./workbench-agent-add-terminal.js";
import {
  ADD_AN_OPEN_TERMINAL, FIRST_RUN_ALREADY, FIRST_RUN_BODY, FIRST_RUN_STEPS, FIRST_RUN_TITLE, START_A_TEAM,
  START_AN_AGENT_TERMINAL,
  firstRunStep,
} from "./workbench-agent-board-copy.js";
import { boardRegionFocus, currentBoardView, isCurrentBoard } from "./workbench-agent-board.js";
import { availableAgentPanes } from "./workbench-agent-drawer.js";
import { openStartDialog } from "./workbench-agent-team.js";
import { MODES } from "./workbench-agent-team-model.js";
import { button, byId, element, stableList } from "./workbench-ui.js";

// Whether the board shows the panel: it has been read, nobody is on it, no team runs, and no
// live work waits: no proposals, tasks or agent requests, no active goal, write holds or goal
// participants, and no worktrees a team left. History (recent events, the conversation) does
// not count, so the panel comes back once a team stops and its work is done.
function showsFirstRun(view) {
  const board = view.state;
  if (!board) return false;
  const plans = view.plans;
  const goal = Boolean(plans && (plans.active || plans.write_holds?.length || plans.participants?.length));
  return !board.participants.length && !board.team && !board.proposals.length && !board.tasks.length &&
    !board.agent_requests?.length && !goal && !view.worktrees?.length;
}

function renderFirstRun(view) {
  if (!isCurrentBoard(view)) return;
  const panel = byId("board-first-run");
  const shown = showsFirstRun(view);
  const hadFocus = panel.contains(document.activeElement);
  byId("board-content").toggleAttribute("data-first-run", shown);
  panel.hidden = !shown;
  if (!shown) {
    // Once an agent is on the board, focus moves on from the panel's actions.
    if (hadFocus) boardRegionFocus().focus({ preventScroll: true });
    return;
  }
  const open = availableAgentPanes(view)[0] ?? null;
  stableList(panel, JSON.stringify([open?.id ?? null]), () => {
    const title = element("h3", FIRST_RUN_TITLE);
    title.id = "board-first-run-title";
    const body = element("p", FIRST_RUN_BODY);
    body.className = "board-first-run-body";
    const steps = element("ol");
    FIRST_RUN_STEPS.forEach((_, index) => {
      const step = element("li");
      step.append(element("p", firstRunStep(index + 1)));
      // Step 1, Start a team, is the next step and the highlighted action.
      if (index === 0) {
        const start = button(START_A_TEAM, (event) =>
          openStartDialog(currentBoardView(), MODES.team, event.currentTarget), "team.start", "add");
        start.classList.add("primary");
        start.dataset.focusKey = "start";
        step.append(start);
      }
      steps.append(step);
    });
    const already = element("p", FIRST_RUN_ALREADY);
    already.className = "board-first-run-already";
    const next = open
      ? button(ADD_AN_OPEN_TERMINAL, () => openAddTerminal(currentBoardView(), open.id), "agent.join", "add")
      : element("p", START_AN_AGENT_TERMINAL);
    if (open) next.dataset.focusKey = "add-terminal";
    return [title, body, steps, already, next];
  }, "button", boardRegionFocus());
}

export { renderFirstRun, showsFirstRun };
