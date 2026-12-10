import { boardActions, boardRegionFocus, isCurrentBoard, leaveAgentBoard } from "./workbench-agent-board.js";
import { boardParticipants, member } from "./workbench-agent-model.js";
import { button, byId, element, stableList } from "./workbench-ui.js";

// The Tasks tab's attention queue: approvals, plan reviews, reconnects and writer holds that need a decision.
let planActions;
let operationActions;

function startAgentAttention(plans, operations) {
  planActions = plans;
  operationActions = operations;
}

function attentionItems(view) {
  const { workspace, state } = view;
  const item = (kind, ids, label, reason, action, target = {}) => ({
    kind, key: JSON.stringify([workspace, kind, ...ids]), label, reason, action, ...target,
  });
  const approvals = (state?.proposals ?? []).map((proposal) =>
    item("task", [proposal.id], proposal.goal, "To " + proposal.to + " · Awaiting approval", "Review task", { taskId: proposal.id }));
  const { reviews, writerHolds } = planActions.planAttentionItems(view.plans, item);

  const assignments = new Map();
  const reconnects = [];
  for (const { to } of state?.tasks ?? []) assignments.set(to, (assignments.get(to) ?? 0) + 1);
  for (const { name, online } of boardParticipants(view)) {
    const count = assignments.get(name);
    if (!online && count) {
      reconnects.push(item("reconnect", [name], name, "Offline · " + count + " active assignment" + (count === 1 ? "" : "s"),
        "Reconnect", { participant: name }));
    }
  }

  return [...approvals, ...reviews, ...reconnects, ...writerHolds];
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

// The Needs you band shows three decisions; the rest scroll inside it, so the work under it
// keeps its room. The band is as tall as the items it shows.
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

function renderAttention(view, actions) {
  const list = byId("board-attention-list");
  const active = document.activeElement;
  const origin = list.contains(active) ? attentionOrigin(list, active) : null;
  const items = attentionItems(view);
  byId("board-attention").hidden = !items.length;
  stableList(list, JSON.stringify([items, view.details]), () => items.map((item, index) => {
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
    row.append(title, reason, action);
    return row;
  }));
  sizeAttentionBand(list);
  if (origin && !list.contains(document.activeElement.closest("button:enabled"))) {
    focusAttention(view, origin);
  }
  if (view.attentionPlan && !items.some(({ key }) => key === view.attentionPlan.origin.keys[0])) {
    planActions.closeAttentionPlan(view, { focus: byId("board-plan").contains(document.activeElement) });
  }
}

function openAttention(view, key, origin) {
  if (!isCurrentBoard(view) || !origin) return;
  const target = attentionItems(view).find((item) => item.key === key);
  if (!target || target.disabled) return;
  if (target.kind === "task") {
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

export { focusAttention, openAttention, renderAttention, startAgentAttention };
