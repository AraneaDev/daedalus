const assert = require("node:assert/strict");
const { join } = require("node:path");
const { test } = require("node:test");
const { afterBrowserReply, fixture, fixtureAgentOutput, poll, recordFixtureActivity, secondPane, spawnedPane, start, userWorkspace } = require("./fixture.cjs");
const { suppressBackgroundWorkspacePoll } = require("./interactions.cjs");

test("repository creation uses its reviewed payload and status actions keep journal cursors", async (t) => {
  const { page, calls, state } = await start(t, null);
  await page.getByRole("heading", { name: "No workspaces open", exact: true }).waitFor();
  await page.getByRole("button", { name: "Sharing", exact: true }).click();
  const sharing = page.getByRole("dialog", { name: "Workspace settings" });
  await sharing.getByLabel("Directory on daemon host").fill("/fixture/new");
  await sharing.getByRole("radio", { name: "Repository configuration" }).check();
  await sharing.getByLabel("Link to repository for updates").check();
  await sharing.getByRole("button", { name: "Preview import" }).click();
  await sharing.getByRole("region", { name: "Proposed setup" }).getByText("Focused agent", { exact: true }).waitFor();
  await sharing.getByRole("button", { name: "Create reviewed workspace" }).click();
  await sharing.getByText("Workspace created from the reviewed settings.").waitFor();
  assert.deepEqual(state.appliedCreation, { root_dir: "/fixture/new", linked: true, incoming: { ...state.settings.document, name: "Shared checkout" } });
  await sharing.getByRole("button", { name: "Back", exact: true }).click();
  await sharing.getByRole("button", { name: "Import / export", exact: true }).waitFor();
  await sharing.getByRole("button", { name: "Close", exact: true }).click();
  state.workspace = { ...state.workspace, panes: userWorkspace.panes };
  await page.getByRole("button", { name: "Refresh", exact: true }).click();
  await page.getByRole("button", { name: "Workspace actions" }).click();
  await page.getByRole("button", { name: "Manage status" }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const status = settings.getByRole("region", { name: "Publish workspace status", exact: true });
  await status.getByLabel("Source", { exact: true }).fill("ci");
  await status.getByLabel("Level").selectOption("ok");
  await status.getByLabel("Label", { exact: true }).fill("Verified");
  await status.getByLabel("Detail").fill("Checks passed");
  await status.getByLabel("Agent terminal").selectOption(fixture.pane);
  await status.getByRole("button", { name: "Publish status" }).click();
  await settings.getByText("Status published.", { exact: true }).waitFor();
  await status.getByRole("combobox", { name: "Agent state", exact: true }).selectOption("thinking");
  await status.getByRole("button", { name: "Set agent state" }).click();
  await settings.getByText("Agent state updated.", { exact: true }).waitFor();
  await status.getByRole("button", { name: "Clear Verified · ci" }).press("Enter");
  await settings.getByText("Status cleared.", { exact: true }).waitFor();
  assert(await status.getByLabel("Source", { exact: true })
    .evaluate((node) => node === document.activeElement));
  await settings.getByRole("button", { name: "Close", exact: true }).click();
  await page.getByRole("button", { name: "Activity", exact: true }).click();
  const activity = page.getByRole("dialog", { name: "Workspace activity" });
  await activity.getByText(/External status cleared/).waitFor();
  recordFixtureActivity(state, fixture.workspace, fixtureAgentOutput());
  await activity.getByRole("button", { name: "Check for new activity" }).click();
  await activity.getByRole("button", { name: "View recorded output", exact: true }).waitFor();
  await poll(() => calls.filter(({ request }) => request.action === "workspace.activity").length === 3);
  const history = calls.filter(({ request }) => request.action === "workspace.activity");
  assert.deepEqual(history[2].request.after, { epoch: fixture.workspace, seq: 3 });
  const writes = calls.filter(({ request }) => request.action.startsWith("status.")).map(({ request }) => request);
  assert.deepEqual(writes.map(({ action }) => action), ["status.publish", "status.set_agent", "status.clear"]);
  assert.equal(writes[0].detail, "Checks passed");
  assert.equal(writes[1].pane_id, fixture.pane);
  assert.equal(writes[2].source, "ci");
});

test("a delayed Agent preflight cannot publish into a reopened status form", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let delayed = false;
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, calls } = await start(t, workspace, suppressBackgroundWorkspacePoll);
  const open = async () => {
    await page.getByRole("button", { name: "Workspace actions" }).click();
    await page.getByRole("button", { name: "Manage status" }).click();
  };
  await open();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const feedback = settings.locator("#diagnostics-footer").getByRole("status");
  assert.equal(await feedback.count(), 1);
  await page.setViewportSize({ width: 320, height: 360 });
  const status = settings.getByRole("region", { name: "Publish workspace status", exact: true });
  const picker = status.getByLabel("Agent terminal");
  const submit = status.getByRole("button", { name: "Set agent state" });
  await picker.selectOption(secondPane);
  await page.waitForFunction(() => !stateFlight);
  await page.route("**/api/v2/actions/workspace.state", async (route) => {
    const response = await route.fetch();
    if (!delayed) {
      delayed = true;
      await held;
      await route.fulfill({ response, headers: { "x-fixture-held": "true" } });
    } else await route.fulfill({ response });
  });
  await submit.click();
  await poll(() => delayed);
  await settings.getByText("Updating workspace status…", { exact: true }).waitFor();
  await settings.evaluate((dialog) => {
    dialog.scrollTop = 0;
    dialog.querySelector("#settings-content").scrollTop = 0;
  });
  assert(await feedback.evaluate((node) => {
    const bounds = node.getBoundingClientRect();
    return bounds.top >= 0 && bounds.bottom <= innerHeight;
  }));
  assert(await settings.evaluate((dialog) =>
    dialog.getBoundingClientRect().bottom -
    dialog.querySelector("#diagnostics-footer").getBoundingClientRect().bottom <= 2));
  assert(await picker.evaluate((node) => node === document.activeElement));
  await settings.getByRole("button", { name: "Back", exact: true }).click();
  await settings.getByRole("button", { name: "Workspace status", exact: true }).click();
  await picker.selectOption(fixture.pane);
  assert(await submit.isDisabled());
  assert.equal(await feedback.textContent(), "Waiting for the previous status update…");
  const late = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
  release();
  await afterBrowserReply(page, await late);
  await page.waitForFunction(() => !document.querySelector("#submit-agent-state").disabled);
  assert.equal(await feedback.textContent(), "");
  assert.equal(await picker.inputValue(), fixture.pane);
  assert(!calls.some(({ request }) => request.action === "status.set_agent"));
  await submit.click();
  await settings.getByText("Agent state updated.", { exact: true }).waitFor();
  assert.deepEqual(calls.filter(({ request }) => request.action === "status.set_agent")
    .map(({ request }) => request.pane_id), [fixture.pane]);
});

for (const heldAction of ["workspace.state", "status.publish"]) {
  test(`status feedback rejects a delayed ${heldAction} from the previous daemon`, async (t) => {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    const { page, state, calls } = await start(t, userWorkspace, suppressBackgroundWorkspacePoll);
    await page.getByRole("button", { name: "Workspace actions" }).click();
    await page.getByRole("button", { name: "Manage status" }).click();
    const settings = page.getByRole("dialog", { name: "Workspace settings" });
    const status = settings.getByRole("region", { name: "Publish workspace status", exact: true });
    await status.getByLabel("Agent terminal").selectOption(fixture.pane);
    await status.getByLabel("Source", { exact: true }).fill("ci");
    await status.getByLabel("Label", { exact: true }).fill("Verified");
    await page.waitForFunction(() => !stateFlight);
    let awaiting = false;
    await page.route(`**/api/v2/actions/${heldAction}`, async (route) => {
      const response = await route.fetch();
      awaiting = true;
      await held;
      await route.fulfill({ response, headers: { ...response.headers(), "x-fixture-held": "true" } });
    }, { times: 1 });
    await settings.getByRole("button", {
      name: heldAction === "workspace.state" ? "Set agent state" : "Publish status",
    }).click();
    await poll(() => awaiting);
    const nextEpoch = "77777777-7777-4777-8777-777777777777";
    state.daemonCursor = { ...fixture.cursor, epoch: nextEpoch };
    await page.evaluate(() => Promise.all([refreshWorkspace(true), refreshEvents()]));
    await page.waitForFunction((epoch) => daemonEpoch === epoch && eventCursor?.epoch === epoch, nextEpoch);
    const late = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
    release();
    await afterBrowserReply(page, await late);
    const feedback = settings.locator("#status-editor-feedback");
    await page.waitForFunction(() => !document.querySelector("#submit-external-status").disabled);
    assert.match(await feedback.textContent(), /Check the current status before retrying/);
    assert.equal(await feedback.getAttribute("data-error"), "true");
    assert(!calls.some(({ request }) => request.action === "status.set_agent"));
    assert(await page.evaluate((epoch) => daemonEpoch === epoch, nextEpoch));
  });
}

test("Workspace status keeps the external status draft on Back and resets in a fresh dialog", async (t) => {
  const { page, calls } = await start(t);
  const open = async () => {
    await page.getByRole("button", { name: "Workspace actions" }).click();
    await page.getByRole("button", { name: "Manage status" }).click();
  };
  await open();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const form = settings.getByRole("form", { name: "External status", exact: true });
  const source = form.getByLabel("Source", { exact: true });
  const label = form.getByLabel("Label", { exact: true });
  const detail = form.getByLabel("Detail", { exact: true });
  const level = form.getByLabel("Level", { exact: true });
  const publish = form.getByRole("button", { name: "Publish status", exact: true });
  assert.equal(await source.inputValue(), "desktop.manual");

  await source.fill("   ");
  await label.fill("Valid label");
  await publish.click();
  assert(await source.evaluate((control) => !control.validity.valid && document.activeElement === control));
  await source.fill("ci.manual");
  await label.fill("   ");
  await publish.click();
  assert(await label.evaluate((control) => !control.validity.valid && document.activeElement === control));
  assert(!calls.some(({ request }) => request.action === "status.publish"));

  await label.fill("Release candidate");
  await detail.fill("Review the package");
  await level.selectOption("warn");
  await settings.getByRole("button", { name: "Back", exact: true }).click();
  await settings.getByRole("button", { name: "Workspace status", exact: true }).click();
  assert.equal(await source.inputValue(), "ci.manual");
  assert.equal(await label.inputValue(), "Release candidate");
  assert.equal(await detail.inputValue(), "Review the package");
  assert.equal(await level.inputValue(), "warn");
  assert(!calls.some(({ request }) => request.action === "status.publish"));

  await publish.click();
  await settings.getByText("Status published.", { exact: true }).waitFor();
  const writes = calls.filter(({ request }) => request.action === "status.publish");
  assert.deepEqual(writes.map(({ request }) => [request.source, request.label, request.detail, request.level]),
    [["ci.manual", "Release candidate", "Review the package", "warn"]]);

  await settings.getByRole("button", { name: "Close", exact: true }).click();
  await open();
  assert.equal(await source.inputValue(), "desktop.manual");
  assert.equal(await label.inputValue(), "");
  assert.equal(await detail.inputValue(), "");
  assert.equal(await level.inputValue(), "info");
});

test("Workspace status starts with the current Agent and keeps a state draft across refreshes", async (t) => {
  const [agent, runner] = userWorkspace.panes;
  const primary = { ...agent, session_name: "Primary Agent", agent_state: "thinking" };
  const review = { ...agent, id: spawnedPane, session_name: "Review Agent", agent_state: "waiting_for_approval" };
  const workspace = { ...userWorkspace, panes: [primary, review, runner] };
  const { page, state, calls } = await start(t, workspace);
  await page.setViewportSize({ width: 1100, height: 800 });
  const tabs = page.getByRole("navigation", { name: "Terminals" });
  await tabs.getByRole("button", { name: "Primary Agent", exact: true }).click();
  await tabs.getByRole("button", { name: "Runner", exact: true }).click();
  await page.getByRole("button", { name: "Workspace actions" }).click();
  await page.getByRole("button", { name: "Manage status" }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const status = settings.getByRole("region", { name: "Publish workspace status", exact: true });
  const picker = status.getByRole("combobox", { name: "Agent terminal", exact: true });
  const draft = status.getByRole("combobox", { name: "Agent state", exact: true });
  const valueLeft = async (control) => (await control.boundingBox()).x;
  const sourceColumn = await valueLeft(status.getByLabel("Source", { exact: true }));
  for (const control of [
    status.getByLabel("Label", { exact: true }),
    status.getByLabel("Detail", { exact: true }),
    status.getByLabel("Level", { exact: true }),
    status.locator("#status-agent-display"),
    draft,
  ]) {
    assert.equal(await valueLeft(control), sourceColumn);
  }
  assert.equal(await picker.inputValue(), primary.id);
  assert.equal(await draft.inputValue(), "thinking");
  await picker.selectOption(review.id);
  assert.equal(await draft.inputValue(), "waiting_for_approval");
  const submit = status.getByRole("button", { name: "Set agent state", exact: true });
  for (const width of [744, 390, 320]) {
    await page.setViewportSize({ width, height: 720 });
    assert((await draft.boundingBox()).y < (await submit.boundingBox()).y);
    assert(await draft.evaluate((node) => {
      const style = getComputedStyle(node);
      const canvas = document.createElement("canvas").getContext("2d");
      canvas.font = style.fontSize + " " + style.fontFamily;
      const available = node.clientWidth - parseFloat(style.paddingInlineStart) - parseFloat(style.paddingInlineEnd);
      return canvas.measureText(node.selectedOptions[0].textContent).width <= available;
    }), `Agent state fits at ${width}px`);
  }
  await page.setViewportSize({ width: 1100, height: 800 });
  await draft.selectOption("error");

  state.workspace = { ...workspace, panes: [primary, { ...review, agent_state: "idle" }, runner] };
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await picker.inputValue(), review.id);
  assert.equal(await draft.inputValue(), "error");
  await settings.getByRole("button", { name: "Back", exact: true }).click();
  await settings.getByRole("button", { name: "Workspace status", exact: true }).click();
  assert.equal(await picker.inputValue(), review.id);
  assert.equal(await draft.inputValue(), "error");
  assert(!calls.some(({ request }) => request.action === "status.set_agent"));
  await status.getByRole("button", { name: "Set agent state", exact: true }).click();
  await settings.getByText("Agent state updated.", { exact: true }).waitFor();
  const writes = calls.filter(({ request }) => request.action === "status.set_agent");
  assert.deepEqual(writes.map(({ request }) => [request.pane_id, request.state]), [[review.id, "error"]]);
});

test("Workspace status cannot retarget an open Settings dialog to a replacement workspace", async (t) => {
  const { page, state, calls } = await start(t);
  await page.getByRole("button", { name: "Workspace actions" }).click();
  await page.getByRole("button", { name: "Manage status" }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const replacement = "88888888-8888-4888-8888-888888888888";
  state.workspace = { ...userWorkspace, id: replacement,
    panes: userWorkspace.panes.map((pane) => ({ ...pane, workspace_id: replacement })) };
  await page.evaluate(() => refreshWorkspace(true));
  await page.waitForFunction((id) => activeWorkspace?.id === id, replacement);
  await settings.getByRole("button", { name: "Back", exact: true }).click();
  await settings.getByRole("button", { name: "Workspace status", exact: true }).click();
  for (const name of ["Publish status", "Clear source", "Set agent state"]) {
    assert(await settings.getByRole("button", { name, exact: true }).isDisabled());
  }
  await settings.getByText("Workspace changed. Reopen Settings to edit status.", { exact: true }).waitFor();
  assert(!calls.some(({ request }) => request.action.startsWith("status.")));
  await settings.getByRole("button", { name: "Close", exact: true }).click();
  await page.getByRole("button", { name: "Workspace actions" }).click();
  await page.getByRole("button", { name: "Manage status" }).click();
  assert(await settings.getByRole("button", { name: "Publish status", exact: true }).isEnabled());
  assert(await settings.getByRole("button", { name: "Set agent state", exact: true }).isEnabled());
});

test("Workspace status keeps the Agent picker usable when the roster changes on a phone", async (t) => {
  const [agent, runner] = userWorkspace.panes;
  const name = "ReleaseVerificationAgentWithAnUnbrokenNameThatMustRemainReadableOnPhones";
  const { page, state } = await start(t, { ...userWorkspace, panes: [runner] });
  await page.setViewportSize({ width: 320, height: 480 });
  await page.getByRole("button", { name: "Workspace actions" }).click();
  await page.getByRole("button", { name: "Manage status" }).click();
  const status = page.getByRole("region", { name: "Publish workspace status", exact: true });
  const empty = status.getByText("No agent terminal available.", { exact: true });
  const picker = status.getByRole("combobox", { name: "Agent terminal", exact: true });
  const source = status.getByRole("textbox", { name: "Source", exact: true });
  assert.equal(await empty.count(), 1);
  assert(await empty.isVisible());
  assert.equal(await picker.count(), 0);
  assert(await status.getByRole("button", { name: "Publish status" }).isEnabled());
  await source.fill("ci.fixture");

  state.workspace = { ...userWorkspace, panes: [{ ...agent, session_name: name }, runner] };
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await picker.inputValue(), agent.id);
  await picker.scrollIntoViewIfNeeded();
  assert(await picker.evaluate((node) => {
    const bounds = node.getBoundingClientRect();
    return bounds.height >= 44 &&
      document.elementFromPoint(bounds.right - 18, bounds.top + bounds.height / 2) === node;
  }));
  const selection = status.locator("#status-agent-selection");
  const label = name + " · " + agent.id.slice(0, 8);
  assert.equal(await selection.textContent(), label);
  assert(await selection.evaluate((node) => {
    const text = document.createRange();
    text.selectNodeContents(node);
    return text.getClientRects().length > 1 && node.scrollWidth <= node.clientWidth;
  }));
  await status.getByRole("combobox", { name: "Agent state", exact: true }).focus();
  state.workspace = { ...userWorkspace, panes: [runner] };
  await page.evaluate(() => refreshWorkspace(true));
  assert(await empty.isVisible());
  assert(await source.evaluate((node) => node === document.activeElement));
  assert.equal(await source.inputValue(), "ci.fixture");

  state.workspace = { ...userWorkspace, panes: [{ ...agent, session_name: name }, runner] };
  await page.evaluate(() => refreshWorkspace(true));
  assert(await status.getByRole("button", { name: "Set agent state" }).isDisabled());
  assert.equal(await selection.textContent(), label + " · unavailable");

  const duplicate = { ...agent, id: agent.id.slice(0, 8) + "-ffff-4fff-8fff-ffffffffffff", session_name: name };
  state.workspace = { ...userWorkspace, panes: [{ ...agent, session_name: name }, duplicate, runner] };
  await page.evaluate(() => refreshWorkspace(true));
  const labels = await picker.locator("option").allTextContents();
  assert.equal(new Set(labels.slice(1)).size, 2);
  assert(labels.slice(1).every((choice) => choice.length > label.length));
  await page.emulateMedia({ forcedColors: "active" });
  assert.equal(await picker.evaluate((node) => getComputedStyle(node).opacity), "1");
  await picker.press("ArrowDown");
  assert([agent.id, duplicate.id].includes(await picker.inputValue()));
});

for (const refreshBeforeSubmit of [false, true]) {
  test(`Manage status requires a new Agent choice after the selected terminal exits (${refreshBeforeSubmit ? "refresh" : "submit"})`, async (t) => {
    const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
    const { page, calls, state } = await start(t, workspace);
    await page.getByRole("button", { name: "Workspace actions" }).click();
    await page.getByRole("button", { name: "Manage status" }).click();
    const status = page.getByRole("region", { name: "Publish workspace status", exact: true });
    const picker = status.getByLabel("Agent terminal");
    const submit = status.getByRole("button", { name: "Set agent state" });
    await picker.selectOption(secondPane);
    await status.getByRole("combobox", { name: "Agent state", exact: true }).selectOption("thinking");
    state.workspace = { ...workspace, panes: workspace.panes.map((pane) =>
      pane.id === secondPane ? { ...pane, status: { Exited: { exit_code: 0 } } } : pane) };
    if (refreshBeforeSubmit) await page.evaluate(() => refreshWorkspace(true));
    else {
      await submit.click();
      await page.getByText("Select an available agent terminal.", { exact: true }).waitFor();
      assert.equal(await page.locator("#status-editor-feedback").getAttribute("data-error"), "true");
    }
    assert(await submit.isDisabled());
    const unavailable = "Agent · " + secondPane.slice(0, 8) + " · unavailable";
    assert.equal(await picker.locator("option:checked").textContent(), unavailable);
    assert(!calls.some(({ request }) => request.action === "status.set_agent"));
    state.workspace = workspace;
    await page.evaluate(() => refreshWorkspace(true));
    const settings = page.getByRole("dialog", { name: "Workspace settings" });
    await settings.getByRole("button", { name: "Back", exact: true }).click();
    await settings.getByRole("button", { name: "Workspace status", exact: true }).click();
    assert(await submit.isDisabled());
    assert.equal(await picker.locator("option:checked").textContent(), unavailable);
    await picker.selectOption(fixture.pane);
    await submit.click();
    await page.getByText("Agent state updated.", { exact: true }).waitFor();
    assert.deepEqual(calls.filter(({ request }) => request.action === "status.set_agent")
      .map(({ request }) => request.pane_id), [fixture.pane]);
  });
}

test("Agent Board offers Add an open terminal under the team and opens a compact editor on phones", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, state, calls } = await start(t, workspace);
  state.board.participants = Array.from({ length: 14 }, (_, index) => ({
    name: `reviewer-${String(index + 1).padStart(2, "0")}`, pane: `offline-${index}`, online: false,
  }));
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 320, height: 640 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const participants = board.getByRole("region", { name: "Team", exact: true });
  const entry = participants.getByRole("button", { name: "Add an open terminal", exact: true });
  const reviewer = participants.locator('[data-agent-card][data-focus-group="reviewer-14"]');
  await reviewer.waitFor();
  assert.equal(await board.getByLabel("Name", { exact: true }).count(), 0);
  const last = await reviewer.boundingBox();
  assert((await entry.boundingBox()).y >= last.y + last.height);
  assert.equal((await entry.boundingBox()).height, 29);
  assert(await participants.evaluate((node) => node.scrollWidth <= node.clientWidth));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.setViewportSize({ width: 480, height: 640 });
    await page.screenshot({ path: join(capture, "browser-agent-board-registration-entries.png") });
  }
  await page.setViewportSize({ width: 320, height: 640 });
  await entry.press("Enter");
  const editor = board.getByRole("region", { name: "Add an open terminal", exact: true });
  assert.equal(await editor.getByLabel("Agent terminal").inputValue(), fixture.pane);
  const confirm = await editor.getByRole("button", { name: "Add to board", exact: true }).boundingBox();
  assert(confirm.y + confirm.height >= 608 && confirm.y + confirm.height <= 640, JSON.stringify(confirm));
  await editor.getByLabel("Name", { exact: true }).fill("review-worker");
  if (capture) {
    await page.setViewportSize({ width: 480, height: 640 });
    await page.screenshot({ path: join(capture, "browser-agent-board-registration-editor.png") });
  }
  await editor.getByRole("button", { name: "Cancel", exact: true }).press("Enter");
  assert(await entry.evaluate((node) => document.activeElement === node));
  assert.equal(calls.filter(({ request }) => request.action === "agent.join").length, 0);
});

test("participant registration keeps an Agent unavailable after another participant binds it", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, calls, state } = await start(t, workspace);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Add an open terminal", exact: true }).click();
  const editor = board.getByRole("region", { name: "Add an open terminal", exact: true });
  const picker = editor.getByLabel("Agent terminal");
  const submit = editor.getByRole("button", { name: "Add to board", exact: true });
  await editor.getByLabel("Name", { exact: true }).fill("reviewed-worker");
  await picker.selectOption(secondPane);
  state.board.participants = [{ name: "other", pane: secondPane, online: true }];
  await page.evaluate(() => document.dispatchEvent(new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
  await page.waitForFunction(() => document.getElementById("board-operation-submit").disabled);
  assert.match(await picker.locator("option:checked").textContent(), /Agent 2 · unavailable/);
  // Exercise preflight even if a synthetic submission bypasses the required select.
  await submit.evaluate((control) => control.form.dispatchEvent(new Event("submit", { cancelable: true, bubbles: true })));
  await board.getByText("Choose an open, unbound Agent terminal.").waitFor();
  assert(!calls.some(({ request }) => request.action === "agent.join"));
  await picker.selectOption(fixture.pane);
  await submit.click();
  await board.locator('[data-agent-card][data-focus-group="reviewed-worker"]').waitFor();
  assert.deepEqual(calls.filter(({ request }) => request.action === "agent.join")
    .map(({ request }) => request.pane), [fixture.pane]);
});

test("Agent Board registration ignores a preflight error after Cancel opens a new editor", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, calls } = await start(t, workspace);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const entry = board.getByRole("button", { name: "Add an open terminal", exact: true });
  await entry.click();
  const editor = board.getByRole("region", { name: "Add an open terminal", exact: true });
  await editor.getByLabel("Name", { exact: true }).fill("first-draft");
  let release;
  let verifying = false;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const route = "**/api/v2/actions/workspace.state";
  await page.route(route, async (request) => {
    verifying = true;
    await held;
    await request.fulfill({ status: 500, headers: { "x-fixture-held": "true" },
      json: { error: { code: "io_error", message: "Old registration preflight failed." } } });
  }, { times: 1 });
  await editor.getByRole("button", { name: "Add to board", exact: true }).click();
  await poll(() => verifying);
  const pending = editor.getByRole("status");
  assert.equal(await pending.textContent(), "Submitting…");
  assert(await pending.evaluate((node) => !node.closest('[aria-busy="true"]')));
  const submit = editor.getByRole("button", { name: "Add to board", exact: true });
  assert(await submit.isDisabled());
  assert(await submit.evaluate((node) => node === document.activeElement));
  await editor.getByRole("button", { name: "Cancel", exact: true }).click();
  await entry.click();
  await editor.getByLabel("Agent terminal").selectOption(secondPane);
  await editor.getByLabel("Name", { exact: true }).fill("second-draft");
  const response = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
  release();
  await afterBrowserReply(page, await response);
  await page.waitForFunction(() => !document.getElementById("board-operation-submit").hasAttribute("aria-disabled"));
  assert(await submit.isEnabled());
  assert.equal(await pending.textContent(), "");
  assert.equal(await board.getByText("Old registration preflight failed.", { exact: true }).count(), 0);
  assert.equal(await editor.getByLabel("Name", { exact: true }).inputValue(), "second-draft");
  assert.equal(await editor.getByLabel("Agent terminal").inputValue(), secondPane);
  assert(!calls.some(({ request }) => request.action === "agent.join"));
});

test("scoped reports share a source without sharing clear controls", async (t) => {
  const report = { source: "ci.build", label: "Passed", level: "ok", sequence: 1 };
  const { page } = await start(t, {
    ...userWorkspace,
    manifest: { sidebar_widgets: [{ title: "Checks", provider: "ci", statuses: ["build"] }] },
    external_statuses: [report, { ...report, pane_id: fixture.pane }],
  });
  const rail = page.getByRole("navigation", { name: "Workspaces" }).getByTestId("workspace-list");
  await rail.getByText("OK · build · Workspace · Passed", { exact: true }).waitFor();
  await rail.getByText("OK · build · Pane " + fixture.pane.slice(0, 8) + " · Passed", { exact: true }).waitFor();
  await page.getByRole("button", { name: "Workspace actions" }).click();
  await page.getByRole("button", { name: "Manage status" }).click();
  await page.getByText("Only the publisher can clear these reports.", { exact: true }).waitFor();
  assert.equal(await page.locator("#clear-status-controls button").count(), 0);
});
