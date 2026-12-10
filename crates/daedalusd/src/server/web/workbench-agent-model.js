// Pure selectors and labels over an Agent Board view and its daemon state.
const boardParticipants = (view) => view.state?.participants ?? [];
const onlineMembers = (view) => boardParticipants(view).filter(({ online }) => online);
const participantOptions = (members) => members.map(({ name }) => [name, name]);
const member = (view, name) => boardParticipants(view).find((entry) => entry.name === name);
const orchestrator = (view) => member(view, view.state?.orchestrator);
// Keyed by approval mode; an unknown mode reads as `require_approval`, the daemon's default.
const policyLabels = { require_approval: "Require approval", auto_start: "Direct dispatch" };
// The header states the policy in effect rather than naming the choice.
const policyStatusLabels = { require_approval: "Approval required", auto_start: "Direct dispatch" };
const submitLabels = { require_approval: "Propose task", auto_start: "Dispatch task" };
const modeLabel = (labels, mode) => Object.hasOwn(labels, mode) ? labels[mode] : labels.require_approval;
const dispatchLabel = (mode) => modeLabel(submitLabels, mode);
const policyLabel = (mode) => modeLabel(policyLabels, mode);
const policyStatus = (mode) => modeLabel(policyStatusLabels, mode);
const policyDescription = (mode) => mode === "auto_start"
  ? "Direct dispatch queues work for the recipient to claim."
  : "Proposals need approval before the recipient can claim them.";
const requireBoard = (condition, error) => { if (!condition) throw new Error(error); };
const proposalById = (view, id) => view.state?.proposals.find((task) => task.id === id);
const activeTask = (view, id) => view.state?.tasks.find((task) => task.id === id);
const taskById = (view, id) => proposalById(view, id) ?? activeTask(view, id);
// Same mapping as the native board's `agent_client_label`; an unknown client reads as "Agent".
const clientLabels = { claude: "Claude", codex: "Codex", agy: "Agy" };
const agentClientLabel = (client) => Object.hasOwn(clientLabels, client) ? clientLabels[client] : "Agent";
// "active 12s ago", "active 4m ago" or "active 2h ago"; null when the pane has not produced output
// since the daemon started. Output stamped after `nowMs` counts as now.
function lastActivityLabel(lastOutputAt, nowMs) {
  if (typeof lastOutputAt !== "number") return null;
  const seconds = Math.floor(Math.max(0, nowMs - lastOutputAt) / 1000);
  if (seconds < 60) return "active " + seconds + "s ago";
  if (seconds < 3600) return "active " + Math.floor(seconds / 60) + "m ago";
  return "active " + Math.floor(seconds / 3600) + "h ago";
}
// The participant line under a name: identity (when the client is known), role, presence, nudges, activity.
function participantDetail(entry, role, nowMs) {
  const parts = [];
  if (entry.client) parts.push(agentClientLabel(entry.client), entry.model || "model unknown");
  parts.push(role, entry.online ? "Online" : "Offline");
  if (entry.nudges === false) parts.push("Nudges off");
  const active = lastActivityLabel(entry.last_output_at, nowMs);
  if (active) parts.push(active);
  return parts.join(" · ");
}
const emptyEventPage = () => ({ cursor: 0, events: [], gap: false });

export {
  activeTask, agentClientLabel, boardParticipants, lastActivityLabel, participantDetail, dispatchLabel, emptyEventPage, member, onlineMembers, orchestrator, participantOptions,
  policyDescription, policyLabel, policyStatus, proposalById, requireBoard, taskById,
};
