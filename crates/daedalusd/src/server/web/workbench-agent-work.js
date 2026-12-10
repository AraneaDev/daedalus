// The Work region: who it shows, the claim controls, and three columns (Queued, In progress and
// Done) holding standalone tasks and the active goal's tasks by stage. The browser mirror of the
// native `agent_board::rows::work`.
import {
  BLOCKED_PILL, CLAIM_NEXT, GOAL_PILL, INTERRUPTED_PILL, SHOW_ALL, SHOW_ALL_IN_CONVERSATION, WAITS_FOR_WRITER, afterTask,
  columnEmpty, columnHeading, doneMeta, liveLine, showingTasksFor, workMeta,
} from "./workbench-agent-board-copy.js";
import { boardEvents, dispatchLabel, member, onlineMembers, requireBoard } from "./workbench-agent-model.js";
import { button, byId, element, stableList } from "./workbench-ui.js";

// How many results the Done column shows.
const DONE_SHOWN = 20;
const outcomeLabels = { completed: "Completed", blocked: "Blocked" };
const outcomeTones = { completed: "working", blocked: "bad" };
const outcomeOf = (outcome) => Object.hasOwn(outcomeLabels, outcome) ? outcome : "completed";
const firstLine = (text) => text.split("\n").map((line) => line.trim()).find(Boolean) ?? text;

function hasStandaloneWorkToClaim(view, name) {
  const assigned = view.state.tasks.filter(({ to }) => to === name);
  return member(view, name)?.online && assigned.some(({ claimed }) => !claimed) && !assigned.some(({ claimed }) => claimed);
}

function managedClaimBlocker(view, name) {
  return view.state.managed_busy?.includes(name) ? name + " has a managed task to finish or recover." : "";
}

// Claims the agent's next queued task, from the work, a task drawer or an agent drawer. As
// natively, the request goes out once offered: an agent that already holds a task gets that
// task back from the daemon.
function claimNext(view, name, actions) {
  void actions.writeBoard(view, "agent.claim", () => {
    const latestBlocker = managedClaimBlocker(view, name);
    requireBoard(!latestBlocker, latestBlocker);
    return { name };
  }, ({ task }) => task ? "Claimed " + task.goal + "." : "No standalone task is ready to claim for " + name + ".");
}

function pill(text, tone) {
  const node = element("span", text);
  node.className = "board-pill";
  if (tone) {
    node.classList.add("board-state-pill");
    node.dataset.statePill = "";
    node.dataset.tone = tone;
  } else node.dataset.pill = "";
  return node;
}

function meta(text, className = "board-meta") {
  const node = element("p", text);
  node.className = className;
  return node;
}

// One card: its title opens the task, the result or the goal drawer. A title with nothing to
// open is plain text. The title keeps two lines, like the native card's.
function workCard(key, title, open, selected, ...details) {
  const card = element("article");
  card.className = "board-work-card";
  card.dataset.focusGroup = key;
  const text = element("span", title);
  text.className = "board-work-title-text";
  const control = open ? button(null, open) : element("p");
  control.className = "board-work-title";
  control.append(text);
  if (open) control.dataset.focusKey = "work-card";
  if (selected) control.setAttribute("aria-current", "true");
  card.append(control);
  const lines = details.filter(Boolean);
  const described = lines.find((node) => node.classList.contains("board-meta"));
  if (described && open) {
    described.id = "work-meta-" + encodeURIComponent(key);
    control.setAttribute("aria-describedby", described.id);
  }
  card.append(...lines);
  return card;
}

function lastLineOf(view, name) {
  const entry = member(view, name);
  const line = entry?.online ? liveLine(entry.last_line) : null;
  return line ? meta(line, "board-last-line") : null;
}

// What a waiting goal task waits for: "after task 2" or "waits for a writer".
function planNote(plan, task) {
  if (task.status === "waiting_for_writer") return WAITS_FOR_WRITER;
  if (task.status !== "waiting_on_prerequisites") return null;
  for (const dependency of task.spec.dependencies) {
    const open = plan.tasks.findIndex((other) => other.spec.id === dependency && other.status !== "done");
    const index = open >= 0 ? open : plan.tasks.findIndex((other) => other.spec.id === dependency);
    if (index >= 0) return afterTask(index + 1);
  }
  return null;
}

function planGoal(view, planId, taskId) {
  const plans = [view.plans?.active, ...(view.plans?.history ?? [])].filter(Boolean);
  const goal = plans.find(({ id }) => id === planId)?.tasks.find(({ spec }) => spec.id === taskId)?.spec.goal;
  return goal === undefined ? null : firstLine(goal);
}

// Each column's cards, in stage order.
function columns(view, actions, nowMs) {
  const { state } = view;
  const wanted = (name) => !view.filter || view.filter === name;
  const plan = view.plans?.active?.status === "running" ? view.plans.active : null;
  const planTasks = (statuses) => (plan?.tasks ?? []).filter((task) =>
    statuses.includes(task.status) && wanted(task.spec.assignee));
  const planCard = (task, metaText, ...details) => workCard(plan.id + "/" + task.spec.id, firstLine(task.spec.goal),
    (event) => actions.openPlanTask(view, plan.id, task.spec.id, event.currentTarget), false,
    meta(metaText), pill(GOAL_PILL), ...details);
  const taskCard = (task, atMs, ...details) => workCard(task.id, firstLine(task.goal),
    () => actions.showTaskDetails(view, task.id), view.details === task.id, meta(workMeta(task.to, atMs, nowMs)), ...details);

  const queued = [
    ...state.tasks.filter((task) => !task.claimed && wanted(task.to)).map((task) => taskCard(task, task.created_at_ms)),
    ...planTasks(["ready", "waiting_for_assignee", "waiting_on_prerequisites", "waiting_for_writer"]).map((task) => {
      const note = planNote(plan, task);
      return planCard(task, workMeta(task.spec.assignee, 0, nowMs), note && meta(note, "board-meta board-work-note"));
    }),
  ];
  const running = [
    ...state.tasks.filter((task) => task.claimed && wanted(task.to))
      .map((task) => taskCard(task, task.claimed_at_ms ?? 0, lastLineOf(view, task.to))),
    ...planTasks(["running", "blocked", "interrupted"]).map((task) => {
      const since = task.attempts.at(-1)?.started_at_ms ?? 0;
      const status = task.status === "blocked" ? pill(BLOCKED_PILL, "bad")
        : task.status === "interrupted" ? pill(INTERRUPTED_PILL, "waiting") : lastLineOf(view, task.spec.assignee);
      return planCard(task, workMeta(task.spec.assignee, since, nowMs), status);
    }),
  ];
  const events = boardEvents(view);
  const briefs = new Map();
  for (const event of events) {
    if (event.kind === "task_proposed" || event.kind === "task_dispatched") briefs.set(event.task.id, event.task);
  }
  const done = [];
  for (const event of events.toReversed()) {
    if (done.length === DONE_SHOWN) break;
    if (event.kind === "task_finished" && wanted(event.name)) {
      const outcome = outcomeOf(event.outcome);
      const brief = briefs.get(event.task);
      done.push(workCard("result-" + event.sequence, firstLine(brief?.goal ?? event.result),
        () => actions.openResultDetails(view, event.sequence), view.resultDetail === event.sequence,
        meta(doneMeta(event.name, event.at_ms ?? 0, nowMs)), pill(outcomeLabels[outcome], outcomeTones[outcome])));
    } else if (event.kind === "plan_task_reported" && wanted(event.assignee)) {
      const outcome = outcomeOf(event.outcome);
      const goal = planGoal(view, event.plan, event.task_id);
      // A report from a goal the board no longer holds has nothing to open.
      done.push(workCard("report-" + event.sequence, goal ?? event.task_id,
        goal === null ? null : (click) => actions.openPlanTask(view, event.plan, event.task_id, click.currentTarget), false,
        meta(doneMeta(event.assignee, event.at_ms ?? 0, nowMs)), pill(GOAL_PILL),
        pill(outcomeLabels[outcome], outcomeTones[outcome])));
    }
  }
  return [["queued", queued], ["in_progress", running], ["done", done]];
}

function renderClaimControls(view, actions) {
  const claims = onlineMembers(view).map(({ name }) => name).filter((name) =>
    (!view.filter || view.filter === name) && hasStandaloneWorkToClaim(view, name))
    .map((name) => [name, managedClaimBlocker(view, name)]);
  stableList(byId("board-claim-controls"), JSON.stringify(claims), () => claims.map(([name, blocker]) => {
    if (blocker) return meta(blocker);
    const row = element("p");
    row.className = "board-claim";
    row.dataset.focusGroup = "claim-" + name;
    const claim = button(CLAIM_NEXT, () => claimNext(view, name, actions), "agent.claim");
    claim.setAttribute("aria-label", CLAIM_NEXT + " · " + name);
    row.append(element("span", name), claim);
    return row;
  }));
}

function renderWorkFilter(view, actions) {
  const chip = byId("board-work-filter");
  const showAll = byId("board-work-show-all");
  const hadFocus = document.activeElement === showAll;
  chip.hidden = !view.filter;
  byId("board-work-filter-text").textContent = view.filter ? showingTasksFor(view.filter) : "";
  showAll.textContent = SHOW_ALL;
  showAll.onclick = () => actions.filterWork(view, "");
  if (hadFocus && chip.hidden) actions.boardRegionFocus().focus({ preventScroll: true });
}

function renderWork(view, actions) {
  if (!view.state) return;
  renderWorkFilter(view, actions);
  renderClaimControls(view, actions);
  const nowMs = Date.now();
  const dispatch = dispatchLabel(view.state.mode);
  for (const [kind, cards] of columns(view, actions, nowMs)) {
    const section = byId("board-columns").querySelector(`[data-work-column="${kind}"]`);
    section.querySelector("h4").textContent = columnHeading(kind, cards.length);
    const list = section.querySelector(".board-column-cards");
    const signature = JSON.stringify([cards.map((card) => card.outerHTML), dispatch]);
    stableList(list, signature, () => {
      if (!cards.length) return [meta(columnEmpty(kind, dispatch), "board-meta board-column-empty")];
      if (kind !== "done") return cards;
      const more = button(SHOW_ALL_IN_CONVERSATION, () => actions.showConversationResults(view, view.filter));
      more.className = "board-column-more";
      return [...cards, more];
    }, "button", actions.boardRegionFocus());
  }
}

export { claimNext, outcomeOf, outcomeTones, pill, renderWork };
