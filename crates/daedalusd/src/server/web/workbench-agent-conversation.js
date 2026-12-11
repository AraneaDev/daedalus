// The Conversation column: one feed of messages, results and the board's other events, newest
// at the bottom, with the box the person writes in under it. The filters stay pinned above the
// feed and the box under it. The browser mirror of the native `agent_board::rows::conversation`.
import {
  CHECK_FOR_NEW_EVENTS, COMPOSE_LABEL, COMPOSE_PLACEHOLDER, CONVERSATION_EMPTY, CONVERSATION_GAP, CONVERSATION_LOADING,
  CONVERSATION_NO_MATCH, CONVERSATION_SHOW_EVERYTHING, COPY_BRIEF, DETAILS, EVERYONE, FILTER_ALL, FILTER_MESSAGES,
  FILTER_RESULTS, FOLLOW_UP_TASK, PERSON, SEND_MESSAGE, TEAM, agentPickerLabel, bareMention, clock,
  composeAddress, eventLine,
  foldLine, foldToggle, isRoutine, messageHeader, messageText, outcomeLabel, resultCardLabel, resultOwner, taskPill, unknownAgent,
  COPY_BRIEF_FAILED, messageSent,
} from "./workbench-agent-board-copy.js";
import {
  agentRead, boardRegionFocus, boardStatus, clearBoardStatus, closeDrawer, currentBoardView, isCurrentBoard,
  openDrawer, renderBoardRegions, writeBoard,
} from "./workbench-agent-board.js";
import { focusDrawerClose, registerDrawer } from "./workbench-agent-drawer.js";
import { agentClientLabel, boardEvents, boardParticipants, member, policyLabel } from "./workbench-agent-model.js";
import { openDispatch } from "./workbench-agent-operations.js";
import { boardBrief, frontDrawer, updateBoardPanel } from "./workbench-agent-tasks.js";
import { outcomeOf, outcomeTones, pill } from "./workbench-agent-work.js";
import { localClipboardWrite } from "./workbench-client-local.js";
import { button, byId, element, on, stableList } from "./workbench-ui.js";

// The result lines a card shows before Details.
const RESULT_LINES = 3;
// The filter buttons, in the native board's order.
const kindLabels = { all: FILTER_ALL, messages: FILTER_MESSAGES, results: FILTER_RESULTS };
const kindEvents = { messages: "message", results: "task_finished" };

for (const control of byId("board-conversation-filters").querySelectorAll("[data-conversation-kind]")) {
  control.textContent = kindLabels[control.dataset.conversationKind];
}
const refresh = byId("refresh-timeline");
refresh.setAttribute("aria-label", CHECK_FOR_NEW_EVENTS);
refresh.title = CHECK_FOR_NEW_EVENTS;
refresh.querySelector(".board-refresh-tooltip").textContent = CHECK_FOR_NEW_EVENTS;
byId("board-compose-text").setAttribute("aria-label", COMPOSE_LABEL);
byId("board-compose-text").placeholder = COMPOSE_PLACEHOLDER;
byId("board-compose-send").textContent = SEND_MESSAGE;

function appendEventPage(prior, page) {
  return {
    cursor: page.cursor,
    events: [...(page.gap ? [] : prior.events), ...page.events].slice(-512),
    gap: prior.gap || page.gap,
  };
}
function describeAgentEvent(event) {
  switch (event.kind) {
    case "joined": return "Agent joined · " + event.name;
    case "participant_left": return "Agent left · " + event.name;
    case "orchestrator_selected": return "Orchestrator selected · " + event.name;
    case "approval_mode_changed": return "Approval policy · " + policyLabel(event.mode);
    case "task_proposed": return "Task proposed · " + event.task.goal + " → " + event.task.to;
    case "task_dispatched": return "Task queued · " + event.task.goal + " → " + event.task.to;
    case "task_claimed": return "Task claimed · " + event.name + " · " + event.task.slice(0, 8);
    case "task_rejected": return "Proposal rejected · " + event.to;
    case "task_cancelled": return "Task cancelled · " + event.by + " → " + event.to;
    case "message": return event.from + " → " + event.to + " · " + event.text;
    case "task_finished": return resultLabel(event) + " · " + event.result;
    case "plan_task_ready": return "Plan task ready · " + event.task_id + " → " + event.assignee;
    case "plan_sent_back": return "Plan sent back · " + event.lead;
    case "plan_task_reported": return "Plan task " + outcomeLabel(event.outcome) + " · " + event.assignee + " · " + event.task_id;
    case "brief_undelivered": return "Brief not delivered · " + event.name;
    case "agent_requested": return "Agent requested · " + event.request.from + " · " + agentClientLabel(event.request.client) + " as " + event.request.role;
    case "agent_request_started": return "Agent request started · " + event.name;
    case "agent_request_declined": return "Agent request declined · " + event.role;
    default: return "Agent Board updated";
  }
}
function resultLabel(event) {
  return outcomeLabel(event.outcome) + " · " + event.name;
}

// The names an event involves, for the Agent filter.
function eventParticipants(event) {
  switch (event.kind) {
    case "task_proposed":
    case "task_dispatched": return [event.task.from, event.task.to];
    case "task_cancelled": return [event.by, event.to];
    case "message": return [event.from, event.to];
    case "task_rejected": return [event.to];
    case "joined":
    case "participant_left":
    case "orchestrator_selected":
    case "task_claimed":
    case "task_finished":
    case "brief_undelivered":
    case "agent_request_started": return [event.name];
    case "plan_task_ready": return [event.assignee];
    case "plan_sent_back": return [event.lead];
    case "plan_task_reported": return [event.assignee, event.lead];
    case "agent_requested": return [event.request.from];
    default: return [];
  }
}
// The kinds the feed shows; an event of a kind this page does not know stays out, as natively.
const knownKinds = new Set([
  "joined", "participant_left", "orchestrator_selected", "approval_mode_changed", "task_proposed", "task_dispatched",
  "task_claimed", "task_rejected", "task_cancelled", "message", "task_finished", "plan_task_ready", "plan_sent_back",
  "plan_task_reported", "brief_undelivered", "agent_requested", "agent_request_started", "agent_request_declined",
]);

// A task's goal from the brief the timeline kept, or its id.
function taskLabel(task, briefs) {
  return briefs.get(task)?.goal || "Task " + task;
}
// An event as a quiet line names it; a claim names its task's goal when the brief is kept.
function eventText(event, briefs) {
  if (event.kind === "task_claimed") return "Task claimed · " + event.name + " · " + taskLabel(event.task, briefs);
  return describeAgentEvent(event);
}

// The agents the picker offers: everyone on the board and everyone the feed names.
function pickerNames(view, events) {
  const names = new Set(boardParticipants(view).map(({ name }) => name));
  for (const event of events) for (const name of eventParticipants(event)) names.add(name);
  for (const name of [PERSON, TEAM, "", undefined]) names.delete(name);
  return [...names].sort();
}

// Groups consecutive routine events into runs; a lone routine event stays on its own.
function entries(events) {
  const grouped = [];
  let run = [];
  const flush = () => {
    if (run.length === 1) grouped.push({ event: run[0] });
    else if (run.length) grouped.push({ run });
    run = [];
  };
  for (const event of events) {
    if (isRoutine(event)) run.push(event);
    else {
      flush();
      grouped.push({ event });
    }
  }
  flush();
  return grouped;
}

// The conversation's view state: which filter, which agent, which runs are open, the box's
// refusal and whether a message from the person is on its way.
function conversationState(view) {
  view.conversation ??= {
    kind: "all", agent: "", pickerOpen: false, open: new Set(), error: "", sending: false, pinned: true,
  };
  return view.conversation;
}

function renderFilters(view, names, selected) {
  const state = conversationState(view);
  const filters = byId("board-conversation-filters");
  for (const control of filters.querySelectorAll("[data-conversation-kind]")) {
    control.setAttribute("aria-pressed", String(control.dataset.conversationKind === state.kind));
  }
  const picker = byId("board-conversation-agent");
  picker.textContent = agentPickerLabel(selected);
  picker.setAttribute("aria-expanded", String(state.pickerOpen));
  const list = byId("board-conversation-agents");
  list.hidden = !state.pickerOpen;
  const choices = [[null, EVERYONE], ...names.map((name) => [name, name])];
  stableList(list, JSON.stringify([choices, selected]), () => choices.map(([name, label]) => {
    const choice = button(label, () => chooseAgent(view, name));
    choice.setAttribute("aria-pressed", String(name === selected));
    return choice;
  }));
}

function chooseAgent(view, name) {
  if (!isCurrentBoard(view)) return;
  selectConversation(view, { agent: name ?? "" });
  byId("board-conversation-agent").focus();
}

// Applies a conversation filter. The feed opens on its newest entry again, and an open picker
// closes.
function selectConversation(view, { kind = conversationState(view).kind, agent = conversationState(view).agent }) {
  const state = conversationState(view);
  if (state.kind !== kind || state.agent !== agent) state.pinned = true;
  state.kind = kind;
  state.agent = agent;
  state.pickerOpen = false;
  closeResultDetails(view, false);
  renderConversation(view);
}

// A result as a card: the outcome pill, the time, the task's goal, the first lines of the
// result, and Details and Follow-up task. Its buttons say whose result they act on.
function resultCard(view, event, briefs) {
  const outcome = outcomeOf(event.outcome);
  const goal = taskLabel(event.task, briefs);
  const card = element("article");
  card.className = "board-result-card";
  card.setAttribute("aria-label", resultCardLabel(outcome, event.name, goal));
  card.append(pill(outcomeLabel(outcome), outcomeTones[outcome]));
  const time = clock(event.at_ms ?? 0);
  if (time !== null) card.append(Object.assign(element("p", time), { className: "board-meta" }));
  card.append(Object.assign(element("p", goal), { className: "board-result-goal" }));
  const lines = event.result.split(/\r?\n/);
  const first = lines.findIndex((line) => line.trim());
  for (const line of first < 0 ? [] : lines.slice(first, first + RESULT_LINES)) {
    card.append(Object.assign(element("p", line.trimEnd()), { className: "board-result-line" }));
  }
  const details = button(DETAILS, () => openResultDetails(view, event.sequence), null, "chevron-right");
  details.dataset.resultSequence = event.sequence;
  details.dataset.focusKey = "details";
  const followUp = button(FOLLOW_UP_TASK, () => {
    const selected = view.timelineResults.get(event.sequence);
    if (isCurrentBoard(view) && !view.operation && selected) openDispatch(view, selected.brief, selected.event.result);
  }, "agent.dispatch", "forward");
  followUp.dataset.focusKey = "follow-up";
  const owner = resultOwner(outcome, event.name);
  for (const control of [details, followUp]) control.setAttribute("aria-description", owner);
  const controls = element("div");
  controls.className = "controls";
  controls.append(details, followUp);
  card.append(controls);
  return card;
}

// The daemon could not type the brief into the pane, so the reader can copy it to the agent by hand.
function copyBrief(brief) {
  const copy = button(COPY_BRIEF, async () => {
    const view = currentBoardView();
    try {
      await localClipboardWrite(brief);
      if (view) boardStatus("Brief copied.");
    } catch {
      if (view) boardStatus(COPY_BRIEF_FAILED, true);
    }
  });
  copy.dataset.focusKey = "copy-brief";
  return copy;
}

const quiet = (text) => Object.assign(element("span", text), { className: "board-event" });
function eventRow(...content) {
  const item = element("li");
  item.className = "board-event-row";
  item.append(...content);
  return item;
}
const line = (event, briefs) => eventLine(event.at_ms ?? 0, eventText(event, briefs));

// The feed's entries as [key, signature, render] triples, oldest first.
function feedItems(view, visible, briefs) {
  const state = conversationState(view);
  return entries(visible).flatMap((entry) => {
    if (entry.run) {
      const [first, ...rest] = entry.run;
      const sequences = entry.run.map((event) => event.sequence);
      // A run stays open by any of its events, so it stays open as it grows and as the
      // window drops its oldest events.
      const open = sequences.some((sequence) => state.open.has(sequence));
      const key = "run-" + first.sequence;
      const texts = entry.run.map((event) => line(event, briefs));
      const render = () => {
        const item = element("li");
        item.className = "board-fold";
        item.dataset.focusGroup = key;
        const summary = open ? texts[0] : foldLine(first.at_ms ?? 0, first, rest.length, undefined, describeAgentEvent);
        // The row is updated in place as the run grows, so the toggle reads the run it is in
        // when pressed rather than the one it was drawn for.
        const toggle = button(foldToggle(rest.length, open), () => {
          const row = toggle.closest("li");
          const members = JSON.parse(row?.dataset.entrySequences ?? "[]");
          if (members.some((sequence) => state.open.has(sequence))) {
            for (const sequence of members) state.open.delete(sequence);
          } else {
            for (const sequence of members) state.open.add(sequence);
          }
          renderConversation(view);
        });
        toggle.dataset.focusKey = "fold";
        toggle.setAttribute("aria-expanded", String(open));
        // The run's count is its own aria-hidden node: the log would announce it each time it
        // changes, and the toggle already says how many events it folds.
        const line = Object.assign(element("span"), { className: "board-fold-line" });
        const split = open ? -1 : summary.lastIndexOf(" · ");
        if (split < 0) line.textContent = summary;
        else {
          const count = element("span", summary.slice(split));
          count.setAttribute("aria-hidden", "true");
          line.append(summary.slice(0, split), count);
        }
        item.append(line, toggle);
        return item;
      };
      const items = [[key, JSON.stringify([open, texts[0], rest.length]), render, sequences]];
      if (open) {
        rest.forEach((event, index) => items.push(["row-" + event.sequence,
          JSON.stringify(texts[index + 1]), () => eventRow(quiet(texts[index + 1]))]));
      }
      return items;
    }
    const { event } = entry;
    const key = "event-" + event.sequence;
    if (event.kind === "message") {
      const header = messageHeader(event.at_ms ?? 0, event.from, event.to);
      return [[key, JSON.stringify([header, event.text]), () => {
        const item = element("li");
        item.className = "board-message";
        item.append(Object.assign(element("p", header), { className: "board-message-meta" }),
          Object.assign(element("p", messageText(event.text)), { className: "board-message-body" }));
        return item;
      }]];
    }
    if (event.kind === "task_finished") {
      return [[key, JSON.stringify([event, taskLabel(event.task, briefs), clock(event.at_ms ?? 0)]), () => {
        const item = element("li");
        item.dataset.focusGroup = "result-" + event.sequence;
        item.append(resultCard(view, event, briefs));
        return item;
      }]];
    }
    const text = line(event, briefs);
    if (event.kind === "brief_undelivered") {
      return [[key, JSON.stringify([text, event.brief]), () => {
        const item = eventRow(quiet(text), copyBrief(event.brief));
        item.dataset.focusGroup = key;
        return item;
      }]];
    }
    const sequences = isRoutine(event) ? [event.sequence] : undefined;
    return [[key, JSON.stringify(text), () => eventRow(quiet(text)), sequences]];
  });
}

// Brings the feed up to date in place, so the log announces only what is new. A shown entry
// keeps its row: a changed one is updated where it stands, a routine event that a run absorbs
// or that loses its oldest events keeps the run's row, and entries that left the window or the
// filter are removed. Only entries not shown before are inserted.
function renderFeed(feed, items) {
  const byKey = new Map([...feed.children].map((node) => [node.dataset.entryKey, node]));
  const used = new Set();
  const claim = ([key, , , sequences]) => {
    const exact = byKey.get(key);
    if (exact && !used.has(exact)) return exact;
    if (!sequences) return null;
    // A run keyed by an event the window dropped, or a lone event that became a run.
    return [...feed.children].find((node) => !used.has(node) && !items.some(([other]) => other === node.dataset.entryKey) &&
      node.dataset.entrySequences && JSON.parse(node.dataset.entrySequences).some((sequence) => sequences.includes(sequence))) ?? null;
  };
  const active = document.activeElement;
  const hadFocus = feed.contains(active);
  const nodes = items.map((item) => {
    const [key, signature, render, sequences] = item;
    let node = claim(item);
    if (!node) node = render();
    else if (node.dataset.entrySignature !== signature) patch(node, render());
    used.add(node);
    // Only differing values are written: rewriting an equal one still counts as a change.
    const marks = { entryKey: key, entrySignature: signature, entrySequences: sequences && JSON.stringify(sequences) };
    for (const [name, value] of Object.entries(marks)) {
      if (value === undefined) delete node.dataset[name];
      else if (node.dataset[name] !== value) node.dataset[name] = value;
    }
    return node;
  });
  for (const node of [...feed.children]) if (!used.has(node)) node.remove();
  let cursor = feed.firstChild;
  for (const node of nodes) {
    if (node === cursor) cursor = cursor.nextSibling;
    else feed.insertBefore(node, cursor);
  }
  if (hadFocus && !feed.contains(active)) boardRegionFocus().focus({ preventScroll: true });
}

// Makes a shown row read like a freshly drawn one while keeping its nodes, so a screen reader
// hears only the text that changed. Rows whose shape changed take the fresh children.
function patch(target, source) {
  if (target.nodeType === Node.TEXT_NODE) {
    if (target.nodeValue !== source.nodeValue) target.nodeValue = source.nodeValue;
    return;
  }
  for (const { name } of [...target.attributes]) {
    if (!source.hasAttribute(name) && !name.startsWith("data-entry-")) target.removeAttribute(name);
  }
  for (const { name, value } of source.attributes) {
    if (target.getAttribute(name) !== value) target.setAttribute(name, value);
  }
  const from = [...target.childNodes];
  const to = [...source.childNodes];
  if (from.length === to.length && from.every((node, index) => node.nodeName === to[index].nodeName)) {
    from.forEach((node, index) => patch(node, to[index]));
  } else {
    target.replaceChildren(...to);
  }
}

// The conversation column scrolls on its own on wide boards; there it follows its newest entry
// while the person reads at the bottom, and again after a filter changes. Scrolling up stops
// following; scrolling back to the bottom resumes it.
function conversationScroller() {
  const region = byId("board-conversation");
  return /auto|scroll/.test(getComputedStyle(region).overflowY) ? region : null;
}
const atBottom = (scroller) => scroller.scrollHeight - scroller.clientHeight - scroller.scrollTop < 2;
on("board-conversation", "scroll", () => {
  const view = currentBoardView();
  const scroller = conversationScroller();
  if (view && scroller) conversationState(view).pinned = atBottom(scroller);
});
// The column shrinks and grows with the board's status lines and the window; it stays on its
// newest entry while following.
new ResizeObserver(() => {
  const view = currentBoardView();
  const scroller = conversationScroller();
  if (view && isCurrentBoard(view) && scroller && conversationState(view).pinned) {
    scroller.scrollTop = scroller.scrollHeight;
  }
}).observe(byId("board-conversation"));

function renderConversation(view) {
  if (!isCurrentBoard(view)) return;
  const state = conversationState(view);
  const events = boardEvents(view).filter(({ kind }) => knownKinds.has(kind));
  const briefs = new Map();
  for (const event of events) {
    if (event.kind === "task_proposed" || event.kind === "task_dispatched") briefs.set(event.task.id, event.task);
  }
  view.timelineResults = new Map(events.filter(({ kind }) => kind === "task_finished")
    .map((event) => [event.sequence, { event, brief: briefs.get(event.task) }]));
  const names = pickerNames(view, events);
  const selected = names.includes(state.agent) ? state.agent : null;
  renderFilters(view, names, selected);
  const visible = events.filter((event) => (!kindEvents[state.kind] || event.kind === kindEvents[state.kind]) &&
    (!selected || eventParticipants(event).includes(selected)));
  const scroller = conversationScroller();
  renderFeed(byId("board-feed"), feedItems(view, visible, briefs));
  // A background read keeps the settled status; only a first or asked-for read announces loading.
  const announcing = Boolean(view.timelineRead && view.timelineAnnounce);
  const filteredOut = !visible.length && events.length > 0;
  const status = announcing ? CONVERSATION_LOADING : view.timelineError ||
    (view.timeline.gap ? CONVERSATION_GAP : !events.length && view.timelineLoaded ? CONVERSATION_EMPTY :
      filteredOut ? CONVERSATION_NO_MATCH : "");
  const notice = byId("board-conversation-status");
  notice.toggleAttribute("data-error", Boolean(!announcing && view.timelineError));
  if (notice.textContent !== status) notice.textContent = status;
  const next = byId("board-conversation-next");
  const nextText = !announcing && !view.timelineError && filteredOut ? CONVERSATION_SHOW_EVERYTHING : "";
  next.hidden = !nextText;
  if (next.textContent !== nextText) next.textContent = nextText;
  renderCompose(view);
  // Last, once everything above and below the feed has its height.
  if (scroller && state.pinned) scroller.scrollTop = scroller.scrollHeight;
}

function renderCompose(view) {
  const error = byId("board-compose-error");
  const text = conversationState(view).error;
  if (!text) {
    error.hidden = true;
    if (error.textContent) error.textContent = "";
    return;
  }
  if (!error.hidden) {
    if (error.textContent !== text) error.textContent = text;
    return;
  }
  // A live region announces text that appears in it after it is shown: show it empty first and
  // fill it a frame later.
  error.textContent = "";
  error.hidden = false;
  requestAnimationFrame(() => {
    const now = conversationState(view).error;
    if (!error.hidden && now && error.textContent !== now) error.textContent = now;
  });
}
// Changing the draft ends the refusal the old one earned.
on("board-compose-text", "input", () => {
  const view = currentBoardView();
  if (!view || !conversationState(view).error) return;
  conversationState(view).error = "";
  renderCompose(view);
});

// The feed, the result drawer and the regions that read the board's events.
function renderTimeline(view) {
  renderConversation(view);
  renderResultDetails(view);
  // The cards' state, the Needs you rows and Done follow the events.
  renderBoardRegions(view);
}

function openResultDetails(view, sequence) {
  if (!isCurrentBoard(view) || view.operation || !view.timelineResults.has(sequence)) return;
  // Closing returns to the Done card when that is where the result was opened.
  view.resultFromWork = byId("board-columns").contains(document.activeElement);
  openDrawer(view, "result");
  view.resultDetail = sequence;
  renderResultDetails(view);
  byId("board-drawer-body").scrollTop = 0;
  focusDrawerClose();
}

function closeResultDetails(view, focus = true) {
  if (view.resultDetail === null) return;
  const sequence = view.resultDetail;
  view.resultDetail = null;
  renderResultDetails(view);
  if (focus) {
    // Only a row that is rendered and shown takes focus: Done holds its newest results and the
    // feed follows its filters, so the result may be in neither.
    const shown = (node) => node?.isConnected && node.getClientRects().length > 0 ? node : null;
    const card = view.resultFromWork &&
      shown(byId("board-columns").querySelector(`[data-focus-group="result-${sequence}"] button`));
    const result = shown([...byId("board-feed").querySelectorAll("[data-result-sequence]")]
      .find((button) => button.dataset.resultSequence === String(sequence)));
    (card || result || boardRegionFocus())?.focus();
  }
}

// Closes every drawer layer that covers the conversation, innermost first, so focus can move
// into it. What a drawer would return focus to is dropped: the caller moves focus on. As native
// `uncover_conversation`.
function uncoverConversation(view) {
  // A layer that does not close still ends the walk.
  for (let layer = 0; layer < 8 && frontDrawer(view); layer++) closeDrawer(view);
  view.drawerOpener = null;
  view.drawerAttention = null;
}

// "Show all in Conversation" under Done: the conversation's results, for one agent or everyone.
function showResults(view, name) {
  if (!isCurrentBoard(view)) return;
  uncoverConversation(view);
  selectConversation(view, { kind: "results", agent: name });
  byId("board-conversation-filters").querySelector('[data-conversation-kind="results"]').focus();
}

// Reply in Needs you: the box names the agent that asked, and takes focus.
function replyTo(view, name) {
  if (!isCurrentBoard(view)) return;
  uncoverConversation(view);
  const field = byId("board-compose-text");
  field.value = "@" + name + " ";
  conversationState(view).error = "";
  renderCompose(view);
  field.focus();
  field.setSelectionRange(field.value.length, field.value.length);
}

function markSelectedResult(view) {
  for (const control of byId("board-feed").querySelectorAll("[data-result-sequence]")) {
    if (control.dataset.resultSequence === String(view.resultDetail)) control.setAttribute("aria-current", "true");
    else control.removeAttribute("aria-current");
  }
}

// The result drawer: the outcome's pill, the task's goal, who reported it, the brief and the
// result, with "Follow-up task" in the footer. The browser mirror of the native `result_rows`.
function resultDrawer(view) {
  const result = view.timelineResults.get(view.resultDetail);
  if (!result) {
    return { label: "Result details", pill: null, title: "Result details", actions: null, footer: null,
      content: { signature: "gone", render: () => [element("p", "This result is no longer available.")] } };
  }
  const { event, brief } = result;
  const outcome = outcomeOf(event.outcome);
  return {
    label: "Result details",
    pill: taskPill.forOutcome(outcome),
    title: brief?.goal ?? "Result details",
    actions: null,
    content: {
      signature: [view.resultDetail, result],
      render: () => {
        const owner = element("h3", resultOwner(outcome, event.name));
        owner.className = "board-drawer-section";
        const text = element("p", event.result);
        text.className = "board-result";
        return [owner, brief ? boardBrief(brief, { includeGoal: true, inspector: true }) : element("p", "Task " + event.task), text];
      },
    },
    footer: {
      signature: view.resultDetail,
      render: () => {
        const followUp = button(FOLLOW_UP_TASK, () => {
          const selected = view.timelineResults.get(event.sequence);
          if (isCurrentBoard(view) && !view.operation && view.resultDetail === event.sequence && selected) {
            openDispatch(view, selected.brief, selected.event.result);
          }
        }, "agent.dispatch", "forward");
        followUp.classList.add("primary");
        return [followUp];
      },
    },
  };
}
registerDrawer("result", resultDrawer);

function renderResultDetails(view) {
  markSelectedResult(view);
  updateBoardPanel();
}

// While another board write is in flight a send waits for it and then goes out, as native
// queues it. One send waits at a time: a second press before then queues nothing more. The draft
// stays in the box, and the box is read again when the write settles.
function queueBehindWrite(view, send) {
  if (!view.writing) return false;
  const state = conversationState(view);
  if (state.queued) return true;
  state.queued = true;
  view.afterWrite = () => {
    state.queued = false;
    if (isCurrentBoard(view)) send();
  };
  return true;
}

// Sends what the box holds: to the agent it names first, or to the whole team, from the
// person. One message at a time: a second Enter or click while one is on its way sends nothing.
function sendConversation(view) {
  if (!isCurrentBoard(view) || !view.state) return;
  const state = conversationState(view);
  const field = byId("board-compose-text");
  const address = composeAddress(field.value);
  if (!address) {
    // A draft that only names an agent says what is missing, as native.
    const bare = bareMention(field.value);
    if (bare && !state.sending) {
      state.error = bare;
      renderCompose(view);
    }
    return;
  }
  // A second press while this message is on its way sends nothing.
  if (state.sending) return;
  const { to, text } = address;
  if (queueBehindWrite(view, () => sendConversation(view))) return;
  if (to !== TEAM && !member(view, to)) {
    state.error = unknownAgent(to);
    renderCompose(view);
    return;
  }
  state.error = "";
  renderCompose(view);
  sendToAgent(view, to, text, () => {
    // A sent message leaves the box empty, unless the person already wrote something else.
    const now = composeAddress(field.value);
    if (isCurrentBoard(view) && now?.to === to && now.text === text) {
      field.value = "";
      // A message the Agent filter would hide shows under Everyone instead, as native.
      if (state.agent && state.agent !== to) {
        state.agent = "";
        state.pinned = true;
        renderConversation(view);
      }
    }
  });
}

// Sends one message from the person, from the conversation's box or an agent drawer's: one at
// a time, so a second Enter or click while one is on its way sends nothing.
function sendToAgent(view, to, text, sent) {
  if (!isCurrentBoard(view) || !view.state) return;
  const state = conversationState(view);
  if (state.sending) return;
  if (queueBehindWrite(view, () => sendToAgent(view, to, text, sent))) return;
  state.sending = true;
  void writeBoard(view, "agent.send", () => ({ from: PERSON, to, text }), () => {
    sent();
    return messageSent(to);
  }).finally(() => { state.sending = false; });
}
on("board-compose", "submit", (event) => {
  event.preventDefault();
  sendConversation(currentBoardView());
});

function readTimeline(view, { explicit = false } = {}) {
  if (!isCurrentBoard(view) || !view.state) return Promise.resolve(false);
  if (view.timelineRead) {
    if (explicit && !view.timelineAnnounce) {
      view.timelineAnnounce = true;
      renderTimeline(view);
    }
    return view.timelineRead;
  }
  view.timelineAnnounce = explicit || !view.timelineLoaded;
  view.timelineRead = fetchTimeline(view).then((updated) => {
    if (updated) {
      view.timelineLoaded = true;
      view.timelineError = "";
      if (isCurrentBoard(view)) clearBoardStatus("timeline-read");
    }
    return updated;
  }, (error) => {
    view.timelineError = error.message;
    return false;
  }).finally(() => {
    view.timelineRead = null;
    if (isCurrentBoard(view)) renderTimeline(view);
  });
  renderTimeline(view);
  return view.timelineRead;
}

async function fetchTimeline(view) {
  const latest = view.state.recent.at(-1)?.sequence ?? 0;
  for (;;) {
    const previous = view.timeline.cursor;
    const { page } = await agentRead(view, "agent.timeline", { after: previous });
    if (!isCurrentBoard(view)) return false;
    view.timeline = appendEventPage(view.timeline, page);
    if (page.cursor >= latest || page.cursor <= previous) return true;
  }
}
on("board-conversation-filters", "click", (event) => {
  const view = currentBoardView();
  if (!isCurrentBoard(view)) return;
  const kind = event.target.closest("[data-conversation-kind]");
  if (kind) selectConversation(view, { kind: kind.dataset.conversationKind });
  else if (event.target.closest("#board-conversation-agent")) {
    const state = conversationState(view);
    state.pickerOpen = !state.pickerOpen;
    renderConversation(view);
  }
});
// Escape closes the open picker and returns to it, before it would close the board.
on("board-conversation-filters", "keydown", (event) => {
  const view = currentBoardView();
  if (event.key !== "Escape" || !isCurrentBoard(view) || !conversationState(view).pickerOpen) return;
  event.preventDefault();
  event.stopPropagation();
  conversationState(view).pickerOpen = false;
  renderConversation(view);
  byId("board-conversation-agent").focus();
});
on("refresh-timeline", "click", () => void readTimeline(currentBoardView(), { explicit: true }));

export {
  closeResultDetails, describeAgentEvent, openResultDetails, readTimeline, renderConversation, renderResultDetails,
  replyTo, sendToAgent, showResults,
};
