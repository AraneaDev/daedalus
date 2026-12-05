const assert = require("node:assert/strict");
const { join } = require("node:path");
const { test } = require("node:test");
const { captureScreenshot, screenshotPath } = require("../docs-screenshot.cjs");
const { afterBrowserReply, fixture, poll, secondPane, spawnedPane, start, userWorkspace } = require("./fixture.cjs");

test("a delayed rail failure inspection leaves a newer Agent Board in control", async (t) => {
  const [agent, runner] = userWorkspace.panes;
  const { page, calls } = await start(t, { ...userWorkspace, panes: [
    agent, { ...runner, last_exit_code: 4, has_failure_trace: true },
  ] });
  const rail = page.getByRole("navigation", { name: "Workspaces" });
  const inspect = rail.getByRole("button", { name: "Failed · Inspect runner failure in Fixture project" });
  await inspect.waitFor();
  await page.waitForFunction(() => !stateFlight);
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let pending = false;
  await page.route("**/api/v2/actions/workspace.state", async (route) => {
    pending = true;
    await held;
    await route.fulfill({ response: await route.fetch(), headers: { "x-fixture-held": "true" } });
  }, { times: 1 });
  await inspect.press("Enter");
  await poll(() => pending);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.waitFor();
  const reply = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
  release();
  await afterBrowserReply(page, await reply);
  const review = page.getByRole("dialog", { name: "Runner failure", exact: true });
  assert(!await review.isVisible());
  assert(!calls.some(({ request }) => request.action === "terminal.failure_trace"));

  await page.locator("#workspace-views").getByRole("button", { name: "Terminals", exact: true }).click();
  await inspect.press("Enter");
  await review.getByText("Expected marker was absent", { exact: false }).waitFor();
  const failure = calls.find(({ request }) => request.action === "terminal.failure_trace");
  assert.equal(failure.request.pane_id, secondPane);
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => document.activeElement?.dataset.rowAction === "failure");
});

test("Agent Board follows a rail failure inspection into another workspace's terminal", async (t) => {
  const nextId = "77777777-7777-4777-8777-777777777777";
  const runner = { ...userWorkspace.panes[1], workspace_id: nextId, last_exit_code: 4, has_failure_trace: true };
  const next = { ...userWorkspace, id: nextId, name: "Review checkout", panes: [runner] };
  const { page, calls } = await start(t, userWorkspace, (_, state) => { state.workspaces = [userWorkspace, next]; });
  await page.setViewportSize({ width: 1200, height: 800 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  await page.getByRole("button", { name: "Failed · Inspect runner failure in Review checkout" }).press("Enter");
  const review = page.getByRole("dialog", { name: "Runner failure", exact: true });
  await review.getByText("Expected marker was absent", { exact: false }).waitFor({ timeout: 1500 });
  assert(await page.getByRole("region", { name: "Agent Board", exact: true }).isHidden());
  assert.equal(await page.locator("#workspace-name").textContent(), next.name);
  assert(calls.some(({ request }) => request.action === "terminal.failure_trace" && request.pane_id === runner.id));
});

test("runner_failure_and_local_consent reruns only the recorded saved runner", async (t) => {
  const saved = { id: "release-gate", name: "Release gate check", role: "runner", argv: ["run-check", "--release"] };
  const sibling = { ...saved, id: "ad-hoc-copy", argv: ["run-check", "--fast"] };
  const { page, calls } = await start(t, { ...userWorkspace, setup: [sibling, saved] });
  let reviewed = saved;
  await page.route("**/api/v2/actions/terminal.failure_trace", async (route) => {
    const response = await route.fetch();
    const reply = await response.json();
    const trace = reply.result.value.FailureTrace;
    trace.command = "run-check --release";
    trace.output = "\nerror: expected marker absent\nAdditional recorded output";
    trace.git_diff_stat = "src/example.rs | 2 +-";
    if (reviewed) trace.runner_assignment = reviewed;
    await route.fulfill({ response, json: reply });
  });
  const review = async () => {
    await page.getByRole("button", { name: /Runner/ }).first().click();
    await page.getByRole("button", { name: "Terminal actions" }).click();
    await page.getByRole("button", { name: "Inspect runner failure" }).click();
    const dialog = page.getByRole("dialog", { name: "Runner failure", exact: true });
    await dialog.getByText("Additional recorded output", { exact: false }).waitFor();
    return dialog;
  };
  const first = await review();
  const rerun = first.getByRole("button", { name: "Rerun", exact: true });
  assert(await rerun.isVisible());
  assert.equal(await first.locator("#failure-first-output").textContent(), "error: expected marker absent");
  await rerun.click();
  await page.waitForFunction(() => !document.getElementById("failure-dialog").open);
  assert.deepEqual(calls.filter(({ request }) => request.action === "setup.launch_runner")
    .map(({ request }) => request.expected), [saved]);

  reviewed = null;
  const adhoc = await review();
  assert.equal(await adhoc.getByRole("button", { name: "Rerun", exact: true }).count(), 0);
});

test("runner_failure_and_local_consent reviews forwarding scope and rejects an offline recipient", async (t) => {
  const { page, calls, state } = await start(t);
  await page.getByRole("button", { name: "Runner", exact: true }).click();
  await page.getByRole("button", { name: "Terminal actions" }).click();
  await page.getByRole("button", { name: "Inspect runner failure" }).click();
  const dialog = page.getByRole("dialog", { name: "Runner failure", exact: true });
  const forward = dialog.getByRole("button", { name: "Forward failure", exact: true });
  await dialog.getByText("Expected marker was absent", { exact: false }).first().waitFor();
  assert(await dialog.locator("#failure-forward-scope").isVisible());
  assert.match(await dialog.locator("#failure-forward-scope").textContent(), /output.*Git/i);
  assert.equal(await dialog.getByLabel("Send to agent").inputValue(), fixture.pane);
  const [agent, runner] = state.workspace.panes;
  await page.route("**/api/v2/actions/workspace.state", async (route) => {
    state.workspace = { ...state.workspace, panes: [{ ...agent, status: { Exited: { exit_code: 0 } } }, runner] };
    await route.continue();
  }, { times: 1 });
  await forward.click();
  assert(await dialog.isVisible());
  await dialog.getByText(/available Agent terminal|Start an Agent to forward/).first().waitFor();
  assert(!calls.some(({ request }) => request.action === "terminal.forward_failure"));
});

test("runner_failure_and_local_consent names one approval when requester details are unavailable", { timeout: 10000 }, async (t) => {
  const id = "77777777-7777-4777-8777-777777777777";
  const request = { approval_id: id, requester: "daemon_rpc",
    expires_in_ms: 10000, request: { action: "clipboard.read_text" } };
  const decisions = [];
  let pending = true;
  let complete;
  const completed = new Promise((resolve) => { complete = resolve; });
  const { page } = await start(t, userWorkspace, async (page) => {
    await page.addInitScript(() => Object.defineProperty(navigator, "clipboard",
      { value: { readText: async () => "fixture clipboard text" } }));
    await page.route("**/api/v2/client/register", (route) => route.fulfill({ json: { credential: "local-fixture" } }));
    await page.route("**/api/v2/client/command", (route) => {
      const body = route.request().postDataJSON();
      if (body.command === "poll") return route.fulfill({ json: { type: "prompt", value: pending ? request : null } });
      if (body.command === "begin") pending = false;
      decisions.push(body);
      if (body.command === "finish") complete();
      return route.fulfill({ json: { type: "ok" } });
    });
  });
  const dialog = page.getByRole("dialog", { name: "Read clipboard text", exact: true });
  await dialog.waitFor();
  assert.match(await dialog.locator("#client-local-requester").textContent(), /requester details unavailable/i);
  const approve = dialog.getByRole("button", { name: "Share clipboard once", exact: true });
  assert(await approve.isVisible());
  await approve.click();
  await dialog.waitFor({ state: "hidden" });
  await completed;
  assert.deepEqual(decisions.map(({ command, approval_id }) => [command, approval_id]),
    [["begin", id], ["finish", id]]);
  assert.deepEqual(decisions[1].outcome, { state: "completed", result: { type: "clipboard_text", text: "fixture clipboard text" } });
});

test("runner traces are forwarded to the chosen agent and diagnostics show authenticated origin", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (page) => page.emulateMedia({ colorScheme: "dark" }));
  await page.setViewportSize({ width: 1100, height: 640 });
  await page.getByRole("button", { name: "Runner" }).click();
  await page.getByRole("button", { name: "Terminal actions" }).click();
  await page.getByRole("button", { name: "Inspect runner failure" }).press("Enter");
  const failure = page.getByRole("dialog", { name: "Runner failure" });
  await failure.getByText("Expected marker was absent", { exact: false }).waitFor();
  const dismiss = failure.locator("form").getByRole("button", { name: "Close", exact: true });
  assert.equal(await dismiss.count(), 1);
  const forward = failure.getByRole("button", { name: "Forward failure" });
  const closeBounds = await dismiss.boundingBox();
  assert.equal(closeBounds.width, 29);
  assert.equal(closeBounds.height, 29);
  assert.equal((await forward.boundingBox()).height, 29);
  const screenshot = screenshotPath("browser-runner-failure-controls.png");
  if (screenshot) await captureScreenshot(page, failure, { path: screenshot });
  assert.equal(await failure.getByRole("heading", { name: "Runner failure", exact: true }).getAttribute("data-icon"), "warning");
  assert.equal(await dismiss.getAttribute("data-icon"), "close");
  assert.equal(await failure.getByRole("button", { name: "Forward failure" }).getAttribute("data-icon"), "forward");
  assert(await dismiss.evaluate((node) => node === document.activeElement));
  assert(await failure.evaluate((node) => {
    const metadata = node.querySelector("#failure-metadata");
    const value = metadata.querySelector("dd");
    const body = node.querySelector(".tool-output-content");
    const output = node.querySelector("#failure-output");
    return getComputedStyle(value).fontFamily === getComputedStyle(node).fontFamily &&
      [...metadata.children].every((row) => getComputedStyle(row).borderBottomWidth === "0px") &&
      getComputedStyle(output).lineHeight === "22px" &&
      getComputedStyle(output).textAlign === "left" &&
      output.getBoundingClientRect().right === body.getBoundingClientRect().right;
  }));
  await page.setViewportSize({ width: 320, height: 400 });
  assert.equal((await dismiss.boundingBox()).height, 44);
  assert.equal((await forward.boundingBox()).height, 44);
  assert(await failure.evaluate((node) => {
    const body = node.querySelector(".tool-output-content");
    const action = node.querySelector("#forward-failure");
    return node.scrollWidth <= node.clientWidth && getComputedStyle(body).overflowY === "auto" &&
      action.getBoundingClientRect().bottom <= node.getBoundingClientRect().bottom;
  }));
  await page.setViewportSize({ width: 320, height: 190 });
  assert(await failure.evaluate((node) =>
    getComputedStyle(node).overflowY === "auto" &&
    node.querySelector("#failure-output").getBoundingClientRect().height > 22));
  await dismiss.scrollIntoViewIfNeeded();
  const shortClose = await dismiss.boundingBox();
  assert(shortClose.y >= 0 && shortClose.y + shortClose.height <= 190);
  await page.setViewportSize({ width: 320, height: 400 });
  await failure.getByRole("button", { name: "Forward failure" }).click();
  await page.waitForFunction((pane) => document.getElementById("pane-id").textContent === pane, fixture.pane);
  const data = calls.find(({ request }) => request.action === "terminal.forward_failure").request;
  assert.equal(data.runner_pane_id, secondPane);
  assert.equal(data.agent_pane_id, fixture.pane);
  await page.getByRole("button", { name: "Workspace actions" }).click();
  await page.getByRole("button", { name: "Diagnostics" }).click();
  const diagnostics = page.getByRole("region", { name: "Diagnostics and activity" });
  await diagnostics.getByText("Session origin · Human (authenticated)").waitFor();
  await diagnostics.getByText("Workbench revision · 12").waitFor();
});

test("Runner failure opens at the top in a short browser window", async (t) => {
  const { page } = await start(t);
  await page.setViewportSize({ width: 320, height: 190 });
  await page.getByRole("button", { name: "Runner", exact: true }).click();
  await page.getByRole("button", { name: "Terminal actions" }).click();
  await page.getByRole("button", { name: "Inspect runner failure" }).click();
  const dialog = page.getByRole("dialog", { name: "Runner failure" });
  await dialog.getByText("Expected marker was absent").waitFor();
  const heading = dialog.getByRole("heading", { name: "Runner failure", exact: true });
  assert(await heading.evaluate((node) => node === document.activeElement && node.closest("dialog").scrollTop === 0));
  await page.keyboard.press("ArrowDown");
  assert.equal(await dialog.evaluate((node) => node.scrollTop), 22);
  await page.keyboard.press("End");
  assert(await dialog.evaluate((node) => node.scrollHeight - node.clientHeight - node.scrollTop < 1));
  assert(await heading.evaluate((node) => node === document.activeElement));
  await page.keyboard.press("Home");
  assert.equal(await dialog.evaluate((node) => node.scrollTop), 0);
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
});

test("Runner failure keeps the trace open and requires a new choice after an Agent exits", async (t) => {
  const { page, calls, state } = await start(t);
  await page.getByRole("button", { name: "Runner" }).click();
  await page.getByRole("button", { name: "Terminal actions" }).click();
  await page.getByRole("button", { name: "Inspect runner failure" }).click();
  const dialog = page.getByRole("dialog", { name: "Runner failure" });
  const forward = dialog.getByRole("button", { name: "Forward failure" });
  const agents = dialog.getByLabel("Send to agent");
  await dialog.getByText("Expected marker was absent", { exact: false }).waitFor();
  assert.equal(await agents.inputValue(), fixture.pane);
  assert(await forward.isEnabled());
  const [agent, runner] = state.workspace.panes;
  state.workspace = { ...state.workspace, panes: [{ ...agent, status: { Exited: { exit_code: 0 } } }, runner] };
  await page.evaluate(() => refreshWorkspace(true));
  assert(await forward.isDisabled());
  await dialog.locator("form").getByText("Start an Agent to forward this failure.").waitFor();
  assert(!calls.some(({ request }) => request.action === "terminal.forward_failure"));

  state.workspace = { ...state.workspace, panes: [...state.workspace.panes, { ...agent, id: spawnedPane }] };
  await page.evaluate(() => refreshWorkspace(true));
  assert(await forward.isDisabled());
  assert.equal(await agents.inputValue(), "");
  await dialog.getByText(/Agent 1 · unavailable/).waitFor({ state: "attached" });
  await agents.selectOption(spawnedPane);
  assert(await forward.isEnabled());
  assert(!calls.some(({ request }) => request.action === "terminal.forward_failure"));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.setViewportSize({ width: 1100, height: 640 });
    await agents.press("Tab");
    await forward.focus();
    await page.screenshot({ path: join(capture, "browser-runner-recipient.png") });
  }
  await forward.click();
  await dialog.waitFor({ state: "hidden" });
  assert.deepEqual(calls.filter(({ request }) => request.action === "terminal.forward_failure")
    .map(({ request }) => [request.runner_pane_id, request.agent_pane_id]), [[secondPane, spawnedPane]]);
});

test("Runner failure keeps its trace and actions visible when the chosen Agent exits on a short screen", async (t) => {
  const { page, calls, state } = await start(t, userWorkspace, undefined, { hasTouch: true });
  await page.setViewportSize({ width: 320, height: 262 });
  await page.getByRole("button", { name: "Runner" }).click();
  await page.getByRole("button", { name: "Terminal actions" }).click();
  await page.getByRole("button", { name: "Inspect runner failure" }).click();
  const dialog = page.getByRole("dialog", { name: "Runner failure" });
  const forward = dialog.getByRole("button", { name: "Forward failure" });
  await dialog.getByText("Expected marker was absent", { exact: false }).waitFor();
  assert(await forward.isEnabled());
  const [agent, runner] = state.workspace.panes;
  await page.route("**/api/v2/actions/workspace.state", async (route) => {
    if (await dialog.evaluate((node) => node.dataset.busy === "true")) {
      state.workspace = { ...state.workspace, panes: [{ ...agent, status: { Exited: { exit_code: 0 } } }, runner] };
    }
    await route.fallback();
  });
  await forward.tap();
  await dialog.locator("form").getByText("Select an available Agent terminal.").waitFor();
  await dialog.getByText("Start an Agent to forward this failure.").waitFor();
  assert(await forward.isDisabled());
  assert(!calls.some(({ request }) => request.action === "terminal.forward_failure"));
  const visibleTrace = await dialog.locator(".tool-output-content").evaluate((body) => {
    const output = body.querySelector("#failure-output");
    const lineHeight = parseFloat(getComputedStyle(output).lineHeight);
    body.scrollTop += output.getBoundingClientRect().top - body.getBoundingClientRect().top;
    const trace = output.getBoundingClientRect();
    const scrollport = body.getBoundingClientRect();
    return Math.min(trace.bottom, scrollport.bottom) - Math.max(trace.top, scrollport.top) >= lineHeight;
  });
  assert(visibleTrace, "at least one full line of the failure trace should remain visible");
  assert.equal(await dialog.getByLabel("Send to agent").isVisible(), false);
  state.workspace = { ...state.workspace, panes: [agent, runner] };
  await page.evaluate(() => refreshWorkspace(true));
  const recipient = dialog.getByLabel("Send to agent");
  await recipient.waitFor();
  assert(await recipient.isEnabled());
  await dialog.getByRole("button", { name: "Close", exact: true }).tap();
  await dialog.waitFor({ state: "hidden" });
});

test("an ambiguous write reconciles workspace state and reuses its mutation ID", async (t) => {
  const { page, calls, state } = await start(t);
  await page.getByTestId("terminal-output").getByText("Initial text", { exact: false }).waitFor();
  state.failResponse = true;
  const input = page.getByRole("textbox", { name: "Interactive terminal" });
  await input.press("a");
  await poll(() => calls.filter(({ request }) => request.action === "terminal.input").length === 2);
  const before = calls.findIndex(({ request }) => request.action === "terminal.input");
  const after = calls.findLastIndex(({ request }) => request.action === "terminal.input");
  assert.deepEqual(calls[before], calls[after]);
  assert(calls.slice(before + 1, after).some(({ request }) => request.action === "workspace.state"));
});

test("a background workspace poll updates terminal tabs from a single workspace snapshot", async (t) => {
  const { page, calls, state } = await start(t);
  await page.getByTestId("terminal-output").getByText("Initial text").waitFor();
  const workspaceReads = () => calls.map(({ request }) => request.action)
    .filter((action) => action === "workspace.list" || action === "workspace.state");
  const before = workspaceReads().length;
  state.workspace = { ...userWorkspace, panes: [...userWorkspace.panes, {
    ...userWorkspace.panes[0], id: spawnedPane, role: "service",
  }] };
  await page.getByTestId("terminal-" + spawnedPane).waitFor();
  assert.deepEqual(workspaceReads().slice(before), ["workspace.list"]);

  await page.getByTestId("refresh-workspace").dispatchEvent("click");
  await poll(() => workspaceReads().slice(before + 1).includes("workspace.state"));
});

test("the first workspace poll on a new daemon reads state after a terminal update", async (t) => {
  const { page, calls, state } = await start(t, userWorkspace, (page) => page.addInitScript(() => {
    const setInterval = window.setInterval.bind(window);
    window.setInterval = (callback, delay, ...args) => {
      if (delay === 1250) {
        window.pollWorkspace = callback;
        return 0;
      }
      return setInterval(callback, delay, ...args);
    };
  }));
  await page.getByTestId("terminal-output").getByText("Initial text").waitFor();
  const epoch = "77777777-7777-4777-8777-777777777777";
  state.daemonCursor = { ...fixture.cursor, epoch };
  await page.waitForFunction((epoch) => daemonEpoch === epoch, epoch);
  state.workspace = { ...userWorkspace, panes: [...userWorkspace.panes, {
    ...userWorkspace.panes[0], id: spawnedPane, role: "service",
  }] };
  const before = calls.length;
  await page.evaluate(() => window.pollWorkspace());
  await page.getByTestId("terminal-" + spawnedPane).waitFor();
  assert.deepEqual(calls.slice(before).map(({ request }) => request.action)
    .filter((action) => action === "workspace.list" || action === "workspace.state"),
  ["workspace.list", "workspace.state"]);
});

test("an older workspace poll cannot undo a successful write recovery or its subsequent terminal choice", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const { page, calls, state } = await start(t);
  await page.getByTestId("terminal-output").getByText("Initial text").waitFor();
  let pending = false;
  await page.route("**/api/v2/actions/workspace.state", async (route) => {
    const response = await route.fetch();
    pending = true;
    await held;
    await route.fulfill({ response, headers: { ...response.headers(), "x-fixture-held": "true" } });
  }, { times: 1 });
  const older = page.evaluate(() => refreshWorkspace(true));
  await poll(() => pending);
  state.workspace = { ...userWorkspace, panes: [...userWorkspace.panes, {
    ...userWorkspace.panes[0], id: spawnedPane, role: "service",
  }] };
  state.failResponse = true;
  await page.getByRole("textbox", { name: "Interactive terminal" }).press("a");
  const choices = page.getByTestId("terminal-" + spawnedPane);
  await choices.click();
  await poll(() => calls.filter(({ request }) => request.action === "terminal.input").length === 2);
  const delayed = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
  release();
  await afterBrowserReply(page, await delayed);
  await older;
  assert.equal(await choices.count(), 1);
  assert.equal(await choices.getAttribute("aria-current"), "true");
});

test("an older workspace list cannot undo the recovery sidebar while the newer state read is pending", async (t) => {
  let releaseList;
  let releaseState;
  const holdList = new Promise((resolve) => { releaseList = resolve; });
  const holdState = new Promise((resolve) => { releaseState = resolve; });
  t.after(releaseList);
  t.after(releaseState);
  const { page, calls, state } = await start(t);
  await page.getByTestId("terminal-output").getByText("Initial text").waitFor();
  let oldListPending = false;
  let recoveryStatePending = false;
  state.beforeWorkspaceList = async (response) => {
    state.beforeWorkspaceList = null;
    oldListPending = true;
    await holdList;
    response.setHeader("x-fixture-held", "list");
  };
  const older = page.evaluate(() => refreshWorkspace(true));
  await poll(() => oldListPending);
  const other = { ...userWorkspace, id: "77777777-7777-4777-8777-777777777777", name: "Discovered during recovery", panes: [] };
  state.workspaces = [userWorkspace, other];
  state.beforeWorkspaceState = async (response) => {
    state.beforeWorkspaceState = null;
    recoveryStatePending = true;
    await holdState;
    response.setHeader("x-fixture-held", "state");
  };
  state.failResponse = true;
  await page.getByRole("textbox", { name: "Interactive terminal" }).press("a");
  const discovered = page.getByTestId("workspace-" + other.id);
  await discovered.waitFor();
  await poll(() => recoveryStatePending);
  const delayed = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "list");
  releaseList();
  await afterBrowserReply(page, await delayed);
  await older;
  const visibleDuringRecovery = await discovered.count();
  const stateReply = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "state");
  releaseState();
  await afterBrowserReply(page, await stateReply);
  assert.equal(visibleDuringRecovery, 1);
  await poll(() => calls.filter(({ request }) => request.action === "terminal.input").length === 2);
  assert.equal(await discovered.count(), 1);
});

test("write recovery does not replay when its workspace state read fails", async (t) => {
  const { page, calls } = await start(t);
  await page.getByTestId("terminal-output").getByText("Initial text").waitFor();
  let recovering = false;
  let rejected = false;
  let writes = 0;
  await page.route("**/api/v2/actions/terminal.input", (route) => {
    writes++;
    recovering = true;
    return route.fulfill({ status: 502, json: { error: { code: "io_error", message: "Write confirmation lost." } } });
  });
  await page.route("**/api/v2/actions/workspace.state", (route) => {
    if (!recovering || rejected) return route.continue();
    rejected = true;
    return route.fulfill({ status: 500, json: { error: { code: "io_error", message: "Workspace read failed." } } });
  });
  try {
    await page.getByRole("textbox", { name: "Interactive terminal" }).press("a");
    await page.getByTestId("workbench-status").getByText("Write confirmation lost.").waitFor();
    assert(rejected);
    assert.equal(writes, 1);
    assert.equal(calls.filter(({ request }) => request.action === "terminal.input").length, 0);
  } finally { await page.unrouteAll({ behavior: "wait" }); }
});
