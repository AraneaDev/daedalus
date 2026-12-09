const assert = require("node:assert/strict");
const { join } = require("node:path");
const { test } = require("node:test");
const { afterBrowserReply, fixture, poll, replacementPane, secondPane, start, userWorkspace } = require("./fixture.cjs");
const { assertResponsiveBoardFields, refreshAttentionFixture } = require("./board-fixture.cjs");

test("Workbench buttons inherit a shared size, icon, and keyboard focus", async (t) => {
  const { page } = await start(t);
  const metrics = await page.evaluate(() => {
    const button = document.createElement("button");
    button.append("Default button");
    document.body.append(button);
    button.focus();
    const style = getComputedStyle(button);
    const result = {
      height: button.offsetHeight, icon: getComputedStyle(button, "::before").maskImage,
      focus: style.boxShadow, outline: style.outlineStyle,
    };
    button.remove();
    return result;
  });
  assert.equal(metrics.height, 29);
  assert(metrics.icon.includes("/workbench-icons/chevron-right.svg"));
  assert.equal(metrics.outline, "none");
  assert.notEqual(metrics.focus, "none");
});

test("Agent Board control boundaries meet contrast in both themes", async (t) => {
  const { page, state } = await start(t);
  state.board.participants = [{ name: "lead", pane: fixture.pane, online: true }];
  state.board.orchestrator = "lead";
  state.board.tasks = [{
    id: "88888888-8888-4888-8888-888888888888", from: "lead", to: "lead",
    goal: "Review output", done_when: "Record the verdict", artifacts: [], claimed: true,
  }];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const filter = board.getByLabel("Standalone tasks for");
  const task = board.getByRole("button", { name: "Review output", exact: true });
  const participants = board.getByRole("button", { name: "Participants", exact: true });
  const assertContrast = async (control) => {
    const ratio = await control.evaluate((node) => {
      const luminance = (color) => {
        const channels = color.match(/\d+/g).slice(0, 3).map((value) => {
          const channel = Number(value) / 255;
          return channel <= .04045 ? channel / 12.92 : ((channel + .055) / 1.055) ** 2.4;
        });
        return .2126 * channels[0] + .7152 * channels[1] + .0722 * channels[2];
      };
      const { borderTopColor, backgroundColor } = getComputedStyle(node);
      const levels = [borderTopColor, backgroundColor].map(luminance).sort((a, b) => a - b);
      return (levels[1] + .05) / (levels[0] + .05);
    });
    assert(ratio >= 3, `control boundary contrast is ${ratio.toFixed(2)}:1`);
  };
  await filter.waitFor();
  for (const colorScheme of ["dark", "light"]) {
    await page.emulateMedia({ colorScheme });
    await page.waitForFunction((theme) => document.documentElement.dataset.theme === theme, colorScheme);
    for (const control of [filter, task, participants]) await assertContrast(control);
  }
  await task.click();
  await board.getByRole("button", { name: "Report result", exact: true }).click();
  const outcome = board.locator(".board-outcome input:not(:checked) + span");
  await outcome.waitFor();
  for (const colorScheme of ["dark", "light"]) {
    await page.emulateMedia({ colorScheme });
    await page.waitForFunction((theme) => document.documentElement.dataset.theme === theme, colorScheme);
    await assertContrast(outcome);
  }
});

test("Agent Board keeps current and draft selections distinct in forced colors", async (t) => {
  const { page, state } = await start(t);
  state.board.participants = [{ name: "lead", pane: fixture.pane, online: true }];
  state.board.orchestrator = "lead";
  await page.emulateMedia({ forcedColors: "active" });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const participants = board.getByRole("button", { name: "Participants", exact: true });
  const tasks = board.getByRole("button", { name: "Tasks", exact: true });
  await participants.click();
  const policy = board.getByRole("group", { name: "Approval policy", exact: true });
  const current = policy.getByRole("button", { name: "Require approval", exact: true });
  const draft = policy.getByRole("button", { name: "Direct dispatch", exact: true });
  await draft.click();
  await page.mouse.move(0, 0);
  await page.evaluate(() => document.activeElement.blur());
  const cdp = await page.context().newCDPSession(page);
  for (const coarse of [false, true]) {
    await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: coarse });
    const border = (control) => control.evaluate((node, face) => {
      const { borderInlineStartColor, borderInlineStartStyle, borderInlineStartWidth } =
        getComputedStyle(node, face);
      return { borderInlineStartColor, borderInlineStartStyle, width: parseFloat(borderInlineStartWidth) };
    }, coarse ? "::after" : null);
    const [active, inactive, saved, unsaved] = await Promise.all(
      [participants, tasks, current, draft].map(border),
    );
    assert.notEqual(active.borderInlineStartColor, inactive.borderInlineStartColor);
    assert(active.width > inactive.width);
    assert.equal(saved.borderInlineStartColor, active.borderInlineStartColor);
    assert.equal(saved.borderInlineStartStyle, "solid");
    assert.equal(unsaved.borderInlineStartColor, active.borderInlineStartColor);
    assert.equal(unsaved.borderInlineStartStyle, "dashed");
  }
  await cdp.detach();
});

test("Agent Board buttons look compact with mouse and touch", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, state } = await start(t, workspace);
  state.board.participants = [
    { name: "away", pane: "offline-pane", online: false },
    { name: "lead", pane: fixture.pane, online: true },
  ];
  await page.setViewportSize({ width: 480, height: 640 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Participants", exact: true }).click();
  const policy = board.getByRole("group", { name: "Approval policy", exact: true });
  const required = policy.getByRole("button", { name: "Require approval", exact: true });
  const direct = policy.getByRole("button", { name: "Direct dispatch", exact: true });
  await required.waitFor();
  // The accessible name keeps the visible action and identifies its participant.
  const orchestrator = board.getByRole("button", { name: "Set orchestrator · lead", exact: true });
  await page.setViewportSize({ width: 320, height: 640 });
  const control = await orchestrator.evaluate((button) => {
    const style = getComputedStyle(button);
    const icon = getComputedStyle(button, "::before");
    const physical = button.getBoundingClientRect();
    const text = document.createRange();
    text.selectNodeContents(button);
    const label = text.getBoundingClientRect();
    return {
      icon: icon.maskImage,
      inset: style.paddingInlineStart,
      height: physical.height,
      textFits: label.right + parseFloat(style.paddingInlineEnd) <= physical.right,
      iconFits: label.left - parseFloat(icon.width) - parseFloat(style.columnGap) >= physical.left,
      singleLine: text.getClientRects().length === 1,
    };
  });
  assert(control.icon.includes("/workbench-icons/check.svg"));
  // Participant actions take the width of their label, so they keep the full 12px inset.
  assert.equal(control.inset, "12px");
  assert.equal(control.height, 29);
  assert(control.textFits && control.iconFits && control.singleLine, JSON.stringify(control));
  await page.setViewportSize({ width: 480, height: 640 });

  await direct.press("Enter");
  const controls = [required, direct, policy.getByRole("button", { name: "Save approval mode" }),
    board.getByRole("button", { name: "Register participant · Agent 2", exact: true }),
    board.getByRole("button", { name: "Open inbox · lead", exact: true }),
    board.getByRole("button", { name: "Tasks · 0 for lead", exact: true }),
    board.getByRole("button", { name: "Reconnect participant · away", exact: true }),
    board.getByRole("button", { name: "Remove participant lead", exact: true }),
    orchestrator, board.getByRole("button", { name: "Open terminal · lead", exact: true })];
  const [requiredBox, directBox] = await Promise.all([required.boundingBox(), direct.boundingBox()]);
  assert(requiredBox.width <= 136 && directBox.width <= 136);
  assert.deepEqual(await Promise.all(controls.map(async (button) => (await button.boundingBox()).height)),
    controls.map(() => 29));
  const expectedIcons = [[required, "check"], [direct, "forward"], [controls[3], "add"],
    [controls[4], "chevron-right"], [controls[5], "tasks"], [controls[6], "refresh"]];
  for (const [control, icon] of expectedIcons) {
    assert(await control.evaluate((button, glyph) =>
      getComputedStyle(button, "::before").maskImage.includes(`/workbench-icons/${glyph}.svg`), icon));
  }
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.screenshot({ path: join(capture, "browser-agent-board-compact-actions.png") });
  }
  await controls[3].press("Enter");
  const editor = board.getByRole("region", { name: "Register participant", exact: true });
  const register = editor.getByRole("button", { name: "Register participant", exact: true });
  const cancel = editor.getByRole("button", { name: "Cancel", exact: true });
  const boardControls = board.getByRole("button", { name: "Board controls", exact: true });
  for (const control of [register, cancel, boardControls]) assert.equal((await control.boundingBox()).height, 29);
  assert.equal((await boardControls.boundingBox()).width, 36);
  if (capture) {
    await editor.getByLabel("Participant name").fill("review-worker");
    await page.screenshot({ path: join(capture, "browser-agent-board-compact-editor-actions.png") });
  }
  await cancel.press("Enter");
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  await page.waitForFunction(() => matchMedia("(pointer: coarse)").matches);
  const assertCompactOnTouch = async (control) => {
    const { target, surface, outline, background } = await control.evaluate((button) => {
      const style = getComputedStyle(button);
      return { target: button.getBoundingClientRect().height, surface: getComputedStyle(button, "::after").height,
        outline: style.outlineStyle, background: style.backgroundColor };
    });
    assert(target >= 44 && parseFloat(surface) >= 26 && parseFloat(surface) <= 29);
    assert.deepEqual([outline, background], ["none", "rgba(0, 0, 0, 0)"]);
  };
  for (const control of controls) await assertCompactOnTouch(control);
  assert.equal(await required.getAttribute("aria-current"), "true");
  assert.equal(await direct.getAttribute("aria-pressed"), "true");
  const requiredStroke = await required.evaluate((button) => getComputedStyle(button, "::after").borderTopColor);
  const draftStroke = await direct.evaluate((button) => getComputedStyle(button, "::after").borderTopColor);
  assert.notEqual(requiredStroke, draftStroke);
  await controls[3].press("Enter");
  for (const control of [register, cancel, boardControls]) await assertCompactOnTouch(control);
  assert.equal((await boardControls.boundingBox()).width, 44);
  await boardControls.press("ArrowDown");
  assert(await boardControls.evaluate((button) => {
    const face = getComputedStyle(button, "::after");
    return parseFloat(face.width) + parseFloat(face.borderLeftWidth) + parseFloat(face.borderRightWidth) === 36 &&
      face.boxShadow !== "none";
  }));
});

test("Agent Board keeps a long participant name and presence readable at phone width", async (t) => {
  const { page, state } = await start(t, userWorkspace, undefined, { deviceScaleFactor: 1.5 });
  const name = "reviewer-with-a-long-name-for-the-release-coordination-team";
  state.board.orchestrator = "lead";
  state.board.participants = [
    { name: "lead", pane: fixture.pane, online: true },
    { name, pane: "offline-pane", online: false },
  ];
  await page.setViewportSize({ width: 320, height: 640 });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Participants", exact: true }).click();
  const lead = await board.getByRole("heading", { name: "lead", exact: true }).boundingBox();
  const heading = board.getByRole("heading", { name, exact: true });
  assert(await heading.evaluate((node, leadHeight) => {
    const header = node.parentElement;
    const card = header.closest(".board-participant");
    const box = card.getBoundingClientRect();
    const status = header.querySelector("p");
    const range = document.createRange();
    range.selectNodeContents(node);
    const lines = [...range.getClientRects()];
    return node.getBoundingClientRect().height > leadHeight &&
      lines.every(({ left, right }) => left >= box.left && right <= box.right) &&
      status.textContent === "Participant · Offline · No assigned tasks" &&
      status.getBoundingClientRect().top >= box.top &&
      status.getBoundingClientRect().bottom <= card.querySelector(".controls").getBoundingClientRect().top &&
      getComputedStyle(card).borderTopWidth === "1px" &&
      getComputedStyle(node).color !== getComputedStyle(status).color;
  }, lead.height));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-agent-board-roster-headings.png") });
});

test("Agent Board recognizes an approval policy already saved by another client", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, calls, state } = await start(t, workspace, undefined, { deviceScaleFactor: 1.5 });
  state.board.orchestrator = "lead";
  state.board.participants = [
    { name: "lead", pane: fixture.pane, online: true },
    { name: "reviewer", pane: secondPane, online: true },
  ];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Participants", exact: true }).click();
  const policy = board.getByRole("group", { name: "Approval policy" });
  const direct = policy.getByRole("button", { name: "Direct dispatch", exact: true });
  const required = policy.getByRole("button", { name: "Require approval", exact: true });
  const draft = policy.getByText("Unsaved: Direct dispatch", { exact: true });
  await direct.press("Enter");
  await draft.waitFor({ timeout: 3000 });
  assert.equal(await required.getAttribute("aria-current"), "true");
  assert.equal(await required.getAttribute("aria-pressed"), "false");
  assert.equal(await direct.getAttribute("aria-pressed"), "true");
  assert.equal(await direct.getAttribute("aria-describedby"), "board-policy-draft");
  const save = policy.getByRole("button", { name: "Save approval mode", exact: true });
  assert(await save.evaluate((node) => getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/save.svg")));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    const viewport = page.viewportSize();
    await page.emulateMedia({ colorScheme: "dark" });
    await page.setViewportSize({ width: 816, height: 493 });
    await board.getByRole("heading", { name: "reviewer", exact: true }).waitFor();
    await page.screenshot({ path: join(capture, "browser-agent-board-approval-mode.png") });
    await page.setViewportSize({ width: 320, height: 640 });
    await draft.scrollIntoViewIfNeeded();
    await page.screenshot({ path: join(capture, "browser-agent-board-policy-draft.png") });
    await page.setViewportSize(viewport);
  }
  state.agentBeforeRequest = (request) => {
    if (request.action === "agent.board") state.board.mode = "auto_start";
  };
  await save.press("Enter");
  await board.getByText("Approval mode is already current.", { exact: true }).waitFor({ timeout: 3000 });
  assert(!calls.some(({ request }) => request.action === "agent.set_approval_mode"));
  assert.equal(await direct.getAttribute("aria-current"), "true");
  assert.equal(await direct.getAttribute("aria-describedby"), null);
  assert(!await draft.isVisible() && !await save.isVisible());
  assert(await direct.evaluate((node) => node === document.activeElement));
});

test("Agent Board starts messages with an online sender and preserves stale choices", async (t) => {
  const panes = [...userWorkspace.panes, { ...userWorkspace.panes[0], id: replacementPane }]
    .map((pane) => ({ ...pane, role: "agent" }));
  const { page, state, calls } = await start(t, { ...userWorkspace, panes });
  state.board.orchestrator = "away";
  state.board.participants = [
    { name: "away", pane: fixture.pane, online: false },
    { name: "lead", pane: secondPane, online: true },
    { name: "builder", pane: replacementPane, online: true },
  ];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Inbox", exact: true }).click();
  await board.getByRole("button", { name: "Send a message", exact: true }).click();
  const draft = board.getByRole("region", { name: "Send a message", exact: true });
  const sender = draft.getByLabel("From", { exact: true });
  const message = draft.getByLabel("Message", { exact: true });
  assert.equal(await sender.inputValue(), "lead");
  await draft.getByLabel("Recipient", { exact: true }).selectOption("away");
  await message.fill("Please check the logs");
  state.board.participants[1].online = false;
  await refreshAttentionFixture(page);
  await sender.getByRole("option", { name: "lead · unavailable" }).waitFor({ state: "attached" });
  assert.equal(await sender.inputValue(), "lead");
  assert.equal(await message.inputValue(), "Please check the logs");
  const submit = draft.getByRole("button", { name: "Send message", exact: true });
  await submit.click();
  await draft.getByText("Choose an online sender and a registered recipient.").waitFor();
  assert(!calls.some(({ request }) => request.action === "agent.send"));
  await sender.selectOption("builder");
  await submit.click();
  await poll(() => calls.some(({ request }) => request.action === "agent.send"));
  assert.deepEqual(calls.find(({ request }) => request.action === "agent.send").request, {
    action: "agent.send", workspace_id: fixture.workspace, from: "builder", to: "away", text: "Please check the logs",
  });
});

test("Agent Board permits custom registration and reads persisted inbox and timeline events", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, calls, state } = await start(t, workspace);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Participants", exact: true }).click();
  const register = board.getByRole("region", { name: "Register participant", exact: true });
  for (const [pane, name] of [[fixture.pane, "custom-lead"], [secondPane, "reviewer"]]) {
    await board.locator(`#board-registration button[data-focus-key="${pane}"]`).click();
    assert.equal(await register.getByLabel("Agent terminal").inputValue(), pane);
    await register.getByLabel("Participant name").fill(name);
    await register.getByRole("button", { name: "Register participant", exact: true }).click();
    await board.getByRole("heading", { name, exact: true }).waitFor();
  }
  await board.getByRole("button", { name: "Set orchestrator · custom-lead" }).click();
  await board.getByText("Orchestrator selected.").waitFor();
  const approval = board.getByRole("group", { name: "Approval policy" });
  const direct = approval.getByRole("button", { name: "Direct dispatch", exact: true });
  await direct.press("Enter");
  assert.equal(await direct.getAttribute("aria-pressed"), "true");
  assert(!calls.some(({ request }) => request.action === "agent.set_approval_mode"));
  await board.getByRole("button", { name: "Save approval mode" }).click();
  await board.getByText("Approval mode updated.").waitFor();
  await direct.and(approval.locator('[aria-current="true"]')).waitFor();
  const goal = "Review the build\n  Verify the logs\n" + "W".repeat(96);
  state.board.tasks.push({
    id: "c2fd7049-a70d-4509-b7e7-cecc82d301a2", from: "custom-lead", to: "reviewer",
    goal, done_when: "Build reviewed", artifacts: [], claimed: true,
  });
  await board.getByRole("button", { name: "Open inbox · reviewer", exact: true }).press("Enter");
  const thread = board.getByRole("heading", { name: "Inbox for reviewer", exact: true });
  await thread.waitFor();
  assert(await thread.evaluate((node) => node === document.activeElement));
  assert.equal(await board.getByRole("region", { name: "Inbox", exact: true })
    .getByRole("combobox", { name: "Inbox recipient", exact: true }).inputValue(), "reviewer");
  const inbox = board.getByRole("region", { name: "Inbox", exact: true });
  const task = inbox.getByRole("list", { name: "Inbox tasks" }).getByRole("listitem");
  assert.equal(await task.innerText(), "In progress · " + goal);
  assert(await task.evaluate((node) => {
    const text = node.firstChild;
    const lineTop = (offset) => {
      const character = document.createRange();
      character.setStart(text, offset);
      character.setEnd(text, offset + 1);
      return character.getBoundingClientRect().top;
    };
    return lineTop(text.data.indexOf("Verify")) - lineTop(0) === 16 &&
      node.scrollWidth <= node.clientWidth;
  }));
  const refresh = inbox.getByRole("button", { name: "Refresh inbox", exact: true });
  assert(await refresh.evaluate((node) =>
    getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/refresh.svg")));
  const refreshBox = await refresh.boundingBox();
  assert.equal(refreshBox.width, 128);
  assert.equal(refreshBox.height, 29);
  await board.getByRole("button", { name: "Send a message" }).click();
  const message = board.getByRole("region", { name: "Send a message" });
  await assertResponsiveBoardFields(page, message, ["From", "Recipient", "Message"]);
  const text = "Review findings\n\n  Build log follows\n" + "proof".repeat(30);
  await message.getByLabel("Message", { exact: true }).fill(text);
  await message.getByRole("button", { name: "Send message", exact: true }).click();
  const entry = inbox.getByRole("list", { name: "Inbox messages" }).getByRole("listitem").first();
  await entry.getByText("custom-lead → reviewer", { exact: true }).waitFor();
  const body = entry.getByText(/Review findings/);
  assert.equal(await body.innerText(), text);
  const [lineHeight, lineDistance] = await body.evaluate((node) => {
    const text = node.firstChild;
    const lineTop = (offset) => {
      const character = document.createRange();
      character.setStart(text, offset);
      character.setEnd(text, offset + 1);
      return character.getBoundingClientRect().top;
    };
    return [getComputedStyle(node).lineHeight, lineTop(text.data.indexOf("Build log follows")) - lineTop(0)];
  });
  assert.equal(lineHeight, "18px");
  assert(Math.abs(lineDistance - 36) < 0.3);
  assert(await entry.evaluate((node) => node.scrollWidth <= node.clientWidth));
  await board.getByRole("button", { name: "Activity", exact: true }).click();
  await board.getByText("Orchestrator selected · custom-lead").waitFor();
  await board.getByRole("button", { name: "Check for new events", exact: true }).click();
  await poll(() => calls.filter(({ request }) => request.action === "agent.timeline").length >= 2);
  assert(calls.filter(({ request }) => request.action === "agent.timeline").at(-1).request.after > 0);
  await page.locator("#workspace-views").getByRole("button", { name: "Terminals", exact: true }).click();
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  await board.getByText("Orchestrator selected · custom-lead").waitFor();
  await board.getByRole("button", { name: "Participants", exact: true }).click();
  await board.getByRole("heading", { name: "reviewer" }).waitFor();
  await page.locator("#workspace-views").getByRole("button", { name: "Terminals", exact: true }).click();
  assert.equal(await page.evaluate(() => document.activeElement.id), "terminal-capture");
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  await board.getByRole("heading", { name: "reviewer" }).waitFor();
});

for (const outcome of ["success", "failure"]) {
  test(`a delayed Settings read ${outcome} cannot replace a reopened draft`, async (t) => {
    const { page, calls, state } = await start(t);
    await poll(() => calls.some(({ request }) => request.action === "settings.get"));
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    let requests = 0;
    await page.route("**/api/v2/actions/settings.get", async (route) => {
      const sequence = ++requests;
      const response = await route.fetch();
      if (sequence !== 1) return route.fulfill({ response });
      await held;
      const headers = { "x-fixture-delayed": "true" };
      if (outcome === "failure") {
        await route.fulfill({ status: 400, headers, json: { error: { code: "invalid_request", message: "Old read failed." } } });
      } else {
        await route.fulfill({ response, headers });
      }
    });
    const open = page.getByRole("button", { name: "Workspace settings", exact: true });
    await open.click();
    const settings = page.getByRole("dialog", { name: "Workspace settings" });
    await settings.getByText("Loading workspace settings…").waitFor();
    await poll(() => requests === 1 && calls.filter(({ request }) => request.action === "settings.get").length >= 2);
    await settings.getByRole("button", { name: "Close", exact: true }).click();
    state.settings = { revision: 4, document: { ...state.settings.document, name: "Newer baseline" } };
    await open.click();
    await page.waitForFunction(() => document.querySelector("#settings-workspace-name").value === "Newer baseline");
    const name = settings.getByLabel("Workspace name");
    await name.fill("Unsaved new draft");
    const delayed = page.waitForResponse((response) => response.headers()["x-fixture-delayed"] === "true");
    release();
    await afterBrowserReply(page, await delayed);
    assert.equal(await name.inputValue(), "Unsaved new draft");
    assert.equal(await settings.locator("#settings-status").textContent(), "");
    await settings.getByRole("button", { name: "Save shared settings" }).click();
    await settings.getByText("Shared settings saved.").waitFor();
    const { request } = calls.find(({ request }) => request.action === "settings.update");
    assert.equal(request.revision, 4);
    assert.equal(request.document.name, "Unsaved new draft");
  });
}
