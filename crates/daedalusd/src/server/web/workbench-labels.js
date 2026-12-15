import { byId, element, labeledInput, on, setValue, storageGet, valueOf } from "./workbench-ui.js";
import { workspaceAgent } from "./workbench-workspace-rail-model.js";

const key = "daedalus.browser.labels";
const fields = { workspace: "Workspace row", tab: "Terminal tab", pane: "Pane header", title: "Browser tab title" };
let templates = {};

function clean(value) {
  return [...String(value ?? "").replace(/[\p{Cc}\u2028-\u202e\u2066-\u2069]/gu, "")].slice(0, 256).join("").trim();
}

// Parse only the template. Substituted strings never become template syntax.
export function expandLabel(template, values) {
  if (typeof template !== "string" || [...template].length > 256) return null;
  const parts = [];
  for (const part of template.split("|")) {
    let missing = false;
    let offset = 0;
    let out = "";
    for (const match of part.matchAll(/\{([^{}]*)\}/g)) {
      const prefix = part.slice(offset, match.index);
      if (/[{}]/.test(prefix) || !Object.hasOwn(values, match[1])) return null;
      const field = clean(values[match[1]]);
      if (!field) missing = true;
      out += prefix + field;
      offset = match.index + match[0].length;
    }
    const tail = part.slice(offset);
    if (/[{}]/.test(tail)) return null;
    const text = clean(out + tail);
    if (!missing && text) parts.push(text);
  }
  return clean(parts.join(" · ")) || null;
}

function capitalize(value) {
  return value && value[0].toUpperCase() + value.slice(1);
}

export function displayLabel(surface, workspace, pane, name, status) {
  if (!workspace || !templates[surface]) return null;
  const ports = new Set((workspace.bound_ports ?? []).map(({ host_port }) => host_port)).size;
  return expandLabel(templates[surface], {
    workspace: workspace.name, name: name ?? workspace.name, branch: workspace.git_branch, root: workspace.root_dir,
    publisher: workspace.external_statuses?.at(-1)?.label, role: capitalize(pane?.role),
    cwd: pane?.cwd, preset: pane?.launch_preset,
    status: status ?? (pane ? typeof pane.status === "string" ? capitalize(pane.status) : "Exited"
      : workspaceAgent(workspace)[0] + (ports ? " · " + ports + (ports === 1 ? " port" : " ports") : "")),
  });
}

export function startLabels() {
  const form = byId("label-settings");
  for (const [field, label] of Object.entries(fields)) {
    const row = element("div");
    row.className = "settings-field";
    const input = element("input");
    input.maxLength = 256;
    labeledInput(row, label, "label-" + field, input);
    byId("label-fields").append(row);
  }
  function display(draft) {
    templates = {};
    for (const field of Object.keys(fields)) {
      const text = draft?.[field];
      templates[field] = typeof text === "string" && [...text].length <= 256 ? text : "";
      setValue("label-" + field, templates[field]);
    }
  }
  function save(draft) {
    try {
      localStorage.setItem(key, JSON.stringify(draft));
    } catch {
      byId("label-status").textContent = "Could not save labels in this browser.";
      return;
    }
    display(draft);
    document.dispatchEvent(new Event("workbench:labels"));
    byId("label-status").textContent = "Labels saved in this browser.";
  }
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    save(Object.fromEntries(Object.keys(fields).map((field) => [field, valueOf("label-" + field)])));
  });
  on("label-reset", "click", () => save({}));
  try { display(JSON.parse(storageGet(localStorage, key))); } catch { display({}); }
}
