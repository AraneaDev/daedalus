import { byId } from "./workbench-ui.js";
import { paneSessionName, session } from "./workbench.js";

function eligibleAgentPanes(workspace = session.activeWorkspace) {
  return workspace?.panes.filter(({ role, status }) => role === "agent" && typeof status === "string") ?? [];
}

function paneOptions(panes) {
  return panes.map((pane, index) => [pane.id, paneSessionName(pane) ?? (pane.launch_preset ?? "Agent") + " " + (index + 1)]);
}

function fillSelect(select, options, preferred = select.value) {
  const signature = JSON.stringify(options);
  if (select.dataset.options !== signature) {
    select.dataset.options = signature;
    select.replaceChildren(...options.map(([value, label, disabled]) => {
      const option = new Option(label, value);
      option.disabled = Boolean(disabled);
      return option;
    }));
  }
  select.value = options.some(([value]) => value === preferred) ? preferred : options[0]?.[0] ?? "";
}

function resetAgentPicker(id) {
  const control = byId(id);
  delete control.dataset.unavailableAgent;
  control.value = "";
}

function updateAgentPicker(id, options, placeholder = "Choose an Agent terminal") {
  const control = byId(id);
  const prior = control.value;
  if (prior) {
    if (options.some(([pane]) => pane === prior)) delete control.dataset.unavailableAgent;
    else control.dataset.unavailableAgent = control.selectedOptions[0]?.textContent ?? prior;
  }
  const unavailable = control.dataset.unavailableAgent;
  fillSelect(control, [["", unavailable ? unavailable + " · unavailable" : placeholder, true], ...options], prior);
  return Boolean(control.value);
}

export { eligibleAgentPanes, fillSelect, paneOptions, resetAgentPicker, updateAgentPicker };
