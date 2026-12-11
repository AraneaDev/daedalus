// The Team column: one card per agent, orchestrator first, and the button that adds an open
// terminal. The browser mirror of the native `agent_board::rows::team`.
import {
  ADD_AN_OPEN_TERMINAL, DETAILS, NO_AGENTS, OPEN_TERMINAL, RECONNECT, REMOVE_BLOCKED_BY_GOAL, REMOVE_BLOCKED_BY_TASKS,
  START_AN_AGENT_TERMINAL, activeAgo, cardLabel,
  cardState, clientMark, identity, liveLine, pills, roleLine, showTasksFor, teamHeading,
} from "./workbench-agent-board-copy.js";
import { boardEvents } from "./workbench-agent-model.js";
import {
  dismissWorktreeOverlay, dismissWorktreeRemoval, readWorktrees, renderWorktrees,
} from "./workbench-agent-worktrees.js";
import { button, byId, element, stableList } from "./workbench-ui.js";

let operationActions;
let drawerActions;
let addTerminalActions;

function startTeamColumn(operations, drawer, addTerminal) {
  operationActions = operations;
  drawerActions = drawer;
  addTerminalActions = addTerminal;
}

// The agents in card order: the orchestrator first, then board order.
function cardOrder(participants, orchestrator) {
  return [
    ...participants.filter(({ name }) => name === orchestrator),
    ...participants.filter(({ name }) => name !== orchestrator),
  ];
}

function cardText(text, className, attributes = {}) {
  const node = element("span", text);
  node.className = className;
  node.dataset.cardText = "";
  for (const [key, value] of Object.entries(attributes)) node.setAttribute(key, value);
  return node;
}

// The card's surface: mark, name, state and badges, identity, role and the live line. It
// filters the work to this agent; pressing it again shows everyone's.
function cardBody(view, entry, board, events, nowMs, actions) {
  const { name } = entry;
  const selected = view.filter === name;
  const body = button(null, () => actions.filterWork(view, selected ? "" : name));
  body.className = "board-card-body";
  body.dataset.focusKey = "card";
  body.setAttribute("aria-label", showTasksFor(name));
  body.setAttribute("aria-pressed", String(selected));
  const { mark, label } = clientMark(entry.client);
  const state = cardState(entry, board, events);
  const title = element("span");
  title.className = "board-card-title";
  title.append(
    cardText(mark, "board-client-mark", {
      "data-client-mark": "", "data-client": mark === "?" ? "unknown" : entry.client, "aria-label": label,
    }),
    cardText(name, "board-card-name"),
    cardText(state.label, "board-pill board-state-pill", { "data-state-pill": "", "data-tone": state.tone }),
    ...pills(entry).map((text) => cardText(text, "board-pill", { "data-pill": "" })),
  );
  body.append(title, cardText(identity(entry), "board-card-line"));
  const role = roleLine(entry, board, view.plans?.active ?? null, nowMs);
  if (role) body.append(cardText(role, "board-card-line"));
  if (entry.online) {
    const active = activeAgo(nowMs, entry.last_output_at);
    const line = liveLine(entry.last_line);
    if (line || active) {
      const live = element("span");
      live.className = "board-card-live";
      if (line) live.append(cardText(line, "board-last-line"));
      if (active) live.append(cardText(active, "board-card-age"));
      body.append(live);
    }
  }
  return { body, state };
}

// Why an agent cannot leave the board yet: it leads or is on the active goal, or it has tasks.
// The agent drawer's Remove from board says so.
function removalBlocker(view, name) {
  const active = view.plans?.active;
  if (active && (active.lead === name || active.team.includes(name))) return REMOVE_BLOCKED_BY_GOAL;
  if ([...view.state.proposals, ...view.state.tasks].some(({ to }) => to === name)) return REMOVE_BLOCKED_BY_TASKS;
  return "";
}

// The card's buttons: its terminal, or Reconnect, and Details, which opens the agent drawer.
function cardActions(view, entry, actions) {
  const { name, pane, online } = entry;
  const routine = element("div");
  routine.className = "controls board-card-actions";
  const primary = online
    ? button(OPEN_TERMINAL, () => actions.leaveAgentBoard(pane), "terminal.snapshot", "launch")
    : button(RECONNECT, () => operationActions.openReconnect(view, entry), "agent.join", "refresh");
  primary.dataset.focusKey = "primary";
  primary.setAttribute("aria-label", primary.textContent + " · " + name);
  // The drawer reads the agent's inbox as it opens.
  const details = button(DETAILS, (event) => drawerActions.openAgentDrawer(view, name, event.currentTarget),
    "agent.inbox", "chevron-right");
  details.dataset.focusKey = "details";
  details.setAttribute("aria-label", DETAILS + " · " + name);
  routine.append(primary, details);
  return routine;
}

// Cards for every agent; with only a roster read (no board yet), the cards carry text alone.
function renderTeamColumn(view, actions, roster = view.state) {
  const board = view.state ?? { ...roster, tasks: [], proposals: [] };
  const { participants, orchestrator } = roster;
  const events = view.state ? boardEvents(view) : [];
  const nowMs = Date.now();
  byId("board-team-heading").textContent = teamHeading(board);
  const signature = JSON.stringify([
    participants, orchestrator, Boolean(view.state), view.state?.tasks, view.state?.proposals, view.state?.team,
    view.plans?.active, view.filter, events.at(-1)?.sequence,
    // The ages on the cards ("· 14m", "active 1m ago") move on once a minute.
    Math.floor(nowMs / 60_000),
  ]);
  stableList(byId("board-agent-cards"), signature, () => cardOrder(participants, orchestrator).map((entry) => {
    const { name } = entry;
    const card = element("article");
    card.className = "board-agent-card";
    card.dataset.agentCard = "";
    card.dataset.focusGroup = name;
    card.setAttribute("role", "group");
    const { body, state } = cardBody(view, entry, board, events, nowMs, actions);
    card.setAttribute("aria-label", cardLabel(name, state.label, identity(entry)));
    card.toggleAttribute("data-selected", view.filter === name);
    card.append(body);
    if (view.state) card.append(cardActions(view, entry, actions));
    return card;
  }), "button", actions.boardRegionFocus());
  const openTerminal = view.state ? drawerActions.availableAgentPanes(view)[0] : null;
  const empty = byId("board-team-empty");
  empty.hidden = !view.state || participants.length > 0;
  empty.textContent = NO_AGENTS;
  const next = byId("board-team-next");
  next.hidden = empty.hidden || Boolean(openTerminal);
  next.textContent = START_AN_AGENT_TERMINAL;
  const add = byId("board-add-terminal");
  const hadFocus = document.activeElement === add;
  add.textContent = ADD_AN_OPEN_TERMINAL;
  add.hidden = !openTerminal;
  add.onclick = openTerminal ? () => addTerminalActions.openAddTerminal(view, openTerminal.id) : null;
  if (hadFocus && add.hidden) actions.boardRegionFocus().focus({ preventScroll: true });
  if (view.state) renderWorktrees(view);
}

// The Worktrees section is read quietly after every board read.
const readTeamWorktrees = (view) => void readWorktrees(view);

export {
  dismissWorktreeOverlay, dismissWorktreeRemoval, readTeamWorktrees, removalBlocker, renderTeamColumn, startTeamColumn,
};
