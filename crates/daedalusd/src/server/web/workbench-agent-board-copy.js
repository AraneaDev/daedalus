// Display text for the Agent Board: the browser mirror of `daedalus_proto::board_copy`.
// Every function is pure and takes its times as arguments; both sides are checked against
// scripts/tests/fixtures/agent-board-copy.json.
//
// One signature differs from the Rust side: `foldLine` takes a fifth argument, `describe`,
// the event describer (`describeAgentEvent` from workbench-agent-activity.js). Rust calls
// `EventKind::describe` directly; passing it in keeps this module free of DOM code, so node
// tests can import it. The fixture test passes the real describer.

const PERSON = "the person";
const TEAM = "the team";

const NOTHING_NEEDS_YOU = "Nothing needs you right now.";
// The board's region names, in reading order. Each heads its region and names its landmark.
const REGION_NEEDS_YOU = "Needs you";
const REGION_TEAM = "Team";
const REGION_WORK = "Work";
const REGION_CONVERSATION = "Conversation";
// The drawer that opens over Work and Conversation.
const REGION_DRAWER = "Details";

// The browser's UTC offset in minutes east of UTC, the sign `board_copy` uses.
const localOffset = () => -new Date().getTimezoneOffset();
const plural = (count, one, many) => count + " " + (count === 1 ? one : many);

// A short age: "12s", "4m", "2h", "3d". null when the time was never recorded.
function age(nowMs, atMs) {
  if (!atMs) return null;
  const seconds = Math.floor(Math.max(0, nowMs - atMs) / 1000);
  if (seconds < 60) return seconds + "s";
  if (seconds < 3600) return Math.floor(seconds / 60) + "m";
  if (seconds < 86_400) return Math.floor(seconds / 3600) + "h";
  return Math.floor(seconds / 86_400) + "d";
}

// "active 12s ago", from the pane's last output.
function activeAgo(nowMs, lastOutputAt) {
  const since = age(nowMs, lastOutputAt);
  return since === null ? null : "active " + since + " ago";
}

// The wall-clock time as "20:31" in the given UTC offset. null for an unrecorded time.
function clock(atMs, utcOffsetMinutes = localOffset()) {
  if (!atMs) return null;
  const minutes = Math.floor(atMs / 60_000) + utcOffsetMinutes;
  const ofDay = ((minutes % 1440) + 1440) % 1440;
  const pad = (value) => String(value).padStart(2, "0");
  return pad(Math.floor(ofDay / 60)) + ":" + pad(ofDay % 60);
}

// The client labels, keyed by the wire name of the agent client.
const clientLabels = { claude: "Claude", codex: "Codex", agy: "Agy" };
const clientMarks = { claude: "C", codex: "X", agy: "A" };
// The letter and name an agent client shows under.
function clientMark(client) {
  return Object.hasOwn(clientLabels, client)
    ? { mark: clientMarks[client], label: clientLabels[client] }
    : { mark: "?", label: "Client unknown" };
}

// "Claude · Opus 5.5", "Codex · default model", "Agy · model unknown".
function identity(participant) {
  const { mark, label } = clientMark(participant.client);
  if (mark === "?") return label;
  // Only agents Daedalus started carry a role, and they start on the default model.
  const model = participant.model ?? (participant.role ? "default model" : "model unknown");
  return label + " · " + model;
}

function blocked(name, board, timeline) {
  if (board.tasks.some((task) => task.claimed && task.to === name)) return false;
  let result = false;
  for (const event of timeline) {
    if (event.kind === "task_claimed" && event.name === name) result = false;
    else if (event.kind === "task_finished" && event.name === name) result = event.outcome === "blocked";
    else if (event.kind === "plan_task_reported" && event.assignee === name) result = event.outcome === "blocked";
  }
  return result;
}

// The state line of an agent card: the first rule that matches.
function cardState(participant, board, timeline) {
  const state = participant.agent_state;
  if (!participant.online) return { label: "Offline", tone: "muted" };
  if (state === "waiting_for_approval") return { label: "Needs approval", tone: "waiting" };
  if (state === "error") return { label: "Error", tone: "bad" };
  if (blocked(participant.name, board, timeline)) return { label: "Blocked", tone: "bad" };
  if (state === "thinking") return { label: "Thinking", tone: "working" };
  return { label: "Idle", tone: "muted" };
}

// "Builder · Fix selection on resize · 14m", "Reviewer · 1 queued", "Lead", "".
function roleLine(participant, board, plan, nowMs) {
  const { name } = participant;
  const role = participant.role ?? (board.orchestrator === name ? "Lead" : "");
  const parts = role ? [role] : [];
  const claimed = board.tasks.find((task) => task.claimed && task.to === name);
  let working = claimed ? [claimed.goal, claimed.claimed_at_ms ?? 0] : null;
  for (const task of plan?.tasks ?? []) {
    if (working) break;
    const attempt = task.attempts.findLast((entry) => entry.assignee === name && entry.outcome == null);
    if (attempt && task.status === "running") working = [task.spec.goal, attempt.started_at_ms];
  }
  if (working) {
    parts.push(working[0]);
    const since = age(nowMs, working[1]);
    if (since !== null) parts.push(since);
  }
  const queued = board.tasks.filter((task) => !task.claimed && task.to === name).length +
    (plan?.tasks.filter((task) => task.spec.assignee === name && task.status === "ready").length ?? 0);
  if (queued > 0) parts.push(queued + " queued");
  return parts.join(" · ");
}

// The small badges under a card: "Nudges off", "Auto-approve".
function pills(participant) {
  const badges = [];
  if (participant.nudges === false) badges.push("Nudges off");
  if (participant.auto_approve) badges.push("Auto-approve");
  return badges;
}

// How a conversation names a party: the person is "you", the team is "team".
function party(name) {
  return name === PERSON ? "you" : name === TEAM ? "team" : name;
}

// "20:31 · reviewer → lead"; without a time, "reviewer → lead".
function messageHeader(atMs, from, to, utcOffsetMinutes = localOffset()) {
  const route = party(from) + " → " + party(to);
  const time = clock(atMs, utcOffsetMinutes);
  return time === null ? route : time + " · " + route;
}

const columnNames = { queued: "Queued", in_progress: "In progress", done: "Done" };
// "Queued · 2", "In progress · 2", "Done · 3".
function columnHeading(column, count) {
  return columnNames[column] + " · " + count;
}

// What an empty column says. `dispatchLabel` is the button that adds work.
function columnEmpty(column, dispatchLabel) {
  if (column === "queued") return "Nothing queued. Use " + dispatchLabel + " to add work.";
  if (column === "in_progress") return "Nothing in progress. Queued tasks start when an agent takes them.";
  return "Nothing done yet.";
}

function sameValue(left, right) {
  if (left === right) return true;
  if (typeof left !== "object" || typeof right !== "object" || left === null || right === null) return false;
  if (Array.isArray(left) !== Array.isArray(right)) return false;
  const keys = Object.keys(left);
  return keys.length === Object.keys(right).length &&
    keys.every((key) => Object.hasOwn(right, key) && sameValue(left[key], right[key]));
}

// How each task of a revision differs from the one before, matched by position, and the
// one-line summary. The summary is null when nothing changed or there is no previous revision.
function revisionChanges(previous, current, previousRevision) {
  if (!previous.length) return { marks: current.map(() => "none"), summary: null };
  const marks = [];
  const notes = [];
  for (let index = 0; index < Math.max(previous.length, current.length); index += 1) {
    const number = index + 1;
    const [before, after] = [previous[index], current[index]];
    if (before && after) {
      const changed = !sameValue(before, after);
      marks.push(changed ? "changed" : "none");
      if (changed) notes.push("task " + number + " changed");
    } else if (after) {
      marks.push("new");
      notes.push("task " + number + " added");
    } else {
      notes.push("task " + number + " removed");
    }
  }
  const summary = notes.length ? "Changed since revision " + previousRevision + ": " + notes.join(", ") + "." : null;
  return { marks, summary };
}

// "Plan revision 2 · 4 tasks from lead".
function revisionTitle(revision, tasks, lead) {
  return "Plan revision " + revision + " · " + plural(tasks, "task", "tasks") + " from " + lead;
}

const route = (task) => "From " + party(task.from) + " → " + party(task.to);

// "From lead → reviewer · proposed 2m ago".
function proposalDetail(task, nowMs) {
  const since = age(nowMs, task.created_at_ms);
  return since === null ? route(task) : route(task) + " · proposed " + since + " ago";
}

const waitingTitle = (name) => name + " is waiting for approval in its terminal";
const blockedTitle = (name) => name + " is blocked";
const asksTitle = (name) => name + " asks";
// "Needs you · 2".
const needsHeading = (count) => "Needs you · " + count;

// Unicode bidirectional controls and zero-width characters a request could hide text with.
const hiddenCharacters = /[\u00AD\u034F\u061C\u180E\u200B-\u200F\u202A-\u202E\u2028\u2029\u2060-\u2064\u2066-\u2069\uFEFF]/gu;
// "Reason: {reason}" with the hidden characters taken out; empty when nothing is left to show.
function requestReason(reason) {
  const clean = reason.replace(hiddenCharacters, "").trim();
  return clean ? "Reason: " + clean : "";
}

// "Goal · Ship 0.0.49 · 3 of 7 tasks done", "No active goal".
function goalLine(plan) {
  if (!plan) return "No active goal";
  const done = plan.tasks.filter((task) => task.status === "done").length;
  return "Goal · " + plan.goal + " · " + done + " of " + plural(plan.tasks.length, "task", "tasks") + " done";
}

// The heading over the agent cards.
function teamHeading(board) {
  const agents = board.participants.length;
  const { team } = board;
  if (!team) return "Agents · " + agents;
  return "Team · " + team.name + " · " + plural(agents, "agent", "agents") + " · " +
    team.extra_used + " of " + team.extra_agents + " extra used";
}

const stageVerbs = { proposal: "proposed", queued: "queued", claimed: "claimed" };
// "From lead → reviewer · proposed 2m ago · task 7f3a12bc".
function taskMeta(task, stage, nowMs) {
  const since = age(nowMs, stage === "claimed" ? task.claimed_at_ms ?? 0 : task.created_at_ms);
  const parts = [route(task)];
  if (since !== null) parts.push(stageVerbs[stage] + " " + since + " ago");
  parts.push("task " + task.id.slice(0, 8));
  return parts.join(" · ");
}

// A folded run of routine events: the first one, then how many more. `describe` gives an
// event's text, the browser mirror of `EventKind::describe`.
function foldLine(atMs, first, more, utcOffsetMinutes, describe) {
  const parts = [];
  const time = clock(atMs, utcOffsetMinutes ?? localOffset());
  if (time !== null) parts.push(time);
  parts.push(describe(first), more + " more " + (more === 1 ? "event" : "events"));
  return parts.join(" · ");
}

const routineKinds = new Set([
  "joined", "participant_left", "task_claimed", "task_dispatched", "orchestrator_selected", "approval_mode_changed",
  "plan_task_ready",
]);
// Whether an event may fold into a run. Results, messages, undelivered briefs and agent requests never do.
const isRoutine = (event) => routineKinds.has(event.kind);

// The setup step Needs you offers while no orchestrator is online, the browser mirror of
// `board_copy::SetupStep`.
const SETUP_STEPS = {
  choose: { label: "Choose an orchestrator", detail: "Select an online orchestrator in Team." },
  register: { label: "Register a terminal", detail: "Add an open Agent terminal to the board from Team." },
  reconnect: { label: "Reconnect an agent", detail: "Reconnect an agent or open an Agent terminal." },
  open: { label: "Open an Agent", detail: "Open an Agent terminal, then add it to the board from Team." },
};

export {
  NOTHING_NEEDS_YOU, SETUP_STEPS, REGION_CONVERSATION, REGION_DRAWER, REGION_NEEDS_YOU, REGION_TEAM, REGION_WORK,
  activeAgo, age, asksTitle, blockedTitle, cardState, clientLabels, clientMark, clock, columnEmpty, columnHeading,
  foldLine, goalLine, identity, isRoutine, messageHeader, needsHeading, party, pills, proposalDetail, requestReason,
  revisionChanges, revisionTitle, roleLine, taskMeta, teamHeading, waitingTitle,
};
