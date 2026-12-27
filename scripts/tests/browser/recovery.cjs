const assert = require("node:assert/strict");
const test = require("node:test");
const { afterBrowserReply, fixture, rpc, secondPane, spawnedPane, start, userWorkspace, uuid } = require("./fixture.cjs");

const commands = ["recovery.list", "recovery.open", "recovery.discard", "recovery.history", "recovery.clear"];
const hostile = "<img src=x onerror=alert(1)>\nprivate output";
const agent = { pane_id: fixture.pane, role: "agent", name: "Review", cwd: "/project/sub", available: true,
  resume: "Codex · " + secondPane, history: hostile + "\n".repeat(36) };
const service = { pane_id: secondPane, role: "service", name: "Service", cwd: "/missing", available: false,
  resume: null, history: "" };
const target = (action, fields = {}) => ({ action, workspace_id: fixture.workspace, ...fields });
const control = (parent, name) => parent.getByRole("button", { name, exact: true });

async function recovery(t, enabled = true, tasks) {
  const requests = [];
  const saved = { reopened: {}, history_enabled: enabled, entries: [{ ...agent, history: enabled ? hostile : "" }, service] };
  const result = await start(t, { ...userWorkspace, panes: [], default_panes_pending: true }, async (page, state) => {
    state.actions = tasks ? [...commands, "terminal.tasks", "recovery.group"] : commands;
    if (tasks) state.tasks = saved.tasks = tasks;
    await page.route("**/api/v2/actions", (route) =>
      route.fulfill({ json: { version: 2, actions: state.actions.map((id) => ({ id })) } }));
    await page.route("**/api/v2/actions/recovery.*", async (route) => {
      const call = route.request().postDataJSON();
      requests.push(call);
      const data = call.request;
      const send = (result) => route.fulfill({ json: { result, cursor: fixture.cursor } });
      if (data.action === "recovery.list") {
        await state.pause;
        return send({ type: "recovery", value: saved });
      }
      if (data.action === "recovery.group") {
        const stale = !saved.entries.some((entry) => entry.pane_id === service.pane_id);
        const pane = { ...userWorkspace.panes[0], id: spawnedPane, cwd: agent.cwd };
        state.workspace = { ...state.workspace, panes: [pane] };
        saved.entries = saved.entries.filter((entry) => entry.pane_id !== agent.pane_id);
        if (saved.tasks) {
          const remap = (id) => id === agent.pane_id ? spawnedPane : id;
          state.tasks = saved.tasks = { ...saved.tasks, revision: saved.tasks.revision + 1,
            tabs: saved.tasks.tabs.map((tab) => ({ ...tab, panes: tab.panes.map(remap) })),
            parked: saved.tasks.parked.map(remap) };
        }
        return send({ type: "recovered", value: [
          { pane_id: agent.pane_id, pane, error: null },
          { pane_id: service.pane_id, pane: null, error: stale ? "Already recovered" : "Directory unavailable." },
        ] });
      }
      if (data.action === "recovery.history") saved.history_enabled = data.enabled;
      if (data.action === "recovery.clear" || !saved.history_enabled) {
        saved.reopened = {};
        saved.entries = saved.entries.map((entry) => ({ ...entry, history: "" }));
      }
      if (data.pane_id) {
        const offer = saved.entries.find((entry) => entry.pane_id === data.pane_id);
        if (!offer || state.failResume && data.resume) {
          return route.fulfill({ status: 400, json: { error: { message: offer ? "Resume failed" : "Already recovered" } } });
        }
        saved.entries = saved.entries.filter((entry) => entry !== offer);
        if (data.action === "recovery.open") {
          if (offer.history) saved.reopened[spawnedPane] = offer.history;
          const pane = { ...userWorkspace.panes[0], id: spawnedPane, cwd: offer.cwd };
          state.workspace = { ...state.workspace, panes: [pane] };
          return send(rpc("PaneSpawned", pane));
        }
      }
      return send({ type: "rpc", value: "Ok" });
    });
  });
  const { page } = result;
  await page.locator("#empty-recovery").waitFor();
  const dialog = page.getByRole("dialog", { name: "Recovery" });
  return { ...result, requests, saved, dialog, review: dialog.locator("section").filter({ hasText: "Review" }) };
}

test("recovery.list and recovery.open restore only the selected dormant terminal", async (t) => {
  const { page, calls, requests, dialog, review, errors } = await recovery(t);
  assert.deepEqual(requests, []);
  await page.locator("#empty-recovery").click();
  await review.getByText("Saved history (read-only)").click();
  assert.equal(await review.locator("pre").textContent(), hostile);
  assert.equal(await review.locator("img").count(), 0);
  assert.match(await review.innerText(), /Review · Agent[\s\S]*\/project\/sub[\s\S]*Codex · aaaaaaaa/);
  const missing = dialog.locator("section").filter({ hasText: "Directory unavailable" });
  assert.equal(await missing.getByRole("heading").innerText(), "Service · " + secondPane.slice(0, 8));
  assert.match(await missing.innerText(), /\/missing/);
  assert.deepEqual(await missing.getByRole("button").allTextContents(), ["Discard"]);
  assert(await dialog.evaluate((node) => node.scrollWidth <= node.clientWidth));
  assert.deepEqual(requests.map(({ request }) => request), [target("recovery.list")]);
  assert.equal(requests[0].request_id, null);
  assert(!calls.some(({ request }) => ["workspace.start", "workspace.provision", "terminal.spawn"].includes(request.action)));
  await control(review, "Resume session").click();
  assert.equal(requests.length, 1);
  await control(review, "Confirm").click();
  await dialog.getByText("Terminal opened.").waitFor();
  assert.deepEqual(requests[1].request, target("recovery.open", { pane_id: agent.pane_id, resume: true, cols: 120, rows: 40 }));
  assert.match(requests[1].request_id, uuid);
  assert.equal(requests[0].session_id, requests[1].session_id);
  assert.deepEqual(requests[2].request, target("recovery.list"));
  assert.equal(await review.count(), 0);
  await page.keyboard.press("Escape");
  await page.locator("#screen").getByText("Started runner output", { exact: false }).first().waitFor();
  assert(!calls.some(({ request }) => ["terminal.input", "terminal.send_bytes", "terminal.paste"].includes(request.action)));
  await page.locator("#workspace-actions").click();
  await page.locator("#open-recovery").click();
  await missing.waitFor();
  await dialog.getByText(/Previous output \(read-only\)/).click();
  assert.equal(await dialog.locator("pre").textContent(), hostile);
  assert.equal(await dialog.locator("img").count(), 0);
  await dialog.getByText("Terminal restarted").waitFor();
  await control(dialog, "Clear history").click();
  await control(dialog, "Confirm").click();
  await control(dialog, "Refresh").waitFor();
  assert.equal(await dialog.locator("pre").count(), 0);
  assert.deepEqual(errors, []);
});

test("recovery.history, recovery.clear and recovery.discard require explicit choices", async (t) => {
  const { page, requests, saved, dialog, review, state, errors } = await recovery(t, false);
  await page.locator("#empty-recovery").click();
  await control(dialog, "Record history").click();
  await dialog.getByText(/Save terminal output/).waitFor();
  assert(await control(dialog, "Cancel").evaluate((node) => node === document.activeElement));
  await page.keyboard.press("Enter");
  assert.equal(requests.length, 1);
  await control(dialog, "Record history").click();
  await control(dialog, "Confirm").click();
  await control(dialog, "Stop recording").waitFor();
  saved.entries[0].history = hostile;
  await control(dialog, "Refresh").click();
  await review.locator("details").waitFor();
  for (const label of ["Clear history", "Stop recording", "Discard"]) {
    const parent = label === "Discard" ? review : dialog;
    const before = requests.length;
    await control(parent, label).click();
    await control(parent, "Cancel").click();
    assert.equal(requests.length, before);
    await control(parent, label).click();
    await control(parent, "Confirm").click();
    await control(dialog, "Refresh").waitFor();
    assert.equal(await dialog.locator("details").count(), 0);
  }
  assert.equal(await review.count(), 0);
  const writes = requests.filter(({ request_id }) => request_id !== null);
  assert.deepEqual(writes.map(({ request }) => request), [target("recovery.history", { enabled: true }),
    target("recovery.clear"), target("recovery.history", { enabled: false }), target("recovery.discard", { pane_id: agent.pane_id })]);
  assert.equal(new Set(writes.map(({ request_id }) => request_id)).size, 4);
  state.workspace = { ...state.workspace, id: spawnedPane, name: "Other" };
  await page.evaluate(() => refreshWorkspace(true));
  await dialog.waitFor({ state: "hidden" });
  assert.deepEqual(errors, []);
});

test("recovery ignores stale workspace replies and unavailable actions", async (t) => {
  const { page, requests, saved, dialog, review, state, errors } = await recovery(t);
  state.actions = [];
  await page.locator("#empty-recovery").click();
  await dialog.getByText("This daemon does not support recovery.").waitFor();
  assert.deepEqual(requests, []);
  await page.keyboard.press("Escape");
  state.actions = commands;
  await page.locator("#empty-recovery").click();
  await review.waitFor();
  saved.entries = [];
  await control(review, "Open fresh shell").click();
  await control(review, "Confirm").click();
  await dialog.getByText("Already recovered").waitFor();
  assert.equal(await review.count(), 0);
  saved.entries = [agent];
  let release;
  state.pause = new Promise((resolve) => { release = resolve; });
  const response = page.waitForResponse("**/api/v2/actions/recovery.list");
  await control(dialog, "Refresh").click();
  state.workspace = { ...state.workspace, id: spawnedPane, name: "Other" };
  await page.evaluate(() => refreshWorkspace(true));
  release();
  await afterBrowserReply(page, await response);
  await dialog.waitFor({ state: "hidden" });
  assert.equal(await page.locator("#recovery-content").textContent(), "");
  assert.equal(requests.filter(({ request_id }) => request_id).length, 1);
  assert.deepEqual(errors, []);
});

test("a failed agent resume still offers an explicit fresh shell", async (t) => {
  const { page, state, dialog, review, requests } = await recovery(t, false);
  state.failResume = true;
  await page.locator("#empty-recovery").click();
  await control(review, "Resume session").click();
  assert.equal(requests.length, 1);
  await review.getByText(/Resume Codex/).waitFor();
  await control(review, "Confirm").click();
  await dialog.getByText("Resume failed").waitFor();
  assert.deepEqual(state.workspace.panes, []);
  await control(review, "Open fresh shell").click();
  await control(review, "Confirm").click();
  await dialog.getByText("Terminal opened.").waitFor();
  assert.deepEqual(requests[3].request, target("recovery.open", { pane_id: agent.pane_id, resume: false, cols: 120, rows: 40 }));
});

test("recovery.group previews a task and keeps failed offers", async (t) => {
  const selected = [agent.pane_id, service.pane_id];
  const tasks = { revision: 1, names: {}, parked: [secondPane],
    tabs: [{ id: secondPane, name: "Build", panes: selected }] };
  const { page, requests, dialog, errors } = await recovery(t, true, tasks);
  await page.locator("#empty-recovery").click();
  await control(dialog, "Review task · Build").click();
  assert.match(await dialog.innerText(), /Review[\s\S]*\/project\/sub[\s\S]*\/missing[\s\S]*Stays parked[\s\S]*Directory unavailable/);
  await control(dialog, "Cancel").click();
  await control(dialog, "Review task · Build").click();
  assert.equal(requests.length, 1);
  await control(dialog, "Open task shells").click();
  await dialog.getByText(/Shell opened/).waitFor();
  assert.equal(await page.locator("#pane-id").textContent(), spawnedPane);
  assert.deepEqual(requests[1].request, target("recovery.group", { selected, cols: 120, rows: 40 }));
  assert.match(await dialog.locator("#recovery-status").innerText(), /Directory unavailable/);
  await control(dialog, "Review task · Build").click();
  assert.doesNotMatch(await dialog.innerText(), /\/project\/sub/);
  assert.deepEqual(errors, []);
});

test("recovery.group waits for task membership before selecting a newly parked shell", async (t) => {
  const tasks = { revision: 1, names: {}, parked: [agent.pane_id],
    tabs: [{ id: secondPane, name: "Build", panes: [agent.pane_id, service.pane_id] }] };
  const { page, state, calls, dialog } = await recovery(t, true, tasks);
  let release;
  const pause = new Promise((resolve) => { release = resolve; });
  await page.route("**/api/v2/actions/terminal.tasks", async (route) => {
    if (state.workspace.panes.length) await pause;
    await route.continue();
  });
  await page.locator("#empty-recovery").click();
  await control(dialog, "Review task · Build").click();
  state.tasksError = true;
  await Promise.all([
    page.waitForRequest((request) => state.workspace.panes.length > 0 &&
      request.url().endsWith("/api/v2/actions/terminal.tasks")),
    control(dialog, "Open task shells").click(),
  ]);
  const assertParked = async () => {
    assert.equal(await page.locator("#pane-id").textContent(), "");
    assert(!calls.some(({ request }) => request.pane_id === spawnedPane &&
      ["terminal.snapshot", "terminal.updates", "terminal.resize", "terminal.input"].includes(request.action)));
  };
  try {
    await assertParked();
  } finally {
    release();
  }
  await dialog.getByText(/Shell opened/).waitFor();
  await assertParked();
  state.tasksError = false;
  await page.evaluate(() => refreshWorkspace(true));
  await page.locator("#empty-state").getByText("No visible terminals").waitFor();
  await assertParked();
});

test("recovery_group_confirmation ignores stale controls and reports only the replaced row", async (t) => {
  const selected = [agent.pane_id, service.pane_id];
  const tasks = { revision: 1, names: {}, parked: [],
    tabs: [{ id: secondPane, name: "Build", panes: selected }] };
  const { page, requests, calls, saved, dialog, review, errors } = await recovery(t, false, tasks);
  saved.entries[1] = { ...service, cwd: "/service", available: true };
  await page.locator("#empty-recovery").click();
  await control(dialog, "Review task · Build").click();
  const old = await control(dialog, "Open task shells").elementHandle();
  const cancel = await control(dialog, "Cancel").elementHandle();
  const writes = () => requests.filter(({ request_id }) => request_id);
  assert.equal(writes().length, 0);
  await cancel.click();
  await old.evaluate((node) => node.click());
  assert.equal(writes().length, 0);
  await control(review, "Resume session").click();
  const resume = await control(review, "Confirm").elementHandle();
  await control(review, "Open fresh shell").click();
  assert.equal(await control(review, "Confirm").count(), 1);
  await resume.evaluate((node) => node.click());
  await control(review, "Cancel").click();
  assert.equal(writes().length, 0);
  await control(dialog, "Review task · Build").click();
  await cancel.evaluate((node) => node.click());
  assert.equal(await control(dialog, "Open task shells").count(), 1);
  assert(!calls.some(({ request }) => ["terminal.input", "terminal.spawn", "setup.launch_runner"].includes(request.action)));
  saved.entries.pop(); // Another viewer consumed the service offer after review.
  await control(dialog, "Open task shells").evaluate((node) => { node.click(); node.click(); });
  await dialog.getByText(/Shell opened/).waitFor();
  assert.deepEqual(writes().map(({ request }) => request), [target("recovery.group", { selected, cols: 120, rows: 40 })]);
  assert.equal(await dialog.locator("#recovery-status").textContent(),
    "#" + agent.pane_id.slice(0, 8) + " · Shell opened\n#" + service.pane_id.slice(0, 8) + " · Already recovered");
  assert.deepEqual(errors, []);
});

test("recovery_group_confirmation expires when the workspace changes", async (t) => {
  const tasks = { revision: 1, names: {}, parked: [],
    tabs: [{ id: secondPane, name: "Build", panes: [agent.pane_id] }] };
  const { page, state, requests, dialog, errors } = await recovery(t, false, tasks);
  await page.locator("#empty-recovery").click();
  await control(dialog, "Review task · Build").click();
  const confirm = await control(dialog, "Open task shells").elementHandle();
  state.workspace = { ...state.workspace, id: spawnedPane, name: "Other" };
  await page.evaluate(() => refreshWorkspace(true));
  await dialog.waitFor({ state: "hidden" });
  await confirm.evaluate((node) => node.click());
  assert.deepEqual(requests.map(({ request }) => request), [target("recovery.list")]);
  assert.deepEqual(errors, []);
});
