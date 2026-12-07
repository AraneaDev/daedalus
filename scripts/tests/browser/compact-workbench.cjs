const assert = require("node:assert/strict");
const { test } = require("node:test");
const { fixture, fixtureAgentOutput, poll, recordFixtureActivity, start, userWorkspace } = require("./fixture.cjs");

test("Workspace Activity keeps keyboard focus on the same recorded output during refresh", async (t) => {
  const { page, state } = await start(t);
  const open = page.getByRole("button", { name: "Activity", exact: true });
  const activity = page.getByRole("dialog", { name: "Workspace activity" });
  await open.press("Enter");
  await activity.getByText("This workspace has no recorded activity.", { exact: true }).waitFor();
  const refresh = activity.getByRole("button", { name: "Check for new activity", exact: true });
  recordFixtureActivity(state, fixture.workspace, fixtureAgentOutput(fixture.pane, 12));
  await refresh.press("Enter");
  const output = activity.getByRole("button", { name: "View recorded output", exact: true });
  await output.waitFor();
  let release;
  let received = false;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  recordFixtureActivity(state, fixture.workspace, fixtureAgentOutput(fixture.pane, 13));
  recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 4 } });
  await page.route("**/api/v2/actions/workspace.activity", async (route) => {
    const response = await route.fetch();
    received = true;
    await held;
    await route.fulfill({ response });
  }, { times: 1 });
  await refresh.press("Enter");
  await poll(() => received);
  for (let hop = 0; hop < 6 && !await output.evaluate((node) => document.activeElement === node); hop++) {
    await page.keyboard.press("Tab");
  }
  assert(await output.evaluate((node) => document.activeElement === node && node.matches(":focus-visible")));
  release();
  await activity.getByText(/Bound ports · 4/).waitFor();
  assert.equal(await output.count(), 2);
  assert(await output.nth(1).evaluate((node) => document.activeElement === node));
  await page.keyboard.press("Enter");
  await activity.waitFor({ state: "hidden" });
  assert.equal(await page.locator("#pane-id").textContent(), fixture.pane);
});

test("a workbench notice leaves the short Agent Board draft actions visible", async (t) => {
  const { page } = await start(t, userWorkspace, async (page, state) => {
    state.board.orchestrator = "worker";
    state.board.participants = [{ name: "worker", pane: fixture.pane, online: true }];
    await page.addInitScript(() => {
      Object.defineProperty(navigator, "clipboard", {
        value: { readText: () => Promise.reject(new DOMException("Permission denied", "NotAllowedError")) },
      });
    });
  }, { hasTouch: true });
  await page.setViewportSize({ width: 320, height: 262 });
  await page.getByRole("button", { name: "Terminal actions", exact: true }).tap();
  const menu = page.getByRole("dialog", { name: "Terminal actions", exact: true });
  await menu.getByRole("button", { name: "Paste from clipboard", exact: true }).tap();
  const notice = page.getByTestId("workbench-status");
  await notice.getByText(/^Clipboard access was denied/).waitFor();
  await page.getByRole("button", { name: "Agent Board", exact: true }).tap();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Propose task", exact: true }).tap();
  const draft = board.getByRole("region", { name: "Propose task", exact: true });
  const submit = draft.getByRole("button", { name: "Propose task", exact: true });
  await submit.waitFor();
  const footer = await draft.locator(".board-operation-footer").boundingBox();
  const noticeBox = await notice.boundingBox();
  assert(noticeBox.y + noticeBox.height <= footer.y, "the notice leaves both draft actions visible");
  await draft.getByRole("button", { name: "Back", exact: true }).tap();
  await draft.waitFor({ state: "hidden" });
});

test("Workspace Activity restores focus when the recorded terminal is removed", async (t) => {
  const { page, state } = await start(t);
  await page.getByRole("button", { name: "Activity", exact: true }).press("Enter");
  const activity = page.getByRole("dialog", { name: "Workspace activity" });
  await activity.getByText("This workspace has no recorded activity.", { exact: true }).waitFor();
  const refresh = activity.getByRole("button", { name: "Check for new activity", exact: true });
  recordFixtureActivity(state, fixture.workspace, fixtureAgentOutput());
  await refresh.press("Enter");
  const output = activity.getByRole("button", { name: "View recorded output", exact: true });
  await output.focus();
  state.workspace = { ...state.workspace, panes: state.workspace.panes.filter(({ id }) => id !== fixture.pane) };
  await page.evaluate(() => refreshWorkspace(true));
  await output.waitFor({ state: "hidden" });
  const history = activity.getByRole("list", { name: "Activity history" });
  assert(await history.evaluate((node) => document.activeElement === node && node.tabIndex === 0));
  await history.getByText(/Agent output · Row 13/).waitFor();
  state.activity.set(fixture.workspace, []);
  let release;
  let received = false;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  await page.route("**/api/v2/actions/workspace.activity", async (route) => {
    const response = await route.fetch();
    received = true;
    await held;
    await route.fulfill({ response });
  }, { times: 1 });
  await refresh.press("Enter");
  await poll(() => received);
  await history.focus();
  release();
  await activity.getByText(/Earlier activity is no longer available/).waitFor();
  assert(await refresh.evaluate((node) => document.activeElement === node));
  assert(!(await history.isVisible()));
});

test("compact Sharing opens with its heading and source in view", async (t) => {
  const { page } = await start(t, userWorkspace, undefined, { hasTouch: true });
  const opener = page.getByRole("button", { name: "Sharing", exact: true });
  const settings = page.getByRole("dialog", { name: "Workspace settings", exact: true });
  const heading = settings.getByRole("heading", { name: "Workspace sharing", exact: true });
  const source = settings.getByRole("radio", { name: "Local TOML file", exact: true });
  for (const height of [262, 720]) {
    await page.setViewportSize({ width: 320, height });
    await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
    await opener.tap();
    assert(await heading.evaluate((node) => {
      const dialog = node.closest("dialog");
      const header = dialog.querySelector(":scope > header");
      const bounds = node.getBoundingClientRect();
      return document.activeElement === node && bounds.top >= header.getBoundingClientRect().bottom &&
        bounds.bottom <= dialog.getBoundingClientRect().bottom;
    }), "Sharing opens with its focused heading inside the dialog at " + height + "px");
    assert(await source.evaluate((node) => {
      const rect = node.getBoundingClientRect();
      const target = document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2);
      return node === target;
    }), "the import source is usable without scrolling");
    await page.keyboard.press("Escape");
    await settings.waitFor({ state: "hidden" });
  }
});

test("browser Preferences accepts an exact terminal font size and keeps the slider usable", async (t) => {
  const { page } = await start(t, userWorkspace, undefined, { hasTouch: true });
  await page.setViewportSize({ width: 320, height: 262 });
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const openPreferences = async () => {
    await page.getByRole("button", { name: "Workspace settings", exact: true }).press("Enter");
    await settings.getByRole("button", { name: "Preferences", exact: true }).press("Enter");
  };
  const exact = settings.getByRole("spinbutton", { name: "Exact terminal font size" });
  const slider = settings.getByRole("slider", { name: "Terminal font size" });
  const fontSize = () => page.evaluate(() => getComputedStyle(document.getElementById("terminal-measure")).fontSize);
  await openPreferences();
  assert.equal(await exact.count(), 1);
  await exact.fill("16.25");
  await exact.press("Enter");
  assert.equal(await fontSize(), "16.25px");
  assert.equal(await exact.inputValue(), "16.25");
  assert(await exact.evaluate((input) => input === document.activeElement));
  await exact.fill("35");
  await exact.press("Enter");
  assert.equal(await fontSize(), "16.25px");
  assert(await exact.evaluate((input) => input.validity.rangeOverflow));
  await page.reload();
  await openPreferences();
  assert.equal(await exact.inputValue(), "16.25");
  assert.equal(await fontSize(), "16.25px");
  await slider.press("End");
  assert.equal(await exact.inputValue(), "32");
  assert.equal(await fontSize(), "32px");
});

test("browser Preferences offers the desktop theme palettes and keeps the standard theme switch", async (t) => {
  const { page } = await start(t);
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).press("Enter");
  await settings.getByRole("button", { name: "Preferences", exact: true }).press("Enter");
  const theme = settings.getByRole("combobox", { name: "Theme", exact: true });
  const appearance = () => page.evaluate(() => {
    const css = getComputedStyle(document.documentElement);
    return [css.colorScheme, css.getPropertyValue("--base").trim(), css.getPropertyValue("--ansi-1").trim()];
  });
  const cases = [
    ["catppuccin-mocha", "dark", "#11111b", "#f38ba8"],
    ["tokyo-night", "dark", "#16161e", "#f7768e"],
    ["gruvbox-dark", "dark", "#1d2021", "#cc241d"],
    ["solarized-light", "light", "#e6dfcb", "#dc322f"],
  ];
  for (const [name, ...colors] of cases) {
    assert.equal(await theme.locator('option[value="' + name + '"]').count(), 1);
    await theme.selectOption(name);
    assert.deepEqual(await appearance(), colors);
    assert(await page.locator(".rail").evaluate((rail) => {
      const css = getComputedStyle(rail);
      return css.getPropertyValue("--workspace-selection") === css.getPropertyValue("--tint");
    }));
  }
  await page.emulateMedia({ colorScheme: "dark" });
  await page.reload();
  await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
  assert.deepEqual(await appearance(), cases.at(-1).slice(1));
  await page.getByRole("button", { name: "Switch to dark theme", exact: true }).press("Enter");
  assert.deepEqual(await appearance(), ["dark", "#08090b", "#f85149"]);
});

test("keyboard activation keeps a Settings navigation button visible on a short screen", async (t) => {
  const { page } = await start(t, userWorkspace, undefined, { hasTouch: true });
  await page.setViewportSize({ width: 320, height: 262 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).press("Enter");
  const dialog = page.getByRole("dialog", { name: "Workspace settings", exact: true });
  await dialog.getByLabel("Workspace name", { exact: true }).waitFor();
  const rail = dialog.getByRole("navigation", { name: "Settings sections", exact: true });
  const button = rail.getByRole("button", { name: "Templates", exact: true });
  await rail.getByRole("button", { name: "Workspace", exact: true }).press("Tab");
  for (let hop = 0; hop < 14 && !await button.evaluate((node) => document.activeElement === node); hop++) {
    await page.keyboard.press("Tab");
  }
  const visibleFocus = () => button.evaluate((node) => {
    const settings = node.closest("dialog");
    const header = settings.querySelector(":scope > header");
    const bounds = node.getBoundingClientRect();
    const hit = document.elementFromPoint(bounds.left + bounds.width / 2, bounds.top + bounds.height / 2);
    return node === document.activeElement && node.matches(":focus-visible") && node.contains(hit) &&
      bounds.top >= header.getBoundingClientRect().bottom && bounds.bottom <= settings.getBoundingClientRect().bottom;
  });
  assert(await visibleFocus());
  await page.keyboard.press("Enter");
  assert.equal(await button.getAttribute("aria-current"), "true");
  assert(await visibleFocus(), "the active Settings destination and its focus underline stay visible");
});
