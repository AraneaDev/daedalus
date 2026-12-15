import { button, byId, element, on } from "./workbench-ui.js";
import { captureConnection, execute, request, roleLabels, session, swapDialog } from "./workbench.js";

const dialog = byId("automation");
const status = byId("automation-status");
const summary = byId("automation-summary");
const form = byId("automation-create");
const trigger = byId("automation-trigger");
const source = byId("automation-source");
const action = byId("automation-action");
const target = byId("automation-target");
const save = byId("automation-save");
let savedAvailable = false;
let visit;
let discovered;

function current(view) {
  return view && dialog.open && view === visit && view.generation === session.workspaceGeneration &&
    view.connection === captureConnection() && view.id === session.activeWorkspace?.id && view.id === session.workspaceId;
}

document.addEventListener("workbench:workspace", async () => {
  const connection = captureConnection();
  if (discovered === connection) return;
  try {
    const { actions } = await request("/api/v2/actions");
    if (connection === captureConnection()) {
      discovered = connection;
      savedAvailable = actions.some(({ id }) => id === "automation.saved");
      byId("open-automation").hidden = !actions.some(({ id }) => id === "automation.status");
    }
  } catch {
    // The next workspace refresh retries capability discovery.
  }
});

for (const name of ["workbench:connection", "workbench:workspace-pending", "workbench:workspace"]) {
  document.addEventListener(name, () => {
    if (visit && !current(visit)) dialog.close();
    if (name === "workbench:connection") byId("open-automation").hidden = true;
  });
}
on("automation", "close", () => {
  if (dialog.open) return;
  visit = null;
  summary.replaceChildren();
  form.reset();
});

function label(pane) {
  return (pane.assignment_id ?? roleLabels[pane.role]) + " · " + pane.id.slice(0, 8);
}

function choices(select, panes, placeholder) {
  select.replaceChildren(new Option(placeholder, ""), ...panes.map((pane) => new Option(label(pane), pane.id)));
  if (panes.length === 1) select.value = panes[0].id;
}

function configure() {
  const failed = trigger.value === "runner_failed";
  const panes = session.activeWorkspace.panes.filter((pane) => typeof pane.status === "string");
  choices(source, panes.filter((pane) => !failed || pane.role === "runner"), "Choose a terminal");
  choices(target, panes.filter((pane) => pane.role === "agent"), "Choose an Agent");
  action.options[0].disabled = !failed;
  action.value = failed ? "forward_failure" : "record";
  updateDestination();
}

function updateDestination() {
  target.disabled = action.value !== "forward_failure";
  target.parentElement.hidden = target.disabled;
  action.options[0].text = save.checked ? "Submit the failure to an Agent" : "Paste the failure into an Agent";
  const provider = session.activeWorkspace.panes.find((pane) => pane.id === target.value)?.launch_preset;
  const recognized = provider && provider !== "shell";
  target.setCustomValidity(save.checked && !target.disabled && !recognized ? "Choose a recognized Agent client." : "");
  const effect = target.disabled ? "Record the event without sending input." : save.checked
    ? "Automatically submit command, output and Git context to idle " + (recognized ? provider : "Agent") + " with empty input."
    : "Paste output without pressing Enter. Review it before submitting.";
  byId("automation-preview").textContent = (save.checked ? "Saved for this workspace. " : "Until the daemon stops. ") + effect;
}

function helpers(view, links) {
  const section = element("section");
  section.append(element("h3", "Approved helpers"));
  if (!links.length) section.append(element("p", "No approved helpers in this workspace."));
  const nested = new Set(links.map((link) => link.helper));
  const rendered = new Set();
  function tree(parent, name) {
    const list = element("ul");
    for (const link of links.filter((item) => item.parent === parent)) {
      if (rendered.has(link.helper)) continue;
      rendered.add(link.helper);
      const item = element("li");
      item.append(element("p", name + " → " + link.name + " · " + link.helper.slice(0, 8) + " · " + link.status));
      if (link.status !== "exited") {
        const keep = link.stop_with_parent;
        const change = button(keep ? "Keep running after parent exits" : "Stop with parent", () => {
          if (!current(view) || !summary.contains(change)) return;
          if (!keep && !window.confirm("Stop " + link.name + " when " + name + " exits?")) return;
          void refresh(view, "automation.lifetime", { helper: link.helper, stop_with_parent: !keep });
        }, "automation.lifetime");
        item.append(element("span", keep ? "Stops with parent " : "Independent lifetime "), change);
      }
      if (links.some((child) => child.parent === link.helper)) item.append(tree(link.helper, link.name));
      list.append(item);
    }
    return list;
  }
  for (const link of links) {
    if (!nested.has(link.parent) && !rendered.has(link.helper)) section.append(tree(link.parent, link.parent_name));
  }
  return section;
}

function render(view, state) {
  byId("automation-save-label").hidden = !state.saving_available;
  if (!state.saving_available) save.checked = false;
  updateDestination();
  const section = element("section");
  section.append(element("h3", "Rules"));
  if (!state.rules.length) section.append(element("p", "No live rules."));
  for (const rule of state.rules) {
    const when = [...trigger.options].find(({ value }) => value === rule.trigger)?.text ?? rule.trigger;
    const destination = rule.saved?.provider ? "Submit to idle " + rule.saved.provider + " with empty input · " + rule.target.slice(0, 8)
      : rule.target ? "Forward to " + rule.target.slice(0, 8) : "Record";
    const toggle = button(rule.enabled ? "Disable" : "Enable", () => {
      if (current(view) && summary.contains(toggle)) {
        void refresh(view, "automation.rule", { rule: { ...rule, enabled: !rule.enabled } });
      }
    }, "automation.rule");
    section.append(element("p", (rule.saved ? "Saved · " : "") + when + " · " + rule.source.slice(0, 8) + " → " + destination), toggle);
    const latest = state.reports.filter((report) => report.rule === rule.id).sort((a, b) => b.at_ms - a.at_ms)[0];
    if (latest) section.append(element("p", new Date(latest.at_ms).toLocaleTimeString() + " · " + latest.message));
  }
  summary.replaceChildren(section, helpers(view, state.helpers));
}

async function refresh(view, command = "automation.status", fields = {}) {
  if (!current(view) || view.busy) return;
  view.busy = true;
  form.inert = summary.inert = true;
  status.textContent = "Updating…";
  try {
    const read = command === "automation.status";
    let state = await execute(read && savedAvailable ? "automation.saved" : command, { workspace_id: view.id, ...fields });
    if (!read && savedAvailable && current(view)) state = await execute("automation.saved", { workspace_id: view.id });
    if (!current(view)) return;
    render(view, state);
    if (command === "automation.status") configure();
    status.textContent = command === "automation.status" ? "" : "Updated.";
  } catch (error) {
    if (current(view)) status.textContent = error.message;
  } finally {
    view.busy = false;
    if (current(view)) form.inert = summary.inert = false;
  }
}

on("open-automation", "click", () => {
  const workspace = session.activeWorkspace;
  if (!workspace || workspace.id !== session.workspaceId) return;
  visit = { id: workspace.id, connection: captureConnection(), generation: session.workspaceGeneration };
  byId("automation-project").textContent = workspace.name + " · " + workspace.root_dir;
  swapDialog("workspace-menu", "automation");
  configure();
  void refresh(visit);
});
trigger.addEventListener("change", configure);
action.addEventListener("change", updateDestination);
save.addEventListener("change", updateDestination);
target.addEventListener("change", updateDestination);
on("automation-refresh", "click", () => void refresh(visit));
form.addEventListener("submit", (event) => {
  event.preventDefault();
  const rule = { id: crypto.randomUUID(), source: source.value, trigger: trigger.value,
    action: action.value, target: target.disabled ? null : target.value, enabled: true };
  if (save.checked) {
    const provider = rule.target ? session.activeWorkspace.panes.find((pane) => pane.id === rule.target)?.launch_preset : null;
    rule.saved = { provider, condition: rule.target ? "idle_empty" : "always" };
    if (rule.target) rule.action = "submit_failure";
    if (!window.confirm(trigger.selectedOptions[0].text + " · " + source.selectedOptions[0].text +
        (rule.target ? " → " + target.selectedOptions[0].text : "") + "\n" + byId("automation-preview").textContent)) return;
  }
  void refresh(visit, "automation.rule", { rule });
});
