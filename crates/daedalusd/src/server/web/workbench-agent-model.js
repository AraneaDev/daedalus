// Pure selectors and labels over an Agent Board view and its daemon state.
const boardParticipants = (view) => view.state?.participants ?? [];
const onlineMembers = (view) => boardParticipants(view).filter(({ online }) => online);
const participantOptions = (members) => members.map(({ name }) => [name, name]);
const member = (view, name) => boardParticipants(view).find((entry) => entry.name === name);
const orchestrator = (view) => member(view, view.state?.orchestrator);
const dispatchLabel = (mode) => mode === "auto_start" ? "Dispatch task" : "Propose task";
const policyLabel = (mode) => mode === "auto_start" ? "Direct dispatch" : "Require approval";
const policyDescription = (mode) => mode === "auto_start"
  ? "Direct dispatch queues work for the recipient to claim."
  : "Proposals need approval before the recipient can claim them.";
const requireBoard = (condition, error) => { if (!condition) throw new Error(error); };
const proposalById = (view, id) => view.state?.proposals.find((task) => task.id === id);
const activeTask = (view, id) => view.state?.tasks.find((task) => task.id === id);
const taskById = (view, id) => proposalById(view, id) ?? activeTask(view, id);
const emptyEventPage = () => ({ cursor: 0, events: [], gap: false });

export {
  activeTask, boardParticipants, dispatchLabel, emptyEventPage, member, onlineMembers, orchestrator, participantOptions,
  policyDescription, policyLabel, proposalById, requireBoard, taskById,
};
