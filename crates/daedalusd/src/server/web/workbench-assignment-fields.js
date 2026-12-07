import { button, element, labeledInput } from "./workbench-ui.js";

function assignmentFieldValue(input, saved = "", edited = (value) => value) {
  input.value = saved;
  let changed = false;
  input.addEventListener("input", () => { changed = true; });
  // HTML form controls can normalize line breaks when displaying a saved value.
  return {
    read: () => changed ? edited(input.value) : saved,
    set: (value) => {
      input.value = value;
      changed = true;
    },
  };
}

function presetEditorField(parent, label, id, input) {
  const field = element("div");
  field.className = "assignment-field";
  parent.append(field);
  return labeledInput(field, label, id, input);
}

function assignmentArguments(parent, id, label, values = [], { onChange, compact = false } = {}) {
  const list = element("div");
  list.className = "assignment-arguments";
  const rows = [];
  let sequence = 0;
  const add = button("Add argument", () => {
    append("").focus();
    updateLabels();
    onChange?.();
  }, undefined, "add");
  function updateLabels() {
    rows.forEach((row, index) => {
      row.label.textContent = label() + (index + 1);
      row.remove.setAttribute("aria-label", "Remove " + row.label.textContent.toLowerCase());
      if (compact) row.remove.title = row.remove.getAttribute("aria-label");
    });
  }
  function append(value) {
    const row = element("div");
    row.className = "assignment-argument";
    const input = element("textarea");
    input.rows = 1;
    const { read } = assignmentFieldValue(input, value);
    if (onChange) input.addEventListener("input", onChange);
    const field = compact ? presetEditorField : labeledInput;
    const [rowLabel] = field(row, "", id + "-argument-" + ++sequence, input);
    const remove = button(compact ? "" : "Remove", () => {
      const index = rows.findIndex((entry) => entry.input === input);
      rows.splice(index, 1);
      row.remove();
      (rows[index]?.input ?? rows.at(-1)?.input ?? add).focus();
      updateLabels();
      onChange?.();
    }, undefined, "close");
    if (compact) remove.classList.add("dialog-icon-only");
    row.append(remove);
    list.append(row);
    rows.push({ input, label: rowLabel, remove, read });
    return input;
  }
  values.forEach(append);
  updateLabels();
  parent.append(list, add);
  return { updateLabels, read: () => rows.map(({ read }) => read()) };
}

export { assignmentArguments, assignmentFieldValue, presetEditorField };
