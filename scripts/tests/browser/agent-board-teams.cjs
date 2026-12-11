const assert = require("node:assert/strict");
const { test } = require("node:test");
const { fixture, poll, secondPane, start, userWorkspace } = require("./fixture.cjs");
const { goalLineButton, useTeamFixture } = require("./board-fixture.cjs");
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
    return failures;
  }, teamCopy);
  assert.deepEqual(failures, []);
  // The request and worktree sections belong to the request rows and the Worktrees section.
  const mirrored = [
    "derive_names", "start_summary", "request_title", "worktree_detail", "stop_confirmation", "outcome_line",
    "goal_not_sent", "reserved_name_error", "dialog_labels", "max_row_count", "max_extra_agents",
    "default_extra_agents", "reserved_names", "client_labels", "model_suggestions", "builtin_shapes",
    "validate_rows", "validate_agents",
  ];
  const later = [
    "request_labels", "worktree_labels", "worktrees_heading", "is_clean", "remove_worktree_title", "uncommitted_lost",
    "closes_agent_terminal", "unmerged_branch", "ignored_files_deleted", "remove_clean_worktrees", "worktree_kept",
    "worktree_path",
  ];
  assert.deepEqual(Object.keys(teamCopy).sort(), [...mirrored, ...later].sort());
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

test("Agent Board stops a team after naming its agents", async (t) => {
  const { board, header, page, calls, state } = await openBoard(t, (state) => {
    state.board.participants = [lead(), { name: "builder-1", pane: secondPane, online: true }];
    state.board.team = runningTeam(["lead", "builder-1"]);
    state.board.recent = [{ sequence: 1, kind: "participant_joined", name: "lead" }];
  });
  const stop = header.getByRole("button", { name: labels.stop_team, exact: true });
  await stop.click();
  const popover = board.getByRole("dialog", { name: labels.stop_team_title, exact: true });
  const [text] = teamCopy.stop_confirmation.filter(({ team, plan_active: active }) =>
    team.members.length === 1 && !active);
  const expected = text.text.replace("of lead ", "of lead and builder-1 ");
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
  await startTeam.click();
  const dialog = dialogOf(board, labels.start_a_team);
  await dialog.waitFor();
  // The panel stays beside the drawer, which covers the rest.
  assert(await panel.isVisible());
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
