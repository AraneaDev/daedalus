import {
  APPROVE_TASK, DISMISS, FOLLOW_UP_TASK, NOTHING_NEEDS_YOU, OPEN_TERMINAL, PERSON, RECONNECT_PARTICIPANT, REGION_NEEDS_YOU,
  REPLY, REVIEW_TASK, asksDetail, asksTitle, blockedDetail, blockedTitle, isBlocked, needsHeading, proposalDetail,
  reconnectDetail, requestReason, screenLine, showAllNeeds, waitingTitle,
} from "./workbench-agent-board-copy.js";
import {
  boardActions, boardRegionFocus, boardSetupStep, boardStatus, currentBoardView, isCurrentBoard, leaveAgentBoard,
  openBoardSetup, refreshBoard,
} from "./workbench-agent-board.js";
import { byteLimitError } from "./workbench-agent-forms.js";
import { boardEvents, boardParticipants, member, orchestrator, proposalById, requireBoard } from "./workbench-agent-model.js";
import { openFromRequest } from "./workbench-agent-team.js";
import { answeringRequest, holdRequest, requestWaits, teamRequest } from "./workbench-agent-team-requests.js";
import { dialogLabels, goalNotSent, outcomeLine, requestLabels, requestTitle } from "./workbench-agent-team-model.js";
import { button, byId, element, stableList, storageGet, storageSet } from "./workbench-ui.js";

// The Needs you band: the setup step while no orchestrator is online, then every decision
// waiting on the person, in the native board's order.
let planActions;
let operationActions;
let conversationActions;

function startAgentAttention(plans, operations, conversation) {
  planActions = plans;
  operationActions = operations;
  conversationActions = conversation;
}

// Questions dismissed in this browser, per workspace, newest last and at most 200 each.
const DISMISSED_ASKS = "daedalus.board.dismissedAsks";
const DISMISSED_LIMIT = 200;
function dismissedAsks() {
  try {
    const stored = JSON.parse(storageGet(localStorage, DISMISSED_ASKS) ?? "{}");
    return stored && typeof stored === "object" && !Array.isArray(stored) ? stored : {};
  } catch {
    return {};
  }
}
function dismissAsk(workspace, sequence) {
  const stored = dismissedAsks();
  const list = Array.isArray(stored[workspace]) ? stored[workspace].filter((entry) => entry !== sequence) : [];
  stored[workspace] = [...list, sequence].slice(-DISMISSED_LIMIT);
  storageSet(localStorage, DISMISSED_ASKS, JSON.stringify(stored));
}

function attentionItems(view) {
  const { workspace, state } = view;
  const nowMs = Date.now();
  const item = (kind, ids, label, reason, action, target = {}) => ({
    kind, key: JSON.stringify([workspace, kind, ...ids]), label, reason, action, more: [], ...target,
  });
  // A lead's requests for more agents, in the order they came, while its team runs.
  const team = state?.team;
  const requests = team ? (state.agent_requests ?? []).map((asked, position) => item("request", [asked.id],
    requestTitle(asked, team, position), requestReason(asked.reason ?? ""), requestLabels.change, {
      requestId: asked.id,
      more: [
        [requestLabels.decline, () => openDecline(view, asked.id), "agent.request.decline"],
        [requestLabels.start_it, () => void answerRequest(view, asked.id, "agent.request.start", REQUEST_START),
          "agent.request.start"],
      ],
    })) : [];
  const { revisions, recoveries, writerHolds } = planActions.planAttentionItems(view, item);
  const proposals = (state?.proposals ?? []).map((proposal) => item("task", [proposal.id], proposal.goal,
    proposalDetail(proposal, nowMs), REVIEW_TASK, {
      taskId: proposal.id,
      more: [[APPROVE_TASK, () => void boardActions.writeBoard(view, "agent.approve", () => {
        requireBoard(proposalById(view, proposal.id), "This proposal is no longer pending.");
        return { task: proposal.id };
      }, () => "Task approved."), "agent.approve"]],
    }));

  const online = boardParticipants(view).filter((entry) => entry.online);
  const waiting = online.filter(({ agent_state: agentState }) => agentState === "waiting_for_approval")
    .map(({ name, pane, last_line: lastLine }) =>
      item("waiting", [name], waitingTitle(name), screenLine(lastLine) ?? "", OPEN_TERMINAL, { pane }));

  const events = state ? boardEvents(view) : [];
  const blocked = [];
  for (const { name, pane, agent_state: agentState } of online) {
    // An agent waiting for approval has its own row above.
    if (agentState === "waiting_for_approval" || !isBlocked(name, state, events)) continue;
    const event = events.findLast((entry) => entry.kind === "task_finished" && entry.name === name &&
      entry.outcome === "blocked");
    if (!event) continue;
    blocked.push(item("blocked", [event.sequence, pane], blockedTitle(name), blockedDetail(event.at_ms ?? 0, nowMs, event.result),
      OPEN_TERMINAL, {
        pane,
        more: [[FOLLOW_UP_TASK, () => {
          if (!isCurrentBoard(view) || view.operation) return;
          const brief = events.findLast((entry) => (entry.kind === "task_proposed" || entry.kind === "task_dispatched") &&
            entry.task.id === event.task)?.task ?? null;
          operationActions.openDispatch(view, brief, event.result);
        }, "agent.dispatch"]],
      }));
  }

  const assignments = new Map();
  const reconnects = [];
  for (const { to } of state?.tasks ?? []) assignments.set(to, (assignments.get(to) ?? 0) + 1);
  for (const { name, pane, online: present } of boardParticipants(view)) {
    const count = assignments.get(name);
    if (!present && count) {
      reconnects.push(item("reconnect", [name, pane], name, reconnectDetail(count), RECONNECT_PARTICIPANT,
        { participant: name, pane }));
    }
  }

  // Questions to the person, until the person writes to that agent or dismisses them here.
  const dismissed = new Set(dismissedAsks()[workspace] ?? []);
  const asks = [];
  events.forEach((event, index) => {
    if (event.kind !== "message" || event.to !== PERSON || event.from === PERSON || dismissed.has(event.sequence)) return;
    const answered = events.slice(index + 1).some((later) =>
      later.kind === "message" && later.from === PERSON && later.to === event.from);
    if (answered) return;
    asks.push(item("asks", [event.sequence], asksTitle(event.from), asksDetail(event.text, event.at_ms ?? 0, nowMs), DISMISS, {
      sequence: event.sequence, participant: event.from,
      more: [[REPLY, () => conversationActions.replyTo(view, event.from), "agent.send"]],
    }));
  });

  return [...requests, ...revisions, ...proposals, ...waiting, ...blocked, ...recoveries, ...reconnects, ...writerHolds, ...asks];
}

function attentionOrigin(list, control) {
  const key = control?.closest("[data-focus-group]")?.dataset.focusGroup;
  const keys = [...list.children].map((row) => row.dataset.focusGroup);
  const index = keys.indexOf(key);
  if (index === -1) return null;
  return { keys: [...keys.slice(index), ...keys.slice(0, index)] };
}

function focusAttention(view, origin) {
  const rows = [...byId("board-attention-list").children];
  const controls = new Map(rows.map((row) => [row.dataset.focusGroup, row.querySelector("button:enabled")]));
  const control = origin.keys.map((key) => controls.get(key)).find(Boolean) ??
    [...controls.values()].find(Boolean);
  (control ?? boardRegionFocus())?.focus();
}

// The band shows its first three rows, then "Show all {n}". Shown in full, it stays as tall as
// three rows and the rest scroll inside it, so the work under it keeps its room.
const ATTENTION_VISIBLE = 3;
function sizeAttentionBand(list) {
  const rows = list.children;
  if (rows.length <= ATTENTION_VISIBLE || !list.getClientRects().length) {
    list.style.removeProperty("max-block-size");
    return;
  }
  const last = rows[ATTENTION_VISIBLE - 1].getBoundingClientRect();
  const size = Math.ceil(last.bottom - rows[0].getBoundingClientRect().top) + "px";
  if (list.style.maxBlockSize !== size) list.style.maxBlockSize = size;
}
// Rows rewrap when the band changes width, so the three-row height follows the band's width.
let attentionWidth = 0;
new ResizeObserver(([entry]) => {
  const width = entry.contentRect.width;
  if (width === attentionWidth) return;
  attentionWidth = width;
  sizeAttentionBand(entry.target);
}).observe(byId("board-attention-list"));

// The setup step leads the band while no orchestrator is online and no drawer is open, like the
// native board's.
function setupStep(view) {
  const drawer = view.operation || view.details || view.resultDetail != null;
  return view.state && !drawer && !orchestrator(view)?.online ? boardSetupStep(view) : null;
}

// Opening or closing a drawer shows or hides the setup step, so the band follows it.
function syncSetupStep(view) {
  const shown = Boolean(byId("board-attention-list").querySelector('[data-attention-kind="setup"]'));
  if (view.state && shown !== Boolean(setupStep(view))) renderAttention(view, boardActions);
}

// A row's title and detail, kept together so its actions wrap under them when the row is narrow.
function textBlock(...nodes) {
  const block = element("div");
  block.className = "board-attention-text";
  block.append(...nodes);
  return block;
}

function setupRow(view, step) {
  const row = element("article");
  row.dataset.focusGroup = JSON.stringify([view.workspace, "setup"]);
  row.dataset.attentionKind = "setup";
  const detail = element("p", step.detail);
  detail.className = "board-meta";
  detail.id = "board-setup-detail";
  const action = button(step.label, (event) => openBoardSetup(view, event.currentTarget));
  action.id = "board-setup";
  action.dataset.focusKey = "attention";
  action.setAttribute("aria-describedby", detail.id);
  const controls = element("div");
  controls.className = "controls";
  controls.append(action);
  row.append(textBlock(detail), controls);
  return row;
}

function attentionRow(view, item, index, list, actions) {
  if (item.kind === "request" && view.declineDraft?.id === item.requestId) return declineRow(view, item, index);
  const row = element("article");
  row.dataset.focusGroup = item.key;
  row.dataset.attentionKind = item.kind;
  const title = element("h3", item.label);
  title.id = "board-attention-label-" + index;
  const reason = element("p", item.reason);
  reason.className = "board-meta";
  reason.id = "board-attention-reason-" + index;
  const action = button(item.action, (event) => actions.openAttention(view, item.key, attentionOrigin(list, event.currentTarget)));
  action.dataset.focusKey = "attention";
  if (item.kind === "reconnect") action.setAttribute("aria-label", item.action + " · " + item.participant);
  action.setAttribute("aria-describedby", title.id + " " + reason.id);
  if (item.kind === "task" && view.details === item.taskId) action.setAttribute("aria-current", "true");
  action.disabled = Boolean(item.disabled);
  const controls = element("div");
  controls.className = "controls";
  controls.append(action);
  for (const [label, run, agentAction] of item.more) {
    const more = button(label, run, agentAction);
    if (agentAction === "agent.approve" && view.writing) more.setAttribute("aria-disabled", "true");
    more.dataset.focusKey = label;
    more.setAttribute("aria-describedby", title.id + " " + reason.id);
    controls.append(more);
  }
  row.append(textBlock(title, reason), controls);
  return row;
}

function renderAttention(view, actions) {
  const list = byId("board-attention-list");
  // A refresh that drops the request being declined closes its reason field.
  let refocus = null;
  if (view.declineDraft && !requestWaits(view.state, view.declineDraft.id)) {
    refocus = rowNeighbours(list, requestKey(view, view.declineDraft.id));
    view.declineDraft = null;
  }
  const active = document.activeElement;
  const origin = list.contains(active) ? attentionOrigin(list, active) : null;
  const items = attentionItems(view);
  const step = setupStep(view);
  const count = items.length + (step ? 1 : 0);
  byId("board-attention").hidden = !view.state && !view.plans;
  byId("board-attention-heading").textContent = count ? needsHeading(count) : REGION_NEEDS_YOU;
  const empty = byId("board-attention-empty");
  empty.hidden = count > 0;
  empty.textContent = NOTHING_NEEDS_YOU;
  const shown = view.needsExpanded ? items.length : Math.min(items.length, ATTENTION_VISIBLE - (step ? 1 : 0));
  const more = byId("board-attention-more");
  const hadMoreFocus = document.activeElement === more;
  more.hidden = shown >= items.length;
  more.textContent = showAllNeeds(count);
  const visible = items.slice(0, shown);
  stableList(list, JSON.stringify([visible, step, view.details, view.declineDraft?.id]), () => [
    ...(step ? [setupRow(view, step)] : []),
    ...visible.map((item, index) => attentionRow(view, item, index, list, actions)),
  ]);
  sizeAttentionBand(list);
  // Focus that stayed on a control (a reason field too) stays; focus that went moves on.
  if (origin && !list.contains(document.activeElement.closest("button:enabled, input"))) {
    focusAttention(view, origin);
  }
  if (hadMoreFocus && more.hidden) (list.querySelector("button:enabled") ?? boardRegionFocus()).focus();
  if (refocus) focusNeighbour(list, refocus);
}

byId("board-attention-more").addEventListener("click", () => {
  const view = currentBoardView();
  if (!view || !isCurrentBoard(view)) return;
  const list = byId("board-attention-list");
  const before = list.children.length;
  view.needsExpanded = true;
  renderAttention(view, boardActions);
  // Focus lands on the first row Show all revealed.
  (list.children[before]?.querySelector("button:enabled") ?? list.querySelector("button:enabled") ??
    boardRegionFocus()).focus();
});

// Hides a question in this browser. Focus moves to the next row, else the one before it.
function dismiss(view, target) {
  const list = byId("board-attention-list");
  const keys = [...list.children].map((row) => row.dataset.focusGroup);
  const index = keys.indexOf(target.key);
  dismissAsk(view.workspace, target.sequence);
  renderAttention(view, boardActions);
  const rows = [...list.children];
  const next = rows.find((row) => row.dataset.focusGroup === keys[index + 1]) ??
    rows.find((row) => row.dataset.focusGroup === keys[index - 1]);
  (next?.querySelector("button:enabled") ?? boardRegionFocus()).focus();
}

// --- Agent requests ---

// A requested agent's terminal opens at 80x24, as for any started agent.
const REQUEST_START = { agent: null, cols: 80, rows: 24 };
// The request each workspace's rows are answering: one at a time, as natively.
const rowAnswers = new Map();
const requestKey = (view, request) => JSON.stringify([view.workspace, "request", request]);
const rowOf = (list, key) => [...list.children].find((row) => row.dataset.focusGroup === key) ?? null;

// The rows after and before `key`, when focus is on its row: where focus goes once it leaves.
function rowNeighbours(list, key) {
  const keys = [...list.children].map((row) => row.dataset.focusGroup);
  const index = keys.indexOf(key);
  if (index === -1 || !list.children[index].contains(document.activeElement)) return null;
  return [keys[index + 1], keys[index - 1]];
}

// Focus on the next row, else the one before it, else the region focus.
function focusNeighbour(list, keys) {
  const control = keys.map((key) => key && rowOf(list, key)?.querySelector("button:enabled")).find(Boolean);
  (control ?? boardRegionFocus()).focus({ preventScroll: true });
}

// Takes an answered request off the board until the next read confirms it. Focus on its row
// moves to the next row, else the one before it, else the region focus.
function forgetRequest(view, request) {
  const list = byId("board-attention-list");
  const refocus = rowNeighbours(list, requestKey(view, request));
  if (view.state?.agent_requests) view.state.agent_requests = view.state.agent_requests.filter(({ id }) => id !== request);
  if (view.declineDraft?.id === request) view.declineDraft = null;
  if (!isCurrentBoard(view)) return;
  renderAttention(view, boardActions);
  if (refocus) focusNeighbour(list, refocus);
}

// Answers a request from its row: Start it or Decline. Not while the rows answer another, nor a
// request a dialog is answering or the board no longer lists. A failed start leaves the request
// waiting and says why; answered or not, the reply brings the board up to date.
async function answerRequest(view, request, action, fields) {
  const workspace = view.workspace;
  if (!isCurrentBoard(view) || rowAnswers.has(workspace) || answeringRequest(workspace, request) ||
      !requestWaits(view.state, request)) return;
  rowAnswers.set(workspace, request);
  const release = holdRequest(workspace, request);
  let failure = null;
  let note = null;
  try {
    const reply = await teamRequest(action, { workspace_id: workspace, request, ...fields });
    const failed = reply.kind === "started" ? reply.outcomes.find(({ error }) => error != null) : null;
    if (failed) failure = outcomeLine(failed, false);
    // One that started but could not record the team or send the goal still says so.
    else if (reply.kind === "started") {
      const notes = [reply.goal_error != null ? goalNotSent(reply.goal_error) : null, reply.team_error ?? null]
        .filter((text) => text != null);
      if (notes.length) note = notes.join(" ");
    }
  } catch (error) {
    failure = error.message;
  } finally {
    release();
    rowAnswers.delete(workspace);
  }
  const current = currentBoardView();
  if (!current || !isCurrentBoard(current) || current.workspace !== workspace) return;
  if (failure) boardStatus(failure, true);
  else {
    forgetRequest(current, request);
    if (note) boardStatus(note, true);
  }
  void refreshBoard(current);
}

// Decline asks for an optional reason on the row.
function openDecline(view, request) {
  if (!isCurrentBoard(view) || answeringRequest(view.workspace, request) || !requestWaits(view.state, request)) return;
  view.declineDraft = { id: request, reason: "" };
  renderAttention(view, boardActions);
  rowOf(byId("board-attention-list"), requestKey(view, request))?.querySelector("input")?.focus();
}

const declineError = (reason) => byteLimitError("Reason", reason.trim(), 512);

function sendDecline(view) {
  const draft = view.declineDraft;
  if (!draft || !isCurrentBoard(view) || rowAnswers.has(view.workspace) || answeringRequest(view.workspace, draft.id)) return;
  if (!requestWaits(view.state, draft.id)) {
    view.declineDraft = null;
    renderAttention(view, boardActions);
    boardRegionFocus().focus({ preventScroll: true });
    return;
  }
  const reason = draft.reason.trim();
  if (declineError(reason)) return;
  void answerRequest(view, draft.id, "agent.request.decline", { reason: reason || null });
}

// Puts the row back, with focus on its Decline.
function cancelDecline(view) {
  const draft = view.declineDraft;
  if (!draft) return false;
  view.declineDraft = null;
  renderAttention(view, boardActions);
  rowOf(byId("board-attention-list"), requestKey(view, draft.id))
    ?.querySelector(`[data-focus-key="${CSS.escape(requestLabels.decline)}"]`)?.focus();
  return true;
}

// A request's row while it is being declined: its reason field, Decline and Cancel.
function declineRow(view, item, index) {
  const row = element("article");
  row.dataset.focusGroup = item.key;
  row.dataset.attentionKind = item.kind;
  const title = element("h3", item.label);
  title.id = "board-attention-label-" + index;
  const reason = element("p", item.reason);
  reason.className = "board-meta";
  reason.id = "board-attention-reason-" + index;
  const field = element("input");
  field.type = "text";
  field.value = view.declineDraft.reason;
  field.placeholder = requestLabels.decline_reason;
  field.setAttribute("aria-label", requestLabels.decline_reason);
  const error = element("p");
  error.id = "board-decline-error";
  error.setAttribute("role", "status");
  const checkReason = () => {
    error.textContent = declineError(field.value) ?? "";
    field.setAttribute("aria-invalid", String(Boolean(error.textContent)));
  };
  checkReason();
  field.setAttribute("aria-describedby", title.id + " " + reason.id + " " + error.id);
  field.dataset.focusKey = "decline-reason";
  field.addEventListener("input", () => {
    checkReason();
    if (view.declineDraft?.id === item.requestId) view.declineDraft.reason = field.value;
  });
  field.addEventListener("keydown", (event) => {
    if (event.key !== "Enter" || event.isComposing) return;
    event.preventDefault();
    sendDecline(view);
  });
  // Escape closes the reason field, the innermost layer, before anything else on the board.
  row.addEventListener("keydown", (event) => {
    if (event.key !== "Escape" || event.isComposing) return;
    event.preventDefault();
    event.stopPropagation();
    cancelDecline(view);
  });
  const send = button(requestLabels.decline, () => sendDecline(view), "agent.request.decline");
  send.classList.add("danger");
  send.dataset.focusKey = "send-decline";
  const cancel = button(dialogLabels.cancel, () => cancelDecline(view));
  cancel.dataset.focusKey = "cancel-decline";
  const controls = element("div");
  controls.className = "controls board-decline";
  controls.append(field, send, cancel);
  row.append(textBlock(title, reason, error), controls);
  return row;
}

function openAttention(view, key, origin) {
  if (!isCurrentBoard(view) || !origin) return;
  const target = attentionItems(view).find((item) => item.key === key);
  if (!target || target.disabled) return;
  if (target.kind === "request") {
    openFromRequest(view, target.requestId);
  } else if (target.kind === "asks") {
    dismiss(view, target);
  } else if (target.kind === "task") {
    boardActions.showTaskDetails(view, target.taskId, origin);
  } else if (target.kind === "revision" || target.kind === "recovery") {
    planActions.openAttentionPlan(view, target, origin);
  } else if (target.kind === "reconnect" || target.canConfirm) {
    if (target.kind === "reconnect") operationActions.openReconnect(view, member(view, target.participant));
    else planActions.openStopConfirmation(view, target.pane);
    view.operation.attentionOrigin = origin;
  } else {
    leaveAgentBoard(target.pane);
  }
}

export { attentionItems, cancelDecline, focusAttention, forgetRequest, openAttention, renderAttention, startAgentAttention, syncSetupStep };
