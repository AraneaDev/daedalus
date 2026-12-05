const assert = require("node:assert/strict");
const { join } = require("node:path");
const { test } = require("node:test");
const { afterBrowserReply, fixture, poll, rpc, spawnedPane, start, userWorkspace } = require("./fixture.cjs");

test("workspace success notices keep their remaining time across nested modals", async (t) => {
  const { page } = await start(t);
  await page.clock.install();
  const status = page.getByTestId("workbench-status");
  await page.evaluate(() => announce("Workspace notice"));
  await page.clock.runFor(2000);
  await page.evaluate(() => {
    showDialog("settings");
    showDialog("widget-editor");
  });
  await page.clock.runFor(6000);
  assert.equal(await status.textContent(), "Workspace notice");
  assert(!await status.isVisible());
  await page.evaluate(() => byId("widget-editor").close());
  await page.clock.runFor(6000);
  assert.equal(await status.textContent(), "Workspace notice");
  assert(!await status.isVisible());
  await page.evaluate(() => swapDialog("settings", "workspace-menu"));
  await page.clock.runFor(600);
  assert(!await status.isVisible());
  await page.evaluate(() => byId("workspace-menu").close());
  await status.waitFor({ state: "visible" });
  await page.clock.runFor(2400);
  assert.equal(await status.textContent(), "Workspace notice");
  await page.clock.runFor(900);
  assert.equal(await status.textContent(), "");

  await page.evaluate(() => {
    showDialog("settings");
    announce("Workspace notice received during a dialog");
  });
  await page.clock.runFor(6000);
  assert.equal(await status.textContent(), "Workspace notice received during a dialog");
  await page.evaluate(() => byId("settings").close());
  await page.clock.runFor(4400);
  assert.equal(await status.textContent(), "Workspace notice received during a dialog");
  await page.clock.runFor(900);
  assert.equal(await status.textContent(), "");

  await page.evaluate(() => {
    showDialog("settings");
    announce("Persistent workspace error", true);
    byId("settings").close();
  });
  await page.clock.runFor(6000);
  assert.equal(await status.textContent(), "Persistent workspace error");
});

test("a pending Widget action blocks duplicate activation and leaves Agent Board in control", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    await page.addInitScript(() => {
      const observe = ResizeObserver.prototype.observe;
      ResizeObserver.prototype.observe = function (target, options) {
        if (target.id === "workbench-footer") {
          window.resumeFooterObservation = () => observe.call(this, target, options);
          return;
        }
        observe.call(this, target, options);
      };
    });
    state.settings.document.widgets = [
      { id: "worktree", name: "Worktree", action: "diff", label: "View diff" },
      { id: "checks", name: "Checks", action: "test", label: "Run tests" },
    ].map(({ id, name, action, label }) => ({
      id, name, pinned: true, definition: {
        sources: [], rules: [], actions: [{ id: action, label, kind: "diff" }],
        display: { elements: [{ kind: "label", text: name }, { kind: "button", action }] },
      },
    }));
    await page.route("**/api/v2/actions/widget.activate", async (route) => {
      const response = await route.fetch();
      await held;
      await route.fulfill({ response });
    });
  }, { deviceScaleFactor: 1.5 });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 1280, height: 720 });
  const strip = page.getByRole("region", { name: "Pinned widgets" });
  const action = strip.getByRole("button", { name: "View diff", exact: true });
  await action.press("Enter");
  await poll(() => calls.filter(({ request }) => request.action === "widget.activate").length === 1);
  const progress = page.getByRole("status").filter({ hasText: "Running widget action…" });
  assert.equal(await action.getAttribute("aria-disabled"), "true");
  assert(await action.evaluate((node) => node === document.activeElement));
  await progress.waitFor();
  assert.equal(await strip.getByRole("button", { name: "Run tests", exact: true }).getAttribute("aria-disabled"), "true");
  assert(await strip.getByRole("button", { name: "Details for Worktree", exact: true }).isEnabled());
  const pendingBounds = await progress.boundingBox();
  const footerBounds = await page.locator("#workbench-footer").boundingBox();
  assert(pendingBounds.y + pendingBounds.height <= footerBounds.y, "progress should clear the widget footer");
  await page.evaluate(() => window.resumeFooterObservation());
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-widget-action-pending.png") });
  await page.evaluate(() => announce("A remote workspace action returned a long error message. ".repeat(5), true));
  const status = page.getByTestId("workbench-status");
  for (const width of [320, 743, 744, 780, 781, 1440]) {
    await page.setViewportSize({ width, height: 420 });
    await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    const [notice, running] = await Promise.all([status.boundingBox(), progress.boundingBox()]);
    assert(running.y + running.height + 3 <= notice.y, "notices overlap at " + width + " px");
    assert(notice.x >= 0 && notice.x + notice.width <= width);
    assert(running.y >= 0 && notice.y + notice.height <= 420);
  }
  await page.evaluate(() => announce(""));
  await page.setViewportSize({ width: 1100, height: 800 });
  await action.press("Enter");
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  assert.equal(calls.filter(({ request }) => request.action === "widget.activate").length, 1);
  await progress.waitFor({ state: "hidden" });
  const response = page.waitForResponse((response) => response.url().endsWith("/widget.activate"));
  release();
  await afterBrowserReply(page, await response);
  assert(await page.getByRole("region", { name: "Agent Board", exact: true }).isVisible());
  assert(!await page.getByRole("dialog", { name: "Widget output" }).isVisible());
  await page.locator("#workspace-views").getByRole("button", { name: "Terminals", exact: true }).click();
  assert.equal(await action.getAttribute("aria-disabled"), null);
});

test("a pending Widget action leaves a newly selected Settings widget in view", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    state.settings.document.widgets = ["Alpha", "Beta"].map((name) => ({
      id: name.toLowerCase(), name, pinned: false, definition: {
        sources: [], rules: [], actions: [{ id: "check", label: "Check " + name, kind: "diff" }],
        display: { elements: [{ kind: "button", action: "check" }] },
      },
    }));
    await page.route("**/api/v2/actions/widget.activate", async (route) => {
      const response = await route.fetch();
      await held;
      await route.fulfill({ response });
    });
  });
  const open = page.getByRole("button", { name: "Workspace settings", exact: true });
  await open.click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  const alpha = settings.getByRole("button", { name: "Check Alpha" });
  await alpha.press("Enter");
  await poll(() => calls.some(({ request }) => request.action === "widget.activate"));
  const progress = settings.getByRole("status").filter({ hasText: "Running widget action…" });
  await progress.waitFor();
  await settings.getByRole("button", { name: "Beta", exact: true }).click();
  await progress.waitFor({ state: "hidden" });
  const result = page.waitForResponse((response) => response.url().endsWith("/widget.activate"));
  release();
  await afterBrowserReply(page, await result);
  assert(await settings.getByRole("button", { name: "Check Beta" }).isEnabled());
  assert(!await page.getByRole("dialog", { name: "Widget output" }).isVisible());
});

for (const outcome of ["output", "pane", "failure"]) {
  test(`a delayed widget ${outcome} cannot take over newer Settings`, async (t) => {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    const second = { ...userWorkspace, id: "77777777-7777-4777-8777-777777777777", name: "Other workspace", panes: [] };
    const { page, calls } = await start(t, userWorkspace, async (page, state) => {
      state.workspaces = [userWorkspace, second];
      state.settings.document.widgets = [{
        id: "fixture", name: "First check", pinned: true, definition: {
          sources: [], rules: [], actions: [{ id: "check", label: "Check first worktree", kind: "diff" }],
          display: { elements: [{ kind: "button", action: "check" }] },
        },
      }];
      await page.route("**/api/v2/actions/widget.activate", async (route) => {
        const response = await route.fetch();
        await held;
        if (outcome === "failure") {
          await route.fulfill({ status: 400, json: { error: { code: "invalid_request", message: "Old widget failed." } } });
        } else if (outcome === "pane") {
          await route.fulfill({ response, json: { result: rpc("WidgetAction", { Pane: spawnedPane }), cursor: fixture.cursor } });
        } else {
          await route.fulfill({ response });
        }
      });
    });
    const open = page.getByRole("button", { name: "Workspace settings", exact: true });
    const settings = page.getByRole("dialog", { name: "Workspace settings" });
    await page.setViewportSize({ width: 1440, height: 900 });
    if (outcome === "failure") {
      await open.click();
      await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
      await settings.getByRole("button", { name: "Check first worktree" }).click();
      await settings.getByRole("button", { name: "Close", exact: true }).click();
    } else {
      await page.getByRole("region", { name: "Pinned widgets" }).getByRole("button", { name: "Check first worktree" }).click();
      await page.getByTestId("workspace-" + second.id).click();
      await page.getByRole("heading", { name: second.name, exact: true }).waitFor();
    }
    await poll(() => calls.some(({ request }) => request.action === "widget.activate" && request.workspace_id === fixture.workspace));
    await open.click();
    await settings.getByLabel("Workspace name").fill("Keep these edits");
    const delayed = page.waitForResponse((response) => response.url().endsWith("/widget.activate"));
    release();
    await afterBrowserReply(page, await delayed);
    assert(await settings.isVisible());
    assert.equal(await settings.getByLabel("Workspace name").inputValue(), "Keep these edits");
    assert.equal(await settings.locator("#settings-status").textContent(), "");
    assert(!await page.getByRole("dialog", { name: "Widget output" }).isVisible());
  });
}

test("a widget pane result selects the new pane in the initiating Settings view", async (t) => {
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    state.settings.document.widgets = [{
      id: "fixture", name: "Launch check", definition: {
        sources: [], rules: [],
        actions: [{ id: "check", label: "Start check", kind: "diff" }],
        display: { primary_action: "check" },
      },
    }];
    await page.route("**/api/v2/actions/widget.activate", async (route) => {
      const response = await route.fetch();
      const pane = { ...userWorkspace.panes[1], id: spawnedPane };
      state.workspace = { ...state.workspace, panes: [...state.workspace.panes, pane] };
      await route.fulfill({ response, json: { result: rpc("WidgetAction", { RunnerStarted: pane }), cursor: fixture.cursor } });
    });
  });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "Start check" }).click();
  await settings.waitFor({ state: "hidden" });
  await page.getByTestId("terminal-output").getByText("Started runner output", { exact: false }).waitFor();
  assert.equal(calls.find(({ request }) => request.action === "widget.activate").request.action_id, null);
  assert(calls.some(({ request }) => request.action === "terminal.updates" && request.pane_id === spawnedPane));
});

test("pinned widget errors and a successful retry use notices while retaining focus", async (t) => {
  let replies = 0;
  const { page } = await start(t, userWorkspace, async (page, state) => {
    state.settings.document.widgets = [{
      id: "fixture", name: "Check worktree", pinned: true, definition: {
        sources: [], rules: [], actions: [{ id: "check", label: "Check worktree", kind: "diff" }],
        display: { primary_action: "check" },
      },
    }];
    await page.route("**/api/v2/actions/widget.activate", async (route) => {
      const response = await route.fetch();
      if (++replies === 1) {
        await route.fulfill({ status: 400, json: { error: { code: "invalid_request", message: "Failed to check." } } });
      } else if (replies === 2) {
        const payload = await response.json();
        payload.result = rpc("WidgetAction", { Output: { label: "Checks failed", level: "error", details: [] } });
        await route.fulfill({ response, json: payload });
      } else {
        await route.fulfill({ response });
      }
    });
  });
  await page.setViewportSize({ width: 320, height: 190 });
  const trigger = page.getByRole("region", { name: "Pinned widgets" }).getByRole("button", { name: "Check worktree" });
  const notice = page.getByTestId("workbench-status");
  const result = page.getByRole("dialog", { name: "Widget output" });
  for (const [label, level] of [["Failed to check.", "error"], ["Error · Checks failed", "error"], ["OK · Action performed", "ok"]]) {
    await trigger.press("Enter");
    await notice.getByText(label, { exact: level === "ok" || label.startsWith("Error ·") }).waitFor();
    assert.equal(await notice.getAttribute("data-widget-level"), level);
    assert(await trigger.evaluate((node) => node === document.activeElement));
    assert(!await result.isVisible());
  }
});

test("a narrow pinned widget retry stays clear of its outcome notice", async (t) => {
  const action = "Verify checkout";
  const failure = "Could not check the repository because the working directory is no longer available.";
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    state.settings.document.widgets = [{
      id: "release", name: action, pinned: true,
      definition: {
        sources: [], rules: [], actions: [{ id: "verify", label: action, kind: "diff" }],
        display: { style: "button", primary_action: "verify" },
      },
    }];
    await page.route("**/api/v2/actions/widget.activate", async (route) => {
      const response = await route.fetch();
      await route.fulfill({ response, json: {
        cursor: fixture.cursor, result: rpc("WidgetAction", { Output: { label: failure, level: "error", details: [] } }),
      } });
    });
  }, { hasTouch: true });
  const trigger = page.getByRole("region", { name: "Pinned widgets" }).getByRole("button", { name: action, exact: true });
  const notice = page.getByTestId("workbench-status").getByText("Error · " + failure, { exact: true });
  await trigger.tap();
  await notice.waitFor();
  const [actionBounds, noticeBounds] = await Promise.all([trigger.boundingBox(), notice.boundingBox()]);
  assert(noticeBounds.y + noticeBounds.height <= actionBounds.y, "the notice should leave the retry control visible");
  await trigger.tap();
  await poll(() => calls.filter(({ request }) => request.action === "widget.activate").length === 2);
});

test("A workspace modal keeps the mobile page at its original scroll position", async (t) => {
  const { page } = await start(t, userWorkspace, undefined, { ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.setViewportSize({ width: 400, height: 460 });
  const trigger = page.getByRole("button", { name: "Workspace settings", exact: true });
  await trigger.waitFor();
  const background = () => page.evaluate(() => ({
    offset: document.scrollingElement.scrollTop,
    gutter: innerWidth - document.documentElement.clientWidth,
    terminalWidth: document.querySelector(".terminal-viewport").clientWidth,
  }));
  await page.evaluate(() => window.scrollTo(0, 80));
  const behind = page.locator(".layout");
  const thumb = (area) => area.evaluate((node) =>
    getComputedStyle(node).getPropertyValue("--scrollbar-thumb").trim());
  const before = await background();
  const originalThumb = await thumb(behind);
  assert(before.offset > 0 && before.gutter > 0, "the fixture has a scrollable page behind the dialog");
  assert.notEqual(originalThumb, "transparent");
  await trigger.evaluate((button) => button.focus({ preventScroll: true }));
  await page.keyboard.press("Enter");
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.waitFor();
  await page.mouse.move(2, 2);
  await page.mouse.wheel(0, -180);
  await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  const locked = await background();
  assert.equal(locked.offset, before.offset, "a wheel gesture outside the dialog keeps the page still");
  assert.equal(locked.terminalWidth, before.terminalWidth, "the terminal keeps its width behind a modal");
  assert.equal(await page.evaluate(() => getComputedStyle(document.documentElement).overflowY), "hidden");
  assert.equal(await thumb(behind), "transparent", "scrollbars behind the modal are hidden");
  assert.equal(await thumb(settings), originalThumb, "the modal keeps the active scrollbar colors");

  await page.keyboard.press("Escape");
  await settings.waitFor({ state: "hidden" });
  assert(await trigger.evaluate((button) => button === document.activeElement));
  assert.deepEqual(await background(), before);
  assert.equal(await thumb(behind), originalThumb);
  await page.mouse.wheel(0, -180);
  await page.waitForFunction(() => document.scrollingElement.scrollTop === 0);

  const afterLayout = () => page.evaluate(() =>
    new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  await trigger.click();
  await settings.waitFor();
  await page.setViewportSize({ width: 1000, height: 800 });
  await afterLayout();
  const wideWhileOpen = await background();
  await page.keyboard.press("Escape");
  await settings.waitFor({ state: "hidden" });
  const wide = await background();
  assert.equal(wide.gutter, 0);
  assert.equal(wideWhileOpen.terminalWidth, wide.terminalWidth,
    "resizing to a wide viewport removes the compact gutter while the modal stays open");

  await trigger.click();
  await settings.waitFor();
  assert.deepEqual(await background(), wide, "a page without a scrollbar keeps its full width");
  await page.setViewportSize({ width: 400, height: 460 });
  await afterLayout();
  assert.equal((await background()).terminalWidth, before.terminalWidth,
    "resizing to a compact viewport preserves the gutter while the modal stays open");
  await page.keyboard.press("Escape");
  await settings.waitFor({ state: "hidden" });
});

test("Custom widgets scroll to later choices and open the selected editor", async (t) => {
  const names = ["Worktree", "Checks", "Health API", "Release checklist", "Validate config",
    "Dependency audit", "Static analysis", "Deployment readiness"];
  const { page } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.widgets = names.map((name, index) => ({
      id: "widget-" + index, name, pinned: index === 0, definition: { sources: [], rules: [], actions: [], display: {} },
    }));
  }, { deviceScaleFactor: 1.5, ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.setViewportSize({ width: 960, height: 480 });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  const picker = settings.getByRole("group", { name: "Choose widget" });
  assert.deepEqual(await picker.getByRole("button").allTextContents(), names);
  const close = settings.getByRole("button", { name: "Close", exact: true });
  const scroll = () => settings.locator("#settings-content").evaluate((node) => node.scrollTop);
  const before = await scroll();
  await close.press("PageDown");
  assert(await scroll() > before, "Page Down scrolls the chooser from the header");

  await page.setViewportSize({ width: 400, height: 640 });
  const [first, second] = await Promise.all([picker.getByRole("button").nth(0).boundingBox(),
    picker.getByRole("button").nth(1).boundingBox()]);
  assert.equal(first.x, second.x);
  assert(first.y + first.height <= second.y);
  const last = picker.getByRole("button", { name: names.at(-1), exact: true });
  await last.press("Enter");
  assert.equal(await last.getAttribute("aria-current"), "true");
  assert(await last.evaluate((node) => node === document.activeElement));
  assert(await scroll() > 0, "the compact chooser scrolls inside its settings pane");
  assert(await settings.evaluate((node) => node.scrollTop <= 8));
  assert(await settings.getByRole("button", { name: "Custom widgets", exact: true })
    .evaluate((node) => {
      const rect = node.getBoundingClientRect();
      return node.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
    }), "the section controls are reachable after scrolling the chooser");
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.mouse.move(0, 0);
    await page.screenshot({ path: join(capture, "browser-widget-chooser-scroll.png") });
    await page.setViewportSize({ width: 816, height: 568 });
    await picker.getByRole("button", { name: "Worktree", exact: true }).click();
    await settings.getByRole("button", { name: "Remove widget", exact: true }).scrollIntoViewIfNeeded();
    await page.mouse.move(0, 0);
    await settings.screenshot({ path: join(capture, "browser-widget-management-actions.png") });
    await page.setViewportSize({ width: 400, height: 640 });
    await last.press("Enter");
  }
  await settings.getByRole("button", { name: "Edit widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "Edit widget", exact: true });
  assert.equal(await editor.getByRole("textbox", { name: "Widget name", exact: true }).inputValue(), names.at(-1));
});

test("short widget Settings can swipe from the report back to navigation", async (t) => {
  const name = "Validate config";
  const { page } = await start(t, userWorkspace, async (page, state) => {
    const actions = Array.from({ length: 12 }, (_, index) => ({
      id: "inspect-" + (index + 1), label: "Inspect change " + (index + 1), kind: "diff",
    }));
    state.settings.document.widgets = [{
      id: "validate", name, pinned: true,
      definition: {
        sources: [], rules: [],
        actions: [{ id: "validate", label: name, kind: "diff" }, ...actions],
        display: { style: "button", primary_action: "validate" },
      },
    }];
    await page.route("**/api/v2/actions/widget.results", (route) => route.fulfill({ json: {
      cursor: fixture.cursor, result: rpc("WidgetResults", [{ id: "validate", result: {
        label: "Configuration needs review", level: "error", details: [["Check", "Config paths"]],
      } }]),
    } }));
  }, { hasTouch: true, ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.setViewportSize({ width: 320, height: 262 });
  await page.getByRole("region", { name: "Pinned widgets" }).getByRole("button", { name: "Details for " + name }).tap();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByText("Other declared actions", { exact: true }).tap();
  await settings.getByRole("button", { name: "Inspect change 12", exact: true }).waitFor();
  const preferences = settings.getByRole("button", { name: "Preferences", exact: true });
  const hitPoint = () => preferences.evaluate((node) => {
    const bounds = node.getBoundingClientRect();
    const x = bounds.x + bounds.width / 2;
    const y = bounds.y + bounds.height / 2;
    return node.contains(document.elementFromPoint(x, y)) ? { x, y } : null;
  });
  assert.equal(await hitPoint(), null);
  const background = await page.evaluate(() => window.scrollY);
  const cdp = await page.context().newCDPSession(page);
  let point;
  for (let swipe = 0; swipe < 6 && !point; swipe++) {
    const { x, y, distance } = await settings.evaluate((dialog) => {
      const body = dialog.querySelector("#settings-content").getBoundingClientRect();
      const y = Math.round(Math.max(body.top, dialog.querySelector("header").getBoundingClientRect().bottom) + 20);
      return { x: Math.round(body.left + 40), y, distance: Math.min(96, Math.round(dialog.getBoundingClientRect().bottom - y - 8)) };
    });
    await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y }] });
    for (let step = 1; step <= 8; step++) {
      await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x, y: y + Math.round(distance * step / 8) }] });
    }
    await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    // Let Chromium finish the swipe before measuring the next hit target.
    await page.waitForTimeout(140);
    point = await hitPoint();
  }
  assert(point, "swiping from the report should reveal Preferences without programmatic scrolling");
  assert.equal(await page.evaluate(() => window.scrollY), background);
  await preferences.tap();
  await settings.getByRole("heading", { name: "Preferences", exact: true }).waitFor();
  assert.equal(await preferences.getAttribute("aria-current"), "true");
});

for (const scrollAway of [false, true]) {
  const description = scrollAway
    ? "short widget Settings preserves deliberate scrolling during a widget action"
    : "short widget Settings shows pending and completed action feedback after a tap";
  test(description, async (t) => {
    const name = "Release verification";
    const action = "Verify checkout";
    const { page, calls } = await start(t, userWorkspace, async (page, state) => {
      state.settings.document.widgets = [{
        id: "release", name, pinned: true,
        definition: {
          sources: [], rules: [], actions: [{ id: "verify", label: action, kind: "diff" }],
          display: { style: "button", primary_action: "verify" },
        },
      }];
      await page.route("**/api/v2/actions/widget.results", (route) => route.fulfill({ json: {
        cursor: fixture.cursor, result: rpc("WidgetResults", [{ id: "release", result: {
          label: "Ready", level: "ok", details: [["Check", "Configuration path"]],
        } }]),
      } }));
    }, { hasTouch: true, ignoreDefaultArgs: ["--hide-scrollbars"] });
    await page.setViewportSize({ width: 320, height: 262 });
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    await page.route("**/api/v2/actions/widget.activate", async (route) => {
      const response = await route.fetch();
      await held;
      await route.fulfill({ response, json: {
        cursor: fixture.cursor, result: rpc("WidgetAction", { Output: {
          label: "Repository verification complete", level: "ok",
          details: [["Working tree", "Clean"], ["Branch", "main"], ["Pending changes", "None"]],
        } }),
      } });
    }, { times: 1 });
    const inViewport = (locator) => locator.evaluate((node) => {
      const text = document.createRange();
      text.selectNodeContents(node);
      return [...text.getClientRects()].some(({ x, y, width, height }) =>
        width > 0 && height > 0 && node.contains(document.elementFromPoint(x + width / 2, y + height / 2)));
    });
    await page.getByRole("region", { name: "Pinned widgets" }).getByRole("button", { name: "Details for " + name }).tap();
    const settings = page.getByRole("dialog", { name: "Workspace settings" });
    const trigger = settings.getByRole("article").getByRole("button", { name: action, exact: true });
    await trigger.tap();
    await poll(() => calls.some(({ request }) => request.action === "widget.activate"));
    const progress = settings.getByText("Running widget action…", { exact: true });
    await progress.waitFor();
    assert(await inViewport(progress), "pending feedback should be visible without scrolling");
    assert(await trigger.evaluate((node) => node === document.activeElement));
    if (scrollAway) {
      await page.keyboard.press("Home");
      assert.equal(await settings.locator("#settings-content").evaluate((node) => node.scrollTop), 0);
      assert(await trigger.evaluate((node) => node === document.activeElement));
    }
    release();
    const status = settings.getByText("OK · Repository verification complete", { exact: true });
    await status.waitFor();
    await progress.waitFor({ state: "hidden" });
    if (scrollAway) {
      assert.equal(await settings.locator("#settings-content").evaluate((node) => node.scrollTop), 0);
      assert.equal(await settings.evaluate((node) => node.scrollTop), 0);
    } else {
      assert(await inViewport(status), "completed feedback should be visible without scrolling");
      const heading = settings.getByRole("heading", { name: "Action output", exact: true });
      assert(await inViewport(heading), "the inline output should start within the viewport");
    }
    assert(await trigger.evaluate((node) => node === document.activeElement));
    assert(await settings.getByText("Clean", { exact: true }).isVisible());
  });
}

test("widget details scroll to the final declared action", async (t) => {
  const name = "Validate config";
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    const inspection = Array.from({ length: 12 }, (_, index) => {
      const number = String(index + 1).padStart(2, "0");
      return { id: "inspect-" + number, label: "Inspect change " + number, kind: "diff" };
    });
    state.settings.document.widgets = [{
      id: "validate", name, pinned: true,
      definition: {
        sources: [], rules: [],
        actions: [{ id: "validate", label: name, kind: "diff" }, ...inspection],
        display: { style: "button", primary_action: "validate" },
      },
    }];
    await page.route("**/api/v2/actions/widget.results", (route) => route.fulfill({ json: {
      cursor: fixture.cursor, result: rpc("WidgetResults", [{ id: "validate", result: {
        label: "Configuration needs review", level: "error", details: [["Check", "Config paths"]],
      } }]),
    } }));
  }, { deviceScaleFactor: 1.5, ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 640, height: 480 });
  const pinned = page.getByRole("region", { name: "Pinned widgets" });
  await pinned.getByRole("button", { name: "Details for " + name }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const readings = settings.locator(".widget-result details");
  await readings.locator("summary").waitFor();
  if (await readings.getAttribute("open") !== null) await readings.locator("summary").press("Enter");
  const disclosure = settings.getByText("Other declared actions", { exact: true });
  await disclosure.press("Enter");
  const top = () => settings.locator("#settings-content").evaluate((node) => node.scrollTop);
  const initial = await top();
  const outerTop = await settings.evaluate((node) => node.scrollTop);
  await disclosure.press("PageDown");
  assert(await top() > initial);
  assert.equal(await settings.evaluate((node) => node.scrollTop), outerTop);
  const actions = settings.getByRole("button", { name: /^Inspect change / });
  assert.equal(await actions.count(), 12);
  const last = actions.last();
  await last.focus();
  assert.equal(await last.textContent(), "Inspect change 12");
  assert(await last.evaluate((node) => {
    const scroll = [node.closest("dialog"), node.closest("#settings-content")];
    return node === document.activeElement && scroll.some((parent) => parent?.scrollTop > 0);
  }));
  const close = settings.getByRole("button", { name: "Close", exact: true });
  const closeReachable = () => close.evaluate((node) => {
    const rect = node.getBoundingClientRect();
    const header = node.parentElement.getBoundingClientRect();
    const modal = node.closest("dialog").getBoundingClientRect();
    const hit = document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2);
    return Math.abs(header.top - modal.top) <= 2 && rect.bottom <= modal.bottom && node.contains(hit);
  });
  assert(await closeReachable(), "Close stays reachable at the end of the action list");
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-widget-action-list-scroll.png") });
  await page.setViewportSize({ width: 320, height: 400 });
  await last.scrollIntoViewIfNeeded();
  assert(await closeReachable(), "Close stays reachable on a phone");

  await page.setViewportSize({ width: 320, height: 240 });
  await close.evaluate((button) => button.focus({ preventScroll: true }));
  await settings.evaluate((dialog) => {
    dialog.scrollTop = 0;
    const content = dialog.querySelector("#settings-content");
    content.scrollTop = content.scrollHeight;
  });
  await page.keyboard.press("PageDown");
  assert(await settings.evaluate((dialog) => dialog.scrollTop > 0),
    "a short dialog scrolls when the pane reaches the end");
  assert(await closeReachable(), "Close stays reachable during short-dialog scrolling");
  const positions = () => settings.evaluate((dialog) =>
    [dialog, dialog.querySelector("#settings-content")].map((area) => ({
      offset: area.scrollTop, end: area.scrollHeight - area.clientHeight,
    })));
  await page.keyboard.press("Home");
  assert((await positions()).every(({ offset }) => offset === 0), "Home returns both scroll areas to the start");
  await page.keyboard.press("End");
  assert((await positions()).every(({ offset, end }) => Math.abs(offset - end) < 2),
    "End reaches the bottom of both scroll areas");
  await last.press("Enter");
  await settings.getByText("OK · Declared action performed", { exact: true }).waitFor();
  const invocation = calls.find(({ request }) => request.action === "widget.invoke").request;
  assert.equal(invocation.widget, "validate");
  assert.equal(invocation.action_id, "inspect-12");
});

test("template instantiation keeps the reference and separates displayed and other widget actions", async (t) => {
  const { page, calls, state } = await start(t, userWorkspace, undefined, {
    deviceScaleFactor: 1.5, ignoreDefaultArgs: ["--hide-scrollbars"],
  });
  state.library.templates = [{
    id: "health", name: "Team health", definition: {
      sources: [], rules: [],
      actions: [{ id: "visible", label: "Show result", kind: "diff" }, { id: "other", label: "Open other result", kind: "diff" }],
      display: { primary_action: "visible", summary: [], details: [], elements: [
        { kind: "label", text: "First element" }, { kind: "button", action: "visible" }, { kind: "label", text: "Last element" },
      ] },
    },
  }];
  await page.getByRole("heading", { name: userWorkspace.name }).waitFor();
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Templates", exact: true }).click();
  await settings.getByRole("button", { name: "Use template" }).click();
  await settings.getByText("Template added to the workspace.").waitFor();
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "Pin to bar", exact: true }).click();
  await settings.getByText("Widget pinned.").waitFor();
  await settings.getByText("Other declared actions").click();
  const result = page.getByRole("dialog", { name: "Widget output" });
  const declared = settings.getByRole("button", { name: "Open other result", exact: true });
  await declared.focus();
  const edited = state.settings.document.widgets[0];
  await page.route("**/api/v2/actions/widget.results", (route) => route.fulfill({ json: {
    cursor: fixture.cursor, result: rpc("WidgetResults", [{ id: edited.id, result: {
      label: "Updated widget status", level: "ok", details: [],
    } }]),
  } }), { times: 1 });
  await page.evaluate(() => refreshWorkspaceSurface(workspaceId, true));
  await settings.getByText("OK · Updated widget status", { exact: true }).waitFor();
  assert(await declared.isVisible());
  assert(await declared.evaluate((node) => node === document.activeElement));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await settings.screenshot({ path: join(capture, "browser-widget-actions-refreshed.png") });
  await declared.press("Enter");
  await settings.getByText("OK · Declared action performed", { exact: true }).waitFor();
  assert(!await result.isVisible());
  assert(await declared.evaluate((node) => node === document.activeElement));
  await page.route("**/api/v2/actions/widget.invoke", async (route) => {
    const response = await route.fetch();
    const payload = await response.json();
    payload.result = rpc("WidgetAction", {
      Output: { label: "Checked changes", level: "warn", details: [["Output", "First line\nSecond line"]] },
    });
    await route.fulfill({ response, json: payload });
  }, { times: 1 });
  await declared.press("Enter");
  const inlineOutput = settings.getByRole("region", { name: "Action output", exact: true });
  await settings.getByRole("status").getByText("Warning · Checked changes", { exact: true }).waitFor();
  assert.equal(await inlineOutput.locator("pre").textContent(), "First line\nSecond line");
  assert(await declared.evaluate((node) => node === document.activeElement));
  assert(!await result.isVisible());

  await page.evaluate(() => refreshWorkspaceSurface(workspaceId, true));
  await settings.getByText("OK · Healthy", { exact: true }).waitFor();
  assert.equal(await inlineOutput.locator("pre").textContent(), "First line\nSecond line");
  const refresh = settings.getByRole("button", { name: "Refresh result" });
  await page.route("**/api/v2/actions/widget.refresh", (route) => route.fulfill({ json: {
    cursor: fixture.cursor, result: rpc("WidgetResults", []),
  } }), { times: 1 });
  await refresh.press("Enter");
  await settings.getByText("The widget returned no result. Refresh again to retry.", { exact: true }).waitFor();
  assert.equal(await inlineOutput.locator("pre").textContent(), "First line\nSecond line");
  assert(await refresh.evaluate((node) => node === document.activeElement));

  await refresh.press("Enter");
  await settings.getByText("Widget result refreshed.", { exact: true }).waitFor();
  await settings.getByText("OK · Checks just refreshed", { exact: true }).waitFor();
  assert(!await inlineOutput.isVisible());
  assert(!await settings.getByText("Warning · Checked changes", { exact: true }).isVisible());
  assert(await refresh.evaluate((node) => node === document.activeElement));
  await settings.getByRole("button", { name: "Close", exact: true }).click();
  await page.setViewportSize({ width: 1100, height: 720 });
  const pinned = page.getByRole("region", { name: "Pinned widgets" });
  const text = await pinned.textContent();
  assert(text.indexOf("First element") < text.indexOf("Show result"));
  assert(text.indexOf("Show result") < text.indexOf("Last element"));
  const patch = "diff --git a/service.py b/service.py\n\n- pending\n+ verified\n+# " +
    "Verify the readiness endpoint and check the response status. ".repeat(22) + "End of check.";
  await page.route("**/api/v2/actions/widget.activate", async (route) => {
    const response = await route.fetch();
    const payload = await response.json();
    payload.result = rpc("WidgetAction", {
      Output: { label: "Action performed", level: "ok", details: [["Output", patch], ["Untracked files", "notes.txt"]] },
    });
    await route.fulfill({ response, json: payload });
  }, { times: 1 });
  const action = pinned.getByRole("button", { name: "Show result" });
  const originalAction = await action.elementHandle();
  await action.click();
  const resultStatus = result.getByText("OK · Action performed", { exact: true });
  await resultStatus.waitFor();
  await result.getByRole("heading", { name: "Output", exact: true }).waitFor();
  const console = result.locator("pre[aria-labelledby]");
  assert.equal(await result.getByRole("heading", { name: "Widget output", exact: true }).getAttribute("data-icon"), "output");
  assert.equal(await result.getByRole("button", { name: "Close", exact: true }).count(), 1);
  assert.equal(await console.textContent(), patch);
  assert.equal(await console.getAttribute("tabindex"), "0");
  assert(await console.evaluate((node) => node.scrollWidth <= node.clientWidth));
  assert.deepEqual(await result.locator(".output-metadata > *").allTextContents(), ["Untracked files", "notes.txt"]);
  const changedWidget = state.settings.document.widgets[0];
  await page.route("**/api/v2/actions/widget.results", (route) => route.fulfill({ json: {
    cursor: fixture.cursor, result: rpc("WidgetResults", [{ id: changedWidget.id, result: {
      label: "Updated while output is open", level: "ok", details: [],
    } }]),
  } }));
  await page.evaluate(() => refreshWorkspaceSurface(workspaceId, true));
  assert(!(await originalAction.evaluate((node) => node.isConnected)));
  const closeOutput = result.getByRole("button", { name: "Close", exact: true });
  if (capture) {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.setViewportSize({ width: 640, height: 480 });
    await closeOutput.press("End");
    await page.screenshot({ path: join(capture, "browser-widget-output-scroll.png") });
  }
  await page.setViewportSize({ width: 320, height: 190 });
  const outputBody = result.locator(".tool-output-content");
  await closeOutput.press("Home");
  assert(await closeOutput.evaluate((node) => {
    const rect = node.getBoundingClientRect();
    const style = getComputedStyle(node);
    const underline = getComputedStyle(node, "::after");
    return Math.min(rect.width, rect.height) >= 44 && node.matches(":focus-visible") &&
      underline.width === "10px" && style.outlineStyle === "none" && style.borderTopWidth === "0px";
  }));
  const [statusBefore, outputBounds, closeBefore] = await Promise.all([
    resultStatus.boundingBox(), outputBody.boundingBox(), closeOutput.boundingBox(),
  ]);
  assert(statusBefore.y + statusBefore.height <= outputBounds.y, "status belongs above the scrolling output");
  assert(outputBounds.height >= 44, "the short dialog should still show at least two lines of output");
  assert(await outputBody.evaluate((body) => body.offsetWidth > body.clientWidth));
  await closeOutput.press("End");
  assert(await outputBody.evaluate((body) => body.scrollHeight - body.clientHeight - body.scrollTop < 1));
  assert.deepEqual(await resultStatus.boundingBox(), statusBefore);
  assert.deepEqual(await closeOutput.boundingBox(), closeBefore);
  await closeOutput.press("Home");
  assert.equal(await outputBody.evaluate((body) => body.scrollTop), 0);
  await closeOutput.press("ArrowDown");
  assert.equal(await outputBody.evaluate((body) => body.scrollTop), 22);
  await closeOutput.press("ArrowUp");
  assert.equal(await outputBody.evaluate((body) => body.scrollTop), 0);
  await closeOutput.press("PageDown");
  assert(await outputBody.evaluate((body) => body.scrollTop > 0));
  assert(await closeOutput.evaluate((node) => node === document.activeElement));
  await result.getByRole("button", { name: "Close", exact: true }).click();
  await page.waitForFunction(() => {
    const active = document.activeElement;
    return active?.matches("#pinned-widgets .widget-strip-compact") &&
      active.getAttribute("aria-label") === "Details for Team health";
  });
  await page.setViewportSize({ width: 1100, height: 720 });
  await page.route("**/api/v2/actions/widget.activate", (route) => route.fulfill({ json: {
    result: rpc("WidgetAction", { OpenUrl: "https://example.test/report" }), cursor: fixture.cursor,
  } }), { times: 1 });
  await action.press("Enter");
  await result.getByRole("link", { name: "Open https://example.test/report" }).waitFor();
  assert.equal(await resultStatus.count(), 0, "a link action must not inherit the previous result status");
  await closeOutput.press("Enter");
  const { widget } = calls.find(({ request }) => request.action === "widget.create").request;
  assert.equal(widget.template, "health");
  const direct = calls.find(({ request }) => request.action === "widget.invoke").request;
  const { cols, rows, ...activation } = calls.find(({ request }) => request.action === "widget.activate").request;
  assert.deepEqual(direct, {
    action: "widget.invoke", workspace_id: fixture.workspace, widget: widget.id, revision: 5, action_id: "other",
  });
  assert.deepEqual(activation, { ...direct, action: "widget.activate", action_id: "visible" });
  assert(Number.isInteger(cols) && Number.isInteger(rows));
});
