// Display text for the Agent Board: the browser mirror of `daedalus_proto::board_copy`.
// Every function is pure and takes its times as arguments; both sides are checked against
// scripts/tests/fixtures/agent-board-copy.json.
//
// One signature differs from the Rust side: `foldLine` takes a fifth argument, `describe`,
// the event describer (`describeAgentEvent` from workbench-agent-conversation.js). Rust calls
// `EventKind::describe` directly; passing it in keeps this module free of DOM code, so node
// tests can import it. The fixture test passes the real describer.

// `board_copy::visible`: Unicode bidirectional controls and zero-width characters taken out.
const HIDDEN_CHARACTERS = /[\u00AD\u034F\u061C\u180E\u200B-\u200F\u202A-\u202E\u2028\u2029\u2060-\u2064\u2066-\u2069\uFEFF]/gu;
const START_A_TEAM = "Start a team";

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

// Whether the agent's last result was blocked and it has not claimed work since.
function isBlocked(name, board, timeline) {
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
  if (isBlocked(participant.name, board, timeline)) return { label: "Blocked", tone: "bad" };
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
const youReviewRevision = (revision) => "You review revision " + revision;
const YOU_REVIEW_RECOVERY = "You review task recovery";

// A message's text as the board shows it: the hidden characters taken out, so a bidi override
// or a zero-width character cannot disguise what it says.
const messageText = (text) => text.replace(HIDDEN_CHARACTERS, "");

// "Reason: {reason}" with the hidden characters taken out; empty when nothing is left to show.
function requestReason(reason) {
  const clean = reason.replace(HIDDEN_CHARACTERS, "").trim();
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

// The Team, Work and Needs you labels, keyed as in the fixture's `team_and_work_labels`.
const ADD_AN_OPEN_TERMINAL = "Add an open terminal";
const ADD_TO_BOARD = "Add to board";
const NO_AGENTS = "No agents are on the board yet.";
const START_AN_AGENT_TERMINAL = "Start an Agent terminal to add it to the board.";
// The first-run panel, which fills the board while it has no agents, no team and no live work.
const FIRST_RUN_TITLE = "Set up a team for this workspace";
const FIRST_RUN_BODY = "A lead plans the work and hands tasks to agents. You approve the plan; they do the rest.";
// The first-run steps: what to do, then what it does.
const FIRST_RUN_STEPS = [
  [START_A_TEAM, "Opens agent terminals and makes one of them the lead"],
  ["Give it a goal", "The lead proposes a plan and the agents it needs"],
  ["Approve the plan", "Tasks start; you see them here"],
];
// Above "Add an open terminal" on the first-run panel.
const FIRST_RUN_ALREADY = "Already have agents running?";
// First-run step `number`, counted from 1: "1 · Start a team · Opens agent terminals…".
const firstRunStep = (number) => number + " · " + FIRST_RUN_STEPS[number - 1].join(" · ");
const SHOW_ALL = "Show all";
const SHOW_ALL_IN_CONVERSATION = "Show all in Conversation";
const GOAL_PILL = "Goal";
const WAITS_FOR_WRITER = "waits for a writer";
const DISMISS = "Dismiss";
const REPLY = "Reply";
const REVIEW = "Review";
const REVIEW_TASK = "Review task";
const APPROVE_TASK = "Approve task";
const FOLLOW_UP_TASK = "Follow-up task";
// The Needs you row for an offline agent with assignments keeps its copy; its card says Reconnect.
const RECONNECT_PARTICIPANT = "Reconnect participant";
const OPEN_TERMINAL = "Open terminal";
const RECONNECT = "Reconnect";
const BLOCKED_PILL = "Blocked";
const INTERRUPTED_PILL = "Interrupted";
const REVIEW_RECOVERY = "Review recovery";
const CONFIRM_TERMINAL_STOPPED = "Confirm terminal stopped";
const CLAIM_NEXT = "Claim next";
const TEAM_REFRESHING = "Refreshing the team…";
const TEAM_REFRESHED = "Team refreshed.";
const AGENT_RECONNECTED = "Agent reconnected.";
const AGENT_CHANGED = "This agent changed. Review the Team list.";
const CLAIM_GONE = "This agent is offline or the task is no longer claimed.";
const REDISPATCH_RECONNECTED = "The agent reconnected. Review the current assignment.";
const GOAL_AGENTS_CHANGED = "The agents on the board changed. Review your draft before creating the goal.";
const CLAIM_OFFLINE = "The agent is offline. Reconnect before claiming.";
const CLAIM_MANAGED_BUSY = "This agent has a managed task to finish or recover.";
const AVAILABILITY_CHANGED = "Agent or terminal availability changed. Check Team and try again.";
const UNEXPECTED_AGENT_LIST = "Unexpected agent list.";
const LOADING_AGENTS = "Loading workspace agents…";
const DISPATCH_DESCRIPTION = "Send a standalone task to one agent.";
const teamAndWorkLabels = {
  add_an_open_terminal: ADD_AN_OPEN_TERMINAL, add_to_board: ADD_TO_BOARD, no_agents: NO_AGENTS,
  start_an_agent_terminal: START_AN_AGENT_TERMINAL, show_all: SHOW_ALL, show_all_in_conversation: SHOW_ALL_IN_CONVERSATION,
  goal_pill: GOAL_PILL, waits_for_writer: WAITS_FOR_WRITER, dismiss: DISMISS, reply: REPLY, review: REVIEW,
  review_task: REVIEW_TASK, approve_task: APPROVE_TASK, follow_up_task: FOLLOW_UP_TASK,
  reconnect_participant: RECONNECT_PARTICIPANT, open_terminal: OPEN_TERMINAL, reconnect: RECONNECT,
  blocked_pill: BLOCKED_PILL, interrupted_pill: INTERRUPTED_PILL, review_recovery: REVIEW_RECOVERY,
  confirm_terminal_stopped: CONFIRM_TERMINAL_STOPPED, claim_next: CLAIM_NEXT, team_refreshing: TEAM_REFRESHING,
  team_refreshed: TEAM_REFRESHED, agent_reconnected: AGENT_RECONNECTED, agent_changed: AGENT_CHANGED,
  claim_gone: CLAIM_GONE, redispatch_reconnected: REDISPATCH_RECONNECTED, goal_agents_changed: GOAL_AGENTS_CHANGED,
  claim_offline: CLAIM_OFFLINE, claim_managed_busy: CLAIM_MANAGED_BUSY,
  availability_changed: AVAILABILITY_CHANGED, unexpected_agent_list: UNEXPECTED_AGENT_LIST,
  loading_agents: LOADING_AGENTS, dispatch_description: DISPATCH_DESCRIPTION,
};

// The Needs you button that approves a plan revision: "Approve revision 2".
const approveRevision = (revision) => "Approve revision " + revision;
// The accessible label of a card's body, which filters the work to that agent.
const showTasksFor = (name) => "Show tasks for " + name;
// The chip over the work columns while they show one agent's tasks.
const showingTasksFor = (name) => "Showing tasks for " + name;
// "Show all 5", under the first Needs you rows.
const showAllNeeds = (count) => "Show all " + count;
// What assistive tech calls an agent card: "builder, Thinking, Claude · Opus 5.5".
const cardLabel = (name, state, identityText) => name + ", " + state + ", " + identityText;
// A plan task waiting on an earlier one: "after task 2".
const afterTask = (number) => "after task " + number;

// The agent and age on a queued or running card: "builder · 14m".
function workMeta(agent, atMs, nowMs) {
  const since = age(nowMs, atMs);
  return since === null ? party(agent) : party(agent) + " · " + since;
}

// The agent and age on a done card: "builder · 3m ago".
function doneMeta(agent, atMs, nowMs) {
  const since = age(nowMs, atMs);
  return since === null ? party(agent) : party(agent) + " · " + since + " ago";
}

const firstLine = (text) => text.split("\n").map((line) => line.trim()).find(Boolean) ?? "";

// The detail of a blocked agent: "31m · Waiting for the API key".
function blockedDetail(atMs, nowMs, result) {
  const parts = [];
  const since = age(nowMs, atMs);
  if (since !== null) parts.push(since);
  const line = firstLine(result);
  if (line) parts.push(line);
  return parts.join(" · ");
}

// The detail of a question to the person: "Ship it tonight? · 2m ago".
function asksDetail(text, atMs, nowMs) {
  const line = firstLine(messageText(text));
  const since = age(nowMs, atMs);
  if (since === null) return line;
  return line ? line + " · " + since + " ago" : since + " ago";
}

// A terminal's last row as text, or null for a blank row or one drawn only in box-drawing and
// block characters (a TUI's frame or footer border). The waiting row's detail uses it bare.
function screenLine(lastLine) {
  const line = lastLine?.trim();
  if (!line || /^[\s\u2500-\u259F]*$/u.test(line)) return null;
  return line;
}

// A card's live line: the pane's last line after "›", or null.
function liveLine(lastLine) {
  const line = screenLine(lastLine);
  return line === null ? null : "› " + line;
}

// The Team column when reading the agents failed.
const teamRefreshFailed = (error) => "Could not refresh the team. " + error;
// The notice after a message went to an agent: `board_copy::message_sent`.
const messageSent = (to) => "Message sent to " + to + ".";
// A board read the person asked for that failed, and the Worktrees section's failed read; the daemon's
// words follow as the detail: `board_copy::board_refresh_failed` and `worktrees_read_failed`.
const boardRefreshFailed = (error) => "Could not refresh board. " + error;
const worktreesReadFailed = (error) => "Could not read the worktrees. " + error;
// Browser-only status lines; the native board has no clipboard brief or activity timeline read.
const COPY_BRIEF_FAILED = "Could not copy the brief.";
const COPY_LEAD_BRIEF_FAILED = "Could not copy the lead brief.";
const ACTIVITY_REFRESH_FAILED = "Could not refresh activity.";

// Remove all clean's reason for keeping a worktree whose agent is on the board of another
// workspace open on the same folder.
const ANOTHER_WORKSPACE_USES_IT = "Another workspace uses it.";

// What Remove all clean kept and why, each worktree by its folder name, or null when it kept
// nothing.
function worktreesKept(kept) {
  if (!kept?.length) return null;
  const count = kept.length === 1 ? "1 worktree" : kept.length + " worktrees";
  const reasons = kept.map(({ path, reason }) => {
    const trimmed = path.replace(/[\\/]+$/u, "");
    return trimmed.split(/[\\/]/u).pop() + ": " + reason;
  });
  return "Kept " + count + ". " + reasons.join(" ");
}

// The detail of a plan task that needs recovery: "Blocked · Ship 0.0.49", with a note when the
// previous writer still holds the write slot.
function recoveryDetail(interrupted, goal, writerHold) {
  return (interrupted ? INTERRUPTED_PILL : BLOCKED_PILL) + " · " + goal +
    (writerHold ? " · Previous write terminal must stop before recovery" : "");
}

// The detail of an offline agent that still holds work: "Offline · 2 active assignments".
const reconnectDetail = (assignments) => "Offline · " + plural(assignments, "active assignment", "active assignments");

// The conversation's filters and the picker that narrows it to one agent.
const FILTER_ALL = "All";
const FILTER_MESSAGES = "Messages";
const FILTER_RESULTS = "Results";
const AGENT_PICKER = "Agent";
const EVERYONE = "Everyone";
// The conversation box and its button.
const COMPOSE_PLACEHOLDER = "Message the team or @agent…";
const SEND_MESSAGE = "Send message";
// A result card's buttons; "Follow-up task" is FOLLOW_UP_TASK.
const DETAILS = "Details";
const COPY_BRIEF = "Copy brief";
// The conversation's refresh, which reads new events.
const CHECK_FOR_NEW_EVENTS = "Check for new events";
const CONVERSATION_EMPTY = "No messages or results yet. Agents' messages to each other appear here.";
const CONVERSATION_LOADING = "Loading activity…";
const CONVERSATION_GAP = "Earlier events have expired. Showing retained activity.";
const CONVERSATION_NO_MATCH = "No events match these filters.";
const CONVERSATION_SHOW_EVERYTHING = "Choose All and Everyone to see every event.";
// What the conversation box reads as to assistive technology; its placeholder says what to write.
const COMPOSE_LABEL = "Message";
// The conversation labels, keyed as in the fixture's `conversation_labels`.
const conversationLabels = {
  filter_all: FILTER_ALL, filter_messages: FILTER_MESSAGES, filter_results: FILTER_RESULTS, agent_picker: AGENT_PICKER,
  everyone: EVERYONE, compose_placeholder: COMPOSE_PLACEHOLDER, send_message: SEND_MESSAGE, details: DETAILS,
  follow_up_task: FOLLOW_UP_TASK, copy_brief: COPY_BRIEF, check_for_new_events: CHECK_FOR_NEW_EVENTS,
  empty: CONVERSATION_EMPTY, loading: CONVERSATION_LOADING, gap: CONVERSATION_GAP, no_match: CONVERSATION_NO_MATCH,
  show_everything: CONVERSATION_SHOW_EVERYTHING, compose_label: COMPOSE_LABEL,
};

// A quiet event line in the conversation: "20:34 · Agent left · docs"; without a time, the event
// alone. The text loses its hidden characters, as a message does.
function eventLine(atMs, text, utcOffsetMinutes = localOffset()) {
  const time = clock(atMs, utcOffsetMinutes);
  const clean = messageText(text);
  return time === null ? clean : time + " · " + clean;
}

// The toggle beside a folded run: "Show 2 more events" while folded, "Hide 2 events" once open.
function foldToggle(more, open) {
  const events = more === 1 ? "event" : "events";
  return open ? "Hide " + more + " " + events : "Show " + more + " more " + events;
}

// Who a message typed in the conversation box goes to, and what it says: `{ to, text }`, or
// null when there is nothing to send. A leading "@name" addresses that agent; anything else
// goes to the whole team.
function composeAddress(draft) {
  const trimmed = draft.trim();
  let to = TEAM;
  let text = trimmed;
  const named = /^@(\S+)(.*)$/su.exec(trimmed);
  if (named) {
    to = named[1];
    text = named[2].trim();
  }
  return text ? { to, text } : null;
}

// Refuses a message to a name the board does not have.
const unknownAgent = (name) => "No agent named " + name + " is on the board.";

// Why a draft that is only "@name" sends nothing: it names an agent and says nothing to it.
// Null for any other draft.
function bareMention(draft) {
  const named = /^@(\S+)$/su.exec(draft.trim());
  return named ? "Write a message after @" + named[1] + " to send it." : null;
}

// What the Start dialog says when Start is pressed while an earlier start is still on its way.
const START_IN_PROGRESS = "A start is already in progress. Wait for it to finish.";

// What the conversation box says when Send is pressed while another board action is still running.
const SEND_IN_PROGRESS = "Another board action is still running. Send again when it finishes.";

// The Agent picker as it shows: "Agent · Everyone", or "Agent · builder-1".
const agentPickerLabel = (agent) => AGENT_PICKER + " · " + (agent ?? EVERYONE);

// A result's outcome as it reads; an unknown outcome reads as `completed`.
const outcomeLabels = { completed: "Completed", blocked: "Blocked" };
const outcomeLabel = (outcome) =>
  Object.hasOwn(outcomeLabels, outcome) ? outcomeLabels[outcome] : outcomeLabels.completed;

// Whose result a card's buttons act on: "Completed · builder-1".
const resultOwner = (outcome, name) => outcomeLabel(outcome) + " · " + name;

// A result card's name: "Completed · builder-1 · Write the patch".
const resultCardLabel = (outcome, name, goal) => resultOwner(outcome, name) + " · " + goal;

// Drawers: a task, a goal or an agent over the work and the conversation.
const CLOSE = "Close";
const DONE_WHEN = "Done when";
const ARTIFACTS = "Artifacts";
const NO_ARTIFACTS = "None";
const CANCEL_TASK = "Cancel task";
const REDISPATCH = "Redispatch…";
const REJECT_TASK = "Reject task";
const REPORT_RESULT = "Report result";
const CONFIRM_CANCELLATION = "Confirm cancellation";
// A queued or claimed task whose agent went offline.
// A task drawer whose task left the board, as native `task_drawer` shows it.
const TASK_DETAILS = "Task details";
const TASK_NO_LONGER_OPEN = "This task is no longer open.";
const OFFLINE_ASSIGNMENT = "The recipient is offline. Reconnect them to keep the assignment.";
const HISTORY = "History";
const BACK_TO_PLAN = "Back to plan";
// Opens the feedback field that sends a revision back to the lead.
const SEND_BACK = "Send back…";
const GOAL_TABLE = ["#", "Task", "Agent", "Access", "After"];
// The heading of the plan table's last column, where a task shows "new" or "changed"; hidden visually.
const GOAL_MARK_COLUMN = "Change";
const MORE_ACTIONS = "More actions";
const MAKE_ORCHESTRATOR = "Make orchestrator";
const PAUSE_NUDGES = "Pause nudges";
const RESUME_NUDGES = "Resume nudges";
const REMOVE_FROM_BOARD = "Remove from board";
const KEEP = "Keep";
const REMOVE_BLOCKED_BY_GOAL = "Close the active goal before removing this agent.";
const REMOVE_BLOCKED_BY_TASKS = "Finish or cancel this agent's tasks before removing it.";
const AGENT_NO_TASKS = "No tasks for this agent yet.";
const SECTION_TERMINAL = "Terminal";
const SECTION_TASKS = "Tasks";
const SECTION_THREAD = "Thread";
const TAIL_EMPTY = "No output yet.";
const TAIL_LOADING = "Loading output…";
// How many rows of an agent's terminal the drawer shows.
const TAIL_ROWS = 12;
const POLICY_TITLE = "Approval policy";
const CANCEL = "Cancel";
const SAVE_APPROVAL_MODE = "Save approval mode";
const REFRESH_BOARD = "Refresh board";
const BACK_TO_TERMINALS = "Back to terminals";
// The drawer labels, keyed as in the fixture's `drawer_labels`.
const drawerLabels = {
  close: CLOSE, done_when: DONE_WHEN, artifacts: ARTIFACTS, no_artifacts: NO_ARTIFACTS, cancel_task: CANCEL_TASK,
  redispatch: REDISPATCH, reject_task: REJECT_TASK, approve_task: APPROVE_TASK, claim_next: CLAIM_NEXT,
  report_result: REPORT_RESULT, follow_up_task: FOLLOW_UP_TASK, confirm_cancellation: CONFIRM_CANCELLATION,
  offline_assignment: OFFLINE_ASSIGNMENT, history: HISTORY, back_to_plan: BACK_TO_PLAN, send_back: SEND_BACK,
  goal_table: GOAL_TABLE, open_terminal: OPEN_TERMINAL, reconnect: RECONNECT, more_actions: MORE_ACTIONS,
  make_orchestrator: MAKE_ORCHESTRATOR, pause_nudges: PAUSE_NUDGES, resume_nudges: RESUME_NUDGES,
  copy_brief: COPY_BRIEF, remove_from_board: REMOVE_FROM_BOARD, keep: KEEP,
  remove_blocked_by_goal: REMOVE_BLOCKED_BY_GOAL, remove_blocked_by_tasks: REMOVE_BLOCKED_BY_TASKS,
  agent_no_tasks: AGENT_NO_TASKS, section_terminal: SECTION_TERMINAL, section_tasks: SECTION_TASKS,
  section_thread: SECTION_THREAD, tail_empty: TAIL_EMPTY, tail_loading: TAIL_LOADING, send_message: SEND_MESSAGE,
  policy_title: POLICY_TITLE, cancel: CANCEL, save_approval_mode: SAVE_APPROVAL_MODE, refresh_board: REFRESH_BOARD,
  back_to_terminals: BACK_TO_TERMINALS,
};

// The task drawer's status pill, by stage, by outcome, or cancelled: `{ label, tone }`.
const taskPills = {
  awaitingApproval: { label: "Awaiting approval", tone: "waiting" },
  queued: { label: "Queued", tone: "muted" },
  inProgress: { label: "In progress", tone: "working" },
  done: { label: "Done", tone: "accent" },
  blocked: { label: "Blocked", tone: "bad" },
  cancelled: { label: "Cancelled", tone: "muted" },
};
const taskPill = {
  forStage: (stage) => ({ proposal: taskPills.awaitingApproval, queued: taskPills.queued, claimed: taskPills.inProgress })[stage],
  // An unknown outcome reads as completed, as `outcomeLabel` does.
  forOutcome: (outcome) => outcome === "blocked" ? taskPills.blocked : taskPills.done,
  cancelled: taskPills.cancelled,
};

// "From lead → reviewer · proposed 2m ago · task 7f3a12bc".
function taskDrawerMeta(task, nowMs) {
  return proposalDetail(task, nowMs) + " · task " + task.id.replaceAll("-", "").slice(0, 8);
}

// "reviewer is offline. Approving queues the task until it reconnects."
const offlineNote = (to) => to + " is offline. Approving queues the task until it reconnects.";

// The goal drawer's pill.
function goalPill(plan) {
  switch (plan.status) {
    case "waiting_for_plan": return "Waiting for a plan";
    case "awaiting_approval": return "Revision " + plan.revision + " awaits you";
    case "running": return "Running";
    case "completed": return "Completed";
    default: return "Cancelled";
  }
}

// The mark beside a plan task: "new", "changed", or nothing.
const markLabel = (mark) => mark === "new" || mark === "changed" ? mark : "";

// "Remove builder", the second step of removing an agent, and the question it answers.
const removeAgent = (name) => "Remove " + name;
const removeQuestion = (name) => "Remove " + name + " from the board? It stops receiving tasks until it registers again.";

const tailFailed = (error) => "Could not read the terminal: " + error;
const tailOffline = (name) => name + " is offline. Reconnect to see its terminal.";

// A task in the agent drawer: "In progress · Write the patch".
const drawerTaskLine = (pill, goal) => pill + " · " + goal;

const threadEmpty = (name) => "No messages with " + name + " yet.";
const threadPlaceholder = (name) => "Message " + name + "…";

// "Claude · Opus 5.5 · active 2m ago": the agent's identity and when it last wrote.
function agentDrawerIdentity(participant, nowMs) {
  const active = activeAgo(nowMs, participant.last_output_at);
  return active === null ? identity(participant) : identity(participant) + " · " + active;
}

// Rust's `char::is_control`: the C0 and C1 controls and DEL.
const controlCharacters = /[\u0000-\u001F\u007F-\u009F]/gu;
// The last TAIL_ROWS rows of an agent's terminal worth showing, oldest first. Each row loses
// its control, bidirectional and zero-width characters, because a terminal can print
// anything; then, like every terminal line on the board, blank rows and rows drawn only in
// box-drawing characters go.
function terminalTail(rows) {
  const tail = [];
  for (let index = rows.length - 1; index >= 0 && tail.length < TAIL_ROWS; index -= 1) {
    const line = screenLine(rows[index].replace(controlCharacters, "").replace(HIDDEN_CHARACTERS, ""));
    if (line !== null) tail.push(line);
  }
  return tail.reverse();
}

// The header chip that opens the policy popover, and what each choice in it does.
const policyChip = (mode) => mode === "auto_start" ? "Direct dispatch" : "Approval required";
const policyDescription = (mode) => mode === "auto_start"
  ? "Tasks go straight to the agent's queue." : "Each task waits until you approve it.";

export {
  AGENT_NO_TASKS, ARTIFACTS, BACK_TO_PLAN, BACK_TO_TERMINALS, CANCEL, CANCEL_TASK, CLOSE, CONFIRM_CANCELLATION,
  DONE_WHEN, GOAL_MARK_COLUMN, GOAL_TABLE, HISTORY, KEEP, MAKE_ORCHESTRATOR, MORE_ACTIONS, NO_ARTIFACTS, OFFLINE_ASSIGNMENT, PAUSE_NUDGES,
  POLICY_TITLE, REDISPATCH, REFRESH_BOARD, REJECT_TASK, TASK_DETAILS, TASK_NO_LONGER_OPEN, REMOVE_BLOCKED_BY_GOAL, REMOVE_BLOCKED_BY_TASKS,
  REMOVE_FROM_BOARD, REPORT_RESULT, RESUME_NUDGES, SAVE_APPROVAL_MODE, SECTION_TERMINAL, SECTION_TASKS, SECTION_THREAD,
  SEND_BACK, TAIL_EMPTY, TAIL_LOADING, agentDrawerIdentity, drawerLabels, drawerTaskLine, goalPill, markLabel,
  offlineNote, policyChip, policyDescription, removeAgent, removeQuestion, tailFailed, tailOffline, taskDrawerMeta,
  taskPill, terminalTail, threadEmpty, threadPlaceholder,
};
export {
  ACTIVITY_REFRESH_FAILED, COPY_BRIEF_FAILED, COPY_LEAD_BRIEF_FAILED, HIDDEN_CHARACTERS, START_A_TEAM,
  boardRefreshFailed, messageSent, worktreesReadFailed,
  ADD_AN_OPEN_TERMINAL, ADD_TO_BOARD, AGENT_CHANGED, ANOTHER_WORKSPACE_USES_IT, AGENT_PICKER, AGENT_RECONNECTED, APPROVE_TASK, BLOCKED_PILL,
  CHECK_FOR_NEW_EVENTS, CLAIM_GONE, CLAIM_NEXT, DISPATCH_DESCRIPTION, GOAL_AGENTS_CHANGED, REDISPATCH_RECONNECTED,
  COMPOSE_LABEL, COMPOSE_PLACEHOLDER, CONFIRM_TERMINAL_STOPPED, CONVERSATION_EMPTY, CONVERSATION_GAP,
  CONVERSATION_LOADING, CONVERSATION_NO_MATCH, CONVERSATION_SHOW_EVERYTHING, COPY_BRIEF, DETAILS, DISMISS, EVERYONE, FILTER_ALL,
  FIRST_RUN_ALREADY, FIRST_RUN_BODY, FIRST_RUN_STEPS, FIRST_RUN_TITLE, firstRunStep,
  FILTER_MESSAGES, FILTER_RESULTS, FOLLOW_UP_TASK, GOAL_PILL, INTERRUPTED_PILL, NO_AGENTS, NOTHING_NEEDS_YOU,
  OPEN_TERMINAL, PERSON, RECONNECT, RECONNECT_PARTICIPANT, REGION_CONVERSATION, REGION_DRAWER, REGION_NEEDS_YOU,
  REGION_TEAM, REGION_WORK, REPLY, REVIEW, REVIEW_RECOVERY, REVIEW_TASK, SEND_MESSAGE, SETUP_STEPS, SHOW_ALL,
  SHOW_ALL_IN_CONVERSATION, SEND_IN_PROGRESS, START_AN_AGENT_TERMINAL, START_IN_PROGRESS, TEAM, TEAM_REFRESHED, TEAM_REFRESHING, WAITS_FOR_WRITER,
  activeAgo, afterTask, age, agentPickerLabel, approveRevision, asksDetail, asksTitle, bareMention, blockedDetail, blockedTitle,
  cardLabel, cardState, clientLabels, clientMark, clock, columnEmpty, columnHeading, composeAddress, conversationLabels,
  doneMeta, eventLine, foldLine, foldToggle, goalLine, identity, isBlocked, isRoutine, liveLine, messageHeader, messageText,
  needsHeading, youReviewRevision, YOU_REVIEW_RECOVERY, outcomeLabel, outcomeLabels, party, pills, proposalDetail, reconnectDetail, recoveryDetail,
  requestReason, resultCardLabel, resultOwner, revisionChanges, revisionTitle, roleLine, screenLine, showAllNeeds,
  showTasksFor, showingTasksFor, taskMeta, teamAndWorkLabels, teamHeading, teamRefreshFailed, unknownAgent,
  waitingTitle, workMeta, worktreesKept,
};
