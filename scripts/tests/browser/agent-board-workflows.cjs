const assert = require("node:assert/strict");
const { join } = require("node:path");
const { test } = require("node:test");
const { captureScreenshot, screenshotPath } = require("../docs-screenshot.cjs");
const { afterBrowserReply, emptyAgentBoard, fixture, installerPane, poll, replacementPane, secondPane, spawnedPane, start, userWorkspace } = require("./fixture.cjs");
const { suppressBackgroundWorkspacePoll } = require("./interactions.cjs");
const { assertResponsiveBoardFields, refreshAttentionFixture, reviewTask, setupAttentionFixture } = require("./board-fixture.cjs");

test("Agent Board lists participants and removes them after rejection or cancellation", async (t) => {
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
  const goalPlan = board.getByRole("region", { name: "Goal plan", exact: true });
  await board.getByRole("button", { name: "Review revision", exact: true }).click();
  await goalPlan.getByRole("button", { name: "Hide plan details", exact: true }).waitFor();
  await board.getByRole("button", { name: "Participants", exact: true }).click();
  const remove = board.getByRole("button", { name: "Remove participant worker" });
  await remove.waitFor();
  assert(await remove.isDisabled());
  const workerActions = board.locator('[data-focus-group="worker"] .controls button');
  for (const width of [320, 1440]) {
    await page.setViewportSize({ width, height: 900 });
    for (const policy of await board.locator(".board-policy-choices button").all()) {
      const { width: policyWidth, height } = await policy.boundingBox();
      assert.equal(policyWidth, 136);
      assert.equal(height, 29);
    }
    const buttons = await workerActions.evaluateAll((nodes) => nodes.map((node) => {
      const { x, y, width, height, right } = node.getBoundingClientRect();
      const label = document.createRange();
      label.selectNodeContents(node);
      const row = node.closest(".controls").getBoundingClientRect();
      return { x, y, width, height, right, rowRight: row.right, labelFits: label.getBoundingClientRect().right <= right };
    }));
    const icons = await workerActions.evaluateAll((nodes) => nodes.map((node) => node.dataset.icon));
    assert.equal(buttons.length, 6);
    assert.deepEqual(icons, ["launch", "tasks", "chevron-right", "check", undefined, "close"]);
    // Routine actions lead the row; Set orchestrator and Remove form an admin group at its end.
    const [routine, admin] = [buttons.slice(0, 3), buttons.slice(3)];
    for (const button of buttons) {
      assert.equal(button.height, 29);
      assert(button.labelFits, `label fits at ${width}`);
    }
    // Three admin actions may wrap among themselves on a phone, but stay inside the row.
    assert(admin.every(({ right, rowRight }) => right <= rowRight + 1), `admin actions stay in the row at ${width}`);
    if (width === 1440) {
      assert(admin.every(({ y }) => y === admin[0].y), "admin actions share a row");
      assert(Math.abs(admin.at(-1).right - admin.at(-1).rowRight) < 1, "admin group ends the row");
      assert(buttons.every(({ y }) => y === buttons[0].y), "one row on desktop");
      assert(new Set(routine.map(({ width }) => Math.round(width))).size > 1, "actions take their label's width");
      assert(admin[0].x - routine[2].right > 24, "a gap separates routine and admin actions");
    } else {
      assert(admin[0].y > Math.max(...routine.map(({ y }) => y)), "the admin group wraps below on a phone");
    }
    const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
    if (capture && width === 320) await board.screenshot({ path: join(capture, "browser-agent-participant-actions-phone.png") });
  }
  await page.setViewportSize({ width: 375, height: 800 });
  const workerTasks = board.getByRole("button", { name: "Tasks · 1 for worker" });
  assert.equal(await workerTasks.textContent(), "Tasks · 1");
  await workerTasks.press("Enter");
  const filter = board.getByLabel("Standalone tasks for");
  assert(await filter.isVisible());
  const [filterRect, captionRect] = await Promise.all([
    filter.boundingBox(), board.locator(".board-task-filter label").boundingBox(),
  ]);
  assert(filterRect.width <= 316 && filterRect.width >= 250);
  assert.equal(filterRect.height, 34);
  assert(captionRect.x > filterRect.x && captionRect.x + captionRect.width < filterRect.x + filterRect.width / 2);
  const indicator = () => filter.evaluate((node) => {
    const icon = getComputedStyle(node.parentElement, "::after");
    return [icon.height, icon.maskImage.includes("/workbench-icons/chevron-down.svg"), icon.pointerEvents];
  });
  assert.deepEqual(await indicator(), ["14px", true, "none"]);
  await page.emulateMedia({ forcedColors: "active" });
  assert.equal(await filter.evaluate((node) => getComputedStyle(node).appearance), "auto");
  assert(!(await indicator())[1]);
  await page.emulateMedia({ forcedColors: "none" });
  assert.equal(await filter.inputValue(), "worker");
  assert(await filter.evaluate((node) => node === document.activeElement));
  const leadTask = board.getByRole("button", { name: "Lead review", exact: true });
  assert.equal(await leadTask.count(), 0);
  await filter.selectOption("");
  await leadTask.waitFor();
  await page.setViewportSize({ width: 1440, height: 900 });
  await leadTask.click();
  const details = board.getByRole("region", { name: "Task details", exact: true });
  await details.getByRole("heading", { name: "Lead review", exact: true }).waitFor();
  await filter.focus();
  await filter.selectOption("worker");
  await details.waitFor({ state: "hidden" });
  assert(await filter.evaluate((node) => node === document.activeElement));
  assert.equal(await leadTask.count(), 0);
  const screenshot = screenshotPath("browser-agent-board-task-filter.png");
  if (screenshot) {
    await page.emulateMedia({ colorScheme: "dark" });
    await captureScreenshot(page, page, { path: screenshot });
    await page.emulateMedia({ colorScheme: null });
  }
  await page.setViewportSize({ width: 320, height: 800 });
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  assert.equal((await filter.boundingBox()).height, 44);
  assert.deepEqual(await indicator(), ["14px", true, "none"]);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: false });
  await cdp.detach();
  await page.setViewportSize({ width: 375, height: 800 });
  await filter.selectOption("worker");
  await reviewTask(page, board, "Review notes").click();
  await board.getByRole("button", { name: "Reject task", exact: true }).click();
  await board.getByText("Task rejected.").waitFor();
  await board.getByRole("heading", { name: "Review notes" }).waitFor({ state: "hidden" });
  await board.getByRole("button", { name: "Collect notes", exact: true }).click();
  await page.setViewportSize({ width: 1440, height: 900 });
  await board.getByRole("button", { name: "Cancel task", exact: true }).click();
  const cancel = board.getByRole("region", { name: "Cancel task", exact: true });
  await cancel.getByText(/terminal process can continue/i).waitFor();
  assert(await board.locator("#board-task-list").isVisible());
  await cancel.getByRole("button", { name: "Confirm cancellation", exact: true }).click();
  await board.getByText("Task canceled.").waitFor();
  await board.getByRole("button", { name: "Collect notes", exact: true }).waitFor({ state: "hidden" });
  await board.getByRole("button", { name: "Participants", exact: true }).click();
  const reason = "Close the active goal before removing this participant.";
  await remove.waitFor();
  assert(await remove.isDisabled());
  assert.equal(await remove.evaluate((node) =>
    document.getElementById(node.getAttribute("aria-describedby"))?.textContent), reason);
  assert(!calls.some(({ request }) => request.action === "agent.leave"));
  const blockerScreenshot = screenshotPath("browser-agent-participant-blocker.png");
  if (blockerScreenshot) await captureScreenshot(page, board, { path: blockerScreenshot });
  const activeGoal = state.plans.active;
  state.plans.active = null;
  await board.getByRole("button", { name: "Refresh board", exact: true }).click();
  await board.getByText(reason, { exact: true }).first().waitFor({ state: "hidden" });
  await page.setViewportSize({ width: 320, height: 900 });
  await remove.focus();
  assert(await remove.evaluate((node) => node === document.activeElement));
  const refreshFromEvents = () => page.evaluate(() => document.dispatchEvent(
    new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
  state.plans.active = activeGoal;
  await refreshFromEvents();
  await board.getByText(reason, { exact: true }).first().waitFor();
  const participantsTab = board.getByRole("button", { name: "Participants", exact: true });
  assert(await participantsTab.evaluate((node) => node === document.activeElement));
  const removalScreenshot = screenshotPath("browser-agent-participant-removal-focus.png");
  if (removalScreenshot) await captureScreenshot(page, board, { path: removalScreenshot });
  state.plans.active = null;
  await refreshFromEvents();
  await board.getByText(reason, { exact: true }).first().waitFor({ state: "hidden" });
  // Removal asks first: the question takes the row and focus rests on the safe choice.
  await remove.click();
  const keep = board.getByRole("button", { name: "Keep participant", exact: true });
  await keep.waitFor();
  assert(await keep.evaluate((node) => node === document.activeElement));
  assert(await board.getByText("Remove worker from the board? It stops receiving tasks until it registers again.",
    { exact: true }).isVisible());
  assert(!calls.some(({ request }) => request.action === "agent.leave"));
  await keep.press("Enter");
  await remove.waitFor();
  assert(await remove.evaluate((node) => node === document.activeElement));
  await remove.click();
  await board.getByRole("button", { name: "Confirm removing worker", exact: true }).click();
  await board.getByText("Participant removed.").waitFor();
  await board.getByRole("heading", { name: "worker" }).waitFor({ state: "hidden" });

  const refresh = board.getByRole("button", { name: "Refresh participants", exact: true });
  await refresh.press("Enter");
  await board.getByText("Participants refreshed.", { exact: true }).waitFor();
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
  await board.getByRole("button", { name: "Participants", exact: true }).click();
  await board.getByRole("button", { name: "Reconnect participant · worker", exact: true }).click();
  const reconnect = board.getByRole("region", { name: "Reconnect participant", exact: true });
  await assertResponsiveBoardFields(page, reconnect, ["Replacement Agent terminal"]);
  await reconnect.getByLabel("Replacement Agent terminal").selectOption(secondPane);
  await reconnect.getByRole("button", { name: "Reconnect participant", exact: true }).click();
  await board.getByText("Participant reconnected.", { exact: true }).waitFor();
  await board.getByRole("button", { name: "Tasks", exact: true }).click();
  await board.getByRole("button", { name: task.goal, exact: true }).click();
  await board.getByRole("button", { name: "Report result", exact: true }).click();
  const report = board.getByRole("region", { name: "Report result", exact: true });
  await report.getByRole("radio", { name: "Blocked", exact: true }).check();
  await report.getByLabel("Result").fill("Needs maintainer input");
  await report.getByRole("button", { name: "Save task outcome" }).click();
  await board.getByText("Task finished.", { exact: true }).waitFor();
  assert(calls.some(({ request }) => request.action === "agent.finish" && request.task === task.id && request.outcome === "blocked"));

  state.workspace = { ...workspace, panes: workspace.panes.filter(({ id }) => id !== secondPane) };
  state.board.tasks = [{ ...task, id: "99999999-9999-4999-8999-999999999999", goal: "Redispatch offline" }];
  await board.getByRole("button", { name: "Refresh board", exact: true }).click();
  await board.getByRole("button", { name: "Redispatch offline", exact: true }).click();
  await board.getByRole("button", { name: "Cancel task", exact: true }).waitFor();
  await board.getByRole("button", { name: "Cancel and redispatch", exact: true }).click();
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
  await board.getByRole("button", { name: "Refresh board", exact: true }).click();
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
  const lanes = board.locator(".board-task-group");
  await lanes.last().waitFor();
  const bounds = await lanes.evaluateAll((nodes) => nodes.map((node) => node.getBoundingClientRect().toJSON()));
  assert(bounds.every(({ height, y }) => height >= 120 && y === bounds[0].y));
  // An empty stage is dropped, so the one stage with work takes the whole task area.
  assert.equal(bounds.length, 1);
  assert((await lanes.first().textContent()).includes("Queue an assignment"));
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

test("Agent Board sizes its inspector within the shared workspace", async (t) => {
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
  const split = async () => {
    const [list, panel] = await Promise.all([page.locator("#board-destinations").boundingBox(), details.boundingBox()]);
    assert(list);
    assert(Math.abs(panel.x - list.x - list.width - 24) < 1);
    assert(Math.abs(list.width / (list.width + panel.width) - .53) < .005);
  };
  await split();
  assert.equal(await inspect.getAttribute("aria-current"), "true");
  await page.setViewportSize({ width: 1060, height: 720 });
  assert(await inspect.isHidden());
  await page.getByRole("button", { name: "Workspaces", exact: true }).click();
  await split();
  await page.getByRole("button", { name: "Workspaces", exact: true }).click();
  assert(await inspect.isHidden());
  await details.getByRole("button", { name: "Back to Tasks", exact: true }).focus();
  await page.keyboard.press("Escape");
  assert(await inspect.evaluate((node) => node === document.activeElement));
  const tabs = board.locator("#board-sections button");
  for (const width of [320, 375, 420]) {
    await page.setViewportSize({ width, height: 720 });
    const buttons = await tabs.evaluateAll((nodes) => nodes.map((node) => {
      const text = document.createRange();
      text.selectNodeContents(node);
      return { bounds: node.getBoundingClientRect().toJSON(), text: text.getClientRects().length };
    }));
    assert.equal(buttons.length, 4);
    for (const { bounds, text } of buttons) {
      assert.equal(bounds.y, buttons[0].bounds.y);
      assert.equal(text, 1);
    }
    if (width <= 400) assert(buttons[1].bounds.width > buttons[0].bounds.width);
  }
  await page.keyboard.press("Escape");
  assert(await terminal.evaluate((node) => node === document.activeElement));
  assert(await page.locator(".topbar").isVisible());
  await widgets.waitFor();
  assert.deepEqual(errors, []);
});

test("Agent Board opens Goals and returns to the task list", async (t) => {
  const { page, state, calls } = await start(t, userWorkspace, undefined, { deviceScaleFactor: 1.5 });
  state.board.orchestrator = "lead";
  state.board.participants = [{ name: "lead", pane: fixture.pane, online: true }];
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 320, height: 780 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const plans = board.getByRole("button", { name: "View goals", exact: true });
  const filter = board.getByLabel("Standalone tasks for");
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  const goal = board.getByRole("button", { name: "New goal", exact: true });
  await goal.waitFor();
  const assertPlanGap = async () => {
    // The heading sits in a bar that also holds Needs approval, so the gap is measured to the bar.
    const standalone = board.locator("#board-standalone-bar");
    await Promise.all([plans.waitFor(), standalone.waitFor()]);
    const [plansBox, sectionBox] = await Promise.all([plans.boundingBox(), standalone.boundingBox()]);
    assert(plansBox && sectionBox, "Goals and Standalone tasks must have visible bounds");
    assert.equal(sectionBox.y - plansBox.y - plansBox.height, 8);
  };
  await assertPlanGap();
  await page.setViewportSize({ width: 940, height: 780 });
  await page.waitForFunction(() =>
    document.getElementById("reload-board").previousElementSibling?.id === "board-heading");
  await assertPlanGap();
  await page.setViewportSize({ width: 320, height: 780 });
  // Refresh moves between the heading and toolbar in the media-query change handler.
  await page.waitForFunction(() =>
    document.getElementById("reload-board").parentElement?.id === "board-header-actions");
  const actions = board.locator("#board-header-actions button:visible");
  const assertHeaderActions = async (targetHeight) => {
    const geometry = await actions.evaluateAll((buttons) => buttons.map((button) => {
      const rect = button.getBoundingClientRect();
      const range = document.createRange();
      range.selectNodeContents(button);
      const face = getComputedStyle(button, "::after");
      const faceHeight = face.content === "none" ? rect.height :
        parseFloat(face.height) + parseFloat(face.borderTopWidth) + parseFloat(face.borderBottomWidth);
      return { top: rect.top, right: rect.right, width: rect.width, height: rect.height, faceHeight,
        text: range.getClientRects().length };
    }));
    assert.equal(geometry.length, 3);
    assert(geometry.every(({ top, right, height, faceHeight }) => top === geometry[0].top &&
      right <= 312 && height === targetHeight && faceHeight === 29), JSON.stringify(geometry));
    assert(geometry.slice(1).every(({ text, width }) =>
      text === 1 && width >= 110 && Math.abs(width - geometry[1].width) < 1));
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
  const back = board.getByRole("button", { name: "Back to tasks", exact: true });
  assert.equal(await back.evaluate((node) => node === document.activeElement), true);
  assert.equal(await filter.isVisible(), false);
  assert(await board.getByRole("button", { name: "Participants", exact: true }).isVisible());
  const planRefresh = board.getByRole("button", { name: "Refresh board", exact: true });
  await planRefresh.press("Tab");
  await page.keyboard.press("Shift+Tab");
  const tooltip = planRefresh.locator(".board-refresh-tooltip");
  await tooltip.waitFor();
  assert(await tooltip.evaluate((node) => {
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
    await board.getByRole("button", { name: "Refresh board", exact: true })
      .evaluate((button) => button.click());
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
  const refresh = board.getByRole("button", { name: "Refresh board", exact: true });
  await refresh.click();
  const last = board.getByRole("heading", { name: "Verify rollout 16", exact: true });
  await last.scrollIntoViewIfNeeded();
  const viewport = board.locator("#board-destinations");
  assert(await viewport.evaluate((node) => node.scrollTop > 0));
  const frame = await viewport.boundingBox();
  const backBounds = await back.boundingBox();
  assert(backBounds.y >= frame.y && backBounds.y + backBounds.height <= frame.y + frame.height);
  await page.keyboard.press("Escape");
  assert.equal(await back.count(), 0);
  assert.equal(await plans.evaluate((node) => node === document.activeElement), true);
  assert(await filter.isVisible());
  assert(await board.getByRole("button", { name: "Plan history", exact: true }).isVisible());

  state.board.tasks = [{
    id: "99999999-9999-4999-8999-999999999999", from: "lead", to: "lead",
    goal: "Review evidence", done_when: "Rollout is verified", artifacts: [], claimed: false,
  }];
  let releaseClaim;
  const claimPending = new Promise((resolve) => { releaseClaim = resolve; });
  t.after(() => releaseClaim());
  state.agentAfterRequest = ({ action }) => action === "agent.claim" ? claimPending : undefined;
  await refresh.click();
  await board.getByRole("button", { name: "Claim next · lead", exact: true }).click();
  await poll(() => calls.some(({ request }) => request.action === "agent.claim"));
  await plans.click();
  releaseClaim();
  await board.getByText("Claimed Review evidence.", { exact: true }).waitFor();
  await page.waitForFunction(() => !document.getElementById("board-operation-submit").hasAttribute("aria-disabled"));
  assert.equal(await back.evaluate((node) => node === document.activeElement), true);
  assert.equal(await board.getByRole("region", { name: "Task details", exact: true }).isVisible(), false);
});

test("New goal scrolls its long fields from the fixed Back action", async (t) => {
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
  const screenshot = screenshotPath("browser-agent-board-draft-selection.png");
  if (screenshot) await captureScreenshot(page, draft, { path: screenshot });
  await page.keyboard.insertText("Verify");
  assert.equal(await goal.inputValue(), "Verify the platform build");

  const notice = page.getByTestId("workbench-status");
  await notice.evaluate((node) => { node.textContent = "Workspace settings saved."; });
  const noticeBounds = await notice.boundingBox();
  assert(noticeBounds.y + noticeBounds.height <= create.y, "Notices should clear Create goal");
  await notice.evaluate((node) => { node.textContent = ""; });

  await page.setViewportSize({ width: 1020, height: 220 });
  const taskList = board.locator("#board-destinations");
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
  await board.getByRole("button", { name: "View goals", exact: true }).click();
  assert.equal(await goal.inputValue(), "Verify the platform build");
  const plansBack = board.getByRole("button", { name: "Back to tasks", exact: true });
  await plansBack.click();
  assert.equal(await goal.inputValue(), "Verify the platform build");
  await board.getByRole("button", { name: "View goals", exact: true }).click();
  await page.keyboard.press("Escape");
  assert.equal(await draft.isVisible(), false);
  // New goal stays on the tabs' row in the Goals view, so focus returns to the control that opened the draft.
  const newGoal = board.locator("#board-new-goal");
  assert.equal(await newGoal.evaluate((node) => node === document.activeElement), true);
  assert(await plansBack.isVisible());
});

test("Agent Board scrolls the task list independently of its inspector", async (t) => {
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
  const list = board.locator("#board-destinations");
  const last = reviewTask(page, list, "Review change 18");
  await last.scrollIntoViewIfNeeded();
  assert(await list.evaluate((node) => node.scrollTop > 0));
  assert.equal(await list.getByRole("button", { name: /^(Previous|Next)$/ }).count(), 0);
  await page.setViewportSize({ width: 1200, height: 620 });
  await last.scrollIntoViewIfNeeded();
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-agent-board-list-scroll.png") });
  await last.click();
  const inspector = board.getByRole("region", { name: "Task details", exact: true });
  const before = await list.evaluate((node) => node.scrollTop);
  await inspector.getByRole("button", { name: "Approve task", exact: true }).scrollIntoViewIfNeeded();
  assert(await inspector.evaluate((node) => node.scrollTop > 0));
  assert.equal(await list.evaluate((node) => node.scrollTop), before);
  const inspectorOffset = await inspector.evaluate((node) => node.scrollTop);
  await board.getByRole("button", { name: "Refresh board", exact: true }).press("Home");
  assert.equal(await list.evaluate((node) => node.scrollTop), 0);
  assert.equal(await inspector.evaluate((node) => node.scrollTop), inspectorOffset);
  await inspector.getByRole("button", { name: "Back to Tasks", exact: true }).click();
  assert(await last.evaluate((node) => node === document.activeElement));
});

test("Agent Board keeps Back visible while reading a long task brief", async (t) => {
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
  const refresh = board.getByRole("button", { name: "Refresh board", exact: true });
  assert.equal((await refresh.innerText()).trim(), "", "compact Refresh uses the icon");
  assert.equal(await refresh.getAttribute("title"), "Refresh board");
  await refresh.press("Tab");
  await page.keyboard.press("Shift+Tab");
  assert(await refresh.evaluate((button) => button.matches(":focus-visible")));
  await refresh.locator(".board-refresh-tooltip").waitFor();
  await refresh.click();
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
  const criteria = details.locator("dd").filter({ hasText: "Check each deployment note" });
  const verifyBriefWrapping = async () => {
    const textEdges = await criteria.evaluate((definition) => {
      const range = document.createRange();
      range.selectNodeContents(definition);
      const fragments = [...range.getClientRects()];
      const first = fragments[0];
      // Preserved whitespace can produce several fragments on the same line.
      const second = fragments.find((fragment) => fragment.top > first.top + 1);
      return {
        label: definition.previousElementSibling.getBoundingClientRect().left,
        first: first.left,
        second: second?.left,
        visibleWidth: definition.closest("dl").clientWidth,
      };
    });
    assert(textEdges.first > textEdges.label + 30);
    assert(Math.abs(textEdges.second - textEdges.label) < 1,
      `continuation lines use the full brief width (${JSON.stringify(textEdges)})`);
    assert(textEdges.visibleWidth > 290);
  };
  await verifyBriefWrapping();
  await refresh.focus();
  await page.setViewportSize({ width: 1320, height: 680 });
  await page.waitForFunction(() => document.getElementById("reload-board").previousElementSibling?.id === "board-heading");
  assert(await refresh.evaluate((button) => button === document.activeElement));
  assert.equal((await refresh.innerText()).trim(), "");
  const titleBounds = await board.getByRole("heading", { name: "Agent Board", exact: true }).boundingBox();
  const refreshBounds = await refresh.boundingBox();
  assert.equal(refreshBounds.width, 36);
  assert(Math.abs(refreshBounds.x - titleBounds.x - titleBounds.width - 8) < 1);
  assert(Math.abs(refreshBounds.y - titleBounds.y + (refreshBounds.height - titleBounds.height) / 2) < 1);
  await verifyBriefWrapping();
  const reviewImage = screenshotPath("browser-agent-board-inspector-toolbar.png");
  if (reviewImage) await captureScreenshot(page, details, { path: reviewImage });
  await page.setViewportSize({ width: 376, height: 480 });
  assert(await details.getByRole("listitem").filter({ hasText: "tests/report.txt" }).isVisible());
  const back = details.getByRole("button", { name: "Back to Tasks", exact: true });
  const approve = details.getByRole("button", { name: "Approve task", exact: true });
  const reject = details.getByRole("button", { name: "Reject task", exact: true });
  const cancel = details.getByRole("button", { name: "Cancel task", exact: true });
  const redispatch = details.getByRole("button", { name: "Cancel and redispatch", exact: true });
  const assertActionRows = async (targetHeight) => {
    const [left, right, cancelBox, redispatchBox] = await Promise.all(
      [approve, reject, cancel, redispatch].map((control) => control.boundingBox()));
    assert.equal(left.y, right.y);
    assert(left.x < right.x && right.y < cancelBox.y && cancelBox.y < redispatchBox.y);
    assert.equal(cancelBox.x, left.x);
    assert.equal(redispatchBox.x, left.x);
    assert.equal(cancelBox.width, right.x + right.width - left.x);
    assert.equal(redispatchBox.width, cancelBox.width);
    assert([left, right, cancelBox, redispatchBox].every((box) => box.height === targetHeight));
  };
  await page.setViewportSize({ width: 320, height: 480 });
  await assertActionRows(29);
  assert.equal(await redispatch.getAttribute("data-icon"), "forward");
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  await assertActionRows(44);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: false });
  await cdp.detach();
  await page.setViewportSize({ width: 376, height: 480 });
  assert((await approve.boundingBox()).y > 480);
  assert(await page.evaluate(() => {
    const pageBounds = document.scrollingElement;
    return pageBounds.scrollHeight === pageBounds.clientHeight;
  }), "the inspector should use only one scrollbar when its header fits");
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  const backTop = (await back.boundingBox()).y;
  await refresh.press("End");
  assert(await details.evaluate((node) => node.scrollHeight - node.clientHeight - node.scrollTop < 1));
  assert(await refresh.evaluate((button) => button === document.activeElement));
  assert.equal((await back.boundingBox()).y, backTop);
  await refresh.press("Home");
  assert.equal(await details.evaluate((node) => node.scrollTop), 0);
  const inlineBounds = await details.boundingBox();
  await page.mouse.move(inlineBounds.x + inlineBounds.width / 2, inlineBounds.y + 110);
  await page.mouse.wheel(0, 24);
  await page.waitForFunction(() => document.getElementById("board-detail").scrollTop > 0);
  assert.equal(await details.evaluate((node) => node.scrollTop), 24);
  assert.equal((await back.boundingBox()).y, backTop);
  if (capture) await page.screenshot({ path: join(capture, "browser-agent-board-inspector-partial.png") });
  await back.focus();
  await page.keyboard.press("End");
  assert(await details.evaluate((node) => node.scrollHeight - node.clientHeight - node.scrollTop < 1));
  assert(await back.evaluate((node) => node === document.activeElement));
  const bounds = await back.boundingBox();
  assert(bounds.y >= 0 && bounds.y + bounds.height <= 480);
  assert(await back.evaluate((node) => {
    const rect = node.getBoundingClientRect();
    return node.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
  }));
  if (capture) await page.screenshot({ path: join(capture, "browser-agent-board-inspector-back.png") });
  await back.click();
  await details.waitFor({ state: "hidden" });
  assert(await opener.evaluate((node) => node === document.activeElement));
  await opener.click();
  const navigation = board.getByRole("navigation", { name: "Agent Board destinations", exact: true });
  const participants = navigation.getByRole("button", { name: "Participants", exact: true });
  assert(await participants.isVisible());
  await participants.click();
  await details.waitFor({ state: "hidden" });
  assert.equal(await participants.getAttribute("aria-current"), "true");
  assert(await participants.evaluate((node) => node === document.activeElement));

  await navigation.getByRole("button", { name: "Tasks", exact: true }).click();
  for (const [width, height] of [[376, 194], [744, 320]]) {
    await page.setViewportSize({ width, height });
    await opener.click();
    await back.scrollIntoViewIfNeeded();
    const shortBack = await back.boundingBox();
    assert(shortBack.y >= 0 && shortBack.y + shortBack.height <= height);
    assert(await back.evaluate((node) => {
      const { x, y, width, height } = node.getBoundingClientRect();
      return node.contains(document.elementFromPoint(x + width / 2, y + height / 2));
    }), `Back remains clickable at ${width}×${height}`);
    await back.click();
    await details.waitFor({ state: "hidden" });
  }
});

test("Agent Board task rows identify recipients when goals match", async (t) => {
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
  const taskList = board.locator("#board-task-list");
  const cards = taskList.locator(".board-task-card");
  await cards.last().waitFor();
  assert.equal(await cards.count(), participants.length);
  for (const [i, name] of participants.entries()) {
    const card = cards.nth(i);
    const row = card.getByRole("button", { name: goal, exact: true });
    const recipient = card.getByText("To " + name, { exact: true });
    const [bounds, title, metadata] = await Promise.all([
      row.boundingBox(), row.getByText(goal, { exact: true }).boundingBox(), recipient.boundingBox(),
    ]);
    assert(bounds && title && metadata && metadata.width > 10);
    assert(title.y + title.height < metadata.y);
    assert(metadata.x > bounds.x && metadata.x + metadata.width <= Math.min(320, bounds.x + bounds.width));
    assert(metadata.y >= bounds.y && metadata.y + metadata.height <= bounds.y + bounds.height);
    assert.equal(await row.evaluate((node) =>
      document.getElementById(node.getAttribute("aria-describedby"))?.textContent), "To " + name);
  }
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.setViewportSize({ width: 1440, height: 800 });
    await board.screenshot({ path: join(capture, "browser-agent-board-task-recipients.png") });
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
  await details.getByText(/recipient is offline/).waitFor();
  assert.equal(await page.evaluate(() => document.activeElement.textContent), task.goal);
  const redispatch = details.getByRole("button", { name: "Cancel and redispatch", exact: true });
  await redispatch.focus();
  state.board.participants[1].online = true;
  await page.evaluate(() => document.dispatchEvent(new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
  await redispatch.waitFor({ state: "hidden" });
  const back = details.getByRole("button", { name: "Back to Tasks", exact: true });
  assert(await back.evaluate((node) => node === document.activeElement));
  await details.getByRole("button", { name: "Cancel task", exact: true }).waitFor();
  assert(await inspect.isHidden());
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await page.setViewportSize({ width: 1440, height: 720 });
  assert(await inspect.isVisible());
  const [card, panel] = await Promise.all([inspect.boundingBox(), details.boundingBox()]);
  assert(card.x < panel.x, "wide task details share the row with the list");
  await page.keyboard.press("Escape");
  assert(await inspect.evaluate((node) => node === document.activeElement));
  await inspect.click();
  state.agentBeforeRequest = (request) => {
    if (request.action === "agent.approve") state.board.proposals = state.board.proposals.filter(({ id }) => id !== task.id);
  };
  await details.getByRole("button", { name: "Approve task", exact: true }).click();
  await board.getByText(/no pending task proposal/i).waitFor();
  await details.getByText("This task is no longer active.").waitFor();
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

test("Agent Board manual refresh preserves focus and coalesces repeated activation", async (t) => {
  const { page, state, calls } = await start(t);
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
  await board.getByRole("button", { name: "Participants", exact: true }).click();
  const participants = board.getByRole("region", { name: "Participants", exact: true });
  await participants.getByRole("button", { name: "Direct dispatch", exact: true }).click();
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
  await participants.getByText("Unsaved: Direct dispatch", { exact: true }).waitFor();
  await save.click();
  await board.getByText("Approval mode updated.", { exact: true }).waitFor();
  assert.equal(calls.filter(({ request }) => request.action === "agent.set_approval_mode").length, 1);
});

test("Agent Board rechecks registration when the daemon changes during terminal preflight", async (t) => {
  const { page, state, calls } = await start(t, userWorkspace, suppressBackgroundWorkspacePoll);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Participants", exact: true }).click();
  await board.locator(`#board-registration button[data-focus-key="${fixture.pane}"]`).click();
  const editor = board.getByRole("region", { name: "Register participant", exact: true });
  const name = editor.getByLabel("Participant name", { exact: true });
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
  const submit = editor.getByRole("button", { name: "Register participant", exact: true });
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
  await board.getByText("Participant registered.", { exact: true }).waitFor();
  assert.equal(calls.filter(({ request }) => request.action === "agent.join").length, 1);
});

test("Agent Board refreshes Participants independently when the board read fails", async (t) => {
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
  const boardFailure = board.getByText("Fixture board unavailable", { exact: true });
  await boardFailure.waitFor();
  await board.getByRole("button", { name: "Participants", exact: true }).click();
  const participants = board.getByRole("region", { name: "Participants", exact: true });
  const refresh = participants.getByRole("button", { name: "Refresh participants", exact: true });
  await refresh.waitFor({ timeout: 3000 });
  assert(await refresh.evaluate((node) =>
    getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/refresh.svg")));
  assert.equal((await refresh.boundingBox()).width, 44);
  await page.setViewportSize({ width: 816, height: 493 });
  assert.equal((await refresh.boundingBox()).width, 36);
  const actions = (action) => calls.filter(({ request }) => request.action === action).map(({ request }) => request);
  const boardReads = actions("agent.board").length;
  const status = participants.getByRole("status");
  await refresh.press("Enter");
  await status.getByText("Refreshing participants…", { exact: true }).waitFor();
  assert.equal(await refresh.getAttribute("aria-disabled"), "true");
  await refresh.evaluate((button) => button.click());
  await poll(() => actions("agent.list").length === 1);
  release("Fixture roster unavailable");
  await status.getByText(/Fixture roster unavailable/).waitFor();
  assert.equal(await refresh.getAttribute("aria-disabled"), null);
  assert(await refresh.evaluate((button) => button === document.activeElement));

  state.agentBeforeRequest = ({ action }) => action === "agent.board" ? "Fixture board unavailable" : undefined;
  await refresh.press("Enter");
  await status.getByText("Participants refreshed.", { exact: true }).waitFor();
  await participants.getByRole("heading", { name: "lead", exact: true }).waitFor();
  await participants.getByRole("heading", { name: "reviewer", exact: true }).waitFor();
  await participants.getByText("Orchestrator · Online", { exact: true }).waitFor();
  assert(await boardFailure.isVisible());
  assert.equal(await participants.getByRole("group", { name: "Approval policy", exact: true }).count(), 0);
  assert.equal(await participants.getByRole("button", { name: /^Register participant/ }).count(), 0);
  assert(await refresh.evaluate((button) => button === document.activeElement));
  assert.deepEqual(actions("agent.list"), [
    { action: "agent.list", workspace_id: fixture.workspace },
    { action: "agent.list", workspace_id: fixture.workspace },
  ]);
  assert.equal(actions("agent.board").length, boardReads);
  const tooltip = await refresh.locator(".board-refresh-tooltip").boundingBox();
  assert(tooltip.y + tooltip.height <= (await status.boundingBox()).y);
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.mouse.move(0, 0);
    await page.screenshot({ path: join(capture, "browser-agent-board-participants-refresh.png") });
  }
  state.agentBeforeRequest = undefined;
  await board.getByRole("button", { name: "Refresh board", exact: true }).click();
  await participants.getByRole("group", { name: "Approval policy", exact: true }).waitFor();
  await boardFailure.waitFor({ state: "hidden" });
  assert.equal(await participants.getByRole("button", { name: /^Register participant/ }).count(), 0);
});

test("Agent Board Tasks refresh reports whether its goal plans were refreshed", async (t) => {
  const { page, state } = await start(t);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const plans = board.getByRole("button", { name: "View goals", exact: true });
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

test("Agent Board section tabs scroll long Inbox and Activity lists with the keyboard", async (t) => {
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
  await page.setViewportSize({ width: 376, height: 610 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const list = board.locator("#board-destinations");
  for (const [section, listId, viewport] of [
    ["Inbox", "#inbox-list", { width: 376, height: 610 }],
    ["Activity", "#board-timeline-list", { width: 1120, height: 690 }],
  ]) {
    await page.setViewportSize(viewport);
    const tab = board.getByRole("navigation", { name: "Agent Board destinations" })
      .getByRole("button", { name: section, exact: true });
    await tab.press("Enter");
    await board.locator(listId).getByText(/Scroll fixture message 48/).waitFor();
    assert(await list.evaluate((area) => area.scrollHeight > 2 * area.clientHeight));
    await page.keyboard.press("PageDown");
    assert(await list.evaluate((area) => area.scrollTop > 0), section + " scrolls from the tab");
    await page.keyboard.press("End");
    assert(await list.evaluate((area) => area.scrollHeight - area.clientHeight - area.scrollTop < 1));
    await page.keyboard.press("PageUp");
    assert(await list.evaluate((area) => area.scrollTop > 0 && area.scrollHeight - area.clientHeight - area.scrollTop > 0));
    await page.keyboard.press("Home");
    assert.equal(await list.evaluate((area) => area.scrollTop), 0);
    assert(await tab.evaluate((node) => node === document.activeElement));
    const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
    if (capture) {
      await page.keyboard.press("End");
      await page.screenshot({ path: join(capture, "browser-board-keyboard-" + section.toLowerCase() + ".png") });
    }
  }
});

test("Agent Board Activity uses the shared event labels", async (t) => {
  const cases = require("../fixtures/agent-board-activity.json");
  const { page, state } = await start(t, userWorkspace,
    (page) => page.emulateMedia({ colorScheme: "dark" }));
  state.board.recent = cases.map(({ event }) => event);
  await page.setViewportSize({ width: 940, height: 720 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Activity", exact: true }).press("Enter");
  const list = board.locator("#board-timeline-list");
  const result = list.getByRole("button", { name: "Blocked · reviewer · Check release notes", exact: true });
  await result.waitFor();
  assert.deepEqual(await result.evaluate((node) => {
    const style = getComputedStyle(node);
    const icon = getComputedStyle(node, "::before");
    return {
      alignment: style.justifyContent, height: node.offsetHeight, iconHeight: icon.height,
      icon: icon.maskImage.includes("/workbench-icons/chevron-right.svg"),
    };
  }), { alignment: "flex-start", height: 29, iconHeight: "14px", icon: true });
  const labels = await list.getByRole("listitem").evaluateAll((items) => items.map((item) =>
    (item.querySelector("button") ?? item).textContent));
  assert.deepEqual(labels, cases.map(({ label }) => label).reverse());
  await list.getByText("Suite failed", { exact: true }).waitFor();
  const screenshot = screenshotPath("browser-board-activity-labels.png");
  if (screenshot) await captureScreenshot(page, page, { path: screenshot });

  await page.setViewportSize({ width: 320, height: 720 });
  const name = "a".repeat(64);
  state.board.recent = [...state.board.recent, { ...cases.at(-1).event, sequence: 13, name }];
  await board.getByRole("button", { name: "Refresh board", exact: true }).press("Enter");
  const longResult = list.getByRole("button", { name: `Blocked · ${name} · Check release notes`, exact: true });
  assert.deepEqual(await longResult.evaluate((node) => {
    const caption = node.querySelector("span");
    const board = node.closest("#agent-board");
    return {
      height: node.offsetHeight,
      fitsBoard: node.getBoundingClientRect().right <= board.getBoundingClientRect().right,
      clipped: caption.scrollWidth > caption.clientWidth,
      overflow: getComputedStyle(caption).textOverflow,
    };
  }), { height: 29, fitsBoard: true, clipped: true, overflow: "ellipsis" });
});

test("board_activity_filters keeps retained results and resolves captured task titles", async (t) => {
  const cases = require("../fixtures/agent-board-activity.json");
  const { page, state } = await start(t);
  const expired = {
    ...cases.at(-1).event, sequence: 13, task: "abcdef12-0000-4000-8000-000000000002",
    name: "observer", result: "Older blocked result",
  };
  state.board.recent = [...cases.map(({ event }) => event), expired];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Activity", exact: true }).press("Enter");
  const activity = board.getByRole("region", { name: "Activity", exact: true });
  const list = activity.locator("#board-timeline-list");
  await list.getByText("Suite failed", { exact: true }).waitFor();
  const category = activity.getByRole("group", { name: "Activity type" });
  assert.equal(await category.getByRole("button", { name: "All", exact: true }).getAttribute("aria-pressed"), "true");
  await category.getByRole("button", { name: "Messages", exact: true }).press("Enter");
  assert.deepEqual(await list.getByRole("listitem").allTextContents(), ["reviewer → lead · Build log attached"]);
  await category.getByRole("button", { name: "Results", exact: true }).press("Enter");
  const participant = activity.getByRole("combobox", { name: "Activity participant", exact: true });
  await participant.selectOption("reviewer");
  assert.equal(await list.getByRole("listitem").count(), 1);
  await list.getByRole("button", { name: /Blocked.*Check release notes/ }).waitFor();
  await participant.selectOption("observer");
  await list.getByRole("button", { name: /Blocked.*observer/ }).press("Enter");
  const detail = board.getByRole("region", { name: "Result details", exact: true });
  await detail.getByText("Task " + expired.task, { exact: true }).waitFor();
  await detail.getByRole("button", { name: "Create follow-up", exact: true }).waitFor();
  await detail.getByRole("button", { name: "Back to Activity", exact: true }).press("Enter");
  await category.getByRole("button", { name: "Messages", exact: true }).press("Enter");
  await activity.getByRole("status").getByText("No events match these filters.").waitFor();
  await participant.selectOption("");
  await category.getByRole("button", { name: "All", exact: true }).press("Enter");
  assert.equal(await list.getByRole("listitem").count(), cases.length + 1);
});

test("Agent Board filters paged Activity without losing the result brief", async (t) => {
  const cases = require("../fixtures/agent-board-activity.json");
  const proposal = cases.find(({ event }) => event.kind === "task_proposed").event;
  const completion = cases.find(({ event }) => event.kind === "task_finished").event;
  const { page, state, calls } = await start(t, userWorkspace, suppressBackgroundWorkspacePoll);
  state.board.recent = [
    { ...proposal, sequence: 1 },
    ...Array.from({ length: 64 }, (_, index) => ({
      sequence: index + 2, kind: "message", from: "lead", to: "reviewer", text: "Message " + (index + 1),
    })),
    { ...completion, sequence: 66 },
  ];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Activity", exact: true }).click();
  const activity = board.getByRole("region", { name: "Activity", exact: true });
  const category = activity.getByRole("group", { name: "Activity type" });
  const participant = activity.getByRole("combobox", { name: "Activity participant" });
  const messages = category.getByRole("button", { name: "Messages", exact: true });
  const list = activity.locator("#board-timeline-list");
  await messages.press("Enter");
  assert.equal(await messages.getAttribute("aria-pressed"), "true");
  for (const name of ["lead", "reviewer"]) {
    await participant.selectOption(name);
    await list.getByText("lead → reviewer · Message 1", { exact: true }).waitFor();
    assert.equal(await list.getByRole("listitem").count(), 64);
  }
  await category.getByRole("button", { name: "Results", exact: true }).press("Enter");
  const result = list.getByRole("button", { name: /Blocked.*Check release notes/ });
  await result.press("Enter");
  const details = board.getByRole("region", { name: "Result details", exact: true });
  await details.getByText("Notes reviewed", { exact: true }).waitFor();
  await page.keyboard.press("Escape");
  assert(await result.evaluate((node) => node === document.activeElement));
  assert.deepEqual(calls.filter(({ request }) => request.action === "agent.timeline")
    .map(({ request }) => request.after), [0, 64]);
  await participant.selectOption("lead");
  await activity.getByText("No events match these filters.", { exact: true }).waitFor();
});

test("Agent Board Activity distinguishes loading, failure, and an empty result", async (t) => {
  const { page, state } = await start(t);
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
  await board.getByRole("button", { name: "Activity", exact: true }).click();
  await started;
  const status = board.locator("#timeline-status");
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
  await page.setViewportSize({ width: 1120, height: 720 });
  assert.equal(await status.textContent(), "Loading activity…");
  await refresh.press("Enter");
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
  await status.getByText("The Agent Board has no recorded activity.", { exact: true }).waitFor();
  assert.equal(await board.locator("#board-status").textContent(), "");
  await refresh.press("Enter");
  await board.getByText("Board refreshed.", { exact: true }).waitFor();
  await status.getByText("The Agent Board has no recorded activity.", { exact: true }).waitFor();

  state.board.recent = [{ sequence: 12, kind: "message", from: "lead", to: "builder", text: "Checks recorded" }];
  await refresh.press("Enter");
  await board.getByText("Board refreshed.", { exact: true }).waitFor();
  const retained = board.locator("#board-timeline-list").getByText(/Checks recorded/);
  await retained.waitFor();
  state.agentBeforeRequest = (request) => request.action === "agent.timeline" ? "Activity refresh unavailable" : undefined;
  await refresh.press("Enter");
  await board.getByText("Could not refresh activity.", { exact: true }).waitFor();
  assert(await retained.isVisible());
  assert.equal(await status.textContent(), "Activity refresh unavailable");
  assert.notEqual(await status.getAttribute("data-error"), null);
  await page.setViewportSize({ width: 320, height: 720 });
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await board.screenshot({ path: join(capture, "browser-agent-board-activity-retry.png") });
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

test("a short Agent Board Inbox keeps the shared terminal action reachable by touch", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, state } = await start(t, workspace, undefined, { hasTouch: true });
  const reviewer = "reviewer-testing-subproject-west";
  const recipient = "reviewer-testing-subproject-east";
  state.board.orchestrator = reviewer;
  state.board.participants = [
    { name: reviewer, pane: fixture.pane, online: true },
    { name: recipient, pane: secondPane, online: true },
  ];
  state.board.recent = Array.from({ length: 18 }, (_, index) => ({
    sequence: index + 1, kind: "message", from: reviewer, to: recipient, text: "Report " + index + " " + "Abc".repeat(60),
  }));
  await page.setViewportSize({ width: 320, height: 262 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).tap();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Inbox", exact: true }).tap();
  const inbox = board.getByRole("region", { name: "Inbox", exact: true });
  const picker = inbox.getByRole("combobox", { name: "Inbox recipient" });
  await picker.tap();
  await picker.selectOption(recipient);
  const message = inbox.getByText(/^Report 17 /).first();
  await message.waitFor();
  await message.scrollIntoViewIfNeeded();
  assert(await board.locator("#board-destinations").evaluate((node) => node.scrollTop > 0));
  assert(await picker.evaluate((node) => {
    const rect = node.getBoundingClientRect();
    return rect.height >= 44 && rect.top >= 0 && rect.bottom <= innerHeight;
  }));
  const back = page.getByRole("navigation", { name: "Workspace views" })
    .getByRole("button", { name: "Terminals", exact: true });
  assert(await back.evaluate((node) => {
    const rect = node.getBoundingClientRect();
    return rect.top >= 0 && rect.bottom <= innerHeight &&
      node.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
  }));
  await back.tap();
  await board.waitFor({ state: "hidden" });
});

test("Agent Board keeps the Inbox thread beside a long roster at wide widths", async (t) => {
  const { page, state } = await start(t, userWorkspace, undefined, { deviceScaleFactor: 1.5 });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.evaluate((workspace) => localStorage.setItem("daedalus.browser.inbox." + workspace, "reviewer"), fixture.workspace);
  state.board.orchestrator = "lead";
  const members = ["lead", ...Array.from({ length: 23 }, (_, index) => "member-" + String(index + 1).padStart(2, "0")), "reviewer"];
  state.board.participants = members.map((name) => ({
    name, pane: fixture.pane, online: true,
  }));
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Inbox", exact: true }).press("Enter");
  const inbox = board.getByRole("region", { name: "Inbox", exact: true });
  await inbox.getByRole("heading", { name: "Inbox for reviewer", exact: true }).waitFor();
  const roster = inbox.getByRole("list", { name: "Inbox participants", exact: true });
  assert((await roster.boundingBox()).x < (await inbox.getByRole("heading", { name: "Inbox for reviewer" }).boundingBox()).x);
  const choice = inbox.getByRole("button", { name: "Open inbox · lead", exact: true });
  const inboxRefresh = inbox.getByRole("button", { name: "Refresh inbox", exact: true });
  const boardRefresh = board.getByRole("button", { name: "Refresh board", exact: true });
  await choice.press("Enter");
  const heading = inbox.getByRole("heading", { name: "Inbox for lead", exact: true });
  const status = inbox.getByRole("status");
  await status.getByText("No messages or tasks in this inbox.").waitFor();
  assert(await heading.evaluate((node) => {
    const scrollport = node.closest("#board-destinations").getBoundingClientRect();
    const { top, bottom } = node.parentElement.getBoundingClientRect();
    return node === document.activeElement && getComputedStyle(node).outlineStyle === "none" &&
      top >= scrollport.top - 1 && bottom <= scrollport.bottom;
  }));
  assert.equal(await choice.getAttribute("aria-current"), "true");
  assert.equal((await choice.boundingBox()).height, 29);
  assert.equal((await inboxRefresh.boundingBox()).height, 29);
  const refreshBox = await boardRefresh.boundingBox();
  assert.equal(refreshBox.height, 29);
  assert(refreshBox.x < (await heading.boundingBox()).x);
  assert(await status.evaluate((node) => node.getBoundingClientRect().bottom <=
    node.closest("#board-destinations").getBoundingClientRect().bottom));
  assert(await board.getByRole("heading", { name: "Agent Board", exact: true })
    .evaluate((node) => node.getBoundingClientRect().top >= 0));
  await page.keyboard.press("Tab");
  assert(await inboxRefresh.evaluate((node) => {
    const style = getComputedStyle(node);
    return node === document.activeElement && style.outlineStyle === "none" && style.boxShadow.includes("0px -2px");
  }));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-agent-board-inbox-reveal.png") });
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  assert(await page.evaluate(() => matchMedia("(pointer: coarse)").matches));
  for (const control of [choice, inboxRefresh, boardRefresh]) {
    assert(await control.evaluate((node) => {
      const face = getComputedStyle(node, "::after");
      const faceHeight = parseFloat(face.height) + parseFloat(face.borderTopWidth) + parseFloat(face.borderBottomWidth);
      return faceHeight === 29 && node.getBoundingClientRect().height >= 44;
    }));
  }
});

test("Agent Board Inbox shows retry feedback beside the cached thread", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, state, calls } = await start(t, workspace, (page) => page.emulateMedia({ colorScheme: "dark" }));
  await page.setViewportSize({ width: 320, height: 640 });
  state.board.orchestrator = "lead";
  state.board.participants = [
    { name: "builder", pane: fixture.pane, online: true },
    { name: "lead", pane: secondPane, online: true },
  ];
  state.board.recent = [
    { sequence: 1, kind: "message", from: "lead", to: "builder", text: "The build is ready." },
  ];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const destinations = board.getByRole("navigation", { name: "Agent Board destinations" });
  assert.deepEqual(await destinations.getByRole("button").allTextContents(), ["Tasks", "Participants", "Inbox", "Activity"]);
  assert(await destinations.getByRole("button").evaluateAll((buttons) => buttons.every((button) => {
    const range = document.createRange();
    range.selectNodeContents(button);
    const text = range.getBoundingClientRect();
    const bounds = button.getBoundingClientRect();
    const icon = getComputedStyle(button, "::before");
    return text.width > 0 && text.left >= bounds.left && text.right <= bounds.right && icon.height === "10px";
  })), "the compact tab buttons contain the complete label and compact icon");
  await board.getByRole("button", { name: "Inbox", exact: true }).press("Enter");
  const inbox = board.getByRole("region", { name: "Inbox", exact: true });
  const status = inbox.getByRole("status");
  const refresh = inbox.getByRole("button", { name: "Refresh inbox", exact: true });
  const message = inbox.getByText("The build is ready.", { exact: true });
  await message.waitFor();
  assert.deepEqual(await message.evaluate((body) => {
    const row = body.closest("li");
    const author = row.querySelector(".inbox-message-author");
    const metrics = author.getBoundingClientRect();
    const text = body.getBoundingClientRect();
    const bounds = row.getBoundingClientRect();
    const margin = parseFloat(getComputedStyle(row).marginBlockEnd);
    return { top: metrics.top - bounds.top, gap: text.top - metrics.bottom,
      inset: text.left - bounds.left, pitch: bounds.height + margin };
  }), { top: 4, gap: 4, inset: 9, pitch: 42 });
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(() => release());
  state.agentBeforeRequest = ({ action }) => action === "agent.inbox" ? held : undefined;
  const count = () => calls.filter(({ request }) => request.action === "agent.inbox").length;
  const previous = count();
  await refresh.press("Enter");
  await poll(() => count() === previous + 1);
  await status.getByText("Loading inbox…", { exact: true }).waitFor();
  await refresh.press("Enter");
  assert.equal(count(), previous + 1);
  assert(await message.isVisible());

  release("Fixture inbox unavailable.");
  await status.getByText("Could not refresh inbox. Fixture inbox unavailable.", { exact: true }).waitFor();
  assert.equal(await status.getAttribute("data-error"), "");
  assert.equal(await board.locator("#board-status").getByText("Fixture inbox unavailable.").count(), 0);
  assert(await message.isVisible());
  assert(await refresh.evaluate((node) => node === document.activeElement));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.mouse.move(0, 0);
    await page.screenshot({ path: join(capture, "browser-inbox-refresh-failed.png") });
  }

  state.agentBeforeRequest = null;
  state.board.recent.push({ sequence: 2, kind: "message", from: "lead", to: "builder", text: "Please review the log." });
  await refresh.press("Enter");
  await inbox.getByText("Please review the log.", { exact: true }).waitFor();
  await status.getByText("2 messages", { exact: true }).waitFor();
  assert.equal(await status.getAttribute("data-error"), null);
  assert(await message.isVisible());
  assert(await refresh.evaluate((node) => node === document.activeElement));

  const inboxImage = screenshotPath("browser-inbox.png");
  if (inboxImage) await captureScreenshot(page, page, { path: inboxImage });

  const formatted = "Review the build output before handing the verification back to the lead.\n\n" +
    "  Run the smoke checks and share the output.\n" + "W".repeat(72);
  state.board.recent.push({ sequence: 3, kind: "message", from: "lead", to: "builder", text: formatted });
  await refresh.press("Enter");
  await status.getByText("3 messages", { exact: true }).waitFor();
  const wrapped = inbox.locator(".inbox-message-body").first();
  assert.equal(await wrapped.textContent(), formatted);
  assert(await wrapped.evaluate((body) => {
    const { whiteSpace, lineHeight } = getComputedStyle(body);
    return whiteSpace === "pre-wrap" &&
      body.clientHeight > 4 * parseFloat(lineHeight) && body.scrollWidth <= body.clientWidth;
  }));
  if (capture) {
    await page.setViewportSize({ width: 376, height: 700 });
    await wrapped.scrollIntoViewIfNeeded();
    await page.screenshot({ path: join(capture, "browser-inbox-message-wrap.png") });
  }
});

const inboxScenario = require("../fixtures/workbench-ux-scenarios.json").board_participants_and_inbox;
test(inboxScenario.id + " keeps the compact thread reachable and ignores a retired reply", async (t) => {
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
  state.agentBoards.set(nextWorkspace.id, emptyAgentBoard());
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
  let release;
  const pending = new Promise((resolve) => { release = resolve; });
  t.after(release);
  state.agentAfterRequest = (request) => request.action === "agent.inbox" && request.name === orchestrator
    ? pending : undefined;

  await page.setViewportSize({ width: 390, height: 640 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Participants", exact: true }).press("Enter");
  for (const [name, action, workload] of [
    [onlineAssignee, expected.primaryOnline, "1 in progress"],
    [offlineAssignee, expected.primaryOffline, "1 queued"],
  ]) {
    const row = board.locator(".board-participant").filter({ has: page.getByRole("heading", { name, exact: true }) });
    await row.waitFor();
    assert.match(await row.getByRole("button").first().innerText(), new RegExp(action));
    assert(await row.getByText(workload, { exact: false }).isVisible());
  }

  await board.getByRole("button", { name: "Inbox", exact: true }).press("Enter");
  const inbox = board.getByRole("region", { name: "Inbox", exact: true });
  const switcher = inbox.getByRole("combobox", { name: expected.recipientLabel });
  const heading = inbox.getByRole("heading", { name: "Inbox for " + orchestrator });
  await heading.waitFor();
  await switcher.waitFor();
  assert.equal(await switcher.locator("option").count(), seed.rosterSize);
  assert(await heading.evaluate((node) => node.getBoundingClientRect().bottom < innerHeight));
  await switcher.selectOption(offlineAssignee);
  await inbox.getByText(seed.selectedMessage, { exact: true }).waitFor();
  const retired = page.waitForResponse((response) => response.url().endsWith("/agent.inbox") &&
    response.request().postDataJSON()?.request.name === orchestrator);
  release();
  await retired;
  assert.equal(await inbox.getByText(seed.firstMessage, { exact: true }).count(), 0);
  await inbox.getByRole("button", { name: "Send a message", exact: true }).press("Enter");
  const compose = board.getByRole("region", { name: "Send a message", exact: true });
  assert.equal(await compose.getByLabel("Recipient", { exact: true }).inputValue(), offlineAssignee);
  await page.keyboard.press("Escape");

  await page.setViewportSize({ width: 1440, height: 900 });
  const roster = inbox.getByRole("list", { name: "Inbox participants", exact: true });
  assert((await roster.boundingBox()).x < (await inbox.getByRole("heading", { name: "Inbox for " + offlineAssignee }).boundingBox()).x);
  assert(!await switcher.isVisible());
  await page.getByTestId("workspace-" + nextWorkspace.id).click();
  await board.getByRole("button", { name: "Inbox", exact: true }).press("Enter");
  await inbox.getByText("No participants are registered.", { exact: true }).waitFor();
  assert.equal(await inbox.getByText(seed.selectedMessage, { exact: true }).count(), 0);
  assert(!calls.some(({ request }) => request.action === "agent.inbox" && request.workspace_id === nextWorkspace.id));
});

test("Agent Board Inbox follows roster changes at phone width", async (t) => {
  const { page, state, calls } = await start(t);
  const preference = "daedalus.browser.inbox." + fixture.workspace;
  await page.evaluate((key) => localStorage.setItem(key, "former"), preference);
  let releaseBoard;
  const pendingBoard = new Promise((resolve) => { releaseBoard = resolve; });
  t.after(releaseBoard);
  state.agentBeforeRequest = (request) => request.action === "agent.board" ? pendingBoard : undefined;
  const lead = { name: "lead", pane: fixture.pane, online: true };
  const worker = { name: "worker", pane: secondPane, online: false };
  const other = { name: "other", pane: replacementPane, online: false };
  state.board.participants = [lead, worker, other];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const tab = board.getByRole("button", { name: "Inbox", exact: true });
  const inbox = board.getByRole("region", { name: "Inbox", exact: true });
  await tab.press("Enter");
  releaseBoard();
  await board.getByRole("heading", { name: "Inbox for lead" }).waitFor();
  await poll(() => calls.some(({ request }) => request.action === "agent.inbox" && request.name === "lead"));
  assert(!calls.some(({ request }) => request.action === "agent.inbox" && request.name === "former"));
  assert.equal(await page.evaluate((key) => localStorage.getItem(key), preference), "");
  assert(await tab.evaluate((node) => node === document.activeElement));
  const picker = inbox.getByRole("combobox", { name: "Inbox recipient", exact: true });
  await picker.focus();
  state.board.participants = [lead, worker];
  await refreshAttentionFixture(page);
  await picker.locator('option[value="other"]').waitFor({ state: "detached" });
  assert(await picker.evaluate((node) => node === document.activeElement));
  assert.equal(await picker.inputValue(), "lead");
  state.board.participants = [worker];
  await refreshAttentionFixture(page);
  await board.getByRole("heading", { name: "Inbox for worker" }).waitFor();
  await poll(() => calls.some(({ request }) => request.action === "agent.inbox" && request.name === "worker"));
  assert.equal(await picker.inputValue(), "worker");
  assert(await picker.evaluate((node) => node === document.activeElement));
  await board.getByRole("button", { name: "Refresh inbox", exact: true }).focus();
  state.board.participants = [];
  await refreshAttentionFixture(page);
  await inbox.getByText("No participants are registered.", { exact: true }).waitFor();
  assert.equal(await board.getByRole("heading", { name: "Inbox for worker" }).count(), 0);
  assert(await tab.evaluate((node) => node === document.activeElement));
});

test("Agent Board scopes late Inbox and mutation replies across participants and workspaces", async (t) => {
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
    { sequence: 1, kind: "message", from: "worker", to: "lead", text: "Lead only" },
    { sequence: 2, kind: "message", from: "lead", to: "worker", text: "Worker only" },
  ];
  state.agentBoards.set(nextWorkspace.id, { mode: "require_approval", orchestrator: null, participants: [], proposals: [], tasks: [], recent: [] });
  let releaseInbox;
  const inboxPending = new Promise((resolve) => { releaseInbox = resolve; });
  let releaseWrite;
  const writePending = new Promise((resolve) => { releaseWrite = resolve; });
  t.after(() => { releaseInbox(); releaseWrite(); });
  state.agentAfterRequest = async (request) => {
    if (request.action === "agent.inbox" && request.name === "lead") await inboxPending;
    if (request.action === "agent.dispatch") await writePending;
  };
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Inbox", exact: true }).click();
  await board.getByRole("heading", { name: "Inbox for lead", exact: true }).waitFor();
  await board.getByText("Loading inbox…", { exact: true }).waitFor();
  const recipient = board.getByRole("region", { name: "Inbox", exact: true })
    .getByRole("combobox", { name: "Inbox recipient", exact: true });
  await recipient.focus();
  await recipient.selectOption("worker");
  await board.getByText(/Worker only/).waitFor();
  const leadResponse = page.waitForResponse((response) => response.url().endsWith("/agent.inbox") &&
    response.request().postDataJSON()?.request.name === "lead");
  releaseInbox();
  await leadResponse;
  assert.equal(await recipient.inputValue(), "worker");
  assert(await recipient.evaluate((node) => node === document.activeElement));
  assert.equal(await board.getByText(/Lead only/).count(), 0);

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
  assert.equal(await board.getByRole("button", { name: "Tasks", exact: true }).getAttribute("aria-current"), "true");
  const writeResponse = page.waitForResponse((response) => response.url().endsWith("/agent.dispatch"));
  releaseWrite();
  await writeResponse;
  assert.equal(await board.getByText("Task proposed for approval.", { exact: true }).count(), 0);
  if (await railToggle.getAttribute("aria-expanded") === "false") await railToggle.click();
  await page.getByTestId("workspace-" + workspace.id).click();
  await board.getByText(/Worker only/).waitFor();
  assert.equal(await recipient.inputValue(), "worker");
});

test("Agent Board offers a direct action for each setup stage", async (t) => {
  const { page, state } = await start(t, userWorkspace, (page) => page.emulateMedia({ colorScheme: "dark" }));
  await page.setViewportSize({ width: 320, height: 640 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const guidance = board.getByText("Register an open Agent terminal in Participants.", { exact: true });
  await guidance.waitFor();
  const context = board.locator("#board-context");
  assert(await context.evaluate((node) => {
    const lead = node.querySelector("#board-lead");
    const approval = node.querySelector("#board-approval");
    const row = lead.getBoundingClientRect();
    const policy = approval.getBoundingClientRect();
    return row.height <= parseFloat(getComputedStyle(lead).lineHeight) + 1 && row.right <= policy.left;
  }), "the phone-width context fits the unassigned status beside the approval mode");
  const filter = board.getByLabel("Standalone tasks for", { exact: true });
  assert.equal(await filter.isVisible(), false);
  const setup = board.getByRole("button", { name: "Register a terminal", exact: true });
  const copy = await guidance.boundingBox();
  const button = await setup.boundingBox();
  assert.equal(button.x, copy.x);
  assert.equal(button.height, 29);
  assert(button.y >= copy.y + copy.height);
  const captures = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (captures) await page.screenshot({ path: join(captures, "browser-board-setup.png") });
  await setup.press("Enter");
  const participants = board.getByRole("button", { name: "Participants", exact: true });
  const registration = board.getByRole("region", { name: "Register participant", exact: true });
  await registration.waitFor();
  await registration.getByLabel("Agent terminal").waitFor();
  assert.equal(await registration.getByLabel("Agent terminal").inputValue(), fixture.pane);
  await page.keyboard.press("Escape");
  assert.equal(await participants.getAttribute("aria-current"), "true");
  assert.equal(await setup.isVisible(), false);
  const register = board.getByRole("button", { name: /^Register participant · / });
  await register.waitFor();
  await board.getByText("No participants are registered.", { exact: true }).waitFor();
  assert.equal(await board.getByText("Start an Agent terminal to register a participant.").isVisible(), false);
  if (captures) await page.screenshot({ path: join(captures, "browser-board-start-registration.png") });

  state.board.participants = [{ name: "builder", pane: fixture.pane, online: true }];
  await board.getByRole("button", { name: "Refresh board", exact: true }).click();
  await board.getByRole("heading", { name: "builder", exact: true }).waitFor();
  await board.getByRole("button", { name: "Tasks", exact: true }).click();
  await board.getByText("Select an online orchestrator in Participants.", { exact: true }).waitFor();
  const choose = board.getByRole("button", { name: "Choose an orchestrator", exact: true });
  await choose.press("Enter");
  const lead = board.getByRole("button", { name: "Set orchestrator · builder", exact: true });
  assert(await lead.evaluate((node) => node === document.activeElement));
  await board.getByRole("button", { name: "Tasks", exact: true }).click();
  await choose.focus();
  state.board.orchestrator = "builder";
  await page.evaluate(() => refreshBoard(boardView, { explicit: true }));
  assert.equal(await choose.isVisible(), false);
  assert(await board.getByRole("button", { name: "Tasks", exact: true }).evaluate((node) => node === document.activeElement));

  state.workspace = { ...userWorkspace, panes: userWorkspace.panes.filter(({ role }) => role !== "agent") };
  state.board.participants[0].online = false;
  await page.evaluate(() => refreshWorkspace(true));
  await page.evaluate(() => refreshBoard(boardView, { explicit: true }));
  await board.getByRole("button", { name: "Reconnect a participant", exact: true }).press("Enter");
  const reconnect = board.getByRole("button", { name: "Reconnect participant · builder", exact: true });
  assert(await reconnect.evaluate((node) => node === document.activeElement));
  await board.getByRole("button", { name: "Tasks", exact: true }).click();

  state.board = emptyAgentBoard();
  await page.evaluate(() => refreshBoard(boardView, { explicit: true }));
  await board.getByText("Open an Agent terminal, then register it in Participants.", { exact: true }).waitFor();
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
  const tasks = board.getByRole("button", { name: "Tasks", exact: true });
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
  assert(await tasks.evaluate((node) => node === document.activeElement));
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
  assert(await tasks.evaluate((node) => node === document.activeElement));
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
  const filter = board.getByLabel("Standalone tasks for");
  await filter.selectOption(seed.participant);
  const queueEntry = board.getByRole("button", { name: seed.goal, exact: true });
  await queueEntry.scrollIntoViewIfNeeded();
  const relativeTop = () => queueEntry.evaluate((node) =>
    node.getBoundingClientRect().top - node.closest("#board-destinations").getBoundingClientRect().top);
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
  await inspector.getByRole("button", { name: "Back to Tasks", exact: true }).press("Enter");
  assert.equal(await filter.inputValue(), seed.participant);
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
  await board.getByText("No standalone tasks for " + seed.participant + ".", { exact: true }).waitFor();
  assert.equal(await filter.inputValue(), seed.participant);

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
  assert.equal(await board.getByRole("button", { name: "Tasks", exact: true }).isVisible(), false);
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
  await board.getByText("Register an open Agent terminal in Participants.", { exact: true }).waitFor();
  const proposal = board.getByRole("button", { name: "Propose task", exact: true });
  assert.equal(await proposal.isVisible(), false);
  const captures = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (captures) await page.screenshot({ path: join(captures, "browser-agent-board-workspace.png") });
  state.agentBoards.set(next.id, {
    ...emptyAgentBoard(), orchestrator: "lead", participants: [{ name: "lead", pane: installerPane, online: true }],
  });
  await board.getByRole("button", { name: "Refresh board", exact: true }).evaluate((button) => button.click());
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
  const activity = board.getByRole("button", { name: "Activity", exact: true });
  const pendingTarget = await activity.boundingBox();
  release();
  await board.getByText("Task canceled.", { exact: true }).waitFor();
  assert.deepEqual(await activity.boundingBox(), pendingTarget);
  await page.mouse.click(pendingTarget.x + pendingTarget.width / 2, pendingTarget.y + pendingTarget.height / 2);
  await board.getByText("Task cancelled · lead → reviewer", { exact: true }).waitFor();
  if (capture) await page.screenshot({ path: join(capture, "browser-agent-board-cancel-activity.png") });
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
  await board.getByRole("button", { name: "Cancel and redispatch", exact: true }).click();
  await board.getByRole("button", { name: "Confirm cancellation", exact: true }).click();
  await poll(() => calls.some(({ request }) => request.action === "agent.cancel"));
  await board.getByRole("button", { name: "Activity", exact: true }).click();
  await board.getByRole("button", { name: "Propose task", exact: true }).click();
  const draft = board.getByRole("region", { name: "Propose task", exact: true });
  const goal = draft.getByLabel("Goal");
  await goal.fill("Keep my latest draft");
  releaseCancel();
  await board.getByText("Task canceled.", { exact: true }).waitFor();
  assert.equal(await goal.inputValue(), "Keep my latest draft");
  await page.waitForFunction(() => !document.getElementById("board-operation-submit").hasAttribute("aria-disabled"));

  await draft.getByRole("button", { name: "Back", exact: true }).click();
  await board.getByRole("button", { name: "Tasks", exact: true }).click();
  await board.getByRole("button", { name: "Claim next · lead", exact: true }).click();
  await poll(() => calls.some(({ request }) => request.action === "agent.claim"));
  await board.getByRole("button", { name: "Propose task", exact: true }).click();
  await goal.fill("Keep the draft during claim");
  releaseClaim();
  await board.getByText("Claimed Queued assignment.", { exact: true }).waitFor();
  await page.waitForFunction(() => !document.getElementById("board-operation-submit").hasAttribute("aria-disabled"));
  assert.equal(await goal.inputValue(), "Keep the draft during claim");
});

test("Agent Board Activity retains a blocked result after the original brief expires", async (t) => {
  const { page, state } = await start(t);
  const id = "88888888-8888-4888-8888-888888888888";
  const result = "Awaiting access\nApproval is required for the next step.";
  state.board.recent = [{ sequence: 513, kind: "task_finished", name: "worker", task: id, outcome: "blocked", result }];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Activity", exact: true }).click();
  await board.getByText(/Earlier events have expired/).waitFor();
  const tabHeights = await board.locator("#board-sections button").evaluateAll((buttons) =>
    buttons.map((control) => control.getBoundingClientRect().height));
  assert(tabHeights.every((height) => height === tabHeights[0]));
  const outcome = board.getByRole("button", { name: "Blocked · worker · Task " + id, exact: true });
  await outcome.waitFor();
  assert(!(await board.getByText(/Approval is required for the next step/).isVisible()));
  await outcome.press("Enter");
  const details = board.getByRole("region", { name: "Result details", exact: true });
  await details.getByText("Task " + id, { exact: true }).waitFor();
  const resultBody = details.getByText(result, { exact: true });
  assert(await resultBody.isVisible());
  assert.deepEqual(await resultBody.evaluate((node) => {
    const style = getComputedStyle(node);
    return [style.fontSize, style.lineHeight, style.whiteSpace];
  }), ["13px", "18px", "pre-wrap"]);
  for (const [label, icon] of [["Back to Activity", "chevron-left"], ["Create follow-up", "forward"]]) {
    const action = details.getByRole("button", { name: label, exact: true });
    assert.deepEqual(await action.evaluate((node, id) => [node.offsetHeight,
      getComputedStyle(node, "::before").height,
      getComputedStyle(node, "::before").maskImage.includes(`/workbench-icons/${id}.svg`)], icon),
    [29, "14px", true]);
  }
  assert(!(await board.locator("#board-timeline-list").isVisible()));
  await page.keyboard.press("Escape");
  assert(await outcome.evaluate((node) => node === document.activeElement));
  await page.setViewportSize({ width: 1440, height: 900 });
  await outcome.press("Enter");
  assert(await board.locator("#board-timeline-list").isVisible());
  assert.equal(await outcome.getAttribute("aria-current"), "true");
  const screenshot = screenshotPath("browser-agent-board-result-details.png");
  if (screenshot) await captureScreenshot(page, details, { path: screenshot });
  const followupAction = details.getByRole("button", { name: "Create follow-up", exact: true });
  await followupAction.press("Enter");
  const draft = board.getByRole("region", { name: "Propose task", exact: true });
  assert(!(await board.locator("#board-timeline-list").isVisible()));
  await draft.getByText(/Awaiting access/).waitFor();
  const navigation = board.getByRole("navigation", { name: "Agent Board destinations", exact: true });
  assert(!(await navigation.isVisible()), "the draft opens without competing board navigation");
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
  assert(tailGap >= 0 && tailGap <= 38, "a short wide draft pins its footer inside the Workbench bottom edge");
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
      assert(await main.evaluate((node) => node.scrollHeight > node.clientHeight));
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
  await controls.press("Enter");
  await navigation.waitFor();
  assert.equal(await controls.getAttribute("aria-expanded"), "true");
  const boardTitle = board.getByRole("heading", { name: "Agent Board", exact: true });
  assert((await boardTitle.boundingBox()).height < 30, "the phone title stays on one line");
  const controlBounds = await controls.boundingBox();
  assert.deepEqual([controlBounds.width, controlBounds.height], [36, 29]);
  await board.getByRole("button", { name: "Refresh board", exact: true }).click();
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
});

test("Agent Board participants show client, model and activity and switch nudges", async (t) => {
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
  await board.getByRole("button", { name: "Participants", exact: true }).click();
  const card = (name) => board.locator(`[data-focus-group="${name}"]`);
  const detail = (name) => card(name).locator("header p");
  await detail("lead").waitFor();
  assert.match(await detail("lead").textContent(), /^Claude · opus-5 · Orchestrator · Online · active 12s ago/);
  assert.match(await detail("worker").textContent(), /^Codex · model unknown · Participant · Online · Nudges off · active 4m ago/);
  assert.match(await detail("plain").textContent(), /^Participant · Offline/);

  const pause = card("lead").getByRole("button", { name: /^Pause nudges/ });
  const resume = card("worker").getByRole("button", { name: /^Resume nudges/ });
  await resume.waitFor();
  const { height, width } = await pause.boundingBox();
  assert.equal(height, 29);
  assert(width < 200, `label-sized, got ${width}`);
  await pause.focus();
  await page.keyboard.press("Shift+Tab");
  await page.keyboard.press("Tab");
  assert.notEqual(await pause.evaluate((node) => getComputedStyle(node).boxShadow), "none", "visible keyboard focus");
  await pause.click();
  await card("lead").getByRole("button", { name: /^Resume nudges/ }).waitFor();
  assert.match(await detail("lead").textContent(), /Nudges off/);
  await resume.click();
  await card("worker").getByRole("button", { name: /^Pause nudges/ }).waitFor();
  assert.doesNotMatch(await detail("worker").textContent(), /Nudges off/);
  assert.deepEqual(calls.filter(({ request }) => request.action === "agent.set_nudges").map(({ request }) => request), [
    { action: "agent.set_nudges", workspace_id: fixture.workspace, name: "lead", enabled: false },
    { action: "agent.set_nudges", workspace_id: fixture.workspace, name: "worker", enabled: true },
  ]);
});

test("Agent Board Activity offers Copy brief for an undelivered brief", async (t) => {
  const { page, state } = await start(t, userWorkspace);
  const brief = "You are worker.\nRun: dae next";
  state.board.recent = [{ sequence: 1, kind: "brief_undelivered", name: "worker", brief }];
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Activity", exact: true }).click();
  const list = board.locator("#board-timeline-list");
  await list.getByText("Brief not delivered · worker", { exact: true }).waitFor();
  await list.getByRole("button", { name: "Copy brief", exact: true }).click();
  await board.getByText("Brief copied.", { exact: true }).waitFor();
  assert.equal(await page.evaluate(() => navigator.clipboard.readText()), brief);
});

test("Agent Board registration asks the daemon to deliver the brief", async (t) => {
  const { page, calls } = await start(t, userWorkspace, suppressBackgroundWorkspacePoll);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Participants", exact: true }).click();
  await board.locator(`#board-registration button[data-focus-key="${fixture.pane}"]`).click();
  const editor = board.getByRole("region", { name: "Register participant", exact: true });
  await editor.getByLabel("Participant name", { exact: true }).fill("reviewer");
  await editor.getByRole("button", { name: "Register participant", exact: true }).click();
  await board.getByText("Participant registered.", { exact: true }).waitFor();
  const [join] = calls.filter(({ request }) => request.action === "agent.join").map(({ request }) => request);
  assert.equal(join.deliver_brief, true);
});
