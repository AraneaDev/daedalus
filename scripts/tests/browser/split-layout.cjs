const assert = require("node:assert/strict");
const { join } = require("node:path");
const { test } = require("node:test");
const { afterBrowserReply, fixture, poll, replacementPane, row, rpc, secondPane, spawnedPane, start, userWorkspace } = require("./fixture.cjs");

test("switching theme updates adaptive text contrast in both terminal surfaces", async (t) => {
  const { page } = await start(t, userWorkspace, async (page, state) => {
    await page.emulateMedia({ colorScheme: "dark" });
    const output = row("Contrast in both terminals", 0, 12);
    for (const cell of output.cells) cell.bg = { Rgb: [39, 51, 68] };
    state.copyRows = [output];
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  const focusInk = page.locator("#screen [data-adaptive-ink]").first();
  const splitInk = page.locator("#split-terminals .split-pane pre [data-adaptive-ink]").first();
  await focusInk.waitFor();
  await splitInk.waitFor();
  const color = (ink) => ink.evaluate((node) => getComputedStyle(node).color);
  assert.equal(await color(splitInk), await color(focusInk));
  await page.getByRole("button", { name: "Switch to light theme", exact: true }).click();
  assert.equal(await color(focusInk), "rgb(255, 255, 255)");
  assert.equal(await color(splitInk), await color(focusInk));
});

test("terminal chrome matches focused and split indicators and uses saved passive pane labels", async (t) => {
  const workspace = {
    ...userWorkspace,
    panes: [userWorkspace.panes[0], { ...userWorkspace.panes[1], status: "busy" }],
  };
  const { page, state } = await start(t, workspace, async (page) => {
    await page.route("**/api/v2/actions/settings.get", async (route) => {
      const response = await route.fetch();
      const body = await response.json();
      body.result.value.Workbench.document.pane_widgets = { runner: { label: "Workspace checks" } };
      await route.fulfill({ response, json: body });
    });
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  const capture = page.locator("#terminal-capture");
  const tab = page.locator('#terminals button[aria-current="true"]');
  const header = page.locator(".terminal-header");
  await capture.focus();
  assert.equal(await tab.evaluate((node) => getComputedStyle(node.parentElement, "::after").height), "2px");
  assert.equal(await header.evaluate((node) => getComputedStyle(node, "::before").opacity), "0");
  assert.deepEqual(await tab.evaluate((node) => {
    const style = getComputedStyle(node);
    return [node.parentElement.offsetWidth, node.offsetHeight, style.fontSize, style.color];
  }), [146, 29, "14px", "rgb(0, 116, 74)"]);
  assert.equal(await capture.evaluate((node) => getComputedStyle(node.parentElement).paddingLeft), "5px");
  assert(await page.getByTestId("terminal-" + secondPane).evaluate((node) =>
    node.parentElement.getBoundingClientRect().right <= node.closest("#terminals").getBoundingClientRect().right));

  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  const passive = page.getByRole("region", { name: "Workspace checks terminal" });
  await passive.getByRole("button", { name: "Focus Workspace checks terminal" }).waitFor();
  assert.equal(await passive.locator("header").innerText(), "Workspace checks\n· Running");
  await capture.focus();
  assert.equal(await header.evaluate((node) => getComputedStyle(node, "::before").opacity), "1");
  assert.equal(await tab.evaluate((node) => getComputedStyle(node.parentElement, "::after").content), "none");
  assert.equal(await tab.evaluate((node) => getComputedStyle(node.parentElement).boxShadow), "none");
  await page.getByRole("button", { name: "Find", exact: true }).focus();
  assert.equal(await header.evaluate((node) => getComputedStyle(node, "::before").opacity), "1");
  await page.emulateMedia({ forcedColors: "active" });
  assert.equal(await tab.evaluate((node) => getComputedStyle(node.parentElement).outlineStyle), "solid");
  await page.emulateMedia({ forcedColors: "none" });
  const viewportBorder = await capture.evaluate((node) => getComputedStyle(node.parentElement).borderInlineStartWidth);
  assert.equal(viewportBorder, "0px");

  await page.getByRole("button", { name: "Focus terminal", exact: true }).click();
  await page.evaluate((id) => setPane(id), secondPane);
  await page.setViewportSize({ width: 320, height: 720 });
  const runnerTab = page.getByTestId("terminal-" + secondPane);
  await page.waitForFunction((node) => {
    const target = node.parentElement.getBoundingClientRect();
    const strip = node.closest("#terminals").getBoundingClientRect();
    return target.height >= 44 && target.left >= strip.left && target.right <= strip.right + 1;
  }, await runnerTab.elementHandle());
  const narrowHeader = await header.boundingBox();
  const narrowTab = await runnerTab.boundingBox();
  const narrowToolbar = await page.locator("#terminal-actions").boundingBox();
  assert(narrowToolbar.y >= narrowTab.y + narrowTab.height);
  assert(narrowHeader.height <= 112, JSON.stringify(narrowHeader));
  assert(await runnerTab.locator(".terminal-tab-name").evaluate((name) => name.scrollWidth <= name.clientWidth));
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  const tabStrip = page.locator("#terminals");
  await tabStrip.evaluate((node) => { node.scrollLeft = 0; });
  state.workspace.panes[1] = { ...state.workspace.panes[1], status: "idle" };
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await tabStrip.evaluate((node) => node.scrollLeft), 0);
  await page.evaluate(() => {
    const history = document.getElementById("terminal-history");
    history.textContent = "[SCROLL -4]";
    history.hidden = false;
  });
  assert((await tabStrip.boundingBox()).width >= 44);
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
});

test("split Agent headers show the status of their own session without moving focus", async (t) => {
  const [mainAgent, runner] = userWorkspace.panes;
  const agent = { ...mainAgent, session_name: "Primary agent", agent_state: "waiting_for_approval" };
  const other = { ...agent, id: "ab123457-0000-4000-8000-000000000001", session_name: "Review agent", agent_state: "thinking" };
  const workspace = { ...userWorkspace, panes: [agent, runner, other] };
  const { page, state } = await start(t, workspace);
  await page.setViewportSize({ width: 1440, height: 900 });
  const capture = page.getByRole("textbox", { name: "Interactive terminal" });
  const activeStatus = page.locator("#terminal-agent-status");
  await capture.waitFor();
  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  await activeStatus.waitFor({ timeout: 5000 });
  assert.equal(await activeStatus.textContent(), "Approval");
  await page.setViewportSize({ width: 320, height: 720 });
  const tabs = page.locator("#terminals");
  const [strip, approval] = await Promise.all([tabs.boundingBox(), activeStatus.boundingBox()]);
  assert(approval.x >= strip.x + strip.width + 8, "Approval needs space beside the scrolling tabs");
  assert.equal(await activeStatus.evaluate((node) => getComputedStyle(node).backgroundColor), "rgba(0, 0, 0, 0)");
  const runnerTab = page.getByTestId("terminal-" + runner.id);
  await runnerTab.scrollIntoViewIfNeeded();
  assert(await runnerTab.evaluate((node) => {
    const strip = node.closest("#terminals").getBoundingClientRect();
    const tab = node.getBoundingClientRect();
    return tab.left >= strip.left && tab.right <= strip.right;
  }));
  await page.setViewportSize({ width: 1440, height: 900 });
  await capture.focus();
  assert.match(await capture.getAttribute("aria-describedby"), /terminal-agent-status/);
  state.workspace.panes = [{ ...agent, agent_state: "idle" }, runner, other];
  await page.evaluate(() => refreshWorkspace(true));
  await activeStatus.getByText("Idle", { exact: true }).waitFor();
  assert(await capture.evaluate((node) => node === document.activeElement));
  await page.getByTestId("terminal-" + runner.id).press("Enter");
  assert.equal(await activeStatus.isVisible(), false);
  const passiveStatus = (name) => page.getByRole("region", { name: name + " terminal", exact: true }).locator(".terminal-agent-status");
  await passiveStatus("Primary agent").getByText("Idle", { exact: true }).waitFor();
  await passiveStatus("Review agent").getByText("Thinking", { exact: true }).waitFor();
  await page.getByTestId("terminal-" + other.id).press("Enter");
  await page.setViewportSize({ width: 320, height: 720 });
  await activeStatus.getByText("Thinking", { exact: true }).waitFor();
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  const add = page.getByRole("button", { name: "Add agent", exact: true });
  assert((await add.boundingBox()).height >= 44);
  state.workspace.panes[2] = { ...other, status: { exited: { code: 1 } }, agent_state: "error" };
  await page.evaluate(() => refreshWorkspace(true));
  await activeStatus.getByText("Error", { exact: true }).waitFor();
  await page.getByRole("button", { name: "Focus terminal", exact: true }).press("Enter");
  assert.equal(await activeStatus.isVisible(), false);
});

test("narrow passive Agent panes keep Approval and Add agent visible together", async (t) => {
  const [agent, runner] = userWorkspace.panes;
  const agentPane = { ...agent, session_name: "Primary agent", agent_state: "waiting_for_approval" };
  const { page } = await start(t, { ...userWorkspace, panes: [agentPane, runner] }, (_, state) => {
    state.settings.document.layout = { split_view: true, splits: { column: 215 } };
  });
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  await page.setViewportSize({ width: 930, height: 900 });
  const tabs = page.locator("#terminals");
  await tabs.getByRole("button", { name: "Runner", exact: true }).press("Enter");
  const agentCard = page.getByRole("region", { name: "Primary agent terminal", exact: true });
  const approval = agentCard.getByText("Approval", { exact: true });
  const add = agentCard.getByRole("button", { name: "Add agent", exact: true });
  await approval.waitFor();
  await agentCard.scrollIntoViewIfNeeded();
  const geometry = await add.evaluate((node) => {
    const button = node.getBoundingClientRect();
    const card = node.closest(".split-pane");
    const box = card.getBoundingClientRect();
    const hit = document.elementFromPoint(button.x + button.width / 2, button.y + button.height / 2);
    return {
      card: Math.round(box.width), buttonWidth: Math.round(button.width), buttonHeight: Math.round(button.height),
      overflow: Math.max(card.scrollWidth - card.clientWidth, Math.ceil(button.right - box.right)),
      hit: node.contains(hit),
    };
  });
  assert(geometry.card < 220 && geometry.overflow === 0 && geometry.hit
    && geometry.buttonWidth >= 44 && geometry.buttonHeight >= 44, JSON.stringify(geometry));
  await add.click();
  await page.getByRole("dialog", { name: "Add agent" }).waitFor();
});

test("narrow split panes wrap the toolbar and preserve the selected terminal tab", async (t) => {
  const { page } = await start(t);
  await page.setViewportSize({ width: 900, height: 900 });
  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  const passive = page.getByRole("complementary", { name: "Other terminals" });
  await passive.getByRole("button", { name: "Focus Runner terminal" }).click();
  const tabs = page.locator("#terminals");
  const selected = tabs.locator('button[aria-current="true"]');
  const tools = page.locator("#terminal-actions");
  await selected.waitFor();
  assert((await tabs.boundingBox()).width >= 100);
  assert((await tools.boundingBox()).y >= (await tabs.boundingBox()).y + (await tabs.boundingBox()).height);
  await page.setViewportSize({ width: 320, height: 720 });
  const find = page.getByRole("button", { name: "Find", exact: true });
  const findBounds = await find.boundingBox();
  assert(findBounds.width >= 44 && findBounds.height >= 44);
  assert(await selected.isVisible());
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
});

test("split layout and font preference survive a reload and passive panes stay passive", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.copyRows = [row("reports/plot.png", 0, 12)];
  });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.getByRole("heading", { name: userWorkspace.name }).waitFor();
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByLabel("Split terminal view").check();
  await settings.getByRole("button", { name: "Save shared settings" }).click();
  await settings.getByText("Shared settings saved.").waitFor();
  await settings.getByRole("button", { name: "Preferences", exact: true }).click();
  await settings.getByRole("slider", { name: "Terminal font size" }).press("End");
  assert.equal(await settings.getByRole("slider", { name: "Terminal font size" }).inputValue(), "32");
  await settings.getByRole("button", { name: "Close", exact: true }).click();
  const divider = page.getByRole("separator", { name: "Terminal column width" });
  await divider.press("ArrowRight");
  await poll(() => calls.some(({ request }) => request.action === "settings.update" && request.scope === "layout"));
  const layout = calls.find(({ request }) => request.scope === "layout").request;
  assert.equal(layout.document.layout.splits.column, 575);
  const secondary = page.getByRole("complementary", { name: "Other terminals" });
  await secondary.getByText("reports/plot.png", { exact: false }).waitFor();
  const panelSizes = () => page.evaluate(() => {
    const cell = document.getElementById("terminal-measure").getBoundingClientRect();
    const capacity = (panel) => {
      const css = getComputedStyle(panel);
      const cols = Math.floor((panel.clientWidth - parseFloat(css.paddingLeft) - parseFloat(css.paddingRight)) / cell.width);
      const rows = Math.floor((panel.clientHeight - parseFloat(css.paddingTop) - parseFloat(css.paddingBottom)) / cell.height);
      return cols + " × " + rows;
    };
    return [capacity(document.getElementById("terminal-viewport")),
      capacity(document.querySelector("#split-terminals .split-pane pre"))];
  });
  const expectPanelSizes = async () => {
    const [active, passive] = await panelSizes();
    assert.notEqual(active, "24 × 4");
    assert.notEqual(passive, "24 × 4");
    await page.waitForFunction(([active, passive]) => document.getElementById("terminal-meta").textContent.split(" · ")[0] === active &&
      document.querySelector("#split-terminals .split-pane footer").textContent === passive, [active, passive]);
    return [active, passive];
  };
  const initialSizes = await expectPanelSizes();
  const captures = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (captures) await page.screenshot({ path: join(captures, "browser-terminal-capacity-wide.png") });
  await page.setViewportSize({ width: 1200, height: 760 });
  assert.notDeepEqual(await expectPanelSizes(), initialSizes);
  if (captures) await page.screenshot({ path: join(captures, "browser-terminal-capacity-resized.png") });
  await page.locator('#screen a[data-preview-image="reports/plot.png"]').first().press("Enter");
  await page.locator("#image-peek").waitFor();
  await page.setViewportSize({ width: 1100, height: 700 });
  const [, passiveWhilePreviewing] = await panelSizes();
  assert.match(passiveWhilePreviewing, /^\d+ × \d+$/);
  await page.waitForFunction((size) =>
    document.querySelector("#split-terminals .split-pane footer").textContent === size, passiveWhilePreviewing);
  assert(!calls.some(({ request }) => request.action === "terminal.resize"));
  await page.reload();
  await divider.waitFor();
  assert.equal(await divider.getAttribute("aria-valuenow"), "57.5");
  assert.equal(await page.locator("#terminal-viewport").evaluate((node) => getComputedStyle(node).fontSize), "32px");
  await page.setViewportSize({ width: 320, height: 720 });
  await divider.waitFor({ state: "hidden" });
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
});

test("split dividers share desktop precision and preserve focus when panes stack", async (t) => {
  const { page, state, calls } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.layout = { split_view: true, splits: { column: 172, right_row: 532, upper: 400, lower: 700 } };
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  const column = page.getByRole("separator", { name: "Terminal column width" });
  const right = page.getByRole("separator", { name: "Service and Runner heights" });
  await column.waitFor();
  assert.equal(await column.getAttribute("aria-valuenow"), "17.2");
  assert.equal(await column.getAttribute("aria-valuemin"), "15");
  await right.press("ArrowDown");
  await poll(() => state.settings.document.layout.splits.right_row === 557);
  assert.equal(state.settings.document.layout.splits.column, 172);
  const writes = calls.filter(({ request }) => request.action === "settings.update" && request.scope === "layout");
  assert.equal(writes.at(-1).request.document.layout.splits.upper, 400);
  await page.setViewportSize({ width: 320, height: 720 });
  const lower = page.getByRole("separator", { name: "Runner divider" });
  const upper = page.getByRole("separator", { name: "Agent height" });
  await lower.waitFor();
  assert(await lower.evaluate((node) => node === document.activeElement));
  assert.equal(await upper.getAttribute("aria-valuemax"), "60");
  await upper.press("End");
  await poll(() => state.settings.document.layout.splits.upper === 600);
  assert.equal(await lower.getAttribute("aria-valuemin"), "70");
  await lower.scrollIntoViewIfNeeded();
  const grip = await lower.boundingBox();
  await page.mouse.move(grip.x + grip.width / 2, grip.y + grip.height / 2);
  await page.mouse.down();
  await page.mouse.move(grip.x + grip.width / 2, grip.y + grip.height / 2 + 28);
  await page.mouse.up();
  await poll(() => state.settings.document.layout.splits.lower > 700);
  const saved = state.settings.document.layout.splits.lower;
  await page.reload();
  await lower.waitFor();
  assert.equal(await lower.getAttribute("aria-valuenow"), String(saved / 10));
  await page.setViewportSize({ width: 790, height: 900 });
  await lower.focus();
  await page.evaluate(() => setWorkspaceRail(false));
  await right.waitFor();
  assert(await right.evaluate((node) => node === document.activeElement));
});

test("coarse split divider grabs outside its gutter without a jump", async (t) => {
  const { page, state } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.layout = { split_view: true, splits: { upper: 350, lower: 700 } };
  });
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  await page.setViewportSize({ width: 320, height: 720 });
  const divider = page.getByRole("separator", { name: "Agent height" });
  await divider.waitFor();
  await divider.scrollIntoViewIfNeeded();
  const box = await divider.boundingBox();
  assert.equal(box.height, 8);
  const x = Math.round(box.x + box.width / 2);
  const y = Math.round(box.y + box.height / 2 + 15);
  assert.equal(await page.evaluate(({ x, y }) => document.elementFromPoint(x, y)?.id, { x, y }), "terminal-divider");
  await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y }] });
  assert.equal(await divider.getAttribute("aria-valuenow"), "35");
  await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x, y: y + 24 }] });
  await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  await poll(() => state.settings.document.layout.splits.upper > 350);
  assert.equal(state.settings.document.layout.splits.lower, 700);
});

test("queued split divider edits use the newest shared layout", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let waiting = false;
  const { page, state, calls } = await start(t, userWorkspace, async (page, state) => {
    state.settings.document.layout = { split_view: true, splits: { column: 540, right_row: 500, future_split: 330 } };
    await page.route("**/api/v2/actions/settings.update", async (route) => {
      if (waiting) return route.continue();
      const response = await route.fetch();
      waiting = true;
      await held;
      await route.fulfill({ response });
    });
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  const column = page.getByRole("separator", { name: "Terminal column width" });
  const row = page.getByRole("separator", { name: "Service and Runner heights" });
  await row.press("ArrowDown");
  await poll(() => waiting);
  await column.press("ArrowRight");
  assert.equal(await column.getAttribute("aria-valuenow"), "56.5");
  await page.setViewportSize({ width: 320, height: 720 });
  const upper = page.getByRole("separator", { name: "Agent height" });
  const lower = page.getByRole("separator", { name: "Runner divider" });
  await upper.press("End");
  await lower.press("End");
  await upper.press("End");
  assert.equal(await upper.getAttribute("aria-valuenow"), "80");
  assert.equal(calls.filter(({ request }) => request.scope === "layout").length, 1);
  const current = structuredClone(state.settings);
  current.revision++;
  Object.assign(current.document.layout.splits, { right_row: 630, future_split: 701 });
  state.settings = current;
  await page.evaluate(({ workspace, current }) => recordSettings(workspace, current), { workspace: fixture.workspace, current });
  release();
  await poll(() => state.settings.document.layout.splits.column === 565);
  assert.deepEqual(state.settings.document.layout.splits,
    { column: 565, right_row: 630, future_split: 701, upper: 800, lower: 900 });
  await upper.press("End");
  assert.equal(calls.filter(({ request }) => request.scope === "layout").length, 2);
});

test("opening Agent Board cancels an active split divider drag", async (t) => {
  const { page, state, calls } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.layout = { split_view: true, splits: { column: 550 } };
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  const divider = page.getByRole("separator", { name: "Terminal column width" });
  await divider.waitFor();
  const grip = await divider.boundingBox();
  const x = grip.x + grip.width / 2;
  const y = grip.y + grip.height / 2;
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x + 40, y);
  assert.notEqual(await divider.getAttribute("aria-valuenow"), "55");
  await page.getByRole("button", { name: "Agent Board", exact: true }).press("Enter");
  await page.mouse.move(x + 80, y);
  await page.mouse.up();
  await page.locator("#workspace-views").getByRole("button", { name: "Terminals", exact: true }).click();
  await page.waitForFunction(() => document.getElementById("terminal-divider").getAttribute("aria-valuenow") === "55");
  assert.equal(state.settings.document.layout.splits.column, 550);
  assert(!calls.some(({ request }) => request.scope === "layout"));
});

test("split divider geometry and writes stay with their workspace during a conflict", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const secondId = "77777777-7777-4777-8777-777777777777";
  const second = {
    ...userWorkspace, id: secondId, name: "Other workspace",
    panes: [spawnedPane, replacementPane].map((id, i) => ({ ...userWorkspace.panes[i], id, workspace_id: secondId })),
  };
  const columns = new Map([[fixture.workspace, 600], [secondId, 700]]);
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    state.workspaces = [userWorkspace, second];
    await page.route("**/api/v2/actions/settings.get", async (route) => {
      const request = route.request().postDataJSON().request;
      const response = await route.fetch();
      const body = await response.json();
      const layout = body.result.value.Workbench.document.layout;
      Object.assign(layout, { split_view: true, splits: { column: columns.get(request.workspace_id) } });
      await route.fulfill({ response, json: body });
    });
    await page.route("**/api/v2/actions/settings.update", async (route) => {
      const request = route.request().postDataJSON().request;
      if (request.workspace_id === secondId) {
        columns.set(secondId, request.document.layout.splits.column);
        await route.fulfill({ json: { result: rpc("Workbench", {
          revision: request.revision + 1, document: request.document,
        }), cursor: fixture.cursor } });
        return;
      }
      const response = await route.fetch();
      const body = await response.json();
      const document = { ...request.document, layout: { split_view: true, splits: { column: 650 } } };
      body.result = rpc("WorkbenchConflict", { revision: 4, document });
      await held;
      columns.set(fixture.workspace, 650);
      await route.fulfill({ response, json: body });
    });
  });
  const divider = page.getByRole("separator", { name: "Terminal column width" });
  const width = (percent) => page.waitForFunction((value) =>
    document.querySelector("#terminal-divider").getAttribute("aria-valuenow") === value, String(percent));
  await page.setViewportSize({ width: 1440, height: 900 });
  await divider.waitFor();
  await width(60);
  await divider.press("ArrowRight");
  await width(62.5);
  await poll(() => calls.some(({ request }) => request.action === "settings.update" && request.workspace_id === fixture.workspace));

  await page.getByTestId("workspace-" + secondId).click();
  await page.getByRole("heading", { name: second.name, exact: true }).waitFor();
  await divider.waitFor();
  assert.equal(await divider.getAttribute("aria-valuenow"), "70");
  const saved = page.waitForResponse((response) => response.url().endsWith("/settings.update") &&
    response.request().postDataJSON().request.workspace_id === secondId);
  await divider.press("ArrowRight");
  const result = await saved;
  assert.equal(result.request().postDataJSON().request.document.layout.splits.column, 725);
  assert.equal(await divider.getAttribute("aria-valuenow"), "72.5");

  const conflict = page.waitForResponse((response) => response.url().endsWith("/settings.update") &&
    response.request().postDataJSON().request.workspace_id === fixture.workspace);
  release();
  await afterBrowserReply(page, await conflict);
  assert.equal(await divider.getAttribute("aria-valuenow"), "72.5");
  assert(!await page.locator("#status").textContent());
  await page.getByTestId("workspace-" + fixture.workspace).click();
  await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
  await width(65);
});

test("side panels persist by assignment, route input to three agents and restore Runner independently", async (t) => {
  const [lead, runner] = userWorkspace.panes;
  const assignments = ["review", "test"].map((id) => ({ id, name: "Saved " + id, role: "agent", argv: ["sh"] }));
  const review = { ...lead, id: spawnedPane, assignment_id: "review", session_name: "Old name", agent_state: "thinking" };
  const testAgent = { ...lead, id: replacementPane, assignment_id: "test", session_name: "Review", agent_state: "blocked" };
  const panes = [lead, review, testAgent, { ...runner, status: "busy" }];
  const { page, state, calls } = await start(t, { ...userWorkspace, panes }, (_, state) => {
    state.settings.document.assignments = assignments;
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const open = async () => {
    await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
    await settings.locator("#settings-save:enabled").waitFor();
  };
  const upper = settings.getByLabel("Upper panel");
  const lower = settings.getByLabel("Lower panel");
  const save = settings.getByRole("button", { name: "Save shared settings" });
  const closeSaved = async () => {
    await settings.getByText("Shared settings saved.").waitFor();
    await settings.getByRole("button", { name: "Close", exact: true }).click();
  };
  await open();
  await settings.getByLabel("Split terminal view").check();
  await upper.selectOption("review");
  await lower.selectOption("review");
  await save.click();
  await settings.getByText(/Choose different presets/).waitFor();
  assert(!calls.some(({ request }) => request.action === "settings.update"));
  await lower.selectOption("test");
  await save.click();
  await closeSaved();
  assert.equal(state.settings.document.layout.upper_preset, "review");
  assert.equal(state.settings.document.layout.lower_preset, "test");
  assert(!calls.some(({ request }) => ["terminal.close", "terminal.spawn", "setup.save_and_launch"].includes(request.action)));
  await page.reload();
  const layout = page.locator("#terminal-layout");
  const card = (id) => page.locator('#split-terminals [data-pane="' + id + '"]');
  await card(review.id).getByText("Thinking").waitFor();
  await card(testAgent.id).getByText("Blocked").waitFor();
  assert.equal(await card(review.id).getAttribute("data-slot"), "service");
  assert.equal(await card(testAgent.id).getAttribute("data-slot"), "runner");
  assert.equal(await card(runner.id).getAttribute("data-slot"), null);
  const writes = () => calls.filter(({ request }) => request.action === "terminal.input")
    .map(({ request }) => [request.pane_id, request.text]);
  for (const [pane, key, slot] of [[review, "a", "service"], [testAgent, "b", "runner"], [lead, "c", "agent"]]) {
    const position = await card(pane.id).boundingBox();
    await card(pane.id).locator(".split-pane-focus").press("Enter");
    assert.equal(await layout.getAttribute("data-active-role"), "agent");
    assert.equal(await layout.getAttribute("data-active-slot"), slot);
    const active = await page.locator("#terminal-area").boundingBox();
    assert.equal(active.x, position.x);
    assert.equal(active.y, position.y);
    assert.equal(await page.evaluate(() => document.activeElement.id), "terminal-capture");
    await page.keyboard.press(key);
    await poll(() => writes().some(([id, text]) => id === pane.id && text === key));
  }
  assert.deepEqual(writes(), [[review.id, "a"], [testAgent.id, "b"], [lead.id, "c"]]);
  await page.getByTestId("terminal-" + runner.id).press("Enter");
  assert.equal(await layout.getAttribute("data-active-role"), "runner");
  assert.equal(await layout.getAttribute("data-active-slot"), "agent");
  assert.equal(await card(review.id).getAttribute("data-slot"), "service");
  assert.equal(await card(testAgent.id).getAttribute("data-slot"), "runner");
  await open();
  await lower.selectOption("");
  assert.equal(await upper.inputValue(), "review");
  await save.click();
  await closeSaved();
  assert.equal(Object.hasOwn(state.settings.document.layout, "lower_preset"), false);
  assert.equal(await layout.getAttribute("data-active-slot"), "runner");
  await page.getByRole("button", { name: "Terminal actions" }).click();
  await page.getByRole("button", { name: "Inspect runner failure" }).click();
  const dialog = page.getByRole("dialog", { name: "Runner failure" });
  await dialog.getByLabel("Send to agent").selectOption(review.id);
  await dialog.getByRole("button", { name: "Forward failure" }).click();
  await dialog.waitFor({ state: "hidden" });
  assert.deepEqual(calls.filter(({ request }) => request.action === "terminal.forward_failure")
    .map(({ request }) => [request.runner_pane_id, request.agent_pane_id]), [[runner.id, review.id]]);
  assert.equal(await layout.getAttribute("data-active-slot"), "service");
});

test("missing and unlaunched side presets never select similarly named terminals", async (t) => {
  const [agent, runner] = userWorkspace.panes;
  const panes = [agent, { ...runner, session_name: "Checks", assignment_id: "removed" }];
  const { page } = await start(t, { ...userWorkspace, panes }, (_, state) => {
    state.settings.document.layout = { split_view: true, splits: {}, upper_preset: "checks", lower_preset: "removed" };
    state.settings.document.assignments = [{ id: "checks", role: "runner", name: "Checks", argv: ["sh"] }];
  });
  await page.getByRole("region", { name: "Upper panel" }).getByText(/Start Checks with Save & launch/).waitFor();
  await page.getByRole("region", { name: "Lower panel" }).getByText(/Missing preset/).waitFor();
  await page.locator("#split-extras .split-pane-focus").click();
  assert.equal(await page.locator("#pane-id").textContent(), runner.id);
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const lower = page.getByLabel("Lower panel", { exact: true }).and(page.locator("select"));
  // The dialog opens before the shared draft and its preset options arrive.
  await page.locator("#settings-save:enabled").waitFor();
  assert.equal(await lower.inputValue(), "removed");
  assert.match(await lower.locator("option:checked").textContent(), /Missing preset/);
});

test("two Service presets share widget settings and keep separate pane identities", async (t) => {
  const [lead, runner] = userWorkspace.panes;
  const services = ["API", "Proxy"].map((name, index) => ({
    ...runner, role: "service", assignment_id: name, id: [spawnedPane, replacementPane][index], session_name: name,
  }));
  let closed;
  const { page, calls } = await start(t, { ...userWorkspace, panes: [lead, ...services, runner] }, async (page, state) => {
    await page.route("**/api/v2/actions/terminal.close", async (route) => {
      closed = route.request().postDataJSON().request.pane_id;
      state.workspace.panes = state.workspace.panes.filter(({ id }) => id !== closed);
      await route.fulfill({ json: { cursor: fixture.cursor, result: { type: "rpc", value: "Ok" } } });
    });
    state.settings.document.layout = { split_view: true, splits: {}, upper_preset: "Proxy", lower_preset: "API" };
    state.settings.document.assignments = services.map(({ assignment_id: id }) => ({ id, name: id, role: "service", argv: ["sh"] }));
    state.settings.document.pane_widgets = { service: { label: "Server" }, runner: { label: "Checks" } };
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  const api = page.getByRole("button", { name: "Focus Server · API terminal" });
  await page.getByRole("button", { name: "Focus Server · Proxy terminal" }).waitFor();
  await api.press("Enter");
  await page.locator("#pane-widget-summary").getByText("Server · Idle").waitFor();
  const layout = page.locator("#terminal-layout");
  assert.equal(await layout.getAttribute("data-active-role"), "service");
  assert.equal(await layout.getAttribute("data-active-slot"), "runner");
  assert.equal(await page.locator("#pane-id").textContent(), spawnedPane);
  await page.getByRole("button", { name: "Take control of size" }).click();
  await poll(() => calls.some(({ request }) => request.action === "terminal.resize"));
  assert.equal(calls.find(({ request }) => request.action === "terminal.resize").request.pane_id, spawnedPane);
  await page.getByRole("button", { name: "Find", exact: true }).click();
  const query = page.getByLabel("Find terminal text");
  await query.fill("earlier");
  await query.press("Enter");
  await poll(() => calls.some(({ request }) => request.action === "terminal.search"));
  assert.equal(calls.find(({ request }) => request.action === "terminal.search").request.pane_id, spawnedPane);
  await query.press("Escape");
  await page.keyboard.press("Control+Shift+X");
  await page.getByRole("dialog", { name: "Close terminal?" }).getByRole("button", { name: "Close terminal" }).click();
  await page.getByRole("region", { name: "Lower panel" }).getByText(/Start API/).waitFor();
  assert.equal(closed, spawnedPane);
  assert.equal(await page.locator('#split-terminals [data-slot="service"]').getAttribute("data-pane"), replacementPane);
});
