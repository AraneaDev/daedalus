const assert = require("node:assert/strict");
const { join } = require("node:path");
const { test } = require("node:test");
const { poll, start, userWorkspace } = require("./fixture.cjs");

async function holdInitialWorkspace(t) {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.beforeWorkspaceState = () => held;
  });
  await poll(() => calls.some(({ request }) => request.action === "workspace.state"));
  return { page, release };
}

test("Sharing waits for the initial workspace before choosing its import and export target", async (t) => {
  const { page, release } = await holdInitialWorkspace(t);
  await page.locator("#open-sharing").press("Enter");
  assert(!await page.locator("#settings").isVisible());
  release();
  await page.locator("#sharing-heading:focus").waitFor();
  assert.equal(await page.locator("#sharing-target").inputValue(), "current");
  assert(await page.locator("#export-workspace").isEnabled());
  assert((await page.locator("#sharing-export-workspace").textContent()).includes(userWorkspace.name));
  await page.keyboard.press("Escape");
  await page.locator("#open-sharing:focus").waitFor();
});

test("Diagnostics from the palette supersedes an earlier settings request during startup", async (t) => {
  const { page, release } = await holdInitialWorkspace(t);
  await page.locator("#open-settings").press("Enter");
  await page.locator("#open-commands").press("Enter");
  const palette = page.getByRole("dialog", { name: "Command palette" });
  await palette.getByRole("searchbox", { name: "Search commands" }).fill("Diagnostics");
  await palette.getByRole("button", { name: "Diagnostics", exact: true }).press("Enter");
  assert(!await page.locator("#settings").isVisible());
  release();
  await page.getByText("Workbench revision · 12", { exact: true }).waitFor();
  await page.keyboard.press("Escape");
  await page.locator("#open-commands:focus").waitFor();
});

test("a deferred Sharing request leaves a newer dialog open", async (t) => {
  const { page, release } = await holdInitialWorkspace(t);
  await page.locator("#open-sharing").press("Enter");
  await page.locator("#open-commands").press("Enter");
  release();
  await page.locator('#workspaces[aria-busy="false"]').waitFor();
  assert(await page.getByRole("dialog", { name: "Command palette" }).isVisible());
  assert(!await page.locator("#settings").isVisible());
});

test("Workspace settings waits for the initial workspace before offering Launch presets", async (t) => {
  const { page, release } = await holdInitialWorkspace(t);
  const open = page.getByRole("button", { name: "Workspace settings", exact: true });
  await open.press("Enter");
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  assert(!await settings.isVisible());
  release();
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  await settings.getByRole("button", { name: "Add command", exact: true }).waitFor();
});

test("saved terminal argument vectors survive browser settings and setup review", async (t) => {
  const assignments = [
    { id: "empty", name: "Empty argument", role: "runner", argv: ["cargo", ""] },
    { id: "multiline", name: "Multiline argument", role: "service", argv: ["node", "one\ntwo", "raw\r\nline"] },
  ];
  const { page, calls, state } = await start(t, { ...userWorkspace, setup: assignments });
  state.settings.document.assignments = assignments;
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByLabel("Workspace name").fill("New workspace name");
  await settings.getByRole("button", { name: "Save shared settings" }).click();
  await settings.getByText("Shared settings saved.").waitFor();
  assert.deepEqual(state.settings.document.assignments, assignments);
  assert(!calls.some(({ request }) => request.action === "setup.save_and_launch"));
  await settings.getByRole("button", { name: "Close", exact: true }).click();
  await page.getByRole("button", { name: "Workspace actions" }).click();
  await page.getByRole("button", { name: "Review saved setup" }).click();
  const review = page.getByRole("dialog", { name: "Review setup" });
  await review.getByRole("button", { name: "Save without starting terminals", exact: true }).click();
  await poll(() => state.launches === 1);
  assert.deepEqual(calls.find(({ request }) => request.action === "setup.save_and_launch").request.assignments, assignments);
  await review.getByRole("button", { name: "Load current setup" }).click();
  await review.getByText("Command details", { exact: true }).click();
  await review.getByLabel("Development server argument 1", { exact: true }).fill("new\nvalue");
  await review.getByRole("group", { name: "Development server" }).getByRole("button", { name: "Add argument" }).click();
  await review.getByRole("button", { name: "Save without starting terminals", exact: true }).click();
  await poll(() => state.launches === 2);
  assert.deepEqual(calls.filter(({ request }) => request.action === "setup.save_and_launch").at(-1).request.assignments[1].argv,
    ["node", "new\nvalue", "raw\r\nline", ""]);
});

for (const mode of ["open preset", "marked presets", "save only"]) {
  test(`Launch presets respect the ${mode} choice`, async (t) => {
    const assignments = [
      { id: "agent", name: "Review Agent", role: "agent", argv: ["cat"] },
      { id: "runner", name: "Checks", role: "runner", argv: ["cargo", "test"] },
    ];
    const { page, calls, state } = await start(t, { ...userWorkspace, setup: assignments });
    state.settings.document.assignments = assignments;
    await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
    const settings = page.getByRole("dialog", { name: "Workspace settings" });
    await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
    const agent = settings.getByRole("button", { name: "Review Agent · Agent", exact: true });
    const runner = settings.getByRole("button", { name: "Checks · Runner", exact: true });
    if (mode !== "open preset") {
      await agent.click();
      await settings.getByRole("checkbox", { name: "Launch after saving" }).check();
    }
    await runner.click();
    if (mode === "marked presets") {
      await settings.getByRole("checkbox", { name: "Launch after saving" }).check();
    } else if (mode === "save only") {
      await settings.getByRole("textbox", { name: "Assignment name" }).fill("Updated checks");
    }
    if (mode !== "save only") {
      const summary = settings.getByTestId("settings-launch-targets");
      assert.match(await summary.textContent(), /Checks.*cargo test/);
      if (mode === "marked presets") assert.match(await summary.textContent(), /Review Agent.*cat/);
    }
    await settings.getByRole("button", {
      name: mode === "save only" ? "Save shared settings" : mode === "open preset" ? "Save & launch Checks" : "Save & launch 2 presets", exact: true,
    }).click();
    await poll(() => calls.some(({ request }) => request.action === "setup.save_and_launch"));
    const writes = calls.filter(({ request }) => request.action === "setup.save_and_launch");
    assert.deepEqual(writes.map(({ request }) => request.launch),
      [mode === "open preset" ? ["runner"] : mode === "marked presets" ? ["agent", "runner"] : []]);
  });
}

test("Launch presets keep plain Save open with safe focus and no launch", async (t) => {
  const assignments = [
    { id: "agent", name: "Review", role: "agent", argv: ["cat"] },
    { id: "runner", name: "Checks", role: "runner", argv: ["cargo", "test"] },
  ];
  const { page, calls, state } = await start(t, { ...userWorkspace, setup: assignments });
  // The daemon serializes saved assignment keys in this order.
  state.settings.document.assignments = assignments.map(({ argv, id, name, role }) => ({ argv, id, name, role }));
  state.launches = 1;
  await page.setViewportSize({ width: 320, height: 640 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  const position = settings.locator("#settings-launch-position");
  await position.waitFor();
  assert.equal(await position.textContent(), "1 of 2");
  const name = settings.getByRole("textbox", { name: "Assignment name" });
  const marked = settings.getByRole("checkbox", { name: "Launch after saving" });
  const save = settings.getByRole("button", { name: "Save shared settings" });
  const status = settings.locator("#settings-actions").getByRole("status").filter({ hasText: "Shared settings saved." });
  const originalPaneCount = state.workspace.panes.length;

  await settings.getByRole("button", { name: "Checks · Runner", exact: true }).click();
  assert.equal(await position.textContent(), "2 of 2");
  await marked.check();
  await save.click();
  await status.waitFor({ timeout: 3500 });
  assert.equal(await position.textContent(), "2 of 2");
  assert(await settings.getByRole("button", { name: "Checks · Runner", exact: true })
    .evaluate((button) => button === document.activeElement));
  assert(await marked.isChecked());
  assert(!calls.some(({ request }) => request.action === "setup.save_and_launch"));

  await name.fill("Updated checks");
  await name.press("Enter");
  await status.waitFor({ timeout: 3500 });
  const selected = settings.getByRole("button", { name: "Updated checks · Runner", exact: true });
  assert(await selected.evaluate((button) => button === document.activeElement));
  await page.keyboard.press("Enter");
  await status.waitFor();
  assert.equal(await name.inputValue(), "Updated checks");
  assert(!await marked.isChecked());
  const writes = calls.filter(({ request }) => request.action.startsWith("setup.") && request.action !== "setup.inspect");
  assert.deepEqual(writes.map(({ request }) => [request.action, request.launch]),
    [["setup.save_and_launch", []]]);
  assert.equal(state.workspace.panes.length, originalPaneCount);
});

test("Launch presets use the latest saved baseline across consecutive saves", async (t) => {
  const { page, calls, state } = await start(t, { ...userWorkspace, setup: null });
  state.settings = { revision: 0, document: { ...state.settings.document, assignments: [] } };
  state.launches = 1;
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  const save = settings.getByRole("button", { name: "Save shared settings" });
  const status = settings.locator("#settings-actions").getByRole("status").filter({ hasText: "Shared settings saved." });
  await save.click();
  await status.waitFor({ timeout: 3500 });
  assert.equal(state.settings.revision, 1);
  const launchSection = settings.getByRole("navigation", { name: "Settings sections" })
    .getByRole("button", { name: "Launch presets", exact: true });
  assert(await launchSection.evaluate((button) => button === document.activeElement));
  await page.keyboard.press("Enter");
  await status.waitFor();

  await settings.getByRole("button", { name: "Add Codex", exact: true }).click();
  await save.click();
  await status.waitFor({ timeout: 3500 });
  const setupWrites = () => calls.filter(({ request }) => request.action === "setup.save_and_launch").map(({ request }) => request);
  const [first] = setupWrites();
  assert.deepEqual(first.expected.assignments, []);
  assert.deepEqual(first.launch, []);
  await settings.getByRole("textbox", { name: "Assignment name" }).fill("Review");
  await save.click();
  await status.waitFor({ timeout: 3500 });
  const [, second] = setupWrites();
  assert.deepEqual(second.expected.assignments, first.assignments);
  assert.deepEqual(second.launch, []);
  assert.equal(second.assignments[0].name, "Review");
});

test("Launch presets retry only the failed preset on a phone", async (t) => {
  const assignments = [
    { id: "agent", name: "Review", role: "agent", argv: ["cat"] },
    { id: "runner", name: "Checks", role: "runner", argv: ["missing-check"] },
  ];
  const { page, calls, state } = await start(t, { ...userWorkspace, setup: assignments });
  // This fixture emits a single Runner failure on the second setup request.
  state.launches = 1;
  state.settings.document.assignments = assignments;
  await page.setViewportSize({ width: 320, height: 640 });
  await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  for (const name of ["Review · Agent", "Checks · Runner"]) {
    await settings.getByRole("button", { name, exact: true }).click();
    await settings.getByRole("checkbox", { name: "Launch after saving" }).check();
  }
  await settings.getByRole("button", { name: "Save & launch 2 presets", exact: true }).click();
  await settings.getByText("Shared settings saved. Some terminals failed to start.").waitFor();
  await settings.getByText(/Runner · Spawn failed/i).waitFor();
  const retry = settings.getByRole("button", { name: "Retry failed launches", exact: true });
  assert.equal((await retry.boundingBox()).height, 29);
  assert(await retry.evaluate((button) => button === document.activeElement));
  assert(await retry.evaluate((node) =>
    getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/refresh.svg")));
  await retry.click();
  const feedback = settings.locator("#settings-actions").getByRole("status")
    .filter({ hasText: "Shared settings saved and selected terminals started." });
  await feedback.waitFor({ timeout: 3500 });
  const selected = settings.getByRole("button", { name: "Checks · Runner", exact: true });
  assert(await selected.evaluate((button) => button === document.activeElement));
  await selected.press("Enter");
  await feedback.waitFor();
  assert(await feedback.evaluate((node) => {
    const { top, bottom } = node.getBoundingClientRect();
    const dialog = node.closest("dialog").getBoundingClientRect();
    return top >= dialog.top && bottom <= Math.min(dialog.bottom, innerHeight);
  }));
  assert.equal(await settings.getByRole("textbox", { name: "Assignment name" }).inputValue(), "Checks");
  const writes = calls.filter(({ request }) =>
    ["setup.save_and_launch", "setup.launch_reviewed"].includes(request.action)).map(({ request }) => request);
  assert.deepEqual(writes.map(({ action, launch }) => [action, launch]), [
    ["setup.save_and_launch", ["agent", "runner"]],
    ["setup.launch_reviewed", ["runner"]],
  ]);
  assert.deepEqual(writes[1].expected.assignments, assignments);
});

async function holdSave(t, page, action) {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  await page.route("**/api/v2/actions/" + action, async (route) => {
    const response = await route.fetch();
    await held;
    await route.fulfill({ response });
  }, { times: 1 });
  return release;
}

test("Workspace save distinguishes the submitted name from newer edits", async (t) => {
  const { page, state } = await start(t);
  const release = await holdSave(t, page, "settings.update");
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.locator("#settings");
  const name = settings.getByLabel("Workspace name");
  await name.fill("Submitted");
  await name.press("Control+s");
  await poll(() => state.settings.document.name === "Submitted");
  await name.fill("Still editing");
  release();
  await settings.getByText("Your newer edits are still in this draft.", { exact: false }).waitFor();
  assert.equal(await name.inputValue(), "Still editing");
  assert(await name.evaluate((node) => node === document.activeElement));
  assert.equal(state.settings.document.name, "Submitted");
  await name.press("Control+s");
  await settings.getByText("Shared settings saved.", { exact: true }).waitFor();
  assert.equal(state.settings.document.name, "Still editing");
});

for (const changed of ["preset", "workspace name"]) {
  test(`Launch presets preserve newer edits when another viewer saves a ${changed} before refresh`, async (t) => {
    const assignments = [{ id: "agent", name: "Review", role: "agent", argv: ["cat"] }];
    const { page, state, calls } = await start(t, { ...userWorkspace, setup: assignments }, (_, state) => {
      state.settings.document.assignments = assignments;
      state.launches = 1;
    });
    // Hold the committed reply at the fixture so the browser can refresh without route interception.
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    state.beforeActionReply = ({ action }) => action === "setup.save_and_launch" ? held : undefined;
    await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
    const settings = page.locator("#settings");
    await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
    const name = settings.getByLabel("Assignment name", { exact: true });
    const save = settings.locator("#settings-save");
    await name.fill("Submitted");
    await save.click();
    await poll(() => state.launches === 2);
    await name.fill("Still editing");
    state.settings = structuredClone(state.settings);
    state.settings.revision++;
    if (changed === "preset") {
      state.settings.document.assignments[0].name = "Other viewer";
      state.workspace = { ...state.workspace, setup: state.settings.document.assignments };
    } else {
      state.settings.document.name = "Other viewer";
    }
    release();
    const load = settings.locator("#load-settings-current");
    await load.waitFor();
    assert.equal(await name.inputValue(), "Still editing");
    assert(await name.evaluate((node) => node === document.activeElement));
    assert(await save.isDisabled());
    assert(await settings.locator("#settings-save-launch").isDisabled());
    await name.press("Control+s");
    await load.click();
    const field = changed === "preset" ? name : settings.locator("#settings-workspace-name");
    assert.equal(await field.inputValue(), "Other viewer");
    assert(await save.isEnabled());
    assert.equal(state.launches, 2);
    assert(!calls.some(({ request }) => request.action === "settings.update"));
  });
}

test("a successful Launch presets save preserves edits typed while saving", async (t) => {
  const assignments = [{ id: "agent", name: "Review", role: "agent", argv: ["cat"] }];
  const { page, state, calls } = await start(t, { ...userWorkspace, setup: assignments }, (_, state) => {
    state.settings.document.assignments = assignments;
    state.launches = 1;
  }, { hasTouch: true });
  const release = await holdSave(t, page, "setup.save_and_launch");
  await page.setViewportSize({ width: 320, height: 262 });
  await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  const name = settings.getByRole("textbox", { name: "Assignment name", exact: true });
  const save = settings.getByRole("button", { name: "Save shared settings", exact: true });
  await name.fill("First edit");
  await save.press("Enter");
  await poll(() => state.launches === 2);
  await name.fill("Newer edit");
  assert(await name.evaluate((node) => node === document.activeElement));
  // The daemon can return the same assignment with a different key order.
  state.settings.document.assignments = state.settings.document.assignments.map(({ argv, id, name, role }) =>
    ({ argv, id, name, role }));
  release();
  await settings.getByRole("status").getByText(/Shared settings saved/).waitFor();
  assert.equal(await name.inputValue(), "Newer edit");
  assert(await name.evaluate((node) => node === document.activeElement));
  assert.equal(state.settings.document.assignments[0].name, "First edit");
  assert(await settings.getByText("Your newer edits are still in this draft.", { exact: false }).isVisible());
  await name.tap();

  await save.press("Enter");
  await poll(() => state.launches === 3);
  const writes = calls.filter(({ request }) => request.action === "setup.save_and_launch").map(({ request }) => request);
  assert.equal(writes.length, 2);
  assert.equal(writes[1].expected.assignments[0].name, "First edit");
  assert.equal(writes[1].assignments[0].name, "Newer edit");
  assert.equal(state.settings.document.assignments[0].name, "Newer edit");
});

test("short Launch presets keep the draft and conflict recovery tappable", async (t) => {
  const assignments = [{ id: "agent", name: "Review", role: "agent", argv: ["cat"] }];
  const { page, state } = await start(t, { ...userWorkspace, setup: assignments }, (_, state) => {
    state.settings.document.assignments = assignments;
  }, { hasTouch: true });
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  await page.route("**/api/v2/actions/setup.save_and_launch", async (route) => {
    const response = await route.fetch();
    await held;
    await route.fulfill({ response });
  }, { times: 1 });
  await page.setViewportSize({ width: 320, height: 262 });
  await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
  await page.getByRole("button", { name: "Workspace settings", exact: true }).tap();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Launch presets", exact: true }).tap();
  const name = settings.getByRole("textbox", { name: "Assignment name", exact: true });
  const save = settings.getByRole("button", { name: "Save shared settings", exact: true });
  const recovery = settings.getByRole("button", { name: "Load current settings", exact: true });
  await name.fill("Updated Review");
  await save.tap();
  await poll(() => state.launches === 1);
  assert.equal(await save.evaluate((node) => getComputedStyle(node.closest("footer")).position), "sticky");
  release();
  await recovery.waitFor();
  await page.waitForFunction(() => document.activeElement === document.getElementById("load-settings-current"));
  assert.equal(await name.inputValue(), "Updated Review");
  await name.tap();
  assert(await name.evaluate((node) => node === document.activeElement));
  await recovery.tap();
  assert.equal(await name.inputValue(), "Review");
  assert(await save.isEnabled());
});

test("Launch presets keep a newer selection when a partial launch finishes", async (t) => {
  const assignments = [
    { id: "agent", name: "Review", role: "agent", argv: ["cat"] },
    { id: "runner", name: "Checks", role: "runner", argv: ["missing-check"] },
  ];
  const { page, state } = await start(t, { ...userWorkspace, setup: assignments });
  state.launches = 1;
  state.settings.document.assignments = assignments;
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  await page.route("**/api/v2/actions/setup.save_and_launch", async (route) => {
    const response = await route.fetch();
    await held;
    await route.fulfill({ response });
  });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  const runner = settings.getByRole("button", { name: "Checks · Runner", exact: true });
  const review = settings.getByRole("button", { name: "Review · Agent", exact: true });
  await runner.click();
  const launch = settings.locator("#settings-save-launch");
  await launch.click();
  await poll(() => state.launches === 2);
  await review.press("Enter");
  assert(await review.evaluate((button) => button === document.activeElement));
  release();
  await settings.getByText("Shared settings saved. Some terminals failed to start.").waitFor();
  await page.waitForFunction(() => !document.getElementById("settings").dataset.busy);
  assert.equal(await review.getAttribute("aria-current"), "true");
  assert(await review.evaluate((button) => button === document.activeElement));
});

test("Launch presets create editable Agent and command drafts with the same phone shortcuts", async (t) => {
  const { page, calls } = await start(t);
  await page.setViewportSize({ width: 320, height: 480 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  const heading = settings.getByRole("heading", { name: "Launch presets", exact: true });
  assert(await heading.evaluate((node) =>
    getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/launch.svg")));
  const shortcuts = settings.getByRole("group", { name: "Add launch preset" });
  assert.equal(await shortcuts.count(), 1);
  for (const [width, rows] of [[320, 2], [400, 2], [500, 1], [1100, 1]]) {
    await page.setViewportSize({ width, height: 640 });
    const buttons = await shortcuts.getByRole("button").evaluateAll((buttons) => buttons.map((button) => {
      const range = document.createRange();
      range.selectNodeContents(button);
      return { top: button.getBoundingClientRect().top, lines: range.getClientRects().length,
        fits: button.scrollWidth <= button.clientWidth + 1 };
    }));
    assert.equal(new Set(buttons.map(({ top }) => top)).size, rows, `${width}px`);
    assert(buttons.every(({ lines, fits }) => lines === 1 && fits), `${width}px`);
  }
  await page.setViewportSize({ width: 320, height: 480 });
  const name = settings.getByRole("textbox", { name: "Assignment name", exact: true });
  const role = settings.getByRole("combobox", { name: "Role", exact: true });
  const executable = settings.getByRole("textbox", { name: "Executable", exact: true });
  const executablePreset = settings.getByRole("combobox", { name: "Executable preset", exact: true });
  for (const [label, command] of [["Add command", ""], ["Add Agy", "agy"], ["Add Claude", "claude"], ["Add Codex", "codex"]]) {
    const shortcut = shortcuts.getByRole("button", { name: label, exact: true });
    assert.equal((await shortcut.boundingBox()).height, 29);
    assert(await shortcut.evaluate((node) =>
      getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/add.svg")));
    await shortcut.press("Enter");
    assert.equal(await name.inputValue(), command);
    assert.equal(await role.inputValue(), command ? "agent" : "runner");
    assert.equal(await executable.inputValue(), command);
    assert.equal(await executablePreset.inputValue(), command);
    assert(await name.evaluate((input) =>
      document.activeElement === input && input.selectionStart === 0 && input.selectionEnd === input.value.length));
    const launch = settings.getByRole("checkbox", { name: "Launch after saving" });
    assert(!await launch.isChecked());
    assert((await launch.locator("..").boundingBox()).height >= 44);
    if (!command) {
      await name.fill("Run checks");
      await executable.fill("cargo");
    }
  }
  assert(!calls.some(({ request }) => request.action === "setup.save_and_launch"));
  await settings.getByRole("button", { name: "Save shared settings", exact: true }).click();
  await poll(() => calls.some(({ request }) => request.action === "setup.save_and_launch"));
  const { request } = calls.find(({ request }) => request.action === "setup.save_and_launch");
  assert.deepEqual(request.launch, []);
  assert.equal(new Set(request.assignments.map(({ id }) => id)).size, 4);
  assert.deepEqual(request.assignments.map(({ name, role, argv }) => [name, role, argv]), [
    ["Run checks", "runner", ["cargo"]],
    ["agy", "agent", ["agy"]],
    ["claude", "agent", ["claude"]],
    ["codex", "agent", ["codex"]],
  ]);
});

test("Launch presets align their wide field values and actions", async (t) => {
  const { page } = await start(t);
  await page.setViewportSize({ width: 1100, height: 800 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  await settings.getByRole("button", { name: "Add Claude", exact: true }).click();
  const add = settings.getByRole("button", { name: "Add argument", exact: true });
  await add.click();
  const fields = [
    settings.getByRole("textbox", { name: "Assignment name", exact: true }),
    settings.getByRole("combobox", { name: "Role", exact: true }),
    settings.getByRole("textbox", { name: "Executable", exact: true }),
    settings.getByRole("combobox", { name: "Executable preset", exact: true }),
    settings.getByRole("textbox", { name: "Argument 1", exact: true }),
  ];
  const values = await Promise.all(fields.map((field) => field.boundingBox()));
  assert(values.every(({ x }) => Math.abs(x - values[0].x) <= 1));
  assert.equal(await add.evaluate((node) => getComputedStyle(node).justifyContent), "center");
  const mark = await settings.getByRole("checkbox", { name: "Launch after saving", exact: true }).boundingBox();
  const remove = await settings.getByRole("button", { name: "Remove assignment", exact: true }).boundingBox();
  const addBounds = await add.boundingBox();
  assert(Math.abs(mark.y + mark.height / 2 - remove.y - remove.height / 2) <= 2);
  assert(Math.abs(remove.x + remove.width - addBounds.x - addBounds.width) <= 1);
  const footer = settings.locator("#settings-actions");
  assert.equal(await footer.evaluate((node) => getComputedStyle(node).columnGap), "7px");
  const actions = await footer.getByRole("button").evaluateAll((buttons) =>
    buttons.map((button) => button.getBoundingClientRect()));
  assert.equal(actions.length, 3);
  assert(actions.every(({ height, width }) => height === 29 && Math.abs(width - actions[0].width) <= 1));

  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  assert((await add.boundingBox()).height >= 44);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: false });
  await cdp.detach();

  await page.setViewportSize({ width: 500, height: 640 });
  const medium = await Promise.all(fields.map((field) => field.boundingBox()));
  assert(medium.every(({ x }) => Math.abs(x - medium[0].x) <= 1));
  assert(await fields[0].evaluate((input) =>
    input.labels[0].getBoundingClientRect().right <= input.getBoundingClientRect().left));
  await page.setViewportSize({ width: 320, height: 640 });
  assert(await fields[0].evaluate((input) => {
    const label = input.labels[0];
    const style = getComputedStyle(label);
    return style.display === "block" && parseFloat(style.marginBlockStart) > 0 &&
      label.getBoundingClientRect().bottom <= input.getBoundingClientRect().top;
  }));
});

test("Launch presets scroll to later arguments and retain argv order", async (t) => {
  const argv = ["python3", "-B", "-m", "unittest", "-v", "-b", "-f", "--locals", "test_service.HealthTests.test_address"];
  const assignment = { id: "unit-tests", name: "Unit tests", role: "runner", argv };
  const { page, calls, state } = await start(t, { ...userWorkspace, setup: [assignment] }, undefined,
    { deviceScaleFactor: 1.5, ignoreDefaultArgs: ["--hide-scrollbars"] });
  state.settings.document.assignments = [assignment];
  await page.setViewportSize({ width: 960, height: 600 });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  const content = settings.locator("#settings-content");
  const scroll = () => content.evaluate((node) => node.scrollTop);
  const close = settings.getByRole("button", { name: "Close", exact: true });
  const first = await scroll();
  await close.press("PageDown");
  assert(await scroll() > first, "Page Down scrolls the preset fields from the header");
  const last = settings.getByLabel("Argument 8", { exact: true });
  await last.focus();
  assert.equal(await last.inputValue(), argv.at(-1));
  assert(await last.evaluate((node) => {
    const field = node.getBoundingClientRect();
    const area = node.closest("#settings-content").getBoundingClientRect();
    return node === document.activeElement && field.top >= area.top && field.bottom <= area.bottom;
  }));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-launch-arguments-scroll.png") });
  const edited = "test one\ntest two";
  await last.fill(edited);
  await settings.getByRole("button", { name: "Save shared settings", exact: true }).click();
  await poll(() => calls.some(({ request }) => request.action === "setup.save_and_launch"));
  const { request } = calls.find(({ request }) => request.action === "setup.save_and_launch");
  assert.deepEqual(request.launch, []);
  assert.deepEqual(request.assignments[0].argv, [...argv.slice(0, -1), edited]);
});

test("Launch presets change the executable without changing its arguments", async (t) => {
  const { page, calls } = await start(t);
  await page.setViewportSize({ width: 320, height: 640 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  await settings.getByRole("button", { name: "Add Claude", exact: true }).click();
  await settings.getByRole("button", { name: "Add argument", exact: true }).click();
  const argument = settings.getByRole("textbox", { name: "Argument 1", exact: true });
  await argument.fill("two words");
  const preset = settings.getByRole("combobox", { name: "Executable preset", exact: true });
  const executable = settings.getByRole("textbox", { name: "Executable", exact: true });
  await preset.selectOption("cargo");
  assert.equal(await executable.inputValue(), "cargo");
  await preset.selectOption("");
  assert.equal(await executable.inputValue(), "cargo");
  assert(await executable.evaluate((input) =>
    document.activeElement === input && input.selectionStart === 0 && input.selectionEnd === input.value.length));
  await executable.fill("./my tool");
  assert.equal(await preset.inputValue(), "");
  assert.equal(await argument.inputValue(), "two words");
  const remove = settings.getByRole("button", { name: "Remove argument 1", exact: true });
  const button = await remove.boundingBox();
  const field = await argument.boundingBox();
  assert(button.x >= field.x + field.width && Math.abs(button.y - field.y) <= 2);
  assert(button.width === 44 && button.height >= 44);
  assert(await remove.evaluate((node) =>
    getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/close.svg")));
  assert.equal(await settings.getByRole("textbox", { name: "Assignment name" }).inputValue(), "claude");
  assert.equal(await settings.getByRole("combobox", { name: "Role", exact: true }).inputValue(), "agent");
  await settings.getByRole("button", { name: "Add argument", exact: true }).click();
  const multiline = settings.getByRole("textbox", { name: "Argument 2", exact: true });
  await multiline.fill("line one");
  await multiline.press("Enter");
  await multiline.pressSequentially("line two");
  await remove.click();
  assert.equal(await argument.inputValue(), "line one\nline two");
  assert(await argument.evaluate((input) => input === document.activeElement));
  assert.equal(await remove.getAttribute("title"), "Remove argument 1");
  assert(!calls.some(({ request }) => request.action === "setup.save_and_launch"));
});

test("Launch presets update the heading position and preserve focus as presets are added and removed", async (t) => {
  const { page, calls } = await start(t);
  await page.setViewportSize({ width: 320, height: 640 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  const heading = settings.getByRole("heading", { name: "Launch presets", exact: true });
  const position = heading.locator("..").getByRole("status");
  await position.waitFor({ timeout: 1500 });
  const assertPosition = async (label) => assert.equal(await position.textContent(), label);
  await assertPosition("No assignments");
  const emptyHint = settings.getByText("Add a command or agent preset.", { exact: true });
  assert(await emptyHint.isVisible());
  const launch = settings.locator("#settings-save-launch");
  const addCommand = settings.getByRole("button", { name: "Add command", exact: true });
  const remove = settings.getByRole("button", { name: "Remove assignment", exact: true });
  assert(await launch.isDisabled());
  assert(await settings.getByRole("button", { name: "Save shared settings", exact: true }).isEnabled());
  await addCommand.click();
  await assertPosition("1 of 1");
  assert(await launch.isEnabled());
  assert(!await emptyHint.isVisible());
  assert.equal(await launch.getAttribute("aria-describedby"), "settings-launch-hint settings-launch-targets");
  assert.equal((await settings.locator("#settings-launch-hint").innerText()).replace(/\s+/g, " "),
    "Save & launch starts marked presets, or the open preset if none are marked.");
  await settings.getByRole("button", { name: "Add Claude", exact: true }).click();
  await assertPosition("2 of 2");
  const claude = settings.getByRole("button", { name: "claude · Agent", exact: true });
  await settings.getByRole("button", { name: "Untitled preset · Runner", exact: true }).click();
  await assertPosition("1 of 2");
  const [titleBounds, positionBounds] = await Promise.all([heading.boundingBox(), position.boundingBox()]);
  assert(titleBounds.x + titleBounds.width < positionBounds.x);
  assert(Math.abs(titleBounds.y + titleBounds.height / 2 - positionBounds.y - positionBounds.height / 2) <= 2);
  assert((await remove.boundingBox()).height >= 44);
  assert(await remove.evaluate((node) =>
    getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/close.svg")));
  await remove.click();
  await assertPosition("1 of 1");
  assert(await claude.evaluate((node) => document.activeElement === node));
  await remove.click();
  await assertPosition("No assignments");
  assert(await addCommand.evaluate((node) => document.activeElement === node));
  assert(await launch.isDisabled());
  assert(!calls.some(({ request }) => request.action === "setup.save_and_launch"));
});

test("Settings Save shortcuts preserve validation and never launch a marked preset", async (t) => {
  const { page, calls } = await start(t);
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const name = settings.getByRole("textbox", { name: "Workspace name" });
  await name.fill("Saved by keyboard");
  await name.press("Control+s");
  await poll(() => calls.some(({ request }) => request.action === "settings.update"));
  const writes = (action) => calls.filter(({ request }) => request.action === action).map(({ request }) => request);
  assert.equal(writes("settings.update").length, 1);
  assert.equal(writes("settings.update")[0].document.name, "Saved by keyboard");
  await settings.getByRole("button", { name: "Save shared settings", exact: true }).waitFor();
  await page.waitForFunction(() => !document.getElementById("settings").dataset.busy);

  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  await settings.getByRole("button", { name: "Add command", exact: true }).click();
  await settings.getByRole("textbox", { name: "Assignment name", exact: true }).fill("Check project");
  const command = settings.getByRole("textbox", { name: "Executable", exact: true });
  await command.clear();
  await settings.getByRole("button", { name: "Launch presets", exact: true }).press("Meta+s");
  assert(await command.evaluate((node) => !node.validity.valid && document.activeElement === node));
  assert.equal(writes("setup.save_and_launch").length, 0);
  await command.fill("cargo");
  await settings.getByRole("checkbox", { name: "Launch after saving", exact: true }).check();
  await command.press("Meta+s");
  await poll(() => writes("setup.save_and_launch").length === 1);
  assert.deepEqual(writes("setup.save_and_launch")[0].launch, []);
  assert.equal(writes("setup.save_and_launch")[0].assignments[0].argv[0], "cargo");

  await page.waitForFunction(() => !document.getElementById("settings").dataset.busy);
  await settings.getByRole("button", { name: "Preferences", exact: true }).click();
  assert(await settings.evaluate((dialog) => dialog.dispatchEvent(new KeyboardEvent(
    "keydown", { key: "s", ctrlKey: true, cancelable: true, bubbles: true },
  ))));
  assert.equal(writes("settings.update").length, 1);
  assert.equal(writes("setup.save_and_launch").length, 1);
});

test("long Launch presets scroll within Settings without moving navigation or Save", async (t) => {
  const { page } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.assignments = Array.from({ length: 10 }, (_, index) => ({
      id: String(index), name: "Checks " + index, role: "runner", argv: ["cargo", "test"],
    }));
  }, { hasTouch: true, ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.setViewportSize({ width: 320, height: 640 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  const first = settings.getByRole("button", { name: "Checks 0 · Runner", exact: true });
  await first.waitFor();
  const content = settings.locator("#settings-content");
  const nav = settings.locator("nav");
  const save = settings.getByRole("button", { name: "Save shared settings" });
  const baseline = [await nav.boundingBox(), await save.boundingBox()];
  assert.equal(await settings.evaluate((node) => node.scrollHeight - node.clientHeight), 0);
  assert(await content.evaluate((node) => node.scrollHeight > node.clientHeight));
  await settings.getByRole("button", { name: "Checks 9 · Runner", exact: true }).focus();
  assert(await content.evaluate((node) => node.scrollTop > 0));
  assert.deepEqual([await nav.boundingBox(), await save.boundingBox()], baseline);
});

test("Launch presets scroll by default and can use a compact list on a phone", async (t) => {
  const { page } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.assignments = Array.from({ length: 10 }, (_, index) => ({
      id: String(index), name: "Checks " + index, role: "runner", argv: ["cargo", "test"],
    }));
  });
  await page.setViewportSize({ width: 320, height: 420 });
  await page.getByRole("textbox", { name: "Interactive terminal" }).waitFor();
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  const picker = settings.getByRole("group", { name: "Saved launch presets" });
  const choices = picker.getByRole("button");
  const position = settings.locator("#settings-launch-position");
  await position.waitFor();
  assert.equal(await choices.count(), 10);
  assert.equal(await position.textContent(), "1 of 10");
  const previous = settings.getByRole("button", { name: "Previous assignment" });
  const next = settings.getByRole("button", { name: "Next assignment" });
  await previous.press("Enter");
  assert.equal(await position.textContent(), "10 of 10");
  assert.equal(await choices.count(), 10);
  await next.press("Enter");
  assert.equal(await position.textContent(), "1 of 10");
  await picker.getByRole("button", { name: "Checks 3 · Runner", exact: true }).click();
  const launch = settings.getByRole("checkbox", { name: "Launch after saving" });
  await launch.check();
  await next.press("Enter");
  assert.equal(await position.textContent(), "5 of 10");
  assert(await next.evaluate((button) => {
    const style = getComputedStyle(button);
    return button === document.activeElement && style.outlineStyle === "none" && style.boxShadow.includes("0px -2px");
  }));
  assert.equal(await choices.count(), 10);
  const last = picker.getByRole("button", { name: "Checks 9 · Runner", exact: true });
  assert(await last.evaluate((button) => {
    return button.getBoundingClientRect().bottom > innerHeight;
  }));
  await last.scrollIntoViewIfNeeded();
  await last.press("Enter");
  assert.equal(await position.textContent(), "10 of 10");
  assert(await last.evaluate((button) => button.getAttribute("aria-current") === "true"));
  const showFewer = settings.getByRole("button", { name: "Show fewer presets" });
  await showFewer.press("Enter");
  assert.deepEqual(await choices.allTextContents(), ["Checks 8 · Runner", "Checks 9 · Runner"]);
  const showAll = settings.getByRole("button", { name: "Show all presets" });
  assert.equal((await showAll.boundingBox()).height, 29);
  await showAll.press("Enter");
  assert.equal(await choices.count(), 10);
  const firstRevealed = picker.getByRole("button", { name: "Checks 0 · Runner", exact: true });
  assert(await firstRevealed.evaluate((button) => button === document.activeElement));
  await page.keyboard.press("Tab");
  assert(await picker.getByRole("button", { name: "Checks 1 · Runner", exact: true })
    .evaluate((button) => button === document.activeElement));
  await picker.getByRole("button", { name: "Checks 3 · Runner", exact: true }).press("Enter");
  assert(await launch.isChecked());
  await picker.getByRole("button", { name: "Checks 9 · Runner", exact: true }).press("Enter");
  assert.equal(await showFewer.getAttribute("aria-expanded"), "true");
  await showFewer.press("Enter");
  assert.equal(await choices.count(), 2);
  assert.equal(await position.textContent(), "10 of 10");
  assert(await showAll.evaluate((button) => button === document.activeElement));
  assert(await settings.evaluate((dialog) => dialog.scrollWidth === dialog.clientWidth));
  const footer = settings.locator("#settings-actions");
  await footer.locator("#settings-save-launch").waitFor();
  await settings.evaluate((dialog) => { dialog.scrollTop = 0; });
  assert(await footer.evaluate((node) => {
    const bounds = node.getBoundingClientRect();
    return bounds.top >= 0 && bounds.bottom <= innerHeight;
  }));
  const actionRows = await footer.getByRole("button").evaluateAll((buttons) => buttons.map((button) => {
    const text = document.createRange();
    text.selectNodeContents([...button.children].find((child) => child.getClientRects().length) ?? button);
    const { top, height } = button.getBoundingClientRect();
    return { top, height, lines: text.getClientRects().length, fits: button.scrollWidth <= button.clientWidth + 1 };
  }));
  assert.equal(new Set(actionRows.map(({ top }) => top)).size, 1);
  assert(actionRows.every(({ height, lines, fits }) => height === 29 && lines === 1 && fits), JSON.stringify(actionRows));
  const argument = settings.getByRole("textbox", { name: "Argument 1", exact: true });
  await argument.scrollIntoViewIfNeeded();
  await argument.focus();
  assert(await settings.evaluate((dialog) =>
    document.activeElement.getBoundingClientRect().bottom <=
      dialog.querySelector("#settings-actions").getBoundingClientRect().top));
});

test("launch presets keep one visible editor and reveal an invalid preset before saving", async (t) => {
  const assignments = [
    { id: "agent", name: "Saved agent", role: "agent", argv: ["co\ndex", "--check"] },
    ...Array.from({ length: 4 }, (_, index) => ({
      id: "extra-" + index, name: "Extra " + index, role: "runner", argv: ["cargo", "check"],
    })),
    { id: "runner", name: "Saved runner", role: "runner", argv: ["cargo", "test"] },
  ];
  const { page, calls, state } = await start(t, { ...userWorkspace, setup: assignments });
  state.settings.document.assignments = assignments;
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const name = settings.getByLabel("Workspace name");
  await name.fill("Draft workspace");
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  assert.equal(await name.isVisible(), false);
  await settings.getByRole("button", { name: "Pane widgets", exact: true }).click();
  assert(await settings.getByLabel("Show Cargo Test", { exact: true }).isVisible());
  await settings.getByRole("button", { name: "Workspace", exact: true }).click();
  assert.equal(await name.inputValue(), "Draft workspace");
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  const editors = settings.locator("#assignment-settings > fieldset:visible");
  assert.equal(await editors.count(), 1);
  assert.equal(await editors.getByLabel("Executable", { exact: true }).inputValue(), "codex");
  await editors.getByLabel("Executable", { exact: true }).clear();
  const runner = settings.getByRole("button", { name: "Saved runner · Runner", exact: true });
  await settings.getByRole("button", { name: "Previous assignment" }).click();
  assert.equal(await runner.getAttribute("aria-current"), "true");
  assert.equal(await editors.getByLabel("Executable", { exact: true }).inputValue(), "cargo");
  await settings.getByRole("button", { name: "Workspace", exact: true }).click();
  await settings.getByRole("button", { name: "Save shared settings" }).click();
  assert(await editors.getByLabel("Executable", { exact: true }).evaluate((node) => node === document.activeElement));
  assert.equal(await settings.locator("#settings-launch-position").textContent(), "1 of 6");
  assert.equal(state.launches, 0);
  await editors.getByLabel("Executable preset").selectOption("codex");
  await settings.getByRole("button", { name: "Save shared settings" }).click();
  await poll(() => state.launches === 1);
  assert.deepEqual(calls.find(({ request }) => request.action === "setup.save_and_launch").request.assignments[0].argv,
    ["codex", "--check"]);
});
