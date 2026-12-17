import { parseWorkbenchJson } from "./workbench-json.js";
import { readProgressMaximum, widgetElementOptions } from "./workbench-widget-elements.js";

export function isWidgetJsonObject(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

export function parseWidgetDefinition(text, choices) {
  let definition;
  try { definition = parseWorkbenchJson(text); }
  catch { throw new Error("Enter valid widget definition JSON."); }
  if (!isWidgetJsonObject(definition)) throw new Error("Enter a widget definition JSON object.");
  const { display = {}, sources = [], rules = [], actions = [] } = definition;
  if (!isWidgetJsonObject(display) || (display.appearance !== undefined && !isWidgetJsonObject(display.appearance))) {
    throw new Error("Display and Appearance must be JSON objects.");
  }
  const { appearance = {}, summary = [], details = [], elements = [] } = display;
  for (const [value, keys] of [
    [definition, ["sources", "display", "rules", "actions"]],
    [display, ["icon", "style", "primary_action", "summary", "details", "elements", "appearance"]],
    [appearance, ["accent", "width", "density", "surface", "status"]],
  ]) {
    const unknown = Object.keys(value).find((key) => !keys.includes(key));
    if (unknown) throw new Error("Unrecognized definition field: " + unknown + ".");
  }
  for (const [label, items] of Object.entries({ Sources: sources, Rules: rules, Actions: actions, Summary: summary, Details: details, Elements: elements })) {
    if (!Array.isArray(items) || !items.every(isWidgetJsonObject)) throw new Error(label + " must be a JSON array of objects.");
  }
  for (const [options, value] of [["style", display.style], ["density", appearance.density],
    ["surface", appearance.surface], ["status-option", appearance.status]]) {
    if (value !== undefined && !choices[options].includes(value)) {
      throw new Error("Select a supported " + options.replace("-", " ") + " in the definition.");
    }
  }
  if ([display.icon, display.primary_action, appearance.accent].some((value) => value != null && typeof value !== "string")) {
    throw new Error("Icon, primary action, and accent must be text.");
  }
  if (appearance.width != null && (!Number.isInteger(appearance.width) || appearance.width < 110 || appearance.width > 1024)) {
    throw new Error("Preferred width must be an integer from 110 to 1024.");
  }
  const required = { label: ["text"], status: [], counter: ["source", "field"], progress: ["source", "field"], button: ["action"] };
  for (const [index, entry] of elements.entries()) {
    if (!widgetElementOptions.some(([kind]) => kind === entry.kind) ||
      required[entry.kind].some((key) => typeof entry[key] !== "string") ||
      (entry.label != null && typeof entry.label !== "string")) {
      throw new Error("Check the kind and text fields of element " + (index + 1) + ".");
    }
    if (entry.kind === "progress") readProgressMaximum(String(entry.max ?? 100));
  }
  return definition;
}
