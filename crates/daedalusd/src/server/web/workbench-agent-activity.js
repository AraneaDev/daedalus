import {
  agentRead, boardRegionFocus, boardStatus, clearBoardStatus, currentBoardView, isCurrentBoard, openDrawer,
  renderBoardRegions,
} from "./workbench-agent-board.js";
import { agentClientLabel, boardEvents, boardParticipants, emptyEventPage, member, policyLabel } from "./workbench-agent-model.js";
import { openDispatch } from "./workbench-agent-operations.js";
import { fillSelect } from "./workbench-agent-picker.js";
import { boardBrief, updateBoardPanel } from "./workbench-agent-tasks.js";
import { localClipboardWrite } from "./workbench-client-local.js";
import { writeBrowserPreference } from "./workbench-browser-preferences.js";
import { button, byId, element, on, stableList } from "./workbench-ui.js";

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
function inboxOpener(view, name, actions) {
  const open = button("Open inbox", () => actions.openInbox(view, name), "agent.inbox", "chevron-right");
  open.setAttribute("aria-label", "Open inbox · " + name);
  return open;
}

function openInbox(view, name, { focusThread = true } = {}) {
  if (!isCurrentBoard(view) || !member(view, name)) return;
  if (view.inboxSelection !== name) {
    view.inboxSelection = name;
    view.inboxRequest = null;
  }
  writeBrowserPreference("inbox." + view.workspace, name);
  renderInboxChooser(view, inboxActions);
  void readInbox(view);
  if (focusThread) byId("inbox-thread-heading").focus({ preventScroll: true });
  byId("inbox-thread").scrollIntoView({ block: "nearest" });
}
on("inbox-recipient", "change", (event) => {
  const view = currentBoardView();
  if (view) openInbox(view, event.currentTarget.value, { focusThread: false });
});

// What the inbox views may do. Views call these; they never name the controller directly.
const inboxActions = { openInbox };

function renderInboxChooser(view, actions) {
  const participants = boardParticipants(view);
  const names = participants.map(({ name }) => name);
  const picker = byId("inbox-recipient");
  picker.parentElement.hidden = !names.length;
  fillSelect(picker, participants.map(({ name, online }) => [name, name + (online ? "" : " · Offline")]), view.inboxSelection);
  const list = byId("inbox-chooser");
  stableList(list, JSON.stringify(names), () => names.map((name) => {
    const row = element("li");
    row.dataset.focusGroup = name;
    row.append(element("span", name), inboxOpener(view, name, actions));
    return row;
  }), "button");
  for (const row of list.children) {
    const open = row.querySelector("button");
    if (row.dataset.focusGroup === view.inboxSelection) open.setAttribute("aria-current", "true");
    else open.removeAttribute("aria-current");
  }
}

function renderInbox(view) {
  const inbox = view.inbox.get(view.inboxSelection);
  byId("inbox-thread").hidden = !view.inboxSelection;
  byId("inbox-thread-heading").textContent = view.inboxSelection ? "Inbox for " + view.inboxSelection : "";
  byId("refresh-inbox").disabled = !view.inboxSelection;
  const events = inbox?.page.events ?? [];
  const tasks = inbox?.tasks ?? [];
  stableList(byId("inbox-list"), JSON.stringify(events), () => events.slice().reverse().map((event) => {
    if (event.kind !== "message") return element("li", describeAgentEvent(event));
    const row = element("li");
    const author = element("div", event.from + " → " + event.to);
    author.className = "inbox-message-author";
    const body = element("p", event.text);
    body.className = "inbox-message-body";
    row.append(author, body);
    return row;
  }));
  stableList(byId("inbox-tasks"), JSON.stringify(tasks), () => tasks.map(({ goal, claimed }) =>
    element("li", (claimed ? "In progress" : "Queued") + " · " + goal)));
  const status = byId("inbox-status");
  // A background read of a thread already on screen stays quiet; only a first or asked-for read announces.
  const loading = view.inboxRequest?.name === view.inboxSelection && view.inboxRequest.announce;
  const error = !loading && inbox?.error;
  const message = !view.inboxSelection ? "No participants are registered." :
    loading ? "Loading inbox…" :
      error ? error :
        inbox?.page.gap ? "Older inbox entries are unavailable." :
          !events.length && !tasks.length ? "No messages or tasks in this inbox." :
            events.length + (events.length === 1 ? " message" : " messages");
  status.toggleAttribute("data-error", Boolean(error));
  if (status.textContent !== message) status.textContent = message;
  // Empty states name the next step, matching the native board.
  showNextStep("inbox-next", !view.inboxSelection
    ? "Start an Agent terminal and add it to the board from Team to give it an inbox." : "");
}
function showNextStep(id, text) {
  const next = byId(id);
  next.hidden = !text;
  if (next.textContent !== text) next.textContent = text;
}
async function readInbox(view, { explicit = false } = {}) {
  const name = view.inboxSelection;
  if (!isCurrentBoard(view)) return;
  if (view.inboxRequest?.name === name) {
    // An asked-for refresh joins the read in flight and announces it.
    if (explicit && !view.inboxRequest.announce) {
      view.inboxRequest.announce = true;
      renderInbox(view);
    }
    return;
  }
  if (!member(view, name)) {
    if (view.state) renderInbox(view);
    return;
  }
  const existing = view.inbox.get(name);
  const request = view.inboxRequest = { name, announce: explicit || !existing };
  const current = () => isCurrentBoard(view) && view.inboxRequest === request && view.inboxSelection === name;
  const latest = view.state?.recent.at(-1)?.sequence ?? 0;
  let page = existing?.page ?? emptyEventPage();
  let tasks = existing?.tasks ?? [];
  renderInbox(view);
  try {
    for (;;) {
      const reply = await agentRead(view, "agent.inbox", { name, after: page.cursor });
      if (!current()) return;
      const previous = page.cursor;
      page = appendEventPage(page, reply.messages);
      tasks = reply.tasks;
      if (page.cursor >= latest || page.cursor <= previous) break;
    }
    view.inbox.set(name, { page, tasks });
  } catch (error) {
    if (current()) view.inbox.set(name, { page, tasks, error: "Could not refresh inbox. " + error.message });
  } finally {
    if (current()) {
      view.inboxRequest = null;
      renderInbox(view);
    }
  }
}
on("refresh-inbox", "click", () => void readInbox(currentBoardView(), { explicit: true }));

// An unknown outcome reads as `completed`.
const outcomeLabels = { completed: "Completed", blocked: "Blocked" };
const outcomeLabel = (outcome) => Object.hasOwn(outcomeLabels, outcome) ? outcomeLabels[outcome] : outcomeLabels.completed;
function resultLabel(event) {
  return outcomeLabel(event.outcome) + " · " + event.name;
}

function openResultDetails(view, sequence) {
  if (!isCurrentBoard(view) || view.operation || !view.timelineResults.has(sequence)) return;
  // Closing returns to the Done card when that is where the result was opened.
  view.resultFromWork = byId("board-columns").contains(document.activeElement);
  openDrawer(view, "result");
  view.resultDetail = sequence;
  renderResultDetails(view);
  byId("board-drawer").scrollTop = 0;
  byId("board-result-heading").focus();
}

function closeResultDetails(view, focus = true) {
  if (view.resultDetail === null) return;
  const sequence = view.resultDetail;
  view.resultDetail = null;
  renderResultDetails(view);
  if (focus) {
    const card = view.resultFromWork &&
      byId("board-columns").querySelector(`[data-focus-group="result-${sequence}"] button`);
    const result = [...byId("board-timeline-list").querySelectorAll("[data-result-sequence]")]
      .find((button) => button.dataset.resultSequence === String(sequence));
    (card || result || boardRegionFocus())?.focus();
  }
}

// "Show all in Conversation" under Done: the conversation's results, for one agent or everyone.
function showResults(view, name) {
  if (!isCurrentBoard(view)) return;
  view.activityType = "results";
  view.activityParticipant = name;
  closeResultDetails(view, false);
  renderTimeline(view);
  byId("board-activity-filters").querySelector('[data-activity-type="results"]').focus();
}
on("board-result-back", "click", () => closeResultDetails(currentBoardView()));

function markSelectedResult(view) {
  for (const control of byId("board-timeline-list").querySelectorAll("[data-result-sequence]")) {
    if (control.dataset.resultSequence === String(view.resultDetail)) control.setAttribute("aria-current", "true");
    else control.removeAttribute("aria-current");
  }
}

function renderResultDetails(view) {
  const panel = byId("board-result-detail");
  panel.hidden = view.resultDetail === null || Boolean(view.operation);
  if (!panel.hidden) {
    const result = view.timelineResults.get(view.resultDetail);
    const body = byId("board-result-content");
    const hadFocus = body.contains(document.activeElement);
    stableList(body, JSON.stringify([view.resultDetail, result]), () => {
      if (!result) return [element("p", "This result is no longer available.")];
      const { event, brief } = result;
      const text = element("p", event.result);
      text.className = "board-result";
      const followup = button("Create follow-up", () => {
        const selected = view.timelineResults.get(event.sequence);
        if (isCurrentBoard(view) && !view.operation &&
            view.resultDetail === event.sequence && selected) {
          openDispatch(view, selected.brief, selected.event.result);
        }
      }, "agent.dispatch", "forward");
      return [
        element("h3", resultLabel(event)),
        brief ? boardBrief(brief, { includeGoal: true, inspector: true }) : element("p", "Task " + event.task),
        text, followup,
      ];
    });
    if (hadFocus && !body.contains(document.activeElement)) byId("board-result-heading").focus();
  }
  markSelectedResult(view);
  updateBoardPanel();
}

function timelineParticipants(event) {
  switch (event.kind) {
    case "task_proposed":
    case "task_dispatched": return [event.task.from, event.task.to];
    case "task_cancelled": return [event.by, event.to];
    case "message": return [event.from, event.to];
    default: return [event.name ?? event.to];
  }
}

function activityTaskLabel(task, brief) {
  return brief?.goal || "Task " + task;
}

function renderActivityParticipant(view, events) {
  const names = new Set([...boardParticipants(view).map(({ name }) => name), view.activityParticipant]);
  for (const event of events) {
    for (const name of timelineParticipants(event)) if (name) names.add(name);
  }
  names.delete("");
  byId("board-activity-filters").hidden = false;
  const filter = byId("board-activity-participant");
  const values = [["", "Everyone"], ...[...names].sort().map((name) => [name, name])];
  stableList(filter, JSON.stringify(values), () => values.map(([value, name]) => {
    const option = element("option", name);
    option.value = value;
    return option;
  }));
  filter.value = view.activityParticipant;
  for (const button of byId("board-activity-filters").querySelectorAll("[data-activity-type]")) {
    button.setAttribute("aria-pressed", String(button.dataset.activityType === view.activityType));
  }
}

// The daemon could not type the brief into the pane, so the reader can copy it to the agent by hand.
function undeliveredBrief(event) {
  const item = element("li");
  const copy = button("Copy brief", async () => {
    const view = currentBoardView();
    try {
      await localClipboardWrite(event.brief);
      if (view) boardStatus("Brief copied.");
    } catch {
      if (view) boardStatus("Could not copy the brief.", true);
    }
  });
  copy.dataset.focusKey = "copy-brief";
  item.append(element("span", describeAgentEvent(event)), copy);
  return item;
}
function renderTimeline(view) {
  const events = boardEvents(view);
  const briefs = new Map();
  for (const event of events) {
    if (event.kind === "task_proposed" || event.kind === "task_dispatched") briefs.set(event.task.id, event.task);
  }
  view.timelineResults = new Map(events.filter(({ kind }) => kind === "task_finished")
    .map((event) => [event.sequence, { event, brief: briefs.get(event.task) }]));
  renderActivityParticipant(view, events);
  const eventKind = { results: "task_finished", messages: "message" }[view.activityType];
  const visible = events.filter((event) => (!eventKind || event.kind === eventKind) &&
    (!view.activityParticipant || timelineParticipants(event).includes(view.activityParticipant))).reverse();
  const list = byId("board-timeline-list");
  const entries = visible.map((event) => [event, briefs.get(event.task)?.goal]);
  stableList(list, JSON.stringify(entries), () => visible.map((event) => {
    const brief = briefs.get(event.task);
    if (event.kind === "task_claimed") {
      return element("li", "Task claimed · " + event.name + " · " + activityTaskLabel(event.task, brief));
    }
    if (event.kind === "brief_undelivered") return undeliveredBrief(event);
    if (event.kind !== "task_finished") return element("li", describeAgentEvent(event));
    const item = element("li");
    item.className = "board-timeline-result";
    item.dataset.focusGroup = event.sequence;
    const open = button(null, () => openResultDetails(view, event.sequence), null, "chevron-right");
    open.append(element("span", resultLabel(event) + " · " + activityTaskLabel(event.task, brief)));
    open.dataset.focusKey = "result";
    open.dataset.resultSequence = event.sequence;
    const preview = element("p", event.result.split(/\r?\n/, 1)[0]);
    preview.className = "board-meta";
    preview.id = "board-result-preview-" + event.sequence;
    open.setAttribute("aria-describedby", preview.id);
    item.append(open, preview);
    return item;
  }), "button");
  renderResultDetails(view);
  // The cards' state, the Needs you rows and Done follow the events.
  renderBoardRegions(view);
  // A background read keeps the settled status; only a first or asked-for read announces loading.
  const status = view.timelineRead && view.timelineAnnounce ? "Loading activity…" : view.timelineError ||
    (view.timeline.gap ? "Earlier events have expired. Showing retained activity." :
      !events.length && view.timelineLoaded ? "The Agent Board has no recorded activity." :
      !visible.length && events.length ? "No events match these filters." : "");
  const notice = byId("timeline-status");
  notice.toggleAttribute("data-error", Boolean(!(view.timelineRead && view.timelineAnnounce) && view.timelineError));
  if (notice.textContent !== status) notice.textContent = status;
  const settled = !(view.timelineRead && view.timelineAnnounce) && !view.timelineError;
  showNextStep("timeline-next", !settled ? "" :
    !events.length && view.timelineLoaded ? "Events appear here as participants register, propose tasks and report results." :
      !visible.length && events.length ? "Choose All and Everyone to see every event." : "");
}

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
on("board-activity-filters", "click", (event) => {
  const button = event.target.closest("[data-activity-type]");
  if (!button || !isCurrentBoard(currentBoardView())) return;
  currentBoardView().activityType = button.dataset.activityType;
  closeResultDetails(currentBoardView(), false);
  renderTimeline(currentBoardView());
});
on("board-activity-participant", "change", (event) => {
  if (!isCurrentBoard(currentBoardView())) return;
  currentBoardView().activityParticipant = event.target.value;
  closeResultDetails(currentBoardView(), false);
  renderTimeline(currentBoardView());
});
on("refresh-timeline", "click", () => void readTimeline(currentBoardView(), { explicit: true }));

export {
  closeResultDetails, describeAgentEvent, inboxOpener, openInbox, openResultDetails, readInbox, readTimeline,
  renderInboxChooser, renderResultDetails, showResults,
};
