const assert = require("node:assert/strict");
const { join } = require("node:path");
const { test } = require("node:test");
const { afterBrowserReply, emptyAgentBoard, fixture, installerPane, poll, replacementPane, secondPane, spawnedPane, clickRefresh, start, userWorkspace } = require("./fixture.cjs");
const { suppressBackgroundWorkspacePoll } = require("./interactions.cjs");
const boardCopy = require("../fixtures/agent-board-copy.json");
// Live work with nobody on the board: it keeps the regions in place of the first-run panel.
const waitingProposal = {
  id: "99999999-0000-4000-8000-000000000001", from: "the person", to: "builder", goal: "Check the release notes",
  done_when: "The notes match the tag.", artifacts: [], claimed: false,
};
const {
  assertResponsiveBoardFields, goalLineButton, refreshAttentionFixture, reviewTask, seatStandby, setupAttentionFixture,
} = require("./board-fixture.cjs");

// The conversation column's parts: the feed, a filter button, the Agent picker and the status.
function conversationParts(board) {
  const conversation = board.getByRole("region", { name: "Conversation", exact: true });
  const filters = conversation.locator("#board-conversation-filters");
  return {
    conversation, filters, feed: conversation.getByRole("log"), status: conversation.locator("#board-conversation-status"),
    kind: (name) => filters.getByRole("button", { name, exact: true }),
    // Opens the Agent picker and chooses a name, or Everyone.
    async chooseAgent(name = "Everyone") {
      await filters.locator("#board-conversation-agent").click();
      await conversation.locator("#board-conversation-agents").getByRole("button", { name, exact: true }).click();
    },
  };
}

test("Agent Board removes agents after rejection or cancellation", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, calls, state } = await start(t, workspace);
  setupAttentionFixture(state);
  const rejected = "88888888-8888-4888-8888-888888888888";
  const canceled = "99999999-9999-4999-8999-999999999999";
  const task = { from: "lead", to: "worker", done_when: "", artifacts: [], claimed: false };
  state.board.orchestrator = "lead";
  state.board.participants = [{ name: "lead", pane: fixture.pane, online: true }];
  state.agentList = [...state.board.participants, { name: "worker", pane: secondPane, online: true }];
  state.board.proposals = [{ ...task, id: rejected, goal: "Review notes" }];
  state.board.tasks = [
    { ...task, id: canceled, goal: "Collect notes" },
    { ...task, id: "aaaa8888-8888-4888-8888-888888888888", to: "lead", goal: "Lead review" },
  ];

  await page.setViewportSize({ width: 375, height: 800 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const workerActions = board.locator('[data-agent-card][data-focus-group="worker"] .controls button');
  await workerActions.first().waitFor();
  for (const width of [320, 1440]) {
    await page.setViewportSize({ width, height: 900 });
    const buttons = await workerActions.evaluateAll((nodes) => nodes.map((node) => {
      const { x, y, width, height, right } = node.getBoundingClientRect();
      const label = document.createRange();
      label.selectNodeContents(node);
      const row = node.closest(".controls").getBoundingClientRect();
      return { x, y, width, height, right, rowRight: row.right, labelFits: label.getBoundingClientRect().right <= right };
    }));
    const icons = await workerActions.evaluateAll((nodes) => nodes.map((node) => node.dataset.icon));
    // A card carries its terminal and Details; the agent's administration lives in its drawer.
    assert.deepEqual(icons, ["launch", "chevron-right"]);
    for (const button of buttons) {
      assert.equal(button.height, 29);
      assert(button.labelFits, `label fits at ${width}`);
      assert(button.right <= button.rowRight + 1, `actions stay in the row at ${width}`);
    }
    assert(buttons.every(({ y }) => y === buttons[0].y), `the actions share a row at ${width}`);
    assert(new Set(buttons.map(({ width }) => Math.round(width))).size > 1, "actions take their label's width");
    const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
    if (capture && width === 320) await board.screenshot({ path: join(capture, "browser-agent-participant-actions-phone.png") });
  }
  await page.setViewportSize({ width: 375, height: 800 });
  // The card shows that agent's work; focus stays on the card.
  const workerCard = board.getByRole("button", { name: "Show tasks for worker", exact: true });
  await workerCard.press("Enter");
  const chip = board.locator("#board-work-filter");
  await chip.getByText("Showing tasks for worker", { exact: true }).waitFor();
  assert.equal(await workerCard.getAttribute("aria-pressed"), "true");
  assert(await workerCard.evaluate((node) => node === document.activeElement));
  const leadTask = board.getByRole("button", { name: "Lead review", exact: true });
  assert.equal(await leadTask.count(), 0);
  await chip.getByRole("button", { name: "Show all", exact: true }).click();
  await leadTask.waitFor();
  assert.equal(await workerCard.getAttribute("aria-pressed"), "false");
  await page.setViewportSize({ width: 1440, height: 900 });
  await leadTask.click();
  const details = board.getByRole("region", { name: "Task details", exact: true });
  await details.getByRole("heading", { name: "Lead review", exact: true }).waitFor();
  // The drawer covers the work, so its cards leave the tab order until the drawer closes.
  assert(await board.locator("#board-columns").evaluate((node) => Boolean(node.closest("[inert]"))));
  await page.keyboard.press("Escape");
  await details.waitFor({ state: "hidden" });
  await workerCard.click();
  assert(await workerCard.evaluate((node) => node === document.activeElement));
  await leadTask.waitFor({ state: "detached" });
  await page.setViewportSize({ width: 375, height: 800 });
  await reviewTask(page, board, "Review notes").click();
  await board.getByRole("button", { name: "Reject task", exact: true }).click();
  await board.getByText("Task rejected.").waitFor();
  await board.getByRole("heading", { name: "Review notes" }).waitFor({ state: "hidden" });
  await board.getByRole("button", { name: "Collect notes", exact: true }).click();
  await page.setViewportSize({ width: 1440, height: 900 });
  await board.getByRole("button", { name: "Cancel task", exact: true }).click();
  const cancel = board.getByRole("region", { name: "Cancel task", exact: true });
  await cancel.getByText(/terminal process can continue/i).waitFor();
  assert(await board.locator("#board-columns").isVisible());
  await cancel.getByRole("button", { name: "Confirm cancellation", exact: true }).click();
  await board.getByText("Task canceled.").waitFor();
  await board.getByRole("button", { name: "Collect notes", exact: true }).waitFor({ state: "hidden" });
  // The agent drawer's More actions holds removal; while the agent is on the active goal it says why not.
  const reason = "Close the active goal before removing this agent.";
  const drawer = board.getByRole("dialog", { name: "Details", exact: true });
  await board.getByRole("button", { name: "Details · worker", exact: true }).click();
  const more = drawer.locator("#board-agent-more");
  await more.click();
  const remove = drawer.getByRole("menuitem", { name: "Remove from board", exact: true });
  assert(await remove.isDisabled());
  assert.equal(await remove.evaluate((node) =>
    document.getElementById(node.getAttribute("aria-describedby"))?.textContent), reason);
  assert(!calls.some(({ request }) => request.action === "agent.leave"));
  const activeGoal = state.plans.active;
  state.plans.active = null;
  const refreshFromEvents = () => page.evaluate(() => document.dispatchEvent(
    new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
  await refreshFromEvents();
  await drawer.getByText(reason, { exact: true }).waitFor({ state: "hidden" });
  await page.setViewportSize({ width: 320, height: 900 });
  await remove.focus();
  state.plans.active = activeGoal;
  await refreshFromEvents();
  await drawer.getByText(reason, { exact: true }).waitFor();
  // The disabled item gives focus back to the drawer.
  assert(await drawer.evaluate((node) => node.contains(document.activeElement)));
  state.plans.active = null;
  await refreshFromEvents();
  await drawer.getByText(reason, { exact: true }).waitFor({ state: "hidden" });
  // Removal asks first, and focus rests on the safe choice.
  await remove.click();
  const keep = drawer.getByRole("button", { name: "Keep", exact: true });
  await keep.waitFor();
  assert(await keep.evaluate((node) => node === document.activeElement));
  assert(await drawer.getByText("Remove worker from the board? It stops receiving tasks until it registers again.",
    { exact: true }).isVisible());
  assert(!calls.some(({ request }) => request.action === "agent.leave"));
  await keep.press("Enter");
  assert(await more.evaluate((node) => node === document.activeElement));
  await more.click();
  await remove.click();
  await drawer.getByRole("button", { name: "Remove worker", exact: true }).click();
  await board.getByText("worker removed from the board.").waitFor();
  await board.locator('[data-agent-card][data-focus-group="worker"]').waitFor({ state: "detached" });
  await drawer.waitFor({ state: "hidden" });

  await clickRefresh(board);
  await board.getByText("Board refreshed.", { exact: true }).waitFor();
  const lists = calls.filter(({ request }) => request.action === "agent.list");
  assert(lists.length >= 2);
  const rosterRequest = { action: "agent.list", workspace_id: fixture.workspace };
  assert.deepEqual(lists[0].request, rosterRequest);
  assert.deepEqual(lists.at(-1).request, rosterRequest);
  assert.deepEqual(calls.filter(({ request }) => ["agent.reject", "agent.cancel", "agent.leave"].includes(request.action)).map(({ request }) => request), [
    { action: "agent.reject", workspace_id: fixture.workspace, task: rejected },
    { action: "agent.cancel", workspace_id: fixture.workspace, from: "lead", task: canceled },
    { action: "agent.leave", workspace_id: fixture.workspace, name: "worker" },
  ]);
});

test("Agent Board reconnects a claimed assignment and confirms cancellation before drafting a replacement", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, calls, state } = await start(t, workspace);
  const longReference = "report," + "field".repeat(45) + ".log";
  const task = {
    id: "88888888-8888-4888-8888-888888888888", from: "lead", to: "worker",
    goal: "Recover the old assignment", done_when: "Save the log",
    artifacts: [" report.log ", "reports/line\r\nnotes.log", longReference], claimed: true,
  };
  state.board.orchestrator = "lead";
  state.board.participants = [
    { name: "lead", pane: fixture.pane, online: true },
    { name: "worker", pane: replacementPane, online: false },
  ];
  state.board.tasks = [task];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Reconnect participant · worker", exact: true }).click();
  const reconnect = board.getByRole("region", { name: "Reconnect participant", exact: true });
  await assertResponsiveBoardFields(page, reconnect, ["Replacement Agent terminal"]);
  await reconnect.getByLabel("Replacement Agent terminal").selectOption(secondPane);
  await reconnect.getByRole("button", { name: "Reconnect participant", exact: true }).click();
  await board.getByText("Agent reconnected.", { exact: true }).waitFor();
  await board.getByRole("button", { name: task.goal, exact: true }).click();
  await board.getByRole("button", { name: "Report result", exact: true }).click();
  const report = board.getByRole("region", { name: "Report result", exact: true });
  await report.getByRole("radio", { name: "Blocked", exact: true }).check();
  await report.getByLabel("Result").fill("Needs maintainer input");
  await report.getByRole("button", { name: "Save task outcome" }).click();
  await board.getByText("Task finished.", { exact: true }).waitFor();
  assert(calls.some(({ request }) => request.action === "agent.finish" && request.task === task.id && request.outcome === "blocked"));

  state.workspace = { ...workspace, panes: workspace.panes.filter(({ id }) => id !== secondPane) };
  // A queued task of an offline agent can be redispatched; a claimed one only cancelled.
  state.board.tasks = [{ ...task, id: "99999999-9999-4999-8999-999999999999", goal: "Redispatch offline", claimed: false }];
  await clickRefresh(board);
  await board.getByRole("button", { name: "Redispatch offline", exact: true }).click();
  await board.getByRole("button", { name: "Cancel task", exact: true }).waitFor();
  await board.getByRole("button", { name: "Redispatch…", exact: true }).click();
  const cancel = board.getByRole("region", { name: "Cancel and redispatch", exact: true });
  await cancel.getByText(/terminal process can continue/i).waitFor();
  const cancelBrief = cancel.locator(".board-brief");
  assert.deepEqual(await cancelBrief.getByRole("listitem").allTextContents(), task.artifacts);
  assert(await cancelBrief.evaluate((node) => node.scrollWidth <= node.clientWidth));
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  assert(!calls.some(({ request }) => request.action === "agent.cancel"));
  let failNextBoard = false;
  state.agentBeforeRequest = (request) => {
    if (failNextBoard && request.action === "agent.board") {
      failNextBoard = false;
      return "Fixture refresh failure";
    }
  };
  state.agentAfterRequest = (request) => {
    if (request.action === "agent.cancel") failNextBoard = true;
  };
  await cancel.getByRole("button", { name: "Confirm cancellation", exact: true }).click();
  await board.getByText(/Task canceled. The board could not refresh/).waitFor();
  assert.equal(state.board.tasks.length, 0);
  const draft = board.getByRole("region", { name: "Propose task", exact: true });
  assert.equal(await draft.getByLabel("Goal").inputValue(), "Redispatch offline");
  assert.equal(await draft.getByLabel("Done when").inputValue(), task.done_when);
  assert.equal(await draft.getByLabel(/Artifact references/).inputValue(), ` report.log \nreports/line\nnotes.log\n${longReference}`);
  assert.equal(await draft.getByLabel("Recipient").inputValue(), "");
  await draft.getByLabel("Recipient").selectOption("lead");
  await draft.getByRole("button", { name: "Propose task", exact: true }).click();
  await draft.getByText(/Refresh board and check the latest state/).waitFor();
  assert(!calls.some(({ request }) => request.action === "agent.dispatch"));

  state.board.mode = "auto_start";
  await clickRefresh(board);
  const direct = board.getByRole("region", { name: "Dispatch task", exact: true });
  await direct.getByText(/queues work for the recipient to claim/).waitFor();
  await direct.getByRole("button", { name: "Dispatch task", exact: true }).click();
  await direct.getByText(/approval policy changed/).waitFor();
  assert.equal(await direct.getByLabel("Goal").inputValue(), "Redispatch offline");
  await direct.getByRole("button", { name: "Dispatch task", exact: true }).click();
  await board.getByText(/Task dispatched. The recipient can now claim it/).waitFor();
  assert.equal(calls.filter(({ request }) => request.action === "agent.cancel").length, 1);
  assert.equal(state.board.tasks[0].claimed, false);
  assert.deepEqual(state.board.tasks[0].artifacts, task.artifacts);
});

for (const [prior, current, priorLabel, currentLabel] of [
  ["require_approval", "auto_start", "Propose task", "Dispatch task"],
  ["auto_start", "require_approval", "Dispatch task", "Propose task"],
]) {
  test(`Agent Board checked dispatch preserves the draft when policy changes from ${prior}`, async (t) => {
    const { page, state, calls } = await start(t);
    state.checkedDispatch = true;
    state.board.mode = prior;
    state.board.orchestrator = "lead";
    state.board.participants = [{ name: "lead", pane: fixture.pane, online: true }];
    let changeMode = true;
    state.agentBeforeRequest = ({ action }) => {
      if (changeMode && (action === "agent.dispatch" || action === "agent.dispatch_checked")) {
        state.board.mode = current;
        changeMode = false;
      }
    };

    await page.getByRole("button", { name: "Agent Board", exact: true }).click();
    const board = page.getByRole("region", { name: "Agent Board", exact: true });
    await board.getByRole("button", { name: priorLabel, exact: true }).click();
    const draft = board.locator("#board-operation");
    await draft.getByLabel("Recipient").selectOption("lead");
    await draft.getByLabel("Goal", { exact: true }).fill("Inspect the reviewed change");
    await draft.getByLabel("Done when").fill("Record the result");
    await draft.getByRole("button", { name: priorLabel, exact: true }).click();
    await draft.getByText("The approval policy changed. Review the draft and submit again.", { exact: true }).waitFor({ timeout: 3000 });
    const retry = draft.getByRole("button", { name: currentLabel, exact: true });
    await retry.waitFor();
    assert.equal(await draft.getByLabel("Goal", { exact: true }).inputValue(), "Inspect the reviewed change");
    assert.equal(await draft.getByLabel("Done when").inputValue(), "Record the result");
    assert.equal(await draft.getByLabel("Recipient").inputValue(), "lead");
    assert.equal(state.board.tasks.length + state.board.proposals.length, 0);

    await retry.click();
    await draft.waitFor({ state: "hidden", timeout: 3000 });
    assert.equal(state.board[current === "auto_start" ? "tasks" : "proposals"].length, 1);
    const dispatches = calls.map(({ request }) => request).filter(({ action }) => action.startsWith("agent.dispatch"));
    assert.deepEqual(dispatches.map(({ action, expected_mode }) => [action, expected_mode]), [
      ["agent.dispatch_checked", prior], ["agent.dispatch_checked", current],
    ]);
  });
}

test("Agent Board uses the shared workspace and fills its task area", async (t) => {
  const { page, state } = await start(t, userWorkspace);
  state.board.tasks = [{
    id: "88888888-8888-4888-8888-888888888888", from: "lead", to: "reviewer",
    goal: "Queue an assignment", done_when: "Check the output", artifacts: [], claimed: false,
  }];
  await page.setViewportSize({ width: 1680, height: 900 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  assert(await page.locator(".topbar").isVisible());
  assert(await page.getByRole("navigation", { name: "Workspaces", exact: true }).isVisible());
  const views = page.getByRole("navigation", { name: "Workspace views" });
  assert.equal(await views.getByRole("button", { name: "Agent Board", exact: true }).getAttribute("aria-current"), "page");
  const [workbench, surface] = await Promise.all([page.locator("#workbench").boundingBox(), board.boundingBox()]);
  assert(surface.width > workbench.width - 32);
  assert(surface.y + surface.height >= workbench.y + workbench.height - 16);
  const lanes = board.locator("[data-work-column]");
  await lanes.first().getByRole("button", { name: "Queue an assignment", exact: true }).waitFor();
  const bounds = await lanes.evaluateAll((nodes) => nodes.map((node) => node.getBoundingClientRect().toJSON()));
  // Queued, In progress and Done sit side by side, each with room for its cards.
  assert.equal(bounds.length, 3);
  assert(bounds.every(({ height, y }) => height >= 120 && y === bounds[0].y), JSON.stringify(bounds));
  await page.setViewportSize({ width: 375, height: 640 });
  const rail = page.getByRole("button", { name: "Workspaces", exact: true });
  await page.waitForFunction(() => document.getElementById("toggle-workspaces").getAttribute("aria-expanded") === "false");
  await rail.click();
  await rail.press("Escape");
  assert(await board.isVisible());
  assert(await page.getByRole("navigation", { name: "Workspaces", exact: true }).isVisible());
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await views.getByRole("button", { name: "Terminals", exact: true }).click();
  assert(await board.isHidden());
  assert.equal(await views.getByRole("button", { name: "Terminals", exact: true }).getAttribute("aria-current"), "page");
});

test("Agent Board sizes its drawer within the shared workspace", async (t) => {
  const { page, state, errors } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.widgets = [{
      id: "board-health", name: "Board health", pinned: true,
      definition: { sources: [], display: { style: "badge" }, rules: [], actions: [] },
    }];
  });
  const proposal = {
    id: "88888888-8888-4888-8888-888888888888", from: "lead", to: "lead",
    goal: "Review the readiness probe", done_when: "Confirm the outcome", artifacts: [], claimed: false,
  };
  state.board.orchestrator = "lead";
  state.board.participants = [{ name: "lead", pane: fixture.pane, online: true }];
  state.board.proposals = [proposal];
  await page.setViewportSize({ width: 1440, height: 900 });
  const terminal = page.getByRole("textbox", { name: "Interactive terminal" });
  const widgets = page.locator("#pinned-widgets");
  await widgets.waitFor();
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const heading = board.getByRole("heading", { name: "Agent Board", exact: true });
  await heading.waitFor();
  assert(await heading.evaluate((node) => node === document.activeElement));
  const stylesheets = await page.evaluate(() => Array.from(document.styleSheets)
    .filter((sheet) => sheet.href).map((sheet) => new URL(sheet.href).pathname));
  assert(stylesheets.includes("/workbench.css"));
  assert(stylesheets.indexOf("/workbench-agent-board.css") > stylesheets.indexOf("/workbench.css"));
  // The workspace rail and header remain visible while terminal-specific surfaces are hidden.
  for (const selector of [".topbar", ".rail"]) assert(await page.locator(selector).isVisible());
  for (const selector of ["#pinned-widgets", "#terminals-view"]) assert(await page.locator(selector).isHidden());
  const viewTabs = page.getByRole("navigation", { name: "Workspace views" });
  const terminals = viewTabs.getByRole("button", { name: "Terminals", exact: true });
  assert((await terminals.boundingBox()).y < (await heading.boundingBox()).y);
  assert.equal(await viewTabs.getByRole("button", { name: "Agent Board", exact: true }).getAttribute("aria-current"), "page");
  for (const name of ["Propose task", "New goal"]) {
    const action = board.getByRole("button", { name, exact: true });
    await action.waitFor();
    const { width, height } = await action.boundingBox();
    assert.deepEqual([width, height], [130, 29]);
  }
  const inspect = reviewTask(page, board, proposal.goal);
  await inspect.click();
  const details = board.getByRole("region", { name: "Task details", exact: true });
  const drawer = board.getByRole("dialog", { name: "Details", exact: true });
  // The drawer covers 58% of the board from its end, over Work and Conversation, beside Team.
  const split = async () => {
    const [frame, panel, team] = await Promise.all([board.boundingBox(), drawer.boundingBox(),
      board.getByRole("region", { name: "Team", exact: true }).boundingBox()]);
    assert(team, "Team stays beside the drawer");
    assert(Math.abs(panel.x + panel.width - (frame.x + frame.width - 24)) <= 1);
    assert(Math.abs(panel.width - (frame.width - 48) * .58) <= 1);
    assert(panel.x > team.x + team.width);
    assert(await details.isVisible());
  };
  await split();
  assert.equal(await inspect.getAttribute("aria-current"), "true");
  await page.setViewportSize({ width: 1060, height: 720 });
  assert(await inspect.isHidden());
  await page.getByRole("button", { name: "Workspaces", exact: true }).click();
  await split();
  await page.getByRole("button", { name: "Workspaces", exact: true }).click();
  assert(await inspect.isHidden());
  await details.getByRole("button", { name: "Close", exact: true }).focus();
  await page.keyboard.press("Escape");
  assert(await inspect.evaluate((node) => node === document.activeElement));
  for (const width of [320, 375, 420]) {
    await page.setViewportSize({ width, height: 720 });
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  }
  await page.keyboard.press("Escape");
  assert(await terminal.evaluate((node) => node === document.activeElement));
  assert(await page.locator(".topbar").isVisible());
  await widgets.waitFor();
  assert.deepEqual(errors, []);
});

test("Agent Board opens the goal drawer and returns to the work", async (t) => {
  const { page, state, calls } = await start(t, userWorkspace, undefined, { deviceScaleFactor: 1.5 });
  state.board.orchestrator = "lead";
  state.board.participants = [{ name: "lead", pane: fixture.pane, online: true }];
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 320, height: 780 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const plans = goalLineButton(board);
  const columns = board.locator("#board-columns");
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  const goal = board.getByRole("button", { name: "New goal", exact: true });
  await goal.waitFor();
  const assertPlanGap = async () => {
    // With no goals yet, the work columns follow the Work heading at the region's gap.
    const work = board.getByRole("heading", { name: "Work", exact: true });
    await Promise.all([work.waitFor(), columns.waitFor()]);
    const [plansBox, sectionBox] = await Promise.all([work.boundingBox(), columns.boundingBox()]);
    assert(plansBox && sectionBox, "Work and its columns must have visible bounds");
    assert.equal(sectionBox.y - plansBox.y - plansBox.height, 8);
  };
  await assertPlanGap();
  await page.setViewportSize({ width: 940, height: 780 });
  await assertPlanGap();
  await page.setViewportSize({ width: 320, height: 780 });
  const actions = board.locator("#board-header-actions button:visible");
  const assertHeaderActions = async (targetHeight) => {
    const geometry = await actions.evaluateAll((buttons) => buttons.map((button) => {
      const rect = button.getBoundingClientRect();
      const range = document.createRange();
      range.selectNodeContents(button);
      const face = getComputedStyle(button, "::after");
      const faceHeight = face.content === "none" ? rect.height :
        parseFloat(face.height) + parseFloat(face.borderTopWidth) + parseFloat(face.borderBottomWidth);
      return { top: rect.top, left: rect.left, right: rect.right, width: rect.width, height: rect.height, faceHeight,
        text: range.getClientRects().length };
    }));
    assert.equal(geometry.length, 3);
    assert(geometry.every(({ right, height, faceHeight }) =>
      right <= 312 && height === targetHeight && faceHeight === 29), JSON.stringify(geometry));
    // Propose task and New goal share the row evenly; More actions, holding Refresh board and the
    // team actions, follows with its label.
    assert.equal(geometry[1].top, geometry[0].top, JSON.stringify(geometry));
    assert(geometry.slice(0, 2).every(({ text, width }) =>
      text === 1 && width >= 110 && Math.abs(width - geometry[0].width) < 1));
    assert.equal(geometry[2].text, 1, "More actions shows its label");
    // More actions ends the header's actions: after Propose task and New goal, never before them,
    // and when it shares their row it sits to their right. At 320 px it wraps to a row below.
    const [, second, more] = geometry;
    assert(more.top > second.top || more.left >= second.right - 0.5, JSON.stringify(geometry));
  };
  await assertHeaderActions(29);
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  await assertHeaderActions(44);
  if (capture) {
    await page.mouse.move(0, 0);
    await page.screenshot({ path: join(capture, "browser-agent-board-header-phone.png") });
  }
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: false });
  await cdp.detach();
  await plans.focus();
  await page.keyboard.press("Enter");
  await board.getByText("No goals yet.", { exact: true }).waitFor();
  await board.getByRole("heading", { name: "Goals", exact: true }).waitFor();
  const drawer = board.getByRole("dialog", { name: "Details", exact: true });
  const back = drawer.getByRole("button", { name: "Close", exact: true });
  assert.equal(await back.evaluate((node) => node === document.activeElement), true);
  // On a phone the drawer takes the whole board.
  assert.equal(await columns.isVisible(), false);
  const planRefresh = board.getByRole("button", { name: "More actions", exact: true });
  await planRefresh.press("Tab");
  await page.keyboard.press("Shift+Tab");
  // Its label stays inside the workbench and inside the button.
  assert(await planRefresh.evaluate((node) => {
    const text = document.createRange();
    text.selectNodeContents(node);
    const bounds = node.getBoundingClientRect();
    const workbench = node.closest("main").getBoundingClientRect();
    return bounds.left >= workbench.left && bounds.right <= workbench.right &&
      text.getBoundingClientRect().right <= bounds.right;
  }));
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  if (capture) {
    await page.setViewportSize({ width: 960, height: 600 });
    await page.screenshot({ path: join(capture, "browser-agent-board-plans-empty.png") });
    let releasePlanRead;
    const planRead = new Promise((resolve) => { releasePlanRead = resolve; });
    t.after(releasePlanRead);
    state.afterPlanRead = () => planRead;
    await board.locator("#reload-board").evaluate((button) => button.click());
    await board.getByText("Refreshing board…", { exact: true }).waitFor();
    assert.equal(await board.getByText("Board refreshed.", { exact: true }).count(), 0);
    releasePlanRead();
    state.afterPlanRead = null;
    await board.getByText("Board refreshed.", { exact: true }).waitFor();
    await page.screenshot({ path: join(capture, "browser-agent-board-plans-feedback.png") });
    await page.setViewportSize({ width: 320, height: 780 });
  }

  state.plans.history = Array.from({ length: 16 }, (_, index) => ({
    id: "88888888-8888-4888-8888-" + String(index).padStart(12, "0"), lead: "lead", team: [],
    goal: "Verify rollout " + (index + 1), status: "completed", revision: 1, tasks: [],
  }));
  await clickRefresh(board);
  const last = board.getByRole("heading", { name: "Verify rollout 16", exact: true });
  await last.scrollIntoViewIfNeeded();
  const viewport = board.locator("#board-drawer-body");
  assert(await viewport.evaluate((node) => node.scrollTop > 0));
  // Close stays in the fixed header above the scrolled body.
  const frame = await viewport.boundingBox();
  const backBounds = await back.boundingBox();
  assert(backBounds.y >= 0 && backBounds.y + backBounds.height <= frame.y);
  await page.keyboard.press("Escape");
  assert.equal(await back.count(), 0);
  assert.equal(await plans.evaluate((node) => node === document.activeElement), true);
  assert(await columns.isVisible());
  // The goals stay in the goal drawer: Work has no plan history of its own.
  assert.equal(await board.getByRole("button", { name: "Plan history", exact: true }).count(), 0);

  state.board.tasks = [{
    id: "99999999-9999-4999-8999-999999999999", from: "lead", to: "lead",
    goal: "Review evidence", done_when: "Rollout is verified", artifacts: [], claimed: false,
  }];
  let releaseClaim;
  const claimPending = new Promise((resolve) => { releaseClaim = resolve; });
  t.after(() => releaseClaim());
  state.agentAfterRequest = ({ action }) => action === "agent.claim" ? claimPending : undefined;
  await clickRefresh(board);
  await board.locator('[data-agent-card][data-focus-group="lead"]')
    .getByRole("button", { name: "Details · lead", exact: true }).click();
  await board.getByRole("region", { name: "lead", exact: true })
    .getByRole("button", { name: "Claim next", exact: true }).click();
  await poll(() => calls.some(({ request }) => request.action === "agent.claim"));
  await plans.click();
  releaseClaim();
  await board.getByText("Claimed Review evidence.", { exact: true }).waitFor();
  await page.waitForFunction(() => !document.getElementById("board-operation-submit").hasAttribute("aria-disabled"));
  assert.equal(await back.evaluate((node) => node === document.activeElement), true);
  assert.equal(await board.getByRole("region", { name: "Task details", exact: true }).isVisible(), false);
});

test("New goal keeps Create goal under its fields while long fields scroll", async (t) => {
  const { page } = await start(t, userWorkspace, (_, state) => {
    state.board.orchestrator = "lead";
    state.board.participants = [
      { name: "lead", pane: fixture.pane, online: true },
      ...Array.from({ length: 28 }, (_, index) => ({
        name: `Teammate ${index + 1}`,
        pane: "44444444-4444-4444-8444-" + String(index + 1).padStart(12, "0"),
        online: true,
      })),
    ];
  });
  await page.setViewportSize({ width: 1020, height: 480 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "New goal", exact: true }).click();
  const draft = board.getByRole("region", { name: "New goal", exact: true });
  const fields = draft.locator("#board-operation-fields");
  const back = draft.locator("#board-operation-back");
  const offset = () => fields.evaluate((node) => node.scrollTop);
  assert(await fields.evaluate((node) => node.scrollHeight > 2 * node.clientHeight));
  await back.press("PageDown");
  assert(await offset() > 0);
  await back.press("End");
  assert(await fields.evaluate((node) => node.scrollTop + node.clientHeight >= node.scrollHeight - 1));
  await back.press("Home");
  assert.equal(await offset(), 0);
  assert(await back.evaluate((node) => node === document.activeElement));
  // Create goal sits directly under the scrolling fields and stays in view.
  const create = draft.getByRole("button", { name: "Create goal", exact: true });
  const [list, button] = [await fields.boundingBox(), await create.boundingBox()];
  assert(button.y >= list.y + list.height - 1, "Create goal follows the fields");
  assert(button.y + button.height <= 480, "Create goal stays in view");
  const goal = draft.locator("#plan-goal");
  await goal.fill("Review the release");
  await goal.press("Home");
  assert.equal(await goal.evaluate((node) => node.selectionStart), 0);
  await goal.press("End");
  assert.equal(await goal.evaluate((node) => node.selectionStart), "Review the release".length);
  assert.equal(await offset(), 0);
});

test("Agent Board goal drafts show the selection while editing in place", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page } = await start(t, workspace, (_, state) => {
    state.board.orchestrator = "lead";
    state.board.participants = [
      { name: "lead", pane: fixture.pane, online: true },
      { name: "reviewer", pane: secondPane, online: true },
    ];
    const task = (index, goal, to, claimed = false) => ({
      id: "88888888-8888-4888-8888-" + String(index).padStart(12, "0"),
      from: "lead", to, goal, done_when: "Check the release.", artifacts: [], claimed,
    });
    state.board.proposals = [
      task(1, "Check the release notes", "lead"),
      task(2, "Review deployment notes", "reviewer"),
      task(3, "Review deployment notes", "lead"),
      task(4, "Review the full release log", "reviewer"),
    ];
    state.board.tasks = [
      task(5, "Check service restart handling", "reviewer"),
      task(6, "Review the readiness endpoint", "reviewer", true),
    ];
  }, { deviceScaleFactor: 1.5 });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 1020, height: 600 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "New goal", exact: true }).click();
  const draft = board.getByRole("region", { name: "New goal", exact: true });
  const teammate = draft.getByRole("checkbox", { name: "reviewer", exact: true });
  assert(await teammate.isChecked());
  const indicator = () => teammate.evaluate((node) => {
    const style = getComputedStyle(node);
    const check = getComputedStyle(node, "::before");
    return {
      appearance: style.appearance, size: [node.offsetWidth, node.offsetHeight],
      outline: style.outlineStyle, check: check.maskImage.includes("/workbench-icons/check.svg"),
      border: style.borderColor, fill: style.backgroundColor,
    };
  });
  const selected = await indicator();
  assert.equal(selected.appearance, "none");
  assert.deepEqual(selected.size, [14, 14]);
  assert(selected.check && selected.border !== selected.fill);
  await teammate.press("Space");
  assert(!(await teammate.isChecked()));
  assert.equal((await indicator()).outline, "none");
  assert(await teammate.evaluate((node) => getComputedStyle(node.parentElement).textDecorationLine === "underline"));
  await teammate.press("Space");
  assert(await teammate.isChecked());
  await page.emulateMedia({ forcedColors: "active" });
  assert.equal((await indicator()).appearance, "auto");
  await page.emulateMedia({ forcedColors: "none" });
  const goal = draft.getByLabel("Goal", { exact: true });
  const backButton = draft.getByRole("button", { name: "Back", exact: true });
  const title = draft.getByRole("heading", { name: "New goal", exact: true });
  const createButton = draft.getByRole("button", { name: "Create goal", exact: true });
  for (const [control, icon] of [[backButton, "chevron-left"], [title, "add"], [createButton, "add"]]) {
    assert(await control.evaluate((node, id) =>
      getComputedStyle(node, "::before").maskImage.includes(`/workbench-icons/${id}.svg`), icon));
  }
  const [back, heading, create] = await Promise.all([
    backButton.boundingBox(), title.boundingBox(), createButton.boundingBox(),
  ]);
  assert(Math.abs(back.y - heading.y) < 14, "Back should stay beside the draft heading");
  const draftBox = await draft.boundingBox();
  assert(draftBox.y + draftBox.height - create.y - create.height <= 20, "Create goal should sit at the bottom of the draft");
  assert(create.y + create.height <= 600);
  const goalLabel = await draft.locator('label[for="plan-goal"]').boundingBox();
  const goalField = await goal.boundingBox();
  assert.equal(goalLabel.y, goalField.y, "Goal caption and input should share a row");
  const lead = draft.getByLabel("Lead", { exact: true });
  assert.deepEqual([goalField.height, (await lead.boundingBox()).height], [34, 34]);
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  assert.deepEqual([(await goal.boundingBox()).height, (await lead.boundingBox()).height], [44, 44]);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: false });
  await cdp.detach();
  await goal.fill("Review the platform build");
  await goal.press("Home");
  for (let i = 0; i < 6; i++) await goal.press("Shift+ArrowRight");
  assert.deepEqual(await goal.evaluate((node) => [node.selectionStart, node.selectionEnd]), [0, 6]);
  await page.keyboard.insertText("Verify");
  assert.equal(await goal.inputValue(), "Verify the platform build");

  const notice = page.getByTestId("workbench-status");
  await notice.evaluate((node) => { node.textContent = "Workspace settings saved."; });
  const noticeBounds = await notice.boundingBox();
  assert(noticeBounds.y + noticeBounds.height <= create.y, "Notices should clear Create goal");
  await notice.evaluate((node) => { node.textContent = ""; });

  await page.setViewportSize({ width: 1020, height: 220 });
  const taskList = board.locator("#board-work");
  const taskScroll = await taskList.evaluate((node) => node.scrollTop);
  const fields = draft.locator("#board-operation-fields");
  await draft.getByRole("checkbox", { name: "reviewer", exact: true }).scrollIntoViewIfNeeded();
  assert(await fields.evaluate((node) => node.scrollTop > 0));
  assert.equal(await taskList.evaluate((node) => node.scrollTop), taskScroll);
  const footer = await draft.getByRole("button", { name: "Create goal", exact: true }).boundingBox();
  assert(footer.y + footer.height <= 220);

  await page.setViewportSize({ width: 320, height: 240 });
  await draft.getByRole("checkbox", { name: "reviewer", exact: true }).scrollIntoViewIfNeeded();
  const mobileBack = await draft.getByRole("button", { name: "Back", exact: true }).boundingBox();
  assert(mobileBack.height === 29 && mobileBack.y >= 0 && mobileBack.y + mobileBack.height <= 240);

  await page.setViewportSize({ width: 1200, height: 600 });
  // The goal drawer comes to the front of the draft and keeps it; closing it shows the draft again.
  const goalLine = goalLineButton(board);
  await goalLine.click();
  const plansBack = board.locator("#board-plan-overview");
  assert(await plansBack.isVisible());
  assert.equal(await draft.isVisible(), false);
  assert.equal(await board.locator("#plan-goal").inputValue(), "Verify the platform build");
  await plansBack.click();
  assert(await draft.isVisible());
  assert.equal(await goal.inputValue(), "Verify the platform build");
  assert.equal(await goalLine.evaluate((node) => node === document.activeElement), true);
  await goalLine.click();
  await page.keyboard.press("Escape");
  assert(await draft.isVisible());
  assert.equal(await goalLine.evaluate((node) => node === document.activeElement), true);
  await page.keyboard.press("Escape");
  assert.equal(await draft.isVisible(), false);
  // New goal stays in the header, so focus returns to the control that opened the draft.
  const newGoal = board.locator("#board-new-goal");
  assert.equal(await newGoal.evaluate((node) => node === document.activeElement), true);
});

test("Agent Board scrolls the work independently of its drawer", async (t) => {
  const { page, state } = await start(t, userWorkspace, undefined, { ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.emulateMedia({ colorScheme: "dark" });
  state.board.proposals = Array.from({ length: 18 }, (_, i) => ({
    id: "88888888-8888-4888-8888-" + String(i).padStart(12, "0"), from: "lead", to: "reviewer",
    goal: "Review change " + (i + 1), done_when: "Check the release." + " Check the log.".repeat(80),
    artifacts: [], claimed: false,
  }));
  await page.setViewportSize({ width: 375, height: 480 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  // Needs you shows three decisions, then Show all; shown in full, the rest scroll inside the band.
  const list = board.locator("#board-attention-list");
  await board.getByRole("button", { name: /^Show all \d+$/ }).click();
  const last = reviewTask(page, board, "Review change 18");
  await last.scrollIntoViewIfNeeded();
  assert(await list.evaluate((node) => node.scrollTop > 0));
  assert.equal(await list.getByRole("button", { name: /^(Previous|Next)$/ }).count(), 0);
  await page.setViewportSize({ width: 1200, height: 620 });
  await last.scrollIntoViewIfNeeded();
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-agent-board-work-scroll.png") });
  await last.click();
  const inspector = board.getByRole("region", { name: "Task details", exact: true });
  const drawer = board.locator("#board-drawer-body");
  const before = await list.evaluate((node) => node.scrollTop);
  await inspector.getByText(/Check the log/).evaluate((node) => node.closest("#board-drawer-body").scrollTo(0, 1e6));
  assert(await drawer.evaluate((node) => node.scrollTop > 0));
  assert.equal(await list.evaluate((node) => node.scrollTop), before);
  // Home from the drawer scrolls the drawer; the decisions it covers keep their offset.
  await inspector.getByRole("button", { name: "Close", exact: true }).press("Home");
  assert.equal(await drawer.evaluate((node) => node.scrollTop), 0);
  assert.equal(await list.evaluate((node) => node.scrollTop), before);
  await inspector.getByRole("button", { name: "Close", exact: true }).click();
  assert(await last.evaluate((node) => node === document.activeElement));
  await last.press("Home");
  assert.equal(await list.evaluate((node) => node.scrollTop), 0);
});

test("Agent Board keeps the drawer footer visible while reading a long task brief", async (t) => {
  const { page, state } = await start(t, userWorkspace, undefined,
    { deviceScaleFactor: 1.5, ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.emulateMedia({ colorScheme: "dark" });
  const task = {
    id: "88888888-8888-4888-8888-888888888888", from: "lead", to: "reviewer",
    goal: "Review the full release log", done_when: "Check each deployment note in the release log. ".repeat(35),
    artifacts: ["tests/report.txt"], claimed: false,
  };
  state.board.participants = ["lead", "reviewer"].map((name, i) => ({
    name, pane: i ? secondPane : fixture.pane, online: true,
  }));
  state.board.orchestrator = "lead";
  state.board.proposals = [task];
  await page.setViewportSize({ width: 376, height: 480 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const opener = reviewTask(page, board, task.goal);
  await opener.waitFor();
  // On a compact board Refresh board waits in More actions, labelled as the native header labels it.
  const more = board.getByRole("button", { name: "More actions", exact: true });
  assert.equal((await more.innerText()).trim(), "More actions", "compact More actions shows its label");
  await more.press("Tab");
  await page.keyboard.press("Shift+Tab");
  assert(await more.evaluate((button) => button.matches(":focus-visible")));
  await clickRefresh(board);
  await board.getByText("Board refreshed.", { exact: true }).waitFor();
  await opener.click();
  const actionCenters = await board.locator("#board-header-actions button:visible").evaluateAll((buttons) =>
    buttons.map((button) => {
      const bounds = button.getBoundingClientRect();
      return bounds.y + bounds.height / 2;
    }));
  assert.equal(actionCenters.length, 3);
  assert(Math.max(...actionCenters) - Math.min(...actionCenters) < 1, "compact board actions share one line when they fit");
  const details = board.getByRole("region", { name: "Task details", exact: true });
  const body = board.locator("#board-drawer-body");
  const back = details.getByRole("button", { name: "Close", exact: true });
  const footer = details.locator("#board-drawer-footer");
  await details.getByText(/Check each deployment note/).waitFor();
  assert(await details.getByRole("listitem").filter({ hasText: "tests/report.txt" }).isVisible());
  // The decisions wrap inside the drawer; the primary one ends the last row.
  const decisions = ["Cancel task", "Redispatch…", "Reject task", "Approve task"]
    .map((name) => footer.getByRole("button", { name, exact: true }));
  const assertFooter = async (targetHeight) => {
    const drawerBox = await board.locator("#board-drawer").boundingBox();
    const boxes = await Promise.all(decisions.map((control) => control.boundingBox()));
    for (const box of boxes) {
      assert(box.x >= drawerBox.x - 0.5 && box.x + box.width <= drawerBox.x + drawerBox.width + 0.5, JSON.stringify(boxes));
      assert.equal(box.height, targetHeight);
    }
    const approve = boxes.at(-1);
    assert(boxes.every((box) => box.y <= approve.y), "Approve task sits in the last row");
  };
  await page.setViewportSize({ width: 320, height: 480 });
  await assertFooter(29);
  assert.equal(await decisions[1].getAttribute("data-icon"), "forward");
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  await assertFooter(44);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: false });
  await cdp.detach();
  await page.setViewportSize({ width: 376, height: 480 });
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  // Where the window has room, the brief scrolls between the fixed header and footer.
  await page.setViewportSize({ width: 1320, height: 680 });
  const footerTop = async () => (await footer.boundingBox()).y;
  let backTop = (await back.boundingBox()).y;
  let bottom = await footerTop();
  await back.focus();
  await page.keyboard.press("End");
  assert(await body.evaluate((node) => node.scrollTop > 0 && node.scrollHeight - node.clientHeight - node.scrollTop < 1));
  assert(await back.evaluate((node) => node === document.activeElement));
  assert.equal((await back.boundingBox()).y, backTop);
  assert(Math.abs(await footerTop() - bottom) < 1);
  await page.keyboard.press("Home");
  assert.equal(await body.evaluate((node) => node.scrollTop), 0);
  // A short window scrolls the drawer as one and keeps only the footer in place.
  await page.setViewportSize({ width: 376, height: 480 });
  // The header lays its actions out again after the resize (More actions takes the later ones):
  // measure once that has settled.
  await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  const scroller = board.locator("#board-drawer");
  bottom = await footerTop();
  await page.keyboard.press("End");
  assert(await scroller.evaluate((node) => node.scrollTop > 0 && node.scrollHeight - node.clientHeight - node.scrollTop < 1));
  assert(await back.evaluate((node) => node === document.activeElement));
  assert(Math.abs(await footerTop() - bottom) < 1);
  await page.keyboard.press("Home");
  assert.equal(await scroller.evaluate((node) => node.scrollTop), 0);
  backTop = (await back.boundingBox()).y;
  const inlineBounds = await scroller.boundingBox();
  await page.mouse.move(inlineBounds.x + inlineBounds.width / 2, inlineBounds.y + inlineBounds.height / 3);
  await page.mouse.wheel(0, 24);
  await page.waitForFunction(() => document.getElementById("board-drawer").scrollTop > 0);
  assert(Math.abs(await footerTop() - bottom) < 1);
  if (capture) await page.screenshot({ path: join(capture, "browser-agent-board-drawer-partial.png") });
  // The page scrolls to a drawer that ends below the window; its decision is then in reach.
  const approve = decisions.at(-1);
  await approve.scrollIntoViewIfNeeded();
  const bounds = await approve.boundingBox();
  assert(bounds.y >= 0 && bounds.y + bounds.height <= 480);
  assert(await approve.evaluate((node) => {
    const rect = node.getBoundingClientRect();
    return node.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
  }));
  await back.click();
  await details.waitFor({ state: "hidden" });
  assert(await opener.evaluate((node) => node === document.activeElement));
  for (const [width, height] of [[376, 194], [744, 320]]) {
    await page.setViewportSize({ width, height });
    await opener.click();
    await back.scrollIntoViewIfNeeded();
    const shortBack = await back.boundingBox();
    assert(shortBack.y >= 0 && shortBack.y + shortBack.height <= height, `Close fits at ${width}×${height}: ${JSON.stringify(shortBack)}`);
    assert(await back.evaluate((node) => {
      const { x, y, width, height } = node.getBoundingClientRect();
      return node.contains(document.elementFromPoint(x + width / 2, y + height / 2));
    }), `Close remains clickable at ${width}×${height}`);
    await back.click();
    await details.waitFor({ state: "hidden" });
  }
});

test("Agent Board work cards identify agents when goals match", async (t) => {
  const { page, state } = await start(t);
  await page.emulateMedia({ colorScheme: "dark" });
  const goal = "Review deployment notes";
  const participants = ["reviewer", "lead"];
  state.board.participants = participants.map((name, i) => ({
    name, pane: i ? secondPane : fixture.pane, online: true,
  }));
  state.board.orchestrator = "lead";
  state.board.tasks = participants.map((to, i) => ({
    id: i ? "88888888-8888-4888-8888-888888888888" : "99999999-9999-4999-8999-999999999999",
    from: "lead", to, goal, done_when: "Check " + to + " notes", artifacts: [], claimed: false,
  }));
  await page.setViewportSize({ width: 320, height: 900 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const cards = board.locator('[data-work-column="queued"] .board-work-card');
  await cards.last().waitFor();
  assert.equal(await cards.count(), participants.length);
  for (const [i, name] of participants.entries()) {
    const card = cards.nth(i);
    const row = card.getByRole("button", { name: goal, exact: true });
    const agent = card.getByText(name, { exact: true });
    const [bounds, title, metadata] = await Promise.all([card.boundingBox(), row.boundingBox(), agent.boundingBox()]);
    assert(bounds && title && metadata && metadata.width > 10);
    assert(title.y + title.height <= metadata.y);
    assert(metadata.x >= bounds.x && metadata.x + metadata.width <= Math.min(320, bounds.x + bounds.width));
    assert(metadata.y >= bounds.y && metadata.y + metadata.height <= bounds.y + bounds.height);
    assert.equal(await row.evaluate((node) =>
      document.getElementById(node.getAttribute("aria-describedby"))?.textContent), name);
  }
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.setViewportSize({ width: 1440, height: 800 });
    await board.screenshot({ path: join(capture, "browser-agent-board-work-cards.png") });
    await page.setViewportSize({ width: 320, height: 900 });
  }
  await cards.last().getByRole("button", { name: goal, exact: true }).press("Enter");
  const details = board.getByRole("region", { name: "Task details", exact: true });
  await details.getByText("Check lead notes", { exact: true }).waitFor();
  await page.keyboard.press("Escape");
  assert(await cards.last().getByRole("button", { name: goal, exact: true }).evaluate((node) =>
    node === document.activeElement));
});

test("Agent Board keeps focus across changes and rejects stale approval and cancellation", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, calls, state } = await start(t, workspace);
  const task = {
    id: "88888888-8888-4888-8888-888888888888", from: "lead", to: "reviewer",
    goal: "Pending remote decision", done_when: "Confirm the outcome", artifacts: [], claimed: false,
  };
  state.board.orchestrator = "lead";
  state.board.participants = [
    { name: "lead", pane: fixture.pane, online: true },
    { name: "reviewer", pane: secondPane, online: true },
  ];
  state.board.proposals = [task];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const inspect = reviewTask(page, board, task.goal);
  await inspect.focus();
  state.board.proposals.push({ ...task, id: "99999999-9999-4999-8999-999999999999", goal: "A new proposal" });
  await page.evaluate(() => document.dispatchEvent(new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
  await reviewTask(page, board, "A new proposal").waitFor();
  assert(await inspect.evaluate((node) => node === document.activeElement));
  const retained = state.board.proposals.pop();
  await reviewTask(page, board, "A new proposal").focus();
  await page.evaluate(() => document.dispatchEvent(new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
  await reviewTask(page, board, "A new proposal").waitFor({ state: "hidden" });
  assert(await inspect.evaluate((node) => node === document.activeElement));
  state.board.proposals.push(retained);
  await page.evaluate(() => document.dispatchEvent(new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
  await reviewTask(page, board, "A new proposal").waitFor();
  await inspect.focus();
  await page.keyboard.press("Enter");
  const details = board.getByRole("region", { name: "Task details", exact: true });
  await details.getByText("Confirm the outcome").waitFor();
  state.board.participants[1].online = false;
  await page.evaluate(() => document.dispatchEvent(new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
  const offline = details.getByText("reviewer is offline. Approving queues the task until it reconnects.", { exact: true });
  await offline.waitFor();
  const back = details.getByRole("button", { name: "Close", exact: true });
  assert(await back.evaluate((node) => node === document.activeElement));
  // The decisions keep their place and focus when the recipient returns.
  const redispatch = details.getByRole("button", { name: "Redispatch…", exact: true });
  await redispatch.focus();
  state.board.participants[1].online = true;
  await page.evaluate(() => document.dispatchEvent(new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
  await offline.waitFor({ state: "hidden" });
  assert(await redispatch.evaluate((node) => node === document.activeElement));
  await details.getByRole("button", { name: "Cancel task", exact: true }).waitFor();
  assert(await inspect.isHidden());
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await page.setViewportSize({ width: 1440, height: 720 });
  assert(await inspect.isVisible());
  // Wide, the drawer covers the right of the board and leaves the team and the start of the decisions in view.
  const needs = board.getByRole("region", { name: "Needs you", exact: true });
  const [card, panel] = await Promise.all([needs.boundingBox(), details.boundingBox()]);
  assert(card.x < panel.x, "wide task details share the row with the decisions");
  await page.keyboard.press("Escape");
  assert(await inspect.evaluate((node) => node === document.activeElement));
  await inspect.click();
  state.agentBeforeRequest = (request) => {
    if (request.action === "agent.approve") state.board.proposals = state.board.proposals.filter(({ id }) => id !== task.id);
  };
  await details.getByRole("button", { name: "Approve task", exact: true }).click();
  await board.getByText(/no pending task proposal/i).waitFor();
  // As natively, a task that left the board says it is no longer open. No event holds its brief,
  // so the title falls back to Task details (the cancelled-task test covers a retained goal).
  await details.getByText("This task is no longer open.", { exact: true }).waitFor();
  assert.equal(await board.locator("#board-drawer-title").textContent(), "Task details");
  assert(await board.locator("#board-drawer-pill").isHidden());
  await page.keyboard.press("Escape");
  const other = reviewTask(page, board, "A new proposal");
  await other.click();
  await details.getByRole("button", { name: "Cancel task", exact: true }).click();
  state.board.proposals = [];
  await board.getByRole("button", { name: "Confirm cancellation", exact: true }).click();
  await board.getByText("The task changed. Review its current details before canceling.").waitFor();
  await board.getByText("Canceling task…", { exact: true }).waitFor({ state: "hidden" });
  assert(!calls.some(({ request }) => request.action === "agent.cancel"));
});

test("Agent Board task drawer marks a task cancelled while it is open", async (t) => {
  const { page, state } = await start(t);
  const task = {
    id: "88888888-8888-4888-8888-888888888888", from: "lead", to: "reviewer",
    goal: "Check the release notes", done_when: "Notes are checked", artifacts: [], claimed: false,
  };
  state.board.orchestrator = "lead";
  state.board.participants = [
    { name: "lead", pane: fixture.pane, online: true },
    { name: "reviewer", pane: secondPane, online: true },
  ];
  state.board.tasks = [task];
  state.board.recent = [{ sequence: 1, at_ms: Date.now(), kind: "task_dispatched", task }];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: task.goal, exact: true }).click();
  const details = board.getByRole("region", { name: "Task details", exact: true });
  await details.getByText("Notes are checked", { exact: true }).waitFor();
  state.board.tasks = [];
  state.board.recent.push({ sequence: 2, at_ms: Date.now(), kind: "task_cancelled", task: task.id, by: "lead", to: "reviewer" });
  await page.evaluate(() => document.dispatchEvent(new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
  await details.getByText("This task is no longer open.", { exact: true }).waitFor();
  assert.equal(await board.locator("#board-drawer-title").textContent(), task.goal);
  assert.equal(await board.locator("#board-drawer-pill").textContent(), "Cancelled");
  assert.equal(await board.locator("#board-drawer-footer").count(), 1);
  assert(await board.locator("#board-drawer-footer").isHidden());
});

test("Agent Board manual refresh preserves focus and coalesces repeated activation", async (t) => {
  const { page, state, calls } = await start(t);
  // Wide enough that Refresh board stays in the header beside the team actions.
  await page.setViewportSize({ width: 1600, height: 720 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const refresh = board.getByRole("button", { name: "Refresh board", exact: true });
  await board.getByText("Loading Agent Board…", { exact: true }).waitFor({ state: "hidden" });
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  state.agentAfterRequest = (request) => request.action === "agent.board" ? held : undefined;
  const reads = () => calls.filter(({ request }) => request.action === "agent.board").length;
  const initialReads = reads();
  assert.equal((await refresh.boundingBox()).height, 29);
  await refresh.press("Enter");
  await board.getByText("Refreshing board…", { exact: true }).waitFor();
  await poll(() => reads() > initialReads);
  assert.equal(await refresh.getAttribute("aria-disabled"), "true");
  const feedback = board.locator("#board-status");
  assert.equal(await feedback.getAttribute("aria-live"), "polite");
  assert(await refresh.evaluate((button) => {
    button.click();
    return button === document.activeElement;
  }));
  release();
  await board.getByText("Board refreshed.", { exact: true }).waitFor();
  assert.equal(await refresh.getAttribute("aria-disabled"), null);
  assert.equal(reads(), initialReads + 1);
  assert(await refresh.evaluate((button) => button === document.activeElement));
  state.agentBeforeRequest = (request) => request.action === "agent.board" ? "Board unavailable" : undefined;
  await refresh.press("Enter");
  await board.getByText(/^Could not refresh board\./).waitFor();
  assert.equal(await feedback.getAttribute("aria-live"), "assertive");
  assert.equal(await refresh.getAttribute("aria-disabled"), null);
  state.agentBeforeRequest = null;
  await refresh.press("Enter");
  await board.getByText("Board refreshed.", { exact: true }).waitFor();
});

test("Agent Board does not submit a policy change checked against a retired daemon", async (t) => {
  const { page, state, calls } = await start(t, userWorkspace, suppressBackgroundWorkspacePoll);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const participants = board.getByRole("dialog", { name: "Approval policy", exact: true });
  await board.getByRole("button", { name: "Approval required", exact: true }).click();
  const direct = participants.getByRole("button", { name: "Direct dispatch", exact: true });
  await direct.click();
  await page.waitForFunction(() => window.boardView?.rosterRead == null);
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let awaiting = false;
  state.agentAfterRequest = ({ action }) => {
    if (action !== "agent.board" || awaiting) return;
    awaiting = true;
    return held;
  };
  const save = participants.getByRole("button", { name: "Save approval mode", exact: true });
  await save.click();
  await poll(() => awaiting);
  const nextEpoch = "77777777-7777-4777-8777-777777777777";
  state.daemonCursor = { ...fixture.cursor, epoch: nextEpoch };
  await page.evaluate(() => refreshEvents());
  await page.waitForFunction((epoch) => daemonEpoch === epoch, nextEpoch);
  release();
  await page.waitForFunction(() => !window.boardView.writing);
  assert(!calls.some(({ request }) => request.action === "agent.set_approval_mode"));
  await board.getByText(/The daemon connection changed/).waitFor();
  // The popover stays open with the unsaved choice.
  assert.equal(await direct.getAttribute("aria-pressed"), "true");
  await save.click();
  await board.getByText("Approval mode updated.", { exact: true }).waitFor();
  assert.equal(calls.filter(({ request }) => request.action === "agent.set_approval_mode").length, 1);
});

test("Agent Board rechecks registration when the daemon changes during terminal preflight", async (t) => {
  const { page, state, calls } = await start(t, userWorkspace, suppressBackgroundWorkspacePoll);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Add an open terminal", exact: true }).click();
  const editor = board.getByRole("region", { name: "Add an open terminal", exact: true });
  await editor.getByLabel("Agent terminal").selectOption(fixture.pane);
  const name = editor.getByLabel("Name", { exact: true });
  await name.fill("reviewer");
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let awaiting = false;
  state.beforeWorkspaceState = () => {
    if (awaiting) return;
    awaiting = true;
    return held;
  };
  const submit = editor.getByRole("button", { name: "Add to board", exact: true });
  await submit.click();
  await poll(() => awaiting);
  const nextEpoch = "77777777-7777-4777-8777-777777777777";
  state.daemonCursor = { ...fixture.cursor, epoch: nextEpoch };
  await page.evaluate(() => refreshEvents());
  await page.waitForFunction((epoch) => daemonEpoch === epoch, nextEpoch);
  // The pending terminal read returns the current daemon's reply. The earlier
  // Agent Board read still describes a different daemon.
  release();
  await editor.getByText(/The daemon connection changed/).waitFor();
  assert.equal(await name.inputValue(), "reviewer");
  assert(!calls.some(({ request }) => request.action === "agent.join"));
  await submit.click();
  await board.getByText("reviewer registered.", { exact: true }).waitFor();
  assert.equal(calls.filter(({ request }) => request.action === "agent.join").length, 1);
});

test("Agent Board refreshes the Team from the header when the board read fails", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, state, calls } = await start(t, workspace, undefined, { deviceScaleFactor: 1.5 });
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  state.agentBeforeRequest = ({ action }) => {
    if (action === "agent.board") return "Fixture board unavailable";
    if (action === "agent.list") return held;
  };
  state.board.orchestrator = "lead";
  state.board.participants = [
    { name: "lead", pane: fixture.pane, online: true },
    { name: "reviewer", pane: secondPane, online: true },
  ];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const boardFailure = board.getByText(/Fixture board unavailable/);
  await boardFailure.waitFor();
  const team = board.getByRole("region", { name: "Team", exact: true });
  // The Team has no refresh of its own: the header's Refresh board also reads the roster.
  assert.equal(await team.getByRole("button", { name: /refresh/i }).count(), 0);
  const refresh = board.getByRole("button", { name: "Refresh board", exact: true });
  const actions = (action) => calls.filter(({ request }) => request.action === action).map(({ request }) => request);
  const status = team.getByRole("status");
  await refresh.press("Enter");
  await status.getByText("Refreshing the team…", { exact: true }).waitFor();
  await poll(() => actions("agent.list").length === 1);
  release("Fixture roster unavailable");
  await status.getByText("Could not refresh the team. Fixture roster unavailable", { exact: true }).waitFor();
  assert(await refresh.evaluate((button) => button === document.activeElement));

  state.agentBeforeRequest = ({ action }) => action === "agent.board" ? "Fixture board unavailable" : undefined;
  await refresh.press("Enter");
  await status.getByText("Team refreshed.", { exact: true }).waitFor();
  const cards = team.locator("[data-agent-card]");
  assert.deepEqual(await cards.evaluateAll((nodes) => nodes.map((node) => node.dataset.focusGroup)), ["lead", "reviewer"]);
  assert(await boardFailure.isVisible());
  // Without a board the cards carry their text alone.
  assert.equal(await cards.locator(".controls").count(), 0);
  // Nor does the header offer the policy until the board reads.
  const chip = board.locator("#board-policy-chip");
  assert(await chip.isHidden());
  assert.equal(await team.getByRole("button", { name: "Add an open terminal", exact: true }).count(), 0);
  assert(await refresh.evaluate((button) => button === document.activeElement));
  assert.deepEqual(actions("agent.list"), [
    { action: "agent.list", workspace_id: fixture.workspace },
    { action: "agent.list", workspace_id: fixture.workspace },
  ]);
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.mouse.move(0, 0);
    await page.screenshot({ path: join(capture, "browser-agent-board-team-refresh.png") });
  }
  state.agentBeforeRequest = undefined;
  await refresh.click();
  await chip.waitFor();
  await boardFailure.waitFor({ state: "hidden" });
  await team.getByRole("button", { name: "Details · lead", exact: true }).waitFor();
});

test("Agent Board Tasks refresh reports whether its goal plans were refreshed", async (t) => {
  const { page, state } = await start(t);
  // Wide enough that Refresh board stays in the header beside the team actions.
  await page.setViewportSize({ width: 1600, height: 720 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const plans = goalLineButton(board);
  await plans.waitFor();
  const refresh = board.getByRole("button", { name: "Refresh board", exact: true });
  const feedback = board.locator("#board-status");
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  state.afterPlanRead = () => held;
  await refresh.press("Enter");
  await page.waitForFunction(() => window.boardView.planRead && !window.boardView.read);
  assert.equal(await refresh.getAttribute("aria-disabled"), "true");
  assert.equal(await feedback.textContent(), "Refreshing board…");
  release();
  await feedback.getByText("Board refreshed.", { exact: true }).waitFor();
  state.afterPlanRead = null;
  state.planReadError = "Goal plan read failed";
  await refresh.press("Enter");
  await feedback.getByText("Tasks refreshed. Could not refresh goal plans.", { exact: true }).waitFor();
  assert(await plans.isVisible());
  assert.equal(await refresh.getAttribute("aria-disabled"), null);
  assert(await refresh.evaluate((button) => button === document.activeElement));
  state.planReadError = "";
  await page.evaluate(() => document.dispatchEvent(new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
  await page.evaluate(() => window.boardView.planRead);
  await board.getByText("Could not refresh goal plans · Goal plan read failed", { exact: true })
    .waitFor({ state: "hidden" });
  assert.equal(await feedback.textContent(), "");
  await refresh.press("Enter");
  await feedback.getByText("Board refreshed.", { exact: true }).waitFor();
});

test("Agent Board clears a stale read error when the live board recovers", async (t) => {
  const { page, state } = await start(t);
  state.agentBeforeRequest = ({ action }) => action === "agent.board" ? "Agent Board read failed" : undefined;
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const feedback = board.locator("#board-status");
  await feedback.getByText("Agent Board read failed", { exact: true }).waitFor();
  state.agentBeforeRequest = null;
  await page.evaluate(() => document.dispatchEvent(new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
  await board.getByText("No orchestrator selected", { exact: true }).waitFor();
  assert.equal(await feedback.textContent(), "");
});

test("Agent Board conversation scrolls long message and result lists with the keyboard", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, state } = await start(t, workspace,
    (page) => page.emulateMedia({ colorScheme: "dark" }), { ignoreDefaultArgs: ["--hide-scrollbars"] });
  state.board.orchestrator = "lead";
  state.board.participants = [
    { name: "worker", pane: fixture.pane, online: true },
    { name: "lead", pane: secondPane, online: true },
  ];
  state.board.recent = [
    { sequence: 1, kind: "joined", name: "lead" },
    { sequence: 2, kind: "joined", name: "worker" },
    { sequence: 3, kind: "orchestrator_selected", name: "lead" },
    ...Array.from({ length: 48 }, (_, index) => ({
      sequence: index + 4, kind: "message", from: "lead", to: "worker",
      text: "Scroll fixture message " + (index + 1),
    })),
  ];
  await page.setViewportSize({ width: 1440, height: 690 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  // Wide, the conversation scrolls as its own column; at medium width it shares the work's column.
  for (const [scroller, viewport] of [
    ["#board-conversation", { width: 1440, height: 690 }],
    ["#board-flow", { width: 1300, height: 690 }],
  ]) {
    await page.setViewportSize(viewport);
    const list = board.locator(scroller);
    await board.locator("#board-feed").getByText(/Scroll fixture message 48/).waitFor();
    const start = board.locator("#board-conversation").getByRole("button").first();
    await start.focus();
    await list.evaluate((area) => { area.scrollTop = 0; });
    assert(await list.evaluate((area) => area.scrollHeight > 2 * area.clientHeight));
    await page.keyboard.press("PageDown");
    assert(await list.evaluate((area) => area.scrollTop > 0), scroller + " scrolls from the conversation");
    await page.keyboard.press("End");
    assert(await list.evaluate((area) => area.scrollHeight - area.clientHeight - area.scrollTop < 1));
    await page.keyboard.press("PageUp");
    assert(await list.evaluate((area) => area.scrollTop > 0 && area.scrollHeight - area.clientHeight - area.scrollTop > 0));
    await page.keyboard.press("Home");
    assert.equal(await list.evaluate((area) => area.scrollTop), 0);
    assert(await start.evaluate((node) => node === document.activeElement));
    const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
    if (capture) {
      await page.keyboard.press("End");
      await page.screenshot({ path: join(capture, "browser-board-keyboard-" + viewport.width + ".png") });
    }
  }
});

test("Agent Board conversation uses the shared event labels", async (t) => {
  const cases = require("../fixtures/agent-board-activity.json");
  const { page, state } = await start(t, userWorkspace,
    (page) => page.emulateMedia({ colorScheme: "dark" }));
  state.board.recent = cases.map(({ event }) => event);
  seatStandby(state.board);
  await page.setViewportSize({ width: 940, height: 720 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const { feed } = conversationParts(board);
  const result = feed.getByRole("article", { name: "Blocked · reviewer · Check release notes", exact: true });
  await result.waitFor();
  const details = result.getByRole("button", { name: "Details", exact: true });
  assert.deepEqual(await details.evaluate((node) => {
    const icon = getComputedStyle(node, "::before");
    return {
      height: node.offsetHeight, iconHeight: icon.height,
      icon: icon.maskImage.includes("/workbench-icons/chevron-right.svg"),
    };
  }), { height: 29, iconHeight: "14px", icon: true });
  // Open every folded run; then each entry reads as its shared label, oldest first.
  const folded = feed.locator('.board-fold button[aria-expanded="false"]');
  assert.equal(await folded.count(), 2);
  while (await folded.count()) await folded.first().click();
  const labels = await feed.locator(":scope > li").evaluateAll((items) => items.map((item) => {
    const message = item.querySelector(".board-message-meta");
    if (message) return message.textContent + " · " + item.querySelector(".board-message-body").textContent;
    return item.querySelector("article")?.getAttribute("aria-label") ??
      item.querySelector(".board-event, .board-fold-line").textContent;
  }));
  assert.deepEqual(labels, cases.map(({ label }) => label));
  await result.getByText("Suite failed", { exact: true }).waitFor();

  await page.setViewportSize({ width: 320, height: 720 });
  const name = "a".repeat(64);
  state.board.recent = [...state.board.recent, { ...cases.at(-1).event, sequence: 13, name }];
  await clickRefresh(board);
  const longResult = feed.getByRole("article", { name: `Blocked · ${name} · Check release notes`, exact: true });
  await longResult.waitFor();
  assert(await longResult.evaluate((node) => node.scrollWidth <= node.clientWidth &&
    node.getBoundingClientRect().right <= node.closest("#agent-board").getBoundingClientRect().right));
});

test("board_activity_filters keeps retained results and resolves captured task titles", async (t) => {
  const cases = require("../fixtures/agent-board-activity.json");
  const { page, state } = await start(t);
  const expired = {
    ...cases.at(-1).event, sequence: 13, task: "abcdef12-0000-4000-8000-000000000002",
    name: "observer", result: "Older blocked result",
  };
  state.board.recent = [...cases.map(({ event }) => event), expired];
  seatStandby(state.board);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const { feed, kind, chooseAgent, status } = conversationParts(board);
  await feed.getByText("Suite failed", { exact: true }).waitFor();
  assert.equal(await kind("All").getAttribute("aria-pressed"), "true");
  await kind("Messages").press("Enter");
  assert.deepEqual(await feed.locator(":scope > li").allTextContents(), ["reviewer → leadBuild log attached"]);
  await kind("Results").press("Enter");
  await chooseAgent("reviewer");
  assert.equal(await feed.locator(":scope > li").count(), 1);
  await feed.getByRole("article", { name: "Blocked · reviewer · Check release notes", exact: true }).waitFor();
  await chooseAgent("observer");
  await feed.getByRole("article", { name: "Blocked · observer · Task " + expired.task, exact: true })
    .getByRole("button", { name: "Details", exact: true }).press("Enter");
  const detail = board.getByRole("region", { name: "Result details", exact: true });
  await detail.getByText("Task " + expired.task, { exact: true }).waitFor();
  await detail.getByRole("button", { name: "Follow-up task", exact: true }).waitFor();
  await detail.getByRole("button", { name: "Close", exact: true }).press("Enter");
  await kind("Messages").press("Enter");
  await status.getByText("No events match these filters.").waitFor();
  await chooseAgent();
  await kind("All").press("Enter");
  assert.equal(await status.textContent(), "");
  assert.equal(await feed.locator(".board-fold").count(), 2);
  assert.equal(await feed.locator("article").count(), 2);
});

test("Agent Board filters the paged conversation without losing the result brief", async (t) => {
  const cases = require("../fixtures/agent-board-activity.json");
  const proposal = cases.find(({ event }) => event.kind === "task_proposed").event;
  const completion = cases.find(({ event }) => event.kind === "task_finished").event;
  const { page, state, calls } = await start(t, userWorkspace, suppressBackgroundWorkspacePoll);
  seatStandby(state.board);
  state.board.recent = [
    { ...proposal, sequence: 1 },
    ...Array.from({ length: 64 }, (_, index) => ({
      sequence: index + 2, kind: "message", from: "lead", to: "reviewer", text: "Message " + (index + 1),
    })),
    { ...completion, sequence: 66 },
  ];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const { conversation, feed, kind, chooseAgent } = conversationParts(board);
  const messages = kind("Messages");
  await messages.press("Enter");
  assert.equal(await messages.getAttribute("aria-pressed"), "true");
  for (const name of ["lead", "reviewer"]) {
    await chooseAgent(name);
    await feed.getByText("Message 1", { exact: true }).waitFor();
    assert.equal(await feed.locator(".board-message").count(), 64);
  }
  await kind("Results").press("Enter");
  const result = feed.getByRole("article", { name: /Blocked.*Check release notes/ })
    .getByRole("button", { name: "Details", exact: true });
  await result.press("Enter");
  const details = board.getByRole("region", { name: "Result details", exact: true });
  await details.getByText("Notes reviewed", { exact: true }).waitFor();
  await page.keyboard.press("Escape");
  assert(await result.evaluate((node) => node === document.activeElement));
  assert.deepEqual(calls.filter(({ request }) => request.action === "agent.timeline")
    .map(({ request }) => request.after), [0, 64]);
  await chooseAgent("lead");
  await conversation.getByText("No events match these filters.", { exact: true }).waitFor();
});

test("Agent Board conversation distinguishes loading, failure, and an empty result", async (t) => {
  const { page, state } = await start(t);
  seatStandby(state.board);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const refresh = board.getByRole("button", { name: "Refresh board", exact: true });
  await board.getByText("Loading Agent Board…", { exact: true }).waitFor({ state: "hidden" });
  let release;
  let entered;
  const held = new Promise((resolve) => { release = resolve; });
  const started = new Promise((resolve) => { entered = resolve; });
  t.after(release);
  state.agentBeforeRequest = (request) => {
    if (request.action !== "agent.timeline") return;
    entered();
    return held;
  };
  await started;
  const status = board.locator("#board-conversation-status");
  const empty = "No messages or results yet. Agents' messages to each other appear here.";
  const refreshActivity = board.getByRole("button", { name: "Check for new events", exact: true });
  assert.equal(await refreshActivity.getAttribute("data-icon"), "refresh");
  await page.setViewportSize({ width: 1120, height: 720 });
  assert.equal((await refreshActivity.boundingBox()).width, 36);
  assert.equal((await refreshActivity.boundingBox()).height, 29);
  assert.equal((await refreshActivity.innerText()).trim(), "");
  assert.equal(await refreshActivity.getAttribute("title"), "Check for new events");
  await page.setViewportSize({ width: 400, height: 620 });
  assert.equal((await refreshActivity.boundingBox()).width, 44);
  await refreshActivity.press("ArrowRight");
  await refreshActivity.locator(".board-refresh-tooltip").waitFor();
  assert(await refreshActivity.evaluate((node) => node === document.activeElement));
  // Wide enough that Refresh board stays in the header beside the team actions.
  await page.setViewportSize({ width: 1600, height: 720 });
  // A background read keeps the settled status; the asked-for refresh announces loading.
  assert.equal(await status.textContent(), empty);
  await refresh.press("Enter");
  await status.getByText("Loading activity…", { exact: true }).waitFor();
  await board.getByText("Refreshing board…", { exact: true }).waitFor();
  assert.equal(await refresh.getAttribute("aria-disabled"), "true");
  assert(!await board.getByText("Board refreshed.", { exact: true }).count());
  release("Fixture activity unavailable");
  await status.getByText("Fixture activity unavailable", { exact: true }).waitFor();
  await board.getByText("Could not refresh activity.", { exact: true }).waitFor();
  assert.equal(await refresh.getAttribute("aria-disabled"), null);
  assert(await refresh.evaluate((button) => button === document.activeElement));
  state.agentBeforeRequest = null;
  await refreshActivity.press("Enter");
  await status.getByText(empty, { exact: true }).waitFor();
  assert.equal(await board.locator("#board-status").textContent(), "");
  await refresh.press("Enter");
  await board.getByText("Board refreshed.", { exact: true }).waitFor();
  await status.getByText(empty, { exact: true }).waitFor();

  state.board.recent = [{ sequence: 12, kind: "message", from: "lead", to: "builder", text: "Checks recorded" }];
  await refresh.press("Enter");
  await board.getByText("Board refreshed.", { exact: true }).waitFor();
  const retained = board.locator("#board-feed").getByText(/Checks recorded/);
  await retained.waitFor();
  state.agentBeforeRequest = (request) => request.action === "agent.timeline" ? "Activity refresh unavailable" : undefined;
  await refresh.press("Enter");
  await board.getByText("Could not refresh activity.", { exact: true }).waitFor();
  assert(await retained.isVisible());
  assert.equal(await status.textContent(), "Activity refresh unavailable");
  assert.notEqual(await status.getAttribute("data-error"), null);
  await page.setViewportSize({ width: 320, height: 720 });
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await board.screenshot({ path: join(capture, "browser-agent-board-conversation-retry.png") });
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  assert(await page.evaluate(() => matchMedia("(pointer: coarse)").matches));
  assert.deepEqual(await refreshActivity.evaluate((node) => {
    const rect = node.getBoundingClientRect();
    const face = getComputedStyle(node, "::after");
    return [rect.width, rect.height, parseFloat(face.height) +
      parseFloat(face.borderTopWidth) + parseFloat(face.borderBottomWidth)];
  }), [44, 44, 29]);
});

test("Agent Board keeps the conversation beside a long team at wide widths", async (t) => {
  const { page, state } = await start(t, userWorkspace, undefined, { deviceScaleFactor: 1.5 });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 1440, height: 900 });
  state.board.orchestrator = "lead";
  const members = ["lead", ...Array.from({ length: 23 }, (_, index) => "member-" + String(index + 1).padStart(2, "0")), "reviewer"];
  state.board.participants = members.map((name) => ({
    name, pane: fixture.pane, online: true,
  }));
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const team = board.getByRole("region", { name: "Team", exact: true });
  const conversation = board.getByRole("region", { name: "Conversation", exact: true });
  const reviewer = team.locator('[data-agent-card][data-focus-group="reviewer"]');
  await reviewer.waitFor();
  // The team scrolls in its own column; the conversation stays beside it.
  assert(await team.evaluate((node) => node.scrollHeight > node.clientHeight));
  const [teamBox, conversationBox] = await Promise.all([team.boundingBox(), conversation.boundingBox()]);
  assert(conversationBox.x > teamBox.x + teamBox.width);
  await reviewer.scrollIntoViewIfNeeded();
  assert(await team.evaluate((node) => node.scrollTop > 0));
  assert.deepEqual(await conversation.boundingBox(), conversationBox);
  // Details on a card far down the team opens its drawer; closing it returns to the card.
  const details = reviewer.getByRole("button", { name: "Details · reviewer", exact: true });
  await details.click();
  const drawer = board.getByRole("region", { name: "reviewer", exact: true });
  await drawer.waitFor();
  await page.keyboard.press("Escape");
  await drawer.waitFor({ state: "hidden" });
  assert(await details.evaluate((node) => node === document.activeElement));
  assert(await team.evaluate((node) => node.scrollTop > 0));
  const conversationRefresh = conversation.getByRole("button", { name: "Check for new events", exact: true });
  // Below 1200 px the header's Refresh board waits in More actions.
  const boardRefresh = board.locator("#board-header-actions > button:visible, #board-more-actions-button:visible").last();
  assert.equal((await conversationRefresh.boundingBox()).height, 29);
  assert.equal((await boardRefresh.boundingBox()).height, 29);
  assert(await board.getByRole("heading", { name: "Agent Board", exact: true })
    .evaluate((node) => node.getBoundingClientRect().top >= 0));
  await conversationRefresh.focus();
  await page.keyboard.press("Shift+Tab");
  await page.keyboard.press("Tab");
  assert(await conversationRefresh.evaluate((node) => {
    const style = getComputedStyle(node);
    return node === document.activeElement && style.outlineStyle === "none" && style.boxShadow.includes("0px -2px");
  }));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-agent-board-conversation-wide.png") });
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  assert(await page.evaluate(() => matchMedia("(pointer: coarse)").matches));
  for (const control of [conversationRefresh, boardRefresh]) {
    assert(await control.evaluate((node) => {
      const face = getComputedStyle(node, "::after");
      const faceHeight = parseFloat(face.height) + parseFloat(face.borderTopWidth) + parseFloat(face.borderBottomWidth);
      return faceHeight === 29 && node.getBoundingClientRect().height >= 44;
    }));
  }
});

const inboxScenario = require("../fixtures/workbench-ux-scenarios.json").board_participants_and_inbox;
test(inboxScenario.id + " keeps the compact conversation reachable and narrows it to one agent", async (t) => {
  const { seed, expected } = inboxScenario;
  const { orchestrator, onlineAssignee, offlineAssignee } = seed;
  const names = [orchestrator, onlineAssignee,
    ...Array.from({ length: seed.rosterSize - 3 }, (_, index) => "member-" + (index + 1)), offlineAssignee];
  const members = names.map((name, index) => ({
    name, pane: index === 0 ? fixture.pane : "00000000-0000-4000-8000-" + (index + 200).toString().padStart(12, "0"),
    online: name !== offlineAssignee,
  }));
  const workspace = { ...userWorkspace, panes: members.filter(({ online }) => online)
    .map(({ pane }) => ({ ...userWorkspace.panes[0], id: pane })) };
  const { page, state, calls } = await start(t, workspace);
  const nextWorkspace = { ...userWorkspace, id: "88888888-9999-4444-8111-888888888888", name: seed.secondWorkspace, panes: [] };
  state.workspaces = [workspace, nextWorkspace];
  state.agentBoards.set(nextWorkspace.id, seatStandby(emptyAgentBoard()));
  state.board.orchestrator = orchestrator;
  state.board.participants = members;
  state.board.tasks = [
    { id: "00000000-0000-4000-8000-000000000001", from: orchestrator, to: offlineAssignee,
      goal: seed.queuedGoal, done_when: "Record the source", artifacts: [], claimed: false },
    { id: "00000000-0000-4000-8000-000000000002", from: orchestrator, to: onlineAssignee,
      goal: seed.runningGoal, done_when: "Record the findings", artifacts: [], claimed: true },
  ];
  state.board.recent = [
    { sequence: 1, kind: "message", from: onlineAssignee, to: orchestrator, text: seed.firstMessage },
    { sequence: 2, kind: "message", from: onlineAssignee, to: offlineAssignee, text: seed.selectedMessage },
  ];

  await page.setViewportSize({ width: 390, height: 640 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  for (const [name, action, workload] of [
    [onlineAssignee, expected.primaryOnline, seed.runningGoal],
    [offlineAssignee, expected.primaryOffline, "1 queued"],
  ]) {
    const row = board.locator(`[data-agent-card][data-focus-group="${name}"]`);
    await row.waitFor();
    assert.match(await row.locator(".board-card-actions > button").first().innerText(), new RegExp(action));
    assert(await row.locator(".board-card-body").getByText(workload, { exact: false }).isVisible());
  }

  const { conversation, feed, chooseAgent } = conversationParts(board);
  await feed.getByText(seed.firstMessage, { exact: true }).waitFor();
  const picker = conversation.locator("#board-conversation-agent");
  // On a phone the conversation follows the team and the work; the page scrolls to it.
  await picker.scrollIntoViewIfNeeded();
  assert(await picker.evaluate((node) => node.getBoundingClientRect().bottom < innerHeight));
  await picker.click();
  assert.equal(await conversation.locator("#board-conversation-agents button").count(), seed.rosterSize + 1);
  await picker.click();
  await chooseAgent(offlineAssignee);
  await feed.getByText(seed.selectedMessage, { exact: true }).waitFor();
  assert.equal(await feed.getByText(seed.firstMessage, { exact: true }).count(), 0);

  await page.setViewportSize({ width: 1440, height: 900 });
  // Wide, the conversation is its own column beside the work and keeps the agent chosen.
  const work = board.getByRole("region", { name: "Work", exact: true });
  assert((await work.boundingBox()).x < (await conversation.boundingBox()).x);
  await conversation.getByRole("button", { name: "Agent · " + offlineAssignee, exact: true }).waitFor();
  await page.getByTestId("workspace-" + nextWorkspace.id).click();
  await conversation.getByRole("button", { name: "Agent · Everyone", exact: true }).waitFor();
  await conversation.getByRole("status").getByText(
    "No messages or results yet. Agents' messages to each other appear here.", { exact: true }).waitFor();
  assert.equal(await feed.getByText(seed.selectedMessage, { exact: true }).count(), 0);
  assert(!calls.some(({ request }) => request.action === "agent.inbox"));
});

test("Agent Board scopes late timeline and mutation replies across agents and workspaces", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, calls, state } = await start(t, workspace);
  const nextWorkspace = { ...workspace, id: "77777777-7777-4777-8777-777777777777", name: "Other workspace", panes: [] };
  state.workspaces = [workspace, nextWorkspace];
  state.board.orchestrator = "lead";
  state.board.participants = [
    { name: "lead", pane: fixture.pane, online: true },
    { name: "worker", pane: secondPane, online: true },
  ];
  state.board.recent = [
    { sequence: 1, kind: "message", from: "the person", to: "lead", text: "Lead only" },
    { sequence: 2, kind: "message", from: "lead", to: "worker", text: "Worker only" },
  ];
  state.agentBoards.set(nextWorkspace.id, { mode: "require_approval", orchestrator: null, participants: [], proposals: [], tasks: [], recent: [] });
  let releaseTimeline;
  const timelinePending = new Promise((resolve) => { releaseTimeline = resolve; });
  let releaseWrite;
  const writePending = new Promise((resolve) => { releaseWrite = resolve; });
  t.after(() => { releaseTimeline(); releaseWrite(); });
  let heldTimeline = false;
  state.agentAfterRequest = async (request) => {
    if (request.action === "agent.timeline" && !heldTimeline) {
      heldTimeline = true;
      await timelinePending;
    }
    if (request.action === "agent.dispatch") await writePending;
  };
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const { conversation, feed, chooseAgent, status } = conversationParts(board);
  await status.getByText("Loading activity…", { exact: true }).waitFor();
  // The board's own events show while the timeline loads; a choice made meanwhile survives its reply.
  await chooseAgent("worker");
  const picker = conversation.getByRole("button", { name: "Agent · worker", exact: true });
  await feed.getByText("Worker only", { exact: true }).waitFor();
  const timelineResponse = page.waitForResponse((response) => response.url().endsWith("/agent.timeline"));
  releaseTimeline();
  await timelineResponse;
  await page.waitForFunction(() => !boardView.timelineRead);
  assert(await picker.evaluate((node) => node === document.activeElement));
  assert.equal(await feed.getByText("Lead only", { exact: true }).count(), 0);

  await board.getByRole("button", { name: "Propose task", exact: true }).click();
  const draft = board.getByRole("region", { name: "Propose task", exact: true });
  await draft.getByLabel("Recipient").selectOption("worker");
  await draft.getByLabel("Goal").fill("Pending from previous workspace");
  await draft.getByLabel("Done when").fill("Confirm response");
  await draft.getByRole("button", { name: "Propose task", exact: true }).click();
  await poll(() => calls.some(({ request }) => request.action === "agent.dispatch"));
  const workspaceRow = page.getByTestId("workspace-" + nextWorkspace.id);
  const controls = board.getByRole("button", { name: "Board controls", exact: true });
  assert.equal(await controls.getAttribute("aria-expanded"), "false");
  const railToggle = page.getByRole("button", { name: "Workspaces", exact: true });
  if (await railToggle.getAttribute("aria-expanded") === "false") await railToggle.click();
  await page.evaluate(() => refreshWorkspace(true));
  await workspaceRow.waitFor();
  await workspaceRow.click();
  await page.waitForFunction((name) => document.getElementById("workspace-name").textContent === name, "Other workspace");
  const writeResponse = page.waitForResponse((response) => response.url().endsWith("/agent.dispatch"));
  releaseWrite();
  await writeResponse;
  assert.equal(await board.getByText("Task proposed for approval.", { exact: true }).count(), 0);
  if (await railToggle.getAttribute("aria-expanded") === "false") await railToggle.click();
  await page.getByTestId("workspace-" + workspace.id).click();
  await feed.getByText("Worker only", { exact: true }).waitFor();
  await feed.getByText("Lead only", { exact: true }).waitFor();
});

test("Agent Board offers a direct action for each setup stage", async (t) => {
  const { page, state, calls } = await start(t, userWorkspace, (page) => page.emulateMedia({ colorScheme: "dark" }));
  await page.setViewportSize({ width: 320, height: 640 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  // An empty board shows the first-run panel; live work brings the regions and their setup steps.
  const firstRun = board.getByRole("region", { name: boardCopy.first_run.title, exact: true });
  await firstRun.getByRole("button", { name: boardCopy.first_run.add_terminal, exact: true }).waitFor();
  state.board.proposals = [waitingProposal];
  await clickRefresh(board);
  await firstRun.waitFor({ state: "hidden" });
  const guidance = board.getByText("Add an open Agent terminal to the board from Team.", { exact: true });
  await guidance.waitFor();
  const context = board.locator("#board-context");
  assert(await context.evaluate((node) => {
    const lead = node.querySelector("#board-lead");
    const approval = node.querySelector("#board-policy-chip");
    const row = lead.getBoundingClientRect();
    const policy = approval.getBoundingClientRect();
    // The status keeps one line; the approval chip follows it, on the same row or the next.
    return row.height <= parseFloat(getComputedStyle(lead).lineHeight) + 1 && policy.width > 0 &&
      (row.right <= policy.left || row.bottom <= policy.top);
  }), "the phone-width context fits the unassigned status and the approval mode");
  // The setup step leads Needs you: its detail, then its action under it.
  assert.equal(await board.locator('#board-attention-list > [data-attention-kind="setup"]').count(), 1);
  const setup = board.getByRole("button", { name: "Register a terminal", exact: true });
  const copy = await guidance.boundingBox();
  const button = await setup.boundingBox();
  assert.equal(button.x, copy.x);
  assert.equal(button.height, 29);
  assert(button.y >= copy.y + copy.height);
  const captures = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (captures) await page.screenshot({ path: join(captures, "browser-board-setup.png") });
  await setup.press("Enter");
  const registration = board.getByRole("region", { name: "Add an open terminal", exact: true });
  await registration.waitFor();
  await registration.getByLabel("Agent terminal").waitFor();
  assert.equal(await registration.getByLabel("Agent terminal").inputValue(), fixture.pane);
  await page.keyboard.press("Escape");
  // Every region shows at once, so the setup action stays until a participant registers.
  assert(await setup.isVisible());
  const team = board.getByRole("region", { name: "Team", exact: true });
  await team.getByRole("button", { name: "Add an open terminal", exact: true }).waitFor();
  await team.getByText("No agents are on the board yet.", { exact: true }).waitFor();
  assert.equal(await team.getByText("Start an Agent terminal to add it to the board.").isVisible(), false);
  if (captures) await page.screenshot({ path: join(captures, "browser-board-start-registration.png") });

  // An agent on the board keeps the regions without the proposal.
  state.board.participants = [{ name: "builder", pane: fixture.pane, online: true }];
  state.board.proposals = [];
  await clickRefresh(board);
  await board.locator('[data-agent-card][data-focus-group="builder"]').waitFor();
  await board.getByText("Select an online orchestrator in Team.", { exact: true }).waitFor();
  const choose = board.getByRole("button", { name: "Choose an orchestrator", exact: true });
  // With one online agent, Choose makes it the orchestrator directly.
  await choose.press("Enter");
  await poll(() => calls.some(({ request }) => request.action === "agent.select_orchestrator" && request.name === "builder"));
  await choose.waitFor({ state: "hidden" });
  // The removed setup action gives focus to the board's region focus: the goal line, else Refresh
  // board, or More actions where the narrow board moved Refresh board into it.
  assert(await page.evaluate(() => {
    const goalLine = document.getElementById("board-goal-line");
    const reload = document.getElementById("reload-board");
    const refresh = reload.hasAttribute("data-overflow") ? document.getElementById("board-more-actions-button") : reload;
    return document.activeElement === (goalLine.hidden ? refresh : goalLine);
  }));

  state.workspace = { ...userWorkspace, panes: userWorkspace.panes.filter(({ role }) => role !== "agent") };
  state.board.participants[0].online = false;
  await page.evaluate(() => refreshWorkspace(true));
  await page.evaluate(() => refreshBoard(boardView, { explicit: true }));
  await board.getByRole("button", { name: "Reconnect an agent", exact: true }).press("Enter");
  const reconnect = board.getByRole("button", { name: "Reconnect · builder", exact: true });
  assert(await reconnect.evaluate((node) => node === document.activeElement));

  state.board = emptyAgentBoard();
  await page.evaluate(() => refreshBoard(boardView, { explicit: true }));
  // With no open Agent terminal, the first-run panel says to start one.
  await firstRun.getByText(boardCopy.team_and_work_labels.start_an_agent_terminal, { exact: true }).waitFor();
  state.board.proposals = [waitingProposal];
  await page.evaluate(() => refreshBoard(boardView, { explicit: true }));
  await board.getByText("Open an Agent terminal, then add it to the board from Team.", { exact: true }).waitFor();
  const startAgent = board.getByRole("button", { name: "Open an Agent", exact: true });
  await startAgent.press("Enter");
  const launch = page.locator("#pane-dialog");
  await launch.waitFor();
  assert.equal(await launch.locator("#pane-role").inputValue(), "agent");
  assert(await launch.locator("#pane-role").isDisabled());
  await page.keyboard.press("Escape");
  assert(await startAgent.evaluate((node) => node === document.activeElement));
  await startAgent.press("Enter");
  await launch.locator("button[type=submit]").click();
  await launch.waitFor({ state: "hidden" });
  await page.waitForFunction((id) => document.getElementById("pane-id").textContent === id, spawnedPane);
  await page.getByRole("button", { name: "Terminals", exact: true }).click();
  assert.equal(await page.getByTestId("terminal-" + spawnedPane).getAttribute("aria-current"), "true");
});

test("Agent Board Escape cancels a trusted IME composition without closing a task draft", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, state } = await start(t, workspace);
  state.board.orchestrator = "lead";
  state.board.participants = [
    { name: "lead", pane: fixture.pane, online: true },
    { name: "builder", pane: secondPane, online: true },
  ];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Propose task", exact: true }).click();
  const draft = board.getByRole("region", { name: "Propose task", exact: true });
  const goal = draft.getByLabel("Goal", { exact: true });
  await goal.fill("Keep this proposal");
  await goal.press("End");
  await goal.evaluate((node) => {
    node.addEventListener("keydown", (event) => {
      if (event.key === "Escape") node.dataset.composingEscape = String(event.isTrusted && event.isComposing);
    });
  });
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Input.imeSetComposition", { text: "漢", selectionStart: 1, selectionEnd: 1 });
  await page.keyboard.press("Escape");
  assert(await draft.isVisible());
  assert.equal(await goal.getAttribute("data-composing-escape"), "true");
  await cdp.send("Input.imeSetComposition", { text: "", selectionStart: 0, selectionEnd: 0 });
  assert.equal(await goal.inputValue(), "Keep this proposal");
  assert(await goal.evaluate((node) => node === document.activeElement));
  await page.keyboard.press("Escape");
  await draft.waitFor({ state: "hidden" });
});

test("Agent Board task creation follows orchestrator availability without losing a draft", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, state, calls } = await start(t, workspace);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const entry = board.getByRole("button", { name: "Propose task", exact: true });
  // A hidden Propose task gives focus to the board's region focus.
  const regionFocus = () => page.evaluate(() => {
    const goalLine = document.getElementById("board-goal-line");
    return document.activeElement === (goalLine.hidden ? document.getElementById("reload-board") : goalLine);
  });
  await board.getByText("No orchestrator selected", { exact: true }).waitFor();
  assert.equal(await entry.isVisible(), false);

  const member = { name: "lead", pane: fixture.pane, online: true };
  state.board.orchestrator = member.name;
  state.board.participants = [member, { name: "builder", pane: secondPane, online: true }];
  const refresh = () => page.evaluate(() => refreshBoard(boardView, { explicit: true }));
  await refresh();
  await entry.focus();
  member.online = false;
  await refresh();
  assert.equal(await entry.isVisible(), false);
  assert(await regionFocus());
  member.online = true;
  await refresh();
  await entry.press("Enter");
  const draft = board.getByRole("region", { name: "Propose task", exact: true });
  await draft.getByLabel("Recipient").selectOption("builder");
  const goal = draft.getByLabel("Goal", { exact: true });
  await goal.fill("Keep this proposal");
  await draft.getByLabel("Done when").fill("Capture the result");
  member.online = false;
  await refresh();
  await draft.getByRole("button", { name: "Propose task", exact: true }).click();
  await draft.getByText("Select an online orchestrator before submitting.", { exact: true }).waitFor();
  assert.equal(await goal.inputValue(), "Keep this proposal");
  assert(!calls.some(({ request }) => request.action.startsWith("agent.dispatch")));
  await draft.getByRole("button", { name: "Back", exact: true }).click();
  assert.equal(await entry.isVisible(), false);
  assert(await regionFocus());
});

const boardTerminalVisit = require("../fixtures/workbench-ux-scenarios.json").workspace_terminal_focus_and_board_return;
test(boardTerminalVisit.id + " restores a checked task and its recipient after visiting a named terminal", async (t) => {
  const { page, state, calls } = await start(t);
  const { seed, expected } = boardTerminalVisit;
  const targetId = "88888888-9999-4444-8111-888888888899";
  const terminal = { ...userWorkspace.panes[0], id: spawnedPane, workspace_id: targetId, session_name: seed.session };
  const runner = { ...userWorkspace.panes[1], id: installerPane, workspace_id: targetId };
  const target = { ...userWorkspace, id: targetId, name: seed.workspace, panes: [terminal, runner] };
  state.workspaces = [userWorkspace, target];
  const snapshot = emptyAgentBoard();
  snapshot.participants = [{ name: seed.participant, pane: terminal.id, online: true }];
  snapshot.orchestrator = seed.participant;
  snapshot.tasks = [{ id: replacementPane, from: seed.participant, to: seed.participant,
    goal: seed.goal, done_when: "Collect the evidence", artifacts: [], claimed: false }];
  const queued = snapshot.tasks[0];
  const nearby = (index) => ({ ...queued, id: "00000000-0000-4000-8000-" + (index + 200).toString().padStart(12, "0"),
    goal: "Earlier evidence check " + index });
  snapshot.tasks.unshift(...Array.from({ length: 18 }, (_, index) => nearby(index)));
  state.agentBoards.set(targetId, snapshot);

  await page.setViewportSize({ width: 390, height: 640 });
  await page.evaluate(() => refreshWorkspace(true));
  const workspaces = page.getByRole("button", { name: "Workspaces", exact: true });
  const targetRow = page.getByTestId("workspace-" + targetId);
  if (await workspaces.getAttribute("aria-expanded") === "false") await workspaces.click();
  await targetRow.click();
  await page.getByRole("heading", { name: seed.workspace, exact: true }).waitFor();
  assert.equal(await workspaces.getAttribute("aria-expanded"), "false");
  assert(await page.getByTestId("terminal-" + terminal.id).getByText(seed.session, { exact: true }).isVisible());
  await page.waitForFunction(() => document.getElementById("terminal-capture") === document.activeElement);

  const openBoard = page.getByRole("button", { name: "Agent Board", exact: true });
  await openBoard.click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const filter = board.getByRole("button", { name: "Show tasks for " + seed.participant, exact: true });
  await filter.click();
  const chip = board.getByText("Showing tasks for " + seed.participant, { exact: true });
  await chip.waitFor();
  const queueEntry = board.getByRole("button", { name: seed.goal, exact: true });
  await queueEntry.scrollIntoViewIfNeeded();
  const relativeTop = () => queueEntry.evaluate((node) =>
    node.getBoundingClientRect().top - node.closest("main").getBoundingClientRect().top);
  const anchor = await relativeTop();
  await queueEntry.press("Enter");
  const inspector = board.getByRole("region", { name: "Task details", exact: true });
  const terminalAction = inspector.getByRole("button", { name: expected.terminalAction, exact: true });
  await terminalAction.press("Enter");
  await board.waitFor({ state: "hidden" });
  const cue = page.getByText(expected.terminalContext, { exact: true });
  await cue.waitFor();
  await page.getByRole("button", { name: "Find", exact: true }).click();
  const search = page.getByLabel("Find terminal text");
  await search.waitFor();
  await search.press("Escape");
  assert(await cue.isVisible());
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  await page.getByRole("separator", { name: "Terminal column width" }).waitFor();
  assert(await cue.isVisible());
  await page.getByRole("button", { name: "Focus terminal", exact: true }).click();
  await page.setViewportSize({ width: 390, height: 640 });
  const reads = () => calls.filter(({ request }) => request.action === "agent.board" && request.workspace_id === targetId).length;
  const before = reads();
  snapshot.tasks.unshift(nearby(42));
  await openBoard.click();
  await inspector.getByRole("heading", { name: seed.goal, exact: true }).waitFor();
  assert(reads() > before);
  await inspector.getByRole("button", { name: "Close", exact: true }).press("Enter");
  assert.equal(await filter.getAttribute("aria-pressed"), "true");
  assert(await queueEntry.evaluate((node) => node === document.activeElement));
  assert(Math.abs(await relativeTop() - anchor) < 3, "the selected card keeps its viewport position after a preceding insertion");

  await queueEntry.press("Enter");
  await terminalAction.press("Enter");
  await board.waitFor({ state: "hidden" });
  terminal.role = "service";
  await page.evaluate(() => refreshWorkspace(true));
  await cue.waitFor({ state: "hidden" });
  snapshot.tasks = [];
  await openBoard.click();
  await inspector.waitFor({ state: "hidden" });
  await board.locator('[data-work-column="queued"] .board-column-empty').waitFor();
  assert(await chip.isVisible());
  assert.equal(await filter.getAttribute("aria-pressed"), "true");

  if (await workspaces.getAttribute("aria-expanded") === "false") await workspaces.click();
  await page.evaluate(() => localStorage.setItem("daedalus.browser.show-workspaces", "true"));
  await page.getByTestId("workspace-" + userWorkspace.id).click();
  await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
  assert.equal(await page.getByText(expected.terminalContext, { exact: true }).count(), 0);
  assert.equal(await workspaces.getAttribute("aria-expanded"), "true");
});

test("Agent Board can switch again while a workspace is still loading", async (t) => {
  const source = { ...userWorkspace, name: "Orbit" };
  const { page, calls, state } = await start(t, source, undefined, { deviceScaleFactor: 1.5 });
  await page.setViewportSize({ width: 960, height: 600 });
  const slow = { ...userWorkspace, id: "77777777-7777-4777-8777-777777777777", name: "Staging workspace", panes: [] };
  const next = { ...userWorkspace, id: "88888888-8888-4888-8888-888888888888", name: "Release workspace", panes: [] };
  const runner = { ...source.panes[1], id: replacementPane, workspace_id: next.id, session_name: "Release runner" };
  next.panes = [
    { ...runner, id: installerPane, role: "agent", session_name: "Shell" },
    { ...runner, id: spawnedPane, role: "service", session_name: "Release service" }, runner,
  ];
  state.workspaces = [source, slow, next];
  await page.evaluate(({ workspace, pane }) => {
    localStorage.setItem("daedalus.browser.pane." + workspace, pane);
  }, { workspace: next.id, pane: runner.id });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.evaluate(() => refreshWorkspace(true));
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let pending = false;
  await page.route("**/api/v2/actions/workspace.state", async (route) => {
    if (route.request().postDataJSON().request.workspace_id !== slow.id) return route.continue();
    const response = await route.fetch();
    pending = true;
    await held;
    await route.fulfill({ response });
  });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const nextRow = page.getByTestId("workspace-" + next.id);
  await page.getByTestId("workspace-" + slow.id).click();
  await poll(() => pending);
  await board.getByRole("status").getByText("Switching workspace…", { exact: true }).waitFor();
  assert.equal(await board.getByRole("button", { name: "Refresh board", exact: true }).isVisible(), false);
  await nextRow.click();
  const scope = page.locator("#workspace-name");
  await page.waitForFunction((name) => document.getElementById("workspace-name").textContent === name, next.name);
  const delayed = page.waitForResponse((response) => response.url().endsWith("/workspace.state") &&
    response.request().postDataJSON().request.workspace_id === slow.id);
  release();
  await afterBrowserReply(page, await delayed);
  assert.equal(await scope.textContent(), next.name);
  assert.equal(await nextRow.getAttribute("aria-current"), "true");
  assert(await nextRow.evaluate((node) => node === document.activeElement));
  await poll(() => calls.some(({ request }) => request.action === "agent.board" && request.workspace_id === next.id));
  await page.waitForFunction(() => document.getElementById("board-status").textContent === "");
  // The new workspace has nobody on its board: the first-run panel offers its open Agent terminal.
  await board.getByRole("region", { name: boardCopy.first_run.title, exact: true })
    .getByRole("button", { name: boardCopy.first_run.add_terminal, exact: true }).waitFor();
  const proposal = board.getByRole("button", { name: "Propose task", exact: true });
  assert.equal(await proposal.isVisible(), false);
  const captures = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (captures) await page.screenshot({ path: join(captures, "browser-agent-board-workspace.png") });
  state.agentBoards.set(next.id, {
    ...emptyAgentBoard(), orchestrator: "lead", participants: [{ name: "lead", pane: installerPane, online: true }],
  });
  // The narrow board keeps Refresh board in More actions; the button itself still refreshes.
  await board.locator("#reload-board").evaluate((button) => button.click());
  await board.getByText("Board refreshed.", { exact: true }).waitFor();
  await board.getByText("Orchestrator · lead · Online", { exact: true }).waitFor();
  await proposal.waitFor();
  if (captures) await page.screenshot({ path: join(captures, "browser-agent-board-orchestrator.png") });
  await page.locator("#workspace-views").getByRole("button", { name: "Terminals", exact: true }).click();
  await page.getByRole("heading", { name: next.name, exact: true }).waitFor();
  const runnerTab = page.getByTestId("terminal-" + runner.id);
  assert.equal(await runnerTab.getAttribute("aria-current"), "true");
  await page.locator("#screen").getByText("Replacement output", { exact: true }).waitFor();
  assert(await page.locator("#terminal-capture").evaluate((node) => node === document.activeElement));
});

test("Agent Board shows cancellation progress and the resulting Activity entry", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, calls, state } = await start(t, workspace, undefined, { deviceScaleFactor: 1.5 });
  await page.setViewportSize({ width: 960, height: 600 });
  await page.emulateMedia({ colorScheme: "dark" });
  state.board.mode = "auto_start";
  state.board.orchestrator = "lead";
  state.board.participants = [
    { name: "lead", pane: fixture.pane, online: true },
    { name: "reviewer", pane: secondPane, online: true },
  ];
  state.board.tasks = [{
    id: "88888888-8888-4888-8888-888888888888", from: "lead", to: "reviewer",
    goal: "Check service restart handling", done_when: "The readiness check recovers after restart",
    artifacts: [], claimed: false,
  }];
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  state.agentAfterRequest = ({ action }) => action === "agent.cancel" ? held : undefined;
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Check service restart handling", exact: true }).click();
  await board.getByRole("button", { name: "Cancel task", exact: true }).click();
  await board.getByRole("button", { name: "Confirm cancellation", exact: true }).click();
  await poll(() => calls.some(({ request }) => request.action === "agent.cancel"));
  await board.getByText("Canceling task…", { exact: true }).waitFor();
  assert(await board.locator("#board-status").evaluate((node) => !node.closest('[aria-busy="true"]')));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-agent-board-cancel-pending.png") });
  // The header stays put while the result lands, and the conversation shows the entry once the drawer closes.
  const { feed } = conversationParts(board);
  const refresh = board.locator("#board-new-goal");
  const pendingTarget = await refresh.boundingBox();
  release();
  await board.getByText("Task canceled.", { exact: true }).waitFor();
  assert.deepEqual(await refresh.boundingBox(), pendingTarget);
  // The canceled task leaves the board, so its details close and the conversation is in view again.
  assert.equal(await board.getByRole("region", { name: "Task details", exact: true }).count(), 0);
  await feed.getByText("Task cancelled · lead → reviewer", { exact: true }).waitFor();
  if (capture) await page.screenshot({ path: join(capture, "browser-agent-board-cancel-conversation.png") });
});

test("Agent Board waits for approval refresh before offering another claim", async (t) => {
  const { page, calls, state } = await start(t);
  state.board.orchestrator = "lead";
  state.board.participants = [{ name: "lead", pane: fixture.pane, online: true }];
  const proposal = { ...waitingProposal, from: "lead", to: "lead" };
  state.board.proposals = [proposal];
  state.board.tasks = [{ ...proposal, id: "99999999-9999-4999-8999-999999999999", goal: "Queued assignment" }];
  let releaseRefresh;
  const refresh = new Promise((resolve) => { releaseRefresh = resolve; });
  t.after(releaseRefresh);
  let approved = false;
  state.agentAfterRequest = ({ action }) => {
    if (action === "agent.approve") approved = true;
    if (approved && action === "agent.board") return refresh;
  };

  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await reviewTask(page, board, proposal.goal).click();
  await board.getByRole("button", { name: "Approve task", exact: true }).click();
  await board.getByText("Task approved.", { exact: true }).waitFor();
  assert(await board.locator("#board-attention-list").getByRole("button", { name: "Approve task", exact: true }).isDisabled());
  // The terminal reply redraws the drawer. Deliver it between focus checks so neither
  // check can resolve the old Claim button and then compare it to its replacement.
  let releaseTail;
  const tail = new Promise((resolve) => { releaseTail = resolve; });
  t.after(() => releaseTail([]));
  state.terminalTail = () => tail;
  await board.getByRole("button", { name: "Details · lead", exact: true }).click();
  const claim = board.getByRole("region", { name: "lead", exact: true })
    .getByRole("button", { name: "Claim next", exact: true });
  assert(await claim.isDisabled());
  await claim.focus();
  await page.keyboard.press("Enter");
  assert(await claim.evaluate((button) => button === document.activeElement));
  releaseTail(["Lead terminal output"]);
  await board.locator("[data-terminal-tail]").getByText("Lead terminal output", { exact: true }).waitFor();
  assert(await claim.isDisabled());
  assert(await claim.evaluate((button) => button === document.activeElement));
  assert.equal(calls.filter(({ request }) => request.action === "agent.claim").length, 0);
  releaseRefresh();
  await claim.click();
  await board.getByText("Claimed Queued assignment.", { exact: true }).waitFor();
  assert.equal(calls.filter(({ request }) => request.action === "agent.claim").length, 1);
});

test("Agent Board keeps a newer draft when an earlier cancellation or claim is confirmed", async (t) => {
  const { page, calls, state } = await start(t);
  const task = {
    id: "88888888-8888-4888-8888-888888888888", from: "lead", to: "offline",
    goal: "Cancel the offline assignment", done_when: "Preserve the report", artifacts: [], claimed: true,
  };
  state.board.orchestrator = "lead";
  state.board.participants = [
    { name: "lead", pane: fixture.pane, online: true },
    { name: "offline", pane: replacementPane, online: false },
  ];
  state.board.tasks = [task, {
    ...task, id: "99999999-9999-4999-8999-999999999999", goal: "Queued assignment", to: "lead", claimed: false,
  }];
  let releaseCancel;
  let releaseClaim;
  const canceled = new Promise((resolve) => { releaseCancel = resolve; });
  const claimed = new Promise((resolve) => { releaseClaim = resolve; });
  t.after(() => { releaseCancel(); releaseClaim(); });
  state.agentAfterRequest = async ({ action }) => {
    if (action === "agent.cancel") await canceled;
    if (action === "agent.claim") await claimed;
  };

  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: task.goal, exact: true }).click();
  // A claimed task is cancelled, not redispatched.
  await board.getByRole("button", { name: "Cancel task", exact: true }).click();
  await board.getByRole("button", { name: "Confirm cancellation", exact: true }).click();
  await poll(() => calls.some(({ request }) => request.action === "agent.cancel"));
  await board.getByRole("button", { name: "Propose task", exact: true }).click();
  const draft = board.getByRole("region", { name: "Propose task", exact: true });
  const goal = draft.getByLabel("Goal");
  await goal.fill("Keep my latest draft");
  releaseCancel();
  await board.getByText("Task canceled.", { exact: true }).waitFor();
  assert.equal(await goal.inputValue(), "Keep my latest draft");
  await page.waitForFunction(() => !document.getElementById("board-operation-submit").hasAttribute("aria-disabled"));

  await draft.getByRole("button", { name: "Back", exact: true }).click();
  // Back returns to the task drawer the draft covered; closing it shows the work again.
  await board.getByRole("region", { name: "Task details", exact: true }).getByRole("button", { name: "Close", exact: true }).click();
  await board.locator('[data-agent-card][data-focus-group="lead"]')
    .getByRole("button", { name: "Details · lead", exact: true }).click();
  await board.getByRole("region", { name: "lead", exact: true })
    .getByRole("button", { name: "Claim next", exact: true }).click();
  await poll(() => calls.some(({ request }) => request.action === "agent.claim"));
  await board.getByRole("button", { name: "Propose task", exact: true }).click();
  await goal.fill("Keep the draft during claim");
  releaseClaim();
  await board.getByText("Claimed Queued assignment.", { exact: true }).waitFor();
  await page.waitForFunction(() => !document.getElementById("board-operation-submit").hasAttribute("aria-disabled"));
  assert.equal(await goal.inputValue(), "Keep the draft during claim");
});

test("Agent Board conversation retains a blocked result after the original brief expires", async (t) => {
  const { page, state } = await start(t);
  const id = "88888888-8888-4888-8888-888888888888";
  const result = "Awaiting access\nApproval is required for the next step.";
  state.board.recent = [{ sequence: 513, kind: "task_finished", name: "worker", task: id, outcome: "blocked", result }];
  seatStandby(state.board);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByText(/Earlier events have expired/).waitFor();
  const card = board.getByRole("log").getByRole("article", { name: "Blocked · worker · Task " + id, exact: true });
  const outcome = card.getByRole("button", { name: "Details", exact: true });
  await outcome.waitFor();
  // The card shows the result's first lines; Details shows all of it.
  assert.deepEqual(await card.locator(".board-result-line").allTextContents(), result.split("\n"));
  await outcome.press("Enter");
  const details = board.getByRole("region", { name: "Result details", exact: true });
  await details.getByText("Task " + id, { exact: true }).waitFor();
  const resultBody = details.getByText(result, { exact: true });
  assert(await resultBody.isVisible());
  assert.deepEqual(await resultBody.evaluate((node) => {
    const style = getComputedStyle(node);
    return [style.fontSize, style.lineHeight, style.whiteSpace];
  }), ["13px", "18px", "pre-wrap"]);
  for (const [label, icon] of [["Close", "close"], ["Follow-up task", "forward"]]) {
    const action = details.getByRole("button", { name: label, exact: true });
    assert.deepEqual(await action.evaluate((node, id) => [node.offsetHeight,
      getComputedStyle(node, "::before").height,
      getComputedStyle(node, "::before").maskImage.includes(`/workbench-icons/${id}.svg`)], icon),
    [29, "14px", true]);
  }
  assert(!(await board.locator("#board-feed").isVisible()));
  await page.keyboard.press("Escape");
  assert(await outcome.evaluate((node) => node === document.activeElement));
  await page.setViewportSize({ width: 1440, height: 900 });
  await outcome.press("Enter");
  assert(await board.locator("#board-feed").isVisible());
  assert.equal(await outcome.getAttribute("aria-current"), "true");
  const followupAction = details.getByRole("button", { name: "Follow-up task", exact: true });
  await followupAction.press("Enter");
  const draft = board.getByRole("region", { name: "Propose task", exact: true });
  await draft.getByText(/Awaiting access/).waitFor();
  const controls = board.getByRole("button", { name: "Board controls", exact: true });
  assert.equal(await controls.getAttribute("aria-expanded"), "false");
  assert.equal(await draft.getByLabel("Goal").inputValue(), "");
  const valueLeft = async (label) => (await draft.getByLabel(label).boundingBox()).x;
  const recipientColumn = await valueLeft("Recipient");
  for (const label of ["Goal", "Done when", /Artifact references/]) {
    assert.equal(await valueLeft(label), recipientColumn);
  }

  const draftHeading = draft.getByRole("heading", { name: "Propose task", exact: true });
  const submit = draft.getByRole("button", { name: "Propose task", exact: true });
  const back = draft.getByRole("button", { name: "Back", exact: true });
  const isReachable = (control) => control.evaluate((node) => {
    const rect = node.getBoundingClientRect();
    return rect.top >= 0 && rect.bottom <= innerHeight &&
      node.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
  });
  const footer = draft.locator(".board-operation-footer");
  const main = page.locator("main");
  const viewport = await main.boundingBox();
  const footerBounds = await footer.boundingBox();
  const tailGap = viewport.y + viewport.height - footerBounds.y - footerBounds.height;
  // The drawer ends at the board's 24 px margin.
  assert(tailGap >= 0 && tailGap <= 48, "a short wide draft pins its footer inside the Workbench bottom edge " + tailGap);
  assert(await main.evaluate((node) => node.scrollHeight <= node.clientHeight + 1));
  assert(await isReachable(submit));
  assert(await isReachable(back));
  const notice = page.locator("#workbench-notices #status");
  const priorNotice = await notice.evaluate((node) => {
    const prior = node.textContent;
    node.textContent = "A workbench notice";
    return prior;
  });
  const noticeBounds = await notice.boundingBox();
  assert(noticeBounds.y + noticeBounds.height <= (await submit.boundingBox()).y,
    "workbench notices leave the pinned actions visible");
  await notice.evaluate((node, text) => { node.textContent = text; }, priorNotice);
  for (const width of [1100, 320]) {
    await page.setViewportSize({ width, height: 360 });
    await draftHeading.scrollIntoViewIfNeeded();
    assert(await isReachable(submit), `proposal action is visible at ${width}px`);
    assert(await isReachable(back), `Back is visible at ${width}px`);
    if (width === 1100) {
      // A short window keeps the board to the window; the draft's fields scroll inside the drawer.
      assert(await draft.locator("#board-operation-fields").evaluate((node) => node.scrollHeight > node.clientHeight));
    }
    const artifacts = draft.getByLabel(/Artifact references/);
    await artifacts.focus();
    assert(await isReachable(submit), `proposal action stays visible after moving focus at ${width}px`);
    assert(await isReachable(artifacts), `the focused artifact field is not covered at ${width}px`);
    await page.keyboard.press("Tab");
    assert(await back.evaluate((node) => node === document.activeElement));
    await page.keyboard.press("Tab");
    assert(await submit.evaluate((node) => node === document.activeElement));
  }

  await draft.getByLabel("Goal").fill("Restore access");
  // Board controls reveal the header's context and actions while a draft covers the board.
  const navigation = board.locator("#board-context");
  await controls.press("Enter");
  await navigation.waitFor();
  assert.equal(await controls.getAttribute("aria-expanded"), "true");
  const boardTitle = board.getByRole("heading", { name: "Agent Board", exact: true });
  assert((await boardTitle.boundingBox()).height < 30, "the phone title stays on one line");
  const controlBounds = await controls.boundingBox();
  assert.deepEqual([controlBounds.width, controlBounds.height], [36, 29]);
  await clickRefresh(board);
  assert.equal(await draft.getByLabel("Goal").inputValue(), "Restore access");
  await controls.press("Enter");
  assert(!(await navigation.isVisible()));
  assert(await controls.evaluate((node) => node === document.activeElement));
  await page.keyboard.press("Escape");
  await details.waitFor();
  await navigation.waitFor();
  assert(!(await controls.isVisible()));
  assert(await followupAction.evaluate((node) => node === document.activeElement));
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
});

test("Agent Board activity labels read seconds, minutes and hours from a fixed clock", async () => {
  const { pathToFileURL } = require("node:url");
  const { lastActivityLabel, agentClientLabel } = await import(pathToFileURL(
    join(__dirname, "../../../crates/daedalusd/src/server/web/workbench-agent-model.js")).href);
  const now = 1_000_000_000;
  assert.equal(lastActivityLabel(null, now), null);
  assert.equal(lastActivityLabel(undefined, now), null);
  assert.equal(lastActivityLabel(now - 12_000, now), "active 12s ago");
  assert.equal(lastActivityLabel(now - 59_999, now), "active 59s ago");
  assert.equal(lastActivityLabel(now - 60_000, now), "active 1m ago");
  assert.equal(lastActivityLabel(now - 4 * 60_000, now), "active 4m ago");
  assert.equal(lastActivityLabel(now - 3_599_000, now), "active 59m ago");
  assert.equal(lastActivityLabel(now - 3_600_000, now), "active 1h ago");
  assert.equal(lastActivityLabel(now - 2 * 3_600_000, now), "active 2h ago");
  assert.equal(lastActivityLabel(now + 5_000, now), "active 0s ago");
  assert.deepEqual(["claude", "codex", "agy", "other"].map(agentClientLabel), ["Claude", "Codex", "Agy", "Agent"]);
  // The label is the board copy's, which mirrors the native board's character for character.
  const copyFixture = require("../fixtures/agent-board-copy.json");
  const copy = await import(pathToFileURL(
    join(__dirname, "../../../crates/daedalusd/src/server/web/workbench-agent-board-copy.js")).href);
  for (const { last_output_at: at, text } of copyFixture.active_ago) {
    assert.equal(lastActivityLabel(at, copyFixture.now_ms), text);
    assert.equal(copy.activeAgo(copyFixture.now_ms, at), text);
  }
});

test("Agent Board agent drawer switches nudges", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, calls, state } = await start(t, workspace);
  const now = 1_800_000_000_000;
  await page.clock.setFixedTime(now);
  state.board.orchestrator = "lead";
  state.board.participants = [
    { name: "lead", pane: fixture.pane, online: true, client: "claude", model: "opus-5", nudges: true, last_output_at: now - 12_000 },
    { name: "worker", pane: secondPane, online: true, client: "codex", model: null, nudges: false, last_output_at: now - 4 * 60_000 },
    { name: "plain", pane: replacementPane, online: false },
  ];
  state.agentList = state.board.participants;
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  // The cards' client, model, state and activity are checked in agent-board-mission.cjs.
  const card = (name) => board.locator(`[data-agent-card][data-focus-group="${name}"]`);
  // The drawer's More actions names what a click does: Pause or Resume nudges.
  const switchNudges = async (name, label) => {
    await card(name).getByRole("button", { name: "Details · " + name, exact: true }).click();
    const drawer = board.getByRole("region", { name, exact: true });
    const more = drawer.getByRole("button", { name: "More actions", exact: true });
    await more.focus();
    await page.keyboard.press("Enter");
    const item = drawer.getByRole("menuitem", { name: label, exact: true });
    await item.waitFor();
    await item.click();
    await page.keyboard.press("Escape");
    await drawer.waitFor({ state: "hidden" });
  };
  await switchNudges("lead", "Pause nudges");
  await card("lead").locator("[data-pill]").getByText("Nudges off", { exact: true }).waitFor();
  await switchNudges("worker", "Resume nudges");
  await card("worker").locator("[data-pill]").getByText("Nudges off", { exact: true }).waitFor({ state: "detached" });
  assert.deepEqual(calls.filter(({ request }) => request.action === "agent.set_nudges").map(({ request }) => request), [
    { action: "agent.set_nudges", workspace_id: fixture.workspace, name: "lead", enabled: false },
    { action: "agent.set_nudges", workspace_id: fixture.workspace, name: "worker", enabled: true },
  ]);
});

test("Agent Board conversation offers Copy brief for an undelivered brief", async (t) => {
  const { page, state } = await start(t, userWorkspace);
  const brief = "You are worker.\nRun: dae next";
  state.board.recent = [{ sequence: 1, kind: "brief_undelivered", name: "worker", brief }];
  seatStandby(state.board);
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const list = board.getByRole("log");
  await list.getByText("Brief not delivered · worker", { exact: true }).waitFor();
  await list.getByRole("button", { name: "Copy brief", exact: true }).click();
  await board.getByText("Brief copied.", { exact: true }).waitFor();
  assert.equal(await page.evaluate(() => navigator.clipboard.readText()), brief);
  const compose = board.locator("#board-compose-text");
  await compose.fill("Keep my conversation draft");
  await list.getByRole("button", { name: "Edit brief", exact: true }).click();
  const draft = board.getByRole("textbox", { name: "Brief", exact: true });
  assert.equal(await draft.inputValue(), brief);
  const edited = brief + "\nCheck first.";
  await draft.fill(edited);
  await board.getByRole("button", { name: "Copy edited brief" }).click();
  await board.locator("#board-operation-status").filter({ hasText: "Brief copied." }).waitFor();
  assert.equal(await page.evaluate(() => navigator.clipboard.readText()), edited);
  await board.locator("#board-operation-back").click();
  assert.equal(await compose.inputValue(), "Keep my conversation draft");
  await list.getByRole("button", { name: "Copy brief", exact: true }).click();
  await page.waitForFunction(async (text) => await navigator.clipboard.readText() === text, brief);
});
