// The Team column: one card per agent, orchestrator first, and the button that adds an open
// terminal. The browser mirror of the native `agent_board::rows::team`.
import {
  ADD_AN_OPEN_TERMINAL, DETAILS, NO_AGENTS, OPEN_TERMINAL, RECONNECT, START_AN_AGENT_TERMINAL, activeAgo, cardLabel,
  cardState, clientMark, identity, liveLine, pills, roleLine, showTasksFor, teamHeading,
} from "./workbench-agent-board-copy.js";
import { boardEvents, member, requireBoard } from "./workbench-agent-model.js";
import { button, byId, element, stableList } from "./workbench-ui.js";

let operationActions;
let participantActions;
let addTerminalActions;

function startTeamColumn(operations, participants, addTerminal) {
  operationActions = operations;
  participantActions = participants;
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

// Removal takes two steps: the first press only asks, so a stray click cannot drop an agent.
function removalBlocker(view, name) {
  const active = view.plans?.active;
  if (active && (active.lead === name || active.team.includes(name))) {
    return "Close the active goal before removing this participant.";
  }
  if ([...view.state.proposals, ...view.state.tasks].some(({ to }) => to === name)) {
    return "Finish or cancel this participant’s assignments before removing them.";
  }
  return "";
}

function removalConfirmation(view, name, actions) {
  const confirm = element("div");
  confirm.className = "participant-confirm";
  confirm.setAttribute("role", "group");
  confirm.setAttribute("aria-label", "Remove " + name);
  const question = element("p", "Remove " + name + " from the board? It stops receiving tasks until it registers again.");
  const choices = element("div");
  choices.className = "controls";
  const keepFocusOn = (key) => byId("board-agent-cards").querySelector(
    `[data-focus-group="${CSS.escape(name)}"] [data-focus-key="${key}"]`)?.focus();
  const remove = button("Remove participant", () => {
    view.confirmLeave = null;
    void actions.writeBoard(view, "agent.leave", () => {
      requireBoard(member(view, name), "This participant is no longer registered.");
      const blocker = removalBlocker(view, name);
      requireBoard(!blocker, blocker);
      return { name };
    }, () => "Participant removed.");
  }, "agent.leave", "close");
  remove.classList.add("danger");
  remove.setAttribute("aria-label", "Confirm removing " + name);
  const keep = button("Keep participant", () => {
    view.confirmLeave = null;
    renderTeamColumn(view, actions);
    keepFocusOn("remove-participant");
  }, null, "chevron-left");
  keep.dataset.focusKey = "keep-participant";
  choices.append(remove, keep);
  confirm.append(question, choices);
  return confirm;
}

// The card's buttons: the routine ones on one row, board administration after them, and
// removal apart at the end of the last row.
function cardActions(view, entry, actions) {
  const { name, pane, online } = entry;
  const orchestrator = view.state.orchestrator;
  const routine = element("div");
  routine.className = "controls board-card-actions";
  const primary = online
    ? button(OPEN_TERMINAL, () => actions.leaveAgentBoard(pane), "terminal.snapshot", "launch")
    : button(RECONNECT, () => operationActions.openReconnect(view, entry), "agent.join", "refresh");
  primary.dataset.focusKey = "primary";
  primary.setAttribute("aria-label", primary.textContent + " · " + name);
  // Until the agent drawer exists, Details shows the agent's thread: the conversation narrowed
  // to its messages both ways and its results.
  const details = button(DETAILS, () => actions.showAgentConversation(view, name), "agent.inbox", "chevron-right");
  details.dataset.focusKey = "details";
  details.setAttribute("aria-label", DETAILS + " · " + name);
  routine.append(primary, details);
  const admin = element("div");
  admin.className = "controls participant-admin-group";
  if (online && orchestrator !== name) {
    const lead = button("Set orchestrator", () =>
      void actions.writeBoard(view, "agent.select_orchestrator", () => {
        requireBoard(member(view, name)?.online, "This participant is offline.");
        return { name };
      }, () => "Orchestrator selected."), "agent.select_orchestrator", "check");
    lead.classList.add("participant-admin");
    lead.setAttribute("aria-label", lead.textContent + " · " + name);
    admin.append(lead);
  }
  // The switch's label names what a click does.
  const nudgesOn = entry.nudges !== false;
  const nudges = button(nudgesOn ? "Pause nudges" : "Resume nudges", () =>
    void actions.writeBoard(view, "agent.set_nudges", () => {
      requireBoard(member(view, name), "This participant is no longer registered.");
      return { name, enabled: !nudgesOn };
    }, () => nudgesOn ? "Nudges paused." : "Nudges resumed."), "agent.set_nudges");
  nudges.classList.add("participant-admin");
  nudges.dataset.focusKey = "nudges";
  nudges.setAttribute("aria-label", nudges.textContent + " · " + name);
  admin.append(nudges);
  const leave = button("Remove", () => {
    view.confirmLeave = name;
    renderTeamColumn(view, actions);
    byId("board-agent-cards").querySelector('[data-focus-key="keep-participant"]')?.focus();
  }, "agent.leave", "close");
  leave.classList.add("participant-admin", "board-card-remove");
  leave.dataset.focusKey = "remove-participant";
  leave.setAttribute("aria-label", "Remove participant " + name);
  const blocker = removalBlocker(view, name);
  leave.disabled = Boolean(blocker);
  admin.append(leave);
  return { routine, admin, blocker, leave };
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
    view.plans?.active, view.filter, view.confirmLeave, events.at(-1)?.sequence,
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
    if (!view.state) return card;
    const { routine, admin, blocker, leave } = cardActions(view, entry, actions);
    if (view.confirmLeave === name && !blocker) {
      card.append(routine, removalConfirmation(view, name, actions));
      return card;
    }
    card.append(routine, admin);
    if (blocker) {
      const reason = element("p", blocker);
      reason.className = "board-meta participant-removal-reason";
      reason.id = "participant-removal-reason-" + encodeURIComponent(name);
      leave.setAttribute("aria-describedby", reason.id);
      card.append(reason);
    }
    return card;
  }), "button", actions.boardRegionFocus());
  const openTerminal = view.state ? participantActions.availableAgentPanes(view)[0] : null;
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
}

export { removalBlocker, renderTeamColumn, startTeamColumn };
