import { fillSelect } from "./workbench-agent-picker.js";
import { requireBoard } from "./workbench-agent-model.js";
import { byId, labeledArea, labeledInput, selectOptions } from "./workbench-ui.js";

// Required fields shared by the Agent Board operation and plan forms.
function requiredText(parent, id, label, maximum, value = "", rows = 3) {
  const input = labeledArea(parent, id, label, value, rows);
  input.required = true;
  // HTML maxlength silently drops pasted text and counts UTF-16 units.
  input.dataset.maxBytes = maximum;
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
function byteLimitError(label, value, maximum) {
  return new TextEncoder().encode(value).length > maximum ? label + " must be at most " + maximum + " UTF-8 bytes." : null;
}
function readNonEmpty(id, message) {
  const input = byId(id);
  const value = input.value.trim();
  requireBoard(value, message);
  const error = byteLimitError(input.labels[0].textContent, value, Number(input.dataset.maxBytes));
  requireBoard(!error, error);
  return value;
}

export { byteLimitError, readNonEmpty, requiredSelect, requiredText, updateRequiredOptions };
