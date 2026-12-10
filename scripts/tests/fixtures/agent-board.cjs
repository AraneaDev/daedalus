const { randomUUID } = require("node:crypto");

const pageSize = 64;
const retainedEvents = 512;

function emptyAgentBoard() {
  return { mode: "require_approval", orchestrator: null, participants: [], proposals: [], tasks: [], recent: [] };
}

function agentBoardReply(board, workspace, request) {
  const agent = (kind, values = {}) => ({ type: "rpc", value: { AgentBus: { kind, ...values } } });
  const invalid = (message) => { throw new Error(message); };
  const cursor = () => board.recent.at(-1)?.sequence ?? 0;
  const record = (kind, values) => {
    board.recent.push({ sequence: cursor() + 1, kind, ...structuredClone(values) });
    if (board.recent.length > retainedEvents) board.recent.shift();
  };
  const updated = (sequence = cursor()) => agent("updated", { sequence });
  const eligible = (id) => workspace.panes.some(({ id: pane, role, status }) =>
    pane === id && role === "agent" && !(typeof status === "object" && status !== null && "exited" in status));
  const participant = (name) => board.participants.find((member) => member.name === name);
  const requireParticipant = (name) =>
    participant(name) ?? invalid("That participant has not joined this workspace");
  const online = (member) => member.online && eligible(member.pane);
  const requireOnline = (name) => {
    if (!online(requireParticipant(name))) invalid("That participant has no open agent pane in this workspace");
  };
  const requireOrchestrator = (name) => {
    if (board.orchestrator !== name) invalid("Only the selected orchestrator can dispatch or cancel tasks");
    requireOnline(name);
  };
  const members = () => board.participants.map((member) => ({ ...member, online: online(member) }));
  const take = (tasks, id) => {
    const index = tasks.findIndex((task) => task.id === id);
    return index >= 0 ? tasks.splice(index, 1)[0] : undefined;
  };
  const enqueue = (task) => {
    board.tasks.push(task);
    record("task_dispatched", { task });
    return agent("dispatched", { task });
  };
  const page = (include) => {
    const after = request.after ?? 0;
    if (after > cursor()) invalid("Timeline cursor is ahead of this workspace");
    const matching = board.recent.filter((event) => event.sequence > after && include(event));
    const events = matching.slice(0, pageSize);
    return {
      cursor: matching.length > pageSize ? events.at(-1).sequence : cursor(),
      gap: after < (board.recent[0]?.sequence ?? 1) - 1,
      events,
    };
  };
  const { name, pane, from, to } = request;
  switch (request.action) {
    case "agent.board":
      return agent("board", { ...board, participants: members(), recent: board.recent.slice(-pageSize) });
    case "agent.list":
      return agent("members", { participants: members(), orchestrator: board.orchestrator });
    case "agent.join": {
      if (!/^[a-zA-Z0-9_.-]{1,64}$/.test(name)) invalid("Enter a valid participant name");
      if (!eligible(pane)) invalid("Choose an open agent pane in this workspace");
      const previous = participant(name);
      if (previous?.pane === pane) return updated();
      if (previous && online(previous)) invalid("This participant is already connected to an open pane");
      if (board.participants.some((member) => member.pane === pane)) invalid("This pane has already joined under another name");
      if (previous) {
        Object.assign(previous, { pane, online: true });
      } else {
        board.participants.push({ name, pane, online: true });
      }
      record("joined", { name, pane });
      return updated();
    }
    case "agent.select_orchestrator":
      requireOnline(name);
      if (board.orchestrator !== name) {
        board.orchestrator = name;
        record("orchestrator_selected", { name });
      }
      return updated();
    case "agent.set_approval_mode":
      if (board.mode !== request.mode) {
        board.mode = request.mode;
        record("approval_mode_changed", { mode: request.mode });
      }
      return updated();
    case "agent.set_nudges":
      requireParticipant(name).nudges = request.enabled;
      return updated();
    case "agent.leave":
      requireParticipant(name);
      if ([...board.tasks, ...board.proposals].some((task) => task.to === name)) {
        invalid("Finish or cancel this participant's tasks and proposals before removing them");
      }
      board.participants = board.participants.filter((member) => member.name !== name);
      if (board.orchestrator === name) board.orchestrator = null;
      record("participant_left", { name });
      return updated();
    case "agent.dispatch": {
      requireOrchestrator(from);
      requireOnline(to);
      const { goal, done_when, artifacts } = request;
      const task = { id: randomUUID(), from, to, goal, done_when, artifacts, claimed: false };
      if (board.mode === "auto_start") return enqueue(task);
      board.proposals.push(task);
      record("task_proposed", { task });
      return agent("proposed", { task });
    }
    case "agent.approve": {
      const queued = board.tasks.find(({ id }) => id === request.task);
      if (queued) return agent("dispatched", { task: queued });
      const task = take(board.proposals, request.task);
      if (!task) invalid("This workspace has no pending task proposal with that ID");
      return enqueue(task);
    }
    case "agent.reject": {
      const previous = board.recent.find((event) => event.kind === "task_rejected" && event.task === request.task);
      if (previous) return updated(previous.sequence);
      const task = take(board.proposals, request.task);
      if (!task) invalid("This workspace has no pending task proposal with that ID");
      record("task_rejected", { task: task.id, to: task.to });
      return updated();
    }
    case "agent.cancel": {
      requireOrchestrator(from);
      const task = take(board.proposals, request.task) ?? take(board.tasks, request.task);
      if (!task) invalid("This workspace has no active task with that ID");
      record("task_cancelled", { by: from, task: task.id, to: task.to });
      return updated();
    }
    case "agent.claim": {
      requireOnline(name);
      if (board.managed_busy?.includes(name)) return agent("claimed", { task: null });
      const active = board.tasks.find((task) => task.to === name && task.claimed);
      if (active) return agent("claimed", { task: active });
      const task = board.tasks.find((task) => task.to === name) ?? null;
      if (task) {
        task.claimed = true;
        record("task_claimed", { name, task: task.id });
      }
      return agent("claimed", { task });
    }
    case "agent.finish": {
      requireOnline(name);
      const { task, outcome, result } = request;
      const previous = board.recent.find((event) => event.kind === "task_finished" &&
        event.name === name && event.task === task && event.outcome === outcome && event.result === result);
      if (previous) return updated(previous.sequence);
      if (!board.tasks.some(({ id, to, claimed }) => id === task && to === name && claimed)) {
        invalid("This participant has not claimed that task");
      }
      take(board.tasks, task);
      record("task_finished", { name, task, outcome, result });
      return updated();
    }
    case "agent.send":
      if (from !== "the person") requireOnline(from);
      if (to !== "the team") requireParticipant(to);
      record("message", { from, to, text: request.text });
      return updated();
    case "agent.inbox":
      requireParticipant(name);
      return agent("inbox", {
        tasks: board.tasks.filter((task) => task.to === name),
        messages: page((event) => event.kind === "message" && event.to === name),
      });
    case "agent.timeline":
      return agent("timeline", { page: page(() => true) });
    default:
      return invalid(request.action + " is unsupported in this fixture");
  }
}

module.exports = { agentBoardReply, emptyAgentBoard };
