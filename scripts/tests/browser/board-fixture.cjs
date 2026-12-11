const assert = require("node:assert/strict");
const { fixture, secondPane } = require("./fixture.cjs");
const { board_mission_regions: mission } = require("../fixtures/workbench-ux-scenarios.json");
const teamCopy = require("../fixtures/agent-team-copy.json");
const { captureScreenshot, screenshotPath } = require("../docs-screenshot.cjs");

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
    let pane = null;
    if (!error) {
      pane = "77777777-7777-4777-8777-" + String(board.participants.length + index).padStart(12, "0");
      board.participants.push({
        name: spec.name, pane, online: false, client: spec.client, model: spec.model ?? null, role: spec.role,
        auto_approve: spec.permissions === "auto_approve",
      });
    }
    return { spec, error, opened: !error, pane };
  };
  // An agent that started may still carry a reason; it counts as started on the pane it reports.
  const reply = (outcomes) => outcomes.map(({ spec, error, opened, pane }) =>
    ({ spec, error: opened ? state.teamStartedErrors?.get(spec.name) ?? null : error, pane }));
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
      return {
        kind: "started", team: board.team ?? null, outcomes: reply(outcomes), goal_error: null,
        team_error: state.teamError ?? null,
      };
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
      // The daemon says why each one stays.
      const kept = state.teamWorktrees.map(({ path, agent, agent_on_board: onBoard, uncommitted, error }) => ({
        path,
        reason: error ?? (onBoard ? agent + " is still on the board."
          : uncommitted > 0 ? "The worktree for " + agent + " has uncommitted changes."
            : "The worktree for " + agent + " has commits that are not in master."),
      }));
      return { kind: "removed", removed, kept };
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

// The sizes each board scene is captured at for the docs and the showcase review.
const SCENE_SIZES = [["1440", { width: 1440, height: 900 }], ["2560", { width: 2560, height: 1440 }]];

// Captures `scene` as browser-agent-board-{scene}-{size}.png when a capture directory is set,
// then puts the viewport back.
async function captureBoardScene(page, scene, sizes = SCENE_SIZES) {
  const previous = page.viewportSize();
  for (const [size, viewport] of sizes) {
    const path = screenshotPath(`browser-agent-board-${scene}-${size}.png`);
    if (!path) continue;
    await page.setViewportSize(viewport);
    await page.evaluate(() => new Promise((ready) => requestAnimationFrame(() => requestAnimationFrame(ready))));
    await captureScreenshot(page, page, { path });
  }
  await page.setViewportSize(previous);
}

// Mission control as the docs show it, the same scene as the native showcase: a Claude lead
// and three agents (a Claude builder, a Codex builder waiting for approval and an Agy reviewer
// that is offline), revision 2 of a goal and a proposal waiting, work in every column and a
// conversation. `panes` holds three Agent panes and one that is gone; `now` is the page clock.
function missionScene(state, { panes: [leadPane, builderPane, codexPane, gonePane], now }) {
  const ago = (minutes) => now - minutes * 60_000;
  const task = (n, goal, to, values = {}) => ({
    id: "61700000-0000-4000-8000-00000000000" + n, from: "lead", to, goal, done_when: "The suite passes",
    artifacts: [], claimed: false, created_at_ms: ago(20), ...values,
  });
  const member = (name, pane, values) => ({ name, pane, online: pane !== gonePane, nudges: true, ...values });
  state.board.orchestrator = "lead";
  state.board.participants = [
    member("lead", leadPane, { client: "claude", model: "opus", role: "Lead", agent_state: "thinking",
      last_line: "Revising the plan for Ship 0.0.49", last_output_at: ago(0.2) }),
    member("builder-1", builderPane, { client: "claude", model: "sonnet", role: "Builder 1", agent_state: "thinking",
      last_line: "cargo test -p daedalus-ui agent_board", last_output_at: ago(1) }),
    member("builder-2", codexPane, { client: "codex", model: null, role: "Builder 2",
      agent_state: "waiting_for_approval", last_line: "Allow this command? (y/n)", last_output_at: ago(2) }),
    member("reviewer", gonePane, { client: "agy", model: null, role: "Reviewer" }),
  ];
  state.board.team = {
    id: "61700000-0000-4000-8000-0000000000aa", name: "Release crew",
    members: ["lead", "builder-1", "builder-2", "reviewer"], extra_agents: 2, extra_used: 0, started_at_ms: ago(40),
  };
  state.board.agent_requests ??= [];
  state.board.proposals = [task(1, "Update the changelog for 0.0.49", "builder-2", { created_at_ms: ago(2) })];
  state.board.tasks = [
    task(2, "Fix selection on resize", "builder-1", { claimed: true, created_at_ms: ago(16), claimed_at_ms: ago(14) }),
    task(3, "Check the Windows installer", "builder-2", { created_at_ms: ago(6) }),
  ];
  const collect = task(5, "Collect the failing tests", "builder-1");
  const version = task(6, "Bump the version to 0.0.49", "builder-2");
  state.board.recent = [
    { sequence: 1, at_ms: ago(40), kind: "joined", name: "lead", pane: leadPane },
    { sequence: 2, at_ms: ago(40), kind: "joined", name: "builder-1", pane: builderPane },
    { sequence: 3, at_ms: ago(40), kind: "joined", name: "builder-2", pane: codexPane },
    { sequence: 4, at_ms: ago(39), kind: "joined", name: "reviewer", pane: gonePane },
    { sequence: 5, at_ms: ago(38), kind: "task_dispatched", task: collect },
    { sequence: 6, at_ms: ago(37), kind: "task_dispatched", task: version },
    { sequence: 7, at_ms: ago(25), kind: "task_finished", name: "builder-2", task: version.id, outcome: "completed",
      result: "Version set to 0.0.49 in Cargo.toml and the lock file." },
    { sequence: 8, at_ms: ago(18), kind: "task_finished", name: "builder-1", task: collect.id, outcome: "completed",
      result: "Three tests fail in agent_board::geometry after a resize." },
    { sequence: 9, at_ms: ago(15), kind: "message", from: "lead", to: "builder-1",
      text: "Take the resize fix next. The failing tests are in geometry." },
    { sequence: 10, at_ms: ago(8), kind: "message", from: "the person", to: "the team",
      text: "Ship 0.0.49 tonight if the suite is green." },
    { sequence: 11, at_ms: ago(4), kind: "message", from: "builder-2", to: "the team",
      text: "Is anyone else touching the installer scripts?" },
    { sequence: 12, at_ms: ago(1), kind: "message", from: "builder-1", to: "lead",
      text: "Selection survives the resize now. Running the full suite." },
  ];
  const spec = (id, assignee, goal, values = {}) => ({
    id, assignee, goal, access: "write", done_when: "The suite passes", dependencies: [], expected_outputs: [], ...values,
  });
  const previous = [
    spec("1", "builder-1", "Fix selection on resize"),
    spec("2", "builder-2", "Check the Windows installer", { access: "read" }),
    spec("3", "reviewer", "Review the copy changes", { access: "read", dependencies: ["1"] }),
  ];
  const current = [
    spec("1", "builder-1", "Fix selection on resize", { done_when: "The full suite passes on Linux and Windows" }),
    previous[1], previous[2],
    spec("4", "builder-2", "Write the release notes", { dependencies: ["1", "3"] }),
  ];
  state.plans.lead = "lead";
  state.plans.active = {
    id: "61800000-0000-4000-8000-000000000001", lead: "lead", team: ["builder-1", "builder-2", "reviewer"],
    goal: "Ship 0.0.49", status: "awaiting_approval", revision: 2, approval: null, feedback: null,
    cancellation_reason: null, previous_tasks: previous,
    tasks: current.map((entry) => ({ spec: entry, status: "waiting_on_prerequisites", attempts: [], recoveries: [] })),
  };
  return state;
}

// An empty board shows the first-run panel in place of its regions. A test about the regions
// seats one offline agent so the board shows them.
function seatStandby(board) {
  board.participants.push({ name: "standby", pane: "00000000-0000-4000-8000-0000000000fe", online: false });
  return board;
}

module.exports = {
  agentTeamReply, assertResponsiveBoardFields, captureBoardScene, goalLineButton, missionScene, refreshAttentionFixture,
  reviewTask, seatStandby, setupAttentionFixture, useTeamFixture,
};
