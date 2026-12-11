// The drawer's frame, the agent drawer and the policy popover. The frame is a header with a
// status pill, a title and its actions, a body that scrolls and a footer that stays in view;
// the task, result and goal drawers fill it from their own modules. The browser mirror of the
// native `agent_board::drawer` and `agent_board::rows::participants`.
import {
  AGENT_NO_TASKS, CANCEL, CLAIM_NEXT, CLOSE, COPY_BRIEF, KEEP, MAKE_ORCHESTRATOR, MORE_ACTIONS, OPEN_TERMINAL,
  PAUSE_NUDGES, POLICY_TITLE, RECONNECT, REMOVE_FROM_BOARD, RESUME_NUDGES, SAVE_APPROVAL_MODE, SECTION_TASKS,
  SECTION_TERMINAL, SECTION_THREAD, SEND_MESSAGE, TAIL_EMPTY, TAIL_LOADING, agentDrawerIdentity, cardState,
  drawerTaskLine, messageHeader, messageText, outcomeLabel, policyChip, policyDescription, removeAgent, removeQuestion, tailFailed,
  tailOffline, taskPill, terminalTail, threadEmpty, threadPlaceholder,
  COPY_BRIEF_FAILED,
} from "./workbench-agent-board-copy.js";
import {
  boardActions, boardRegionFocus, boardStatus, closeDrawer, currentBoardView, isCurrentBoard, openDrawer, writeBoard,
} from "./workbench-agent-board.js";
import { boardEvents, member, requireBoard } from "./workbench-agent-model.js";
import { eligibleAgentPanes } from "./workbench-agent-picker.js";
import { claimNext, managedClaimBlocker, renderWork } from "./workbench-agent-work.js";
import { localClipboardWrite } from "./workbench-client-local.js";
import { button, byId, element, on, stableList } from "./workbench-ui.js";
import { actionRpc, session } from "./workbench.js";

// What this module calls but cannot import, handed over at start: the conversation module
// registers its result drawer here, and the operations, team column and tasks modules import
// this one. `late` holds openReconnect, removalBlocker, renderTeamColumn and updateBoardPanel.
let conversation;
let late;
function startAgentDrawer(conversationActions, hooks) {
  conversation = conversationActions;
  late = hooks;
}
const openReconnect = (...args) => late.openReconnect(...args);
const removalBlocker = (...args) => late.removalBlocker(...args);
const renderTeamColumn = (...args) => late.renderTeamColumn(...args);
const updateBoardPanel = (...args) => late.updateBoardPanel(...args);

// How often an open agent drawer reads its agent's terminal again, and how many finished
// tasks and messages it lists, as natively.
const TAIL_REFRESH_MS = 2000;
const DRAWER_HISTORY = 20;

// Each drawer kind describes what the frame shows: `{ label, pill, title, actions, content,
// footer }`, where actions, content and footer are `{ signature, render }` and content or
// footer may be null. The kinds hang off the function itself, so a module evaluated before
// this one in the import cycle can still register.
function registerDrawer(kind, describe) {
  (registerDrawer.kinds ??= new Map()).set(kind, describe);
}

// Close, keyed so focus stays on it while the drawer redraws. The goal drawer's keeps the id
// the goals have always had.
function closeButton(view, kind) {
  const close = button(CLOSE, () => closeDrawer(view), null, "close");
  close.id = kind === "goal" ? "board-plan-overview" : "board-drawer-close";
  close.dataset.focusKey = "close";
  return close;
}

function paintDrawer(view, kind) {
  const panel = byId("board-drawer-panel");
  const header = byId("board-drawer-header");
  const content = byId("board-drawer-content");
  const footer = byId("board-drawer-footer");
  const describe = kind && registerDrawer.kinds?.get(kind);
  const described = view && describe ? describe(view) : null;
  header.hidden = !described;
  if (!described) {
    panel.removeAttribute("role");
    panel.removeAttribute("aria-label");
    for (const part of [content, footer]) {
      part.hidden = true;
      part.replaceChildren();
      delete part.dataset.signature;
    }
    return;
  }
  panel.setAttribute("role", "region");
  panel.setAttribute("aria-label", described.label);
  const pill = byId("board-drawer-pill");
  pill.hidden = !described.pill;
  pill.textContent = described.pill?.label ?? "";
  if (described.pill) pill.dataset.tone = described.pill.tone;
  const title = byId("board-drawer-title");
  if (title.textContent !== described.title) title.textContent = described.title;
  const actions = byId("board-drawer-actions");
  stableList(actions, JSON.stringify([kind, described.actions?.signature]), () =>
    [...(described.actions?.render() ?? []), closeButton(view, kind)], "button", title);
  content.hidden = !described.content;
  if (described.content) {
    stableList(content, JSON.stringify([kind, described.content.signature]), described.content.render,
      "button, input, textarea, [tabindex]", byId("board-drawer-close") ?? title);
  } else {
    content.replaceChildren();
    delete content.dataset.signature;
  }
  footer.hidden = !described.footer;
  if (described.footer) {
    stableList(footer, JSON.stringify([kind, described.footer.signature]), described.footer.render,
      "button, input", byId("board-drawer-close") ?? title);
  } else {
    // A footer that goes away takes its focus with it: Close keeps it in the drawer.
    const hadFocus = footer.contains(document.activeElement);
    footer.replaceChildren();
    delete footer.dataset.signature;
    if (hadFocus) (byId("board-drawer-close") ?? title).focus();
  }
}

function focusDrawerClose() {
  (byId("board-drawer-close") ?? byId("board-plan-overview"))?.focus({ preventScroll: true });
}

// The open Agent terminals not on the board yet.
function availableAgentPanes(view, workspace = session.activeWorkspace) {
  const bound = new Set((view.state?.participants ?? view.plans?.participants ?? []).map(({ pane }) => pane));
  return eligibleAgentPanes(workspace).filter(({ id }) => !bound.has(id));
}
async function requireAvailablePane(view, pane, updatePicker) {
  const workspace = await actionRpc("workspace.state", { workspace_id: view.workspace }, "WorkspaceResolved");
  if (isCurrentBoard(view)) updatePicker?.(workspace);
  requireBoard(availableAgentPanes(view, workspace).some(({ id }) => id === pane), "Choose an open, unbound Agent terminal.");
}
async function registrationFields(view, name, pane, updatePicker) {
  requireBoard(/^[A-Za-z0-9._-]{1,64}$/.test(name), "Use 1–64 letters, digits, dots, underscores, or hyphens.");
  requireBoard(!member(view, name), "This name is registered. Use Reconnect if it is offline.");
  await requireAvailablePane(view, pane, updatePicker);
  return { name, pane, deliver_brief: true };
}

// The regions that follow the roster: the policy chip, Team, the work, the conversation and
// the open drawer.
function renderMembers(view, actions) {
  renderPolicy(view);
  renderTeamColumn(view, actions);
  renderWork(view, actions);
  conversation.renderConversation(view);
  updateBoardPanel();
}

// --- The agent drawer ---

function openAgentDrawer(view, name, opener = document.activeElement) {
  if (!isCurrentBoard(view) || !member(view, name)) return;
  openDrawer(view, "agent");
  if (view.agentDrawer !== name) {
    view.agentMenu = false;
    view.confirmLeave = null;
    view.threadError = "";
    view.tail = null;
  }
  view.agentDrawer = name;
  view.drawerOpener = opener;
  updateBoardPanel();
  byId("board-drawer-body").scrollTop = 0;
  focusDrawerClose();
  void readInbox(view, name);
  pollTail(view, name);
}

function closeAgentDrawer(view, focus = true) {
  if (!view.agentDrawer) return;
  const name = view.agentDrawer;
  view.agentDrawer = null;
  view.agentMenu = false;
  view.confirmLeave = null;
  view.tail = null;
  view.tailTicket = (view.tailTicket ?? 0) + 1;
  clearTimeout(view.tailTimer);
  updateBoardPanel();
  // Replaced by another drawer: its opener is spent, not kept for the next drawer to inherit.
  if (!focus) {
    view.drawerOpener = null;
    return;
  }
  const opener = view.drawerOpener;
  view.drawerOpener = null;
  const card = byId("board-agent-cards").querySelector(`[data-focus-group="${CSS.escape(name)}"] [data-focus-key="details"]`);
  const target = [opener, card].find((node) => node?.isConnected && node.getClientRects().length);
  (target ?? boardRegionFocus()).focus();
}

// The agent's terminal, read now and every two seconds while its drawer stays open, offline
// included, so a reconnected agent's output appears without reopening. One read at a time:
// the next is armed when the last settles, a read for a drawer since closed or reopened is
// dropped, and the drawer redraws only when the lines change. Reads time out in the
// transport, so a dropped connection cannot leave one pending. A drawer reopened while a read
// is still out waits for it: the stale reply is dropped and the read for the drawer now open
// starts as it settles.
function pollTail(view, name) {
  clearTimeout(view.tailTimer);
  view.tailPaused = false;
  const ticket = view.tailTicket = (view.tailTicket ?? 0) + 1;
  if (view.tailReading) return;
  const live = () => ticket === view.tailTicket && view.agentDrawer === name && isCurrentBoard(view);
  const again = () => {
    if (!live()) return;
    view.tailTimer = setTimeout(() => {
      // A hidden tab stops reading; it reads again as soon as the tab is shown.
      if (document.hidden) view.tailPaused = true;
      else pollTail(view, name);
    }, TAIL_REFRESH_MS);
  };
  const entry = member(view, name);
  if (!entry?.online) {
    again();
    return;
  }
  view.tailReading = true;
  actionRpc("terminal.snapshot", { pane_id: entry.pane }, "Snapshot").then((snapshot) => ({
    lines: terminalTail((snapshot.rows_data ?? []).map(({ cells }) =>
      cells.map(({ text }) => text).join("").trimEnd())),
  }), (error) => ({ error: error.message })).then((tail) => {
    view.tailReading = false;
    if (!live()) {
      if (ticket !== view.tailTicket && view.agentDrawer && isCurrentBoard(view)) pollTail(view, view.agentDrawer);
      return;
    }
    const next = { name, ...tail };
    if (JSON.stringify(next) !== JSON.stringify(view.tail)) {
      view.tail = next;
      updateBoardPanel();
    }
    again();
  });
}

document.addEventListener("visibilitychange", () => {
  const view = currentBoardView();
  if (document.hidden || !view?.tailPaused) return;
  view.tailPaused = false;
  if (view.agentDrawer && isCurrentBoard(view)) pollTail(view, view.agentDrawer);
});

// The agent's inbox, read once as its drawer opens: what it was sent that the board's events
// no longer hold.
async function readInbox(view, name) {
  try {
    const reply = await actionRpc("agent.inbox", { workspace_id: view.workspace, name, after: 0 }, "AgentBus");
    if (!isCurrentBoard(view) || view.agentDrawer !== name) return;
    view.agentInbox = { name, messages: reply.messages?.events ?? [] };
    view.threadError = "";
  } catch (error) {
    if (!isCurrentBoard(view) || view.agentDrawer !== name) return;
    view.threadError = error.message;
  }
  updateBoardPanel();
}

// The brief the daemon last failed to type into the agent's pane, if it has not joined since.
function undeliveredBrief(events, name) {
  for (const event of [...events].reverse()) {
    if (event.kind === "brief_undelivered" && event.name === name) return event.brief;
    if (event.kind === "joined" && event.name === name) return null;
  }
  return null;
}

function section(text) {
  const heading = element("h3", text);
  heading.className = "board-drawer-section";
  return heading;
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

// The last rows of the agent's terminal, in the terminal font.
function tailRows(view, entry) {
  if (!entry.online) return [muted(tailOffline(entry.name))];
  const tail = view.tail?.name === entry.name ? view.tail : null;
  if (!tail) return [muted(TAIL_LOADING)];
  if (tail.error) return [muted(tailFailed(tail.error), true)];
  if (!tail.lines.length) return [muted(TAIL_EMPTY)];
  const block = element("div");
  block.className = "board-terminal-tail";
  block.dataset.terminalTail = "";
  block.append(...tail.lines.map((text) => element("div", text)));
  return [block];
}

// The agent's work: in progress, then queued, then its newest results; Claim next when it
// has a task it can take.
function taskRows(view, entry, events) {
  const { name } = entry;
  const lines = [];
  const mine = (claimed) => view.state.tasks.filter((task) => task.to === name && task.claimed === claimed);
  for (const [claimed, pill] of [[true, taskPill.forStage("claimed")], [false, taskPill.forStage("queued")]]) {
    for (const task of mine(claimed)) {
      const line = button(drawerTaskLine(pill.label, task.goal), () => boardActions.showTaskDetails(view, task.id));
      line.dataset.focusKey = "task-" + task.id;
      lines.push(line);
    }
  }
  const briefs = new Map();
  for (const event of events) {
    if (event.kind === "task_proposed" || event.kind === "task_dispatched") briefs.set(event.task.id, event.task);
  }
  const finished = events.filter((event) => event.kind === "task_finished" && event.name === name)
    .reverse().slice(0, DRAWER_HISTORY);
  for (const event of finished) {
    const goal = briefs.get(event.task)?.goal ?? event.result.split(/\r?\n/)[0] ?? "";
    const line = button(drawerTaskLine(taskPill.forOutcome(event.outcome).label, goal),
      () => boardActions.openResultDetails(view, event.sequence));
    line.dataset.focusKey = "result-" + event.sequence;
    line.setAttribute("aria-description", outcomeLabel(event.outcome));
    lines.push(line);
  }
  const list = element("div");
  list.className = "board-drawer-lines";
  list.append(...lines);
  const nodes = lines.length ? [list] : [muted(AGENT_NO_TASKS)];
  const blocker = managedClaimBlocker(view, name);
  if (entry.online && mine(false).length && blocker) nodes.push(muted(blocker));
  else if (entry.online && mine(false).length) {
    const claim = button(CLAIM_NEXT, () => claimNext(view, name, boardActions), "agent.claim");
    claim.dataset.focusKey = "claim";
    nodes.push(claim);
  }
  return nodes;
}

// Messages between the agent and anyone, oldest first: the conversation's, with what its
// inbox read added.
function threadMessages(view, events, name) {
  const inbox = view.agentInbox?.name === name ? view.agentInbox.messages : [];
  const thread = new Map();
  for (const event of [...events, ...inbox]) {
    if (event.kind === "message" && (event.from === name || event.to === name)) thread.set(event.sequence, event);
  }
  return [...thread.values()].sort((a, b) => a.sequence - b.sequence).slice(-DRAWER_HISTORY);
}

function threadRows(view, messages, name) {
  const thread = element("div");
  thread.className = "board-drawer-thread";
  thread.dataset.thread = "";
  if (!messages.length) thread.append(muted(threadEmpty(name)));
  for (const event of messages) {
    thread.append(Object.assign(element("p", messageHeader(event.at_ms ?? 0, event.from, event.to)),
      { className: "board-message-meta" }), Object.assign(element("p", messageText(event.text)), { className: "board-message-body" }));
  }
  return view.threadError ? [thread, muted(view.threadError, true)] : [thread];
}

function agentDrawer(view) {
  const name = view.agentDrawer;
  const entry = member(view, name);
  if (!entry || !view.state) {
    return { label: name, pill: null, title: name, actions: null, content: { signature: "gone", render: () => [muted("This agent is no longer on the board.")] }, footer: null };
  }
  const events = boardEvents(view);
  const state = cardState(entry, view.state, events);
  const nowMs = Date.now();
  const messages = threadMessages(view, events, name);
  const tasks = view.state.tasks.filter(({ to }) => to === name);
  const finished = events.filter((event) => event.kind === "task_finished" && event.name === name).slice(-DRAWER_HISTORY);
  return {
    label: name,
    pill: state,
    title: name,
    actions: null,
    content: {
      signature: [entry, agentDrawerIdentity(entry, nowMs), view.state.orchestrator, view.agentMenu, view.confirmLeave,
        removalBlocker(view, name), undeliveredBrief(events, name), view.tail, tasks, finished,
        view.state.managed_busy, messages, view.threadError],
      render: () => {
        const actions = element("div");
        actions.className = "controls board-drawer-row";
        const primary = entry.online
          ? button(OPEN_TERMINAL, () => boardActions.leaveAgentBoard(entry.pane), "terminal.snapshot", "launch")
          : button(RECONNECT, () => openReconnect(view, entry), "agent.join", "refresh");
        primary.dataset.focusKey = "primary";
        const more = button(MORE_ACTIONS, () => {
          view.agentMenu = !view.agentMenu;
          view.confirmLeave = null;
          updateBoardPanel();
          if (view.agentMenu) byId("board-agent-menu")?.querySelector("[role=menuitem]:not(:disabled)")?.focus();
        });
        more.id = "board-agent-more";
        more.dataset.focusKey = "more";
        more.setAttribute("aria-haspopup", "menu");
        more.setAttribute("aria-expanded", String(Boolean(view.agentMenu)));
        if (view.agentMenu) more.setAttribute("aria-controls", "board-agent-menu");
        actions.append(primary, more);
        return [
          muted(agentDrawerIdentity(entry, nowMs)), actions, ...menuRows(view, entry, events),
          section(SECTION_TERMINAL), ...tailRows(view, entry),
          section(SECTION_TASKS), ...taskRows(view, entry, events),
          section(SECTION_THREAD), ...threadRows(view, messages, name),
        ];
      },
    },
    footer: {
      signature: name,
      render: () => {
        const form = element("form");
        form.className = "board-drawer-compose";
        const field = element("input");
        field.type = "text";
        field.id = "board-thread-text";
        field.maxLength = 4096;
        field.placeholder = threadPlaceholder(name);
        field.setAttribute("aria-label", threadPlaceholder(name));
        field.autocomplete = "off";
        const send = element("button", SEND_MESSAGE);
        send.type = "submit";
        send.className = "primary";
        send.dataset.agentAction = "agent.send";
        form.append(field, send);
        form.addEventListener("submit", (event) => {
          event.preventDefault();
          const text = field.value.trim();
          if (!text) return;
          conversation.sendToAgent(view, name, text, () => {
            if (field.value.trim() === text) field.value = "";
            void conversation.readTimeline(view);
          });
        });
        return [form];
      },
    },
  };
}
registerDrawer("agent", agentDrawer);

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

// --- The policy popover ---

const policyChoices = [...document.querySelectorAll("[data-board-policy]")];
byId("board-policy-title").textContent = POLICY_TITLE;
byId("board-policy-cancel").textContent = CANCEL;
byId("save-approval-mode").textContent = SAVE_APPROVAL_MODE;
for (const choice of policyChoices) {
  byId(choice.getAttribute("aria-describedby")).textContent = policyDescription(choice.dataset.boardPolicy);
}

function renderPolicy(view) {
  const chip = byId("board-policy-chip");
  const mode = view.state?.mode;
  chip.hidden = !mode;
  if (mode) chip.textContent = policyChip(mode);
  const popover = byId("board-policy-popover");
  const open = Boolean(view.policyOpen && mode);
  popover.hidden = !open;
  chip.setAttribute("aria-expanded", String(open));
  if (!open) return;
  const chosen = view.policyDraft ?? mode;
  for (const choice of policyChoices) {
    const value = choice.dataset.boardPolicy;
    choice.setAttribute("aria-pressed", String(value === chosen));
    if (value === mode) choice.setAttribute("aria-current", "true");
    else choice.removeAttribute("aria-current");
  }
}

function openPolicy(view) {
  if (!isCurrentBoard(view) || !view.state) return;
  view.policyOpen = true;
  view.policyDraft = null;
  renderPolicy(view);
  policyChoices.find((choice) => choice.getAttribute("aria-pressed") === "true")?.focus();
}

// Closes the popover, its choice dropped, and returns to the chip.
function closePolicy(view, focus = true) {
  if (!view?.policyOpen) return false;
  view.policyOpen = false;
  view.policyDraft = null;
  renderPolicy(view);
  if (focus) byId("board-policy-chip").focus();
  return true;
}

on("board-policy-chip", "click", () => {
  const view = currentBoardView();
  if (view?.policyOpen) closePolicy(view);
  else openPolicy(view);
});
for (const choice of policyChoices) {
  choice.addEventListener("click", () => {
    const view = currentBoardView();
    if (!isCurrentBoard(view) || !view.state || view.writing) return;
    const mode = choice.dataset.boardPolicy;
    view.policyDraft = mode === view.state.mode ? null : mode;
    view.policyReviewed = view.state.mode;
    renderPolicy(view);
  });
}
on("board-policy-cancel", "click", () => closePolicy(currentBoardView()));
on("save-approval-mode", "click", () => {
  const view = currentBoardView();
  if (!isCurrentBoard(view) || !view.policyOpen) return;
  const draft = view.policyDraft;
  const reviewed = view.policyReviewed;
  if (!draft) {
    closePolicy(view);
    return;
  }
  void writeBoard(view, "agent.set_approval_mode", () => {
    if (view.state?.mode === draft) {
      closePolicy(view);
      boardStatus("Approval mode is already current.");
      return null;
    }
    requireBoard(view.policyDraft === draft && view.state.mode === reviewed,
      "The approval policy changed. Review the current policy before saving.");
    return { mode: draft };
  }, () => {
    closePolicy(view);
    return "Approval mode updated.";
  });
});
// Tab stays inside the open popover.
on("board-policy-popover", "keydown", (event) => {
  if (event.key !== "Tab") return;
  const controls = [...event.currentTarget.querySelectorAll("button:not(:disabled)")];
  const at = controls.indexOf(document.activeElement);
  const next = event.shiftKey ? (at <= 0 ? controls.length - 1 : at - 1) : (at + 1) % controls.length;
  event.preventDefault();
  controls[next]?.focus();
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

// A press outside the header menu or the approval popover closes it. Focus stays where the press
// put it: only Escape and the controls return to the opener.
document.addEventListener("pointerdown", (event) => {
  if (!moreMenu.hidden && !byId("board-more-anchor").contains(event.target)) setHeaderMenu(false);
  const view = currentBoardView();
  if (view?.policyOpen && !byId("board-policy-anchor").contains(event.target)) closePolicy(view, false);
});

// Escape closes what is open on top first: the popover, the header's menu, the agent drawer's
// menu or removal question. Returns whether it closed something.
function dismissOverlay(view) {
  return closePolicy(view) || dismissHeaderMenu() || dismissAgentMenu(view);
}

export {
  availableAgentPanes, closeAgentDrawer, closePolicy, dismissOverlay, focusDrawerClose, openAgentDrawer, paintDrawer,
  registerDrawer, registrationFields, renderMembers, renderPolicy, requireAvailablePane, startAgentDrawer,
};
