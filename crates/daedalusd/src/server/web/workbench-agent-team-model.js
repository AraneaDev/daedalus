// Agent teams for the browser board: the mirror of `daedalus_proto::agent_team`'s copy and
// constants, and of the native Start dialog's draft (`daedalus-ui` agent_board::team_draft).
// Every function is pure; both sides are checked against
// scripts/tests/fixtures/agent-team-copy.json.

import { HIDDEN_CHARACTERS, START_A_TEAM, clientLabels } from "./workbench-agent-board-copy.js";

// The most agents one role row starts, and the extra agents a team may request.
const MAX_ROW_COUNT = 8;
const MAX_EXTRA_AGENTS = 4;
const DEFAULT_EXTRA_AGENTS = 2;
// `agent_bus::RESERVED_NAMES`: the conversation's "person" and "team", and "you", the person's label.
const RESERVED_NAMES = ["person", "team", "you"];

const CLIENTS = ["claude", "codex", "agy"];
const clientLabel = (client) => clientLabels[client] ?? "Agent";
const MODEL_SUGGESTIONS = {
  claude: ["opus", "sonnet", "haiku", "fable"],
  codex: ["gpt-6.2-sol"],
  agy: ["gemini-4-neon-high", "gemini-4-neon-medium"],
};

const ADD_AGENTS_TO_THE_TEAM = "Add agents to the team";
const ADD_AN_AGENT = "Add an agent";
const STOP_TEAM = "Stop team";
const NEW_GOAL = "New goal";
const DEFAULT_ROLE = "Builder";

// The dialog's labels, keyed as in the fixture's `dialog_labels`.
const dialogLabels = {
  start_a_team: START_A_TEAM, add_agents_to_the_team: ADD_AGENTS_TO_THE_TEAM, add_an_agent: ADD_AN_AGENT,
  stop_team: STOP_TEAM, stop_team_title: "Stop team?", new_goal: NEW_GOAL, shape: "Shape", role: "Role",
  client: "Client", model: "Model", model_suggestions: "Model suggestions", count: "Count", where: "Where",
  shared_checkout: "Shared checkout", own_worktree: "Own worktree", permissions: "Permissions",
  client_default: "Client default", auto_approve: "Auto-approve", lead: "Lead", name: "Name", goal: "Goal",
  extra_agents: "Extra agents the lead may request", shape_name: "Shape name", add_role: "Add role",
  remove_role: "Remove role", save_as_shape: "Save as shape", delete_shape: "Delete shape", start: "Start",
  retry_failed: "Retry failed", close: "Close", cancel: "Cancel", not_sent: "The team action could not be sent.",
  unexpected_reply: "Unexpected agent team reply.",
  timed_out: "The team action timed out. Refresh the board to see what changed.",
  failed: "The team action failed unexpectedly.", default_role: DEFAULT_ROLE,
};
// Where an agent works and what it may do without asking, as wire value and label.
const PLACES = [["shared", dialogLabels.shared_checkout], ["worktree", dialogLabels.own_worktree]];
const PERMISSIONS = [["client_default", dialogLabels.client_default], ["auto_approve", dialogLabels.auto_approve]];

const deleteShapeConfirm = (name) => "Delete " + name;

// Any case, ASCII only, as `eq_ignore_ascii_case`.
const isReservedName = (name) =>
  RESERVED_NAMES.includes(name.replace(/[A-Z]/g, (letter) => letter.toLowerCase()));
const reservedNameError = (name) => name + " is reserved. Choose another name.";

const row = (role, client, count, orchestrator) => ({
  role, client, model: null, count, place: "shared", permissions: "client_default", orchestrator,
});
const leadRow = () => row("Lead", "claude", 1, true);
// `builtin_shapes()`: the shapes every installation offers.
const BUILTIN_SHAPES = [
  { name: "Solo", rows: [leadRow()] },
  { name: "Lead + 2 builders", rows: [leadRow(), row("Builder", "claude", 2, false)] },
  { name: "Build + review", rows: [leadRow(), row("Builder", "claude", 1, false), row("Reviewer", "codex", 1, false)] },
];

const spec = (row, name) => ({
  name, role: row.role, client: row.client, model: row.model ?? null, place: row.place ?? "shared",
  permissions: row.permissions ?? "client_default", orchestrator: Boolean(row.orchestrator),
});

// Turns rows into named agents. `taken` says whether a name is on the board; reserved names
// are never given.
function deriveNames(rows, taken) {
  const agents = [];
  for (const row of rows) {
    const base = row.role.toLowerCase().replaceAll(" ", "-");
    const free = (name) => !taken(name) && !isReservedName(name) && !agents.some((agent) => agent.name === name);
    if (row.count === 1 && free(base)) {
      agents.push(spec(row, base));
      continue;
    }
    for (let made = 0, index = 1; made < row.count; index++) {
      const name = base + "-" + index;
      if (free(name)) {
        agents.push(spec(row, name));
        made++;
      }
    }
  }
  return agents;
}

const plural = (count, one, many) => count + " " + (count === 1 ? one : many);

function startSummary(agents) {
  const worktrees = agents.filter(({ place }) => place === "worktree").length;
  const text = "Opens " + plural(agents.length, "agent terminal", "agent terminals") + " in this workspace";
  if (worktrees === 0) return text;
  return text + (worktrees === 1 ? ", 1 in its own worktree" : ", " + worktrees + " in their own worktrees");
}

function requestTitle(request, team, position) {
  const client = clientLabel(request.client);
  const who = request.model ? client + " · " + request.model : client;
  const number = team.extra_used + position + 1;
  return request.from + " wants another agent: " + who + " as " + request.role +
    " (" + number + " of " + team.extra_agents + " extra)";
}

function worktreeDetail(status) {
  const agent = status.agent_on_board ? status.agent + " (on the board)" : status.agent;
  if (status.error != null) return status.branch + " · " + agent + " · " + status.error;
  const changes = status.uncommitted === 0 ? "no uncommitted changes"
    : plural(status.uncommitted, "uncommitted change", "uncommitted changes");
  return status.branch + " · " + agent + " · " + changes + " · " + plural(status.ahead, "commit", "commits") +
    " ahead of " + status.base_branch;
}

function stopConfirmation(team, planActive) {
  const members = team.members;
  const names = members.length === 0 ? "no one" : members.length === 1 ? members[0]
    : members.slice(0, -1).join(", ") + " and " + members.at(-1);
  let text = "Closes the terminals of " + names + " and removes them from the board. Worktrees are kept.";
  if (planActive) text += " Agents on the active goal plan stay on the board, offline, until you cancel the plan.";
  return text;
}

function outcomeLine(outcome, started) {
  const state = started ? "Started" : "Failed";
  const line = outcome.spec.name + " · " + state;
  return outcome.error != null ? line + " · " + outcome.error : line;
}

const goalNotSent = (error) => "The goal was not sent · " + error;

// --- Agent requests and team worktrees ---

// The Needs you row of a lead's request, and its inline decline.
const requestLabels = { change: "Change…", decline: "Decline", start_it: "Start it", decline_reason: "Reason (optional)" };
const worktreeLabels = {
  worktrees: "Worktrees", copy_path: "Copy path", path_copied: "Path copied.", remove: "Remove",
  remove_all_clean: "Remove all clean", also_delete_branch: "Also delete the branch",
  close_stops_team: "Stops the team and closes its terminals first.",
};
const visibleText = (text) => text.replace(HIDDEN_CHARACTERS, "");
// The uncommitted changes the removal confirmation names before "and N more".
const NAMED_CHANGES = 5;

function reviewedWorktree({ path, branch, base_branch, agent, created_at_ms = 0, registration_id, agent_pane }) {
  return { path, branch, base_branch, agent, created_at_ms, ...(registration_id ? { registration_id } : {}),
    ...(agent_pane ? { agent_pane } : {}) };
}

// Clean: nothing uncommitted, nothing ahead and read without an error. `merged` alone says nothing.
const isClean = (status) => status.uncommitted === 0 && status.ahead === 0 && status.error == null;
const worktreesHeading = (count) => worktreeLabels.worktrees + " · " + count;
const worktreePath = (path) => visibleText(path);
const removeWorktreeTitle = (agent) => "Remove the worktree for " + agent + "?";

function uncommittedLost(changes) {
  if (!changes.length) return "";
  let paths = changes.slice(0, NAMED_CHANGES).map(visibleText).join(", ");
  if (changes.length > NAMED_CHANGES) paths += " and " + (changes.length - NAMED_CHANGES) + " more";
  return "It has " + plural(changes.length, "uncommitted change", "uncommitted changes") + ": " + paths + ". " +
    (changes.length === 1 ? "It" : "They") + " will be lost.";
}

const closesAgentTerminal = (agent) => agent + " is still on the board. Its terminal will be closed first.";
const unmergedBranch = (branch, base) => branch + " is not merged into " + base + ". Delete it anyway?";
const ignoredFilesDeleted = (worktrees) =>
  worktrees === 1 ? "Ignored files in it are deleted too." : "Ignored files in them are deleted too.";
const closeRowsHidden = (count) => count + " more not shown. Make the window taller to see them.";
const removeCleanWorktrees = (count) => "Remove " + plural(count, "clean worktree", "clean worktrees");
const worktreeKept = (agent, uncommitted, ahead, base) => {
  const changes = plural(uncommitted, "uncommitted change", "uncommitted changes");
  const commits = plural(ahead, "commit", "commits") + " ahead of " + base;
  if (uncommitted > 0 && ahead > 0) return agent + "'s worktree has " + changes + " and " + commits + ", and is kept.";
  if (ahead > 0) return agent + "'s worktree has " + commits + " and is kept.";
  return agent + "'s worktree has " + changes + " and is kept.";
};

// --- The Start dialog's draft ---

// What the Start dialog does: New goal is the goal draft; the others start agents.
const MODES = { newGoal: "new_goal", team: "team", addAgent: "add_agent", addToTeam: "add_to_team" };
const modeTitles = {
  new_goal: NEW_GOAL, team: START_A_TEAM, add_agent: ADD_AN_AGENT, add_to_team: ADD_AGENTS_TO_THE_TEAM,
};
const modeTitle = (mode) => modeTitles[mode];
const startsTeam = (mode) => mode === MODES.team;
// The shape the dialog opens on the first time.
const FIRST_SHAPE = "Lead + 2 builders";

function newDraft(mode, shape, taken) {
  const draft = {
    mode, rowsMode: mode, shape: shape.name, rows: [], names: [], goal: "", extraAgents: DEFAULT_EXTRA_AGENTS,
    outcomes: [], request: null, typed: new Map(), confirmDelete: null, members: [], notes: [], error: "",
    shapeName: "", picker: null,
  };
  resetRows(draft, shape, taken);
  return draft;
}

// Puts back the rows the mode starts with; the last start's outcomes and typed names go.
function resetRows(draft, shape, taken) {
  draft.rowsMode = draft.mode;
  draft.typed.clear();
  draft.outcomes = [];
  draft.members = [];
  draft.notes = [];
  draft.error = "";
  draft.confirmDelete = null;
  if (startsTeam(draft.mode)) {
    draft.shape = shape.name;
    draft.rows = structuredClone(shape.rows);
  } else {
    draft.rows = [row(DEFAULT_ROLE, "claude", 1, false)];
  }
  draft.picker = null;
  refreshNames(draft, taken);
}

const slotKey = (row, agent) => row + ":" + agent;
function slots(draft) {
  return draft.rows.flatMap((row, index) => Array.from({ length: row.count }, (_, agent) => slotKey(index, agent)));
}

// Derives the names again, skipping the ones taken and the ones the person typed.
function refreshNames(draft, taken) {
  for (const key of [...draft.typed.keys()]) {
    const [row, agent] = key.split(":").map(Number);
    if (!(agent < (draft.rows[row]?.count ?? 0))) draft.typed.delete(key);
  }
  const typed = [...draft.typed.values()].map((name) => name.trim());
  const derived = deriveNames(draft.rows, (name) => taken(name) || typed.includes(name));
  draft.names = slots(draft).map((slot, index) => draft.typed.get(slot) ?? derived[index].name);
}

// Keeps the name in field `index` as the person typed it.
function nameTyped(draft, index) {
  const slot = slots(draft)[index];
  if (slot !== undefined && draft.names[index] !== undefined) draft.typed.set(slot, draft.names[index]);
}

// Removes a row; the names typed in later rows move up with them.
function removeRow(draft, index) {
  if (index >= draft.rows.length || draft.rows.length < 2) return;
  draft.rows.splice(index, 1);
  draft.typed = new Map([...draft.typed].flatMap(([key, name]) => {
    const [row, agent] = key.split(":").map(Number);
    return row === index ? [] : [[slotKey(row > index ? row - 1 : row, agent), name]];
  }));
}

// The agents a start sends: the rows' agents under the names in the dialog.
function draftAgents(draft) {
  return deriveNames(draft.rows, () => false).map((agent, index) => {
    const model = agent.model?.trim();
    return {
      ...agent, name: (draft.names[index] ?? agent.name).trim(), role: agent.role.trim(), model: model || null,
      orchestrator: startsTeam(draft.mode) && agent.orchestrator,
    };
  });
}

const draftSummary = (draft) => startSummary(draftAgents(draft));

function nameError(draft, index) {
  const name = draft.names[index]?.trim();
  return name !== undefined && isReservedName(name) ? reservedNameError(name) : "";
}

// Whether an outcome's agent runs: it started cleanly, or it is in the team or on the board, on
// the pane the start reported. A participant of the same name on another pane is not it.
function outcomeStarted(draft, outcome, board) {
  const { name } = outcome.spec;
  return outcome.error == null || draft.members.includes(name) || (outcome.pane != null &&
    Boolean(board?.participants.some((member) => member.name === name && member.pane === outcome.pane)));
}

const failedAgents = (draft, board) =>
  draft.outcomes.filter((outcome) => !outcomeStarted(draft, outcome, board)).map(({ spec }) => spec);

// Takes in a start's outcomes: a retry replaces the outcomes of the agents it retried.
function recordStart(draft, { team, outcomes, notes }) {
  if (team) draft.members = [...team.members];
  for (const outcome of outcomes) {
    const known = draft.outcomes.findIndex(({ spec }) => spec.name === outcome.spec.name);
    if (known >= 0) draft.outcomes[known] = outcome;
    else draft.outcomes.push(outcome);
  }
  draft.notes = notes;
  draft.error = "";
}

// Sets a row's field from its wire value. Returns whether the rows changed.
function setRow(draft, index, field, value) {
  const target = draft.rows[index];
  if (!target) return false;
  switch (field) {
    case "role": target.role = value; break;
    case "model": target.model = value || null; break;
    case "client":
      if (!CLIENTS.includes(value)) return false;
      if (target.client !== value) target.model = null;
      target.client = value;
      break;
    case "count": {
      const count = Number(value);
      if (!Number.isInteger(count) || count < 1 || count > MAX_ROW_COUNT) return false;
      target.count = count;
      break;
    }
    case "place":
      if (!PLACES.some(([id]) => id === value)) return false;
      target.place = value;
      break;
    case "permissions":
      if (!PERMISSIONS.some(([id]) => id === value)) return false;
      target.permissions = value;
      break;
    case "lead": {
      // One row leads, and the lead is a single agent.
      for (const other of draft.rows) other.orchestrator = false;
      target.orchestrator = value === "true";
      if (target.orchestrator) target.count = 1;
      break;
    }
    default: return false;
  }
  if (target.orchestrator) target.count = 1;
  return true;
}

// The shape the dialog's rows would save as.
function asShape(draft, name) {
  return {
    name: name.trim(),
    rows: draft.rows.map((row) => ({ ...row, role: row.role.trim(), model: row.model?.trim() || null })),
  };
}

// --- What the daemon refuses, checked before sending (agent_team::validate_rows and
// validate_agents) ---

const MAX_ROLE_CHARS = 32;
const MAX_MODEL_CHARS = 64;
const MAX_NAME_CHARS = 64;
const MODEL_RULE = "A model name may only use letters, digits and . _ - : / @ + [ ], and cannot start with a dash.";
const chars = (text) => [...text].length;

function checkRole(role) {
  if (!role || chars(role) > MAX_ROLE_CHARS) return `A role needs 1 to ${MAX_ROLE_CHARS} characters.`;
  if (!/^[A-Za-z0-9 ._-]*$/.test(role) || role.startsWith(" ") || role.endsWith(" ")) {
    return `The role "${role}" may only use letters, digits, spaces, dots, dashes and underscores.`;
  }
  return null;
}

function checkModel(model) {
  if (model == null) return null;
  if (chars(model) > MAX_MODEL_CHARS) return `A model name has at most ${MAX_MODEL_CHARS} characters.`;
  if (!/^[A-Za-z0-9._\-:/@+[\]]*$/.test(model) || model.startsWith("-")) return MODEL_RULE;
  return null;
}

function shapeNameError(name) {
  if (!name) return "Give the shape a name.";
  return chars(name) > MAX_NAME_CHARS ? `A shape name has at most ${MAX_NAME_CHARS} characters.` : null;
}

// The rows of a shape against the limits the daemon enforces; null when it takes them.
function validateRows(rows) {
  if (!rows.length) return "Add at least one role.";
  let leads = 0;
  for (const row of rows) {
    const refused = checkRole(row.role) ?? checkModel(row.model ?? null);
    if (refused) return refused;
    if (row.count < 1 || row.count > MAX_ROW_COUNT) return `The role "${row.role}" needs 1 to ${MAX_ROW_COUNT} agents.`;
    if (row.orchestrator) {
      leads += 1;
      if (row.count !== 1) return "The lead role is a single agent.";
    }
  }
  return leads > 1 ? "Only one role can be the lead." : null;
}

const validName = (name) => chars(name) >= 1 && chars(name) <= MAX_NAME_CHARS && /^[A-Za-z0-9._-]+$/.test(name);
// Whether `team/<name>` is a branch name git accepts.
const validBranch = (name) => !/^[.-]/.test(name) && !name.endsWith(".") && !name.endsWith(".lock") &&
  !name.includes("..") && !name.includes("/.") && !name.includes(".lock/");

// The agents a start would create; null when the daemon takes them.
function validateAgents(agents, extraAgents, goal) {
  if (!agents.length) return "Add at least one agent.";
  if (extraAgents > MAX_EXTRA_AGENTS) return `A team may request at most ${MAX_EXTRA_AGENTS} extra agents.`;
  let leads = 0;
  for (const [index, agent] of agents.entries()) {
    if (!validName(agent.name)) {
      return `The name "${agent.name}" needs 1 to ${MAX_NAME_CHARS} letters, digits, dots, dashes or underscores.`;
    }
    if (isReservedName(agent.name)) return reservedNameError(agent.name);
    if (agent.place === "worktree" && !validBranch(agent.name)) {
      return `The name "${agent.name}" cannot be used as a worktree branch.`;
    }
    if (agents.slice(0, index).some((other) => other.name === agent.name)) return `The name "${agent.name}" is used twice.`;
    const refused = checkRole(agent.role) ?? checkModel(agent.model ?? null);
    if (refused) return refused;
    if (agent.orchestrator) leads += 1;
  }
  if (leads > 1) return "Only one agent can be the lead.";
  if (goal != null && goal.trim() && !leads) return "A goal needs a lead. Mark one role as the lead.";
  return null;
}

export {
  ADD_AGENTS_TO_THE_TEAM, ADD_AN_AGENT, BUILTIN_SHAPES, CLIENTS, DEFAULT_EXTRA_AGENTS, DEFAULT_ROLE, FIRST_SHAPE,
  MAX_EXTRA_AGENTS, MAX_ROW_COUNT, MODEL_SUGGESTIONS, MODES, NEW_GOAL, PERMISSIONS, PLACES,
  RESERVED_NAMES, STOP_TEAM, asShape, clientLabel, closesAgentTerminal, deleteShapeConfirm, deriveNames,
  closeRowsHidden, dialogLabels, draftAgents, draftSummary, failedAgents, goalNotSent, ignoredFilesDeleted, isClean, isReservedName,
  modeTitle, nameError, nameTyped, newDraft, outcomeLine, outcomeStarted, recordStart, refreshNames,
  removeCleanWorktrees, removeRow, removeWorktreeTitle, requestLabels, requestTitle, reservedNameError, resetRows, reviewedWorktree,
  setRow, shapeNameError, startSummary, startsTeam, stopConfirmation, uncommittedLost, unmergedBranch, validateAgents, validateRows,
  worktreeDetail, worktreeKept, worktreeLabels, worktreePath, worktreesHeading,
};
