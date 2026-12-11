const assert = require("node:assert/strict");
const { join } = require("node:path");
const { test } = require("node:test");
const { captureScreenshot, screenshotPath } = require("../docs-screenshot.cjs");
const { afterBrowserReply, fixture, inspection, poll, replacementPane, row, secondPane, spawnedPane, start, userWorkspace } = require("./fixture.cjs");
const { selectTerminalRange } = require("./interactions.cjs");

test("opening for later preserves host environment and the default terminals can start afterward", async (t) => {
  const { page, calls } = await start(t, null);
  await page.setViewportSize({ width: 320, height: 720 });
  await page.getByRole("button", { name: "New workspace" }).click();
  const create = page.getByRole("dialog", { name: "New workspace" });
  await create.getByLabel("Name (optional)", { exact: true }).fill("Deferred setup");
  await create.getByLabel("Directory on daemon host").fill("/fixture/deferred");
  await create.getByText("Advanced workspace options").click();
  await create.getByLabel("Environment on daemon host", { exact: false }).fill("MODE=review\nLABEL=one two");
  await create.getByRole("button", { name: "Open and set up later" }).click();
  await page.getByRole("heading", { name: "Deferred setup" }).waitFor();
  await page.getByRole("button", { name: "Launch and workspace actions", exact: true }).click();
  const actions = page.getByRole("dialog", { name: "Workspace actions", exact: true });
  await actions.getByRole("button", { name: "Start default terminals", exact: true }).click();
  await page.getByText("Default terminals ready.").waitFor();
  await page.getByRole("button", { name: "Agent", exact: true }).waitFor();
  assert.deepEqual(calls.find(({ request }) => request.action === "workspace.create").request, {
    action: "workspace.create", name: "Deferred setup", root_dir: "/fixture/deferred",
    env: { MODE: "review", LABEL: "one two" },
  });
  assert.deepEqual(calls.find(({ request }) => request.action === "workspace.provision").request, {
    action: "workspace.provision", workspace_id: fixture.workspace,
    options: { agent: "shell", cols: 120, rows: 40, launch_project_commands: true },
  });
});

test("Workspace actions and sessions keep order and target the exact saved setup and terminal", async (t) => {
  const setup = [
    { id: "agent-a", name: "Coding Agent", role: "agent", argv: ["codex"] },
    { id: "service-a", name: "Web Service", role: "service", argv: ["serve", "one two"] },
  ];
  const workspace = { ...userWorkspace, setup, panes: [
    { ...userWorkspace.panes[0], session_name: "Review partner" },
    { ...userWorkspace.panes[1], session_name: "Unit tests", has_failure_trace: true },
  ], manifest: { actions: [{ id: "format", label: "Format sources", target: "agent", command: "format" }] } };
  let closed;
  const { page, calls } = await start(t, workspace, async (page, state) => {
    await page.route("**/api/v2/actions/terminal.close", async (route) => {
      closed = route.request().postDataJSON().request;
      state.workspace.panes = state.workspace.panes.filter(({ id }) => id !== closed.pane_id);
      await route.fulfill({ json: { cursor: fixture.cursor, result: { type: "rpc", value: "Ok" } } });
    });
  });
  await page.setViewportSize({ width: 320, height: 420 });
  const launch = page.getByRole("button", { name: "Launch and workspace actions", exact: true });
  const menu = page.getByRole("dialog", { name: "Workspace actions", exact: true });
  const sessions = page.getByRole("dialog", { name: "Workspace sessions", exact: true });
  const open = menu.getByRole("button", { name: "Launch or stop sessions", exact: true });
  const isFocused = (node) => node === document.activeElement;
  await launch.press("Enter");
  await open.waitFor();
  assert(await menu.getByRole("heading").evaluate((heading) => {
    const header = heading.parentElement;
    const hint = header.nextElementSibling;
    return getComputedStyle(header).borderBottomWidth === "1px" &&
      getComputedStyle(hint).borderBottomWidth === "0px";
  }), "The shortcut hint belongs below the title divider.");
  assert(await open.evaluate(isFocused));
  assert.deepEqual((await menu.locator("#workspace-menu-content").getByRole("button").allTextContents()).slice(0, 3),
    ["Launch or stop sessions", "Project actions", "Workspace settings"]);
  await open.press("End");
  assert(await menu.getByRole("button", { name: "Close workspace", exact: true }).evaluate(isFocused));
  await page.keyboard.press("Home");
  await page.keyboard.press("Enter");
  const choices = sessions.getByRole("group", { name: "Session choices" });
  assert.deepEqual(await choices.getByRole("button").allTextContents(), [
    "Launch Coding Agent · agent", "Launch Web Service · service", "Stop Review partner", "Stop Unit tests", "View failure · Unit tests",
  ]);
  assert(await sessions.evaluate((node) => node.scrollWidth <= node.clientWidth));
  const first = choices.getByRole("button", { name: "Launch Coding Agent · agent", exact: true });
  assert((await first.boundingBox()).height >= 44 && await first.evaluate(isFocused));
  await page.keyboard.press("Escape");
  await menu.waitFor();
  assert(await open.evaluate(isFocused));
  const project = menu.getByRole("button", { name: "Project actions", exact: true });
  await project.press("Enter");
  await page.getByRole("dialog", { name: "Project actions", exact: true }).waitFor();
  await page.keyboard.press("Escape");
  await menu.waitFor();
  assert(await project.evaluate(isFocused));
  await open.press("Enter");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await page.getByText("Terminal started.", { exact: true }).waitFor();
  const spawn = calls.find(({ request }) => request.action === "setup.launch_assignment").request;
  assert.deepEqual([spawn.workspace_id, spawn.expected], [fixture.workspace, setup[1]]);
  await page.getByTestId("terminal-" + spawnedPane).getByText("Web Service", { exact: true }).waitFor();

  await launch.press("Enter");
  await open.press("Enter");
  await choices.getByRole("button", { name: "View failure · Unit tests", exact: true }).press("Enter");
  const failure = page.getByRole("dialog", { name: "Runner failure", exact: true });
  await failure.getByText("Expected marker was absent").waitFor();
  await page.keyboard.press("Escape");
  await launch.press("Enter");
  await open.press("Enter");
  await choices.getByRole("button", { name: "Stop Unit tests", exact: true }).press("Enter");
  const close = page.getByRole("dialog", { name: "Close terminal?", exact: true });
  await close.locator("#close-pane-target").getByText("Unit tests", { exact: true }).waitFor();
  assert.equal(closed, undefined);
  await close.getByRole("button", { name: "Close terminal", exact: true }).click();
  await close.waitFor({ state: "hidden" });
  assert.equal(closed.pane_id, secondPane);
});

test("Workspace actions rechecks the exact manifest command and workspace before continuing", async (t) => {
  const action = { id: "format", label: "Format sources", target: "agent", command: "format", shortcut: "F8" };
  const workspace = { ...userWorkspace, manifest: { actions: [action] } };
  const other = { ...userWorkspace, id: "11111111-2222-4333-8444-555555555555", name: "Other project" };
  const { page, calls, state } = await start(t, workspace, (_, state) => { state.workspaces = [workspace, other]; });
  const launch = page.getByRole("button", { name: "Launch and workspace actions", exact: true });
  const menu = page.getByRole("dialog", { name: "Workspace actions", exact: true });
  await launch.press("Enter");
  await menu.getByRole("button", { name: "Project actions", exact: true }).press("Enter");
  state.workspace = { ...workspace, manifest: { actions: [{ ...action, shortcut: "F9" }] } };
  state.workspaces = [state.workspace, other];
  await page.evaluate(() => refreshWorkspace(true));
  await page.getByRole("button", { name: "Format sources", exact: true }).press("Enter");
  await page.getByText("This project action changed. Open Launch again.", { exact: true }).waitFor();
  assert(!calls.some(({ request }) => request.action === "workspace.run_manifest_action"));
  await launch.press("Enter");
  await page.evaluate(async (id) => chooseWorkspace(id), other.id);
  await menu.getByRole("button", { name: "Workspace settings", exact: true }).press("Enter");
  await page.getByText("The workspace changed. Open Launch again.", { exact: true }).waitFor();
  assert(!await page.getByRole("dialog", { name: "Workspace settings", exact: true }).isVisible());
});

test("saved runners picker scrolls and launches the exact keyboard or pointer choice", async (t) => {
  const runners = ["Unit tests", "Integration tests", ...Array.from({ length: 10 }, (_, index) => "Other checks " + (index + 1))]
    .map((name, index) => ({ id: "runner-" + index, name, role: "runner", argv: ["test", "--set", String(index)] }));
  const panes = [userWorkspace.panes[0], { ...userWorkspace.panes[1], id: replacementPane }];
  const { page, calls } = await start(t, { ...userWorkspace, panes, setup: runners }, (page) => page.emulateMedia({ colorScheme: "light" }));
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  await page.setViewportSize({ width: 320, height: 420 });
  const launcher = page.getByRole("button", { name: "Launch and workspace actions", exact: true });
  const menu = page.getByRole("dialog", { name: "Workspace actions" });
  const chooser = menu.getByRole("button", { name: "Run saved tests", exact: true });
  const picker = page.getByRole("dialog", { name: "Saved runners", exact: true });
  const list = picker.locator("#saved-runner-options");
  const first = picker.getByRole("button", { name: "Unit tests", exact: true });
  const second = picker.getByRole("button", { name: "Integration tests", exact: true });
  const last = picker.getByRole("button", { name: "Other checks 10", exact: true });
  const close = picker.getByRole("button", { name: "Close", exact: true });
  const focused = (node) => node === document.activeElement;
  const requests = () => calls.filter(({ request }) => request.action === "setup.launch_runner");
  await launcher.press("Enter");
  await chooser.press("Enter");
  await menu.waitFor({ state: "hidden" });
  await picker.waitFor();
  assert(await first.evaluate(focused));
  assert((await first.boundingBox()).height >= 44 && (await close.boundingBox()).height >= 44);
  await first.press("ArrowDown");
  assert(await second.evaluate(focused));
  assert.deepEqual(await second.evaluate((node) => {
    const style = getComputedStyle(node);
    return [style.borderInlineStartWidth, style.borderInlineStartColor, style.outlineStyle];
  }), ["2px", "rgb(0, 116, 74)", "none"]);
  await page.emulateMedia({ forcedColors: "active" });
  assert(await second.evaluate((node) => getComputedStyle(node).borderInlineStartColor !== "rgba(0, 0, 0, 0)"));
  await page.emulateMedia({ forcedColors: "none" });
  await second.press("End");
  assert(await last.evaluate(focused));
  assert(await list.evaluate((node) => node.scrollTop > 0));
  await last.press("Home");
  assert(await first.evaluate(focused));
  const bounds = await list.boundingBox();
  await page.mouse.move(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2);
  await page.mouse.wheel(0, 400);
  await page.waitForFunction(() => document.getElementById("saved-runner-options").scrollTop > 0);
  assert(await close.evaluate((node) => {
    const rect = node.getBoundingClientRect();
    return node.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
  }));
  assert(await picker.evaluate((node) => node.scrollWidth <= node.clientWidth));
  await page.keyboard.press("Escape");
  await menu.waitFor();
  assert(await chooser.evaluate(focused));
  assert.deepEqual(requests(), []);

  await chooser.press("Enter");
  await first.press("ArrowDown");
  await second.press("Enter");
  await page.getByText("Saved tests started.").waitFor();
  assert.equal(requests().length, 1);
  assert.deepEqual(requests()[0].request.expected, runners[1]);
  assert.equal(requests()[0].request.workspace_id, fixture.workspace);
  const launched = page.getByTestId("terminal-" + secondPane);
  await launched.getByText("Runner 2", { exact: true }).waitFor();
  assert.equal(await launched.getAttribute("aria-current"), "true");

  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: false });
  await page.setViewportSize({ width: 1280, height: 800 });
  const commands = page.getByRole("button", { name: "Search commands", exact: true });
  await commands.press("Enter");
  const commandPalette = page.getByRole("dialog", { name: "Command palette" });
  await commandPalette.getByRole("button", { name: "Run saved tests", exact: true }).click();
  assert.equal((await picker.boundingBox()).width, 380);
  assert.equal((await first.boundingBox()).height, 29);
  await page.keyboard.press("Escape");
  await picker.waitFor({ state: "hidden" });
  await page.waitForFunction(() => document.activeElement?.id === "open-commands");
  assert.equal(requests().length, 1);
  await commands.press("Enter");
  await commandPalette.getByRole("button", { name: "Run saved tests", exact: true }).click();
  await first.click();
  await poll(() => requests().length === 2);
  assert.deepEqual(requests()[1].request.expected, runners[0]);
});

test("review launches an installer and workspace actions launch a saved runner and send a manifest action", async (t) => {
  const runner = { id: "tests", name: "Unit tests", role: "runner", argv: ["test", "--unit"] };
  const workspace = {
    ...userWorkspace, panes: userWorkspace.panes.slice(0, 1), setup: [runner],
    manifest: { actions: [{ id: "format", label: "Format sources", target: "agent", command: "format" }] },
  };
  const { page, calls, state } = await start(t, workspace);
  state.inspection = { ...inspection, dependency_install: ["sh", "-c", "install fixture"] };
  const actions = page.getByRole("button", { name: "Workspace actions" });
  await page.setViewportSize({ width: 1200, height: 820 });
  await actions.click();
  const menu = page.getByRole("dialog", { name: "Workspace actions" });
  const savedRunner = menu.getByRole("button", { name: "Run saved tests", exact: true });
  await savedRunner.waitFor();
  assert.equal((await menu.boundingBox()).width, 380);
  assert.equal((await savedRunner.boundingBox()).height, 29);
  await savedRunner.press("Enter");
  await page.getByText("Saved tests started.").waitFor();
  await page.getByRole("button", { name: "Runner", exact: true }).waitFor();
  await actions.click();
  await menu.getByRole("button", { name: "Project actions", exact: true }).click();
  await page.getByRole("button", { name: "Format sources" }).click();
  await page.getByText("Project action sent to its terminal.").waitFor();
  await actions.click();
  await page.getByRole("button", { name: "Review saved setup" }).click();
  const review = page.getByRole("dialog", { name: "Review setup" });
  await review.getByRole("button", { name: "Install project dependencies", exact: false }).click();
  await review.getByText("Installer started in a terminal.", { exact: false }).waitFor();
  await review.getByRole("button", { name: "Cancel", exact: true }).click();
  await page.getByTestId("terminal-output").getByText("Installer output", { exact: false }).waitFor();

  const saved = calls.find(({ request }) => request.action === "setup.launch_runner").request;
  assert.equal(saved.workspace_id, fixture.workspace);
  assert.deepEqual(saved.expected, runner);
  assert(Number.isInteger(saved.cols) && Number.isInteger(saved.rows));
  assert.deepEqual(calls.find(({ request }) => request.action === "workspace.run_manifest_action").request, {
    action: "workspace.run_manifest_action", workspace_id: fixture.workspace, action_id: "format",
  });
  assert.deepEqual(calls.find(({ request }) => request.action === "setup.install").request, {
    action: "setup.install", workspace_id: fixture.workspace, argv: ["sh", "-c", "install fixture"], cols: 120, rows: 40,
  });
});

test("terminal launch, actions, and close use compact picker and confirmation chrome", async (t) => {
  const { page, calls } = await start(t);
  await page.setViewportSize({ width: 1440, height: 900 });
  const add = page.getByRole("button", { name: "Add terminal", exact: true });
  await add.press("Enter");
  const launch = page.getByRole("dialog", { name: "Add terminal" });
  assert.equal((await launch.boundingBox()).width, 380);
  const presets = launch.getByRole("listbox", { name: "Launch preset" });
  assert.equal(await presets.inputValue(), "shell");
  await presets.selectOption("custom");
  await launch.getByLabel("Executable").fill("test");
  await launch.getByText("Advanced launch options").click();
  await launch.getByLabel("Shell path on daemon host").waitFor();
  await page.keyboard.press("Escape");
  assert(await add.evaluate((node) => node === document.activeElement));

  const tools = page.getByRole("button", { name: "Terminal actions" });
  await tools.press("Enter");
  const menu = page.getByRole("dialog", { name: "Terminal actions" });
  assert.equal((await menu.boundingBox()).width, 380);
  await menu.getByRole("button", { name: "Close terminal", exact: true }).press("Enter");
  const confirm = page.getByRole("dialog", { name: "Close terminal?" });
  assert.deepEqual(await confirm.evaluate((node) => [node.offsetWidth, node.offsetHeight]), [440, 272]);
  const cancel = confirm.getByRole("button", { name: "Cancel" });
  assert(await cancel.evaluate((node) => node === document.activeElement));
  assert.deepEqual(await cancel.evaluate((node) => {
    const style = getComputedStyle(node);
    return [style.outlineStyle, style.boxShadow, style.borderTopColor];
  }), ["none", "rgb(73, 89, 93) 0px -2px 0px 0px inset", "rgb(129, 143, 152)"]);

  await page.setViewportSize({ width: 320, height: 640 });
  assert((await confirm.boundingBox()).width <= 296);
  assert((await cancel.boundingBox()).height >= 44);
  const heading = confirm.getByRole("heading", { name: "Close terminal?" });
  assert.deepEqual(await heading.evaluate((node) => {
    const row = node.getBoundingClientRect();
    const dialog = node.closest("dialog").getBoundingClientRect();
    const style = getComputedStyle(node);
    return [
      row.left - dialog.left + parseFloat(style.paddingLeft),
      row.height, style.alignItems, style.columnGap, getComputedStyle(node, "::before").height,
    ];
  }), [13, 38, "center", "7px", "14px"]);
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.screenshot({ path: join(capture, "browser-confirmation-header-compact.png") });
  }
  await page.keyboard.press("Escape");
  assert(await tools.evaluate((node) => node === document.activeElement));
  assert(!calls.some(({ request }) => ["terminal.spawn", "terminal.close"].includes(request.action)));
});

test("workspace tools use compact modal chrome and keep touch controls reachable", async (t) => {
  const { page } = await start(t);
  await page.setViewportSize({ width: 1440, height: 900 });
  const terminalTools = page.getByRole("button", { name: "Terminal actions", exact: true });
  await terminalTools.click();
  const tools = page.getByRole("dialog", { name: "Terminal actions" });
  assert.equal(await tools.getByRole("button", { name: "Preview workspace PNG", exact: true }).count(), 0);
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => document.activeElement?.id === "terminal-tools");

  await page.getByRole("button", { name: "Activity", exact: true }).click();
  const journal = page.getByRole("dialog", { name: "Workspace activity" });
  assert.equal(await journal.getByRole("heading").evaluate((node) => getComputedStyle(node).fontWeight), "400");
  const refresh = journal.getByRole("button", { name: "Check for new activity", exact: true });
  assert.equal(await refresh.innerText(), "");
  assert.equal(await refresh.getAttribute("data-icon"), "refresh");

  await page.setViewportSize({ width: 320, height: 720 });
  assert((await journal.boundingBox()).width <= 296);
  assert((await journal.getByRole("button", { name: "Close", exact: true }).boundingBox()).height >= 44);
  const refreshBounds = await refresh.boundingBox();
  assert(refreshBounds.width >= 44 && refreshBounds.height >= 44);
  assert(await journal.evaluate((node) => node.scrollWidth <= node.clientWidth));
});

test("launch_named_targets reviews a named focused terminal before replacement", async (t) => {
  const { page, calls } = await start(t, {
    ...userWorkspace,
    panes: userWorkspace.panes.map((pane, index) => ({
      ...pane, role: "agent", session_name: index ? "Second agent" : "Review agent",
    })),
  });
  await page.getByRole("button", { name: "Add agent", exact: true }).click();
  const add = page.getByRole("dialog", { name: "Add agent", exact: true });
  await add.getByText("Replacing stops Review agent’s process.", { exact: true }).waitFor();
  await add.getByRole("button", { name: "Replace focused terminal · Review agent", exact: true }).click();
  const replacement = page.getByRole("dialog", { name: "Replace agent", exact: true });
  const confirm = replacement.getByRole("button", { name: "Replace terminal", exact: true });
  await page.evaluate((pane) => setPane(pane), secondPane);
  await confirm.click();
  await replacement.getByText("The terminal selection changed. Reopen the dialog to continue.", { exact: true }).waitFor();
  assert(!calls.some(({ request }) => request.action === "terminal.replace_agent"));
  await replacement.getByRole("button", { name: "Cancel", exact: true }).click();
  await page.getByRole("button", { name: "Add agent", exact: true }).click();
  await add.getByRole("button", { name: "Replace focused terminal · Second agent", exact: true }).click();
  await replacement.getByLabel("Launch preset").selectOption("claude");
  await confirm.click();
  await page.getByText("Agent replaced.", { exact: true }).waitFor();
  assert.deepEqual(calls.filter(({ request }) => request.action === "terminal.replace_agent")
    .map(({ request }) => [request.old_pane_id, request.command]), [[secondPane, ["claude"]]]);
});

test("Add agent follows the Agent header and launches only an Agent", async (t) => {
  const [agent, runner] = userWorkspace.panes;
  const workspace = { ...userWorkspace, setup: [
    { id: "agent-setup", name: "Review agent", role: "agent", argv: ["codex"] },
    { id: "runner-setup", name: "Build checks", role: "runner", argv: ["make", "check"] },
  ] };
  const { page, state, calls } = await start(t, workspace);
  const add = page.getByRole("button", { name: "Add agent", exact: true });
  const dialog = page.getByRole("dialog", { name: "Add agent", exact: true });
  await add.press("Enter");
  assert.equal(await dialog.getByLabel("Role").inputValue(), "agent");
  assert(await dialog.getByLabel("Role").isDisabled());
  assert(await dialog.getByRole("option", { name: "Review agent · Saved" }).count());
  assert.equal(await dialog.getByRole("option", { name: "Build checks · Saved" }).count(), 0);
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => document.activeElement?.id === "terminal-add-agent");
  assert(!calls.some(({ request }) => request.action === "terminal.spawn"));
  assert.equal(await page.locator("#pane-id").textContent(), agent.id);

  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  await page.getByTestId("terminal-" + runner.id).press("Enter");
  const agentSlot = page.getByRole("region", { name: "Agent terminal", exact: true });
  assert.equal(await agentSlot.getByRole("button", { name: "Add agent", exact: true }).count(), 1);
  await add.press("Enter");
  state.workspace = { ...workspace, panes: [runner] };
  await page.evaluate(() => refreshWorkspace(true));
  await page.locator('.split-empty[data-slot="agent"]').waitFor();
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => document.activeElement?.id === "terminal-add-agent");
  assert.equal(await agentSlot.getByRole("button", { name: "Focus Agent terminal" }).count(), 0);
  await page.setViewportSize({ width: 320, height: 720 });
  const bounds = await add.boundingBox();
  assert(bounds.width >= 44 && bounds.height >= 44);
  assert.equal((await add.getByText("Add agent", { exact: true }).boundingBox()).height, 29);
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await add.press("Enter");
  assert.equal(await page.locator("#pane-id").textContent(), runner.id);
  await dialog.getByRole("button", { name: "Start terminal", exact: true }).press("Enter");
  await page.getByText("Terminal started.", { exact: true }).waitFor();
  const launch = calls.find(({ request }) => request.action === "terminal.spawn");
  assert.equal(launch.request.role, "agent");
  assert.equal(launch.request.workspace_id, workspace.id);
});

test("terminal controls spawn and replace panes, load a snapshot and render workspace PNG pixels", async (t) => {
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    state.snapshotFallback = true;
    await page.route("**/api/v2/actions/terminal.updates", async (route) => {
      const response = await route.fetch();
      if (route.request().postDataJSON().request.pane_id !== replacementPane) return route.fulfill({ response });
      const body = await response.json();
      const grid = body.result.value.snapshot;
      if (grid) grid.rows_data[2] = row("reports/plot.png", 2, 14);
      await route.fulfill({ response, json: body });
    });
  });
  const output = page.getByTestId("terminal-output");
  await output.getByText("Fallback snapshot", { exact: false }).waitFor();
  await page.getByRole("button", { name: "Add terminal", exact: true }).click();
  let terminal = page.getByRole("dialog", { name: "Add terminal" });
  await terminal.getByLabel("Role").selectOption("runner");
  await terminal.getByLabel("Launch preset").selectOption("custom");
  await terminal.getByLabel("Executable").fill("test");
  await terminal.getByLabel("Arguments, one per line").fill("--pattern\none two");
  await terminal.getByText("Advanced launch options").click();
  await terminal.getByLabel("Shell path on daemon host").fill("/bin/sh");
  await terminal.getByLabel("Environment, NAME=value per line").fill("MODE=review");
  const screenshot = screenshotPath("browser-custom-terminal.png");
  if (screenshot) await captureScreenshot(page, terminal, { path: screenshot });
  await terminal.getByRole("button", { name: "Start terminal" }).click();
  await page.getByText("Terminal started.").waitFor();
  await output.getByText("Started runner output", { exact: false }).waitFor();
  await page.getByRole("button", { name: "Agent", exact: true }).click();
  const tools = page.getByRole("button", { name: "Terminal actions" });
  await tools.click();
  const actionsImage = screenshotPath("browser-terminal-actions.png");
  if (actionsImage) await captureScreenshot(page, page.getByRole("dialog", { name: "Terminal actions" }), { path: actionsImage });
  await page.getByRole("button", { name: "Replace agent", exact: true }).click();
  terminal = page.getByRole("dialog", { name: "Replace agent" });
  await terminal.getByLabel("Launch preset").selectOption("claude");
  await terminal.getByRole("button", { name: "Replace terminal" }).click();
  await page.getByText("Agent replaced.").waitFor();
  await output.getByText("Replacement output", { exact: false }).waitFor();
  await page.getByRole("button", { name: "Find", exact: true }).click();
  const link = output.getByRole("link", { name: "reports/plot.png", exact: true });
  await link.press("Enter");
  const preview = page.locator("#terminal-area").getByRole("region", { name: "Image preview", exact: true });
  const canvas = preview.getByRole("img", { name: "Image from the workspace" });
  await canvas.waitFor();
  assert.equal(await page.locator("#toggle-search").getAttribute("aria-expanded"), "false");
  assert.deepEqual(await canvas.evaluate((node) => Array.from(node.getContext("2d").getImageData(0, 0, 1, 1).data)),
    [17, 93, 185, 255]);
  const closePreview = page.getByRole("navigation", { name: "Terminals", exact: true }).getByRole("button", { name: "Close image preview", exact: true });
  assert(await closePreview.evaluate((node) => node === document.activeElement));
  await closePreview.press("Escape");
  await preview.waitFor({ state: "hidden" });
  assert(await link.evaluate((node) => node === document.activeElement));

  for (const action of ["terminal.spawn", "terminal.replace_agent"]) {
    const { workspace_id, cols, rows, ...fields } = calls.find(({ request }) => request.action === action).request;
    assert.equal(workspace_id, fixture.workspace);
    assert(Number.isInteger(cols) && Number.isInteger(rows));
    assert.deepEqual(fields, action === "terminal.spawn" ? {
      action, role: "runner", command: ["test", "--pattern", "one two"], shell: "/bin/sh", env: { MODE: "review" },
    } : { action, old_pane_id: fixture.pane, command: ["claude"] });
  }
  assert.deepEqual(calls.find(({ request }) => request.action === "terminal.snapshot").request,
    { action: "terminal.snapshot", pane_id: fixture.pane });
  assert.deepEqual(calls.find(({ request }) => request.action === "terminal.preview_image").request,
    { action: "terminal.preview_image", workspace_id: fixture.workspace, path: "reports/plot.png" });
});

test("clicking a wrapped PNG path previews it in the web workbench", async (t) => {
  const { page, calls } = await start(t, userWorkspace, async (page) => {
    await page.route("**/api/v2/actions/terminal.updates", async (route) => {
      const request = route.request().postDataJSON().request;
      const response = await route.fetch();
      if (request.after != null) return route.fulfill({ response });
      const body = await response.json();
      body.result.value.snapshot.rows_data.splice(0, 2,
        { ...row("reports/  ", 0, 12), wraps: true, wrap_column: 8 },
        row("build.PNG", 1, 13));
      body.result.value.snapshot.rows_data[2] = {
        ...row("Build report", 2, 14),
        links: [{ start: 0, end: 12, url: "file:///workspace/Build%20report.png" }],
      };
      await route.fulfill({ response, json: body });
    });
  });
  await page.setViewportSize({ width: 320, height: 400 });
  const link = page.getByTestId("terminal-output").getByRole("link", { name: "build.PNG", exact: true });
  await link.press("Enter");
  await page.getByRole("img", { name: "Image from the workspace", exact: true }).waitFor();
  assert((await page.locator("#image-peek").boundingBox()).height >= 120);
  assert.equal(await page.locator("dialog[open]").count(), 0);
  assert.equal(calls.find(({ request }) => request.action === "terminal.preview_image").request.path, "reports/build.PNG");
  const tabs = page.getByRole("navigation", { name: "Terminals", exact: true });
  const imageTab = tabs.getByRole("button", { name: "build.PNG", exact: true });
  assert.equal(await imageTab.getAttribute("aria-current"), "true");
  assert(await imageTab.evaluate((node) => {
    const glyph = getComputedStyle(node, "::before");
    return glyph.width === "14px" && glyph.maskImage.includes("/workbench-icons/image.svg");
  }));
  assert((await page.request.get(new URL("/workbench-icons/image.svg", page.url()).href)).ok());
  await tabs.getByRole("button", { name: "Agent", exact: true }).press("Enter");
  await page.getByRole("region", { name: "Image preview", exact: true }).waitFor({ state: "hidden" });
  await link.waitFor();
  await page.getByRole("button", { name: "Find", exact: true }).press("Enter");
  await imageTab.press("Enter");
  assert(await imageTab.evaluate((node) => node === document.activeElement));
  await page.getByRole("img", { name: "Image from the workspace", exact: true }).waitFor();
  assert.equal(calls.filter(({ request }) => request.action === "terminal.preview_image").length, 1);
  await page.getByRole("button", { name: "Close image preview" }).click();
  assert(await link.evaluate((node) => node === document.activeElement));
  const labeled = page.getByRole("link", { name: "Build report", exact: true });
  await labeled.press("Enter");
  await page.getByRole("img", { name: "Image from the workspace", exact: true }).waitFor();
  assert.equal(calls.filter(({ request }) => request.action === "terminal.preview_image").at(-1).request.path,
    "/workspace/Build report.png");
});

test("external terminal removal moves focus from an output link to the replacement tab", async (t) => {
  const { page, state, calls } = await start(t, structuredClone(userWorkspace), (_, state) => {
    state.copyRows = [row("reports/plot.png", 0, 12)];
  });
  const tabs = page.getByRole("navigation", { name: "Terminals", exact: true });
  const agent = tabs.getByTestId("terminal-" + fixture.pane);
  const runner = tabs.getByTestId("terminal-" + secondPane);
  const link = page.locator('#screen a[data-preview-image="reports/plot.png"]').first();
  await link.focus();
  assert.equal(await agent.getAttribute("aria-current"), "true");
  assert(await link.evaluate((node) => node === document.activeElement));
  state.workspace.panes = state.workspace.panes.filter(({ id }) => id !== fixture.pane);
  state.eventGap = true;
  await agent.waitFor({ state: "detached" });
  assert.equal(await runner.getAttribute("aria-current"), "true");
  assert(await runner.evaluate((node) => node === document.activeElement));
  await page.keyboard.press("a");
  assert(!calls.some(({ request }) => request.action === "terminal.input"));
});

test("the close command dismisses the selected image without offering to stop its terminal", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.copyRows = [row("reports/plot.png", 0, 12)];
  });
  const link = page.locator('#screen a[data-preview-image="reports/plot.png"]').first();
  await link.press("Enter");
  const preview = page.getByRole("region", { name: "Image preview", exact: true });
  await preview.waitFor();
  const closeFromPalette = async (label) => {
    await page.getByRole("button", { name: "Search commands", exact: true }).press("Enter");
    const palette = page.getByRole("dialog", { name: "Command palette" });
    const query = palette.getByRole("searchbox", { name: "Search commands" });
    await query.fill("Close terminal");
    if (label === "Close image preview") {
      assert.equal(await palette.getByRole("button", { name: "Close terminal", exact: true }).count(), 0);
    }
    await palette.getByRole("button", { name: label, exact: true }).press("Enter");
  };
  const confirmation = page.getByRole("dialog", { name: "Close terminal?" });
  await closeFromPalette("Close image preview");
  assert(!await confirmation.isVisible());
  await preview.waitFor({ state: "hidden" });
  assert(await link.evaluate((node) => node === document.activeElement));
  assert(!calls.some(({ request }) => request.action === "terminal.close"));
  await link.press("Enter");
  await preview.waitFor();
  await page.keyboard.press("Control+Shift+X");
  await preview.waitFor({ state: "hidden" });
  assert(!await confirmation.isVisible());
  assert(await link.evaluate((node) => node === document.activeElement));
  await closeFromPalette("Close terminal");
  await confirmation.waitFor();
  assert(!calls.some(({ request }) => request.action === "terminal.close"));
  await confirmation.getByRole("button", { name: "Cancel", exact: true }).click();
});

test("selecting a PNG path does not open a preview or expose a path entry form", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.copyRows = [row("reports/plot.png", 0, 12)];
  });
  await page.locator('#screen a[data-preview-image="reports/plot.png"]').first().waitFor();
  await selectTerminalRange(page, "#screen", [0, 0], [0, 16], true);
  assert(!calls.some(({ request }) => request.action === "terminal.preview_image"));
  assert.equal(await page.getByLabel("PNG path in the workspace").count(), 0);
  assert.equal(await page.locator("#image-peek").isVisible(), false);
});

test("a delayed PNG link cannot replace a newer Find session", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let received = false;
  const { page } = await start(t, userWorkspace, async (page, state) => {
    state.copyRows = [row("reports/plot.png", 0, 12)];
    await page.route("**/api/v2/actions/terminal.preview_image", async (route) => {
      const response = await route.fetch();
      received = true;
      await held;
      await route.fulfill({ response });
    });
  });
  const output = page.locator('#screen a[data-preview-image="reports/plot.png"]').first();
  await output.waitFor();
  await output.press("Enter");
  await poll(() => received);
  const find = page.getByRole("button", { name: "Find", exact: true });
  await find.click();
  const reply = page.waitForResponse((response) => response.url().endsWith("/terminal.preview_image"));
  release();
  await afterBrowserReply(page, await reply);
  assert.equal(await find.getAttribute("aria-expanded"), "true");
  assert(await page.getByRole("searchbox", { name: "Find terminal text" }).evaluate(node => node === document.activeElement));
  assert.equal(await page.locator("#image-peek").isVisible(), false);
});

test("switching pane closes the image preview and ignores its late reply", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let received = false;
  const { page } = await start(t, userWorkspace, async (page, state) => {
    state.copyRows = [row("reports/plot.png", 0, 12)];
    await page.route("**/api/v2/actions/terminal.preview_image", async (route) => {
      const response = await route.fetch();
      received = true;
      await held;
      await route.fulfill({ response });
    });
  });
  const output = page.locator('#screen a[data-preview-image="reports/plot.png"]').first();
  await output.waitFor();
  await output.press("Enter");
  await poll(() => received);
  await page.getByTestId("terminal-" + secondPane).click();
  await page.waitForFunction((pane) => document.querySelector("#pane-id")?.textContent === pane, secondPane);
  const reply = page.waitForResponse((response) => response.url().endsWith("/terminal.preview_image"));
  release();
  await afterBrowserReply(page, await reply);
  assert.equal(await page.locator("#pane-id").textContent(), secondPane);
  assert.equal(await page.locator("#image-peek").isVisible(), false);
  assert.equal(await page.getByTestId("terminal-image-preview").count(), 0);
});

test("tall PNG previews stay inside the active Split pane at desktop and phone widths", async (t) => {
  const { page } = await start(t, userWorkspace, async (page, state) => {
    state.settings.document.layout = { split_view: true, splits: { right_row: 850, upper: 450, lower: 850 } };
    state.copyRows = [row("tall.png", 0, 12)];
    await page.route("**/api/v2/actions/terminal.preview_image", async (route) => {
      const response = await route.fetch();
      const reply = await response.json();
      reply.result.value.ImagePreview = {
        width: 40, height: 100, rgba: Array(4000).fill([25, 136, 117, 255]).flat(),
      };
      await route.fulfill({ response, json: reply });
    });
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  const passive = page.getByRole("region", { name: "Runner terminal", exact: true });
  await passive.getByRole("link", { name: "tall.png", exact: true }).click();
  const preview = page.getByRole("region", { name: "Image preview", exact: true });
  await preview.waitFor();
  const fits = () => preview.evaluate((node) => {
    const panel = node.getBoundingClientRect();
    const area = node.closest("#terminal-area")?.getBoundingClientRect();
    return !!area && panel.top >= area.top && panel.bottom <= area.bottom + 1 && panel.right <= area.right;
  });
  assert(await fits());
  assert.equal(await page.locator("#pane-id").textContent(), secondPane);
  const image = preview.locator("#image-preview");
  const screenshot = screenshotPath("browser-compact-split-image-preview.png");
  for (const height of [262, 420, 640]) {
    await page.setViewportSize({ width: 320, height });
    assert(await fits());
    assert((await image.boundingBox()).height >= 60,
      `the decoded image must have visible height in the stacked pane at 320×${height}`);
    if (screenshot && height === 420) {
      await preview.scrollIntoViewIfNeeded();
      await captureScreenshot(page, page, { path: screenshot });
    }
  }
  assert.equal(await page.locator("dialog[open]").count(), 0);
  const close = page.getByRole("navigation", { name: "Terminals", exact: true }).getByRole("button", { name: "Close image preview", exact: true });
  assert((await close.boundingBox()).height >= 44);
  await close.press("Escape");
  await preview.waitFor({ state: "hidden" });
  assert(await page.locator('#screen a[data-preview-image="tall.png"]').first()
    .evaluate((node) => node === document.activeElement));
});

for (const selection of ["current", "other"]) {
  test(`a delayed PNG preview cannot replace the ${selection} terminal tab`, async (t) => {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    let received = false;
    const { page } = await start(t, userWorkspace, async (page, state) => {
      state.copyRows = [row("reports/plot.png", 0, 12)];
      await page.route("**/api/v2/actions/terminal.preview_image", async (route) => {
        const response = await route.fetch();
        received = true;
        await held;
        await route.fulfill({ response });
      });
    });
    await page.locator('#screen a[data-preview-image="reports/plot.png"]').first().press("Enter");
    await poll(() => received);
    const tabs = page.getByRole("navigation", { name: "Terminals", exact: true });
    await tabs.getByRole("button", { name: selection === "current" ? "Agent" : "Runner", exact: true }).press("Enter");
    const reply = page.waitForResponse((response) => response.url().endsWith("/terminal.preview_image"));
    release();
    await afterBrowserReply(page, await reply);
    assert(!(await page.locator("#image-peek").isVisible()));
  });
}

for (const replace of [false, true]) {
  test(`${replace ? "Replace agent" : "Add terminal"} preserves a tab chosen during its membership refresh`, async (t) => {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    const { page } = await start(t, structuredClone(userWorkspace));
    let committed = false;
    let pending = false;
    await page.route(`**/api/v2/actions/${replace ? "terminal.replace_agent" : "terminal.spawn"}`, async (route) => {
      const response = await route.fetch();
      committed = true;
      await route.fulfill({ response });
    }, { times: 1 });
    await page.route("**/api/v2/actions/workspace.state", async (route) => {
      if (!committed || pending) return route.continue();
      pending = true;
      const response = await route.fetch();
      await held;
      await route.fulfill({ response, headers: { ...response.headers(), "x-fixture-held": "true" } });
    });
    try {
      if (replace) {
        await page.getByRole("button", { name: "Terminal actions" }).click();
        await page.getByRole("button", { name: "Replace agent", exact: true }).click();
      } else await page.getByRole("button", { name: "Add terminal", exact: true }).click();
      const dialog = page.getByRole("dialog", { name: replace ? "Replace agent" : "Add terminal" });
      await dialog.getByRole("button", { name: replace ? "Replace terminal" : "Start terminal" }).click();
      await dialog.waitFor({ state: "hidden" });
      await poll(() => pending);
      const runner = page.getByTestId("terminal-" + secondPane);
      await runner.click();
      const delayed = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
      release();
      await afterBrowserReply(page, await delayed);
      await page.getByText(replace ? "Agent replaced." : "Terminal started.").waitFor();
      assert.equal(await runner.getAttribute("aria-current"), "true");
      await page.getByTestId("terminal-" + (replace ? replacementPane : spawnedPane)).waitFor();
    } finally {
      release();
      await page.unrouteAll({ behavior: "wait" });
    }
  });
}

for (const [label, initial, changed, action] of [
  ["Interrupt process", fixture.pane, secondPane, "terminal.send_bytes"],
  ["Inspect runner failure", secondPane, fixture.pane, "terminal.failure_trace"],
]) {
  test(`a stale Terminal actions menu cannot activate ${label} after a pane change`, async (t) => {
    const { page, calls } = await start(t);
    await page.getByTestId("terminal-" + initial).click();
    await page.getByRole("button", { name: "Terminal actions" }).click();
    const menu = page.getByRole("dialog", { name: "Terminal actions" });
    await menu.waitFor();
    await page.evaluate((pane) => setPane(pane), changed);
    await menu.getByRole("button", { name: label, exact: true }).press("Enter");
    await page.getByText("The terminal selection changed. Open Terminal actions again.", { exact: true }).waitFor();
    assert(!await menu.isVisible());
    assert(!await page.getByRole("dialog", { name: "Runner failure" }).isVisible());
    assert(!calls.some(({ request }) => request.action === action));
  });
}

test("terminal dialogs reject changed saved choices until the assignment is reviewed again", async (t) => {
  const original = { id: "saved-agent", name: "Reviewed agent", role: "agent", argv: ["codex", "--old"] };
  const { page, calls, state } = await start(t, { ...userWorkspace, setup: [original] });
  const writes = (action) => calls.filter(({ request }) => request.action === action).map(({ request }) => request);
  async function publish(assignment) {
    state.workspace = { ...state.workspace, setup: [assignment] };
    await page.evaluate(() => window.refreshWorkspace(true));
  }
  async function reopen(replace) {
    if (replace) {
      await page.getByRole("button", { name: "Terminal actions" }).click();
      await page.getByRole("button", { name: "Replace agent", exact: true }).click();
    } else {
      await page.getByRole("button", { name: "Add terminal", exact: true }).click();
    }
    return page.getByRole("dialog", { name: replace ? "Replace agent" : "Add terminal" });
  }

  for (const replace of [false, true]) {
    const action = replace ? "terminal.replace_agent" : "setup.launch_assignment";
    await publish(original);
    if (replace) await page.getByRole("button", { name: "Agent", exact: true }).click();
    let dialog = await reopen(replace);
    await dialog.getByLabel("Launch preset").selectOption({ label: "Reviewed agent · Saved" });
    const updated = { ...original, name: "Changed terminal", role: "service", argv: ["node", "serve"] };
    await publish(updated);
    await dialog.getByRole("button", { name: replace ? "Replace terminal" : "Start terminal" }).click();
    await dialog.getByText("This saved assignment changed. Reopen the terminal dialog.").waitFor();
    assert.deepEqual(writes(action), []);
    await dialog.getByRole("button", { name: "Cancel" }).click();

    const reviewed = replace ? { ...updated, role: "agent" } : updated;
    await publish(reviewed);
    dialog = await reopen(replace);
    await dialog.getByLabel("Launch preset").selectOption({ label: "Changed terminal · Saved" });
    await dialog.getByRole("button", { name: replace ? "Replace terminal" : "Start terminal" }).click();
    await dialog.waitFor({ state: "hidden" });
    if (replace) assert.deepEqual(writes(action).map(({ command }) => command), [reviewed.argv]);
    else {
      assert.deepEqual(writes(action).map(({ expected }) => expected), [reviewed]);
      assert.deepEqual(writes("terminal.spawn"), []);
    }
  }
});

test("saved Add terminal preserves an explicit shell and environment override", async (t) => {
  const saved = { id: "watcher", name: "API watcher", role: "service", argv: ["serve", "one two"] };
  const { page, calls } = await start(t, { ...userWorkspace, setup: [saved] });
  await page.getByRole("button", { name: "Add terminal", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Add terminal", exact: true });
  await dialog.getByLabel("Launch preset").selectOption("saved:" + saved.id);
  await dialog.getByText("Advanced launch options").click();
  await dialog.getByLabel("Shell path on daemon host").fill("/bin/sh");
  await dialog.getByLabel("Environment, NAME=value per line").fill("MODE=watch");
  await dialog.getByRole("button", { name: "Start terminal", exact: true }).click();
  await dialog.waitFor({ state: "hidden" });
  const writes = calls.filter(({ request }) => ["terminal.spawn", "setup.launch_assignment"].includes(request.action));
  assert.equal(writes.length, 1);
  const { action, role, command, shell, env } = writes[0].request;
  assert.deepEqual({ action, role, command, shell, env }, {
    action: "terminal.spawn", role: "service", command: saved.argv, shell: "/bin/sh", env: { MODE: "watch" },
  });
});

for (const scenario of ["manual refresh and unrelated results", "new definitions", "a reselected workspace"]) {
  test(`a stale automatic widget result preserves ${scenario}`, async (t) => {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    let reads = 0;
    const second = { ...userWorkspace, id: "77777777-7777-4777-8777-777777777777", name: "Other workspace", panes: [] };
    const { page, calls } = await start(t, userWorkspace, async (page, state) => {
      if (scenario === "a reselected workspace") state.workspaces = [userWorkspace, second];
      const definition = { sources: [], actions: [], rules: [], display: { elements: [] } };
      state.settings.document.widgets = [
        { id: "health", name: "Health", pinned: true, definition },
        { id: "quality", name: "Quality", pinned: true, definition },
      ];
      await page.route("**/api/v2/actions/widget.results", async (route) => {
        const sequence = ++reads;
        const response = await route.fetch();
        const body = await response.json();
        body.result.value.WidgetResults = body.result.value.WidgetResults.map(({ id, result }) => ({
          id,
          result: { ...result, label: sequence === 1 ? (id === "health" ? "Old health" : "Cached quality") : "Current automatic result" },
        }));
        if (sequence === 1) await held;
        await route.fulfill({ response, headers: { "x-fixture-read": String(sequence) }, json: body });
      });
    });
    // The first reply stays held even when startup is slow enough for later reads.
    await poll(() => reads >= 1 && calls.some(({ request }) => request.action === "widget.results"));
    if (scenario === "a reselected workspace") {
      await page.getByTestId("workspace-" + second.id).click();
      await page.getByRole("heading", { name: second.name, exact: true }).waitFor();
      const originalWorkspace = page.getByTestId("workspace-" + fixture.workspace);
      if (!await originalWorkspace.isVisible()) {
        await page.getByRole("button", { name: "Workspaces", exact: true }).click();
      }
      await originalWorkspace.click();
      await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
    }
    await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
    const settings = page.getByRole("dialog", { name: "Workspace settings" });
    await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
    const cards = settings.getByRole("region", { name: "Workspace widgets" }).getByRole("article");
    const health = cards.filter({ has: page.getByRole("heading", { name: "Health", exact: true }) });
    const fresh = scenario === "manual refresh and unrelated results" ? "Checks just refreshed" : "Current automatic result";
    if (scenario === "new definitions") {
      await health.getByRole("button", { name: "Edit widget" }).click();
      const editor = page.getByRole("dialog", { name: "Edit widget" });
      await editor.getByLabel("Widget name").fill("Build health");
      await editor.getByRole("button", { name: "Save widget" }).click();
      await settings.getByText("Widget saved.").waitFor();
      await settings.getByRole("button", { name: "Refresh widget list" }).click();
    } else if (scenario === "manual refresh and unrelated results") {
      await health.getByRole("button", { name: "Refresh result" }).click();
    }
    await settings.getByText(fresh, { exact: false }).first().waitFor();
    const delayed = page.waitForResponse((response) => response.headers()["x-fixture-read"] === "1");
    release();
    await afterBrowserReply(page, await delayed);
    const currentHealth = cards.filter({ has: page.getByRole("heading", { name: scenario === "new definitions" ? "Build health" : "Health", exact: true }) });
    assert.match(await currentHealth.textContent(), new RegExp(fresh));
    assert(!await settings.getByText("Old health", { exact: false }).count());
    const pinned = page.getByRole("region", { name: "Pinned widgets", includeHidden: true });
    assert.match(await pinned.textContent(), new RegExp(fresh));
    if (scenario === "manual refresh and unrelated results") {
      await settings.getByRole("group", { name: "Choose widget" })
        .getByRole("button", { name: "Quality", exact: true }).click();
      const quality = cards.filter({ has: page.getByRole("heading", { name: "Quality", exact: true }) });
      assert.match(await quality.textContent(), /Cached quality/);
    }
  });
}

for (const change of ["close", "change section"]) {
  test(`Save as template cannot open an editor after ${change === "close" ? "closing Settings" : "changing Settings section"}`, async (t) => {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    let pending = false;
    const { page } = await start(t, userWorkspace, async (page, state) => {
      state.settings.document.widgets = [{ id: "health", name: "Health", pinned: false, definition: {
        sources: [], rules: [], actions: [], display: { elements: [] },
      } }];
      await page.route("**/api/v2/actions/widget.template.list", async (route) => {
        const response = await route.fetch();
        pending = true;
        await held;
        await route.fulfill({ response, headers: { ...response.headers(), "x-fixture-held": "true" } });
      }, { times: 1 });
    });
    await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
    const settings = page.getByRole("dialog", { name: "Workspace settings" });
    await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
    await settings.getByRole("button", { name: "Save as template" }).click();
    await poll(() => pending);
    await settings.getByRole("button", { name: change === "close" ? "Close" : "Preferences", exact: true }).click();
    const late = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
    release();
    await afterBrowserReply(page, await late);
    assert(!await page.locator("#widget-editor").evaluate((node) => node.open));
    if (change !== "close") assert(await settings.isVisible());
  });
}
