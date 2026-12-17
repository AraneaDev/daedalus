const assert = require("node:assert/strict");
const test = require("node:test");
const { fixture, secondPane, spawnedPane, start, userWorkspace, poll } = require("./fixture.cjs");

async function open(t, saving = false) {
  const calls = [];
  const helper = { parent: fixture.pane, parent_name: "Lead", helper: spawnedPane, name: "Review", status: "attention", stop_with_parent: false };
  const state = { saving_available: saving, rules: [], helpers: [helper], reports: [] };
  const workspace = structuredClone(userWorkspace);
  workspace.panes[0].launch_preset = "codex";
  const result = await start(t, workspace, async (page, settings) => {
    settings.actions = ["automation.status", "automation.rule", "automation.lifetime"];
    if (saving) settings.actions.push("automation.saved");
    await page.route("**/api/v2/actions", (route) =>
      route.fulfill({ json: { version: 2, actions: settings.actions.map((id) => ({ id })) } }));
    await page.route("**/api/v2/actions/automation.*", async (route) => {
      const call = route.request().postDataJSON();
      calls.push(call);
      const data = call.request;
      if (data.action === "automation.rule") {
        state.rules = [data.rule];
        state.reports = [{ rule: data.rule.id, at_ms: 10, message: "Forwarded once" }];
      }
      if (data.action === "automation.lifetime") helper.stop_with_parent = data.stop_with_parent;
      await settings.automationPause;
      await route.fulfill({ json: { result: { type: "automation", value: state }, cursor: fixture.cursor } });
    });
  });
  const { page } = result;
  await page.click("#workspace-actions");
  await page.click("#open-automation");
  await page.getByText("No live rules.").waitFor();
  return { ...result, requests: calls, dialog: page.locator("#automation") };
}

test("automation status shows approved helper identities and outcomes on narrow screens", async (t) => {
  const { page, requests, dialog, errors } = await open(t);
  await page.setViewportSize({ width: 320, height: 720 });
  await dialog.getByText(/Lead → Review.*attention/).waitFor();
  assert.equal(requests[0].request_id, null);
  assert.deepEqual(requests[0].request, { action: "automation.status", workspace_id: fixture.workspace });
  assert(await dialog.evaluate((node) => node.scrollWidth <= node.clientWidth));
  assert.deepEqual(errors, []);
});

test("automation forwards from one exact runner to one agent and disables the same rule", async (t) => {
  const { page, requests, errors } = await open(t);
  await page.getByRole("button", { name: "Enable rule" }).click();
  await page.getByText(/Forwarded once/).waitFor();
  const rule = requests[1].request.rule;
  assert.deepEqual(rule, { id: rule.id, trigger: "runner_failed", source: secondPane, action: "forward_failure", target: fixture.pane, enabled: true });
  assert(requests[1].request_id && rule.id);
  await page.getByRole("button", { name: "Disable" }).click();
  await page.getByRole("button", { name: "Enable", exact: true }).waitFor();
  assert.deepEqual(requests[2].request, { action: "automation.rule", workspace_id: fixture.workspace, rule: { ...rule, enabled: false } });
  await page.selectOption("#automation-trigger", "done");
  await page.selectOption("#automation-source", fixture.pane);
  await page.getByRole("button", { name: "Enable rule" }).click();
  await poll(() => requests.length === 4);
  assert.equal(requests[3].request.rule.target, null);
  assert.equal(requests[3].request.rule.action, "record");
  assert.deepEqual(errors, []);
});

test("automation lifetime requires confirmation and only changes the selected approved helper", async (t) => {
  const { page, requests } = await open(t);
  const stop = page.getByRole("button", { name: "Stop with parent" });
  page.once("dialog", (dialog) => dialog.dismiss());
  await stop.click();
  assert.equal(requests.length, 1);
  page.once("dialog", (dialog) => dialog.accept());
  await stop.click();
  await page.getByRole("button", { name: "Keep running after parent exits" }).waitFor();
  assert.deepEqual(requests[1].request, { action: "automation.lifetime", workspace_id: fixture.workspace,
    helper: spawnedPane, stop_with_parent: true });
});

test("a changed daemon discards an in-flight automation reply without replaying the mutation", async (t) => {
  const { page, state, requests, dialog } = await open(t);
  let release;
  state.automationPause = new Promise((resolve) => { release = resolve; });
  // Network completion can precede JSON parsing. Watch just the rule response
  // and let its transport and dialog continuations finish before checking the UI.
  const reply = await page.evaluateHandle(() => {
    const marker = { handled: false, mutations: 0 };
    const fetch = window.fetch;
    window.fetch = async (...args) => {
      if (args[0] !== "/api/v2/actions/automation.rule") return fetch(...args);
      marker.mutations++;
      if (marker.mutations > 1) return fetch(...args);
      const response = await fetch(...args);
      const json = response.json.bind(response);
      response.json = async () => {
        const body = await json();
        requestAnimationFrame(() => { window.fetch = fetch; marker.handled = true; });
        return body;
      };
      return response;
    };
    return marker;
  });
  await page.getByRole("button", { name: "Enable rule" }).click();
  await poll(() => requests.length === 2);
  state.daemonCursor = { ...fixture.cursor, epoch: crypto.randomUUID() };
  await dialog.waitFor({ state: "hidden" });
  // The dialog becomes hidden before its queued close handler clears the old controls.
  await page.waitForFunction(() => !document.getElementById("automation-summary").hasChildNodes());
  release();
  await page.waitForFunction((marker) => marker.handled, reply);
  assert.equal(await reply.evaluate((marker) => marker.mutations), 1);
  assert.equal(await page.evaluate(() => daemonEpoch), state.daemonCursor.epoch);
  assert.deepEqual(requests.map(({ request }) => request.action), ["automation.status", "automation.rule"]);
  assert.equal(await page.locator("#automation-summary").innerText(), "");
});

test("saved automation previews automatic submission and persists disable", async (t) => {
  const { page, requests, errors } = await open(t, true);
  assert.equal(requests[0].request.action, "automation.saved");
  await page.locator("#automation-target").focus();
  await page.keyboard.press("Tab");
  assert(await page.locator("#automation-save").evaluate((node) =>
    node.matches(":focus-visible") && getComputedStyle(node.closest("label")).textDecorationLine === "underline"));
  await page.keyboard.press("Space");
  await page.getByText(/Automatically submit.*idle codex/).waitFor();
  page.once("dialog", (dialog) => dialog.dismiss());
  await page.getByRole("button", { name: "Enable rule" }).click();
  assert.equal(requests.length, 1);
  page.once("dialog", (dialog) => dialog.accept());
  await page.getByRole("button", { name: "Enable rule" }).click();
  await page.getByText(/Saved · .*Submit to idle codex/).waitFor();
  const rule = requests[1].request.rule;
  assert.equal(rule.action, "submit_failure");
  assert.deepEqual(rule.saved, { provider: "codex", condition: "idle_empty" });
  await page.getByRole("button", { name: "Disable" }).click();
  await page.getByRole("button", { name: "Enable", exact: true }).waitFor();
  assert.deepEqual(requests[3].request.rule, { ...rule, enabled: false });
  assert.deepEqual(errors, []);
});
