const assert = require("node:assert/strict");
const { test } = require("node:test");
const { fixture, poll, secondPane, start, userWorkspace } = require("./fixture.cjs");
const { captureBoardScene, goalLineButton, missionScene, useTeamFixture } = require("./board-fixture.cjs");
const teamCopy = require("../fixtures/agent-team-copy.json");
const boardCopy = require("../fixtures/agent-board-copy.json");

const labels = teamCopy.dialog_labels;
const firstRun = boardCopy.first_run;
const { regions } = require("../fixtures/workbench-ux-scenarios.json").board_mission_regions;
const agentWorkspace = {
  ...userWorkspace,
  panes: [fixture.pane, secondPane].map((id) => ({ ...userWorkspace.panes[0], id, role: "agent" })),
};
const focused = (locator) => locator.evaluate((node) => node === document.activeElement);
const teamCalls = (calls, action) => calls.filter(({ request }) => request.action === action).map(({ request }) => request);
const refreshBoard = (page) => page.evaluate(() =>
  document.dispatchEvent(new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));

// Opens the board on a workspace whose fixture daemon answers the team actions.
async function openBoard(t, configure = () => {}, viewport = { width: 1600, height: 900 }) {
  const started = await start(t, agentWorkspace);
  const { page, state } = started;
  useTeamFixture(state);
  configure(state);
  await page.setViewportSize(viewport);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const header = board.locator("#board-header-actions");
  return { ...started, board, header };
}

const dialogOf = (board, title) => board.getByRole("region", { name: title, exact: true });
const lead = (name = "lead", values = {}) => ({ name, pane: fixture.pane, online: true, ...values });
const runningTeam = (members) => ({
  id: "77777777-0000-4000-8000-000000000002", name: "Lead + 2 builders", members,
  extra_agents: 2, extra_used: 0, started_at_ms: 1,
});

test("Agent team copy matches the shared fixture", async (t) => {
  const { page } = await start(t, userWorkspace);
  const failures = await page.evaluate(async (cases) => {
    const model = await import("/workbench-agent-team-model.js");
    const failures = [];
    const check = (name, actual, expected) => {
      if (JSON.stringify(actual) !== JSON.stringify(expected)) failures.push({ name, actual, expected });
    };
    const each = (key, run) => cases[key].forEach((entry, index) => run(entry, key + "[" + index + "]"));
    each("derive_names", (entry, name) => check(name,
      model.deriveNames(entry.rows, (taken) => entry.taken.includes(taken)).map((agent) => agent.name), entry.names));
    each("start_summary", (entry, name) => check(name, model.startSummary(entry.agents), entry.text));
    each("request_title", (entry, name) => check(name,
      model.requestTitle(entry.request, entry.team, entry.position), entry.text));
    each("worktree_detail", (entry, name) => check(name, model.worktreeDetail(entry.status), entry.text));
    each("stop_confirmation", (entry, name) => check(name,
      model.stopConfirmation(entry.team, entry.plan_active), entry.text));
    each("outcome_line", (entry, name) => check(name, model.outcomeLine(entry.outcome, entry.started), entry.text));
    each("goal_not_sent", (entry, name) => check(name, model.goalNotSent(entry.error), entry.text));
    each("reserved_name_error", (entry, name) => {
      check(name + " reserved", model.isReservedName(entry.name), true);
      check(name, model.reservedNameError(entry.name), entry.text);
    });
    const { delete_shape_confirm: deleteConfirm, ...dialogLabels } = cases.dialog_labels;
    check("dialog_labels", model.dialogLabels, dialogLabels);
    check("delete_shape_confirm", model.deleteShapeConfirm("Review pair"), deleteConfirm);
    check("max_row_count", model.MAX_ROW_COUNT, cases.max_row_count);
    check("max_extra_agents", model.MAX_EXTRA_AGENTS, cases.max_extra_agents);
    check("default_extra_agents", model.DEFAULT_EXTRA_AGENTS, cases.default_extra_agents);
    check("reserved_names", model.RESERVED_NAMES, cases.reserved_names);
    check("client_labels", Object.fromEntries(model.CLIENTS.map((client) => [client, model.clientLabel(client)])),
      cases.client_labels);
    check("model_suggestions", model.MODEL_SUGGESTIONS, cases.model_suggestions);
    check("builtin_shapes", model.BUILTIN_SHAPES, cases.builtin_shapes);
    each("validate_rows", (entry, name) => check(name, model.validateRows(entry.rows), entry.error));
    each("validate_agents", (entry, name) => check(name,
      model.validateAgents(entry.agents, entry.extra_agents, entry.goal), entry.error));
    check("request_labels", model.requestLabels, cases.request_labels);
    check("worktree_labels", model.worktreeLabels, cases.worktree_labels);
    each("worktrees_heading", (entry, name) => check(name, model.worktreesHeading(entry.count), entry.text));
    each("is_clean", (entry, name) => check(name, model.isClean(entry.status), entry.clean));
    each("remove_worktree_title", (entry, name) => check(name, model.removeWorktreeTitle(entry.agent), entry.text));
    each("uncommitted_lost", (entry, name) => check(name, model.uncommittedLost(entry.changes), entry.text));
    each("closes_agent_terminal", (entry, name) => check(name, model.closesAgentTerminal(entry.agent), entry.text));
    each("unmerged_branch", (entry, name) => check(name, model.unmergedBranch(entry.branch, entry.base), entry.text));
    each("ignored_files_deleted", (entry, name) => check(name, model.ignoredFilesDeleted(entry.count), entry.text));
    each("close_rows_hidden", (entry, name) => check(name, model.closeRowsHidden(entry.count), entry.text));
    each("remove_clean_worktrees", (entry, name) => check(name, model.removeCleanWorktrees(entry.count), entry.text));
    each("worktree_kept", (entry, name) => check(name, model.worktreeKept(entry.agent, entry.uncommitted, entry.ahead, entry.base), entry.text));
    each("worktree_path", (entry, name) => check(name, model.worktreePath(entry.path), entry.text));
    return failures;
  }, teamCopy);
  assert.deepEqual(failures, []);
  const mirrored = [
    "derive_names", "start_summary", "request_title", "worktree_detail", "stop_confirmation", "outcome_line",
    "goal_not_sent", "reserved_name_error", "dialog_labels", "max_row_count", "max_extra_agents",
    "default_extra_agents", "reserved_names", "client_labels", "model_suggestions", "builtin_shapes",
    "validate_rows", "validate_agents", "request_labels", "worktree_labels", "worktrees_heading", "is_clean",
    "remove_worktree_title", "uncommitted_lost", "closes_agent_terminal", "unmerged_branch", "ignored_files_deleted",
    "remove_clean_worktrees", "close_rows_hidden", "worktree_kept", "worktree_path",
  ];
  assert.deepEqual(Object.keys(teamCopy).sort(), [...mirrored].sort());
});

test("Agent Board starts a team from a shape and shows each agent's outcome", async (t) => {
  const { board, header, page, calls, state } = await openBoard(t, (state) => {
    state.teamFailures = new Map([["builder-2", "The terminal could not open."]]);
  });
  await header.getByRole("button", { name: labels.start_a_team, exact: true }).click();
  const dialog = dialogOf(board, labels.start_a_team);
  await dialog.getByLabel(labels.shape, { exact: true }).selectOption(teamCopy.builtin_shapes[1].name);
  await dialog.getByText("Opens 3 agent terminals in this workspace", { exact: true }).waitFor();
  assert.deepEqual(await dialog.getByLabel(labels.name, { exact: true }).evaluateAll((nodes) => nodes.map((node) => node.value)),
    ["lead", "builder-1", "builder-2"]);
  await dialog.getByRole("button", { name: labels.start, exact: true }).click();
  // Once the team runs, the dialog grows it.
  const grown = dialogOf(board, labels.add_agents_to_the_team);
  await grown.getByText("builder-2 · Failed · The terminal could not open.", { exact: true }).waitFor();
  const [sent] = teamCalls(calls, "team.start");
  assert.equal(sent.name, "Lead + 2 builders");
  assert.deepEqual(sent.agents.map(({ name, role, orchestrator }) => [name, role, orchestrator]),
    [["lead", "Lead", true], ["builder-1", "Builder", false], ["builder-2", "Builder", false]]);
  assert.equal(sent.goal, null);
  assert.equal(sent.extra_agents, teamCopy.default_extra_agents);
  for (const line of ["lead · Started", "builder-1 · Started"]) await grown.getByText(line, { exact: true }).waitFor();
  assert.equal(await grown.getByRole("button", { name: labels.start, exact: true }).count(), 0);
  assert.equal(await page.evaluate(() => localStorage.getItem("daedalus.board.lastTeamShape")), "Lead + 2 builders");
  // The board reads itself again, quietly: the cards follow the start.
  await board.getByRole("region", { name: "Team", exact: true }).locator('[data-agent-card][data-focus-group="lead"]').waitFor();
  await grown.getByRole("button", { name: labels.retry_failed, exact: true }).click();
  await grown.getByText("builder-2 · Started", { exact: true }).waitFor();
  const [retry] = teamCalls(calls, "agent.start");
  assert.deepEqual(retry.agents.map(({ name }) => name), ["builder-2"]);
  await grown.getByRole("button", { name: labels.retry_failed, exact: true }).waitFor({ state: "hidden" });
  assert.deepEqual(state.board.team.members, ["lead", "builder-1", "builder-2"]);
});

test("Agent Board turns Start a team into Add agents to the team while one runs", async (t) => {
  const { board, header, calls } = await openBoard(t, (state) => {
    state.board.orchestrator = "lead";
    state.board.participants = [lead(), { name: "builder", pane: secondPane, online: true, role: "Builder" }];
    state.board.team = runningTeam(["lead", "builder"]);
  });
  await header.getByRole("button", { name: labels.add_agents_to_the_team, exact: true }).waitFor();
  assert.equal(await header.getByRole("button", { name: labels.start_a_team, exact: true }).count(), 0);
  assert.equal(await header.getByRole("button", { name: labels.add_an_agent, exact: true }).count(), 0);
  await header.getByRole("button", { name: labels.stop_team, exact: true }).waitFor();
  await header.getByRole("button", { name: labels.add_agents_to_the_team, exact: true }).click();
  const dialog = dialogOf(board, labels.add_agents_to_the_team);
  const modes = dialog.getByRole("radiogroup", { name: labels.add_agents_to_the_team, exact: true });
  assert.deepEqual(await modes.getByRole("radio").evaluateAll((nodes) => nodes.map((node) => node.labels[0].textContent)),
    [labels.new_goal, labels.add_agents_to_the_team, labels.add_an_agent]);
  assert(await modes.getByRole("radio", { name: labels.add_agents_to_the_team, exact: true }).isChecked());
  assert.equal(await dialog.getByLabel(labels.role, { exact: true }).inputValue(), labels.default_role);
  assert.equal(await dialog.getByLabel(labels.name, { exact: true }).inputValue(), "builder-1");
  assert.equal(await dialog.getByLabel(labels.shape, { exact: true }).count(), 0);
  assert.equal(await dialog.getByLabel(labels.lead, { exact: true }).count(), 0);
  assert.deepEqual(await dialog.getByLabel(labels.count, { exact: true }).locator("option").allTextContents(),
    Array.from({ length: teamCopy.max_row_count }, (_, index) => String(index + 1)));
  await dialog.getByRole("button", { name: labels.start, exact: true }).click();
  await dialog.getByText("builder-1 · Started", { exact: true }).waitFor();
  const [sent] = teamCalls(calls, "agent.start");
  assert.deepEqual(sent.agents.map(({ name, role }) => [name, role]), [["builder-1", "Builder"]]);
  assert.equal(teamCalls(calls, "team.start").length, 0);
});

test("Agent Board refuses a second Retry failed while the first is on its way", async (t) => {
  let release;
  const gate = new Promise((resolve) => { release = resolve; });
  t.after(() => release());
  const { board, header, calls, state } = await openBoard(t, (state) => {
    state.teamFailures = new Map([["builder-2", "The terminal could not open."]]);
    state.teamAfterRequest = async (request) => {
      if (request.action === "agent.start") await gate;
    };
  });
  await header.getByRole("button", { name: labels.start_a_team, exact: true }).click();
  const dialog = dialogOf(board, labels.start_a_team);
  await dialog.getByLabel(labels.shape, { exact: true }).selectOption(teamCopy.builtin_shapes[1].name);
  await dialog.getByRole("button", { name: labels.start, exact: true }).click();
  const grown = dialogOf(board, labels.add_agents_to_the_team);
  await grown.getByText("builder-2 · Failed · The terminal could not open.", { exact: true }).waitFor();
  const retry = grown.getByRole("button", { name: labels.retry_failed, exact: true });
  await retry.click();
  await poll(() => teamCalls(calls, "agent.start").length === 1);
  // The retry is on its way: the button reads as unavailable and a second click sends nothing.
  assert.equal(await retry.getAttribute("aria-disabled"), "true");
  state.teamFailures = new Map();
  await retry.dispatchEvent("click");
  await retry.dispatchEvent("click");
  assert.equal(teamCalls(calls, "agent.start").length, 1);
  release();
  await grown.getByText("builder-2 · Started", { exact: true }).waitFor();
  assert.equal(teamCalls(calls, "agent.start").length, 1);
});

test("Agent Board stops a team after naming its agents", async (t) => {
  const { board, header, page, calls, state } = await openBoard(t, (state) => {
    state.board.participants = [lead(), { name: "builder-1", pane: secondPane, online: true }];
    state.board.team = runningTeam(["lead", "builder-1"]);
    state.board.recent = [{ sequence: 1, kind: "participant_joined", name: "lead" }];
  });
  const stop = header.getByRole("button", { name: labels.stop_team, exact: true });
  assert.equal(await stop.getAttribute("aria-haspopup"), "dialog");
  await stop.click();
  const popover = board.getByRole("dialog", { name: labels.stop_team_title, exact: true });
  await popover.waitFor();
  assert.equal(await board.getByRole("menu").count(), 0);
  // The shared fixture holds this exact case, so the text is the copy module's, not a patched literal.
  const { text: expected } = teamCopy.stop_confirmation.find(({ team, plan_active: active }) =>
    !active && team.members.join() === "lead,builder-1");
  await popover.getByText(expected, { exact: true }).waitFor();
  assert(await focused(popover.getByRole("button", { name: labels.cancel, exact: true })));
  await page.keyboard.press("Escape");
  await popover.waitFor({ state: "hidden" });
  assert(await focused(stop));
  await stop.click();
  await popover.getByRole("button", { name: labels.cancel, exact: true }).click();
  assert(await focused(stop));
  await stop.click();
  await popover.getByRole("button", { name: labels.stop_team, exact: true }).click();
  await poll(() => teamCalls(calls, "team.stop").length === 1);
  assert.equal(state.board.team, null);
  // Only history is left: the first-run panel comes back.
  await board.getByRole("region", { name: firstRun.title, exact: true }).waitFor();
  await header.getByRole("button", { name: labels.start_a_team, exact: true }).waitFor();
  assert.equal(teamCalls(calls, "team.stop").length, 1);
});

test("Agent Board palette offers Start a team, Add an agent and Stop team", async (t) => {
  const { board, page, state } = await openBoard(t);
  const palette = page.getByRole("dialog", { name: "Command palette" });
  const offered = async () => {
    await page.keyboard.press("Control+k");
    await palette.waitFor();
    const names = await palette.getByRole("button").allTextContents();
    await page.keyboard.press("Escape");
    await palette.waitFor({ state: "hidden" });
    return [labels.start_a_team, labels.add_agents_to_the_team, labels.add_an_agent, labels.stop_team]
      .filter((label) => names.some((name) => name.startsWith(label)));
  };
  await board.getByRole("region", { name: firstRun.title, exact: true }).waitFor();
  assert.deepEqual(await offered(), [labels.start_a_team, labels.add_an_agent]);
  state.board.participants = [lead()];
  state.board.team = runningTeam(["lead"]);
  await refreshBoard(page);
  await board.locator("#board-header-actions").getByRole("button", { name: labels.stop_team, exact: true }).waitFor();
  assert.deepEqual(await offered(), [labels.add_agents_to_the_team, labels.stop_team]);
  // From the terminals, a palette entry opens the board on its dialog.
  await page.locator("#workspace-views").getByRole("button", { name: "Terminals", exact: true }).click();
  await page.getByRole("button", { name: "Search commands", exact: true }).click();
  await palette.getByRole("searchbox", { name: "Search commands" }).fill(labels.stop_team);
  await palette.getByRole("button", { name: labels.stop_team, exact: true }).click();
  await board.getByRole("dialog", { name: labels.stop_team_title, exact: true }).waitFor();
});

test("Team shape changes run in order and a refused save leaves later reads available", async () => {
  const { startTeamRequests, queueShapes, isSaved } =
    await import("../../../crates/daedalusd/src/server/web/workbench-agent-team-requests.js");
  const calls = [];
  let release;
  const gate = new Promise((resolve) => { release = resolve; });
  const shape = { name: "Review pair", rows: teamCopy.builtin_shapes[0].rows };
  startTeamRequests(async (action, fields) => {
    calls.push(fields.shape?.name ?? action);
    if (fields.shape?.name === "Rejected") throw Object.assign(new Error("Refused"), { code: "invalid" });
    if (action === "team.shape.save") await gate;
    return { AgentTeam: { kind: "shapes", builtin: teamCopy.builtin_shapes, saved: [shape] } };
  });
  const first = queueShapes("team.shape.save", { shape });
  const second = queueShapes("team.shape.save", { shape: { ...shape, name: "Rejected" } });
  const read = queueShapes("team.shapes", {});
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(calls, ["Review pair"]);
  release();
  await first;
  assert(isSaved("Review pair"));
  await assert.rejects(second, /Refused/);
  await read;
  assert.deepEqual(calls, ["Review pair", "Rejected", "team.shapes"]);
});

test("Agent Board keeps a shape suffix beyond 64 UTF-16 units and rejects overlong names", async (t) => {
  const { board, header, page, calls } = await openBoard(t);
  await header.getByRole("button", { name: labels.start_a_team, exact: true }).click();
  const dialog = dialogOf(board, labels.start_a_team);
  const field = dialog.getByLabel(labels.shape_name, { exact: true });
  const name = "🚀".repeat(32) + "x".repeat(32);
  await field.focus();
  await page.keyboard.insertText(name + "!");
  await field.press("Enter");
  await dialog.getByText("A shape name has at most 64 characters.").waitFor();
  assert.equal(await field.inputValue(), name + "!");
  assert.equal(teamCalls(calls, "team.shape.save").length, 0);
  await field.focus();
  await field.selectText();
  await page.keyboard.insertText(name);
  await field.press("Enter");
  await poll(() => teamCalls(calls, "team.shape.save").length === 1);
  assert.equal(teamCalls(calls, "team.shape.save")[0].shape.name, name);
});

test("Agent Board saves and deletes team shapes", async (t) => {
  const { board, header, page, calls } = await openBoard(t);
  await header.getByRole("button", { name: labels.start_a_team, exact: true }).click();
  const dialog = dialogOf(board, labels.start_a_team);
  const shape = dialog.getByLabel(labels.shape, { exact: true });
  await shape.selectOption("Solo");
  const shapeName = dialog.getByLabel(labels.shape_name, { exact: true });
  await shapeName.fill("Review pair");
  // Enter in Shape name saves the shape; it never opens terminals.
  await shapeName.press("Enter");
  await poll(() => teamCalls(calls, "team.shape.save").length === 1);
  const [saved] = teamCalls(calls, "team.shape.save");
  assert.deepEqual(saved.shape, { name: "Review pair", rows: teamCopy.builtin_shapes[0].rows });
  await page.waitForFunction(() => document.querySelector("#board-start-dialog select")?.value === "Review pair");
  assert.equal(await shapeName.inputValue(), "");
  // Delete takes two steps: Delete shape, then Delete Review pair beside Keep.
  await dialog.getByRole("button", { name: labels.delete_shape, exact: true }).click();
  const keep = dialog.getByRole("button", { name: boardCopy.drawer_labels.keep, exact: true });
  assert(await focused(keep));
  assert.equal(teamCalls(calls, "team.shape.delete").length, 0);
  await keep.click();
  assert(await focused(dialog.getByRole("button", { name: labels.delete_shape, exact: true })));
  await dialog.getByRole("button", { name: labels.delete_shape, exact: true }).click();
  await dialog.getByRole("button", { name: labels.delete_shape_confirm, exact: true }).click();
  await poll(() => teamCalls(calls, "team.shape.delete").length === 1);
  assert.equal(teamCalls(calls, "team.shape.delete")[0].name, "Review pair");
  await page.waitForFunction(() => document.querySelector("#board-start-dialog select")?.value === "");
  assert.equal(await shape.locator("option", { hasText: "Review pair" }).count(), 0);
  // The rows stay; a team started from them is just "Team".
  await dialog.getByRole("button", { name: labels.start, exact: true }).click();
  await poll(() => teamCalls(calls, "team.start").length === 1);
  assert.equal(teamCalls(calls, "team.start")[0].name, regions[1]);
});

test("Agent Board Start dialog switches between New goal and team modes keeping each draft", async (t) => {
  const { board, header, page, calls } = await openBoard(t, (state) => {
    state.board.orchestrator = "lead";
    state.board.participants = [lead(), { name: "reviewer", pane: secondPane, online: true }];
  });
  await header.getByRole("button", { name: labels.new_goal, exact: true }).click();
  const goalDraft = dialogOf(board, labels.new_goal);
  await goalDraft.getByLabel("Goal", { exact: true }).fill("Ship the release");
  const modes = board.locator("#board-start-modes");
  await modes.getByRole("radio", { name: labels.start_a_team, exact: true }).check();
  const team = dialogOf(board, labels.start_a_team);
  await team.getByLabel(labels.goal, { exact: true }).fill("Plan the next sprint");
  await team.getByLabel(labels.name, { exact: true }).first().fill("ada");
  await modes.getByRole("radio", { name: labels.new_goal, exact: true }).check();
  assert.equal(await goalDraft.getByLabel("Goal", { exact: true }).inputValue(), "Ship the release");
  await modes.getByRole("radio", { name: labels.start_a_team, exact: true }).check();
  assert.equal(await team.getByLabel(labels.goal, { exact: true }).inputValue(), "Plan the next sprint");
  assert.equal(await team.getByLabel(labels.name, { exact: true }).first().inputValue(), "ada");
  // Enter in the team's fields never starts agents; only Start does.
  await team.getByLabel(labels.goal, { exact: true }).press("Enter");
  await team.getByLabel(labels.role, { exact: true }).first().press("Enter");
  assert.equal(teamCalls(calls, "team.start").length, 0);
  await team.getByRole("button", { name: labels.start, exact: true }).click();
  // Once the team runs, the team choice grows the team, and it stays the checked choice.
  const grown = dialogOf(board, labels.add_agents_to_the_team);
  await grown.getByText("ada · Started", { exact: true }).waitFor();
  assert.equal(teamCalls(calls, "team.start")[0].goal, "Plan the next sprint");
  assert(await modes.getByRole("radio", { name: labels.add_agents_to_the_team, exact: true }).isChecked());
  assert.equal(await modes.locator("input:checked").count(), 1);
  // A mode switch after a start offers Start again.
  await modes.getByRole("radio", { name: labels.add_an_agent, exact: true }).check();
  const add = dialogOf(board, labels.add_an_agent);
  await add.getByRole("button", { name: labels.start, exact: true }).waitFor();
  // Close returns focus to the header action that opened the dialog.
  await add.getByRole("button", { name: labels.close, exact: true }).click();
  await add.waitFor({ state: "hidden" });
  assert(await focused(header.getByRole("button", { name: labels.new_goal, exact: true })));
  assert.equal(await page.evaluate(() => document.getElementById("board-flow").inert), false);
});

test("Agent Board shows the first-run panel in an empty workspace and drops it once an agent joins", async (t) => {
  const { board, page, state, calls } = await openBoard(t);
  const panel = board.getByRole("region", { name: firstRun.title, exact: true });
  await panel.waitFor();
  assert.deepEqual(await panel.locator("p").allTextContents(),
    [firstRun.body, ...firstRun.steps, firstRun.already]);
  await panel.getByRole("button", { name: firstRun.add_terminal, exact: true }).waitFor();
  for (const region of ["Team", "Work", "Conversation"]) {
    assert.equal(await board.getByRole("region", { name: region, exact: true }).isVisible(), false, region);
  }
  const startTeam = panel.getByRole("button", { name: firstRun.start, exact: true });
  assert(await startTeam.evaluate((node) => node.classList.contains("primary")));
  const bounds = await panel.boundingBox();
  const content = await board.locator("#board-content").boundingBox();
  assert(Math.abs(bounds.x + bounds.width / 2 - content.x - content.width / 2) < 1);
  assert(bounds.height < content.height && bounds.y > content.y);
  assert(await panel.evaluate((node) => node.scrollWidth <= node.clientWidth));
  await startTeam.click();
  const dialog = dialogOf(board, labels.start_a_team);
  await dialog.waitFor();
  // The panel stays beside the drawer, which covers the rest.
  assert(await panel.isVisible());
  const beside = await panel.boundingBox();
  assert(beside.x + beside.width <= (await board.locator("#board-drawer").boundingBox()).x);
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  assert(await focused(startTeam));
  // Live work with no agent keeps the regions.
  state.board.proposals = [{
    id: "77700000-0000-4000-8000-000000000001", from: "lead", to: "builder", goal: "Left over",
    done_when: "Done", artifacts: [], claimed: false,
  }];
  await refreshBoard(page);
  await panel.waitFor({ state: "hidden" });
  state.board.proposals = [];
  await refreshBoard(page);
  await panel.waitFor();
  state.board.participants = [lead()];
  await refreshBoard(page);
  await panel.waitFor({ state: "hidden" });
  await board.getByRole("region", { name: "Team", exact: true }).locator('[data-agent-card][data-focus-group="lead"]').waitFor();
  assert(calls.some(({ request }) => request.action === "team.shapes"));
});

test("Agent Board keeps the names the person typed and refuses reserved ones", async (t) => {
  const { board, header, calls } = await openBoard(t);
  await header.getByRole("button", { name: labels.start_a_team, exact: true }).click();
  const dialog = dialogOf(board, labels.start_a_team);
  await dialog.getByLabel(labels.shape, { exact: true }).selectOption("Lead + 2 builders");
  const names = dialog.getByLabel(labels.name, { exact: true });
  await names.nth(1).fill("ada");
  await dialog.getByLabel(labels.count, { exact: true }).nth(1).selectOption("3");
  const values = () => names.evaluateAll((nodes) => nodes.map((node) => node.value));
  assert.deepEqual(await values(), ["lead", "ada", "builder-2", "builder-3"]);
  await dialog.getByLabel(labels.role, { exact: true }).nth(1).fill("Tester");
  assert.deepEqual(await values(), ["lead", "ada", "tester-2", "tester-3"]);
  await dialog.getByLabel(labels.lead, { exact: true }).nth(0).uncheck();
  assert.deepEqual(await values(), ["lead", "ada", "tester-2", "tester-3"]);
  // Derived names never take a reserved one; a typed one is refused at its field.
  await names.nth(2).fill("team");
  await dialog.getByText(teamCopy.reserved_name_error[0].text.replace("person", "team"), { exact: true }).waitFor();
  await dialog.getByRole("button", { name: labels.start, exact: true }).click();
  assert(await focused(names.nth(2)));
  assert.equal(teamCalls(calls, "team.start").length, 0);
});

test("Agent Board keeps one team start through closing the dialog and returns focus from More actions", async (t) => {
  let release;
  const gate = new Promise((resolve) => { release = resolve; });
  const { board, header, page, calls } = await openBoard(t, (state) => {
    state.board.orchestrator = "lead";
    state.board.participants = [lead()];
    state.teamAfterRequest = async (request) => {
      if (request.action === "team.start") await gate;
    };
  }, { width: 1100, height: 900 });
  const more = header.getByRole("button", { name: boardCopy.drawer_labels.more_actions, exact: true });
  await more.click();
  await header.getByRole("menuitem", { name: labels.start_a_team, exact: true }).click();
  const dialog = dialogOf(board, labels.start_a_team);
  await dialog.getByRole("button", { name: labels.start, exact: true }).click();
  await poll(() => teamCalls(calls, "team.start").length === 1);
  await dialog.getByRole("button", { name: labels.close, exact: true }).click();
  await dialog.waitFor({ state: "hidden" });
  assert(await focused(more), "the opener waits in More actions, so focus goes there");
  await more.click();
  await header.getByRole("menuitem", { name: labels.start_a_team, exact: true }).click();
  const start = dialog.getByRole("button", { name: labels.start, exact: true });
  assert.equal(await start.getAttribute("aria-disabled"), "true");
  // A second Start while the first is on its way sends nothing.
  await start.dispatchEvent("click");
  await dialog.getByRole("button", { name: labels.close, exact: true }).click();
  const boardReads = () => teamCalls(calls, "agent.board").length;
  const before = boardReads();
  release();
  await poll(() => boardReads() > before);
  await more.click();
  await header.getByRole("menuitem", { name: labels.add_agents_to_the_team, exact: true }).waitFor();
  await page.keyboard.press("Escape");
  assert.equal(teamCalls(calls, "team.start").length, 1);
  // More actions reads as a label, not a bare chevron, also when nothing has focus.
  await page.evaluate(() => document.activeElement.blur());
  assert.equal((await more.innerText()).trim(), boardCopy.drawer_labels.more_actions);
  await more.click();
  await header.getByRole("menuitem", { name: labels.add_agents_to_the_team, exact: true }).click();
  // A start that answered while the dialog was closed shows what it did.
  await dialogOf(board, labels.add_agents_to_the_team).getByText("lead-1 · Started", { exact: true }).waitFor();
});

test("Agent Board keeps the focused field and its caret through a background board refresh", async (t) => {
  const { board, header, page, calls } = await openBoard(t);
  await header.getByRole("button", { name: labels.start_a_team, exact: true }).click();
  const dialog = dialogOf(board, labels.start_a_team);
  const goal = dialog.getByLabel(labels.goal, { exact: true });
  await goal.fill("Ship it now");
  await goal.evaluate((node) => {
    node.setSelectionRange(2, 2);
    node.dataset.probe = "kept";
  });
  const reads = teamCalls(calls, "agent.board").length;
  await refreshBoard(page);
  await poll(() => teamCalls(calls, "agent.board").length > reads);
  await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  // The same board leaves the dialog as it was: the same field, focused, with its caret.
  assert.deepEqual(await page.evaluate(() => [document.activeElement.dataset.probe, document.activeElement.selectionStart]),
    ["kept", 2]);
  // A change the dialog shows draws it again, and focus and the caret stay put.
  await goal.evaluate((node) => node.setSelectionRange(4, 4));
  await page.evaluate(() => {
    boardView.startDialog.draft.outcomes = [{ spec: { name: "lead", role: "Lead", client: "claude" }, error: null }];
    document.dispatchEvent(new CustomEvent("workbench:events", { detail: { gap: true, events: [] } }));
  });
  await dialog.getByText("lead · Started", { exact: true }).waitFor();
  assert.deepEqual(await page.evaluate(() => [document.activeElement.dataset.focusKey, document.activeElement.selectionStart]),
    ["goal", 4]);
});

test("Agent Board opens New goal from the goal drawer in the Start dialog and keeps its draft", async (t) => {
  const { board, page } = await openBoard(t, (state) => {
    state.board.orchestrator = "lead";
    state.board.participants = [lead()];
  });
  await goalLineButton(board).click();
  await board.locator("#board-plan-overview").waitFor();
  await board.locator("#board-plan").getByRole("button", { name: labels.new_goal, exact: true }).click();
  const goalDraft = dialogOf(board, labels.new_goal);
  await goalDraft.getByLabel("Goal", { exact: true }).fill("Ship the release");
  const modes = board.locator("#board-start-modes");
  assert(await modes.getByRole("radio", { name: labels.new_goal, exact: true }).isChecked());
  await modes.getByRole("radio", { name: labels.start_a_team, exact: true }).check();
  await dialogOf(board, labels.start_a_team).waitFor();
  await modes.getByRole("radio", { name: labels.new_goal, exact: true }).check();
  assert.equal(await goalDraft.getByLabel("Goal", { exact: true }).inputValue(), "Ship the release");
  assert.equal(await page.evaluate(() => boardView.startDialog?.mode), "new_goal");
});

test("Agent Board gives a goal draft opened from the header the Start dialog's New goal mode", async (t) => {
  const { board, header, page } = await openBoard(t, (state) => {
    state.board.orchestrator = "lead";
    state.board.participants = [lead()];
  });
  await header.getByRole("button", { name: labels.new_goal, exact: true }).click();
  const goalDraft = dialogOf(board, labels.new_goal);
  await goalDraft.getByLabel("Goal", { exact: true }).fill("Ship the release");
  // Adding an open terminal leaves the draft and Back returns to it: the draft is still the dialog's mode.
  await goalDraft.getByRole("button", { name: "Add an open terminal", exact: true }).click();
  await board.getByRole("region", { name: "Add an open terminal", exact: true })
    .getByRole("button", { name: "Back", exact: true }).click();
  assert.equal(await goalDraft.getByLabel("Goal", { exact: true }).inputValue(), "Ship the release");
  const modes = board.locator("#board-start-modes");
  assert(await modes.getByRole("radio", { name: labels.new_goal, exact: true }).isChecked());
  assert.equal(await page.evaluate(() => boardView.startDialog?.mode), "new_goal");
});

test("Agent Board shows the start's notes: goal not sent, team error and a started agent's reason", async (t) => {
  const lineFor = (name) => teamCopy.outcome_line.find(({ outcome, started }) => started && outcome.error &&
    outcome.spec.name === name);
  const leadLine = lineFor("lead");
  const goalNote = teamCopy.goal_not_sent[0];
  const { board, header, calls } = await openBoard(t, (state) => {
    state.teamStartedErrors = new Map([["lead", leadLine.outcome.error]]);
    state.teamGoalError = goalNote.error;
    state.teamError = "The team could not record its plan.";
  });
  await header.getByRole("button", { name: labels.start_a_team, exact: true }).click();
  const dialog = dialogOf(board, labels.start_a_team);
  await dialog.getByLabel(labels.shape, { exact: true }).selectOption(teamCopy.builtin_shapes[1].name);
  await dialog.getByLabel(labels.goal, { exact: true }).fill("Plan the sprint");
  await dialog.getByRole("button", { name: labels.start, exact: true }).click();
  const grown = dialogOf(board, labels.add_agents_to_the_team);
  await grown.getByText(leadLine.text, { exact: true }).waitFor();
  await grown.getByText(goalNote.text, { exact: true }).waitFor();
  await grown.getByText("The team could not record its plan.", { exact: true }).waitFor();
  // A started agent with a reason is not a failure: nothing to retry.
  assert.equal(await grown.getByRole("button", { name: labels.retry_failed, exact: true }).count(), 0);
  assert.equal(teamCalls(calls, "agent.start").length, 0);
});

test("Agent Board refuses rows and agents the daemon would refuse, before sending", async (t) => {
  const { board, header, calls } = await openBoard(t);
  await header.getByRole("button", { name: labels.start_a_team, exact: true }).click();
  const dialog = dialogOf(board, labels.start_a_team);
  await dialog.getByLabel(labels.shape, { exact: true }).selectOption(teamCopy.builtin_shapes[0].name);
  const role = dialog.getByLabel(labels.role, { exact: true }).first();
  const refusal = (rule) => teamCopy.validate_rows.find(({ error }) => error?.startsWith(rule)).error;
  await role.fill("Build/er");
  await dialog.getByLabel(labels.shape_name, { exact: true }).fill("Odd");
  await dialog.getByRole("button", { name: labels.save_as_shape, exact: true }).click();
  const error = dialog.locator("#board-start-error");
  assert.equal(await error.textContent(), refusal("The role \"Build/er\""));
  // Start checks the agents first, as the daemon does: the name derived from that role.
  await dialog.getByRole("button", { name: labels.start, exact: true }).click();
  assert.equal(await error.textContent(), 'The name "build/er" needs 1 to 64 letters, digits, dots, dashes or underscores.');
  await role.fill("Builder");
  await dialog.getByLabel(labels.model, { exact: true }).first().fill("-x");
  await dialog.getByRole("button", { name: labels.start, exact: true }).click();
  assert.equal(await error.textContent(), teamCopy.validate_agents.find(({ agents }) => agents[0]?.model === "-x").error);
  await dialog.getByLabel(labels.model, { exact: true }).first().fill("");
  // A goal needs a lead.
  await dialog.getByLabel(labels.lead, { exact: true }).first().uncheck();
  await dialog.getByLabel(labels.goal, { exact: true }).fill("Ship it");
  await dialog.getByRole("button", { name: labels.start, exact: true }).click();
  assert.equal(await error.textContent(), "A goal needs a lead. Mark one role as the lead.");
  assert.equal(teamCalls(calls, "team.start").length, 0);
  assert.equal(teamCalls(calls, "team.shape.save").length, 0);
});

// --- Agent requests, the Worktrees section (Task 14) ---

const requestLabels = teamCopy.request_labels;
const worktreeLabels = teamCopy.worktree_labels;
const asked = (id, role, client, model, reason) => ({ id, from: "lead", role, client, model, reason, requested_at_ms: 1 });
const docsRequest = asked("88888888-0000-4000-8000-000000000001", "docs", "claude", null,
  "Need docs\u202e written\u200b");
const reviewRequest = asked("88888888-0000-4000-8000-000000000002", "reviewer", "codex", "gpt-6.2-sol",
  "Second pair of eyes");
const testRequest = asked("88888888-0000-4000-8000-000000000003", "tester", "claude", null, "");
// A running team with its lead on the board and the lead's requests waiting.
const requestBoard = (requests) => (state) => {
  state.board.orchestrator = "lead";
  state.board.participants = [lead()];
  state.board.team = runningTeam(["lead"]);
  state.board.agent_requests = structuredClone(requests);
};
const requestRows = (board) => board.locator('#board-attention-list > [data-attention-kind="request"]');
const requestRow = (board, request) => requestRows(board).filter({ hasText: request.role + " (" });
const titleOf = (request, position) => `lead wants another agent: ${
  request.model ? "Codex · " + request.model : "Claude"} as ${request.role} (${position + 1} of 2 extra)`;

test("Agent Board says when a started request's team could not be recorded", async (t) => {
  const { board, calls } = await openBoard(t, (state) => {
    requestBoard([docsRequest])(state);
    state.teamError = "The agents started, but the team was not recorded.";
  });
  await requestRow(board, docsRequest).getByRole("button", { name: requestLabels.start_it, exact: true }).click();
  await poll(() => teamCalls(calls, "agent.request.start").length === 1);
  // The agent runs, so the request leaves, but the team error is not dropped.
  await requestRow(board, docsRequest).waitFor({ state: "detached" });
  await board.locator("#board-status").getByText("The agents started, but the team was not recorded.", { exact: true })
    .waitFor();
});

test("Agent Board does not count a same-named agent on another pane as the one a start ran", async (t) => {
  const { page } = await start(t, userWorkspace);
  const counted = await page.evaluate(async ([earlier, ours]) => {
    const model = await import("/workbench-agent-team-model.js");
    const draft = { members: [] };
    const board = (pane) => ({ participants: [{ name: "docs", pane, online: true }] });
    const spec = { name: "docs" };
    // docs was on the board before the start, which failed: the start did not run it.
    const failed = { spec, error: "docs could not join the board", pane: null };
    // An agent that started but did not become the lead runs on the pane it reported.
    const notLead = { spec, error: "docs started but is not the lead", pane: ours };
    return [model.outcomeStarted(draft, failed, board(earlier)), model.outcomeStarted(draft, notLead, board(ours)),
      model.outcomeStarted(draft, notLead, board(earlier))];
  }, [fixture.pane, secondPane]);
  assert.deepEqual(counted, [false, true, false]);
});

test("Agent Board shows a lead's agent request in Needs you and starts, changes or declines it", async (t) => {
  const { board, page, calls, state } = await openBoard(t, requestBoard([docsRequest, reviewRequest, testRequest]));
  const rows = requestRows(board);
  await rows.first().waitFor();
  // The requests lead Needs you, in the order they came, each with Change…, Decline and Start it.
  assert.deepEqual(await rows.locator("h3").allTextContents(),
    [titleOf(docsRequest, 0), titleOf(reviewRequest, 1), titleOf(testRequest, 2)]);
  // The reason is shown without the characters that could disguise it; an empty one shows nothing.
  assert.deepEqual(await rows.locator(".board-meta").allTextContents(),
    ["Reason: Need docs written", "Reason: Second pair of eyes", ""]);
  assert.deepEqual(await rows.first().getByRole("button").allTextContents(),
    [requestLabels.change, requestLabels.decline, requestLabels.start_it]);

  // Start it starts what the lead asked for and the row goes; focus moves to the next row.
  await requestRow(board, docsRequest).getByRole("button", { name: requestLabels.start_it, exact: true }).click();
  await poll(() => teamCalls(calls, "agent.request.start").length === 1);
  const [started] = teamCalls(calls, "agent.request.start");
  assert.deepEqual([started.request, started.agent, started.cols, started.rows], [docsRequest.id, null, 80, 24]);
  await requestRow(board, docsRequest).waitFor({ state: "detached" });
  // The refresh can replace the row before focus settles. Resolve the current button.
  await requestRow(board, reviewRequest).getByRole("button", { name: requestLabels.change, exact: true })
    .and(page.locator(":focus")).waitFor();

  // Decline asks for an optional reason on the row; Escape puts the row back with focus on Decline.
  const review = requestRow(board, reviewRequest);
  await review.getByRole("button", { name: requestLabels.decline, exact: true }).click();
  const reason = review.getByRole("textbox", { name: requestLabels.decline_reason, exact: true });
  assert(await focused(reason));
  await reason.fill("Not now");
  // A background refresh keeps the field, its text and its focus.
  const reads = teamCalls(calls, "agent.board").length;
  await refreshBoard(page);
  await poll(() => teamCalls(calls, "agent.board").length > reads);
  await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  assert(await focused(reason));
  assert.equal(await reason.inputValue(), "Not now");
  await page.keyboard.press("Escape");
  await reason.waitFor({ state: "detached" });
  assert(await focused(review.getByRole("button", { name: requestLabels.decline, exact: true })));
  assert.equal(await board.locator("#board-start-dialog").isVisible(), false);
  await review.getByRole("button", { name: requestLabels.decline, exact: true }).click();
  const overlong = "🚀".repeat(128) + "x";
  await reason.focus();
  await page.keyboard.insertText(overlong);
  await reason.press("Enter");
  await board.getByText("Reason must be at most 512 UTF-8 bytes.").waitFor();
  assert.equal(await reason.inputValue(), overlong);
  assert.equal(teamCalls(calls, "agent.request.decline").length, 0);
  await reason.fill("  Not this sprint  ");
  await reason.press("Enter");
  await poll(() => teamCalls(calls, "agent.request.decline").length === 1);
  const [declined] = teamCalls(calls, "agent.request.decline");
  assert.deepEqual([declined.request, declined.reason], [reviewRequest.id, "Not this sprint"]);
  await review.waitFor({ state: "detached" });

  // Change… opens Add agents to the team with what the lead asked for; Start answers the request.
  await requestRow(board, testRequest).getByRole("button", { name: requestLabels.change, exact: true }).click();
  const dialog = dialogOf(board, labels.add_agents_to_the_team);
  assert.equal(await dialog.getByLabel(labels.role, { exact: true }).inputValue(), "tester");
  await dialog.getByRole("button", { name: labels.start, exact: true }).click();
  await dialog.getByText(/^tester-\d+ · Started$|^tester · Started$/).waitFor();
  const answers = teamCalls(calls, "agent.request.start");
  assert.equal(answers.length, 2);
  assert.equal(answers[1].request, testRequest.id);
  assert.equal(answers[1].agent.role, "tester");
  await requestRows(board).first().waitFor({ state: "detached" });
  assert.deepEqual(state.board.agent_requests, []);
});

test("Agent Board answers an agent request once, from its row or from the Start dialog", async (t) => {
  let release;
  let gate = new Promise((resolve) => { release = resolve; });
  t.after(() => release());
  const { board, page, calls, state } = await openBoard(t, (state) => {
    requestBoard([docsRequest, reviewRequest, testRequest])(state);
    state.teamBeforeRequest = async ({ action }) => {
      if (action.startsWith("agent.request.")) await gate;
    };
  });
  const answers = () => teamCalls(calls, "agent.request.start").length + teamCalls(calls, "agent.request.decline").length;
  const docs = requestRow(board, docsRequest);
  await docs.waitFor();
  // The row's Start it is on its way: neither the row nor Change… answers the request again.
  await docs.getByRole("button", { name: requestLabels.start_it, exact: true }).click();
  await poll(() => answers() === 1);
  await docs.getByRole("button", { name: requestLabels.start_it, exact: true }).click();
  await docs.getByRole("button", { name: requestLabels.decline, exact: true }).click();
  assert.equal(await docs.getByRole("textbox").count(), 0);
  await docs.getByRole("button", { name: requestLabels.change, exact: true }).click();
  assert.equal(await board.locator("#board-start-dialog").isVisible(), false);
  assert.equal(answers(), 1);
  release();
  await docs.waitFor({ state: "detached" });

  // The dialog's Start is on its way: the row neither starts nor declines the same request.
  gate = new Promise((resolve) => { release = resolve; });
  const review = requestRow(board, reviewRequest);
  await review.getByRole("button", { name: requestLabels.change, exact: true }).click();
  const dialog = dialogOf(board, labels.add_agents_to_the_team);
  await dialog.getByRole("button", { name: labels.start, exact: true }).click();
  await poll(() => answers() === 2);
  await review.getByRole("button", { name: requestLabels.start_it, exact: true }).dispatchEvent("click");
  await review.getByRole("button", { name: requestLabels.decline, exact: true }).dispatchEvent("click");
  assert.equal(await review.getByRole("textbox").count(), 0);
  assert.equal(answers(), 2);
  release();
  // A start from the dialog takes the request off the board at once.
  await review.waitFor({ state: "detached" });
  await dialog.getByRole("button", { name: labels.close, exact: true }).click();

  // A refresh that drops a request being declined closes its reason field; with no row left,
  // focus moves to the region focus.
  const tests = requestRow(board, testRequest);
  await tests.getByRole("button", { name: requestLabels.decline, exact: true }).click();
  await tests.getByRole("textbox", { name: requestLabels.decline_reason, exact: true }).fill("No");
  state.board.agent_requests = [];
  await refreshBoard(page);
  await tests.waitFor({ state: "detached" });
  assert(await page.evaluate(() => {
    // The region focus: the goal line, else Refresh board or More actions where it moved.
    const goal = document.getElementById("board-goal-line");
    const reload = document.getElementById("reload-board");
    const target = !goal.hidden ? goal
      : reload.hasAttribute("data-overflow") ? document.getElementById("board-more-actions-button") : reload;
    return document.activeElement === target;
  }));
  assert.equal(await page.evaluate(() => boardView.declineDraft ?? null), null);
  assert.equal(answers(), 2);
});

test("Agent Board moves focus to the next request, else the one before, when a refresh drops the one being declined", async (t) => {
  const { board, page, calls, state } = await openBoard(t, requestBoard([docsRequest, reviewRequest, testRequest]));
  const change = (request) => requestRow(board, request).getByRole("button", { name: requestLabels.change, exact: true });
  const decline = async (request) => {
    await requestRow(board, request).getByRole("button", { name: requestLabels.decline, exact: true }).click();
    const reason = requestRow(board, request).getByRole("textbox", { name: requestLabels.decline_reason, exact: true });
    await reason.fill("No");
    assert(await focused(reason));
  };
  await change(docsRequest).waitFor();
  // The first row goes: focus moves to the next one's first button.
  await decline(docsRequest);
  state.board.agent_requests = state.board.agent_requests.filter(({ id }) => id !== docsRequest.id);
  await refreshBoard(page);
  await requestRow(board, docsRequest).waitFor({ state: "detached" });
  assert(await focused(change(reviewRequest)));
  // The last row goes: focus moves to the row before it.
  await decline(testRequest);
  state.board.agent_requests = state.board.agent_requests.filter(({ id }) => id !== testRequest.id);
  await refreshBoard(page);
  await requestRow(board, testRequest).waitFor({ state: "detached" });
  assert(await focused(change(reviewRequest)));
  assert.equal(await page.evaluate(() => boardView.declineDraft ?? null), null);
  assert.equal(teamCalls(calls, "agent.request.decline").length, 0);
});

test("Agent Board retries a draft that answers an agent request through that request, once", async (t) => {
  let gated = false;
  let release;
  let gate = new Promise((resolve) => { release = resolve; });
  t.after(() => release());
  const { board, calls, state } = await openBoard(t, (state) => {
    requestBoard([docsRequest, testRequest])(state);
    state.teamBeforeRequest = async ({ action }) => {
      if (gated && action.startsWith("agent.request.")) await gate;
    };
  });
  const answers = () => teamCalls(calls, "agent.request.start");
  const failInDialog = async (request) => {
    await requestRow(board, request).getByRole("button", { name: requestLabels.change, exact: true }).click();
    const dialog = dialogOf(board, labels.add_agents_to_the_team);
    const name = await dialog.getByLabel(labels.name, { exact: true }).inputValue();
    state.teamFailures = new Map([[name, "The terminal could not open."]]);
    const before = answers().length;
    await dialog.getByRole("button", { name: labels.start, exact: true }).click();
    await poll(() => answers().length === before + 1);
    const retry = dialog.getByRole("button", { name: labels.retry_failed, exact: true });
    await retry.waitFor();
    // A failed start leaves the request waiting.
    await requestRow(board, request).waitFor();
    return { dialog, name, retry };
  };

  // Retry failed answers the same request again, with the agent that did not start.
  const tester = await failInDialog(testRequest);
  gated = true;
  await tester.retry.click();
  await poll(() => answers().length === 2);
  assert.deepEqual([answers()[1].request, answers()[1].agent.name], [testRequest.id, tester.name]);
  // While it is on its way, neither the row nor Retry answers the request again.
  const testRow = requestRow(board, testRequest);
  await testRow.getByRole("button", { name: requestLabels.start_it, exact: true }).dispatchEvent("click");
  await testRow.getByRole("button", { name: requestLabels.decline, exact: true }).dispatchEvent("click");
  await tester.retry.dispatchEvent("click");
  assert.equal(await testRow.getByRole("textbox").count(), 0);
  assert.equal(answers().length, 2);
  assert.equal(teamCalls(calls, "agent.request.decline").length, 0);
  release();
  await testRow.waitFor({ state: "detached" });
  await tester.dialog.getByRole("button", { name: labels.close, exact: true }).click();

  // The row's Start it is on its way: Retry sends nothing, and nothing once the request went.
  gated = false;
  gate = new Promise((resolve) => { release = resolve; });
  const docs = await failInDialog(docsRequest);
  gated = true;
  // The dialog covers the row, so its click is sent to the button itself.
  await requestRow(board, docsRequest).getByRole("button", { name: requestLabels.start_it, exact: true })
    .dispatchEvent("click");
  await poll(() => answers().length === 4);
  await docs.retry.dispatchEvent("click");
  assert.equal(answers().length, 4);
  release();
  await requestRow(board, docsRequest).waitFor({ state: "detached" });
  await docs.retry.dispatchEvent("click");
  assert.equal(answers().length, 4);
});

const worktree = (agent, values = {}) => ({
  path: "/fixture/project/.daedalus/worktrees/" + agent, branch: "team/" + agent, base_branch: "master", agent,
  agent_on_board: false, uncommitted: 0, changes: [], ahead: 0, merged: true, ...values,
});
const worktreesSection = (board) => board.locator("#board-worktrees");

// The daemon's words show as the detail under the heading from the board copy.
const shownFailure = (detail) => "Could not read the worktrees. " + detail;

test("Agent Board lists team worktrees and names uncommitted changes before removing one", async (t) => {
  const dirty = worktree("builder-1", {
    agent_on_board: true, agent_pane: fixture.pane, uncommitted: 2, changes: ["src/a.rs", "notes.md"], ahead: 1, merged: false,
  });
  const clean = worktree("reviewer");
  const { board, page, calls, state } = await openBoard(t, (state) => {
    state.board.orchestrator = "lead";
    state.board.participants = [lead(), { name: "builder-1", pane: secondPane, online: true, role: "Builder" }];
    state.board.team = runningTeam(["lead", "builder-1"]);
    state.teamWorktrees = [dirty, clean];
  });
  const section = worktreesSection(board);
  const heading = section.getByRole("button", { name: "Worktrees · 2", exact: true });
  await heading.waitFor();
  // A worktree with changes opens the section by itself.
  assert.equal(await heading.getAttribute("aria-expanded"), "true");
  const detail = (status) =>
    `${status.branch} · ${status.agent}${status.agent_on_board ? " (on the board)" : ""} · ${status.uncommitted
      ? status.uncommitted + " uncommitted changes" : "no uncommitted changes"} · ${status.ahead} commit${
      status.ahead === 1 ? "" : "s"} ahead of master`;
  await section.getByText(detail(dirty), { exact: true }).waitFor();
  await section.getByText(detail(clean), { exact: true }).waitFor();
  await section.getByText(dirty.path, { exact: true }).waitFor();
  const entry = section.locator("[data-focus-group]").filter({ hasText: dirty.path });
  assert.deepEqual(await entry.getByRole("button").allTextContents(), [worktreeLabels.copy_path, worktreeLabels.remove]);

  const remove = entry.getByRole("button", { name: worktreeLabels.remove, exact: true });
  assert.equal(await remove.getAttribute("aria-haspopup"), "dialog");
  await remove.click();
  const confirm = board.getByRole("dialog", { name: "Remove the worktree for builder-1?", exact: true });
  await confirm.waitFor();
  assert.equal(await board.getByRole("menu").count(), 0);
  for (const line of [
    "It has 2 uncommitted changes: src/a.rs, notes.md. They will be lost.",
    "builder-1 is still on the board. Its terminal will be closed first.",
    "Ignored files in it are deleted too.",
  ]) await confirm.getByText(line, { exact: true }).waitFor();
  assert(await focused(confirm.getByRole("button", { name: labels.cancel, exact: true })));
  // Escape closes the confirmation and returns to Remove.
  await page.keyboard.press("Escape");
  await confirm.waitFor({ state: "detached" });
  assert(await focused(remove));

  await remove.click();
  const deleteBranch = confirm.getByRole("checkbox", { name: worktreeLabels.also_delete_branch, exact: true });
  await deleteBranch.check();
  // Everything except the registration is identical, including the creation time.
  const registration_id = "11111111-2222-4333-8444-555555555555";
  state.teamWorktrees = [{ ...dirty, registration_id }, clean];
  await refreshBoard(page);
  await confirm.waitFor({ state: "detached" });
  await remove.click();
  assert.equal(await deleteBranch.isChecked(), false);
  // A participant can resume in another pane without a new registration.
  state.teamWorktrees = [{ ...dirty, registration_id, agent_pane: secondPane }, clean];
  await refreshBoard(page);
  await confirm.waitFor({ state: "detached" });
  await remove.click();
  await deleteBranch.check();
  const unmerged = confirm.getByRole("checkbox", { name: "team/builder-1 is not merged into master. Delete it anyway?",
    exact: true });
  await unmerged.waitFor();
  // Deleting an unmerged branch waits for its own tick.
  await confirm.getByRole("button", { name: worktreeLabels.remove, exact: true }).click();
  assert(await focused(unmerged));
  assert.equal(teamCalls(calls, "team.worktree.remove").length, 0);
  await unmerged.check();
  await confirm.getByRole("button", { name: worktreeLabels.remove, exact: true }).click();
  await poll(() => teamCalls(calls, "team.worktree.remove").length === 1);
  const [sent] = teamCalls(calls, "team.worktree.remove");
  assert.deepEqual(sent, {
    action: "team.worktree.remove", workspace_id: fixture.workspace, path: dirty.path,
    reviewed_worktree: { path: dirty.path, branch: dirty.branch, base_branch: dirty.base_branch,
      agent: dirty.agent, created_at_ms: 0, registration_id, agent_pane: secondPane },
    confirmed_changes: dirty.changes, close_agent: true, delete_branch: true, confirm_unmerged: true,
  });
  // The list is read again; with every worktree clean, the section closes.
  const one = section.getByRole("button", { name: "Worktrees · 1", exact: true });
  await one.waitFor();
  assert.equal(await one.getAttribute("aria-expanded"), "false");
  assert.equal(await section.getByText(clean.path, { exact: true }).count(), 0);
  // The list the heading controls is there while collapsed, hidden.
  const controlled = await one.getAttribute("aria-controls");
  assert.equal(await page.evaluate((id) => document.getElementById(id)?.hidden, controlled), true);

  // A failed read says so under the heading and keeps the list; the same failure again changes nothing.
  state.worktreesFailure = "Could not read the team's worktrees.";
  await refreshBoard(page);
  const failure = section.getByText(shownFailure(state.worktreesFailure), { exact: true });
  await failure.waitFor();
  await one.waitFor();
  await section.evaluate((node) => { node.firstElementChild.dataset.probe = "kept"; });
  const reads = teamCalls(calls, "team.worktrees").length;
  await refreshBoard(page);
  await poll(() => teamCalls(calls, "team.worktrees").length > reads);
  await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  assert.equal(await section.locator('[data-probe="kept"]').count(), 1);
  state.worktreesFailure = null;
  await refreshBoard(page);
  await failure.waitFor({ state: "detached" });
  // With nothing listed, a failed read still shows under the section's name.
  state.teamWorktrees = [];
  await refreshBoard(page);
  await one.waitFor({ state: "detached" });
  state.worktreesFailure = "Could not read the team's worktrees.";
  await refreshBoard(page);
  await section.getByText(worktreeLabels.worktrees, { exact: true }).waitFor();
  await section.getByText(shownFailure(state.worktreesFailure), { exact: true }).waitFor();
});

test("Agent Board removes all clean team worktrees", async (t) => {
  let release;
  const gate = new Promise((resolve) => { release = resolve; });
  t.after(() => release());
  const { board, page, calls } = await openBoard(t, (state) => {
    state.board.orchestrator = "lead";
    state.board.participants = [lead()];
    state.board.team = runningTeam(["lead"]);
    state.teamWorktrees = [worktree("builder-1"), worktree("builder-2"), worktree("lead", { agent_on_board: true }),
      worktree("builder-3", { uncommitted: 1, changes: ["a.rs"] })];
    state.teamBeforeRequest = async ({ action }) => {
      if (action === "team.worktree.remove_clean") await gate;
    };
  });
  const section = worktreesSection(board);
  const removeAll = section.getByRole("button", { name: worktreeLabels.remove_all_clean, exact: true });
  await removeAll.click();
  // The second step says what else goes and asks once more, Cancel first.
  await section.getByText("Ignored files in them are deleted too.", { exact: true }).waitFor();
  const cancel = section.getByRole("button", { name: labels.cancel, exact: true });
  assert(await focused(cancel));
  await cancel.click();
  assert(await focused(removeAll));
  await removeAll.click();
  await section.getByRole("button", { name: "Remove 2 clean worktrees", exact: true }).click();
  await poll(() => teamCalls(calls, "team.worktree.remove_clean").length === 1);
  // While it is on its way, asking again sends nothing.
  await removeAll.click();
  await section.getByRole("button", { name: "Remove 2 clean worktrees", exact: true }).click();
  assert.equal(teamCalls(calls, "team.worktree.remove_clean").length, 1);
  assert.deepEqual(teamCalls(calls, "team.worktree.remove_clean")[0], {
    action: "team.worktree.remove_clean", workspace_id: fixture.workspace,
  });
  const reads = teamCalls(calls, "team.worktrees").length;
  release();
  // A late reply still reads the list and the board again.
  await poll(() => teamCalls(calls, "team.worktrees").length > reads);
  await section.getByRole("button", { name: "Worktrees · 2", exact: true }).waitFor();
  assert.equal(await page.evaluate(() => document.querySelectorAll("#board-worktrees [data-focus-group]").length), 2);
  // What was kept, and why, is said rather than dropped.
  await board.locator("#board-status").getByText("Kept 2 worktrees. lead: lead is still on the board. " +
    "builder-3: The worktree for builder-3 has uncommitted changes.", { exact: true }).waitFor();
});

test("Agent Board sends one worktree removal at a time", async (t) => {
  let release;
  const gate = new Promise((resolve) => { release = resolve; });
  t.after(() => release());
  const dirty = worktree("builder-1", { uncommitted: 1, changes: ["a.rs"] });
  const { board, calls } = await openBoard(t, (state) => {
    state.board.orchestrator = "lead";
    state.board.participants = [lead()];
    state.board.team = runningTeam(["lead"]);
    state.teamWorktrees = [dirty, worktree("builder-2", { uncommitted: 1, changes: ["b.rs"] })];
    state.teamBeforeRequest = async ({ action }) => {
      if (action === "team.worktree.remove") await gate;
    };
  });
  const section = worktreesSection(board);
  const remove = section.locator("[data-focus-group]").filter({ hasText: dirty.path })
    .getByRole("button", { name: worktreeLabels.remove, exact: true });
  const confirm = board.getByRole("dialog", { name: "Remove the worktree for builder-1?", exact: true });
  await remove.click();
  await confirm.getByRole("button", { name: worktreeLabels.remove, exact: true }).click();
  await poll(() => teamCalls(calls, "team.worktree.remove").length === 1);
  // While it is on its way, asking again does nothing: the confirmation stays and nothing is sent.
  await remove.click();
  await confirm.getByRole("button", { name: worktreeLabels.remove, exact: true }).click();
  assert(await confirm.isVisible());
  assert.equal(teamCalls(calls, "team.worktree.remove").length, 1);
  const reads = teamCalls(calls, "team.worktrees").length;
  release();
  // A late reply still reads the list again.
  await poll(() => teamCalls(calls, "team.worktrees").length > reads);
  assert.equal(teamCalls(calls, "team.worktree.remove").length, 1);
});

test("Agent Board closes a decline, a worktree removal and Remove all clean with Escape from anywhere on the board", async (t) => {
  const { board, page } = await openBoard(t, (state) => {
    requestBoard([docsRequest])(state);
    state.teamWorktrees = [worktree("builder-1", { uncommitted: 1, changes: ["a.rs"] }), worktree("builder-2")];
  });
  const row = requestRow(board, docsRequest);
  const change = row.getByRole("button", { name: requestLabels.change, exact: true });
  const section = worktreesSection(board);
  const toggle = section.getByRole("button", { name: "Worktrees · 2", exact: true });
  await change.waitFor();
  await toggle.waitFor();
  const boardShown = () => page.evaluate(() => !document.getElementById("agent-board").hidden);

  // The reason field closes with focus elsewhere on the board; focus returns to Decline.
  await row.getByRole("button", { name: requestLabels.decline, exact: true }).click();
  const reason = row.getByRole("textbox", { name: requestLabels.decline_reason, exact: true });
  await reason.fill("Later");
  await toggle.focus();
  await page.keyboard.press("Escape");
  await reason.waitFor({ state: "detached" });
  assert(await boardShown());
  assert(await focused(row.getByRole("button", { name: requestLabels.decline, exact: true })));

  // The removal confirmation closes the same way; focus returns to its Remove.
  const remove = section.locator("[data-focus-group]").filter({ hasText: "builder-1" })
    .getByRole("button", { name: worktreeLabels.remove, exact: true });
  await remove.click();
  const confirm = board.getByRole("dialog", { name: "Remove the worktree for builder-1?", exact: true });
  await confirm.waitFor();
  await change.focus();
  await page.keyboard.press("Escape");
  await confirm.waitFor({ state: "detached" });
  assert(await boardShown());
  assert(await focused(remove));

  // Remove all clean's second step too; focus returns to Remove all clean.
  const removeAll = section.getByRole("button", { name: worktreeLabels.remove_all_clean, exact: true });
  await removeAll.click();
  const second = section.getByRole("button", { name: "Remove 1 clean worktree", exact: true });
  await second.waitFor();
  await change.focus();
  await page.keyboard.press("Escape");
  await second.waitFor({ state: "detached" });
  assert(await boardShown());
  assert(await focused(removeAll));

  // With nothing left open, Escape leaves the board.
  await change.focus();
  await page.keyboard.press("Escape");
  // `poll` takes a synchronous check; the page answers this one.
  await page.waitForFunction(() => document.getElementById("agent-board").hidden);
});

// The docs' team scenes, on the same board as the mission control capture.
const scenePanes = [fixture.pane, secondPane, "60600000-0000-4000-8000-000000000001"];
const sceneWorkspace = {
  ...userWorkspace,
  panes: scenePanes.map((id) => ({ ...userWorkspace.panes[0], id, role: "agent" })),
};

test("Agent Board first run and the Start dialog read as the docs show them", async (t) => {
  const { board, page } = await openBoard(t, () => {}, { width: 1440, height: 900 });
  const panel = board.getByRole("region", { name: firstRun.title, exact: true });
  await panel.waitFor();
  await captureBoardScene(page, "first-run");
  await panel.getByRole("button", { name: firstRun.start, exact: true }).click();
  const dialog = dialogOf(board, labels.start_a_team);
  await dialog.getByLabel(labels.shape, { exact: true }).selectOption("Lead + 2 builders");
  const where = dialog.getByLabel(labels.where, { exact: true });
  await where.nth(1).selectOption("worktree");
  assert.deepEqual(await where.evaluateAll((nodes) => nodes.map((node) => node.value)), ["shared", "worktree"]);
  await captureBoardScene(page, "start-team");
});

test("Agent Board shows a lead's request and the team worktrees as the docs show them", async (t) => {
  const now = boardCopy.now_ms;
  const { page, state } = await start(t, sceneWorkspace);
  await page.clock.setFixedTime(now);
  useTeamFixture(state);
  missionScene(state, { panes: [...scenePanes, "60600000-0000-4000-8000-0000000000ff"], now });
  state.board.agent_requests = [{
    id: "88888888-0000-4000-8000-0000000000d1", from: "lead", role: "docs", client: "claude", model: "haiku",
    reason: "The release notes need a writer while the builders finish.", requested_at_ms: now - 60_000,
  }];
  state.teamWorktrees = [
    worktree("builder-1", { agent_on_board: true, uncommitted: 2, changes: ["src/agent_board/geometry.rs", "CHANGELOG.md"],
      ahead: 1, merged: false }),
    worktree("builder-2", { agent_on_board: true }),
  ];
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const request = requestRows(board).first();
  await request.getByText("lead wants another agent: Claude · haiku as docs (1 of 2 extra)", { exact: true }).waitFor();
  await captureBoardScene(page, "request");
  const section = worktreesSection(board);
  await section.getByRole("button", { name: "Worktrees · 2", exact: true }).waitFor();
  // The worktrees scene shows the removal check for the worktree with changes, so it reads
  // apart from the request scene at every size.
  const dirty = section.locator("[data-focus-group]").filter({ hasText: "/builder-1" });
  const remove = dirty.locator('[data-focus-key="remove"]');
  await remove.click();
  await dirty.getByRole("dialog").waitFor();
  assert.equal(await remove.getAttribute("aria-expanded"), "true");
  await dirty.evaluate((node) => node.scrollIntoView({ block: "center" }));
  await captureBoardScene(page, "worktrees");
});
