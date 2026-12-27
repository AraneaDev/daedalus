const assert = require("node:assert/strict");
const { join } = require("node:path");
const { test } = require("node:test");
const { afterBrowserReply, fixture, poll, start, userWorkspace } = require("./fixture.cjs");

async function openDiagnostics(page) {
  await page.getByRole("button", { name: "Launch and workspace actions" }).click();
  await page.getByRole("button", { name: "Diagnostics", exact: true }).click();
  return page.getByRole("dialog", { name: "Workspace settings" });
}

test("settings_scope_and_diagnostics keeps local preferences and stale inspection separate from shared changes", async (t) => {
  const { page, state, calls } = await start(t);
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const client = settings.getByRole("group", { name: "This client", exact: true });
  const workspace = settings.getByRole("group", { name: "This workspace", exact: true });
  await client.getByRole("button", { name: "Preferences", exact: true }).press("Enter");
  await settings.getByLabel("Theme", { exact: true }).selectOption("light");
  assert.equal(await page.locator("html").getAttribute("data-theme"), "light");
  assert(!calls.some(({ request }) => request.action === "settings.update"));

  await workspace.getByRole("button", { name: "Workspace", exact: true }).press("Enter");
  await settings.getByLabel("Split terminal view").check();
  await settings.getByRole("button", { name: "Save shared settings" }).press("Enter");
  await settings.getByText("Shared settings saved.", { exact: true }).waitFor();
  const [update] = calls.filter(({ request }) => request.action === "settings.update");
  assert.equal(update.request.workspace_id, fixture.workspace);
  assert.equal(update.request.revision, 3);

  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let pending = false;
  await page.route("**/api/v2/actions/workspace.inspect", async (route) => {
    const response = await route.fetch();
    pending = true;
    await held;
    await route.fulfill({ response, headers: { ...response.headers(), "x-fixture-held": "true" } });
  }, { times: 1 });
  await client.getByRole("button", { name: "Diagnostics", exact: true }).press("Enter");
  await poll(() => pending);
  state.daemonCursor = { ...fixture.cursor, epoch: "77777777-7777-4777-8777-777777777777" };
  state.workbenchRevision = 42;
  await page.evaluate(() => refreshAll());
  const delayed = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
  release();
  await afterBrowserReply(page, await delayed);
  await settings.getByText("The daemon connection changed while reading diagnostics. Refresh diagnostics to try again.").waitFor();
  await settings.getByText("Last successful refresh · Unavailable", { exact: true }).waitFor();
  // refreshAll can reuse an event read that started before the reconnect.
  await page.waitForFunction((epoch) => daemonEpoch === epoch && eventCursor?.epoch === epoch, state.daemonCursor.epoch);
  await settings.getByRole("button", { name: "Refresh diagnostics" }).press("Enter");
  await settings.getByText(/^Last successful refresh · [0-9]{2}:[0-9]{2}:[0-9]{2} UTC$/).waitFor();
  const report = settings.getByRole("region", { name: "Diagnostics report", exact: true });
  assert.equal(await report.getByRole("heading").first().textContent(), "Daemon session");
  await report.getByText("Workbench revision · 42", { exact: true }).waitFor();
});

test("Diagnostics stays in Workspace settings and discards a read after leaving the tab", async (t) => {
  const { page, state } = await start(t);
  const opener = page.getByRole("button", { name: "Workspace settings", exact: true });
  await opener.click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const tab = settings.getByRole("button", { name: "Diagnostics", exact: true });
  const diagnostics = settings.getByRole("region", { name: "Diagnostics and activity" });

  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let pending = false;
  await page.route("**/api/v2/actions/workspace.inspect", async (route) => {
    const response = await route.fetch();
    pending = true;
    await held;
    await route.fulfill({ response, headers: { ...response.headers(), "x-fixture-held": "true" } });
  }, { times: 1 });
  await tab.press("Enter");
  await poll(() => pending);
  assert.equal(await tab.getAttribute("aria-current"), "true");
  await settings.getByRole("button", { name: "Preferences", exact: true }).press("Enter");
  const late = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
  release();
  await afterBrowserReply(page, await late);
  const hiddenPanel = settings.locator("#settings-diagnostics");
  assert.equal(await hiddenPanel.getByText("Workbench revision · 12", { exact: true }).count(), 0);

  state.workbenchRevision = 42;
  await tab.press("Enter");
  await diagnostics.getByText("Workbench revision · 42", { exact: true }).waitFor();
  const workspaceStatus = settings.getByRole("group", { name: "This workspace", exact: true })
    .getByRole("button", { name: "Workspace status", exact: true });
  await workspaceStatus.press("Enter");
  const status = settings.getByRole("region", { name: "Publish workspace status", exact: true });
  await status.waitFor();
  assert.equal(await page.locator("dialog[open]").count(), 1);
  assert.equal(await workspaceStatus.getAttribute("aria-current"), "true");
  const publish = status.getByRole("form", { name: "External status" });
  const agentState = status.getByRole("form", { name: "Agent state" });
  for (const [control, icon] of [
    [publish.getByRole("button", { name: "Publish status" }), "check"],
    [publish.getByRole("button", { name: "Clear source" }), "close"],
    [agentState.getByRole("button", { name: "Set agent state" }), "check"],
  ]) {
    assert(await control.evaluate((node, icon) =>
      getComputedStyle(node, "::before").maskImage.includes(`/workbench-icons/${icon}.svg`), icon));
  }
  const publishButton = publish.getByRole("button", { name: "Publish status" });
  const clearButton = publish.getByRole("button", { name: "Clear source" });
  const assertAligned = async () => {
    const [publishBounds, clearBounds] = await Promise.all([publishButton.boundingBox(), clearButton.boundingBox()]);
    assert.equal(publishBounds.y, clearBounds.y);
    assert.equal(publishBounds.height, clearBounds.height);
  };
  await assertAligned();
  const source = status.getByLabel("Source", { exact: true });
  assert(await source.evaluate((control) => control === document.activeElement));
  assert.equal(await source.inputValue(), "desktop.manual");
  assert(await clearButton.isEnabled());
  await source.fill("");
  assert(await clearButton.isDisabled());
  await source.fill("ci");
  assert(await clearButton.isEnabled());
  await page.setViewportSize({ width: 320, height: 420 });
  assert(await settings.evaluate((control) => control.scrollWidth <= control.clientWidth));
  assert.equal((await status.getByRole("button", { name: "Publish status" }).boundingBox()).height, 29);
  await assertAligned();
  for (const button of [publishButton, clearButton]) {
    assert.equal(await button.evaluate((node) => {
      const text = document.createRange();
      text.selectNodeContents(node);
      return text.getClientRects().length;
    }), 1, "The action label fits on one line at 320px");
  }
  await settings.getByRole("button", { name: "Back", exact: true }).press("Enter");
  assert(await settings.isVisible());
  await page.waitForFunction(() => document.activeElement?.id === "settings-workspace-status");
  await settings.getByRole("button", { name: "Cancel", exact: true }).press("Enter");
  await page.waitForFunction(() => document.activeElement?.id === "open-settings");

  await page.getByRole("button", { name: "Search commands", exact: true }).press("Enter");
  const palette = page.getByRole("dialog", { name: "Command palette" });
  await palette.getByRole("searchbox", { name: "Search commands" }).fill("Diagnostics");
  await palette.getByRole("button", { name: "Diagnostics", exact: true }).press("Enter");
  await diagnostics.getByText("Workbench revision · 42", { exact: true }).waitFor();
  await settings.getByRole("button", { name: "Cancel", exact: true }).press("Enter");
  await page.waitForFunction(() => document.activeElement?.id === "open-commands");
});

test("Workspace Diagnostics reaches recent activity through the Settings scrollbar", async (t) => {
  const { page } = await start(t, userWorkspace, (_, state) => {
    state.actionEvents = [
      "workspace.create_manual", "terminal.spawn", "terminal.spawn", "settings.update",
      "agent.join", "agent.join", "agent.dispatch", "widget.refresh", "agent.dispatch", "agent.approve",
    ].map((action, index) => ({
      action, workspace_id: fixture.workspace, origin: "human_authenticated",
      cursor: { ...fixture.cursor, sequence: index + 1 },
    }));
    state.daemonCursor = state.actionEvents.at(-1).cursor;
  }, { deviceScaleFactor: 1.5, ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 900, height: 420 });
  const dialog = await openDiagnostics(page);
  const report = dialog.getByRole("region", { name: "Diagnostics report", exact: true });
  const activity = report.getByRole("heading", { name: "Recent workspace activity", exact: true });
  const content = dialog.locator("#settings-content");
  const diagnostics = dialog.getByRole("button", { name: "Diagnostics", exact: true });
  const diagnosticsFocus = () => diagnostics.evaluate((control) => {
    const style = getComputedStyle(control);
    return [style.outlineStyle, style.textDecorationLine];
  });
  assert.deepEqual(await diagnosticsFocus(), ["none", "none"]);
  await diagnostics.press("Tab");
  await page.keyboard.press("Shift+Tab");
  assert.deepEqual(await diagnosticsFocus(), ["none", "underline"]);
  await activity.waitFor();
  const heading = dialog.getByRole("heading", { name: "Diagnostics and activity", exact: true });
  const guidance = dialog.getByText("Daemon, session and attributed activity.", { exact: true });
  const footer = dialog.locator("#diagnostics-footer");
  const headingBefore = await heading.boundingBox();
  const guidanceBefore = await guidance.boundingBox();
  const footerBefore = await footer.boundingBox();
  await activity.scrollIntoViewIfNeeded();
  await report.getByText("Approved task · Human (authenticated)", { exact: true }).waitFor();
  assert.notEqual(await page.getByTestId("workbench-status").getAttribute("data-error"), "true");
  assert(await content.evaluate((node) => node.scrollTop > 0));
  assert.deepEqual(await heading.boundingBox(), headingBefore);
  assert.deepEqual(await guidance.boundingBox(), guidanceBefore);
  assert.deepEqual(await footer.boundingBox(), footerBefore);
  const close = dialog.getByRole("button", { name: "Close", exact: true });
  await close.press("Home");
  assert.equal(await content.evaluate((node) => node.scrollTop), 0);
  await close.press("End");
  assert(await content.evaluate((node) => node.scrollTop + node.clientHeight >= node.scrollHeight - 1));
  const refresh = dialog.getByRole("button", { name: "Refresh diagnostics", exact: true });
  await content.evaluate((area) => {
    const control = area.querySelector("#diagnostics-refresh").getBoundingClientRect();
    area.scrollTop += control.top - area.getBoundingClientRect().top;
  });
  await refresh.focus();
  assert(await refresh.evaluate((control) => {
    const rect = control.getBoundingClientRect();
    return control.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
  }), "Keyboard focus should reveal a control under the pinned heading");
  assert(await diagnostics.isVisible());
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.setViewportSize({ width: 816, height: 493 });
    await content.evaluate((area) => { area.scrollTop = 0; });
    await activity.scrollIntoViewIfNeeded();
    assert(await content.evaluate((node) => node.scrollHeight > node.clientHeight));
    await page.screenshot({ path: join(capture, "browser-diagnostics-scroll.png") });
  }
});

test("Diagnostics refreshes in place and copies only the current structured report", async (t) => {
  const { page, state } = await start(t, userWorkspace, (page) => page.addInitScript(() => {
    Object.defineProperty(navigator, "clipboard", { value: {
      writeText: async (text) => { window.fixtureDiagnosticsCopy = text; },
    } });
  }));
  const dialog = await openDiagnostics(page);
  const workspace = dialog.getByRole("region", { name: "Workspace", exact: true });
  await workspace.getByText("Fixture project · /fixture/project", { exact: true }).waitFor();
  await workspace.getByText("Workbench revision · 12", { exact: true }).waitFor();
  const refresh = dialog.getByRole("button", { name: "Refresh diagnostics" });
  const copy = dialog.getByRole("button", { name: "Copy diagnostics" });
  assert(await copy.isEnabled());
  for (const [control, icon] of [[refresh, "refresh"], [copy, "copy"]]) {
    assert.equal(await control.innerText(), "");
    assert(await control.evaluate((node, icon) =>
      getComputedStyle(node, "::before").maskImage.includes(`/workbench-icons/${icon}.svg`), icon));
  }
  await refresh.press("Tab");
  await dialog.locator("#diagnostics-copy-tooltip").waitFor();
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  await page.setViewportSize({ width: 320, height: 720 });
  for (const control of [refresh, copy]) {
    const target = await control.boundingBox();
    assert(target.width >= 44 && target.width < 58 && target.height >= 44);
  }

  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let pending = false;
  await page.route("**/api/v2/actions/workspace.inspect", async (route) => {
    const response = await route.fetch();
    pending = true;
    await held;
    await route.fulfill({ response, headers: { ...response.headers(), "x-fixture-held": "true" } });
  }, { times: 1 });
  await refresh.press("Enter");
  await poll(() => pending);
  assert(await copy.isDisabled());
  state.workbenchRevision = 42;
  await refresh.press("Enter");
  await workspace.getByText("Workbench revision · 42", { exact: true }).waitFor();
  const late = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
  release();
  await afterBrowserReply(page, await late);
  assert.equal(await workspace.getByText("Workbench revision · 12", { exact: true }).count(), 0);
  await copy.press("Enter");
  await dialog.getByText("Copied diagnostics to clipboard.", { exact: true }).waitFor();
  const report = dialog.getByRole("region", { name: "Diagnostics report", exact: true });
  await copy.press("Tab");
  await report.waitFor();
  assert(await report.evaluate((node) => node === document.activeElement));
  assert.deepEqual(await report.getByRole("heading").allTextContents(),
    ["Daemon session", "Recent workspace activity", "Workspace"]);
  const clipboard = await page.evaluate(() => window.fixtureDiagnosticsCopy);
  assert.match(clipboard, /^Daemon session\n/);
  assert.match(clipboard, /\n\nWorkspace\n/);
  assert.match(clipboard, /\n\nRecent workspace activity\n/);
  assert.match(clipboard, /Fixture project · \/fixture\/project/);
  assert.match(clipboard, /Workbench revision · 42/);
  assert.match(clipboard, /Session origin · Human \(authenticated\)/);
  assert.doesNotMatch(clipboard, /Workbench revision · 12/);

  state.daemonCursor = { ...fixture.cursor, epoch: "77777777-7777-4777-8777-777777777777" };
  state.workbenchRevision = 43;
  await page.evaluate(() => refreshAll());
  await dialog.getByText("The daemon connection changed while reading diagnostics. Refresh diagnostics to try again.").waitFor();
  assert(await copy.isDisabled());
  assert(await refresh.evaluate((node) => node === document.activeElement));
  assert.equal(await workspace.getByText("Workbench revision · 42", { exact: true }).count(), 0);
  await refresh.press("Enter");
  await workspace.getByText("Workbench revision · 43", { exact: true }).waitFor();
});

for (const outcome of ["success", "failure"]) {
  test(`a delayed Diagnostics ${outcome} cannot publish into a reopened dialog`, async (t) => {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    const { page, state } = await start(t);
    let awaiting = false;
    await page.route("**/api/v2/actions/workspace.inspect", async (route) => {
      const response = await route.fetch();
      awaiting = true;
      await held;
      const headers = { ...response.headers(), "x-fixture-held": "true" };
      if (outcome === "success") await route.fulfill({ response, headers });
      else await route.fulfill({ status: 500, headers: { "x-fixture-held": "true" },
        json: { error: { code: "io_error", message: "Older Diagnostics failed." } } });
    }, { times: 1 });
    const dialog = await openDiagnostics(page);
    await poll(() => awaiting);
    await dialog.getByRole("button", { name: "Close" }).click();
    state.workbenchRevision = 42;
    await openDiagnostics(page);
    await dialog.getByText("Workbench revision · 42").waitFor();
    const late = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
    release();
    await afterBrowserReply(page, await late);
    assert.equal(await dialog.getByText("Workbench revision · 42").count(), 1);
    assert.equal(await dialog.getByText("Older Diagnostics failed.").count(), 0);
  });
}

for (const action of ["session.inspect", "workspace.inspect"]) {
  test(`a delayed Diagnostics ${action} cannot display the previous daemon epoch`, async (t) => {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    const { page, state } = await start(t, userWorkspace, (_, state) => {
      state.persistenceHealth = "TemporarySnapshotRejected";
    });
    const warning = "Workspace changes are temporary. Repair the rejected snapshot and restart the daemon.";
    const notice = page.locator("#persistence-status").getByText(warning, { exact: true });
    await notice.waitFor();
    let pending = false;
    await page.route(`**/api/v2/actions/${action}`, async (route) => {
      const response = await route.fetch();
      pending = true;
      await held;
      await route.fulfill({ response, headers: { ...response.headers(), "x-fixture-held": "true" } });
    }, { times: 1 });
    const dialog = await openDiagnostics(page);
    await poll(() => pending);
    state.daemonCursor = { ...fixture.cursor, epoch: "77777777-7777-4777-8777-777777777777" };
    state.persistenceHealth = "Durable";
    state.workbenchRevision = 42;
    await page.evaluate(() => refreshAll());
    await notice.waitFor({ state: "hidden" });
    const delayed = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
    release();
    await afterBrowserReply(page, await delayed);
    assert.equal(await dialog.getByText(warning, { exact: true }).count(), 0);
    assert.equal(await dialog.getByText("Workbench revision · 12", { exact: true }).count(), 0);
    await dialog.getByText("The daemon connection changed while reading diagnostics. Refresh diagnostics to try again.").waitFor();
    await dialog.getByRole("button", { name: "Close" }).click();
    await openDiagnostics(page);
    await dialog.getByText("Workspace changes are saved.", { exact: true }).waitFor();
    await dialog.getByText("Workbench revision · 42", { exact: true }).waitFor();
  });
}

test("Diagnostics clears the report when a workspace reply observes a reconnect first", async (t) => {
  const { page, state } = await start(t);
  await page.waitForFunction((epoch) => eventCursor?.epoch === epoch, fixture.cursor.epoch);
  const dialog = await openDiagnostics(page);
  const report = dialog.getByRole("region", { name: "Diagnostics report", exact: true });
  const copy = dialog.getByRole("button", { name: "Copy diagnostics" });
  await report.getByText("Workbench revision · 12", { exact: true }).waitFor();
  assert.equal(await copy.isEnabled(), true);

  let releaseEvents;
  const holdEvents = new Promise((resolve) => { releaseEvents = resolve; });
  await page.route((url) => url.pathname === "/api/v2/events", async (route) => {
    await holdEvents;
    await route.continue();
  });
  const epoch = "77777777-7777-4777-8777-777777777777";
  try {
    state.daemonCursor = { ...fixture.cursor, epoch };
    state.workbenchRevision = 42;
    await page.evaluate(() => refreshWorkspace(true));
    assert.deepEqual(await page.evaluate(() => [daemonEpoch, eventCursor.epoch]), [epoch, fixture.cursor.epoch]);
    assert.equal(await copy.isEnabled(), false, "Copy must disable once the workspace reply observes the new daemon");
    assert.equal(await report.getByText("Workbench revision · 12", { exact: true }).count(), 0);
  } finally {
    releaseEvents();
  }

  await page.waitForFunction((epoch) => eventCursor?.epoch === epoch, epoch);
  await dialog.getByRole("button", { name: "Refresh diagnostics" }).click();
  await report.getByText("Workbench revision · 42", { exact: true }).waitFor();
  assert.equal(await copy.isEnabled(), true);
});

test("Diagnostics rejects mixed reply epochs before the event feed observes a reconnect", async (t) => {
  const { page } = await start(t);
  await page.route("**/api/v2/actions/workspace.inspect", async (route) => {
    const response = await route.fetch();
    const body = await response.json();
    body.cursor.epoch = "77777777-7777-4777-8777-777777777777";
    await route.fulfill({ response, json: body });
  }, { times: 1 });
  const dialog = await openDiagnostics(page);
  await dialog.getByText("The daemon connection changed while reading diagnostics. Refresh diagnostics to try again.").waitFor();
  assert.equal(await dialog.getByText("Workbench revision · 12", { exact: true }).count(), 0);
});

test("persistence warning survives operation notices and clears on a healthy daemon epoch", async (t) => {
  const { page, calls, state } = await start(t, userWorkspace, (_, state) => {
    state.persistenceHealth = "TemporarySnapshotRejected";
  });
  const notice = page.locator("#persistence-status");
  const warning = "Workspace changes are temporary. Repair the rejected snapshot and restart the daemon.";
  await notice.getByText(warning, { exact: true }).waitFor();
  assert.equal(await notice.getAttribute("role"), "status");
  await page.emulateMedia({ colorScheme: "dark" });
  await page.locator('html[data-theme="dark"]').waitFor();
  await page.setViewportSize({ width: 1440, height: 900 });
  const bar = await notice.evaluate((node) => {
    const style = getComputedStyle(node);
    return [node.offsetHeight, style.borderInlineStartWidth, style.borderInlineStartColor, style.color];
  });
  assert.deepEqual(bar, [25, "2px", "rgb(234, 189, 118)", "rgb(234, 189, 118)"]);
  await page.setViewportSize({ width: 320, height: 720 });
  await notice.getByText(warning, { exact: true }).waitFor();
  assert((await notice.boundingBox()).height > 25);
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await page.evaluate(() => announce("Independent operation failed.", true));
  await notice.getByText(warning, { exact: true }).waitFor();
  const dialog = await openDiagnostics(page);
  await dialog.getByText(warning, { exact: true }).waitFor();
  await dialog.getByRole("button", { name: "Close" }).click();
  const inspections = () => calls.filter(({ request }) => request.action === "session.inspect").length;
  const previousInspections = inspections();
  await page.evaluate(async () => { await refreshAll(); await refreshAll(); });
  assert.equal(inspections(), previousInspections);
  state.daemonCursor = { ...fixture.cursor, epoch: "77777777-7777-4777-8777-777777777777" };
  state.persistenceHealth = "Durable";
  await page.evaluate(() => refreshAll());
  await notice.getByText(warning, { exact: true }).waitFor({ state: "hidden" });
  assert.equal(inspections(), previousInspections + 1);
  await page.getByTestId("workbench-status").getByText("Independent operation failed.").waitFor();
});

test("a daemon that omits persistence health settles after one session inspection", async (t) => {
  const { page, calls } = await start(t);
  const count = () => calls.filter(({ request }) => request.action === "session.inspect").length;
  await poll(() => count() === 1);
  await page.evaluate(async () => { await refreshAll(); await refreshAll(); });
  assert.equal(count(), 1);
  assert.equal(await page.locator("#persistence-status").textContent(), "");
  const dialog = await openDiagnostics(page);
  await dialog.getByText("Workbench revision · 12", { exact: true }).waitFor();
});

test("a daemon that omits persistence health clears the previous epoch's warning", async (t) => {
  const { page, state } = await start(t, userWorkspace, (_, state) => {
    state.persistenceHealth = "TemporarySnapshotRejected";
  });
  const notice = page.locator("#persistence-status");
  await notice.getByText("Workspace changes are temporary. Repair the rejected snapshot and restart the daemon.", { exact: true }).waitFor();
  state.daemonCursor = { ...fixture.cursor, epoch: "77777777-7777-4777-8777-777777777777" };
  delete state.persistenceHealth;
  const current = page.waitForResponse(async (response) => {
    if (!response.url().endsWith("/session.inspect")) return false;
    const reply = await response.json();
    return reply.cursor.epoch === state.daemonCursor.epoch && !Object.hasOwn(reply.result.value, "persistence_health");
  });
  await page.evaluate(() => refreshAll());
  await afterBrowserReply(page, await current);
  assert.equal(await notice.textContent(), "");
});

test("an older persistence inspection cannot publish after a healthy reconnect", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let pending = false;
  const { page, state } = await start(t, userWorkspace, async (page, state) => {
    state.persistenceHealth = "TemporarySnapshotRejected";
    await page.route("**/api/v2/actions/session.inspect", async (route) => {
      const response = await route.fetch();
      pending = true;
      await held;
      await route.fulfill({ response, headers: { ...response.headers(), "x-fixture-held": "true" } });
    }, { times: 1 });
  });
  await poll(() => pending);
  state.daemonCursor = { ...fixture.cursor, epoch: "77777777-7777-4777-8777-777777777777" };
  state.persistenceHealth = "NotConfigured";
  const current = page.waitForResponse((response) => response.url().endsWith("/session.inspect") && !response.headers()["x-fixture-held"]);
  await page.evaluate(() => refreshAll());
  await afterBrowserReply(page, await current);
  const delayed = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
  release();
  await afterBrowserReply(page, await delayed);
  assert.equal(await page.locator("#persistence-status").textContent(), "");
});
