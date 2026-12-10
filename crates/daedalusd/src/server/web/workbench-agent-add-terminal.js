// "Add an open terminal": joins an Agent terminal that is not on the board yet, with its brief
// delivered. Opened from the Team column and from the setup step.
import { ADD_AN_OPEN_TERMINAL, ADD_TO_BOARD } from "./workbench-agent-board-copy.js";
import { isCurrentBoard } from "./workbench-agent-board.js";
import { requiredSelect } from "./workbench-agent-forms.js";
import { requireBoard } from "./workbench-agent-model.js";
import { openBoardOperation } from "./workbench-agent-operations.js";
import { availableAgentPanes, registrationFields } from "./workbench-agent-participants.js";
import { eligibleAgentPanes, paneOptions, updateAgentPicker } from "./workbench-agent-picker.js";
import { byId, labeledInput, textInput, valueOf } from "./workbench-ui.js";

// The open Agent terminals not on the board, as picker options.
function terminalOptions(view, workspace) {
  const available = new Set(availableAgentPanes(view, workspace).map(({ id }) => id));
  return paneOptions(eligibleAgentPanes(workspace)).filter(([id]) => available.has(id));
}

function openAddTerminal(view, pane) {
  if (!isCurrentBoard(view) || view.operation || !view.state) return;
  const entries = terminalOptions(view);
  if (!entries.some(([id]) => id === pane)) return;
  let submitted;
  const readDraft = () => ({ name: valueOf("join-agent-name").trim(), pane: valueOf("join-agent-pane") });
  const sameDraft = ({ name, pane: chosen }) =>
    name === valueOf("join-agent-name").trim() && chosen === valueOf("join-agent-pane");
  const refreshPicker = (workspace) => {
    const confirm = byId("board-operation-submit");
    const hadFocus = document.activeElement === confirm;
    confirm.disabled = !updateAgentPicker("join-agent-pane", terminalOptions(view, workspace));
    if (hadFocus && confirm.disabled) byId("join-agent-pane").focus();
  };
  openBoardOperation(view, ADD_AN_OPEN_TERMINAL, ADD_TO_BOARD, "agent.join", (fields) => {
    const picker = requiredSelect(fields, "join-agent-pane", "Agent terminal", entries, pane);
    picker.addEventListener("change", () => refreshPicker());
    const name = textInput();
    name.required = true;
    name.maxLength = 64;
    labeledInput(fields, "Name", "join-agent-name", name);
  }, async (_, draft) => {
    requireBoard(draft.pane, "Choose an open, unbound Agent terminal.");
    const operation = view.operation;
    const values = await registrationFields(view, draft.name, draft.pane, (workspace) => {
      if (view.operation === operation) refreshPicker(workspace);
    });
    requireBoard(view.operation !== operation || sameDraft(draft), "The draft changed. Review it and submit again.");
    return values;
  }, () => submitted.name + " registered.", refreshPicker, {
    registration: true,
    capture: () => (submitted = readDraft()),
    shouldClose: () => sameDraft(submitted),
    returnFocus: () => byId("board-agent-cards").querySelector(`[data-focus-group="${CSS.escape(submitted?.name ?? "")}"] button`) ??
      byId("board-add-terminal"),
  });
}

export { openAddTerminal };
