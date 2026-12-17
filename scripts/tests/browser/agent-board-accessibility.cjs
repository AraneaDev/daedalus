const assert = require("node:assert/strict");
const { join } = require("node:path");
const { test } = require("node:test");
const { afterBrowserReply, fixture, poll, replacementPane, secondPane, start, userWorkspace } = require("./fixture.cjs");
const { refreshAttentionFixture } = require("./board-fixture.cjs");
const copyFixture = require("../fixtures/agent-board-copy.json");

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
  const inbox = board.getByRole("button", { name: "Details · lead", exact: true });
  const taskTitle = board.getByRole("button", { name: "Review output", exact: true });
  // A work card's frame is the boundary of the control its title opens.
  const task = board.locator(".board-work-card").filter({ hasText: "Review output" });
  const policyChip = board.getByRole("button", { name: "Approval required", exact: true });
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
  await inbox.waitFor();
  for (const colorScheme of ["dark", "light"]) {
    await page.emulateMedia({ colorScheme });
    await page.waitForFunction((theme) => document.documentElement.dataset.theme === theme, colorScheme);
    for (const control of [inbox, task, policyChip]) await assertContrast(control);
  }
  await taskTitle.click();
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
  const plain = board.getByRole("button", { name: "Approval required", exact: true });
  const policy = board.getByRole("dialog", { name: "Approval policy", exact: true });
  const current = policy.getByRole("button", { name: "Require approval", exact: true });
  const draft = policy.getByRole("button", { name: "Direct dispatch", exact: true });
  await plain.click();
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
    const [inactive, saved, unsaved] = await Promise.all([plain, current, draft].map(border));
    assert.notEqual(saved.borderInlineStartColor, inactive.borderInlineStartColor);
    assert(saved.width > inactive.width);
    assert.equal(saved.borderInlineStartStyle, "solid");
    assert.equal(unsaved.borderInlineStartColor, saved.borderInlineStartColor);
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
  const chip = board.getByRole("button", { name: "Approval required", exact: true });
  const policy = board.getByRole("dialog", { name: "Approval policy", exact: true });
  const required = policy.getByRole("button", { name: "Require approval", exact: true });
  const direct = policy.getByRole("button", { name: "Direct dispatch", exact: true });
  // The accessible name keeps the visible action and identifies its agent.
  const details = board.getByRole("button", { name: "Details · lead", exact: true });
  await details.waitFor();
  await page.setViewportSize({ width: 320, height: 640 });
  const control = await details.evaluate((button) => {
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
  assert(control.icon.includes("/workbench-icons/chevron-right.svg"));
  // Card actions take the width of their label with a 6px inset, so two share the 260 px column.
  assert.equal(control.inset, "6px");
  assert.equal(control.height, 29);
  assert(control.textFits && control.iconFits && control.singleLine, JSON.stringify(control));
  await page.setViewportSize({ width: 480, height: 640 });

  await chip.click();
  await direct.press("Enter");
  const policyControls = [required, direct, policy.getByRole("button", { name: "Save approval mode" })];
  const cardControls = [
    board.getByRole("button", { name: "Add an open terminal", exact: true }), details,
    board.getByRole("button", { name: "Reconnect · away", exact: true }),
    board.getByRole("button", { name: "Open terminal · lead", exact: true })];
  const controls = [...policyControls, ...cardControls];
  const [requiredBox, directBox] = await Promise.all([required.boundingBox(), direct.boundingBox()]);
  assert(requiredBox.width <= 136 && directBox.width <= 136);
  assert.deepEqual(await Promise.all(controls.map(async (button) => (await button.boundingBox()).height)),
    controls.map(() => 29));
  const expectedIcons = [[required, "check"], [direct, "forward"], [cardControls[0], "add"],
    [cardControls[1], "chevron-right"], [cardControls[2], "refresh"]];
  for (const [control, icon] of expectedIcons) {
    assert(await control.evaluate((button, glyph) =>
      getComputedStyle(button, "::before").maskImage.includes(`/workbench-icons/${glyph}.svg`), icon));
  }
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.screenshot({ path: join(capture, "browser-agent-board-compact-actions.png") });
  }
  await page.keyboard.press("Escape");
  await cardControls[0].press("Enter");
  const editor = board.getByRole("region", { name: "Add an open terminal", exact: true });
  const register = editor.getByRole("button", { name: "Add to board", exact: true });
  const cancel = editor.getByRole("button", { name: "Cancel", exact: true });
  const boardControls = board.getByRole("button", { name: "Board controls", exact: true });
  for (const control of [register, cancel, boardControls]) assert.equal((await control.boundingBox()).height, 29);
  assert.equal((await boardControls.boundingBox()).width, 36);
  if (capture) {
    await editor.getByLabel("Name", { exact: true }).fill("review-worker");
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
  for (const control of cardControls) await assertCompactOnTouch(control);
  await chip.click();
  await direct.press("Enter");
  for (const control of policyControls) await assertCompactOnTouch(control);
  assert.equal(await required.getAttribute("aria-current"), "true");
  assert.equal(await direct.getAttribute("aria-pressed"), "true");
  const requiredStroke = await required.evaluate((button) => getComputedStyle(button, "::after").borderTopColor);
  const draftStroke = await direct.evaluate((button) => getComputedStyle(button, "::after").borderTopColor);
  assert.notEqual(requiredStroke, draftStroke);
  await page.keyboard.press("Escape");
  await cardControls[0].press("Enter");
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
  const nameOf = (agent) => board.locator(`[data-agent-card][data-focus-group="${agent}"] .board-card-name`);
  await nameOf(name).waitFor();
  const lead = await nameOf("lead").boundingBox();
  assert(await nameOf(name).evaluate((node, leadHeight) => {
    const card = node.closest("[data-agent-card]");
    const box = card.getBoundingClientRect();
    const status = card.querySelector("[data-state-pill]");
    const identity = card.querySelector(".board-card-line");
    const range = document.createRange();
    range.selectNodeContents(node);
    const lines = [...range.getClientRects()];
    return node.getBoundingClientRect().height > leadHeight &&
      lines.every(({ left, right }) => left >= box.left && right <= box.right) &&
      status.textContent === "Offline" &&
      status.getBoundingClientRect().top >= box.top &&
      identity.getBoundingClientRect().bottom <= card.querySelector(".controls").getBoundingClientRect().top &&
      getComputedStyle(card).borderTopWidth === "1px" &&
      getComputedStyle(node).color !== getComputedStyle(identity).color;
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
  const chip = board.locator("#board-policy-chip");
  const policy = board.getByRole("dialog", { name: "Approval policy" });
  const direct = policy.getByRole("button", { name: "Direct dispatch", exact: true });
  const required = policy.getByRole("button", { name: "Require approval", exact: true });
  await chip.click();
  await direct.press("Enter");
  assert.equal(await required.getAttribute("aria-current"), "true");
  assert.equal(await required.getAttribute("aria-pressed"), "false");
  assert.equal(await direct.getAttribute("aria-pressed"), "true");
  const save = policy.getByRole("button", { name: "Save approval mode", exact: true });
  assert(await save.evaluate((node) => getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/save.svg")));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    const viewport = page.viewportSize();
    await page.emulateMedia({ colorScheme: "dark" });
    await page.setViewportSize({ width: 816, height: 493 });
    await board.locator('[data-agent-card][data-focus-group="reviewer"]').waitFor();
    await page.screenshot({ path: join(capture, "browser-agent-board-approval-mode.png") });
    await page.setViewportSize({ width: 320, height: 640 });
    await page.screenshot({ path: join(capture, "browser-agent-board-policy-draft.png") });
    await page.setViewportSize(viewport);
  }
  state.agentBeforeRequest = (request) => {
    if (request.action === "agent.board") state.board.mode = "auto_start";
  };
  await save.press("Enter");
  await board.getByText("Approval mode is already current.", { exact: true }).waitFor({ timeout: 3000 });
  assert(!calls.some(({ request }) => request.action === "agent.set_approval_mode"));
  // The popover closes on the policy already in effect and returns to the chip.
  await policy.waitFor({ state: "hidden" });
  assert.equal(await chip.textContent(), "Direct dispatch");
  assert(await chip.evaluate((node) => node === document.activeElement));
});

test("Agent Board keeps the conversation draft across roster changes and sends it as the person", async (t) => {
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
  const message = board.getByRole("textbox", { name: "Message", exact: true });
  await message.fill("@away Please check the logs");
  state.board.participants[1].online = false;
  await refreshAttentionFixture(page);
  await board.locator('[data-agent-card][data-focus-group="lead"]').getByRole("button", { name: "Reconnect · lead" })
    .waitFor();
  assert.equal(await message.inputValue(), "@away Please check the logs");
  // An offline agent on the board still gets the message; only a name the board lacks is refused.
  await board.getByRole("button", { name: "Send message", exact: true }).click();
  await poll(() => calls.some(({ request }) => request.action === "agent.send"));
  assert.deepEqual(calls.find(({ request }) => request.action === "agent.send").request, {
    action: "agent.send", workspace_id: fixture.workspace, from: "the person", to: "away", text: "Please check the logs",
  });
});

test("Agent Board permits custom registration and reads persisted inbox and timeline events", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, calls, state } = await start(t, workspace);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const register = board.getByRole("region", { name: "Add an open terminal", exact: true });
  for (const [pane, name] of [[fixture.pane, "custom-lead"], [secondPane, "reviewer"]]) {
    await board.getByRole("button", { name: "Add an open terminal", exact: true }).click();
    await register.getByLabel("Agent terminal").selectOption(pane);
    await register.getByLabel("Name", { exact: true }).fill(name);
    await register.getByRole("button", { name: "Add to board", exact: true }).click();
    await board.locator(`[data-agent-card][data-focus-group="${name}"]`).waitFor();
  }
  // The agent drawer's More actions makes an agent the orchestrator.
  await board.getByRole("button", { name: "Details · custom-lead", exact: true }).click();
  await board.getByRole("button", { name: "More actions", exact: true }).first().waitFor();
  await board.locator("#board-agent-more").click();
  await board.getByRole("menuitem", { name: "Make orchestrator", exact: true }).click();
  await board.getByText("Orchestrator selected.").waitFor();
  await page.keyboard.press("Escape");
  await board.locator("#board-drawer").waitFor({ state: "hidden" });
  await board.locator("#board-policy-chip").click();
  const approval = board.getByRole("dialog", { name: "Approval policy" });
  const direct = approval.getByRole("button", { name: "Direct dispatch", exact: true });
  await direct.press("Enter");
  assert.equal(await direct.getAttribute("aria-pressed"), "true");
  assert(!calls.some(({ request }) => request.action === "agent.set_approval_mode"));
  await board.getByRole("button", { name: "Save approval mode" }).click();
  await board.getByText("Approval mode updated.").waitFor();
  await board.getByRole("button", { name: "Direct dispatch", exact: true }).waitFor();
  const goal = "Review the build\n  Verify the logs\n" + "W".repeat(96);
  state.board.tasks.push({
    id: "c2fd7049-a70d-4509-b7e7-cecc82d301a2", from: "custom-lead", to: "reviewer",
    goal, done_when: "Build reviewed", artifacts: [], claimed: true,
  });
  // Details opens the agent drawer, which reads the agent's inbox; Escape returns to Details.
  const details = board.getByRole("button", { name: "Details · reviewer", exact: true });
  await details.press("Enter");
  await poll(() => calls.some(({ request }) => request.action === "agent.inbox" && request.name === "reviewer"));
  await page.keyboard.press("Escape");
  await board.locator("#board-drawer").waitFor({ state: "hidden" });
  assert(await details.evaluate((node) => node === document.activeElement));
  const conversation = board.getByRole("region", { name: "Conversation", exact: true });
  const refresh = conversation.getByRole("button", { name: "Check for new events", exact: true });
  assert(await refresh.evaluate((node) =>
    getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/refresh.svg")));
  // The person writes to one agent from the box; a long message wraps in the feed.
  const text = "Review findings, then attach the build log " + "proof".repeat(30);
  await conversation.getByRole("textbox", { name: "Message", exact: true }).fill("@reviewer " + text);
  await conversation.getByRole("button", { name: "Send message", exact: true }).click();
  const entry = conversation.getByRole("log").locator(".board-message").last();
  await entry.getByText("you → reviewer", { exact: true }).waitFor();
  const body = entry.getByText(/Review findings/);
  assert.equal(await body.innerText(), text);
  assert.equal(await body.evaluate((node) => getComputedStyle(node).lineHeight), "18px");
  assert(await body.evaluate((node) => node.getBoundingClientRect().height >= 36), "the long word wraps");
  assert(await entry.evaluate((node) => node.scrollWidth <= node.clientWidth));
  assert.deepEqual(calls.filter(({ request }) => request.action === "agent.send").map(({ request }) => request), [
    { action: "agent.send", workspace_id: fixture.workspace, from: "the person", to: "reviewer", text },
  ]);
  // The joins, the orchestrator and the policy change fold into one line.
  await board.getByRole("log").getByText("Agent joined · custom-lead · 3 more events", { exact: true }).waitFor();
  await board.getByRole("button", { name: "Check for new events", exact: true }).click();
  await poll(() => calls.filter(({ request }) => request.action === "agent.timeline").length >= 2);
  assert(calls.filter(({ request }) => request.action === "agent.timeline").at(-1).request.after > 0);
  await page.locator("#workspace-views").getByRole("button", { name: "Terminals", exact: true }).click();
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  await board.getByRole("log").getByText("Agent joined · custom-lead · 3 more events", { exact: true }).waitFor();
  await board.locator('[data-agent-card][data-focus-group="reviewer"]').waitFor();
  await page.locator("#workspace-views").getByRole("button", { name: "Terminals", exact: true }).click();
  assert.equal(await page.evaluate(() => document.activeElement.id), "terminal-capture");
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  await board.locator('[data-agent-card][data-focus-group="reviewer"]').waitFor();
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

async function openComposeBoard(t) {
  const panes = [...userWorkspace.panes, { ...userWorkspace.panes[0], id: replacementPane }]
    .map((pane) => ({ ...pane, role: "agent" }));
  const started = await start(t, { ...userWorkspace, panes });
  started.state.board.orchestrator = "lead";
  started.state.board.participants = [
    { name: "lead", pane: secondPane, online: true },
    { name: "builder", pane: replacementPane, online: true },
  ];
  await started.page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = started.page.getByRole("region", { name: "Agent Board", exact: true });
  await board.locator('[data-agent-card][data-focus-group="lead"]').waitFor();
  const message = board.getByRole("textbox", { name: "Message", exact: true });
  const send = board.getByRole("button", { name: "Send message", exact: true });
  return { ...started, board, message, send, error: board.locator("#board-compose-error") };
}

test("Agent Board counts UTF-8 bytes after the recipient and preserves oversized drafts", async (t) => {
  const { page, calls, board, message, error } = await openComposeBoard(t);
  const sends = () => calls.filter(({ request }) => request.action === "agent.send");
  const oversized = "@lead " + "é".repeat(2048) + "!";
  await message.focus();
  await page.keyboard.insertText(oversized);
  await message.press("Enter");
  await error.filter({ hasText: "4096 UTF-8 bytes" }).waitFor();
  assert.equal(await message.inputValue(), oversized);
  assert.equal(sends().length, 0);
  const exact = "x".repeat(4096);
  await message.fill("");
  await page.keyboard.insertText("@lead " + exact);
  await message.press("Enter");
  await board.getByText("Message sent to lead.", { exact: true }).waitFor();
  assert.deepEqual(sends().map(({ request }) => [request.to, request.text]), [["lead", exact]]);
});

test("Agent Board thread keeps the entire oversized message", async (t) => {
  const { page, calls, board } = await openComposeBoard(t);
  await board.getByRole("button", { name: "Details · lead", exact: true }).click();
  const field = board.locator("#board-thread-text");
  const draft = "x".repeat(4097);
  await field.focus();
  await page.keyboard.insertText(draft);
  await field.press("Enter");
  assert.match(await field.evaluate((node) => node.validationMessage), /4096 UTF-8 bytes/);
  assert.equal(await field.inputValue(), draft);
  assert(!calls.some(({ request }) => request.action === "agent.send"));
});

test("Agent Board compose refusals announce late and clear when the draft changes", async (t) => {
  const { page, message, send, error } = await openComposeBoard(t);
  // Item 31: the live region is shown empty first and filled a frame later, so it is announced.
  await page.evaluate(() => {
    const node = document.getElementById("board-compose-error");
    window.composeErrorLog = [];
    new MutationObserver(() => window.composeErrorLog.push({ hidden: node.hidden, text: node.textContent }))
      .observe(node, { attributes: true, childList: true, characterData: true, subtree: true });
  });
  await message.fill("@nobody hello");
  await send.click();
  await error.getByText("No agent named nobody is on the board.", { exact: true }).waitFor();
  const log = await page.evaluate(() => window.composeErrorLog);
  const shown = log.findIndex(({ hidden }) => !hidden);
  assert(shown >= 0, JSON.stringify(log));
  assert.equal(log[shown].text, "", "the region is empty when it is shown: " + JSON.stringify(log));
  // Item 29: typing clears the refusal.
  await message.pressSequentially("!");
  await error.waitFor({ state: "hidden" });
  // Item 26: a draft that is only a mention says what is missing.
  await message.fill("@lead");
  await send.click();
  await error.getByText("Write a message after @lead to send it.", { exact: true }).waitFor();
  await message.pressSequentially("x");
  await error.waitFor({ state: "hidden" });
});

async function queueComposeMessage(t) {
  const started = await openComposeBoard(t);
  const { board, state, calls, message } = started;
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  state.agentBeforeRequest = (request) => request.action === "agent.set_approval_mode" ? held : undefined;
  await board.locator("#board-policy-chip").click();
  await board.getByRole("button", { name: "Direct dispatch", exact: true }).click();
  await board.getByRole("button", { name: "Save approval mode" }).click();
  await board.getByText("Applying change…", { exact: true }).waitFor();
  await poll(() => calls.some(({ request }) => request.action === "agent.set_approval_mode"));
  await message.fill("@lead hello");
  // Enter, not a click: a press outside the open popover would dismiss it and move the button.
  await message.press("Enter");
  return { ...started, release };
}

test("Agent Board send during another board write waits and then sends once", async (t) => {
  const { page, calls, message, error, release } = await queueComposeMessage(t);
  await message.press("Enter");
  await page.waitForTimeout(200);
  assert(!calls.some(({ request }) => request.action === "agent.send"), "nothing is sent during the write");
  assert.equal(await message.inputValue(), "@lead hello", "the draft stays in the box");
  assert(await error.isHidden());
  release();
  await poll(() => calls.some(({ request }) => request.action === "agent.send"));
  await page.waitForFunction(() => document.getElementById("board-compose-text")?.value === "");
  await page.waitForTimeout(300);
  assert.equal(calls.filter(({ request }) => request.action === "agent.send").length, 1, "queued once, sent once");
});

test("Agent Board sends only the submitted message and keeps the new draft", async (t) => {
  const { board, calls, message, release } = await queueComposeMessage(t);
  await message.fill("unfinished draft");
  release();
  await poll(() => calls.some(({ request }) => request.action === "agent.send"));
  assert.deepEqual(calls.map(({ request }) => request).filter(({ action }) => action === "agent.send"), [
    { action: "agent.send", workspace_id: fixture.workspace, from: "the person", to: "lead", text: "hello" },
  ]);
  await board.getByText("Message sent to lead.", { exact: true }).waitFor();
  assert.equal(await message.inputValue(), "unfinished draft");
});

test("Agent Board refuses a queued message if the recipient leaves", async (t) => {
  const { board, state, calls, message, release } = await queueComposeMessage(t);
  state.board.participants = state.board.participants.filter(({ name }) => name !== "lead");
  state.board.orchestrator = "builder";
  release();
  await board.getByText("No agent named lead is on the board.", { exact: true }).waitFor();
  assert(!calls.some(({ request }) => request.action === "agent.send"));
  assert.equal(await message.inputValue(), "@lead hello");
});

test("Agent Board drops the queued message on leaving the board", async (t) => {
  const { page, board, calls, release } = await queueComposeMessage(t);
  await page.locator("#workspace-views").getByRole("button", { name: "Terminals", exact: true }).click();
  await board.waitFor({ state: "hidden" });
  const reply = page.waitForResponse("**/api/v2/actions/agent.set_approval_mode");
  release();
  await afterBrowserReply(page, await reply);
  assert(!calls.some(({ request }) => request.action === "agent.send"));
});

test("Agent Board shows a team message the Agent filter would hide", async (t) => {
  const { board, message, send } = await openComposeBoard(t);
  const picker = board.locator("#board-conversation-agent");
  await picker.click();
  await board.locator("#board-conversation-agents").getByRole("button", { name: "builder", exact: true }).click();
  assert.equal((await picker.textContent()).trim(), "Agent · builder");
  await message.fill("Status please");
  await send.click();
  await board.locator("#board-feed").getByText("Status please", { exact: true }).waitFor();
  assert.equal((await picker.textContent()).trim(), "Agent · Everyone");
});

test("Agent Board pauses the agent tail while the tab is hidden", async (t) => {
  const { page, board, calls } = await openComposeBoard(t);
  const snapshots = () => calls.filter(({ request }) => request.action === "terminal.snapshot").length;
  await board.getByRole("button", { name: "Details · lead", exact: true }).click();
  await poll(() => snapshots() >= 1);
  const visibility = (hidden) => page.evaluate((value) => {
    Object.defineProperty(document, "hidden", { configurable: true, get: () => value });
    document.dispatchEvent(new Event("visibilitychange"));
  }, hidden);
  await visibility(true);
  await page.waitForTimeout(400);
  const before = snapshots();
  await page.waitForTimeout(4500);
  assert.equal(snapshots(), before, "no snapshot is read while the tab is hidden");
  await visibility(false);
  await poll(() => snapshots() > before);
});

test("Agent Board keeps its run count out of the live log and its popover anchors valid", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page } = await start(t, workspace);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const register = board.getByRole("region", { name: "Add an open terminal", exact: true });
  for (const [pane, name] of [[fixture.pane, "custom-lead"], [secondPane, "reviewer"]]) {
    await board.getByRole("button", { name: "Add an open terminal", exact: true }).click();
    await register.getByLabel("Agent terminal").selectOption(pane);
    await register.getByLabel("Name", { exact: true }).fill(name);
    await register.getByRole("button", { name: "Add to board", exact: true }).click();
    await board.locator(`[data-agent-card][data-focus-group="${name}"]`).waitFor();
  }
  const fold = board.locator("#board-feed .board-fold-line").first();
  await fold.waitFor();
  // Item 37: the count is its own aria-hidden node, so a change in it is not announced.
  assert.match(await fold.locator('[aria-hidden="true"]').textContent(), /\d+ more events?$/);
  assert.doesNotMatch(await fold.evaluate((node) =>
    [...node.childNodes].filter((child) => child.nodeType === 3 || !child.matches('[aria-hidden="true"]'))
      .map((child) => child.textContent).join("")), /more event/);
  // Item 51: a div popover does not sit inside a span.
  for (const id of ["board-policy-anchor", "board-stop-anchor", "board-more-anchor"]) {
    assert.equal(await page.locator("#" + id).evaluate((node) => node.tagName), "DIV", id);
  }
});
