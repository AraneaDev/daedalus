const assert = require("node:assert/strict");
const { fixture, secondPane } = require("./fixture.cjs");
const { board_mission_regions: mission } = require("../fixtures/workbench-ux-scenarios.json");
const teamCopy = require("../fixtures/agent-team-copy.json");

async function assertResponsiveBoardFields(page, form, names, fullRows = []) {
  const settleLayout = () => page.evaluate(() => new Promise((resolve) =>
    requestAnimationFrame(() => requestAnimationFrame(resolve))));
  const fields = await Promise.all(names.map((name) => form.getByLabel(name, { exact: true }).elementHandle()));
  const fullWidthRows = await Promise.all(fullRows.map((row) => row.elementHandle()));
  const readLayout = () => form.locator("#board-operation-fields").evaluate((container, { fields, fullWidthRows }) => ({
    container: container.getBoundingClientRect().toJSON(),
    fields: fields.map((field) => ({
      label: field.labels[0].getBoundingClientRect().toJSON(),
      value: field.getBoundingClientRect().toJSON(),
    })),
    fullWidthRows: fullWidthRows.map((row) => row.getBoundingClientRect().toJSON()),
  }), { fields, fullWidthRows });
  await settleLayout();
  for (const { label, value } of (await readLayout()).fields) {
    assert.equal(label.x, value.x);
    assert(label.bottom <= value.top, "compact forms stack labels above their fields");
  }

  const original = page.viewportSize();
  await page.setViewportSize({ width: 1100, height: 800 });
  try {
    await settleLayout();
    const wide = await readLayout();
    for (const { label, value } of wide.fields) {
      assert.equal(label.x, wide.fields[0].label.x);
      assert.equal(value.x, wide.fields[0].value.x);
      assert(label.right < value.x, "wide forms put the caption to the left of the field");
    }
    for (const area of wide.fullWidthRows) {
      assert.equal(area.x, wide.container.x);
      assert.equal(area.width, wide.container.width);
    }
  } finally {
    await page.setViewportSize(original);
    await settleLayout();
  }
}

function reviewTask(page, view, goal) {
  return view.locator('#board-attention-list [data-attention-kind="task"]')
    .filter({ has: page.getByRole("heading", { name: goal, exact: true }) })
    .getByRole("button", { name: "Review task", exact: true });
}

function setupAttentionFixture(state) {
  const proposal = {
    id: "10300000-0000-4000-8000-000000000001", from: "lead", to: "worker",
    goal: "Inspect standalone patch", done_when: "Find the original patch", artifacts: [], claimed: false,
  };
  const plan = {
    id: "10300000-0000-4000-8000-000000000002", lead: "lead", team: ["worker"],
    goal: "Prepare release", status: "awaiting_approval", revision: 4,
    approval: null, feedback: null, cancellation_reason: null,
    tasks: [{
      spec: { id: "build", assignee: "worker", goal: "Build release", access: "write",
        done_when: "Release checks pass", dependencies: [], expected_outputs: [] },
      status: "waiting_on_prerequisites", attempts: [], recoveries: [],
    }, {
      spec: { id: "publish", assignee: "lead", goal: "Publish release", access: "read",
        done_when: "Published", dependencies: ["build"], expected_outputs: [] },
      status: "waiting_on_prerequisites", attempts: [], recoveries: [],
    }],
  };
  state.board.orchestrator = "lead";
  state.board.participants = [
    { name: "lead", pane: fixture.pane, online: true },
    { name: "worker", pane: secondPane, online: false },
  ];
  state.board.proposals = [proposal];
  state.board.tasks = [
    { ...proposal, id: "10300000-0000-4000-8000-000000000003", goal: "Queue a patch" },
    { ...proposal, id: "10300000-0000-4000-8000-000000000004", goal: "Apply a patch", claimed: true },
  ];
  state.plans.active = plan;
  return { proposal, plan };
}

async function refreshAttentionFixture(page) {
  await page.evaluate(() => document.dispatchEvent(new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
}

// The header's goal line by its accessible name: the shared empty text, or the active goal's
// line ("Goal · <goal> · n of m tasks done") from the board copy fixture's shape.
function goalLineButton(board, goal) {
  const escape = (text) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  return board.getByRole("button", goal === undefined
    ? { name: mission.goalLineEmpty, exact: true }
    : { name: new RegExp("^Goal · " + escape(goal) + " · \\d+ of \\d+ tasks? done$") });
}

// The daemon's agent team actions over `state.board`: shapes, starts, added agents, stop, the
// answers to agent requests and the team worktrees.
// `state.teamFailures` maps an agent name to the reason its terminal did not open, once;
// `state.teamStartedErrors` maps an agent name to a reason given for an agent that did start
// (a lead that started but is not the lead); `state.teamError` is the reply's `team_error`;
// `state.teamShapes` holds the saved shapes; `state.teamWorktrees` the listed worktrees, and
// `state.worktreesFailure` makes their read fail with that message.
function agentTeamReply(state, request) {
  const board = state.board;
  state.teamShapes ??= [];
  const shapes = () => ({ kind: "shapes", builtin: teamCopy.builtin_shapes, saved: state.teamShapes });
  const open = (spec, index) => {
    const error = state.teamFailures?.get(spec.name) ?? null;
    state.teamFailures?.delete(spec.name);
    if (!error) {
      board.participants.push({
        name: spec.name, pane: "77777777-7777-4777-8777-" + String(board.participants.length + index).padStart(12, "0"),
        online: false, client: spec.client, model: spec.model ?? null, role: spec.role,
        auto_approve: spec.permissions === "auto_approve",
      });
    }
    return { spec, error, opened: !error };
  };
  // An agent that started may still carry a reason; it counts as started.
  const reply = (outcomes) => outcomes.map(({ spec, error, opened }) =>
    ({ spec, error: opened ? state.teamStartedErrors?.get(spec.name) ?? null : error }));
  const started = (outcomes) => outcomes.filter(({ opened }) => opened).map(({ spec }) => spec.name);
  switch (request.action) {
    case "team.shapes":
      return shapes();
    case "team.shape.save":
      state.teamShapes = [...state.teamShapes.filter(({ name }) => name !== request.shape.name), request.shape];
      return shapes();
    case "team.shape.delete":
      state.teamShapes = state.teamShapes.filter(({ name }) => name !== request.name);
      return shapes();
    case "team.start": {
      if (board.team) throw new Error("A team is already running here. Use Add agents to the team.");
      const outcomes = request.agents.map(open);
      board.team = {
        id: "77777777-0000-4000-8000-000000000001", name: request.name, members: started(outcomes),
        extra_agents: request.extra_agents, extra_used: 0, started_at_ms: 1,
      };
      return {
        kind: "started", team: board.team, outcomes: reply(outcomes), goal_error: state.teamGoalError ?? null,
        team_error: state.teamError ?? null,
      };
    }
    case "agent.start": {
      const outcomes = request.agents.map(open);
      if (board.team) board.team.members.push(...started(outcomes));
      return { kind: "started", team: board.team ?? null, outcomes: reply(outcomes), goal_error: null, team_error: null };
    }
    case "agent.request.start": {
      const asked = (board.agent_requests ?? []).find(({ id }) => id === request.request);
      if (!asked) throw new Error("This agent request is no longer waiting.");
      // Without an agent the daemon starts what the lead asked for, named after its role.
      const agent = request.agent ?? {
        name: asked.role.toLowerCase() + "-" + (board.participants.length + 1), role: asked.role, client: asked.client,
        model: asked.model ?? null, place: "shared", permissions: "client_default", orchestrator: false,
      };
      const outcomes = [open(agent, 0)];
      if (board.team) board.team.members.push(...started(outcomes));
      if (!outcomes[0].error) {
        board.agent_requests = board.agent_requests.filter(({ id }) => id !== request.request);
        if (board.team) board.team.extra_used += 1;
      }
      return { kind: "started", team: board.team ?? null, outcomes: reply(outcomes), goal_error: null, team_error: null };
    }
    case "agent.request.decline":
      if (!(board.agent_requests ?? []).some(({ id }) => id === request.request)) {
        throw new Error("This agent request is no longer waiting.");
      }
      board.agent_requests = board.agent_requests.filter(({ id }) => id !== request.request);
      return { kind: "declined" };
    case "team.worktrees":
      if (state.worktreesFailure) throw new Error(state.worktreesFailure);
      return { kind: "worktrees", worktrees: state.teamWorktrees ?? [] };
    case "team.worktree.remove": {
      const status = (state.teamWorktrees ?? []).find(({ path }) => path === request.path);
      if (!status) throw new Error("This worktree is no longer listed.");
      if (JSON.stringify(request.confirmed_changes) !== JSON.stringify(status.changes)) {
        throw new Error("The worktree changed since you confirmed. Review it again.");
      }
      if (status.agent_on_board && !request.close_agent) throw new Error("Close the agent's terminal first.");
      state.teamWorktrees = state.teamWorktrees.filter(({ path }) => path !== request.path);
      return { kind: "removed", removed: [request.path], kept: [] };
    }
    case "team.worktree.remove_clean": {
      const clean = ({ uncommitted, ahead, error, agent_on_board: onBoard }) =>
        uncommitted === 0 && ahead === 0 && error == null && !onBoard;
      const removed = (state.teamWorktrees ?? []).filter(clean).map(({ path }) => path);
      state.teamWorktrees = (state.teamWorktrees ?? []).filter((status) => !clean(status));
      return { kind: "removed", removed, kept: [] };
    }
    case "team.stop": {
      const members = board.team?.members ?? [];
      board.participants = board.participants.filter(({ name }) => !members.includes(name));
      board.team = null;
      return { kind: "stopped", outcomes: members.map((name) => ({ name, kept_on_board: null })) };
    }
    default:
      throw new Error(request.action + " is unsupported in this fixture");
  }
}

// Answers the team actions from `agentTeamReply`; every call is still in `calls`.
function useTeamFixture(state) {
  state.board.team ??= null;
  state.board.agent_requests ??= [];
  state.teamReply = (request) => agentTeamReply(state, request);
}

// An empty board shows the first-run panel in place of its regions. A test about the regions
// seats one offline agent so the board shows them.
function seatStandby(board) {
  board.participants.push({ name: "standby", pane: "00000000-0000-4000-8000-0000000000fe", online: false });
  return board;
}

module.exports = {
  agentTeamReply, assertResponsiveBoardFields, goalLineButton, refreshAttentionFixture, reviewTask, seatStandby,
  setupAttentionFixture, useTeamFixture,
};
