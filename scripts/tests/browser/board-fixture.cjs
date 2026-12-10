const assert = require("node:assert/strict");
const { fixture, secondPane } = require("./fixture.cjs");
const { board_mission_regions: mission } = require("../fixtures/workbench-ux-scenarios.json");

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

module.exports = { assertResponsiveBoardFields, goalLineButton, refreshAttentionFixture, reviewTask, setupAttentionFixture };
