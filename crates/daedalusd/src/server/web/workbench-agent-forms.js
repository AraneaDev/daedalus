import { fillSelect } from "./workbench-agent-picker.js";
import { requireBoard } from "./workbench-agent-model.js";
import { byId, labeledArea, labeledInput, selectOptions, valueOf } from "./workbench-ui.js";

// Required fields shared by the Agent Board operation and plan forms.
function requiredText(parent, id, label, maximum, value = "", rows = 3) {
  const input = labeledArea(parent, id, label, value, rows);
  input.required = true;
  input.maxLength = maximum;
  return input;
}
function requiredSelect(parent, id, label, options, preferred) {
  const select = selectOptions(options, preferred);
  select.required = true;
  labeledInput(parent, label, id, select);
  return select;
}
function updateRequiredOptions(id, options, placeholder) {
  const control = byId(id);
  const prior = control.value;
  const choices = [["", placeholder], ...options];
  if (prior && !options.some(([id]) => id === prior)) {
    choices.push([prior, control.selectedOptions[0].textContent.replace(/ · unavailable$/, "") + " · unavailable", true]);
  }
  fillSelect(control, choices, prior);
}
function readNonEmpty(id, message) {
  const value = valueOf(id).trim();
  requireBoard(value, message);
  return value;
}

export { readNonEmpty, requiredSelect, requiredText, updateRequiredOptions };
