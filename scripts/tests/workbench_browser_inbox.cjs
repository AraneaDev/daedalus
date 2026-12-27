const assert = require("node:assert/strict");
const { test } = require("node:test");
const { fixture, poll, replacementPane, secondPane, spawnedPane, start, userWorkspace } = require("./browser/fixture.cjs");

function workspace(id, name, project, pane) {
  return { ...userWorkspace, id, name, project: { repository: "/src/" + project },
    panes: [{ ...userWorkspace.panes[0], workspace_id: id, id: pane, session_name: "Reviewer",
      agent_state: "waiting_for_approval" }] };
}

async function setup(t) {
  const first = workspace(fixture.workspace, "Main", "Mercury", fixture.pane);
  const second = workspace(spawnedPane, "Preview", "Venus", secondPane);
  const context = await start(t, first, async (page, state) => {
    state.workspaces = [first, second];
    await page.setViewportSize({ width: 1100, height: 800 });
  });
  return { ...context, first, second };
}

async function open(page) {
  await page.locator("#open-commands").click();
  await page.locator("#command-query").fill("Agent inbox");
  await page.getByRole("button", { name: "Agent inbox", exact: true }).click();
  await page.locator("#agent-inbox[aria-busy=false]").waitFor();
}

test("agent_jump_order follows filtered panes, wraps and rejects missing indices", async (t) => {
  const { page, first, errors } = await setup(t);
  const jump = async (key, pane) => {
    await page.keyboard.press("Alt+Shift+" + key);
    await page.waitForFunction((id) => document.getElementById("pane-id").textContent === id &&
      !document.getElementById("agent-inbox").dataset.busy, pane, { timeout: 3000 });
  };
  await open(page);
  const query = page.locator("#inbox-query");
  await query.fill("missing");
  await jump("PageDown", fixture.pane);
  await query.fill("Preview");
  await jump("Digit2", fixture.pane);
  await jump("Digit1", secondPane);
  await open(page);
  await query.fill("Reviewer");
  await jump("PageDown", fixture.pane);
  await jump("PageUp", secondPane);
  first.panes[0].id = replacementPane;
  await page.keyboard.press("Alt+Shift+Digit1");
  await page.getByText(/This pane or its status is no longer available/).first().waitFor({ timeout: 3000 });
  assert.equal(await page.locator("#pane-id").textContent(), secondPane);
  assert.deepEqual(errors, []);
});

test("agent_jump_order palette accepts a one-based index and keeps shortcuts out of other inputs", async (t) => {
  const { page, errors } = await setup(t);
  for (const [command, expected] of [["Agent 2", secondPane], ["Next agent", fixture.pane], ["Previous agent", secondPane]]) {
    await page.locator("#open-commands").click();
    const query = page.locator("#command-query");
    await query.fill(command);
    await query.press("Alt+Shift+PageDown");
    assert.equal(await query.inputValue(), command);
    await page.getByRole("button", { name: command, exact: true }).click();
    await page.waitForFunction((id) => document.getElementById("pane-id").textContent === id &&
      !document.getElementById("agent-inbox").dataset.busy, expected, { timeout: 3000 });
  }
  assert.deepEqual(errors, []);
});

test("browser inbox cycles same-name agents by ID and rejects a replaced pane", async (t) => {
  const { page, first, errors } = await setup(t);
  await open(page);
  const query = page.locator("#inbox-query");
  const rows = page.locator("#inbox-results article");
  for (const [filter, count] of [["Mercury", 1], ["preview", 1], [secondPane, 1], ["missing", 0], ["Reviewer", 2]]) {
    await query.fill(filter);
    assert.equal(await rows.count(), count);
  }
  await query.press("ArrowUp");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("ArrowUp");
  await page.keyboard.press("Enter");
  await page.waitForFunction((id) => document.getElementById("pane-id").textContent === id, secondPane);
  assert.equal(await page.evaluate(() => workspaceId), spawnedPane);
  await page.locator("#back-to-inbox").click();
  await page.locator("#agent-inbox[aria-busy=false]").waitFor();
  assert.equal(await query.inputValue(), "Reviewer");
  const stale = await rows.first().locator("button").first().elementHandle();
  first.panes[0].id = replacementPane;
  await stale.evaluate((button) => button.click());
  await page.getByText("Agent is no longer available", { exact: true }).waitFor();
  assert.equal(await page.locator("#pane-id").textContent(), secondPane);
  assert.deepEqual(errors, []);
});

test("browser inbox reviews exact Board requests, rejects changed revisions and isolates read errors", async (t) => {
  const { page, state, first, calls, errors } = await setup(t);
  state.agentBeforeRequest = ({ workspace_id }) => workspace_id === spawnedPane ? "Unavailable" : null;
  state.board.proposals = [{ id: replacementPane, from: "lead", to: "Reviewer", goal: "Inspect release",
    done_when: "Reviewed", artifacts: [], claimed: false, created_at_ms: Date.now() }];
  state.plans.active = { id: spawnedPane, lead: "lead", team: [], goal: "Prepare release",
    revision: 1, status: "awaiting_approval", tasks: [] };
  await open(page);
  await page.locator("#inbox-errors").getByText(/Preview/).waitFor();
  state.plans.active.revision++;
  await page.locator("#inbox-results button").filter({ hasText: "Prepare release" }).first().click();
  await page.locator("#inbox-status").getByText(/no longer available/).waitFor();
  await page.locator("#inbox-results button").filter({ hasText: "Inspect release" }).click();
  await page.getByRole("region", { name: "Task details", exact: true }).waitFor();
  await page.locator("#back-to-inbox").click();
  await page.locator("#agent-inbox[aria-busy=false]").waitFor();
  state.board.proposals = [];
  await page.locator("#inbox-results button").filter({ hasText: "Inspect release" }).click();
  await page.locator("#inbox-status").getByText(/no longer available/).waitFor();
  assert.equal(await page.evaluate(() => boardView.workspace), first.id);
  assert(!calls.some(({ request }) => ["agent.approve", "agent.plan.apply", "agent.send"].includes(request.action)));
  assert.deepEqual(errors, []);
});

test("browser inbox completion receipts survive replay and reload independently per viewer", async (t) => {
  const { page, state, first, errors } = await setup(t);
  state.workspaces = [first];
  const finished = (sequence, task) => ({ kind: "task_finished", sequence, task, name: "Reviewer",
    outcome: "completed", result: "Result " + sequence, at_ms: Date.now() });
  const result = finished(3, secondPane);
  state.board.recent = [result, result];
  first.panes[0].agent_state = "thinking";
  await open(page);
  const results = page.locator("#inbox-results [data-kind=completion]");
  assert.equal(await results.count(), 1);
  first.panes[0].agent_state = "idle";
  state.board.recent.unshift(finished(2, spawnedPane));
  await page.keyboard.press("Escape");
  await open(page);
  assert.equal(await results.count(), 2);
  await results.filter({ hasText: "Result 3" }).locator("button").first().click();
  await page.getByRole("region", { name: "Result details" }).waitFor();
  state.daemonCursor = { epoch: replacementPane, sequence: 0 };
  await page.evaluate(() => refreshAll());
  await page.reload();
  await open(page);
  assert.equal(await results.count(), 1);
  assert.match(await results.innerText(), /Result 2/);
  const other = await page.context().browser().newPage();
  await other.goto(new URL(page.url()).origin + "/#" + "b".repeat(32));
  await open(other);
  assert.equal(await other.locator("#inbox-results [data-kind=completion]").count(), 2);
  await results.getByRole("button", { name: "Mark read" }).click();
  assert.equal(await results.count(), 0);
  assert.deepEqual(errors, []);
});

test("browser inbox shares pins between viewers only when supported", async (t) => {
  const { page, second, errors } = await setup(t);
  await open(page);
  assert.equal(await page.getByRole("button", { name: "Pin", exact: true }).count(), 0);
  await page.keyboard.press("Escape");
  const supportPins = (viewer) => viewer.route("**/api/v2/actions", (route) =>
    route.fulfill({ json: { version: 2, actions: [{ id: "terminal.set_pinned" }] } }));
  await supportPins(page);
  await page.route("**/api/v2/actions/terminal.set_pinned", (route) => {
    const { workspace_id, pane_id, pinned } = route.request().postDataJSON().request;
    assert.deepEqual([workspace_id, pane_id, pinned], [second.id, secondPane, true]);
    second.panes[0].pinned = pinned;
    return route.fulfill({ json: { result: { type: "rpc", value: "Ok" }, cursor: fixture.cursor } });
  });
  await open(page);
  await page.getByRole("button", { name: "Pin", exact: true }).last().click();
  await page.getByRole("button", { name: "Unpin" }).waitFor();
  const other = await page.context().browser().newPage();
  await supportPins(other);
  await other.goto(new URL(page.url()).origin + "/#" + "b".repeat(32));
  await open(other);
  const first = other.locator("#inbox-results article").first();
  assert.match(await first.innerText(), /Venus/);
  assert.match(await first.innerText(), /Unpin/);
  assert.deepEqual(errors, []);
});

test("browser inbox rejects old connection controls and prunes unavailable receipt IDs", async (t) => {
  const { page, state, first, errors } = await setup(t);
  await page.evaluate(() => sessionStorage.setItem("daedalus.inbox.viewed",
    JSON.stringify(["broken", null, 23, ["stale", "gone"]])));
  await page.reload();
  await open(page);
  const old = await page.locator("#inbox-results article").last().locator("button").first().elementHandle();
  state.daemonCursor = { epoch: replacementPane, sequence: 0 };
  await page.evaluate(() => refreshAll());
  await page.locator("#agent-inbox[aria-busy=false]").waitFor();
  await old.evaluate((node) => node.click());
  await page.locator("#inbox-status").getByText("Agent is no longer available").waitFor();
  assert.equal(await page.evaluate(() => workspaceId), first.id);
  assert.deepEqual(await page.evaluate(() => JSON.parse(sessionStorage.getItem("daedalus.inbox.viewed"))), []);
  assert.deepEqual(errors, []);
});

test("browser inbox discards late reads without changing the open Board or sending a reply", { timeout: 20000 }, async (t) => {
  const { page, state, first, calls, errors } = await setup(t);
  await page.locator("#open-board").click();
  await page.waitForFunction(() => boardView?.state);
  const original = await page.evaluateHandle(() => boardView);
  const delayed = Promise.withResolvers();
  const release = Promise.withResolvers();
  state.board.recent = [{ kind: "message", from: "Reviewer", to: "the person", sequence: 9,
    at_ms: Date.now(), text: "Ready to ship?" }];
  state.agentAfterRequest = async (data) => {
    if (data.action !== "agent.board" || data.workspace_id !== first.id) return;
    state.agentAfterRequest = null;
    delayed.resolve();
    await release.promise;
  };
  await page.locator("#open-commands").click();
  await page.locator("#command-query").fill("Agent inbox");
  await page.keyboard.press("Enter");
  await delayed.promise;
  await page.keyboard.press("Escape");
  state.board.recent = [];
  await open(page);
  const late = page.waitForResponse((response) => response.url().endsWith("/agent.board"));
  release.resolve();
  await (await late).finished();
  await page.waitForFunction(() => document.getElementById("agent-inbox").ariaBusy === "false");
  assert.equal(await page.locator("#inbox-results [data-kind=asks]").count(), 0);
  assert(await page.evaluate((view) => boardView === view, original));
  await page.keyboard.press("Escape");
  state.board.recent = [{ kind: "message", from: "Reviewer", to: "the person", sequence: 10,
    at_ms: Date.now(), text: "Ready to ship?" }];
  state.board.participants = [{ name: "Reviewer", pane: fixture.pane, online: true }];
  await open(page);
  await page.locator("#inbox-results [data-kind=asks] button").click();
  await page.locator('[data-attention-kind="asks"] button:focus').waitFor();
  assert(!calls.some(({ request }) => request.action === "agent.send"));
  assert.deepEqual(errors, []);
});

test("browser inbox has an empty state and keeps keyboard focus usable", async (t) => {
  const { page, errors } = await start(t, null);
  await open(page);
  await page.getByText("No agents need you", { exact: true }).waitFor();
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await page.locator("#inbox-query:focus").waitFor();
  await page.keyboard.press("Escape");
  await page.locator("#open-commands:focus").waitFor();
  assert.deepEqual(errors, []);
});

test("browser inbox never transfers Enter to a different reviewer after live removal", async (t) => {
  const { page, first, second, errors } = await setup(t);
  await open(page);
  await page.keyboard.press("ArrowDown");
  await page.locator("#inbox-results article").last().locator("button:focus").waitFor();
  second.panes = [];
  await page.evaluate(() => refreshWorkspace(true));
  await page.locator("#inbox-query:focus").waitFor();
  await page.keyboard.press("Enter");
  await page.locator("#inbox-status").getByText("Agent is no longer available").waitFor();
  assert.equal(await page.locator("#inbox-results [aria-current]").count(), 0);
  assert.equal(await page.evaluate(() => workspaceId), first.id);
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await page.locator("#agent-inbox").waitFor({ state: "hidden" });
  assert.deepEqual(errors, []);
});

test("browser inbox coalesces activity while opening another workspace", { timeout: 20000 }, async (t) => {
  const { page, state, first, second, calls, errors } = await setup(t);
  await open(page);
  const started = Promise.withResolvers();
  const hold = Promise.withResolvers();
  state.beforeActionReply = async ({ action, workspace_id }) => {
    if (action !== "workspace.state" || workspace_id !== second.id) return;
    started.resolve();
    await hold.promise;
  };
  await page.locator("#inbox-results article").last().locator("button").first().click();
  await started.promise;
  const before = calls.length;
  await page.evaluate((workspace_id) => {
    const detail = { events: [{ workspace_id, action: "agent.send" }] };
    for (let i = 0; i < 8; i++) document.dispatchEvent(new CustomEvent("workbench:events", { detail }));
  }, first.id);
  await page.locator("#agent-inbox[aria-busy=false]").waitFor();
  hold.resolve();
  await page.locator("#agent-inbox").waitFor({ state: "hidden" });
  assert.equal(await page.evaluate(() => workspaceId), second.id);
  assert(calls.slice(before).filter(({ request }) => request.action === "agent.board").length <= 4);
  assert.deepEqual(errors, []);
});

test("browser inbox refreshes Board decisions on pane changes and rejects rejoined blocked participants", async (t) => {
  const { page, state, first, errors } = await setup(t);
  const reviewer = { name: "Reviewer", pane: fixture.pane, online: true, agent_state: "waiting_for_approval" };
  state.board.participants = [reviewer];
  state.board.recent = [{ kind: "task_finished", sequence: 4, task: spawnedPane, name: "Reviewer",
    outcome: "blocked", result: "Permission needed", at_ms: Date.now() }];
  await open(page);
  const blocked = page.locator("#inbox-results [data-kind=blocked] button");
  assert.equal(await blocked.count(), 0);
  first.panes[0].agent_state = reviewer.agent_state = "idle";
  await page.evaluate(() => refreshWorkspace(true));
  await blocked.waitFor();
  const stale = await blocked.elementHandle();
  first.panes[0].id = reviewer.pane = replacementPane;
  await stale.evaluate((button) => button.click());
  await page.locator("#inbox-status").getByText("Agent is no longer available").waitFor();
  assert.equal(await page.evaluate(() => Boolean(boardView)), false);
  await page.locator('#inbox-results [data-kind=blocked] button[title="' + replacementPane + '"]').waitFor();
  first.panes[0].status = { exited: { code: 0 } };
  await page.evaluate(() => refreshWorkspace(true));
  await blocked.waitFor({ state: "hidden" });
  assert.deepEqual(errors, []);
});

test("browser inbox clears intentional completion reads without warning or retargeting Enter", async (t) => {
  const { page, state, errors } = await setup(t);
  state.board.recent = [1, 2].map((sequence) => ({
    kind: "task_finished", sequence, name: "Reviewer", outcome: "completed", at_ms: Date.now(),
    task: sequence === 1 ? fixture.pane : secondPane, result: "Result " + sequence,
  }));
  await open(page);
  const results = page.locator("#inbox-results [data-kind=completion]");
  const checkSelection = async () => {
    await page.locator("#agent-inbox[aria-busy=false] #inbox-query:focus").waitFor();
    assert.equal(await page.locator("#inbox-status").textContent(), "");
    assert.equal(await page.locator("#inbox-results [aria-current]").count(), 0);
    await page.keyboard.press("Enter");
    assert(await page.locator("#agent-inbox").isVisible());
  };
  await results.first().locator("button").first().click();
  await page.getByRole("region", { name: "Result details" }).waitFor();
  await page.locator("#back-to-inbox").click();
  await checkSelection();
  assert.equal(await results.count(), 1);
  await results.getByRole("button", { name: "Mark read" }).click();
  await checkSelection();
  assert.equal(await results.count(), 0);
  await page.keyboard.press("ArrowDown");
  await page.locator("#inbox-results [aria-current=true]:focus").waitFor();
  assert.deepEqual(errors, []);
});

test("browser inbox rejects a stale reconnect after the replacement pane exits", async (t) => {
  const { page, state, first, calls, errors } = await setup(t);
  const { agentBoardReply } = require("./fixtures/agent-board.cjs");
  const original = first.panes[0];
  original.status = { exited: { code: 0 } };
  state.board.participants = [{ name: "Reviewer", pane: original.id, online: true }];
  state.board.tasks = [{ id: spawnedPane, from: "lead", to: "Reviewer", goal: "Review release",
    done_when: "Reviewed", artifacts: [], claimed: false, created_at_ms: Date.now() }];
  await open(page);
  const reconnect = page.locator("#inbox-results [data-kind=reconnect] button");
  const stale = await reconnect.elementHandle();
  const replacement = { ...original, id: replacementPane, status: "idle" };
  first.panes.push(replacement);
  agentBoardReply(state.board, first, { action: "agent.join", name: "Reviewer", pane: replacementPane });
  replacement.status = { exited: { code: 0 } };
  await stale.evaluate((button) => button.click());
  await page.locator("#inbox-status").getByText("Agent is no longer available").waitFor();
  assert.equal(await page.evaluate(() => Boolean(boardView)), false);
  await page.locator('#inbox-results [data-kind=reconnect] button[title="' + replacementPane + '"]').waitFor();
  await reconnect.click();
  await page.locator('[data-attention-kind="reconnect"] button:focus').waitFor();
  assert(!calls.some(({ request }) => request.action === "agent.join"));
  assert.deepEqual(errors, []);
});

test("browser alerts open the exact blocked runner with notifications denied and suppress replay", async (t) => {
  const first = workspace(fixture.workspace, "Main", "Mercury", fixture.pane);
  first.panes[0].agent_state = "idle";
  const second = workspace(spawnedPane, "Preview", "Venus", secondPane);
  const runner = second.panes[0];
  runner.role = "runner";
  runner.agent_state = null;
  const { page, state, calls, errors } = await start(t, first, async (page, state) => {
    state.workspaces = [first, second];
    await page.context().grantPermissions([]);
  });
  assert.equal(await page.evaluate(() => Notification.permission), "denied");
  await page.waitForFunction(() => workspaceId);
  runner.program_status = { state: "blocked", revision: 1 };
  const notices = page.locator("#inbox-alerts > div");
  await notices.waitFor();
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await notices.count(), 1);
  assert.match(await notices.innerText(), /Blocked.*Reviewer.*Venus/);
  assert.equal(await page.evaluate(() => workspaceId), first.id);
  await notices.locator("button").first().click();
  await page.waitForFunction((id) => document.getElementById("pane-id").textContent === id, secondPane);
  assert.equal(await page.evaluate(() => workspaceId), second.id);
  state.daemonCursor = { epoch: replacementPane, sequence: 0 };
  await page.evaluate(() => refreshAll());
  await page.reload();
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await notices.count(), 0);
  assert(!calls.some(({ request }) => ["terminal.send_bytes", "terminal.paste", "agent.approve"].includes(request.action)));
  assert.deepEqual(errors, []);
});

test("browser Done reports take precedence and have independent completion receipts", async (t) => {
  const { page, first, second, errors } = await setup(t);
  const pane = second.panes[0];
  first.panes[0].agent_state = "idle";
  const report = async (state, revision) => {
    pane.program_status = { state, revision };
    await page.evaluate(() => refreshWorkspace(true));
  };
  await report("working", 1);
  await open(page);
  const row = page.locator("#inbox-results article").filter({ hasText: "Venus" });
  assert.match(await row.innerText(), /Working/);
  await report("done", 2);
  assert.match(await row.innerText(), /Done/);
  await row.getByRole("button", { name: "Mark read" }).click();
  await page.keyboard.press("Escape");
  await page.reload();
  await open(page);
  assert.equal(await row.count(), 0);
  await report("idle", 3);
  assert.match(await row.innerText(), /Idle/);
  await page.keyboard.press("Escape");
  pane.status = { exited: { code: 0 } };
  await report("done", 4);
  const alert = page.locator("#inbox-alerts [data-state=done]");
  await alert.locator("button").first().click();
  await page.waitForFunction((id) => document.getElementById("pane-id").textContent === id, secondPane);
  await page.locator("#back-to-inbox").click();
  await page.locator("#agent-inbox[aria-busy=false]").waitFor();
  assert.equal(await row.count(), 0);
  assert.deepEqual(errors, []);
});

test("browser inbox alerts mute independently without hiding reports or replaying muted work", async (t) => {
  const { page, first, second, errors } = await setup(t);
  const notices = page.locator("#inbox-alerts > div");
  await open(page);
  await page.locator("#alert-blocked").uncheck();
  await page.keyboard.press("Escape");
  first.panes[0].program_status = { state: "blocked", revision: 1 };
  second.panes[0].program_status = { state: "done", revision: 1 };
  await page.evaluate(() => refreshWorkspace(true));
  assert.match(await notices.innerText(), /Done/);
  await open(page);
  assert.equal(await page.locator("#inbox-results article").count(), 2);
  await page.locator("#alert-done").uncheck();
  await page.locator("#alert-blocked").check();
  await page.keyboard.press("Escape");
  await page.reload();
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await notices.count(), 0);
  first.panes[0].program_status = { state: "blocked", revision: 3 };
  second.panes[0].program_status = { state: "done", revision: 3 };
  await page.evaluate(() => refreshWorkspace(true));
  assert.match(await notices.innerText(), /Blocked/);
  await notices.getByRole("button", { name: "Dismiss" }).click();
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await notices.count(), 0);
  assert.deepEqual(errors, []);
});

test("browser alerts reject stale fallback targets and changed program revisions", async (t) => {
  const { page, first, second, errors } = await setup(t);
  const alert = page.locator("#inbox-alerts button").filter({ hasText: "Venus" });
  const stale = await alert.elementHandle();
  second.panes[0].id = replacementPane;
  await stale.evaluate((node) => node.click());
  await page.locator("#status").getByText(/no longer available/).waitFor();
  assert.equal(await page.evaluate(() => workspaceId), first.id);
  second.panes[0].program_status = { state: "done", revision: 1 };
  await page.evaluate(() => refreshWorkspace(true));
  const done = await alert.elementHandle();
  second.panes[0].program_status.revision++;
  await done.evaluate((node) => node.click());
  await page.waitForFunction((node) => !node.isConnected, done);
  assert.equal(await page.evaluate(() => workspaceId), first.id);
  assert.deepEqual(errors, []);
});

test("browser alerts deduplicate a waiting agent and explicit report, then clear stale waits on exit", async (t) => {
  const { page, second, errors } = await setup(t);
  const alert = page.locator("#inbox-alerts > div").filter({ hasText: "Venus" });
  await alert.getByRole("button", { name: "Dismiss" }).click();
  const pane = second.panes[0];
  pane.program_status = { state: "blocked", revision: 1 };
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await alert.count(), 0);
  pane.program_status = { state: "working", revision: 2 };
  await page.evaluate(() => refreshWorkspace(true));
  delete pane.program_status;
  await page.evaluate(() => refreshWorkspace(true));
  assert.match(await alert.innerText(), /Waiting for approval/);
  pane.status = { exited: { code: 0 } };
  pane.program_status = { state: "blocked", revision: 3 };
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await alert.count(), 0);
  await open(page);
  assert.equal(await page.locator("#inbox-results article").filter({ hasText: "Venus" }).count(), 0);
  assert.deepEqual(errors, []);
});

test("browser dismissed revisions survive temporary overrides while active waits stay clickable", async (t) => {
  const { page, first, second, errors } = await setup(t);
  const notices = page.locator("#inbox-alerts > div");
  const waiting = notices.filter({ hasText: "Venus" });
  await waiting.waitFor();
  first.panes[0].program_status = { state: "done", revision: 3 };
  second.panes[0].program_status = { state: "blocked", revision: 2 };
  await page.evaluate(() => refreshWorkspace(true));
  assert.match(await waiting.innerText(), /Blocked/);
  await waiting.locator("button").first().click();
  await page.waitForFunction((id) => workspaceId === id, second.id);
  await notices.getByRole("button", { name: "Dismiss" }).click();
  for (const workspace of [first, second]) {
    workspace.panes[0].agent_state = "idle";
    delete workspace.panes[0].program_status;
  }
  await page.evaluate(() => refreshWorkspace(true));
  await page.reload();
  await page.evaluate(() => refreshWorkspace(true));
  first.panes[0].program_status = { state: "done", revision: 3 };
  second.panes[0].program_status = { state: "blocked", revision: 2 };
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await notices.count(), 0);
  first.panes[0].program_status.revision++;
  second.panes[0].program_status.revision++;
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await notices.count(), 2);
  assert.deepEqual(errors, []);
});

test("browser exited reports omit pin actions even when discovery supports them", async (t) => {
  const { page, first, second, errors } = await setup(t);
  await page.route("**/api/v2/actions", (route) =>
    route.fulfill({ json: { version: 2, actions: [{ id: "terminal.set_pinned" }] } }));
  first.panes[0].program_status = { state: "done", revision: 1 };
  second.panes[0].program_status = { state: "error", revision: 1 };
  await page.evaluate(() => refreshWorkspace(true));
  await open(page);
  const pins = page.locator('#inbox-results [data-agent-action="terminal.set_pinned"]');
  assert.equal(await pins.count(), 2);
  first.panes[0].status = { exited: { code: 0 } };
  second.panes[0].status = { exited: { code: 1 } };
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await page.locator("#inbox-results article").count(), 2);
  assert.equal(await pins.count(), 0);
  assert.deepEqual(errors, []);
});

test("browser split header and workspace rail prefer program reports over inferred waiting", async (t) => {
  const { page, first, errors } = await setup(t);
  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  const badge = page.locator("#terminal-agent-status");
  await badge.waitFor();
  const rail = page.locator("#workspace-state-" + first.id);
  for (const [revision, label] of ["Working", "Done", "Blocked"].entries()) {
    first.panes[0].program_status = { state: label.toLowerCase(), revision: revision + 1 };
    await page.evaluate(() => refreshWorkspace(true));
    assert.equal(await badge.textContent(), label);
    assert.equal(await rail.textContent(), label);
  }
  delete first.panes[0].program_status;
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await badge.textContent(), "Approval");
  assert.equal(await rail.textContent(), "Needs reply");
  assert.deepEqual(errors, []);
});

test("browser Done reads survive newer overrides and expire on pane removal", async (t) => {
  const { page, second, errors } = await setup(t);
  const pane = second.panes[0];
  const refresh = async () => {
    await page.evaluate(() => refreshWorkspace(true));
    await page.locator("#agent-inbox[aria-busy=false]").waitFor();
  };
  const receipts = () => page.evaluate(() => JSON.parse(sessionStorage.getItem("daedalus.inbox.viewed")));
  const done = { state: "done", revision: 3 };
  pane.program_status = done;
  await page.evaluate(() => refreshWorkspace(true));
  await open(page);
  const row = page.locator("#inbox-results article").filter({ hasText: "Venus" });
  await row.getByRole("button", { name: "Mark read" }).click();
  delete pane.program_status;
  pane.agent_state = "idle";
  await refresh();
  assert.match(await row.innerText(), /Idle/);
  pane.program_status = done;
  pane.agent_state = "waiting_for_approval";
  await refresh();
  assert.equal(await row.count(), 0);
  pane.program_status = { state: "working", revision: 4 };
  await refresh();
  assert.match(await row.innerText(), /Working/);
  pane.program_status = done;
  await refresh();
  assert.equal(await row.count(), 0);
  pane.program_status = { state: "done", revision: 5 };
  await refresh();
  assert.match(await row.innerText(), /Done/);
  await row.getByRole("button", { name: "Mark read" }).click();
  pane.program_status = done;
  await refresh();
  assert.equal(await row.count(), 0);
  assert.deepEqual((await receipts()).map(([key]) => JSON.parse(key)[4]), [3, 5]);
  second.panes = [];
  await refresh();
  assert.deepEqual(await receipts(), []);
  assert.deepEqual(errors, []);
});

test("browser Done reads keep the last 256 marks per live pane", async (t) => {
  const { page, first, second, errors } = await setup(t);
  const mark = (workspace, revision) =>
    [JSON.stringify([workspace.id, "pane", workspace.panes[0].id, "done", revision]), workspace.id];
  const saved = [mark(first, 1), ...Array.from({ length: 256 }, (_, i) => mark(second, i + 1))];
  await page.evaluate((saved) => sessionStorage.setItem("daedalus.inbox.viewed", JSON.stringify(saved)), saved);
  second.panes[0].program_status = { state: "done", revision: 257 };
  await page.reload();
  await open(page);
  const row = page.locator("#inbox-results article").filter({ hasText: "Venus" });
  await row.getByRole("button", { name: "Mark read" }).click();
  const receipts = await page.evaluate(() => JSON.parse(sessionStorage.getItem("daedalus.inbox.viewed")));
  assert.deepEqual(receipts, [saved[0], ...saved.slice(2), mark(second, 257)]);
  assert.deepEqual(errors, []);
});

test("inbox opens the exact assigned side terminal with a matching agent name", async (t) => {
  const panes = [fixture.pane, secondPane, spawnedPane].map((id, index) => ({
    ...userWorkspace.panes[0], id, assignment_id: String(index), agent_state: "blocked", session_name: "Reviewer",
  }));
  const { page, calls } = await start(t, { ...userWorkspace, panes }, (_, state) => {
    state.settings.document.layout = { split_view: true, splits: {}, upper_preset: "1", lower_preset: "2" };
    state.settings.document.assignments = panes.map(({ assignment_id: id }) => ({ id, name: "Agent " + id, role: "agent", argv: ["sh"] }));
  });
  await page.setViewportSize({ width: 1100, height: 800 });
  await open(page);
  await page.locator('#inbox-results button[title="' + spawnedPane + '"]').click();
  await page.locator("#terminal-capture:focus").waitFor();
  assert.equal(await page.locator("#pane-id").textContent(), spawnedPane);
  assert.equal(await page.locator("#terminal-layout").getAttribute("data-active-slot"), "runner");
  await page.keyboard.press("x");
  await poll(() => calls.some(({ request }) => request.action === "terminal.input"));
  assert.equal(calls.find(({ request }) => request.action === "terminal.input")?.request.pane_id, spawnedPane);
});

test("collapsed agent rail opens the blocked helper and leaves unrelated results unread", async (t) => {
  const team = workspace(fixture.workspace, "Main", "Mercury", fixture.pane);
  team.panes[0].agent_state = "thinking";
  team.panes.push({ ...team.panes[0], id: secondPane, agent_state: "waiting_for_approval" });
  const { page, errors, calls } = await start(t, team, async (page, state) => {
    await page.setViewportSize({ width: 1100, height: 800 });
    state.board.participants = [{ name: "Scout", pane: secondPane, online: true }];
    state.board.tasks = [{ id: replacementPane, from: "Lead", to: "Scout", goal: "Inspect release", claimed: true }];
    state.board.recent = [{ kind: "task_finished", sequence: 3, task: spawnedPane, name: "Other",
      outcome: "completed", result: "Other result", at_ms: Date.now() }];
    await page.route("**/api/v2/actions", (route) =>
      route.fulfill({ json: { version: 2, actions: [{ id: "agent.board" }, { id: "automation.status" }] } }));
    const helpers = [{ parent: fixture.pane, parent_name: "Lead", helper: secondPane, name: "Scout" }];
    await page.route("**/api/v2/actions/automation.status", (route) =>
      route.fulfill({ json: { result: { type: "automation", value: { helpers } }, cursor: fixture.cursor } }));
  });
  const rail = page.locator("#agent-rail");
  await rail.locator("[aria-expanded=true]").click();
  assert.match(await rail.locator("[aria-expanded=false]").innerText(), /1 unseen/);
  await rail.getByRole("button", { name: /Scout/ }).click();
  await page.waitForFunction((id) => document.getElementById("pane-id").textContent === id, secondPane);
  assert(!calls.some(({ request }) => request.action === "terminal.input"));
  await page.locator("#terminal-capture:focus").waitFor();
  await page.keyboard.press("y");
  await poll(() => calls.some(({ request }) => request.action === "terminal.input"));
  assert.equal(calls.find(({ request }) => request.action === "terminal.input").request.pane_id, secondPane);
  await open(page);
  await page.locator("#inbox-query").fill("Inspect release");
  assert.equal(await page.locator("#inbox-results article").count(), 1);
  await page.locator("#inbox-query").fill("");
  await page.locator("#inbox-results [data-kind=completion]").getByText("Other result").waitFor();
  const other = await page.context().browser().newPage();
  await other.goto(new URL(page.url()).origin + "/#" + "b".repeat(32));
  await open(other);
  await other.locator("#inbox-results [data-kind=completion]").getByText("Other result").waitFor();
  assert.deepEqual(errors, []);
});

test("agent rail preserves orphans and breaks helper cycles without duplicating panes", async (t) => {
  const team = workspace(fixture.workspace, "Main", "Mercury", fixture.pane);
  team.panes.push({ ...team.panes[0], id: secondPane }, { ...team.panes[0], id: spawnedPane });
  const { page, errors } = await start(t, team, async (page) => {
    await page.setViewportSize({ width: 1100, height: 800 });
    await page.route("**/api/v2/actions", (route) =>
      route.fulfill({ json: { version: 2, actions: [{ id: "automation.status" }] } }));
    const helpers = [{ parent: replacementPane, helper: fixture.pane, name: "Orphan" },
      { parent: spawnedPane, helper: secondPane, name: "Agent A" },
      { parent: secondPane, helper: spawnedPane, name: "Agent B" }];
    await page.route("**/api/v2/actions/automation.status", (route) =>
      route.fulfill({ json: { result: { type: "automation", value: { helpers } }, cursor: fixture.cursor } }));
  });
  const rail = page.locator("#agent-rail");
  await rail.getByText(/Orphan/).waitFor();
  assert.equal(await rail.locator("button:not([aria-expanded])").count(), 3);
  assert.equal(await rail.locator("[aria-expanded]").count(), 1);
  assert.deepEqual(errors, []);
});

test("agent rail preserves a pending click across an unrelated status change", { timeout: 20000 }, async (t) => {
  const { page, state, first, second, errors } = await setup(t);
  const started = Promise.withResolvers();
  const hold = Promise.withResolvers();
  state.beforeActionReply = async ({ action, workspace_id }) => {
    if (action !== "workspace.state" || workspace_id !== second.id) return;
    state.beforeActionReply = null;
    started.resolve();
    await hold.promise;
  };
  const rail = page.locator("#agent-rail");
  await rail.getByRole("button", { name: /Preview/ }).click();
  await started.promise;
  try {
    first.panes[0].agent_state = "thinking";
    await page.evaluate(() => refreshWorkspace(true));
    await rail.getByRole("button", { name: /Working/ }).waitFor();
  } finally {
    hold.resolve();
  }
  await page.waitForFunction((id) => document.getElementById("pane-id").textContent === id, secondPane);
  assert.equal(await page.evaluate(() => workspaceId), second.id);
  assert.deepEqual(errors, []);
});

test("agent rail rejects a parked helper before switching workspaces or focusing a fallback", async (t) => {
  const first = workspace(fixture.workspace, "Main", "Mercury", fixture.pane);
  const second = workspace(spawnedPane, "Preview", "Venus", secondPane);
  second.panes.push({ ...second.panes[0], id: replacementPane, agent_state: "idle", session_name: "Fallback" });
  const { page, errors } = await start(t, first, async (page, state) => {
    await page.setViewportSize({ width: 1100, height: 800 });
    state.workspaces = [first, second];
    state.tasks = { revision: 1, tabs: [], names: {}, parked: [secondPane] };
  });
  await page.locator("#agent-rail").getByRole("button", { name: /Reviewer.*Preview/ }).click();
  await page.getByText("This terminal is parked. Restore it in Organize.", { exact: true }).waitFor();
  assert.equal(await page.evaluate(() => workspaceId), first.id);
  assert.equal(await page.locator("#pane-id").textContent(), fixture.pane);
  assert.deepEqual(errors, []);
});

test("agent rail opens a nested task with file review immediately available", async (t) => {
  const first = workspace(fixture.workspace, "Main", "Mercury", fixture.pane);
  const second = workspace(spawnedPane, "Preview", "Venus", secondPane);
  second.panes.push({ ...second.panes[0], id: replacementPane, agent_state: "idle", session_name: "Shell" });
  const tab = { id: crypto.randomUUID(), name: "Review", panes: [secondPane, replacementPane], vertical: true, ratio: 40 };
  const { page, errors } = await start(t, first, async (page, state) => {
    await page.setViewportSize({ width: 1400, height: 900 });
    state.workspaces = [first, second];
    state.files = async () => ({ relative: "", fallback: false, next_offset: null, entries: [] });
    state.tasks = { revision: 1, tabs: [tab], names: {}, parked: [] };
    state.trees = { [tab.id]: { split: { axis: "vertical", ratio: 40,
      first: { leaf: secondPane }, second: { leaf: replacementPane } } } };
  });
  await page.locator("#agent-rail").getByRole("button", { name: /Reviewer.*Preview/ }).click();
  await page.locator('#terminal-layout[data-tree] .tree-divider[aria-valuenow="40"]').waitFor();
  await page.locator("#toggle-files").click();
  await page.locator("#review").waitFor();
  assert.equal(await page.locator("#pane-id").textContent(), secondPane);
  assert.deepEqual(errors, []);
});

test("inbox_reads_window_mode shares explicit completions and isolates independent reads and late replies", async (t) => {
  const { page, first, state, errors } = await setup(t);
  state.workspaces = [first];
  first.panes[0].program_status = { state: "done", revision: 5 };
  await page.evaluate(() => refreshAll());
  state.board.recent = [1, 2].map((sequence) => ({ kind: "task_finished", sequence, task: secondPane,
    name: "Reviewer", outcome: "completed", result: "Result " + sequence, at_ms: Date.now() }));
  const published = [];
  const board = { kind: "board", sequence: 1, task_id: secondPane };
  const receipts = [board];
  let hold;
  let offline = false;
  let reject = false;
  await page.route("**/api/v2/inbox", async (route) => {
    const req = route.request();
    assert.equal(req.method(), "POST");
    assert.ok(req.headers().authorization?.startsWith("Bearer "));
    const account = req.headers()["x-daedalus-inbox"];
    const body = req.postDataJSON();
    assert.equal(body.workspace_id, first.id);
    assert.ok(!req.postData().includes(account));
    if (reject) return route.fulfill({ status: 403 });
    if (body.action === "inbox.read.mark") {
      if (offline) return route.abort();
      published.push(body.receipt);
      receipts.push(body.receipt);
      await new Promise((resolve) => { hold = resolve; });
    } else assert.equal(body.action, "inbox.read.list");
    return route.fulfill({ json: { revision: receipts.length, receipts: account === "dinbox." + secondPane ? receipts : [] } });
  });
  await open(page);
  const key = page.locator("#inbox-key");
  assert.equal(await key.count(), 1);
  const mode = page.locator("#inbox-independent");
  const signIn = async (id) => {
    await key.fill("dinbox." + id);
    await page.locator("#inbox-connect").click();
    assert.equal(await key.inputValue(), "");
    await page.locator("#inbox-sync-status").getByText(/Shared/).waitFor({ timeout: 3000 });
    assert.equal(await mode.isChecked(), false);
  };
  const count = (n) => page.waitForFunction((n) => document.querySelectorAll("#inbox-results article").length === n,
    n, { timeout: 3000 });
  const mark = (text) => page.locator("#inbox-results article").filter({ hasText: text }).getByText("Mark read").click();
  await count(3);
  await signIn(secondPane);
  await count(2);
  await mode.check();
  await count(3);
  await mark("Result 1");
  await count(2);
  await mark("Done");
  await count(1);
  first.panes[0].program_status = { state: "done", revision: 6 };
  await page.evaluate(() => refreshAll());
  await count(2);
  await mark("Done");
  await count(1);
  first.panes[0].program_status = { state: "done", revision: 5 };
  await page.evaluate(() => refreshAll());
  await count(1);
  await mode.uncheck();
  await count(2);
  assert.equal(published.length, 0);
  offline = true;
  await mark("Result 2");
  await page.locator("#inbox-sync-status").getByText(/retry/i).waitFor({ timeout: 3000 });
  offline = false;
  await page.evaluate(() => refreshAll());
  await poll(() => hold);
  assert.deepEqual(published, [{ ...board, sequence: 2 }]);
  await mode.check();
  hold();
  hold = null;
  await count(1);
  assert.match(await page.locator("#inbox-results article").innerText(), /Result 2/);
  await mode.uncheck();
  await count(1);
  await mark("Done");
  await poll(() => hold);
  assert.deepEqual(published[1], { kind: "done", pane_id: fixture.pane, revision: 5 });
  await page.locator("#inbox-disconnect").click();
  await signIn(spawnedPane);
  hold();
  await count(3);
  await mode.check();
  await count(3);
  reject = true;
  await mode.uncheck();
  await key.waitFor({ timeout: 3000 });
  await count(3);
  assert.equal(await page.evaluate(() => [localStorage, sessionStorage].some((s) => JSON.stringify(s).includes("dinbox."))), false);
  assert.deepEqual(errors, []);
});

test("inbox_reads_window_mode stays local on old daemons and signs out when the daemon changes", async (t) => {
  const { page, first, state, errors } = await setup(t);
  state.workspaces = [first];
  first.panes[0].program_status = { state: "done", revision: 1 };
  await page.evaluate(() => refreshAll());
  let supported = false;
  const published = [];
  await page.route("**/api/v2/inbox", (route) => {
    const body = route.request().postDataJSON();
    if (body.receipt) published.push(body.receipt);
    return supported ? route.fulfill({ json: { revision: 0, receipts: [] } }) : route.fulfill({ status: 404 });
  });
  await open(page);
  const connect = async () => {
    await page.locator("#inbox-key").fill("dinbox." + spawnedPane);
    await page.locator("#inbox-connect").click();
  };
  await connect();
  const status = page.locator("#inbox-sync-status");
  await status.getByText(/unavailable/).waitFor({ timeout: 3000 });
  const button = page.locator("#inbox-results").getByText("Mark read");
  const stale = await button.elementHandle();
  await button.click();
  supported = true;
  await connect();
  await status.getByText(/Shared/).waitFor({ timeout: 3000 });
  await button.waitFor();
  await stale.evaluate((node) => node.click());
  assert.equal(await button.count(), 1);
  state.daemonCursor = { epoch: replacementPane, sequence: 0 };
  await page.evaluate(() => refreshAll());
  await page.locator("#inbox-key").waitFor({ timeout: 3000 });
  await page.locator("#agent-inbox[aria-busy=false]").waitFor();
  assert.equal(await button.count(), 0);
  assert.equal(published.length, 0);
  assert.deepEqual(errors, []);
});

async function connectReads(page) {
  await open(page);
  await page.locator("#inbox-key").fill("dinbox." + spawnedPane);
  await page.locator("#inbox-connect").click();
}

test("inbox_reads_review rechecks the daemon between pending marks", async (t) => {
  const { page, state, first, errors } = await setup(t);
  state.workspaces = [first];
  state.board.recent = [1, 2].map((sequence) => ({ kind: "task_finished", sequence, task: secondPane,
    name: "Reviewer", outcome: "completed", result: "Result " + sequence, at_ms: Date.now() }));
  await page.evaluate(() => refreshAll());
  let replaced = false;
  let hold;
  const published = [];
  await page.route("**/api/v2/events*", (route) => replaced ?
    route.fulfill({ json: { cursor: { epoch: replacementPane, sequence: 0 }, events: [] } }) : route.continue());
  await page.route("**/api/v2/inbox", async (route) => {
    const { receipt } = route.request().postDataJSON();
    if (receipt) {
      published.push(receipt);
      replaced = true;
    } else if (hold) await hold.promise;
    await route.fulfill({ json: { revision: published.length, receipts: published } });
  });
  await connectReads(page);
  await page.locator("#inbox-sync-status").getByText(/Shared/).waitFor();
  hold = Promise.withResolvers();
  const request = page.waitForRequest("**/api/v2/inbox");
  await page.evaluate(() => refreshAll());
  await request;
  for (const n of [1, 2]) {
    await page.locator("#inbox-results article").filter({ hasText: "Result " + n }).getByText("Mark read").click();
  }
  hold.resolve();
  await page.locator("#inbox-key").waitFor();
  assert.equal(published.length, 1);
  assert.deepEqual(errors, []);
});

test("inbox_reads_review queues reads while checking shared access", async (t) => {
  const { page, state, first, errors } = await setup(t);
  state.workspaces = [first];
  first.panes[0].program_status = { state: "done", revision: 1 };
  await page.evaluate(() => refreshAll());
  const hold = Promise.withResolvers();
  const published = [];
  await page.route("**/api/v2/inbox", async (route) => {
    const { receipt } = route.request().postDataJSON();
    if (receipt) published.push(receipt);
    else await hold.promise;
    await route.fulfill({ json: { revision: published.length, receipts: published } });
  });
  await connectReads(page);
  await page.locator("#inbox-results").getByText("Mark read").click();
  assert.equal(published.length, 0);
  hold.resolve();
  await poll(() => published.length);
  assert.deepEqual(published, [{ kind: "done", pane_id: fixture.pane, revision: 1 }]);
  assert.deepEqual(errors, []);
});

test("inbox_reads_review a vanished workspace keeps the other workspace signed in", async (t) => {
  const { page, first, second, errors } = await setup(t);
  first.panes[0].program_status = { state: "done", revision: 3 };
  await page.evaluate(() => refreshAll());
  const published = [];
  await page.route("**/api/v2/inbox", async (route) => {
    const { workspace_id, receipt } = route.request().postDataJSON();
    if (workspace_id === second.id) {
      return route.fulfill({ status: 404, json: { error: { code: "workspace_not_found", message: "Workspace unavailable." } } });
    }
    if (receipt) published.push(receipt);
    return route.fulfill({ json: { revision: published.length, receipts: published } });
  });
  await connectReads(page);
  await page.locator("#inbox-sync-status").getByText(/Shared reads$/).waitFor();
  await page.locator("#inbox-results").getByText("Mark read").click();
  await poll(() => published.length);
  assert.equal(await page.locator("#inbox-disconnect").isVisible(), true);
  assert.deepEqual(errors, []);
});
