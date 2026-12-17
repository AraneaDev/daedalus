const assert = require("node:assert/strict");
const { join } = require("node:path");
const { test } = require("node:test");
const { captureScreenshot, screenshotPath } = require("../docs-screenshot.cjs");
const {
  afterBrowserReply, fixture, inspection, poll, rpc, setupRecipes, start, userWorkspace,
} = require("./fixture.cjs");
const { assertDialogActionsVisible } = require("./interactions.cjs");

test("empty workbench keeps creation and connection recovery reachable with a collapsed rail", async (t) => {
  let unavailable = true;
  const { page, state } = await start(t, null, async (page) => {
    await page.addInitScript(() => localStorage.setItem("daedalus.browser.show-workspaces", "false"));
    await page.route("**/api/v2/actions/workspace.list", (route) =>
      unavailable ? route.abort() : route.continue());
  });
  const empty = page.locator("#empty-state");
  await empty.getByRole("heading", { name: "Workspaces are unavailable", exact: true }).waitFor();
  assert.equal(await empty.getByRole("button", { name: "Create workspace" }).count(), 0);
  unavailable = false;
  await empty.getByRole("button", { name: "Retry" }).press("Enter");
  await empty.getByRole("heading", { name: "No workspaces open", exact: true }).waitFor();
  const create = empty.getByRole("button", { name: "Create workspace", exact: true });
  assert(await create.evaluate((node) => node === document.activeElement));
  assert(await empty.evaluate((node) => {
    const rail = node.closest(".layout").querySelector(".rail");
    const header = rail.querySelector(".rail-header");
    return rail.getBoundingClientRect().height <= header.getBoundingClientRect().height + 12;
  }));
  await create.press("Enter");
  const composer = page.getByRole("dialog", { name: "New workspace" });
  await composer.waitFor();
  await page.keyboard.press("Escape");
  assert(await create.evaluate((node) => node === document.activeElement));
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));

  state.workspace = { ...userWorkspace, panes: [] };
  await page.evaluate(() => refreshWorkspace(true));
  await empty.getByRole("heading", { name: "No terminals open", exact: true }).waitFor();
  await empty.getByRole("button", { name: "Open launch options" }).press("Enter");
  await page.getByRole("dialog", { name: "Workspace actions" }).waitFor();
});

test("empty workspaces keep primary actions in the pane with the rail open", async (t) => {
  const { page, state } = await start(t, null);
  const empty = page.locator("#empty-state");
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.locator("#workspace-rail").waitFor();
  const create = empty.getByRole("button", { name: "Create workspace" });
  await create.waitFor();
  assert(await empty.evaluate((node) => {
    const pane = node.getBoundingClientRect();
    const heading = node.querySelector("h2").getBoundingClientRect();
    const action = node.querySelector("button:not([hidden])").getBoundingClientRect();
    return Math.abs(heading.left + heading.right - pane.left - pane.right) < 2 &&
      Math.abs(heading.top + action.bottom - pane.top - pane.bottom) < 2;
  }));
  await create.press("Enter");
  await page.getByRole("dialog", { name: "New workspace" }).waitFor();
  await page.keyboard.press("Escape");
  state.workspace = { ...userWorkspace, panes: [] };
  await page.evaluate(() => refreshWorkspace(true));
  await empty.getByRole("button", { name: "Open launch options" }).waitFor();
  await empty.getByRole("button", { name: "Recovery" }).waitFor();
  assert(await empty.locator("#empty-hint").isVisible());
});

test("command search leaves composing keys to the input method", async (t) => {
  const { page } = await start(t);
  await page.getByRole("button", { name: "Search commands", exact: true }).press("Enter");
  const palette = page.getByRole("dialog", { name: "Command palette" });
  const query = palette.getByRole("searchbox", { name: "Search commands" });
  await query.fill("New workspace");
  for (const key of ["ArrowDown", "ArrowUp", "Escape", "Enter"]) {
    const accepted = await query.evaluate((node, key) => node.dispatchEvent(new KeyboardEvent("keydown", {
      key, isComposing: true, bubbles: true, cancelable: true,
    })), key);
    assert(accepted, key);
    assert(await query.evaluate((node) => document.activeElement === node), key);
  }
  await query.press("Enter");
  await page.getByRole("dialog", { name: "New workspace" }).waitFor();
});

test("workspace review reports progress and restores the keyboard trigger after a failed check", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let requested = false;
  const { page } = await start(t, userWorkspace, async (page) => {
    await page.route("**/api/v2/actions/setup.inspect", async (route) => {
      requested = true;
      await held;
      await route.fulfill({ status: 500, json: { error: { code: "io_error", message: "Project check failed." } } });
    }, { times: 1 });
  });
  const create = page.getByRole("dialog", { name: "New workspace" });
  await page.getByRole("button", { name: "New workspace", exact: true }).press("Enter");
  await create.getByLabel("Directory on daemon host").fill("/fixture/focus");
  await create.getByLabel("Name (optional)", { exact: true }).fill("Focus project");
  const review = create.getByRole("button", { name: "Review setup", exact: true });
  const status = create.getByRole("status");
  try {
    await review.press("Enter");
    await poll(() => requested);
    assert(await review.isDisabled());
    assert.notEqual(await create.getAttribute("aria-busy"), "true");
    assert.match(await status.textContent(), /Checking project/);
    assert(await status.evaluate((node) => document.activeElement === node));
  } finally {
    release();
  }
  await review.waitFor();
  await page.waitForFunction(() => document.activeElement?.id === "submit-create");
  assert.match(await status.textContent(), /Project check failed/);
  assert(await review.isEnabled());
  await review.press("Enter");
  await page.getByRole("dialog", { name: "Review setup" }).waitFor();
});

test("setup_open_outcomes on a remote daemon host", async (t) => {
  const { page, calls, state } = await start(t);
  state.inspection = {
    ...inspection,
    host: "remote-build",
    commands: [["agent", ["codex"]], ["service", ["serve"]], ["runner", ["unavailable-command"]]],
    ...setupRecipes(["codex", "serve"]),
    dependency_install: null,
  };
  await page.setViewportSize({ width: 320, height: 420 });
  await page.getByRole("button", { name: "New workspace", exact: true }).click();
  const create = page.getByRole("dialog", { name: "New workspace" });
  await create.getByLabel("Directory on daemon host").fill("/fixture/remote-project");
  await create.getByRole("button", { name: "Review setup", exact: true }).click();
  const review = page.getByRole("dialog", { name: "Review setup" });
  await review.getByText(/remote-build/).waitFor();
  const choices = review.getByRole("region", { name: "Terminal launch choices" });
  await choices.getByText("Missing", { exact: true }).waitFor();
  const details = review.locator("#review-command-details");
  assert.equal(await details.getAttribute("open"), null);
  await choices.getByRole("checkbox", { name: "Start development server" }).check();
  const startTerminals = review.getByRole("button", { name: "Open and start 2 terminals", exact: true });
  const disclose = details.locator("summary");
  const executable = review.getByLabel("Development server executable", { exact: true });
  await disclose.click();
  await executable.fill("");
  await disclose.click();
  await startTerminals.click();
  assert.equal(await details.getAttribute("open"), "");
  assert(!calls.some(({ request }) => request.action === "setup.save_and_launch"));
  await executable.fill("serve");
  await disclose.click();
  await startTerminals.click();
  await review.getByRole("button", { name: "Load current setup" }).click();
  await choices.getByRole("checkbox", { name: "Start coding agent" }).uncheck();
  await review.getByRole("button", { name: "Open without starting terminals", exact: true }).click();
  await review.waitFor({ state: "hidden" });
  const requests = calls.filter(({ request }) => request.action === "setup.save_and_launch").map(({ request }) => request);
  assert.deepEqual(requests.map(({ assignments, launch }) => assignments.filter(({ id }) => launch.includes(id)).map(({ role }) => role)),
    [["agent", "service"], []]);
});

test("setup review offers the daemon's install command and guide for a missing agent", async (t) => {
  const { page, state } = await start(t);
  state.inspection = {
    ...inspection,
    commands: [["agent", ["claude"]], ["service", ["serve"]]],
    ...setupRecipes(["npm", "serve", "sh"], { claude: ["npm", "install", "-g", "@anthropic-ai/claude-code"] }),
  };
  await page.getByRole("button", { name: "New workspace", exact: true }).click();
  const create = page.getByRole("dialog", { name: "New workspace" });
  await create.getByLabel("Directory on daemon host").fill("/fixture/missing-agent");
  await create.getByRole("button", { name: "Review setup", exact: true }).click();
  const review = page.getByRole("dialog", { name: "Review setup" });
  await review.getByRole("button", { name: "Install claude · npm install -g @anthropic-ai/claude-code", exact: true })
    .waitFor();
  assert.equal(await review.getByRole("link", { name: "Official claude setup guide", exact: true }).getAttribute("href"),
    "https://code.claude.com/docs/en/setup");
});

test("setup review keeps actions visible above a long touch draft", async (t) => {
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  const screenshot = screenshotPath("browser-new-workspace.png");
  const { page } = await start(t, userWorkspace, (capture || screenshot) ? (page) => page.emulateMedia({ colorScheme: "dark" }) : undefined);
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  await page.setViewportSize({ width: 320, height: 420 });
  assert(await page.evaluate(() => matchMedia("(pointer: coarse)").matches));
  const create = page.getByRole("dialog", { name: "New workspace" });
  await page.getByRole("button", { name: "New workspace", exact: true }).click();
  if (screenshot) {
    await create.waitFor();
    await captureScreenshot(page, page, { path: screenshot });
  }
  await create.getByLabel("Directory on daemon host").fill("/fixture/long-review");
  await create.getByLabel("Name (optional)", { exact: true }).fill("Long review");
  await create.getByRole("button", { name: "Review setup", exact: true }).click();
  const review = page.getByRole("dialog", { name: "Review setup" });
  const footer = review.locator(".dialog-actions");
  const primary = footer.getByRole("button", { name: "Open and start 1 terminal", exact: true });
  const draft = review.locator("#review-draft");
  const hit = (node) => {
    const rect = node.getBoundingClientRect();
    return node.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
  };
  await review.waitFor();
  if (capture) await page.screenshot({ path: join(capture, "browser-setup-review.png") });
  assert(await primary.evaluate(hit));
  assert(await primary.locator(".review-action-compact").evaluate((node) => node.scrollWidth <= node.clientWidth));
  const actions = footer.getByRole("button");
  const controls = await actions.evaluateAll((buttons) => buttons.map((button) => {
    const { x, y, width, height } = button.getBoundingClientRect();
    const face = getComputedStyle(button, "::after");
    const paintedHeight = Number.parseFloat(face.height) + Number.parseFloat(face.borderTopWidth) +
      Number.parseFloat(face.borderBottomWidth);
    return { label: button.innerText, x, y, width, height, paintedHeight };
  }));
  assert.deepEqual(controls.map(({ label }) => label), ["Back", "Cancel", "Check", "Start 1 terminal"]);
  assert.deepEqual(controls.map(({ y }) => y), [controls[0].y, controls[0].y, controls[2].y, controls[2].y]);
  assert(controls[2].y > controls[0].y && controls[1].x > controls[0].x);
  assert(controls.every(({ width, height, paintedHeight }) =>
    width === controls[0].width && height === 44 && paintedHeight === 29), JSON.stringify(controls));
  const names = ["Back", "Cancel", "Check executables", "Open and start 1 terminal"];
  assert(names.every((name, index) => name.toLowerCase().includes(controls[index].label.toLowerCase())));
  await footer.getByRole("button", { name: names[0], exact: true }).focus();
  for (const name of names.slice(1)) {
    await page.keyboard.press("Tab");
    assert(await footer.getByRole("button", { name, exact: true }).evaluate((node) => node === document.activeElement));
  }
  const heading = review.getByRole("heading", { name: "Review setup" });
  const headingBox = await heading.boundingBox();
  const reviewBox = await review.boundingBox();
  assert.equal(reviewBox.x, 12);
  assert.equal(headingBox.height, 38);
  assert.equal(await heading.evaluate((node) =>
    node.getBoundingClientRect().x + Number.parseFloat(getComputedStyle(node).paddingLeft)), reviewBox.x + 13);
  const before = headingBox.y;
  await review.getByText("Command details", { exact: true }).click();
  assert(await draft.evaluate((node) => {
    node.scrollTop = node.scrollHeight;
    return node.scrollTop > 0;
  }));
  assert.equal((await heading.boundingBox()).y, before);
  assert.equal((await primary.boundingBox()).y, controls[3].y);
  assert(await primary.evaluate(hit));
  if (capture) await page.screenshot({ path: join(capture, "browser-setup-review-scrolled.png") });
  assert(await review.evaluate((node) => node.scrollWidth <= node.clientWidth));

  await page.setViewportSize({ width: 1100, height: 640 });
  assert.deepEqual(await actions.allInnerTexts(), ["Back", "Cancel", "Check executables", "Open and start 1 terminal"]);
  assert.equal(await actions.evaluateAll((buttons) => new Set(buttons.map((button) => button.offsetTop)).size), 1);
  const visibleControls = review.locator("button:visible, input:visible:not([type=checkbox]), select:visible, textarea:visible, .review-choice .checkbox:visible, #review-command-details summary");
  assert(await visibleControls.evaluateAll((nodes) => nodes.every((node) => node.offsetHeight >= 44)));
  await page.setViewportSize({ width: 320, height: 280 });
  await primary.scrollIntoViewIfNeeded();
  assert(await primary.evaluate(hit));
  await footer.getByRole("button", { name: "Back", exact: true }).click();
  await create.waitFor();
});

test("Enter in workspace composer reviews setup and explicit create-only still validates", async (t) => {
  const { page, calls } = await start(t);
  const opener = page.getByRole("button", { name: "New workspace", exact: true });
  const create = page.getByRole("dialog", { name: "New workspace", exact: true });
  const folder = create.getByLabel("Directory on daemon host");
  const name = create.getByLabel("Name (optional)", { exact: true });
  const mutations = () => calls.filter(({ request }) =>
    ["workspace.create", "workspace.create_manual", "workspace.create_and_provision"].includes(request.action));

  await opener.press("Enter");
  assert.equal(await create.locator("#workspace-advanced").getAttribute("open"), null);
  await folder.fill("/fixture/keyboard-review");
  await name.fill("Keyboard review");
  await name.press("Enter");
  const review = page.getByRole("dialog", { name: "Review setup", exact: true });
  await review.waitFor();
  assert(calls.some(({ request }) => request.action === "setup.inspect" && request.root_dir === "/fixture/keyboard-review"));
  assert.deepEqual(mutations(), []);

  await review.getByRole("button", { name: "Back", exact: true }).press("Enter");
  const createOnly = create.getByRole("button", { name: "Create only", exact: true });
  await folder.clear();
  await createOnly.press("Enter");
  assert(await folder.evaluate((node) => !node.validity.valid && document.activeElement === node));
  assert.deepEqual(mutations(), []);
  await folder.fill("/fixture/keyboard-create");
  await name.clear();
  await createOnly.press("Enter");
  await create.waitFor({ state: "hidden" });
  assert.deepEqual(mutations().map(({ request }) => [request.action, request.root_dir, request.name]),
    [["workspace.create_manual", "/fixture/keyboard-create", "keyboard-create"]]);
});

for (const [colorScheme, focusInk] of [
  ["dark", "rgb(165, 179, 188)"], ["light", "rgb(73, 89, 93)"],
]) {
  test(`focused form controls use an underline in the ${colorScheme} theme`, async (t) => {
    const { page } = await start(t, userWorkspace, (page) => page.emulateMedia({ colorScheme }),
      { deviceScaleFactor: 1.5 });
    const create = page.getByRole("dialog", { name: "New workspace" });
    await page.getByRole("button", { name: "New workspace" }).press("Enter");
    const folder = create.getByLabel("Directory on daemon host");
    await folder.focus();
    const fieldStyle = (node) => {
      const field = node.closest(".workspace-composer-field") ?? node;
      return [document.activeElement === node, getComputedStyle(field).boxShadow,
        getComputedStyle(field).outlineStyle, getComputedStyle(node).outlineStyle];
    };
    const underline = focusInk + " 0px -2px 0px 0px inset";
    assert.deepEqual(await folder.evaluate(fieldStyle), [true, underline, "none", "none"]);
    await create.getByText("Advanced workspace options", { exact: true }).press("Enter");
    const preset = create.getByLabel("Default agent");
    await preset.focus();
    assert.deepEqual(await preset.evaluate(fieldStyle), [true, underline, "none", "none"]);
    const cancel = create.getByRole("button", { name: "Cancel", exact: true });
    await cancel.focus();
    assert.deepEqual(await cancel.evaluate((node) => {
      const style = getComputedStyle(node);
      return [node.matches(":focus-visible"), style.outlineStyle, style.boxShadow];
    }), [true, "none", underline]);
    await page.emulateMedia({ forcedColors: "active" });
    assert(await preset.evaluate((node) => {
      node.focus();
      const style = getComputedStyle(node.closest(".workspace-composer-field") ?? node);
      return style.outlineStyle === "none" && style.borderBlockEndColor !== style.borderBlockStartColor;
    }));
    await page.emulateMedia({ forcedColors: "none" });
    await cancel.press("Enter");
    await page.getByRole("button", { name: "New Git worktree" }).press("Enter");
    const worktree = page.getByRole("dialog", { name: "New Git Worktree" });
    const heading = worktree.getByRole("heading", { name: "New Git Worktree" });
    const header = await heading.evaluate((node) => {
      const row = node.getBoundingClientRect();
      const dialog = node.closest("dialog").getBoundingClientRect();
      const style = getComputedStyle(node);
      const icon = getComputedStyle(node, "::before");
      return {
        inset: row.left - dialog.left + parseFloat(style.paddingLeft),
        height: row.height,
        alignment: style.alignItems,
        iconHeight: icon.height,
        gap: style.columnGap,
      };
    });
    assert.deepEqual(header, { inset: 13, height: 38, alignment: "center", iconHeight: "14px", gap: "7px" });
    const branch = worktree.getByLabel("Branch", { exact: true });
    assert.deepEqual(await branch.evaluate(fieldStyle), [true, underline, "none", "none"]);
    const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
    if (capture) {
      await page.setViewportSize({ width: 816, height: 493 });
      await page.screenshot({ path: join(capture, `browser-worktree-focus-${colorScheme}.png`) });
    }
  });
}

test("short New workspace keeps all actions visible with advanced options open", async (t) => {
  const { page } = await start(t, userWorkspace, undefined, { hasTouch: true });
  await page.setViewportSize({ width: 320, height: 420 });
  await page.getByRole("button", { name: "New workspace" }).click();
  const dialog = page.getByRole("dialog", { name: "New workspace" });
  await dialog.getByText("Advanced workspace options", { exact: true }).click();
  await assertDialogActionsVisible(dialog, 3);
  const footer = dialog.locator(".dialog-actions");
  const bounds = await footer.boundingBox();
  await dialog.getByRole("button", { name: "Open and set up later" }).focus();
  await assertDialogActionsVisible(dialog, 3);
  assert.deepEqual(await footer.boundingBox(), bounds);
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-new-workspace-short.png") });
});

test("long saved Agent presets wrap on phones and launch the exact tapped choice", async (t) => {
  const assignments = ["Europe", "US"].map((region, index) => ({
    name: "Backend staging review with remote tools · " + region,
    id: "agent-saved-" + index, role: "agent", argv: ["codex"],
  }));
  const { page, calls } = await start(t, { ...userWorkspace, setup: assignments }, undefined, { hasTouch: true });
  await page.setViewportSize({ width: 320, height: 420 });
  await page.getByRole("button", { name: "Add agent", exact: true }).tap();
  const dialog = page.getByRole("dialog", { name: "Add agent", exact: true });
  const preset = dialog.getByRole("listbox", { name: "Launch preset" });
  await preset.press("End");
  const option = preset.getByRole("option", { name: /Europe/ });
  assert(await option.evaluate((node) => {
    const style = getComputedStyle(node);
    return style.whiteSpace === "normal" && style.overflowWrap === "anywhere";
  }));
  await assertDialogActionsVisible(dialog, 2);
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-add-agent-saved-presets.png") });
  const { x, y, width, height } = await option.boundingBox();
  assert(height >= 44);
  await page.touchscreen.tap(x + width / 2, y + height / 2);
  assert.equal(await preset.inputValue(), "saved:agent-saved-0");
  await dialog.getByRole("button", { name: "Start terminal", exact: true }).tap();
  await dialog.waitFor({ state: "hidden" });
  assert.equal(calls.find(({ request }) => request.action === "setup.launch_assignment").request.expected.id,
    "agent-saved-0");
});

test("short Add terminal keeps actions visible and restores focus after a failed launch", async (t) => {
  const { page } = await start(t, userWorkspace, undefined, { hasTouch: true });
  await page.setViewportSize({ width: 320, height: 420 });
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  await page.route("**/api/v2/actions/terminal.spawn", async (route) => {
    await held;
    await route.fulfill({ status: 400, json: { error: { code: "spawn_failed", message: "Could not start fixture terminal." } } });
  }, { times: 1 });
  await page.getByRole("button", { name: "Add agent", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Add agent" });
  await assertDialogActionsVisible(dialog, 2);
  await dialog.getByLabel("Launch preset").selectOption("custom");
  const executable = dialog.getByLabel("Executable");
  await executable.fill("fixture-command");
  await dialog.getByText("Advanced launch options", { exact: true }).click();
  await dialog.getByLabel("Environment, NAME=value per line").fill("MODE=fixture");
  await assertDialogActionsVisible(dialog, 2);
  const launch = dialog.getByRole("button", { name: "Start terminal" });
  const status = dialog.locator("#pane-status");
  await launch.press("Enter");
  await status.getByText("Starting terminal…").waitFor();
  assert(await status.evaluate((node) => node === document.activeElement));
  await assertDialogActionsVisible(dialog, 2);
  release();
  await status.getByText("Could not start fixture terminal.").waitFor();
  assert(await launch.evaluate((button) => button === document.activeElement));
  assert.equal(await executable.inputValue(), "fixture-command");
  await assertDialogActionsVisible(dialog, 2);
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-add-terminal-short.png") });
});

test("workspace composer uses compact folder-first fields and omits the empty recent list", async (t) => {
  const { page, calls } = await start(t, userWorkspace, async (page) => {
    await page.route("**/api/v2/actions/workspace.recent", (route) => route.fulfill({ json: {
      cursor: fixture.cursor, result: rpc("RecentProjects", []),
    } }));
  });
  await page.setViewportSize({ width: 1200, height: 820 });
  const [recents] = await Promise.all([
    page.waitForResponse((response) => response.url().endsWith("/workspace.recent")),
    page.getByRole("button", { name: "New workspace" }).click(),
  ]);
  await afterBrowserReply(page, recents);
  const create = page.getByRole("dialog", { name: "New workspace" });
  await create.waitFor();
  const folder = create.getByLabel("Directory on daemon host");
  const name = create.getByLabel("Name (optional)", { exact: true });
  assert(await folder.evaluate((node) => node === document.activeElement));
  assert((await folder.boundingBox()).y < (await name.boundingBox()).y);
  assert.equal(await create.locator("#recent-projects").isVisible(), false);
  const bounds = await create.boundingBox();
  assert.equal(bounds.width, 520);
  assert(bounds.height <= 258);
  const fields = create.locator("#workspace-form .dialog-form-fields > .workspace-composer-field");
  const fieldHeights = () => fields.evaluateAll((nodes) => nodes.map((node) => node.offsetHeight));
  assert.deepEqual(await fieldHeights(), [34, 34]);
  const actions = create.locator(".dialog-actions button");
  const actionSizes = await actions.evaluateAll((nodes) =>
    nodes.map((node) => [node.getBoundingClientRect().top, node.offsetHeight]));
  assert.equal(new Set(actionSizes.map(([top]) => top)).size, 1);
  assert(actionSizes.every(([, height]) => height === 29));
  await page.setViewportSize({ width: 350, height: 720 });
  assert(await create.evaluate((node) => node.scrollWidth <= node.clientWidth));
  assert.deepEqual(await fieldHeights(), [34, 34]);
  assert(await actions.evaluateAll((nodes) => nodes.every((node) => node.offsetHeight === 29)));
  assert.equal(await create.getByRole("button", { name: "Open with default terminals" }).isVisible(), false);
  await create.getByText("Advanced workspace options", { exact: true }).click();
  const agent = create.getByLabel("Default agent");
  const agentHeight = () => agent.evaluate((node) => node.parentElement.offsetHeight);
  assert.equal(await agentHeight(), 34);
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  assert(await page.evaluate(() => matchMedia("(pointer: coarse)").matches));
  assert.deepEqual(await fieldHeights(), [44, 44]);
  assert.equal(await agentHeight(), 44);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: false });
  await agent.selectOption("codex");
  await folder.fill("/fixture/compact");
  await name.fill("Compact project");
  await create.getByRole("button", { name: "Open with default terminals" }).click();
  await page.getByRole("heading", { name: "Compact project" }).waitFor();
  assert.equal(calls.find(({ request }) => request.action === "workspace.create_and_provision").request.options.agent, "codex");
});

test("workspace composer scrolls to older projects without moving the form actions", async (t) => {
  const epoch = 1_800_000_000;
  const projects = [0, 60, 120, 3_600, 7_200, 86_400, 172_800, -60].map((age, index) => ({
    name: `Project ${index + 1}`,
    root_dir: `/long/workspaces/organization/department/team/projects/${index + 1}`,
    last_used: epoch - age,
    has_setup: index === 1,
  }));
  const { page, calls } = await start(t, userWorkspace, async (page) => {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.clock.setFixedTime(new Date(epoch * 1000));
    await page.route("**/api/v2/actions/workspace.recent", (route) => route.fulfill({ json: {
      cursor: fixture.cursor, result: rpc("RecentProjects", projects),
    } }));
  });
  await page.setViewportSize({ width: 440, height: 630 });
  await page.getByRole("button", { name: "New workspace" }).click();
  const dialog = page.getByRole("dialog", { name: "New workspace" });
  const first = dialog.getByRole("button", { name: "Project 1", exact: true });
  const last = dialog.getByRole("button", { name: "Project 8", exact: true });
  await last.waitFor();
  const rows = dialog.locator("#recent-list").getByRole("button");
  const ages = ["just now", "1 minute ago", "2 minutes ago", "1 hour ago", "2 hours ago", "yesterday", "2 days ago", "just now"];
  for (const [index, project] of projects.entries()) {
    const row = rows.nth(index);
    const age = row.getByText(ages[index], { exact: true });
    const path = row.getByText(project.root_dir, { exact: true });
    assert(await path.isVisible(), "A recent project should show its folder");
    assert(await age.isVisible(), "A recent project should show when it was used");
    assert.equal(await row.getAttribute("aria-label"), project.name + (project.has_setup ? " · Open saved setup" : ""));
    assert.equal(await row.getAttribute("aria-description"), project.root_dir + " · " + ages[index]);
    assert.equal((await row.boundingBox()).height, 29);
  }
  await page.setViewportSize({ width: 320, height: 630 });
  assert(await last.evaluate((node) => {
    const row = node.getBoundingClientRect();
    const [name, path, age] = node.children;
    return name.getBoundingClientRect().right <= path.getBoundingClientRect().left &&
      path.getBoundingClientRect().right <= age.getBoundingClientRect().left &&
      age.getBoundingClientRect().right <= row.right &&
      path.scrollWidth > path.clientWidth && getComputedStyle(path).direction === "rtl";
  }), "The compact row keeps the folder suffix and the last-used time visible");
  await page.setViewportSize({ width: 440, height: 630 });
  const actions = dialog.locator(".dialog-actions");
  const actionsBefore = await actions.boundingBox();
  assert(actionsBefore.y + actionsBefore.height <= 630);
  await first.focus();
  for (let index = 1; index < projects.length; index++) await page.keyboard.press("ArrowDown");
  assert(await last.evaluate((node) => node === document.activeElement));
  assert(await last.evaluate((node) => {
    const row = node.getBoundingClientRect();
    const list = node.parentElement.getBoundingClientRect();
    return row.top >= list.top && row.bottom <= list.bottom;
  }));
  assert.deepEqual(await actions.boundingBox(), actionsBefore);
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-workspace-recent-projects.png") });
  await last.press("Enter");
  assert.equal(await dialog.getByLabel("Directory on daemon host").inputValue(), projects[7].root_dir);
  await dialog.getByRole("button", { name: "Project 2 · Open saved setup", exact: true }).click();
  await page.getByRole("dialog", { name: "Review setup" }).waitFor();
  assert(calls.some(({ request }) => request.action === "setup.inspect" && request.root_dir === projects[1].root_dir));
});

test("recent projects with the same name show their distinguishing folders at phone width", async (t) => {
  const epoch = 1_800_000_000;
  const folders = ["team-a", "team-b"];
  const projects = folders.map((team) => ({
    name: "API", root_dir: `/srv/${team}/projects/daedalus-suite/services/api`,
    last_used: epoch, has_setup: true,
  }));
  const { page, calls } = await start(t, userWorkspace, async (page) => {
    await page.clock.setFixedTime(new Date(epoch * 1000));
    await page.route("**/api/v2/actions/workspace.recent", (route) => route.fulfill({ json: {
      cursor: fixture.cursor, result: rpc("RecentProjects", projects),
    } }));
  }, { hasTouch: true });
  await page.setViewportSize({ width: 320, height: 640 });
  await page.getByRole("button", { name: "New workspace", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "New workspace", exact: true });
  const rows = dialog.getByRole("button", { name: "API · Open saved setup", exact: true });
  await rows.last().waitFor();
  assert.equal(await rows.count(), 2);

  for (const [index, team] of folders.entries()) {
    const row = rows.nth(index);
    assert.equal(await row.getAttribute("aria-description"), projects[index].root_dir + " · just now");
    assert.equal(await row.locator(".recent-project-name").textContent(), "API");
    assert(await row.evaluate((node) => getComputedStyle(node, "::before").maskImage.includes("/save.svg")));
    const path = row.locator(".recent-project-path");
    assert(await path.evaluate((node, prefix) => {
      const text = node.querySelector("bdi").firstChild;
      const start = text.textContent.indexOf(prefix);
      if (start < 0) return false;
      const range = document.createRange();
      range.setStart(text, start);
      range.setEnd(text, start + prefix.length);
      const full = node.getBoundingClientRect();
      const visible = range.getBoundingClientRect();
      return visible.left >= full.left && visible.right <= full.right;
    }, team), `${team} is fully visible inside its path column`);
  }
  await assertDialogActionsVisible(dialog, 3);
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-recent-project-folders.png") });
  await rows.last().press("Enter");
  await page.getByRole("dialog", { name: "Review setup" }).waitFor();
  assert(calls.some(({ request }) => request.action === "setup.inspect" && request.root_dir === projects[1].root_dir));
});

test("recent project refresh keeps cached rows and the workspace draft through failure and retry", async (t) => {
  const { page } = await start(t, userWorkspace, (page) => page.emulateMedia({ colorScheme: "dark" }));
  await page.setViewportSize({ width: 320, height: 640 });
  const opener = page.getByRole("button", { name: "New workspace", exact: true });
  const dialog = page.getByRole("dialog", { name: "New workspace", exact: true });
  const cached = dialog.getByRole("button", { name: userWorkspace.name, exact: true });
  await opener.click();
  await cached.waitFor();
  await dialog.getByRole("button", { name: "Cancel", exact: true }).click();

  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  await page.route("**/api/v2/actions/workspace.recent", async (route) => {
    await held;
    await route.fulfill({ status: 500, json: { error: { code: "io_error", message: "Fixture recent history unavailable." } } });
  }, { times: 1 });
  await opener.click();
  const status = dialog.locator("#recent-status");
  await status.getByText("Loading recent projects…", { exact: true }).waitFor({ timeout: 3000 });
  assert(await cached.isVisible());
  const folder = dialog.getByLabel("Directory on daemon host");
  await folder.fill("/fixture/draft");
  release();
  await status.getByText("Could not load recent projects.", { exact: true }).waitFor();
  assert(await cached.isVisible());
  assert.equal(await folder.inputValue(), "/fixture/draft");
  assert(await folder.evaluate((node) => node === document.activeElement));
  const retry = dialog.getByRole("button", { name: "Retry recent projects", exact: true });
  assert(await retry.evaluate((node) => {
    const text = document.createRange();
    text.selectNodeContents(node);
    return [...text.getClientRects()].filter((line) => line.width > 0).length === 1;
  }));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-recent-projects-failed.png") });

  await page.route("**/api/v2/actions/workspace.recent", (route) => route.fulfill({ json: {
    cursor: fixture.cursor,
    result: rpc("RecentProjects", [{ name: "Refreshed project", root_dir: "/fixture/refreshed", has_setup: false }]),
  } }), { times: 1 });
  await retry.press("Enter");
  await dialog.getByRole("button", { name: "Refreshed project", exact: true }).waitFor();
  assert.equal(await status.textContent(), "");
  assert.equal(await folder.inputValue(), "/fixture/draft");
  assert(await folder.evaluate((node) => node === document.activeElement));
});

for (const action of ["workspace.recent", "worktree.list"]) {
  for (const outcome of ["success", "failure"]) {
    test(`an older ${action} ${outcome} cannot overwrite a reopened dialog`, async (t) => {
      let release;
      const held = new Promise((resolve) => { release = resolve; });
      t.after(release);
      const { page } = await start(t);
      const recent = action === "workspace.recent";
      const opener = recent ? page.getByRole("button", { name: "New workspace" }) : page.locator("#quick-worktrees");
      const dialog = page.getByRole("dialog", { name: recent ? "New workspace" : "New Git Worktree", exact: true });
      let pending = false;
      await page.route(`**/api/v2/actions/${action}`, async (route) => {
        pending = true;
        await held;
        const headers = { "x-fixture-held": "true" };
        if (outcome === "failure") {
          await route.fulfill({ headers, status: 500, json: { error: { code: "io_error", message: "Old directory request failed." } } });
        } else {
          const stale = recent ? rpc("RecentProjects", [{ name: "Old project", root_dir: "/fixture/old", has_setup: false }]) :
            rpc("Worktrees", [{ path: "/fixture/old", branch: "old-branch", head: "abc", is_primary: false, is_detached: false }]);
          await route.fulfill({ headers, json: { result: stale, cursor: fixture.cursor } });
        }
      }, { times: 1 });
      await opener.click();
      await poll(() => pending);
      await dialog.getByRole("button", { name: "Cancel" }).click();
      await opener.click();
      const current = dialog.getByRole("button", { name: recent ? userWorkspace.name : /main · Primary checkout/ });
      await current.waitFor();
      const late = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
      release();
      await afterBrowserReply(page, await late);
      assert.equal(await current.count(), 1);
      assert.equal(await dialog.getByText(/Old project|old-branch|Old directory request failed/).count(), 0);
    });
  }
}

test("Use template updates while the workspace baseline loads and when Settings is reopened", async (t) => {
  const { page } = await start(t, userWorkspace, (_, state) => {
    state.library = { revision: 2, templates: [{ id: "health", name: "Health", definition: { display: { elements: [] } } }] };
  });
  await page.getByRole("heading", { name: userWorkspace.name }).waitFor();
  await page.evaluate(() => refreshWorkspaceSurface(workspaceId, true));
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  for (let visit = 0; visit < 2; visit++) {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    await page.route("**/api/v2/actions/settings.get", async (route) => {
      const response = await route.fetch();
      await held;
      await route.fulfill({ response });
    }, { times: 1 });
    await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
    await settings.getByRole("button", { name: "Templates", exact: true }).click();
    const use = settings.getByRole("button", { name: "Use template" });
    await use.waitFor();
    assert(await use.isDisabled());
    release();
    await settings.getByText("Loading workspace settings…").waitFor({ state: "hidden" });
    assert(await use.isEnabled());
    await settings.getByRole("button", { name: "Close" }).click();
  }
});

test("Templates lists the same built-in choices shown in desktop Settings", async (t) => {
  const builtins = [
    ["git-worktree", "Git Worktree"], ["cargo-test", "Cargo Test"], ["cargo-check", "Cargo Check"],
    ["clippy", "Clippy"], ["dev-server", "Dev Server"], ["docker-compose", "Docker Compose"],
    ["custom-status", "Custom Status"],
  ];
  const { page } = await start(t, userWorkspace, (_, state) => {
    state.library = {
      revision: 0,
      templates: builtins.map(([id, name]) => ({ id, name, definition: { display: { elements: [] } } })),
    };
  }, { deviceScaleFactor: 1.5, ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 816, height: 568 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Templates", exact: true }).click();
  const library = settings.getByRole("region", { name: "Widget template library" });
  const newTemplate = await library.getByRole("button", { name: "New template", exact: true }).boundingBox();
  const review = await library.getByRole("button", { name: "Review template file", exact: true }).boundingBox();
  assert(newTemplate.x < review.x && newTemplate.y === review.y && newTemplate.height === review.height);
  const choices = library.getByRole("group", { name: "Choose template" });
  await choices.getByRole("button", { name: "Custom Status" }).waitFor();
  assert.deepEqual(await choices.getByRole("button").allTextContents(), builtins.map(([, name]) => name));
  const cargo = choices.getByRole("button", { name: "Cargo Test", exact: true });
  await cargo.press("Enter");
  assert.equal(await cargo.getAttribute("aria-current"), "true");
  assert(await cargo.evaluate((choice) => choice === document.activeElement));
  const actions = library.getByRole("group", { name: "Manage template" });
  const expected = [
    ["Use template", "add"], ["Edit template", "edit"], ["Export template TOML", "sharing"], ["Remove template", "close"],
  ];
  assert.deepEqual(await Promise.all((await actions.getByRole("button").all()).map((control) => control.innerText())), expected.map(([label]) => label));
  const boxes = [];
  for (const [label, icon] of expected) {
    const control = actions.getByRole("button", { name: label, exact: true });
    assert.equal(await control.getAttribute("data-icon"), icon);
    boxes.push(await control.boundingBox());
  }
  assert(boxes[0].x < boxes[1].x && boxes[0].y === boxes[1].y);
  assert(boxes[2].x < boxes[3].x && boxes[2].y === boxes[3].y && boxes[2].y > boxes[0].y);
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  const compact = [
    ["Review template file", "Review file", "folder"], ["Export template TOML", "Export TOML", "sharing"],
    ["Remove template", "Remove", "close"],
  ];
  for (const width of [320, 360, 400]) {
    await page.setViewportSize({ width, height: 640 });
    for (const [label, caption, glyph] of compact) {
      const control = library.getByRole("button", { name: label, exact: true });
      assert.equal(await control.innerText(), caption, `caption at ${width}px`);
      assert(await control.evaluate((button, icon) => {
        const rect = button.getBoundingClientRect();
        const text = document.createRange();
        const painted = [...button.children].find((child) => child.getClientRects().length);
        text.selectNodeContents(painted ?? button);
        return rect.height === 29 && text.getClientRects().length === 1 &&
          getComputedStyle(button, "::before").maskImage.includes(`/workbench-icons/${icon}.svg`);
      }, glyph), `${label} should fit in the standard button at ${width}px`);
    }
    if (capture && width === 320) {
      await actions.scrollIntoViewIfNeeded();
      await page.screenshot({ path: join(capture, "browser-widget-templates-compact.png") });
    }
  }
  await page.setViewportSize({ width: 816, height: 568 });
  const editor = page.getByRole("dialog", { name: "Edit template", exact: true });
  await actions.getByRole("button", { name: "Edit template", exact: true }).press("Enter");
  assert.equal(await editor.getByLabel("Widget name").inputValue(), "Cargo Test");
  for (const [left, right] of [
    ["Refresh seconds", "Output"],
  ]) {
    const first = await editor.getByLabel(left, { exact: true }).boundingBox();
    const second = await editor.getByLabel(right, { exact: true }).boundingBox();
    assert(first.x < second.x && Math.abs(first.y - second.y) < 1, `${left} and ${right} should share a row`);
  }
  const sourceType = editor.getByLabel("Source type", { exact: true });
  await sourceType.selectOption("published");
  const caption = editor.getByLabel("Published status key", { exact: true }).locator("..").getByText("Published status key");
  assert(await caption.evaluate((node) => {
    const range = document.createRange();
    range.selectNodeContents(node);
    return range.getClientRects().length === 1;
  }), "The published status key caption should fit on one line");
  await sourceType.selectOption("command");
  await editor.getByRole("button", { name: "Back to Settings", exact: true }).click();
  assert(await cargo.evaluate((choice) => choice === document.activeElement));
  await choices.getByRole("button", { name: "Git Worktree", exact: true }).click();
  const screenshot = screenshotPath("browser-widget-templates.png");
  if (screenshot) await captureScreenshot(page, settings, { path: screenshot });
  const editorImage = screenshotPath("browser-template-editor.png");
  if (editorImage) {
    await library.getByRole("button", { name: "New template", exact: true }).click();
    const draft = page.getByRole("dialog", { name: "New template", exact: true });
    await draft.getByLabel("Widget name").waitFor();
    await captureScreenshot(page, draft, { path: editorImage });
  }
});
