const assert = require("node:assert/strict");
const { test } = require("node:test");
const { afterBrowserReply, fixture, fixtureAgentOutput, poll, recordFixtureActivity, secondPane, start, userWorkspace } = require("./fixture.cjs");

test("Activity opens the retained row inside a bounded page of a tall terminal", async (t) => {
  const { page, calls, state } = await start(t, userWorkspace, (_, state) => {
    state.tallTerminal = { rows: 400, scrollback: 400, recorded: 399 };
  });
  const output = page.getByTestId("terminal-output");
  await output.getByText("Row 799", { exact: true }).waitFor({ state: "attached" });
  await page.setViewportSize({ width: 1200, height: 800 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await page.getByRole("navigation", { name: "Workspaces", exact: true })
    .getByRole("button", { name: "Activity", exact: true }).click();
  const activity = page.getByRole("dialog", { name: "Workspace activity" });
  await activity.getByText("This workspace has no recorded activity.").waitFor();
  recordFixtureActivity(state, fixture.workspace, fixtureAgentOutput(fixture.pane, 399));
  await activity.getByRole("button", { name: "Check for new activity" }).click();
  await activity.getByRole("button", { name: "View recorded output" }).click();
  assert(await board.isHidden());
  assert(await page.locator("#terminal-capture").evaluate((node) => node === document.activeElement));
  const history = () => calls.find(({ request }) => request.action === "terminal.scrollback")?.request;
  await poll(() => Boolean(history()));
  assert.deepEqual([history().offset_from_bottom, history().count], [300, 200]);
  await output.getByText("Row 399", { exact: true }).waitFor({ state: "attached" });
  await page.waitForFunction(() => {
    const viewport = document.querySelector("#terminal-viewport").getBoundingClientRect();
    const row = document.querySelector('#screen [data-row="399"]').getBoundingClientRect();
    return row.top >= viewport.top && row.bottom <= viewport.bottom;
  });
});

test("the rail recaps a workspace visit without consuming the Activity dialog history", async (t) => {
  const second = { ...userWorkspace, id: "77777777-7777-4777-8777-777777777777", name: "Other workspace", panes: [] };
  const { page, state } = await start(t, userWorkspace, (_, state) => {
    state.workspaces = [userWorkspace, second];
    recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 1 } });
  });
  const recap = page.getByRole("region", { name: "Since you left" });
  await recap.getByText("First visit", { exact: true }).waitFor();
  await page.getByTestId("workspace-" + second.id).click();
  await page.getByRole("heading", { name: second.name, exact: true }).waitFor();
  const workspaces = page.getByRole("button", { name: "Workspaces", exact: true });
  if (await workspaces.getAttribute("aria-expanded") === "false") await workspaces.click();
  await recap.getByText("First visit", { exact: true }).waitFor();

  recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 4 } });
  recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 4 } });
  recordFixtureActivity(state, fixture.workspace, { Agent: { pane_id: fixture.pane, state: "thinking" } });
  await page.getByTestId("workspace-" + fixture.workspace).click();
  await recap.getByText("Ports changed · 4 bound", { exact: true }).waitFor();
  assert.equal(await recap.getByText("Ports changed · 4 bound", { exact: true }).count(), 1);
  assert.equal(await recap.getByText("Ports changed · 1 bound", { exact: true }).count(), 0);
  await page.getByRole("button", { name: "Activity", exact: true }).click();
  const activity = page.getByRole("dialog", { name: "Workspace activity" });
  await activity.getByText(/Bound ports · 4/).first().waitFor();
  assert.equal(await activity.getByText(/Bound ports · 4/).count(), 2);
  await activity.getByRole("button", { name: "Close", exact: true }).click();
  await page.setViewportSize({ width: 320, height: 720 });
  const agent = recap.getByRole("button", { name: "Agent started thinking", exact: true });
  assert((await agent.boundingBox()).height >= 44);
  await agent.press("Enter");
  await page.waitForFunction(() => document.activeElement?.id === "terminal-capture");
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
});

test("short Workspace activity scrolls history below fixed refresh and close actions", async (t) => {
  const { page, state } = await start(t, userWorkspace, undefined, { hasTouch: true, ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.setViewportSize({ width: 320, height: 420 });
  await page.getByRole("button", { name: "Activity", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Workspace activity" });
  await dialog.getByText("This workspace has no recorded activity.").waitFor();
  for (let bound = 1; bound <= 30; bound++) {
    recordFixtureActivity(state, fixture.workspace, { Ports: { bound } });
  }
  await dialog.getByRole("button", { name: "Check for new activity", exact: true }).click();
  const history = dialog.locator("#journal-list");
  await history.getByRole("listitem").first().waitFor();
  await page.waitForFunction(() => {
    const node = document.getElementById("journal-list");
    return node.clientHeight > 0 && node.scrollHeight > node.clientHeight;
  });
  const header = dialog.locator("header");
  const initial = await header.boundingBox();
  const bounds = await history.boundingBox();
  await page.mouse.move(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2);
  await page.mouse.wheel(0, 340);
  await page.waitForFunction(() => document.getElementById("journal-list").scrollTop > 0);
  assert.deepEqual(await header.boundingBox(), initial);
  assert.equal(await dialog.evaluate((node) => node.scrollTop), 0);
  await history.focus();
  assert(await history.evaluate((node) => node === document.activeElement));
  await dialog.getByRole("button", { name: "Close", exact: true }).click();
  await dialog.waitFor({ state: "hidden" });
});

test("Activity replays only new entries when each workspace is reopened", async (t) => {
  const second = { ...userWorkspace, id: "77777777-7777-4777-8777-777777777777", name: "Other workspace", panes: [] };
  const { page, calls, state } = await start(t, userWorkspace, (_, state) => {
    state.workspaces = [userWorkspace, second];
    recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 1 } });
  });
  await page.setViewportSize({ width: 980, height: 720 });
  const open = page.getByRole("button", { name: "Activity", exact: true });
  const activity = page.getByRole("dialog", { name: "Workspace activity" });
  const close = activity.getByRole("button", { name: "Close", exact: true });
  const empty = activity.getByText("This workspace has no recorded activity.");
  await poll(() => calls.some(({ request }) => request.action === "workspace.activity" && request.after === null));
  recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 4 } });
  await open.click();
  await activity.getByText(/Bound ports · 4/).waitFor();
  assert.equal(await activity.getByText(/Bound ports · 1/).count(), 0);
  await close.click();
  recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 2 } });

  await page.getByTestId("workspace-" + second.id).click();
  await page.getByRole("heading", { name: second.name, exact: true }).waitFor();
  await open.click();
  await empty.waitFor();
  await close.click();
  recordFixtureActivity(state, second.id, { Ports: { bound: 3 } });

  await page.getByTestId("workspace-" + fixture.workspace).click();
  await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
  await open.click();
  await activity.getByText(/Bound ports · 2/).waitFor();
  assert.equal(await activity.getByText(/Bound ports · [13]/).count(), 0);
  await close.click();
  await open.click();
  await activity.getByText(/Bound ports · 2/).waitFor();
  assert.equal(await activity.getByRole("listitem").count(), 2);
  await close.click();
  await page.getByTestId("workspace-" + second.id).click();
  await page.getByRole("heading", { name: second.name, exact: true }).waitFor();
  await open.click();
  await activity.getByText(/Bound ports · 3/).waitFor();
  const reads = calls.filter(({ request }) => request.action === "workspace.activity").map(({ request }) => request);
  // A return reads once for the rail and once from the dialog's own cursor.
  assert.deepEqual(reads.map(({ workspace_id, after }) => [workspace_id, after?.seq ?? null]),
    [[fixture.workspace, null], [fixture.workspace, 1], [second.id, null], [second.id, 0],
      [fixture.workspace, 1], [fixture.workspace, 2], [fixture.workspace, 3], [second.id, 0], [second.id, 0]]);
});

test("a recap reply cannot replace or acknowledge activity from a subsequent visit", async (t) => {
  const second = { ...userWorkspace, id: "77777777-7777-4777-8777-777777777777", name: "Other workspace", panes: [] };
  const { page, state } = await start(t, userWorkspace, (_, state) => {
    state.workspaces = [userWorkspace, second];
  });
  await page.setViewportSize({ width: 980, height: 720 });
  const recap = page.getByRole("region", { name: "Since you left" });
  await recap.getByText("First visit", { exact: true }).waitFor();
  const select = (id) => page.getByTestId("workspace-" + id).click();
  await select(second.id);
  const secondRecap = recap.and(page.locator(`[data-workspace="${second.id}"]`));
  await secondRecap.getByText("First visit", { exact: true }).waitFor();
  recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 1 } });
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let intercepted = false;
  await page.route("**/api/v2/actions/workspace.activity", async (route) => {
    const request = route.request().postDataJSON().request;
    if (intercepted || request.workspace_id !== fixture.workspace || !request.after) {
      await route.continue();
      return;
    }
    const response = await route.fetch();
    intercepted = true;
    await held;
    await route.fulfill({ response, headers: { "x-fixture-held": "recap" } });
  });
  await select(fixture.workspace);
  await poll(() => intercepted);
  await select(second.id);
  await secondRecap.getByText("No changes observed while away", { exact: true }).waitFor();
  recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 2 } });
  await select(fixture.workspace);
  await recap.getByText("Ports changed · 2 bound", { exact: true }).waitFor();
  const late = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "recap");
  release();
  await afterBrowserReply(page, await late);
  assert.equal(await recap.getByText("Ports changed · 2 bound", { exact: true }).count(), 1);
  await page.reload();
  await recap.getByText("No changes observed while away", { exact: true }).waitFor();
});

test("the rail recaps activity after returning to the same browser workspace", async (t) => {
  const { page, state } = await start(t);
  const recap = page.getByRole("region", { name: "Since you left" });
  await recap.getByText("First visit", { exact: true }).waitFor();
  // Headless Chromium emulates focus on every page, so drive the document focus state directly.
  await page.evaluate(() => {
    Object.defineProperty(document, "hasFocus", { configurable: true, value: () => false });
    window.dispatchEvent(new Event("blur"));
  });
  recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 7 } });
  await recap.getByText("First visit", { exact: true }).waitFor();
  await page.evaluate(() => {
    delete document.hasFocus;
    window.dispatchEvent(new Event("focus"));
  });
  await recap.getByText("Ports changed · 7 bound", { exact: true }).waitFor();
});

test("a delayed Activity page cannot replace the replay from a reopened dialog", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let delayed = false;
  const { page, calls, state } = await start(t);
  const open = page.getByRole("button", { name: "Activity", exact: true });
  const activity = page.getByRole("dialog", { name: "Workspace activity" });
  const close = activity.getByRole("button", { name: "Close", exact: true });
  await open.click();
  await activity.getByText("This workspace has no recorded activity.").waitFor();
  await close.click();
  recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 1 } });
  await page.route("**/api/v2/actions/workspace.activity", async (route) => {
    const hold = !delayed;
    const response = await route.fetch();
    if (hold) {
      delayed = true;
      await held;
      await route.fulfill({ response, headers: { "x-fixture-held": "true" } });
    } else await route.fulfill({ response });
  });
  await open.click();
  await poll(() => delayed);
  await close.click();
  recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 2 } });
  await open.click();
  await activity.getByText(/Bound ports · 2/).waitFor();
  const late = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
  release();
  await afterBrowserReply(page, await late);
  await activity.getByRole("button", { name: "Check for new activity" }).click();
  await poll(() => calls.filter(({ request }) => request.action === "workspace.activity").length === 5);
  assert.equal(calls.findLast(({ request }) => request.action === "workspace.activity").request.after.seq, 2);
  assert.equal(await activity.getByRole("listitem").count(), 2);
});

for (const failure of ["request failure", "wrong workspace"]) {
  test(`Activity retries the observation watermark after a ${failure}`, async (t) => {
    let completed = 0;
    const { page, calls, state } = await start(t, userWorkspace, async (page, state) => {
      recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 1 } });
      await page.route("**/api/v2/actions/workspace.activity", async (route) => {
        const response = await route.fetch();
        if (completed === 0 && failure === "request failure") {
          await route.fulfill({ status: 500, json: { error: { code: "io_error", message: "Activity unavailable." } } });
        } else if (completed === 0) {
          const body = await response.json();
          body.result.value.Activity.workspace_id = "77777777-7777-4777-8777-777777777777";
          await route.fulfill({ response, json: body });
        } else await route.fulfill({ response });
        completed++;
      });
    });
    await poll(() => completed === 1);
    await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    await page.evaluate(() => refreshWorkspace(true));
    await poll(() => completed === 2);
    recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 2 } });
    await page.getByRole("button", { name: "Activity", exact: true }).click();
    const activity = page.getByRole("dialog", { name: "Workspace activity" });
    await activity.getByText(/Bound ports · 2/).waitFor();
    assert.equal(await activity.getByText(/Bound ports · 1/).count(), 0);
    const reads = calls.filter(({ request }) => request.action === "workspace.activity");
    assert.deepEqual(reads.map(({ request }) => request.after?.seq ?? null), [null, null, 1]);
  });
}

test("an Activity baseline is shared with overlapping workspace observations and dialog opens", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let attempted = 0;
  let rejected = false;
  const { page, calls, state } = await start(t, userWorkspace, async (page) => {
    await page.route("**/api/v2/actions/workspace.activity", async (route) => {
      const request = route.request().postDataJSON().request;
      const response = await route.fetch();
      if (request.after === null) {
        if (++attempted === 1) {
          await route.fulfill({ status: 500, json: { error: { code: "io_error", message: "Activity unavailable." } } });
          rejected = true;
          return;
        }
        if (attempted === 2) await held;
      }
      await route.fulfill({ response });
    });
  });
  await poll(() => rejected);
  await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  const open = page.getByRole("button", { name: "Activity", exact: true });
  const activity = page.getByRole("dialog", { name: "Workspace activity" });
  await open.click();
  await poll(() => attempted === 2);
  await page.evaluate(() => refreshWorkspace(true));
  await activity.getByRole("button", { name: "Close", exact: true }).click();
  await open.click();
  recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 2 } });
  release();
  await activity.getByText(/Bound ports · 2/).waitFor();
  assert.deepEqual(calls.filter(({ request }) => request.action === "workspace.activity")
    .map(({ request }) => request.after?.seq ?? null), [null, null, 0]);
});

test("a deferred Activity jump cannot apply on a later terminal visit", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  let claimed = false;
  let pending = false;
  const { page, calls, state } = await start(t);
  await page.getByTestId("terminal-output").getByText("Initial text", { exact: false }).waitFor();
  await page.getByTestId("terminal-" + secondPane).click();
  await page.getByRole("button", { name: "Activity", exact: true }).click();
  const activity = page.getByRole("dialog", { name: "Workspace activity" });
  await activity.getByText("This workspace has no recorded activity.").waitFor();
  recordFixtureActivity(state, fixture.workspace, fixtureAgentOutput(fixture.pane, 3));
  await activity.getByRole("button", { name: "Check for new activity" }).click();
  await page.route("**/api/v2/actions/terminal.updates", async (route) => {
    const request = route.request().postDataJSON().request;
    if (claimed || request.pane_id !== fixture.pane || request.after !== null) return route.continue();
    claimed = true;
    const response = await route.fetch();
    pending = true;
    await held;
    await route.fulfill({ response, headers: { ...response.headers(), "x-fixture-held": "true" } });
  });
  try {
    await activity.getByRole("button", { name: "View recorded output" }).click();
    await poll(() => pending);
    await Promise.all([
      page.waitForResponse((response) => response.url().endsWith("/terminal.updates") &&
        response.request().postDataJSON()?.request.pane_id === secondPane),
      page.getByTestId("terminal-" + secondPane).click(),
    ]);
    await page.getByTestId("terminal-" + fixture.pane).click();
    await page.getByTestId("terminal-output").getByText("Initial text", { exact: false }).waitFor();
    const delayed = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
    release();
    await afterBrowserReply(page, await delayed);
    assert(!calls.some(({ request }) => request.action === "terminal.scrollback"));
  } finally {
    release();
    await page.unrouteAll({ behavior: "wait" });
  }
});

test("only a successful list retires workspace caches and preserves pending team requests", async (t) => {
  const second = { ...userWorkspace, id: "77777777-7777-4777-8777-777777777777", name: "Other workspace", panes: [] };
  const { page, state, errors } = await start(t, userWorkspace, (_, state) => {
    state.workspaces = [userWorkspace, second];
  });
  const first = fixture.workspace;
  await page.setViewportSize({ width: 1200, height: 800 });
  await page.waitForFunction((id) => recapCursors.get(id) && sharedStates.get(id), first);
  const saved = await page.evaluate((id) => {
    planSelection(id).openPlanCli = "first";
    splitSelections.set(id, { defaults: {}, agent: "first" });
    window.releaseAnswer = holdRequest(id, "request");
    return localStorage.getItem("daedalus.browser.recap." + id);
  }, first);
  const cached = () => page.evaluate((id) =>
    [sharedStates, journalReplays, recapCursors, splitSelections, planSelections, flights].map((cache) => Boolean(cache.get(id))), first);
  const select = async (workspace) => {
    await page.getByTestId("workspace-" + workspace.id).click();
    await page.getByRole("heading", { name: workspace.name, exact: true }).waitFor();
  };
  await select(second);
  assert.deepEqual(await cached(), Array(6).fill(true));
  await select(userWorkspace);
  assert.equal(await page.evaluate((id) => planSelection(id).openPlanCli, first), "first");
  await select(second);
  const list = "**/api/v2/actions/workspace.list";
  await page.route(list, (route) => route.fulfill({ status: 500, json: { error: { code: "io_error", message: "Failed" } } }));
  await page.evaluate(() => refreshWorkspace(true));
  assert.deepEqual(await cached(), Array(6).fill(true));
  state.workspaces = [second];
  await page.unroute(list);
  await page.evaluate(() => refreshWorkspace(true));
  assert.deepEqual(await cached(), [false, false, false, false, false, true]);
  await page.evaluate(() => releaseAnswer());
  await page.evaluate(() => refreshWorkspace(true));
  assert.deepEqual(await cached(), Array(6).fill(false));
  assert.equal(await page.evaluate((id) => localStorage.getItem("daedalus.browser.recap." + id), first), saved);
  assert.deepEqual(errors, []);
});

test("a widget save arriving after the last workspace closes cannot restore settings", async (t) => {
  const { page, state, calls, errors } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.widgets = [{ id: "checks", name: "Checks", pinned: false, definition: { display: { elements: [] } } }];
  });
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  state.beforeActionReply = ({ action }) => action === "widget.update" ? held : undefined;
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "Edit widget", exact: true }).click();
  await page.getByRole("button", { name: "Save widget", exact: true }).click();
  await poll(() => calls.some(({ request }) => request.action === "widget.update"));
  const cached = () => page.evaluate((id) => Boolean(sharedStates.get(id)), fixture.workspace);
  assert(await cached());
  state.workspaces = [];
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await cached(), false);
  const late = page.waitForResponse("**/api/v2/actions/widget.update");
  release();
  await afterBrowserReply(page, await late);
  assert.equal(await cached(), false);
  assert.deepEqual(errors, []);
});
