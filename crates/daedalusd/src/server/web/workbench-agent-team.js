// The Start dialog's team modes, its mode switch, Stop team and the palette's team entries:
// the browser mirror of the native `agent_board::rows::team_dialog` and
// `agent_coordination::teams`. Display text comes only from workbench-agent-team-model.js and
// workbench-agent-board-copy.js.
import { KEEP, REGION_TEAM } from "./workbench-agent-board-copy.js";
import {
  boardRegionFocus, boardStatus, currentBoardView, isCurrentBoard, openDrawer, openerFocus, refreshBoard,
  showAgentBoard,
} from "./workbench-agent-board.js";
import { beginGoalDraft, canCreateGoal, resumeGoalDraft } from "./workbench-agent-goal-draft.js";
import { closeBoardOperation } from "./workbench-agent-operations.js";
import { updateBoardPanel } from "./workbench-agent-tasks.js";
import {
  BUILTIN_SHAPES, CLIENTS, FIRST_SHAPE, MAX_EXTRA_AGENTS, MAX_ROW_COUNT, MODEL_SUGGESTIONS, MODES, PERMISSIONS, PLACES,
  asShape, clientLabel, deleteShapeConfirm, dialogLabels as labels, draftAgents, draftSummary, failedAgents,
  goalNotSent, modeTitle, nameError, nameTyped, newDraft, outcomeLine, outcomeStarted, recordStart, refreshNames,
  removeRow, resetRows, setRow, startsTeam, stopConfirmation, validateAgents, validateRows,
} from "./workbench-agent-team-model.js";
import { button, byId, element, on, storageGet, storageSet } from "./workbench-ui.js";
import { execute, session } from "./workbench.js";

// New agent terminals open at 80x24, as `daedalus-ctl agent team` does; the panes take their
// real size once shown.
const TERMINAL = { cols: 80, rows: 24 };
const LAST_SHAPE_KEY = "daedalus.board.lastTeamShape";

// What is on its way per workspace, kept apart from the board view so leaving the board and
// coming back never sends a second start: the start or retry, the agent requests it answers,
// a start's outcomes that arrived while the dialog was closed, a stop, and whether a team runs.
const flights = new Map();
function flight(workspace) {
  let entry = flights.get(workspace);
  if (!entry) flights.set(workspace, entry = { start: null, answering: new Set(), result: null, stop: false, team: null });
  return entry;
}
// Whether an agent request is being answered, from its row or a dialog.
const answeringRequest = (workspace, request) => flight(workspace).answering.has(request);
// Marks an agent request as being answered until the returned release is called, so neither
// its row nor a dialog answers it again meanwhile.
function holdRequest(workspace, request) {
  const { answering } = flight(workspace);
  answering.add(request);
  return () => answering.delete(request);
}

// The shapes the daemon offers; the built-in ones until it answers. One read or change at a time.
// Takes an answered request off the board; the attention band hands it over at start, so the
// two modules need not import each other.
let forgetRequest;
function startAgentTeam(forget) {
  forgetRequest = forget;
}

let shapes = null;
let shapesQueue = Promise.resolve();
const allShapes = () => [...(shapes?.builtin ?? BUILTIN_SHAPES), ...(shapes?.saved ?? [])];
const findShape = (name) => allShapes().find((shape) => shape.name === name);
const isSaved = (name) => Boolean(shapes?.saved.some((shape) => shape.name === name));
const teamShape = (name) => findShape(name) ?? findShape(FIRST_SHAPE) ?? allShapes()[0] ?? { name: FIRST_SHAPE, rows: [] };

const runningTeam = (view) => view.state?.team ?? null;
const taken = (view) => (name) => Boolean(view.state?.participants.some((member) => member.name === name));
const growMode = (view) => runningTeam(view) ? MODES.addToTeam : MODES.team;
const dialogOf = (view) => view && isCurrentBoard(view) ? view.startDialog ?? null : null;
const currentView = (workspace) => {
  const view = currentBoardView();
  return view && isCurrentBoard(view) && view.workspace === workspace ? view : null;
};

// Sends a team action; resolves with the daemon's reply or throws with the team copy.
async function teamRequest(action, fields) {
  let value;
  try {
    value = await execute(action, fields, { replayUnconfirmed: false });
  } catch (error) {
    if (error.unconfirmed) throw new Error(labels.timed_out);
    if (error.code) throw error;
    throw new Error(labels.not_sent);
  }
  if (!value || !Object.hasOwn(value, "AgentTeam")) throw new Error(labels.unexpected_reply);
  return value.AgentTeam;
}

// --- The mode switch ---

// The segmented switch at the top of the Start dialog: New goal, Start a team (Add agents to
// the team while one runs) and Add an agent. It sits in the New goal draft or the team dialog.
const modeSwitch = element("div");
modeSwitch.id = "board-start-modes";
modeSwitch.setAttribute("role", "radiogroup");
const modeChoices = [MODES.newGoal, MODES.team, MODES.addAgent].map((mode) => {
  const radio = element("input");
  radio.type = "radio";
  radio.name = "board-start-mode";
  radio.value = mode;
  const caption = element("span");
  const choice = element("label");
  choice.append(radio, caption);
  modeSwitch.append(choice);
  radio.addEventListener("change", () => {
    const view = currentBoardView();
    if (radio.checked && dialogOf(view)) switchMode(view, radio.value);
  });
  return { radio, caption };
});

function placeModes(view) {
  const dialog = dialogOf(view);
  const goalDraft = view?.operation?.action === "agent.plan.apply" && view.operation.goalDraft;
  const hadFocus = modeSwitch.contains(document.activeElement);
  if (!dialog || (dialog.mode === MODES.newGoal && !goalDraft)) {
    modeSwitch.remove();
    return;
  }
  const inGoal = dialog.mode === MODES.newGoal;
  const before = inGoal ? byId("board-operation-form") : byId("board-start-fields");
  if (modeSwitch.nextElementSibling !== before) before.before(modeSwitch);
  modeSwitch.setAttribute("aria-labelledby", inGoal ? "board-operation-heading" : "board-start-title");
  const grow = growMode(view);
  modeChoices[1].radio.value = grow;
  for (const { radio, caption } of modeChoices) {
    caption.textContent = modeTitle(radio.value);
    radio.checked = radio.value === dialog.mode;
  }
  if (hadFocus && !modeSwitch.contains(document.activeElement)) focusMode();
}

function focusMode() {
  modeChoices.find(({ radio }) => radio.checked)?.radio.focus({ preventScroll: true });
}

// --- Opening, switching and closing ---

// Opens the Start dialog in `mode`, in place of any other drawer. A team mode opens on the last
// shape started in this browser, or "Lead + 2 builders" the first time.
function openStartDialog(view, mode, opener = document.activeElement) {
  if (!view || !isCurrentBoard(view)) return;
  if (view.startDialog) {
    switchMode(view, mode);
    return;
  }
  if (mode === MODES.newGoal) {
    if (!canCreateGoal(view)) return;
    view.startDialog = { mode, draft: null, goalDraft: null, opener };
    beginGoalDraft(view, opener);
    if (!view.operation?.goalDraft) view.startDialog = null;
    placeModes(view);
    return;
  }
  openDrawer(view, "start");
  closeBoardOperation(view, false);
  view.startDialog = { mode, draft: teamDraft(view, mode), goalDraft: null, opener };
  readShapes(view);
  renderStartDialog(view);
  focusMode();
}

// Change… on an agent request: Add agents to the team, its row filled in with what the lead
// asked for, answering that request. Nothing opens for a request being answered.
function openFromRequest(view, request, opener = document.activeElement) {
  if (!view || !isCurrentBoard(view)) return;
  const asked = view.state?.agent_requests?.find(({ id }) => id === request);
  if (!asked || answeringRequest(view.workspace, request)) return;
  closeStartDialog(view, false);
  openStartDialog(view, MODES.addToTeam, opener);
  const draft = dialogOf(view)?.draft;
  const row = draft?.rows[0];
  if (!row) return;
  row.role = asked.role;
  row.client = asked.client;
  row.model = asked.model ?? null;
  draft.request = request;
  refreshNames(draft, taken(view));
  rebuild(view);
}

function teamDraft(view, mode) {
  const draft = newDraft(mode, teamShape(storageGet(localStorage, LAST_SHAPE_KEY) ?? FIRST_SHAPE), taken(view));
  // A start that answered while the dialog was closed shows what it did.
  const waiting = flight(view.workspace);
  if (waiting.result) {
    recordStart(draft, waiting.result);
    waiting.result = null;
  }
  return draft;
}

// Switches the dialog's mode. The New goal draft and the team draft are kept apart, so
// switching back finds each as it was left.
function switchMode(view, mode) {
  const dialog = dialogOf(view);
  if (!dialog || dialog.mode === mode) return;
  if (dialog.mode === MODES.newGoal) {
    dialog.goalDraft = view.operation?.goalDraft ?? null;
    dialog.switching = true;
    closeBoardOperation(view, false);
    dialog.switching = false;
  }
  if (mode === MODES.newGoal) {
    // Where to go back to when no goal can start here.
    const was = dialog.mode;
    dialog.mode = mode;
    const stashed = dialog.goalDraft;
    dialog.goalDraft = null;
    if (stashed) resumeGoalDraft(view, stashed);
    else if (canCreateGoal(view)) beginGoalDraft(view, dialog.opener);
    if (!view.operation?.goalDraft) {
      dialog.mode = was;
      dialog.draft ??= teamDraft(view, was);
    }
  } else if (dialog.draft) {
    const { draft } = dialog;
    const kindChanged = startsTeam(draft.rowsMode) !== startsTeam(mode);
    const modeChanged = draft.mode !== mode;
    draft.mode = mode;
    // A team starts from a shape, an added agent from one row; a new mode starts afresh.
    if (kindChanged) resetRows(draft, teamShape(draft.shape), taken(view));
    else if (modeChanged) clearOutcomes(draft);
    dialog.mode = mode;
  } else {
    dialog.draft = teamDraft(view, mode);
    dialog.mode = mode;
    readShapes(view);
  }
  if (dialog.mode !== MODES.newGoal) {
    openDrawer(view, "start");
    renderStartDialog(view);
  }
  placeModes(view);
  focusMode();
}

function clearOutcomes(draft) {
  draft.outcomes = [];
  draft.members = [];
  draft.notes = [];
  draft.error = "";
  draft.confirmDelete = null;
}

// Closes the dialog and returns focus to what opened it, or to "More actions" when that
// opener waits in the closed menu.
function closeStartDialog(view, focus = true) {
  const dialog = dialogOf(view);
  if (!dialog) return false;
  view.startDialog = null;
  if (view.operation?.goalDraft) closeBoardOperation(view, false);
  placeModes(view);
  updateBoardPanel();
  if (focus) (openerFocus(dialog.opener) ?? boardRegionFocus()).focus({ preventScroll: true });
  return true;
}

// The goal draft closed on its own (Back, or its goal was created): so did the dialog. A
// dispatch or another editor takes the drawer from the team dialog.
document.addEventListener("workbench:board-operation", () => {
  const view = currentBoardView();
  // A goal draft is always the Start dialog's New goal mode, however it was opened (the goal
  // draft's way back from adding a terminal, say): it gets the mode switch too.
  if (view && isCurrentBoard(view) && !view.startDialog && view.operation?.goalDraft) {
    view.startDialog = { mode: MODES.newGoal, draft: null, goalDraft: null, opener: view.operation.origin ?? null };
    placeModes(view);
    return;
  }
  const dialog = dialogOf(view);
  if (!dialog || dialog.switching) return;
  if (dialog.mode === MODES.newGoal && !view.operation?.goalDraft) view.startDialog = null;
  else if (dialog.mode !== MODES.newGoal && view.operation && !view.operation.goalDraft) view.startDialog = null;
  placeModes(view);
});

// --- The team dialog ---

function field(caption, control, focusKey) {
  const wrapper = element("div");
  wrapper.className = "board-start-field";
  control.dataset.focusKey = focusKey;
  control.id = "board-start-" + focusKey;
  const label = element("label", caption);
  label.htmlFor = control.id;
  wrapper.append(label, control);
  return wrapper;
}

function select(options, value, change) {
  const control = element("select");
  for (const [key, text] of options) control.add(new Option(text, key));
  control.value = value;
  control.addEventListener("change", () => change(control.value));
  return control;
}

function textField(value, maxLength, input) {
  const control = element("input");
  control.type = "text";
  control.value = value;
  control.maxLength = maxLength;
  control.autocomplete = "off";
  control.addEventListener("input", () => input(control.value));
  return control;
}

// Renders the dialog again and puts focus back on the control it was on, or on `focusKey`.
function rebuild(view, focusKey = null) {
  const fields = byId("board-start-fields");
  const active = document.activeElement;
  const key = focusKey ?? (byId("board-start-dialog").contains(active) ? active.dataset.focusKey : null);
  // A text field drawn again keeps its caret and selection.
  const caret = !focusKey && active?.selectionStart != null
    ? [active.selectionStart, active.selectionEnd, active.selectionDirection] : null;
  renderStartDialog(view);
  const target = key && byId("board-start-dialog").querySelector(`[data-focus-key="${CSS.escape(key)}"]`);
  if (target) {
    target.focus({ preventScroll: true });
    if (caret && target.setSelectionRange && target.value != null) target.setSelectionRange(...caret);
  }
  else if (key && fields.contains(active) && !active.isConnected) byId("board-start-title").focus();
}

// An edit answers the last refusal.
function edited(draft) {
  draft.error = "";
  const error = byId("board-start-error");
  if (error) error.hidden = true;
}

function updateSummary(draft) {
  byId("board-start-summary").textContent = draft.outcomes.length ? "" : draftSummary(draft);
}

function updateNames(draft) {
  const inputs = byId("board-start-fields").querySelectorAll("input[data-name-index]");
  for (const input of inputs) {
    const index = Number(input.dataset.nameIndex);
    if (input !== document.activeElement && input.value !== draft.names[index]) input.value = draft.names[index] ?? "";
  }
}

function nameFields(view, draft, index, first) {
  const nodes = [];
  for (let slot = first; slot < first + draft.rows[index].count && slot < draft.names.length; slot++) {
    const error = element("p");
    error.id = "board-start-name-error-" + slot;
    error.className = "board-start-error";
    error.setAttribute("role", "status");
    error.toggleAttribute("data-error", true);
    const showError = () => {
      error.textContent = nameError(draft, slot);
      error.hidden = !error.textContent;
      input.setAttribute("aria-invalid", String(!error.hidden));
    };
    const input = textField(draft.names[slot], 64, (value) => {
      edited(draft);
      draft.names[slot] = value;
      nameTyped(draft, slot);
      showError();
    });
    input.dataset.nameIndex = slot;
    input.setAttribute("aria-describedby", error.id);
    showError();
    nodes.push(field(labels.name, input, "name-" + slot), error);
  }
  return nodes;
}

function roleRow(view, draft, index, first) {
  const row = draft.rows[index];
  const box = element("div");
  box.className = "board-start-row";
  box.dataset.focusGroup = "row-" + index;
  const changeRow = (fieldName, value, focusKey) => {
    edited(draft);
    if (!setRow(draft, index, fieldName, value)) return;
    if (["role", "count", "lead"].includes(fieldName)) refreshNames(draft, taken(view));
    if (fieldName === "role" || fieldName === "model") {
      updateNames(draft);
      updateSummary(draft);
    } else rebuild(view, focusKey);
  };
  const line = element("div");
  line.className = "board-start-line";
  line.append(
    field(labels.role, textField(row.role, 32, (value) => changeRow("role", value)), "role-" + index),
    field(labels.count, select(Array.from({ length: MAX_ROW_COUNT }, (_, count) => [String(count + 1), String(count + 1)]),
      String(row.count), (value) => changeRow("count", value, "count-" + index)), "count-" + index),
  );
  if (draft.rows.length > 1) {
    const remove = button(labels.remove_role, () => {
      edited(draft);
      removeRow(draft, index);
      draft.picker = null;
      refreshNames(draft, taken(view));
      rebuild(view, "add-role");
    });
    remove.dataset.focusKey = "remove-" + index;
    line.append(remove);
  }
  const client = element("div");
  client.className = "board-start-line";
  const suggestionsOpen = draft.picker === "model-" + index;
  const suggestions = button(labels.model_suggestions, () => {
    draft.picker = suggestionsOpen ? null : "model-" + index;
    rebuild(view, "suggestions-" + index);
  });
  suggestions.dataset.focusKey = "suggestions-" + index;
  suggestions.setAttribute("aria-expanded", String(suggestionsOpen));
  client.append(
    field(labels.client, select(CLIENTS.map((id) => [id, clientLabel(id)]), row.client,
      (value) => changeRow("client", value, "client-" + index)), "client-" + index),
    field(labels.model, textField(row.model ?? "", 64, (value) => changeRow("model", value)), "model-" + index),
    suggestions,
  );
  const settings = element("div");
  settings.className = "board-start-line";
  settings.append(
    field(labels.where, select(PLACES, row.place, (value) => changeRow("place", value, "place-" + index)), "place-" + index),
    field(labels.permissions, select(PERMISSIONS, row.permissions,
      (value) => changeRow("permissions", value, "permissions-" + index)), "permissions-" + index),
  );
  if (startsTeam(draft.mode)) {
    const lead = element("input");
    lead.type = "checkbox";
    lead.checked = row.orchestrator;
    lead.dataset.focusKey = "lead-" + index;
    lead.addEventListener("change", () => changeRow("lead", String(lead.checked), "lead-" + index));
    const caption = element("label");
    caption.className = "checkbox";
    caption.append(lead, document.createTextNode(" " + labels.lead));
    settings.append(caption);
  }
  box.append(line, client);
  if (suggestionsOpen) {
    const list = element("div");
    list.className = "board-start-choices";
    for (const model of MODEL_SUGGESTIONS[row.client] ?? []) {
      const choice = button(model, () => {
        edited(draft);
        setRow(draft, index, "model", model);
        draft.picker = null;
        rebuild(view, "suggestions-" + index);
      });
      choice.setAttribute("aria-pressed", String(row.model === model));
      list.append(choice);
    }
    box.append(list);
  }
  box.append(settings, ...nameFields(view, draft, index, first));
  return box;
}

function shapeRows(view, draft) {
  const nodes = [];
  const options = allShapes().map(({ name }) => [name, name]);
  // A shape deleted from under the dialog leaves its rows unnamed.
  if (!findShape(draft.shape)) options.unshift(["", ""]);
  nodes.push(field(labels.shape, select(options, draft.shape, (name) => {
    edited(draft);
    draft.shape = name;
    resetRows(draft, teamShape(name), taken(view));
    rebuild(view, "shape");
  }), "shape"));
  return nodes;
}

function teamRows(view, draft) {
  const nodes = [];
  const goal = textField(draft.goal, 4096, (value) => {
    edited(draft);
    draft.goal = value;
  });
  nodes.push(field(labels.goal, goal, "goal"));
  nodes.push(field(labels.extra_agents, select(
    Array.from({ length: MAX_EXTRA_AGENTS + 1 }, (_, count) => [String(count), String(count)]),
    String(draft.extraAgents), (value) => {
      edited(draft);
      draft.extraAgents = Number(value);
    }), "extra"));
  const save = element("div");
  save.className = "board-start-line";
  const shapeName = textField(draft.shapeName, 64, (value) => { draft.shapeName = value; });
  // Enter here saves the shape; nothing in the dialog opens terminals but Start.
  shapeName.addEventListener("keydown", (event) => {
    if (event.key !== "Enter" || event.isComposing) return;
    event.preventDefault();
    saveShape(view);
  });
  const saveButton = button(labels.save_as_shape, () => saveShape(view));
  saveButton.dataset.focusKey = "save-shape";
  save.append(field(labels.shape_name, shapeName, "shape-name"), saveButton);
  const confirming = draft.confirmDelete === draft.shape && isSaved(draft.shape) ? draft.shape : null;
  if (!confirming && isSaved(draft.shape)) {
    const remove = button(labels.delete_shape, () => {
      draft.confirmDelete = draft.shape;
      rebuild(view, "keep-shape");
    });
    remove.classList.add("danger");
    remove.dataset.focusKey = "delete-shape";
    save.append(remove);
  }
  nodes.push(save);
  // Deleting a shape takes a second step: Keep, or Delete with its name.
  if (confirming) {
    const confirm = element("div");
    confirm.className = "controls board-start-confirm";
    const keep = button(KEEP, () => keepShape(view));
    keep.dataset.focusKey = "keep-shape";
    const remove = button(deleteShapeConfirm(confirming), () => deleteShape(view, confirming));
    remove.classList.add("danger");
    remove.dataset.focusKey = "confirm-delete";
    confirm.append(keep, remove);
    nodes.push(confirm);
  }
  return nodes;
}

function keepShape(view) {
  const draft = dialogOf(view)?.draft;
  if (!draft?.confirmDelete) return false;
  draft.confirmDelete = null;
  rebuild(view, "delete-shape");
  return true;
}

function renderStartDialog(view) {
  const dialog = dialogOf(view);
  if (!dialog || dialog.mode === MODES.newGoal) {
    updateBoardPanel();
    return;
  }
  const { draft } = dialog;
  byId("board-start-title").textContent = modeTitle(dialog.mode);
  byId("board-start-close").textContent = labels.close;
  const nodes = [];
  const error = element("p", draft.error);
  error.id = "board-start-error";
  error.className = "board-start-error";
  error.setAttribute("role", "status");
  error.toggleAttribute("data-error", true);
  error.hidden = !draft.error;
  nodes.push(error);
  if (startsTeam(draft.mode)) nodes.push(...shapeRows(view, draft));
  let first = 0;
  draft.rows.forEach((row, index) => {
    nodes.push(roleRow(view, draft, index, first));
    first += row.count;
  });
  const addRole = button(labels.add_role, () => {
    edited(draft);
    const row = structuredClone(draft.rows.at(-1) ?? BUILTIN_SHAPES[0].rows[0]);
    row.orchestrator = false;
    draft.rows.push(row);
    draft.picker = null;
    refreshNames(draft, taken(view));
    rebuild(view, "role-" + (draft.rows.length - 1));
  }, null, "add");
  addRole.dataset.focusKey = "add-role";
  nodes.push(addRole);
  if (startsTeam(draft.mode)) nodes.push(...teamRows(view, draft));
  if (draft.outcomes.length) {
    const outcomes = element("ul");
    outcomes.id = "board-start-outcomes";
    for (const outcome of draft.outcomes) {
      const started = outcomeStarted(draft, outcome, view.state);
      const line = element("li", outcomeLine(outcome, started));
      line.toggleAttribute("data-error", !started);
      outcomes.append(line);
    }
    nodes.push(outcomes);
  }
  for (const note of draft.notes) {
    const line = element("p", note);
    line.className = "board-start-error";
    line.toggleAttribute("data-error", true);
    nodes.push(line);
  }
  byId("board-start-fields").replaceChildren(...nodes);
  // What this drawing showed from the board: a board read changes the dialog only when this does.
  dialog.boardSignature = boardSignature(view, dialog);
  renderFooter(view, draft);
  updateBoardPanel();
  placeModes(view);
}

// The footer: what Start does, then Start; after a start, Retry failed while any failed.
function renderFooter(view, draft) {
  const submit = byId("board-start-submit");
  const failed = draft.outcomes.length ? failedAgents(draft, view.state) : [];
  const footer = byId("board-start-footer");
  footer.hidden = Boolean(draft.outcomes.length) && !failed.length;
  updateSummary(draft);
  submit.hidden = footer.hidden;
  const label = draft.outcomes.length ? labels.retry_failed : labels.start;
  if (submit.textContent !== label) submit.textContent = label;
  submit.dataset.agentAction = draft.request ? "agent.request.start" : draft.outcomes.length || !startsTeam(draft.mode)
    ? "agent.start" : "team.start";
  // One start at a time: a start on its way shows here as unavailable.
  const busy = Boolean(flight(view.workspace).start);
  if (busy) submit.setAttribute("aria-disabled", "true");
  else submit.removeAttribute("aria-disabled");
  if (submit.hidden && document.activeElement === submit) byId("board-start-title").focus({ preventScroll: true });
}

on("board-start-close", "click", () => closeStartDialog(currentBoardView()));
on("board-start-submit", "click", () => {
  const view = currentBoardView();
  const draft = dialogOf(view)?.draft;
  if (!draft) return;
  if (draft.outcomes.length) retryFailed(view);
  else submitStart(view);
});

// --- Starting agents ---

// Whether an agent request still waits on the board. Needs you shares it.
const requestWaits = (view, request) => Boolean(view.state?.agent_requests?.some(({ id }) => id === request));

// Starts what the dialog shows: a team, or agents for the board or the running team.
function submitStart(view) {
  const dialog = dialogOf(view);
  const draft = dialog?.draft;
  if (!draft || dialog.mode === MODES.newGoal) return;
  const waiting = flight(view.workspace);
  if (waiting.start || draft.outcomes.length) return;
  // A request answered, or being answered, from its row is not answered again.
  if (draft.request && (waiting.answering.has(draft.request) || !requestWaits(view, draft.request))) return;
  // A refused name already says why beside its field; focus goes there.
  const refused = draft.names.findIndex((_, index) => nameError(draft, index));
  if (refused >= 0) {
    byId("board-start-fields").querySelector(`[data-focus-key="name-${refused}"]`)?.focus();
    return;
  }
  const agents = draftAgents(draft);
  const goal = startsTeam(draft.mode) && draft.goal.trim() ? draft.goal.trim() : null;
  // What the daemon would refuse is refused here, with its words, before anything is sent.
  const rule = validateAgents(agents, draft.extraAgents, goal);
  if (rule) {
    draft.error = rule;
    rebuild(view);
    return;
  }
  const workspace_id = view.workspace;
  if (draft.request) {
    sendStart(view, "agent.request.start", { workspace_id, request: draft.request, agent: agents[0] ?? null, ...TERMINAL },
      draft.request);
  } else if (draft.mode === MODES.team) {
    sendStart(view, "team.start", {
      workspace_id, name: draft.shape || REGION_TEAM, agents, goal, extra_agents: draft.extraAgents, ...TERMINAL,
    });
  } else {
    sendStart(view, "agent.start", { workspace_id, agents, ...TERMINAL });
  }
}

// Starts again only the agents that did not start; a draft that answers a lead's request
// retries through that request.
function retryFailed(view) {
  const draft = dialogOf(view)?.draft;
  const waiting = flight(view.workspace);
  if (!draft || waiting.start) return;
  const agents = failedAgents(draft, view.state);
  if (!agents.length) return;
  if (draft.request && (waiting.answering.has(draft.request) || !requestWaits(view, draft.request))) return;
  const workspace_id = view.workspace;
  if (draft.request) {
    sendStart(view, "agent.request.start", { workspace_id, request: draft.request, agent: agents[0], ...TERMINAL },
      draft.request);
  } else {
    sendStart(view, "agent.start", { workspace_id, agents, ...TERMINAL });
  }
}

async function sendStart(view, action, fields, request = null) {
  const workspace = view.workspace;
  const waiting = flight(workspace);
  waiting.start = { action };
  if (request) waiting.answering.add(request);
  renderFooter(view, view.startDialog.draft);
  let result = null;
  let failure = "";
  try {
    const reply = await teamRequest(action, fields);
    if (reply.kind !== "started") throw new Error(labels.unexpected_reply);
    const notes = [reply.goal_error != null ? goalNotSent(reply.goal_error) : null, reply.team_error ?? null]
      .filter((note) => note !== null);
    result = { team: reply.team ?? null, outcomes: reply.outcomes, notes };
  } catch (error) {
    failure = error.message;
  } finally {
    waiting.start = null;
    if (request) waiting.answering.delete(request);
  }
  const current = currentView(workspace);
  const draft = current?.startDialog?.draft ?? null;
  // A request the dialog answered without a failure leaves the board at once, as from its row.
  if (result && request && current && !result.outcomes.some((outcome) => outcome.error != null)) {
    forgetRequest(current, request);
  }
  if (result) {
    // The dialog's shape when it shows; otherwise the team's own.
    const shape = draft ? startsTeam(draft.mode) ? draft.shape : "" : result.team?.name ?? "";
    if (draft) recordStart(draft, result);
    else waiting.result = result;
    if (shape) storageSet(localStorage, LAST_SHAPE_KEY, shape);
  } else if (draft) {
    draft.error = failure;
  } else if (current) {
    boardStatus(failure, true);
  }
  if (current) {
    if (current.startDialog?.mode && current.startDialog.mode !== MODES.newGoal) rebuild(current);
    // A start that failed or timed out may still have opened terminals: the board reads itself again, quietly.
    void refreshBoard(current);
  }
}

// --- Shapes ---

function queueShapes(view, action, fields) {
  const workspace = view.workspace;
  shapesQueue = shapesQueue.then(async () => {
    try {
      const reply = await teamRequest(action, fields);
      if (reply.kind !== "shapes") throw new Error(labels.unexpected_reply);
      shapes = { builtin: reply.builtin, saved: reply.saved };
      const current = currentView(workspace);
      const draft = current?.startDialog?.draft;
      if (draft) {
        // A shape just saved becomes the one shown; a shape just deleted no longer names the rows.
        const saved = draft.shapeName.trim();
        if (action === "team.shape.save" && saved && isSaved(saved)) {
          draft.shape = saved;
          draft.shapeName = "";
        }
        if (!findShape(draft.shape)) draft.shape = "";
        if (current.startDialog.mode !== MODES.newGoal) rebuild(current);
      }
    } catch (error) {
      const draft = currentView(workspace)?.startDialog?.draft;
      if (draft) {
        draft.error = error.message;
        if (currentView(workspace).startDialog.mode !== MODES.newGoal) rebuild(currentView(workspace));
      }
    }
  });
}

function readShapes(view) {
  queueShapes(view, "team.shapes", {});
}

function saveShape(view) {
  const draft = dialogOf(view)?.draft;
  if (!draft) return;
  const name = draft.shapeName.trim();
  if (!name) {
    byId("board-start-fields").querySelector('[data-focus-key="shape-name"]')?.focus();
    return;
  }
  const shape = asShape(draft, name);
  // The daemon would refuse these rows: say why here instead of sending them.
  const refused = validateRows(shape.rows);
  if (refused) {
    draft.error = refused;
    rebuild(view);
    return;
  }
  queueShapes(view, "team.shape.save", { shape });
}

function deleteShape(view, name) {
  const draft = dialogOf(view)?.draft;
  if (!draft || draft.confirmDelete !== name) return;
  draft.confirmDelete = null;
  rebuild(view, "shape");
  queueShapes(view, "team.shape.delete", { name });
}

// --- Header actions and Stop team ---

const startButton = byId("board-start-team");
const addButton = byId("board-add-agent");
const stopButton = byId("board-stop-team");
const stopPopover = byId("board-stop-popover");
addButton.textContent = labels.add_an_agent;
stopButton.textContent = labels.stop_team;
byId("board-stop-title").textContent = labels.stop_team_title;
byId("board-stop-cancel").textContent = labels.cancel;
byId("board-stop-confirm").textContent = labels.stop_team;

// The header's team actions follow the board's team: Start a team and Add an agent, or Add
// agents to the team and Stop team while one runs.
// What the team dialog shows from the board: its mode, whether its team choice grows a running
// team, and which outcomes count as started.
function boardSignature(view, dialog) {
  return JSON.stringify([dialog.mode, growMode(view),
    dialog.draft?.outcomes.map((outcome) => outcomeStarted(dialog.draft, outcome, view.state)) ?? []]);
}

// The team choice follows the board: Start a team becomes Add agents to the team once a team
// runs, and back when it stops, so the checked choice and the dialog's mode stay in step. What
// the dialog already started stays shown; an untouched draft takes the rows its new mode starts from.
function followTeam(view, dialog) {
  const grow = growMode(view);
  const choice = [MODES.team, MODES.addToTeam];
  if (dialog.draft && choice.includes(dialog.draft.mode) && dialog.draft.mode !== grow) {
    const { draft } = dialog;
    if (!draft.outcomes.length && startsTeam(draft.rowsMode) !== startsTeam(grow)) {
      resetRows(draft, teamShape(draft.shape), taken(view));
    }
    draft.mode = grow;
  }
  if (choice.includes(dialog.mode) && dialog.mode !== grow) dialog.mode = grow;
}

function renderTeamHeader(view) {
  if (!isCurrentBoard(view)) return;
  const read = Boolean(view.state);
  const team = runningTeam(view);
  if (read) flight(view.workspace).team = Boolean(team);
  const startLabel = team ? labels.add_agents_to_the_team : labels.start_a_team;
  if (startButton.textContent !== startLabel) startButton.textContent = startLabel;
  startButton.dataset.agentAction = team ? "agent.start" : "team.start";
  for (const [control, shown] of [[startButton, read], [addButton, read && !team], [stopButton, read && Boolean(team)]]) {
    const hadFocus = document.activeElement === control;
    if (control.hidden !== !shown) control.hidden = !shown;
    if (hadFocus && !shown) boardRegionFocus().focus({ preventScroll: true });
  }
  if (!team) closeStop(view, false);
  else if (view.stopOpen) byId("board-stop-text").textContent = stopConfirmation(team, Boolean(view.plans?.active));
  // The dialog follows the board quietly: it draws again only when what it shows from the
  // board changed (which outcomes run, and whether its team choice grows the team).
  const dialog = view.startDialog;
  if (dialog) followTeam(view, dialog);
  if (dialog && dialog.mode !== MODES.newGoal) {
    if (dialog.boardSignature !== boardSignature(view, dialog)) rebuild(view);
  } else placeModes(view);
}

function resetTeamHeader() {
  for (const control of [startButton, addButton, stopButton]) control.hidden = true;
  stopPopover.hidden = true;
  stopButton.setAttribute("aria-expanded", "false");
}

startButton.addEventListener("click", (event) => {
  const view = currentBoardView();
  if (view) openStartDialog(view, growMode(view), event.currentTarget);
});
addButton.addEventListener("click", (event) => {
  const view = currentBoardView();
  if (view) openStartDialog(view, MODES.addAgent, event.currentTarget);
});
on("board-new-goal", "click", (event) => {
  const view = currentBoardView();
  if (view && !event.currentTarget.disabled) openStartDialog(view, MODES.newGoal, event.currentTarget);
});

// Asks before stopping the team, naming its agents.
function openStop(view) {
  const team = runningTeam(view);
  if (!isCurrentBoard(view) || !team) return;
  view.stopOpen = true;
  byId("board-stop-text").textContent = stopConfirmation(team, Boolean(view.plans?.active));
  stopPopover.hidden = false;
  stopButton.setAttribute("aria-expanded", "true");
  byId("board-stop-cancel").focus();
}

function closeStop(view, focus = true) {
  if (!view?.stopOpen) return false;
  view.stopOpen = false;
  stopPopover.hidden = true;
  stopButton.setAttribute("aria-expanded", "false");
  if (focus) (openerFocus(stopButton) ?? boardRegionFocus()).focus({ preventScroll: true });
  return true;
}

stopButton.addEventListener("click", () => {
  const view = currentBoardView();
  if (view?.stopOpen) closeStop(view);
  else openStop(view);
});
on("board-stop-cancel", "click", () => closeStop(currentBoardView()));
// A press outside the confirmation cancels it; focus stays where the press put it.
document.addEventListener("pointerdown", (event) => {
  const view = currentBoardView();
  if (view?.stopOpen && !byId("board-stop-anchor").contains(event.target)) closeStop(view, false);
});
on("board-stop-confirm", "click", () => void stopTeam(currentBoardView()));
// Tab stays inside the open confirmation.
stopPopover.addEventListener("keydown", (event) => {
  if (event.key !== "Tab") return;
  const controls = [...stopPopover.querySelectorAll("button")];
  const at = controls.indexOf(document.activeElement);
  event.preventDefault();
  controls[event.shiftKey ? (at <= 0 ? controls.length - 1 : at - 1) : (at + 1) % controls.length].focus();
});

// Stops the running team, once the person confirmed it. One stop at a time.
async function stopTeam(view) {
  closeStop(view, false);
  if (!isCurrentBoard(view) || !runningTeam(view)) return;
  const workspace = view.workspace;
  const waiting = flight(workspace);
  if (waiting.stop) return;
  waiting.stop = true;
  boardRegionFocus().focus({ preventScroll: true });
  try {
    const reply = await teamRequest("team.stop", { workspace_id: workspace });
    if (reply.kind !== "stopped") throw new Error(labels.unexpected_reply);
  } catch (error) {
    const current = currentView(workspace);
    if (current) boardStatus(error.message, true);
  } finally {
    waiting.stop = false;
  }
  const current = currentView(workspace);
  if (current) void refreshBoard(current);
}

// Escape closes the innermost team layer first: Stop team's confirmation, the model
// suggestions, or Delete shape's second step. Returns whether it closed something.
function dismissTeamOverlay(view) {
  if (closeStop(view)) return true;
  const draft = dialogOf(view)?.draft;
  if (!draft || view.startDialog.mode === MODES.newGoal) return false;
  if (draft.picker) {
    const key = "suggestions-" + draft.picker.split("-")[1];
    draft.picker = null;
    rebuild(view, key);
    return true;
  }
  return keepShape(view);
}

// --- The palette ---

// The palette's team entries follow the board's last read of the active workspace: a team
// that runs, or none.
function teamCommands() {
  const workspace = session.activeWorkspace?.id;
  const connected = byId("empty-state").dataset.kind !== "unavailable";
  const team = Boolean(workspace) && flights.get(workspace)?.team === true;
  const open = (mode) => () => {
    showAgentBoard(false);
    const view = currentBoardView();
    if (view) openStartDialog(view, mode, null);
  };
  return [
    {
      label: team ? labels.add_agents_to_the_team : labels.start_a_team, run: open(team ? MODES.addToTeam : MODES.team),
      available: connected && Boolean(workspace), action: team ? "agent.start" : "team.start", icon: "add",
    },
    {
      label: labels.add_an_agent, run: open(MODES.addAgent), available: connected && Boolean(workspace) && !team,
      action: "agent.start", icon: "add",
    },
    {
      label: labels.stop_team, available: team, action: "team.stop", icon: "interrupt",
      run: async () => {
        showAgentBoard(false);
        const view = currentBoardView();
        if (!view) return;
        if (!view.state) await view.read?.catch(() => {});
        if (isCurrentBoard(view)) openStop(view);
      },
    },
  ];
}

export {
  answeringRequest, closeStartDialog, closeStop as dismissStopConfirmation, dismissTeamOverlay, holdRequest,
  openFromRequest, openStartDialog, renderTeamHeader, requestWaits, resetTeamHeader, startAgentTeam, teamCommands, teamRequest,
};
