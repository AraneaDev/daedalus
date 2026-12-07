import { button, byId, element, on, selectOptions, stableList, textInput } from "./workbench-ui.js";

export const widgetElementOptions = [["label", "Label"], ["status", "Status"], ["counter", "Counter"], ["progress", "Progress"], ["button", "Button"]];

export function readProgressMaximum(value) {
  const invalid = "Progress maximum must be an integer from 1 to 9223372036854775807.";
  const decimal = /^(\d*)(?:\.(\d+))?(?:e([+-]?\d+))?$/i.exec(value);
  if (!decimal) throw new Error(invalid);
  const [, whole, fraction = "", exponent = 0] = decimal;
  const digits = (whole + fraction).replace(/^0+/, "");
  const length = digits.length + Number(exponent) - fraction.length;
  if (!digits || length < 1 || length > 19 || /[1-9]/.test(digits.slice(length))) throw new Error(invalid);
  const maximum = BigInt(digits.padEnd(length, "0").slice(0, length));
  if (maximum > 9223372036854775807n) throw new Error(invalid);
  return maximum <= Number.MAX_SAFE_INTEGER ? Number(maximum) : maximum;
}

// The move up, move down and remove buttons of one element card. `reorder()` runs after a move;
// `removed(next)` runs after the card left the list, with the sibling that takes its place (or null).
function elementActionButtons(group, reorder, removed) {
  const controls = element("div");
  controls.className = "controls";
  function move(direction) {
    const other = direction < 0 ? group.previousElementSibling : group.nextElementSibling;
    if (other) {
      group.parentElement.insertBefore(direction < 0 ? group : other, direction < 0 ? other : group);
      reorder();
      const moved = direction < 0 ? up : down;
      (moved.disabled ? (direction < 0 ? down : up) : moved).focus();
    }
  }
  const up = button("Move up", () => move(-1), null, "chevron-up");
  const down = button("Move down", () => move(1), null, "chevron-down");
  const remove = button("Remove element", () => {
    const next = group.nextElementSibling ?? group.previousElementSibling;
    group.remove();
    removed(next);
  }, null, "close");
  for (const action of [up, down, remove]) {
    const label = action.textContent;
    action.title = label;
    action.setAttribute("aria-label", label);
    const full = element("span", label);
    full.className = "widget-element-action-full";
    action.replaceChildren(full);
  }
  const compactRemove = element("span", "Remove");
  compactRemove.className = "widget-element-action-compact";
  remove.append(compactRemove);
  controls.append(up, down, remove);
  return { controls, up, down };
}

// Wires the action picker of a button element to its Action ID input, fills it from `current`
// and returns the function that refills it when the widget's actions change.
function actionChooser(chooser, row, input, current) {
  const syncChoice = () => {
    const id = input.value.trim();
    chooser.value = [...chooser.options].some((option) => option.value === id) ? id : "";
  };
  const syncElementActions = (actions) => {
    chooser.replaceChildren(new Option("Select an action", ""));
    for (const action of actions) {
      if (action?.id && action.label) chooser.add(new Option(action.label, action.id));
    }
    chooser.disabled = chooser.options.length === 1;
    row.hidden = chooser.disabled;
    syncChoice();
  };
  syncElementActions(current);
  chooser.addEventListener("change", () => {
    if (!chooser.value) {
      syncChoice();
      return;
    }
    input.value = chooser.value;
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  input.addEventListener("input", syncChoice);
  return syncElementActions;
}

// The Elements page of the widget editor: element cards, their order and the selected-element stepper.
// `sources()` and `actions()` read the editor's current definition; `onChange()` runs after the element list changes.
export function createWidgetElementEditor({ sources, actions, onChange }) {
  const widgetElementSelect = byId("widget-element-select");
  const widgetElements = byId("widget-elements");
  const widgetElementPrevious = byId("previous-widget-element");
  const widgetElementNext = byId("next-widget-element");
  const widgetElementToggle = byId("toggle-widget-elements");
  let selectedWidgetElement = null;
  let showAllWidgetElements = false;

  function widgetElementField(parent, id, label, input) {
    input.id = id;
    const wrapper = element("label");
    wrapper.className = "workspace-composer-field";
    const caption = element("span", label);
    if (input.tagName === "SELECT") {
      caption.id = id + "-caption";
      input.setAttribute("aria-labelledby", caption.id);
    }
    wrapper.append(caption, input);
    parent.append(wrapper);
    return wrapper;
  }

  function addWidgetElement(entry) {
    const id = "element-" + crypto.randomUUID();
    const group = element("fieldset");
    group.id = id;
    group.className = "widget-element";
    const legend = element("legend");
    group.append(legend);
    const type = selectOptions(widgetElementOptions, entry.kind);
    widgetElementField(group, id + "-type", "Element type", type);
    const fields = element("div");
    fields.className = "widget-element-fields";
    group.append(fields);
    const { controls, up, down } = elementActionButtons(group, updateElementOrder, (next) => {
      selectedWidgetElement = next;
      updateElementOrder();
      if (next) next.focusEditor();
      else byId("add-widget-element").focus();
    });
    group.append(controls);
    group.reorder = { legend, up, down, type };
    group.focusEditor = () => (byId(id + "-field") ?? fields.querySelector("input") ?? type).focus();

    function renderFields(value) {
      fields.replaceChildren();
      group.syncElementActions = null;
      const inputs = {};
      const add = (key, label, fieldValue, fieldType = "text") => {
        const input = textInput();
        input.type = fieldType;
        input.value = fieldValue ?? "";
        if (fieldType === "number") input.min = "1";
        input.required = key !== "label";
        widgetElementField(fields, id + "-" + key, label, input);
        inputs[key] = input;
      };
      if (type.value === "label") add("text", "Label text", value.text);
      if (type.value === "button") {
        const chooser = element("select");
        const row = widgetElementField(fields, id + "-pick-action", "Action", chooser);
        add("action", "Action ID", value.action);
        group.syncElementActions = actionChooser(chooser, row, inputs.action, actions());
      }
      if (["counter", "progress"].includes(type.value)) {
        add("source", "Source ID", value.source);
        add("field", "Field", value.field);
        add("label", "Field label", value.label);
        if (type.value === "progress") add("max", "Maximum", value.max ?? 100, "number");
      }
      group.elementData = () => ({
        kind: type.value,
        ...Object.fromEntries(Object.entries(inputs).map(([key, input]) => [key, key === "max" ? readProgressMaximum(input.value) : input.value.trim() || null])),
      });
    }
    type.addEventListener("change", () => {
      const value = ["counter", "progress"].includes(type.value)
        ? Object.fromEntries(["source", "field", "label"].map((key) => [key, byId(id + "-" + key)?.value]))
        : {};
      renderFields(value);
      updateElementOrder();
    });
    renderFields(entry);
    widgetElements.append(group);
    return group;
  }
  function updateElementOrder() {
    const rows = [...widgetElements.children];
    const selected = widgetElementSelect.value;
    const options = [new Option("Choose element", "")];
    rows.forEach((row, index) => {
      const { legend, up, down, type } = row.reorder;
      legend.textContent = "Element " + (index + 1);
      up.disabled = index === 0;
      down.disabled = index === rows.length - 1;
      const kind = type.selectedOptions[0]?.textContent;
      options.push(new Option(kind ? legend.textContent + " · " + kind : legend.textContent, row.id));
    });
    widgetElementSelect.replaceChildren(...options);
    widgetElementSelect.value = rows.some((row) => row.id === selected) ? selected : "";
    byId("widget-element-navigation").hidden = rows.length < 2;
    syncWidgetElementNavigation();
    renderSelectedWidgetElement(elementActions);
    onChange();
  }
  function renderSelectedWidgetElement(actions) {
    const rows = [...widgetElements.children];
    const index = rows.indexOf(selectedWidgetElement);
    widgetElements.classList.toggle("widget-elements-compact", !showAllWidgetElements);
    for (const row of rows) {
      row.hidden = !showAllWidgetElements && row !== selectedWidgetElement;
      row.reorder.legend.classList.toggle("sr-only", !showAllWidgetElements);
    }
    byId("widget-element-stepper").hidden = rows.length < 2;
    byId("widget-element-view").hidden = index < 0;
    widgetElementToggle.hidden = rows.length < 2;
    widgetElementPrevious.disabled = index <= 0;
    widgetElementNext.disabled = index < 0 || index === rows.length - 1;
    widgetElementToggle.textContent = showAllWidgetElements ? "Show selected element" : "Show all elements";
    const kind = selectedWidgetElement?.reorder.type.selectedOptions[0]?.textContent;
    byId("widget-element-position").textContent = kind ? kind + " · " + (index + 1) + " of " + rows.length : "";
    const outline = byId("widget-element-list");
    const entries = rows.map((row) => [row.id, row.reorder.type.selectedOptions[0]?.textContent]);
    stableList(outline, JSON.stringify([entries, index]), () => entries.map(([id, label], position) => {
      const choice = button(label + " element " + (position + 1), () => actions.chooseWidgetElement(id));
      choice.dataset.focusKey = id;
      if (position === index) choice.setAttribute("aria-current", "true");
      return choice;
    }));
  }
  function selectWidgetElement(row) {
    selectedWidgetElement = row;
    renderSelectedWidgetElement(elementActions);
  }
  function chooseWidgetElement(id) {
    const row = byId(id);
    selectWidgetElement(row);
    row.focusEditor();
  }
  // What the element outline may do. It calls these; it never names the selection controller directly.
  const elementActions = { chooseWidgetElement };
  function stepWidgetElement(direction) {
    const row = direction < 0 ? selectedWidgetElement?.previousElementSibling : selectedWidgetElement?.nextElementSibling;
    if (!row) return;
    selectWidgetElement(row);
    const control = direction < 0 ? widgetElementPrevious : widgetElementNext;
    const other = direction < 0 ? widgetElementNext : widgetElementPrevious;
    if (control.disabled) other.focus();
    if (showAllWidgetElements) row.scrollIntoView({ block: "nearest" });
  }
  function syncWidgetElementNavigation() {
    byId("go-to-widget-element").disabled = !widgetElementSelect.value;
  }
  on("widget-element-select", "change", syncWidgetElementNavigation);
  on("go-to-widget-element", "click", () => {
    const row = byId(widgetElementSelect.value);
    if (!row) return;
    selectWidgetElement(row);
    row.focusEditor();
  });
  on("previous-widget-element", "click", () => stepWidgetElement(-1));
  on("next-widget-element", "click", () => stepWidgetElement(1));
  on("toggle-widget-elements", "click", () => {
    showAllWidgetElements = !showAllWidgetElements;
    renderSelectedWidgetElement(elementActions);
  });
  for (const shortcut of byId("widget-element-additions").querySelectorAll("[data-element-kind]")) {
    shortcut.addEventListener("click", () => {
      const kind = shortcut.dataset.elementKind;
      const entry = { kind };
      if (kind === "counter" || kind === "progress") {
        entry.source = sources()?.[0]?.id ?? "main";
        entry.field = "count";
      }
      if (kind === "button") {
        entry.action = actions()[0]?.id;
      }
      const row = addWidgetElement(entry);
      selectedWidgetElement = row;
      updateElementOrder();
      row.focusEditor();
    });
  }

  function load(elements) {
    widgetElements.replaceChildren();
    elements.forEach((entry) => addWidgetElement(entry));
    selectedWidgetElement = widgetElements.firstElementChild;
    showAllWidgetElements = widgetElements.children.length > 1;
    updateElementOrder();
  }
  function read() {
    return [...widgetElements.children].map((node) => node.elementData());
  }
  function syncActions() {
    const current = actions();
    for (const row of widgetElements.children) row.syncElementActions?.(current);
  }

  return { load, read, select: selectWidgetElement, syncActions };
}
