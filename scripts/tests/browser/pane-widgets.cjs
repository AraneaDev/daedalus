const assert = require("node:assert/strict");
const { test } = require("node:test");
const { afterBrowserReply, fixture, poll, secondPane, spawnedPane, start, userWorkspace } = require("./fixture.cjs");

test("pane widget settings keep Cargo shortcuts reachable and save visibility by keyboard", async (t) => {
  const workspace = { ...userWorkspace, project: { ...userWorkspace.project, tools: ["Cargo"] } };
  const { page, state } = await start(t, workspace);
  const opener = page.getByRole("button", { name: "Workspace settings", exact: true });
  const dialog = page.getByRole("dialog", { name: "Workspace settings" });
  const selectPane = dialog.getByRole("button", { name: "Pane widgets", exact: true });
  const settings = dialog.getByRole("group", { name: "Cargo shortcuts" });
  await page.setViewportSize({ width: 320, height: 720 });
  await opener.click();
  await selectPane.click();
  const test = settings.getByRole("checkbox", { name: "Show Cargo Test", exact: true });
  const check = settings.getByRole("checkbox", { name: "Show Cargo Check", exact: true });
  await test.waitFor({ timeout: 5000 });
  assert((await test.locator("..").boundingBox()).height >= 44);
  assert((await test.boundingBox()).y < (await dialog.getByLabel("Enabled").first().boundingBox()).y);
  assert(await test.isChecked());
  assert(await check.isChecked());
  await test.press("Space");
  assert.equal(await test.isChecked(), false);
  await dialog.getByRole("button", { name: "Save shared settings" }).press("Enter");
  await dialog.getByText("Shared settings saved.").waitFor();
  assert.equal(state.settings.document.pane_widgets.hide_cargo_test, true);
  assert.equal(state.settings.document.pane_widgets.hide_cargo_check, false);
  await dialog.getByRole("button", { name: "Close", exact: true }).click();
  const footer = page.locator("#workbench-footer");
  assert.equal(await footer.getByRole("button", { name: "Cargo Test", exact: true }).count(), 0);
  assert(await footer.getByRole("button", { name: "Cargo Check", exact: true }).isVisible());
  await opener.click();
  await selectPane.click();
  assert.equal(await test.isChecked(), false);
  assert(await check.isChecked());
});

test("Workspace and Pane widgets keep Save and conflict recovery visible on a phone", async (t) => {
  const { page, state } = await start(t);
  await page.setViewportSize({ width: 320, height: 420 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const footer = settings.locator("#settings-actions");
  const save = footer.getByRole("button", { name: "Save shared settings" });
  const buttonIsReachable = (button) => button.evaluate((node) => {
    const { x, y, width, height } = node.getBoundingClientRect();
    return y >= 0 && y + height <= innerHeight &&
      node.contains(document.elementFromPoint(x + width / 2, y + height / 2));
  });

  await save.waitFor();
  await settings.evaluate((dialog) => { dialog.scrollTop = 0; });
  assert(await buttonIsReachable(save), "Workspace Save should be visible before scrolling");
  const pane = settings.getByRole("button", { name: "Pane widgets", exact: true });
  await pane.click();
  await settings.evaluate((dialog) => { dialog.scrollTop = 0; });
  assert(await buttonIsReachable(save), "Pane widgets Save should be visible before scrolling");

  const runner = settings.getByRole("group", { name: "Runner", exact: true });
  const label = runner.getByRole("textbox", { name: "Label", exact: true });
  await label.focus();
  assert(await label.evaluate((node) => node.getBoundingClientRect().bottom <=
    document.getElementById("settings-actions").getBoundingClientRect().top + 1));
  await label.fill("My runner");

  state.settingsConflict = true;
  await save.press("Enter");
  await footer.getByRole("status").getByText("Workspace settings changed", { exact: false }).waitFor();
  const recover = footer.getByRole("button", { name: "Load current settings", exact: true });
  assert(await buttonIsReachable(recover));
  assert.equal(await label.inputValue(), "My runner");
  await page.waitForFunction(() => document.activeElement === document.getElementById("load-settings-current"));
  assert(await save.isDisabled());
  await recover.press("Enter");
  assert(await pane.evaluate((node) => node === document.activeElement));
  assert.equal(await label.inputValue(), "");
  assert(await save.isEnabled());
  await save.press("Enter");
  await footer.getByRole("status").getByText("Shared settings saved.", { exact: true }).waitFor();
  assert(await save.evaluate((node) => node === document.activeElement));
  assert(await buttonIsReachable(save));

  await page.setViewportSize({ width: 320, height: 280 });
  await label.scrollIntoViewIfNeeded();
  await label.focus();
  assert(await buttonIsReachable(label));
  await save.scrollIntoViewIfNeeded();
  assert(await buttonIsReachable(save));
});

test("a delayed Settings save conflict preserves newer keyboard focus and the draft", async (t) => {
  const { page, state, calls } = await start(t);
  await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const name = settings.getByRole("textbox", { name: "Workspace name", exact: true });
  const save = settings.getByRole("button", { name: "Save shared settings", exact: true });
  const recover = settings.getByRole("button", { name: "Load current settings", exact: true });
  let release;
  let entered;
  const held = new Promise((resolve) => { release = resolve; });
  const began = new Promise((resolve) => { entered = resolve; });
  t.after(release);
  state.settingsConflict = true;
  await page.route("**/api/v2/actions/settings.update", async (route) => {
    entered();
    await held;
    await route.continue();
  }, { times: 1 });
  await name.fill("Keep this draft");
  await save.press("Enter");
  await began;
  await name.focus();
  release();
  await recover.waitFor();
  await page.waitForFunction(() => !document.getElementById("settings").dataset.busy);
  assert(await name.evaluate((node) => node === document.activeElement));
  assert.equal(await name.inputValue(), "Keep this draft");
  assert(await save.isDisabled());
  await name.press("Control+s");
  assert.equal(calls.filter(({ request }) => request.action === "settings.update").length, 1);
});

test("pane widget settings offer desktop presets and preserve custom values", async (t) => {
  const { page, state } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.pane_widgets = {
      service: { preset: "custom", show_warnings: true },
      runner: { preset: "cargo-test" },
    };
  });
  const opener = page.getByRole("button", { name: "Workspace settings", exact: true });
  const dialog = page.getByRole("dialog", { name: "Workspace settings" });
  await page.setViewportSize({ width: 1100, height: 800 });
  await opener.click();
  await dialog.getByRole("button", { name: "Pane widgets", exact: true }).click();
  const service = dialog.getByRole("group", { name: "Service", exact: true });
  const runner = dialog.getByRole("group", { name: "Runner", exact: true });
  const servicePreset = service.getByRole("combobox", { name: "Preset", exact: true });
  const runnerPreset = runner.getByRole("combobox", { name: "Preset", exact: true });
  const custom = service.getByRole("textbox", { name: "Custom preset", exact: true });

  assert.equal(await custom.inputValue(), "custom");
  assert.deepEqual(await servicePreset.locator("option").allTextContents(), ["Project default", "Service", "Command", "Custom"]);
  assert.deepEqual(await runnerPreset.locator("option").allTextContents(), ["Project default", "Cargo Test", "Cargo Check", "Command", "Custom"]);
  assert.equal(await runnerPreset.inputValue(), "cargo-test");
  const enabled = runner.getByRole("combobox", { name: "Enabled", exact: true });
  assert.equal((await runnerPreset.boundingBox()).y, (await enabled.boundingBox()).y);
  const duration = runner.getByRole("combobox", { name: "Show duration", exact: true });
  const warnings = runner.getByRole("combobox", { name: "Show warnings", exact: true });
  assert.equal((await duration.boundingBox()).y, (await warnings.boundingBox()).y);

  await custom.fill("my-service");
  await servicePreset.selectOption("service");
  assert.equal(await custom.count(), 0);
  await servicePreset.selectOption({ label: "Custom" });
  assert.equal(await custom.inputValue(), "my-service");
  await runnerPreset.selectOption({ label: "Cargo Check" });
  await enabled.selectOption("false");
  await duration.selectOption("false");
  await page.setViewportSize({ width: 320, height: 720 });
  assert((await runnerPreset.boundingBox()).y > (await enabled.boundingBox()).y);
  assert((await warnings.boundingBox()).y > (await duration.boundingBox()).y);
  await dialog.getByRole("button", { name: "Save shared settings" }).press("Enter");
  await dialog.getByText("Shared settings saved.").waitFor();
  assert.equal(state.settings.document.pane_widgets.service.preset, "my-service");
  assert.equal(state.settings.document.pane_widgets.service.show_warnings, true);
  assert.equal(state.settings.document.pane_widgets.runner.preset, "cargo-check");
  assert.equal(state.settings.document.pane_widgets.runner_enabled, false);
  assert.equal(state.settings.document.pane_widgets.runner.show_duration, false);
  assert.equal(await servicePreset.inputValue(), "custom");
  assert.equal(await custom.inputValue(), "my-service");

  await runnerPreset.selectOption({ label: "Project default" });
  await dialog.getByRole("button", { name: "Save shared settings" }).press("Enter");
  await poll(() => state.settings.document.pane_widgets.runner.preset === null);
  assert.equal(state.settings.document.pane_widgets.runner_enabled, false);
});

test("Pane widgets can remove a widget in the draft while Hide preserves its settings", async (t) => {
  const { page, state, calls } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.pane_widgets = {
      service: { preset: "my-service", label: "Preview server", show_duration: false, show_warnings: true },
      runner: { preset: "cargo-check", label: "Checks" },
      hide_cargo_test: true,
    };
  });
  const opener = page.getByRole("button", { name: "Workspace settings", exact: true });
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const pane = settings.getByRole("button", { name: "Pane widgets", exact: true });
  const service = settings.getByRole("group", { name: "Service", exact: true });
  const remove = service.getByRole("button", { name: "Remove service widget", exact: true });
  const add = service.getByRole("button", { name: "Add service widget", exact: true });
  const enabled = service.getByRole("combobox", { name: "Enabled", exact: true });
  const preset = service.getByRole("combobox", { name: "Preset", exact: true });
  const custom = service.getByRole("textbox", { name: "Custom preset", exact: true });
  await page.setViewportSize({ width: 320, height: 720 });
  await opener.click();
  await pane.click();
  assert.equal((await remove.boundingBox()).height, 29);
  await page.setViewportSize({ width: 1100, height: 800 });
  assert.equal((await remove.boundingBox()).height, 29);
  await page.setViewportSize({ width: 320, height: 720 });

  await enabled.selectOption("false");
  assert.equal(await custom.inputValue(), "my-service");
  assert.equal(await add.getAttribute("data-icon"), "add");
  await add.press("Enter");
  assert.equal(await enabled.inputValue(), "true");
  assert.equal(await custom.inputValue(), "my-service");

  assert.equal(await remove.getAttribute("data-icon"), "close");
  await remove.press("Enter");
  assert(await add.evaluate((node) => document.activeElement === node));
  assert.equal(await enabled.inputValue(), "false");
  assert.equal(await preset.inputValue(), "");
  assert.equal(await service.getByRole("textbox", { name: "Label", exact: true }).inputValue(), "");
  assert.equal(await service.getByRole("combobox", { name: "Show duration", exact: true }).inputValue(), "default");
  assert.equal(await service.getByRole("combobox", { name: "Show warnings", exact: true }).inputValue(), "default");
  await preset.selectOption({ label: "Custom" });
  assert.equal(await custom.inputValue(), "");
  await settings.getByRole("button", { name: "Cancel", exact: true }).click();
  assert.equal(calls.filter(({ request }) => request.action === "settings.update").length, 0);

  await opener.click();
  await pane.click();
  assert.equal(await custom.inputValue(), "my-service");
  await remove.press("Enter");
  state.settingsConflict = true;
  const save = settings.getByRole("button", { name: "Save shared settings" });
  await save.press("Enter");
  const loadCurrent = settings.getByRole("button", { name: "Load current settings", exact: true });
  await loadCurrent.waitFor();
  assert.equal(await enabled.inputValue(), "false");
  assert.equal(await preset.inputValue(), "");
  assert.equal(state.settings.document.pane_widgets.service.preset, "my-service");

  await loadCurrent.click();
  assert.equal(await custom.inputValue(), "my-service");
  await remove.press("Enter");
  await save.press("Enter");
  await settings.getByText("Shared settings saved.").waitFor();
  const saved = state.settings.document.pane_widgets;
  assert.equal(saved.service_enabled, false);
  assert.deepEqual(saved.service, { preset: null, label: null, show_duration: null, show_warnings: null });
  assert.equal(saved.runner.preset, "cargo-check");
  assert.equal(saved.runner.label, "Checks");
  assert.equal(saved.hide_cargo_test, true);
});

test("removing an automatic Runner saves Hide when no pane widget settings exist", async (t) => {
  const { page, state } = await start(t);
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  await settings.getByRole("button", { name: "Pane widgets", exact: true }).click();
  const runner = settings.getByRole("group", { name: "Runner", exact: true });
  const remove = runner.getByRole("button", { name: "Remove runner widget", exact: true });
  await remove.waitFor();
  state.workspace = { ...userWorkspace, panes: userWorkspace.panes.filter((pane) => pane.role !== "runner") };
  await page.evaluate(() => refreshWorkspace(true));
  await runner.getByRole("button", { name: "Add runner widget", exact: true }).waitFor();
  state.workspace = userWorkspace;
  await page.evaluate(() => refreshWorkspace(true));
  await remove.press("Enter");
  await settings.getByRole("button", { name: "Save shared settings" }).press("Enter");
  await settings.getByText("Shared settings saved.").waitFor();
  assert.equal(state.settings.document.pane_widgets?.runner_enabled, false);
  assert.equal(state.settings.document.pane_widgets?.service_enabled, null);
});

test("focused pane summaries apply saved presets, manifest defaults and current status", async (t) => {
  const workspace = {
    ...userWorkspace,
    manifest: {
      runner_command: ["/usr/bin/cargo", "+stable", "test"],
      runner_widget: { show_duration: false },
      service_widget: { label: "Preview server", show_duration: true },
    },
    bound_ports: [{ host_port: 3141 }],
    panes: [
      ...userWorkspace.panes.map((pane) => pane.role === "runner" ? { ...pane, status: "busy" } : pane),
      { ...userWorkspace.panes[1], id: spawnedPane, role: "service", status: "busy" },
    ],
  };
  const { page, state } = await start(t, workspace, (_, state) => {
    state.paneInsights = new Map([
      [secondPane, { phase: "Testing", passed: 3, failed: 0, warnings: 2, elapsed_secs: 7 }],
      [spawnedPane, { phase: "Running", elapsed_secs: 4 }],
    ]);
  });
  const tabs = page.locator("#terminals");
  const summary = page.locator("#pane-widget-summary");
  const status = summary.locator(".widget-status-line");
  await tabs.getByRole("button", { name: "Runner", exact: true }).click();
  await status.getByText("Workspace tests · Testing · 3 passed", { exact: true }).waitFor();
  await summary.getByText("Run details", { exact: true }).press("Enter");
  await summary.getByText("2 warnings", { exact: true }).waitFor();

  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  await settings.getByRole("button", { name: "Pane widgets", exact: true }).click();
  const runner = settings.getByRole("group", { name: "Runner", exact: true });
  await runner.getByRole("combobox", { name: "Preset" }).selectOption("command");
  await runner.getByRole("combobox", { name: "Show duration" }).selectOption("true");
  await settings.getByRole("button", { name: "Save shared settings" }).press("Enter");
  await settings.getByText("Shared settings saved.").waitFor();
  await settings.getByRole("button", { name: "Close", exact: true }).click();
  await status.getByText("Runner · Running · 7s", { exact: true }).waitFor();
  await summary.getByText("3 passed · 2 warnings", { exact: true }).waitFor();

  state.workspace = {
    ...workspace,
    panes: workspace.panes.map((pane) => pane.id === secondPane
      ? { ...pane, status: { exited: { code: 9 } } } : pane),
  };
  await page.evaluate(() => refreshWorkspace(true));
  await status.getByText("Runner · Failed · 7s", { exact: true }).waitFor();
  assert.equal(await status.getAttribute("data-level"), "error");

  state.workspace.panes[1] = {
    ...state.workspace.panes[1], status: { exited: { code: null } }, last_exit_code: 9,
  };
  await page.evaluate(() => refreshWorkspace(true));
  await status.getByText("Runner · Stopped · 7s", { exact: true }).waitFor();
  assert.equal(await status.getAttribute("data-level"), "info");

  await tabs.getByRole("button", { name: "Service", exact: true }).click();
  await status.getByText("Preview server · Running · workspace :3141 · 4s", { exact: true }).waitFor();
  await tabs.getByRole("button", { name: "Agent", exact: true }).click();
  assert.equal(await summary.isVisible(), false);
});

test("an unconfigured Runner failure does not repeat below the terminal tab", async (t) => {
  const { page, state } = await start(t);
  const tab = page.getByTestId("terminal-" + secondPane);
  const summary = page.locator("#pane-widget-summary");
  await tab.click();
  await summary.getByText("Runner · Idle", { exact: true }).waitFor();
  state.workspace = {
    ...state.workspace,
    panes: state.workspace.panes.map((pane) => pane.id === secondPane
      ? { ...pane, status: { exited: { code: 9 } } } : pane),
  };
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await tab.getAttribute("data-exit"), "failed");
  assert.equal(await summary.isVisible(), false);
});

test("Cargo footer shortcuts launch and select a runner in the current workspace", async (t) => {
  const workspace = { ...userWorkspace, project: { ...userWorkspace.project, tools: ["Cargo"] } };
  const { page, calls } = await start(t, workspace, (_, state) => {
    state.settings.document.widgets = [{
      id: "worktree", name: "Check worktree", pinned: true,
      definition: {
        sources: [], rules: [], actions: [{ id: "run", label: "Check worktree", kind: "diff" }],
        display: { style: "button", primary_action: "run" },
      },
    }];
  });
  const footer = page.locator("#workbench-footer");
  const cargo = footer.getByRole("group", { name: "Cargo shortcuts" });
  const test = cargo.getByRole("button", { name: "Cargo Test", exact: true });
  await test.waitFor();
  assert((await test.boundingBox()).height >= 44);
  await page.setViewportSize({ width: 1440, height: 900 });
  const pinned = footer.getByRole("region", { name: "Pinned widgets" });
  const widget = pinned.getByRole("button", { name: "Check worktree" });
  await widget.waitFor();
  const footerBounds = await footer.boundingBox();
  assert.deepEqual([footerBounds.x, footerBounds.width, footerBounds.height], [0, 1440, 34]);
  const cargoBounds = await cargo.boundingBox();
  assert((await pinned.boundingBox()).x >= cargoBounds.x + cargoBounds.width);
  await cargo.getByRole("button", { name: "Cargo Check", exact: true }).press("Enter");
  await page.getByTestId("terminal-output").getByText("Started runner output", { exact: false }).waitFor();
  const { cols, rows, ...spawn } = calls.find(({ request }) => request.action === "terminal.spawn").request;
  assert.deepEqual(spawn, {
    action: "terminal.spawn", workspace_id: workspace.id, role: "runner", command: ["cargo", "check"], shell: null, env: {},
  });
  assert(Number.isInteger(cols) && Number.isInteger(rows));
});

test("a delayed Cargo failure cannot replace the feedback for a newer shortcut", async (t) => {
  const workspace = { ...userWorkspace, project: { ...userWorkspace.project, tools: ["Cargo"] } };
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let waiting = false;
  const { page } = await start(t, workspace, async (page) => {
    await page.route("**/api/v2/actions/terminal.spawn", async (route) => {
      if (route.request().postDataJSON().request.command[1] !== "test") {
        await route.continue();
        return;
      }
      waiting = true;
      await held;
      await route.fulfill({
        status: 500, headers: { "x-fixture-held": "cargo" },
        json: { error: { code: "io_error", message: "Earlier Cargo Test failed." } },
      });
    });
  });
  const test = page.getByRole("button", { name: "Cargo Test", exact: true });
  await test.press("Enter");
  await poll(() => waiting);
  assert.equal(await test.getAttribute("aria-disabled"), "true");
  assert(await test.evaluate((node) => node === document.activeElement));
  await page.getByRole("button", { name: "Cargo Check", exact: true }).press("Enter");
  const notice = page.getByTestId("workbench-status");
  await notice.getByText("Cargo Check started.", { exact: true }).waitFor();
  const late = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "cargo");
  release();
  await afterBrowserReply(page, await late);
  assert.equal(await notice.textContent(), "Cargo Check started.");
  assert.equal(await test.getAttribute("aria-disabled"), null);
});

for (const kind of ["Cargo", "saved"]) {
  test(`a delayed ${kind} runner launch preserves newer browser navigation and Find`, async (t) => {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    const keep = kind === "Cargo" ? secondPane : fixture.pane;
    const launched = kind === "Cargo" ? spawnedPane : secondPane;
    const action = kind === "Cargo" ? "terminal.spawn" : "setup.launch_runner";
    const workspace = {
      ...userWorkspace, project: { ...userWorkspace.project, tools: ["Cargo"] },
      panes: kind === "Cargo" ? userWorkspace.panes : userWorkspace.panes.slice(0, 1),
      setup: [{ id: "tests", name: "Unit tests", role: "runner", argv: ["test", "--unit"] }],
    };
    const { page, calls } = await start(t, workspace, async (page) => {
      await page.route("**/api/v2/actions/" + action, async (route) => {
        const response = await route.fetch();
        await held;
        await route.fulfill({ response });
      });
    });
    await page.setViewportSize({ width: 1440, height: 900 });
    if (kind === "Cargo") {
      await page.getByRole("button", { name: "Cargo Check", exact: true }).click();
    } else {
      await page.getByRole("button", { name: "Workspace actions" }).click();
      await page.getByRole("button", { name: "Run saved tests", exact: true }).click();
    }
    await poll(() => calls.some(({ request }) => request.action === action));
    if (kind === "Cargo") await page.getByTestId("terminal-" + keep).click();
    await page.getByRole("button", { name: "Find", exact: true }).click();
    const find = page.getByLabel("Find terminal text");
    await find.fill("Preserve my query");
    const refreshed = page.waitForResponse((response) => response.url().endsWith("/workspace.state"));
    release();
    await afterBrowserReply(page, await refreshed);
    await page.getByTestId("terminal-" + launched).waitFor();
    assert.equal(await find.inputValue(), "Preserve my query");
    assert.equal(await page.getByTestId("terminal-" + keep).getAttribute("aria-current"), "true");
    assert(await find.evaluate((input) => document.activeElement === input));
  });
}

test("saved runner launch requires a fresh selection after the command changes", async (t) => {
  const runner = { id: "tests", name: "Unit tests", role: "runner", argv: ["test", "--unit"] };
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.slice(0, 1), setup: [runner] };
  const { page, calls, state } = await start(t, workspace);
  const actions = page.getByRole("button", { name: "Workspace actions" });
  const launch = page.getByRole("button", { name: "Run saved tests", exact: true });
  await actions.press("Enter");
  await launch.waitFor();
  const edited = { ...runner, argv: ["test", "--all"] };
  state.workspace = { ...state.workspace, setup: [edited] };
  await page.evaluate(() => refreshWorkspace(true));
  await launch.press("Enter");
  await page.getByText("This saved runner changed. Open Launch again.", { exact: true }).waitFor();
  assert(!calls.some(({ request }) => ["setup.launch_runner", "terminal.spawn"].includes(request.action)));
  await actions.press("Enter");
  await launch.press("Enter");
  await page.getByText("Saved tests started.", { exact: true }).waitFor();
  const requests = calls.filter(({ request }) => request.action === "setup.launch_runner");
  assert.deepEqual(requests.map(({ request }) => request.expected), [edited]);
});

test("saved runner launch requires a fresh selection after returning to a workspace", async (t) => {
  const runner = { id: "tests", name: "Unit tests", role: "runner", argv: ["test", "--unit"] };
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.slice(0, 1), setup: [runner] };
  const other = { ...userWorkspace, id: "11111111-2222-4333-8444-555555555555", name: "Other project", panes: [] };
  const { page, calls } = await start(t, workspace, (_, state) => {
    state.workspaces = [workspace, other];
  });
  const launch = page.getByRole("button", { name: "Run saved tests", exact: true });
  await page.getByRole("button", { name: "Workspace actions" }).press("Enter");
  await launch.waitFor();
  await page.evaluate(async ({ first, second }) => {
    await chooseWorkspace(second);
    await chooseWorkspace(first);
  }, { first: workspace.id, second: other.id });
  await launch.press("Enter");
  await page.getByText("The workspace changed. Open Launch again.", { exact: true }).waitFor();
  assert(!calls.some(({ request }) => ["setup.launch_runner", "terminal.spawn"].includes(request.action)));
});
