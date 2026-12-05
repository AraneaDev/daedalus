const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const { test } = require("node:test");
const { board_destination_baseline: boardBaseline } = require("../fixtures/workbench-ux-scenarios.json");
const { assets, fixture, poll, replacementPane, secondPane, spawnedPane, start, userWorkspace } = require("./fixture.cjs");

test("board_destination_baseline selects each supported destination and keeps its labels", async (t) => {
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    await page.setViewportSize(boardBaseline.viewport.compact);
    state.board.participants = boardBaseline.seed.participants.map((name, index) => ({
      name, pane: userWorkspace.panes[index].id, online: true,
    }));
    state.board.orchestrator = boardBaseline.seed.participants[0];
  }, { hasTouch: true });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByText("Orchestrator · " + boardBaseline.seed.participants[0] + " · Online", { exact: true }).waitFor();
  const nav = board.getByRole("navigation", { name: "Agent Board destinations" });
  assert.deepEqual(await nav.getByRole("button").allTextContents(), boardBaseline.expected.destinations);
  for (const name of boardBaseline.expected.destinations) {
    const destination = nav.getByRole("button", { name, exact: true });
    await destination.press("Enter");
    assert.equal(await destination.getAttribute("aria-current"), "true");
    await board.getByRole("region", { name, exact: true }).waitFor();
  }
  await poll(() => boardBaseline.expected.requiredReads.every((action) =>
    calls.some(({ request }) => request.action === action)));
});

test("the workbench starts from one module with private application bindings", async (t) => {
  const { page, errors } = await start(t, userWorkspace, undefined, { exposeBindings: false });
  await page.getByRole("heading", { name: userWorkspace.name }).waitFor();
  assert.deepEqual(await page.locator("script[src]").evaluateAll((scripts) =>
    scripts.map(({ type, src }) => [type, new URL(src).pathname])), [["module", "/workbench-entry.js"]]);
  assert.equal(await page.evaluate(() => typeof refreshAll), "undefined");
  assert.deepEqual(errors, []);
});

test("workbench fixture serves the SVG masks referenced by its stylesheets", async (t) => {
  const { page } = await start(t);
  const stylesheets = ["workbench.css", "workbench-agent-board.css"];
  const paths = new Set(stylesheets.flatMap((name) =>
    [...readFileSync(join(assets, name), "utf8").matchAll(/url\("(\/workbench-icons\/[a-z0-9-]+\.svg)"\)/g)]
      .map(([, path]) => path)));
  assert(paths.size >= 3);
  const icons = await Promise.all([...paths].map(async (path) => {
    const response = await page.request.get(new URL(path, page.url()).href);
    return [path, response.status(), response.headers()["content-type"]?.split(";")[0]];
  }));
  assert.deepEqual(icons.filter(([, status, type]) => status !== 200 || type !== "image/svg+xml"), []);
});

test("Workbench scrollbars share the desktop thumb and track in both themes", async (t) => {
  const { page } = await start(t);
  await page.locator(".terminal-viewport").first().waitFor();
  for (const theme of ["dark", "light"]) {
    const styles = await page.evaluate((theme) => {
      document.documentElement.dataset.theme = theme;
      const sample = document.createElement("span");
      sample.style.color = "var(--scrollbar-thumb)";
      sample.style.backgroundColor = "var(--scrollbar-track)";
      document.body.append(sample);
      const expected = getComputedStyle(sample);
      const surfaces = ["html", ".terminal-viewport", "#settings-content", "#board-destinations", "#widget-action-result"];
      const actual = surfaces.map((selector) => {
        const element = document.querySelector(selector);
        const sizing = getComputedStyle(element, "::-webkit-scrollbar");
        const track = getComputedStyle(element, "::-webkit-scrollbar-track");
        const thumb = getComputedStyle(element, "::-webkit-scrollbar-thumb");
        return [sizing.width, track.backgroundColor, thumb.backgroundColor, thumb.borderRadius];
      });
      return { expected: ["10px", expected.backgroundColor, expected.color, "6px"], actual };
    }, theme);
    for (const style of styles.actual) assert.deepEqual(style, styles.expected, theme);
  }
});

test("Workbench utilities share icons and keep keyboard labels and actions", async (t) => {
  const { page, errors } = await start(t, userWorkspace, (page) => page.emulateMedia({ colorScheme: "dark" }));
  const utility = (name) => page.getByRole("button", { name, exact: true });
  const assertIcon = async (control, icon) => {
    const mask = await control.evaluate((node) => getComputedStyle(node, "::before").maskImage);
    assert(mask.includes(`/workbench-icons/${icon}.svg`));
  };
  const tooltip = async (control) => page.locator("#" + await control.getAttribute("aria-labelledby"));

  await page.getByRole("button", { name: "Split terminals", exact: true }).waitFor();
  assert.deepEqual(await page.locator(".workbench-utilities button").evaluateAll((buttons) => buttons.map((node) => node.id)),
    ["open-commands", "toggle-split", "theme", "open-settings"]);
  assert.deepEqual(await page.locator("#workspace-views button").evaluateAll((buttons) => buttons.map((node) => node.id)),
    ["back-to-terminals", "open-board"]);

  const command = utility("Search commands");
  assert.equal(await page.locator("#open-commands").getAttribute("aria-keyshortcuts"), "Control+K Meta+K");
  await assertIcon(command, "command-search");
  assert.equal(await command.innerText(), "");
  const commandTooltip = await tooltip(command);
  assert(!(await commandTooltip.isVisible()));
  await command.hover();
  await commandTooltip.waitFor();
  await commandTooltip.hover();
  assert(await commandTooltip.isVisible());
  await page.keyboard.press("Escape");
  await commandTooltip.waitFor({ state: "hidden" });
  await page.mouse.move(0, 0);
  await page.keyboard.press("Tab");
  await page.keyboard.press("Tab");
  assert(await page.locator("#back-to-terminals").evaluate((node) => node === document.activeElement));
  await page.keyboard.press("Tab");
  assert(await page.locator("#open-board").evaluate((node) => node === document.activeElement));
  await page.keyboard.press("Tab");
  assert(await command.evaluate((node) => {
    const style = getComputedStyle(node);
    const surface = getComputedStyle(node, "::after");
    return node === document.activeElement && node.matches(":focus-visible") &&
      style.outlineStyle === "none" && style.boxShadow === "none" &&
      surface.height === "29px" && surface.boxShadow.includes("0px -2px");
  }));
  await page.emulateMedia({ forcedColors: "active" });
  assert(await command.evaluate((node) => {
    const style = getComputedStyle(node);
    const surface = getComputedStyle(node, "::after");
    return style.outlineStyle === "none" && style.borderBlockEndWidth === "0px" &&
      surface.borderBlockEndWidth === "2px" && surface.borderBlockStartWidth === "0px";
  }));
  await page.emulateMedia({ forcedColors: "none" });
  await commandTooltip.waitFor();
  await page.keyboard.press("Enter");
  const palette = page.getByRole("dialog", { name: "Command palette" });
  await palette.waitFor();
  assert.equal(await palette.evaluate((node) => node.offsetWidth), 296);
  await palette.getByRole("searchbox", { name: "Search commands" }).fill("No matching command");
  await page.keyboard.press("Escape");
  await palette.waitFor({ state: "hidden" });
  assert(await command.evaluate((node) => node === document.activeElement));

  const light = utility("Switch to light theme");
  await assertIcon(light, "sun");
  await light.press("Space");
  const dark = utility("Switch to dark theme");
  await assertIcon(dark, "moon");
  assert.equal(await page.locator("html").getAttribute("data-theme"), "light");
  await dark.press("Enter");
  assert.equal(await page.locator("html").getAttribute("data-theme"), "dark");

  const split = utility("Split terminals");
  await assertIcon(split, "split");
  await split.press("Enter");
  const focus = utility("Focus terminal");
  await assertIcon(focus, "focus");
  assert(await page.getByRole("complementary", { name: "Other terminals" }).isVisible());
  const terminal = page.getByRole("textbox", { name: "Interactive terminal" });
  const focusStyle = () => page.locator(".terminal-header").evaluate((node) => {
    const indicator = getComputedStyle(node, "::before");
    const viewport = getComputedStyle(document.getElementById("terminal-viewport"));
    return { marker: indicator.opacity, height: parseFloat(indicator.height), viewportOutline: viewport.outlineStyle };
  });
  await terminal.focus();
  assert.equal((await focusStyle()).marker, "1");
  await focus.press("Space");
  assert(await split.isVisible());
  assert.equal((await focusStyle()).marker, "0");
  await terminal.focus();
  const focused = await focusStyle();
  assert.equal(focused.marker, "0");
  assert(focused.height >= 12 && focused.height <= 32);
  assert.equal(focused.viewportOutline, "none");
  const currentTab = page.locator('#terminals button[aria-current="true"]');
  assert.equal(await currentTab.evaluate((node) => getComputedStyle(node.parentElement, "::after").height), "2px");

  const settings = utility("Workspace settings");
  await page.setViewportSize({ width: 1440, height: 900 });
  await assertIcon(settings, "settings");
  await settings.press("Enter");
  const dialog = page.getByRole("dialog", { name: "Workspace settings" });
  await dialog.waitFor();
  assert.deepEqual(await dialog.evaluate((node) => ({
    width: node.offsetWidth,
    height: node.offsetHeight,
    rail: node.querySelector("nav").offsetWidth,
  })), { width: 940, height: 710, rail: 186 });
  await dialog.getByRole("button", { name: "Workspace", exact: true }).click();
  const save = dialog.getByRole("button", { name: "Save shared settings" });
  await save.waitFor();
  assert(await save.evaluate((node) => node.form?.id === "shared-settings-form" &&
    !document.getElementById("settings-content").contains(node)));
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  assert(await settings.evaluate((node) => node === document.activeElement));

  const board = utility("Agent Board");
  assert.equal(await board.innerText(), "Agent Board");
  await assertIcon(board, "board");
  await board.press("Enter");
  const boardRegion = page.getByRole("region", { name: "Agent Board", exact: true });
  await boardRegion.waitFor();
  await page.locator("#workspace-views").getByRole("button", { name: "Terminals", exact: true }).press("Enter");
  assert(await terminal.evaluate((node) => node === document.activeElement));
  assert.equal(await currentTab.evaluate((node) => getComputedStyle(node.parentElement, "::after").height), "2px");
  await command.hover();
  await commandTooltip.waitFor();
  await page.keyboard.press("Escape");
  await commandTooltip.waitFor({ state: "hidden" });
  assert(await terminal.evaluate((node) => node === document.activeElement));

  for (const width of [320, 800, 1440]) {
    await page.setViewportSize({ width, height: 900 });
    if (width === 320) {
      const controls = await page.locator(".workbench-utilities button").evaluateAll((buttons) =>
        buttons.map((node) => {
          const rect = node.getBoundingClientRect();
          return [rect.y, rect.width, rect.height];
        }));
      assert(controls.every(([y, w, h]) => y === controls[0][0] && w >= 44 && h >= 44));
    }
    for (const control of [command, light, split, settings]) {
      await control.hover();
      const notice = await (await tooltip(control)).boundingBox();
      assert(notice && notice.x >= 0 && notice.x + notice.width <= width);
    }
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  }
  await page.setViewportSize({ width: 320, height: 220 });
  await settings.focus();
  const viewport = page.locator("#terminal-viewport");
  await viewport.evaluate((node) => window.scrollBy(0, node.getBoundingClientRect().top + 12));
  const header = await page.locator(".terminal-header").boundingBox();
  assert(header.y + header.height <= 0);
  const scrolled = await viewport.boundingBox();
  assert(scrolled.y <= 0 && scrolled.y + scrolled.height > 32);
  await page.mouse.click(scrolled.x + 32, 32);
  assert(await terminal.evaluate((node) => node === document.activeElement));
  assert.equal((await viewport.boundingBox()).y, scrolled.y);
  const assertLeadingEdge = async () => {
    const edge = await viewport.evaluate((node) => {
      const style = getComputedStyle(node);
      const header = getComputedStyle(document.querySelector(".terminal-header"), "::before");
      return [style.borderInlineStartWidth, style.borderInlineStartColor, header.backgroundColor];
    });
    assert.equal(edge[0], "1px");
    assert.equal(edge[1], edge[2]);
  };
  await assertLeadingEdge();
  await page.emulateMedia({ forcedColors: "active" });
  await assertLeadingEdge();
  assert.equal(await command.evaluate((node) => getComputedStyle(node, "::before").forcedColorAdjust), "none");
  assert.deepEqual(errors, []);
});

test("utility tooltips leave the narrow workspace view tabs visible and tappable", async (t) => {
  const { page } = await start(t, userWorkspace, undefined, { hasTouch: true });
  const settings = page.getByRole("button", { name: "Workspace settings", exact: true });
  const tooltip = page.locator("#settings-tooltip");
  const command = page.getByRole("button", { name: "Search commands", exact: true });
  const commandTooltip = page.locator("#commands-tooltip");
  const views = page.getByRole("navigation", { name: "Workspace views" });
  const board = views.getByRole("button", { name: "Agent Board", exact: true });
  const terminals = views.getByRole("button", { name: "Terminals", exact: true });
  const openSettingsTooltip = async () => {
    await settings.press("Enter");
    const dialog = page.getByRole("dialog", { name: "Workspace settings" });
    await dialog.waitFor();
    await page.keyboard.press("Escape");
    await dialog.waitFor({ state: "hidden" });
    await tooltip.waitFor();
  };
  for (const width of [320, 420, 520]) {
    await page.setViewportSize({ width, height: 640 });
    await openSettingsTooltip();
    const [label, tabs] = await Promise.all([tooltip.boundingBox(), views.boundingBox()]);
    assert(label.y >= tabs.y + tabs.height || label.x >= tabs.x + tabs.width, JSON.stringify({ width, label, tabs }));
    await command.hover();
    assert(await tooltip.isHidden());
    const [trigger, commandLabel] = await Promise.all([command.boundingBox(), commandTooltip.boundingBox()]);
    const gap = (trigger.y + trigger.height + commandLabel.y) / 2;
    await page.mouse.move(trigger.x + trigger.width / 2, gap, { steps: 4 });
    await page.mouse.move(commandLabel.x + commandLabel.width / 2, gap, { steps: 8 });
    await commandTooltip.hover();
    assert(await tooltip.isHidden());
    await page.mouse.move(0, 0);
    await tooltip.waitFor();
  }
  // Complete mouse checks before a touch tap changes Chromium's hover state.
  for (const width of [320, 420, 520]) {
    await page.setViewportSize({ width, height: 640 });
    await openSettingsTooltip();
    await board.tap();
    await page.getByRole("region", { name: "Agent Board", exact: true }).waitFor();
    await terminals.tap();
  }
});

test("live session names reach tabs, split panes and recipient options without losing focus", async (t) => {
  const [agent, runner] = userWorkspace.panes;
  const longName = "Deployment acceptance " + "x".repeat(150);
  const workspace = { ...userWorkspace, panes: [
    { ...agent, session_name: "Release editor" },
    { ...runner, session_name: longName, status: "busy" },
  ] };
  const { page, state } = await start(t, workspace);
  const agentTab = page.getByTestId("terminal-" + agent.id);
  const runnerTab = page.getByTestId("terminal-" + runner.id);
  await agentTab.getByText("Release editor", { exact: true }).waitFor();
  assert.equal(await runnerTab.textContent(), longName);
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await agentTab.press("Control+k");
  const commands = page.getByRole("dialog", { name: "Command palette", exact: true });
  await commands.waitFor();
  const original = await agentTab.elementHandle();
  state.workspace = { ...workspace, panes: [{ ...workspace.panes[0], session_name: "Release author" }, workspace.panes[1]] };
  await page.evaluate(() => refreshWorkspace(true));
  assert(await original.evaluate((node) => node.isConnected && node.textContent === "Release author"));
  await page.keyboard.press("Escape");
  await commands.waitFor({ state: "hidden" });
  await page.waitForFunction((id) => document.activeElement?.dataset.id === id, agent.id);
  assert.equal(await agentTab.getAttribute("aria-current"), "true");
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  const split = page.getByRole("region", { name: longName + " terminal", exact: true });
  await split.getByRole("button", { name: "Focus " + longName + " terminal", exact: true }).waitFor();
  assert.equal(await split.locator(".split-pane-status").textContent(), "· Running");
  await runnerTab.click();
  await page.getByRole("button", { name: "Terminal actions", exact: true }).click();
  await page.getByRole("button", { name: "Inspect runner failure", exact: true }).click();
  const recipient = page.getByLabel("Send to agent");
  await page.getByText("Expected marker was absent").waitFor();
  assert.equal(await recipient.inputValue(), agent.id);
  assert.equal(await recipient.locator("option:checked").textContent(), "Release author");
  await page.keyboard.press("Escape");
  state.workspace.panes[1] = { ...state.workspace.panes[1], status: { exited: { code: 4 } } };
  await page.setViewportSize({ width: 320, height: 720 });
  await page.evaluate(() => refreshWorkspace(true));
  await runnerTab.getByText("Exited 4 ·", { exact: true }).waitFor();
  assert.equal(await runnerTab.textContent(), "Exited 4 · " + longName);
  assert.equal(await runnerTab.getAttribute("data-exit"), "failed");
  assert(await runnerTab.locator(".terminal-tab-name").evaluate((name) =>
    name.clientWidth >= 64 && name.closest("button").offsetHeight >= 44));
  assert.match(await runnerTab.getAttribute("title"), /Exited 4/);
  await page.getByRole("button", { name: "Focus terminal", exact: true }).click();
  assert(await runnerTab.locator(".terminal-tab-name").evaluate((name) =>
    name.clientWidth >= 64 && name.closest("button").offsetHeight >= 44));
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));

  state.workspace.panes[1] = { ...state.workspace.panes[1], status: { exited: { code: null } }, last_exit_code: 7 };
  await page.evaluate(() => refreshWorkspace(true));
  await runnerTab.getByText("Exited ·", { exact: true }).waitFor();
  assert.equal(await runnerTab.getAttribute("data-exit"), null);
});

test("Service and Runner tabs follow live process status in Focus and Split", async (t) => {
  const [agent, runner] = userWorkspace.panes;
  const service = { ...runner, id: spawnedPane, role: "service", status: "busy" };
  const workspace = { ...userWorkspace, panes: [agent, { ...runner, session_name: "R" }, service] };
  const { page, state } = await start(t, workspace);
  const tab = page.getByTestId("terminal-" + runner.id);
  const serviceTab = page.getByTestId("terminal-" + service.id);
  const indicator = (button) => button.evaluate((node) => getComputedStyle(node, "::before").backgroundColor);
  const color = (value) => page.evaluate((value) => {
    const swatch = document.createElement("span");
    swatch.style.color = value;
    document.body.append(swatch);
    const resolved = getComputedStyle(swatch).color;
    swatch.remove();
    return resolved;
  }, value);
  const idle = "color-mix(in srgb, var(--success) 75%, black)";
  await tab.waitFor();
  assert.equal(await indicator(tab), await color(idle));
  assert.equal(await indicator(serviceTab), await color("var(--warning)"));
  for (const processTab of [tab, serviceTab]) {
    assert.equal(await processTab.evaluate((node) => getComputedStyle(node, "::before").marginInlineEnd), "8px");
  }
  assert.equal(await tab.getAttribute("aria-description"), "Idle");

  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  const passive = page.getByRole("button", { name: "Focus R terminal", exact: true });
  await passive.waitFor();
  assert((await tab.boundingBox()).width >= 44);
  await tab.focus();
  const original = await tab.elementHandle();
  const scroll = () => page.locator("#terminals").evaluate((node) => node.scrollLeft);
  const before = await scroll();
  for (const [status, description, ink] of [
    ["starting", "Starting", "var(--accent)"],
    ["busy", "Busy", "var(--warning)"],
    ["idle", "Idle", idle],
  ]) {
    state.workspace.panes[1] = { ...state.workspace.panes[1], status };
    await page.evaluate(() => refreshWorkspace(true));
    assert.equal(await indicator(tab), await color(ink));
    assert.equal(await indicator(passive), await indicator(tab));
    assert.equal(await tab.getAttribute("aria-description"), description);
    assert(await original.evaluate((node) => node.isConnected && node === document.activeElement));
    assert.equal(await scroll(), before);
  }

  state.workspace.panes[1] = { ...state.workspace.panes[1], status: { exited: { code: 4 } } };
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await indicator(tab), await color("var(--muted)"));
  assert.equal(await tab.getAttribute("aria-description"), null);
  await tab.press("Enter");
  await page.getByRole("button", { name: "Focus terminal", exact: true }).click();
  assert.equal(await tab.getAttribute("aria-current"), "true");
  assert.equal(await tab.evaluate((node) => getComputedStyle(node).color), await color("var(--danger)"));
  await page.emulateMedia({ forcedColors: "active" });
  assert.equal(await indicator(tab), await color("ButtonText"));
});

test("Agent tab attention survives pane switches and clears on a visible visit", async (t) => {
  const agent = { ...userWorkspace.panes[0], launch_preset: "codex", tab_activity: { attention_seq: 4, working_frame: "◐" } };
  const other = { ...agent, id: spawnedPane, launch_preset: "claude",
    tab_activity: { attention_seq: 7, working_frame: null } };
  const { page, state } = await start(t, { ...userWorkspace, panes: [agent, other] });
  const codex = page.getByRole("button", { name: "Codex", exact: true });
  const claude = page.getByRole("button", { name: "Claude", exact: true });
  const marker = claude.locator(".terminal-tab-attention");
  const glyph = () => marker.evaluate((node) => getComputedStyle(node, "::before").content);
  const update = async (seq, working_frame) => {
    state.workspace.panes[1] = { ...other, tab_activity: { attention_seq: seq, working_frame } };
    await page.evaluate(() => refreshWorkspace(true));
  };
  await codex.waitFor();
  assert.equal(await codex.getAttribute("aria-description"), "Working");
  assert.equal(await claude.getAttribute("aria-description"), null);
  const original = await codex.elementHandle();
  await codex.focus();
  const idleTabWidth = (await claude.boundingBox()).width;
  await update(7, "⠋");
  assert.equal((await claude.boundingBox()).width, idleTabWidth);
  assert.equal(await claude.getAttribute("aria-description"), "Working");
  await page.emulateMedia({ reducedMotion: "reduce" });
  assert.equal(await glyph(), '"•"');
  await update(8, "⠹");
  assert.equal(await claude.getAttribute("aria-description"), "Unread notification");
  assert.equal(await glyph(), '"●"');
  const label = claude.locator(".terminal-tab-name");
  const [markBox, labelBox] = await Promise.all([marker.boundingBox(), label.boundingBox()]);
  assert(labelBox.x - (markBox.x + markBox.width) >= 4);
  assert(await original.evaluate((node) => document.activeElement === node));
  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  assert.equal(await claude.getAttribute("aria-description"), "Unread notification");
  await claude.press("Enter");
  assert.equal(await claude.getAttribute("aria-description"), "Working");
  await codex.press("Enter");
  await update(6, null);
  await update(8, null);
  assert.equal(await claude.getAttribute("aria-description"), null);

  await claude.press("Enter");
  await page.getByRole("button", { name: "Search commands", exact: true }).click();
  const palette = page.getByRole("dialog", { name: "Command palette" });
  await palette.waitFor();
  await update(9, null);
  assert.equal(await claude.getAttribute("aria-description"), "Unread notification");
  await page.keyboard.press("Escape");
  await palette.waitFor({ state: "hidden" });
  await page.waitForFunction((id) => !document.querySelector('[data-id="' + id + '"]').hasAttribute("aria-description"), spawnedPane);

  await codex.press("Enter");
  await update(10, null);
  assert.equal(await claude.getAttribute("aria-description"), "Unread notification");
  state.daemonCursor = { ...fixture.cursor, epoch: "77777777-7777-4777-8777-777777777777" };
  await update(1, null);
  assert.equal(await claude.getAttribute("aria-description"), null);
  await update(2, null);
  assert.equal(await claude.getAttribute("aria-description"), "Unread notification");
});

test("terminal tabs use native preset names and numbering without application artwork", async (t) => {
  const agent = userWorkspace.panes[0];
  const runner = userWorkspace.panes[1];
  const panes = [
    { ...agent, launch_preset: " CLAUDE ", session_name: "Release editor" },
    { ...agent, launch_preset: "claude" },
    { ...agent, launch_preset: "codex" },
    { ...agent, launch_preset: "agy" },
    { ...agent, launch_preset: "shell", session_name: "   " },
    { ...agent, launch_preset: "Custom launcher" },
    { ...runner, launch_preset: "cargo-test" },
    { ...runner, launch_preset: "cargo-check" },
  ].map((pane, index) => ({ ...pane, id: "00000000-0000-4000-8000-" + (index + 1).toString().padStart(12, "0") }));
  const { page } = await start(t, { ...userWorkspace, panes });
  await page.setViewportSize({ width: 1440, height: 900 });
  const tabs = panes.map(({ id }) => page.getByTestId("terminal-" + id));
  await tabs[0].getByText("Release editor", { exact: true }).waitFor();
  assert.deepEqual(await Promise.all(tabs.map((tab) => tab.textContent())), [
    "Release editor", "Claude 2", "Codex", "Antigravity", "Agent 1", "Agent 2", "Cargo Test", "Cargo Check",
  ]);
  for (const agent of tabs.slice(0, 6)) {
    assert(await agent.evaluate((node) => getComputedStyle(node, "::before").content === "none"));
  }
});

test("Terminal actions share toolbar shortcuts and keyboard navigation", async (t) => {
  const { page } = await start(t);
  const opener = page.getByRole("button", { name: "Terminal actions", exact: true });
  const menu = page.getByRole("dialog", { name: "Terminal actions", exact: true });
  const action = (name) => menu.getByRole("button", { name, exact: true });
  const focused = (control) => control.evaluate((node) => node === document.activeElement);
  await page.waitForFunction(() => !document.getElementById("older-output").disabled);
  await opener.press("Enter");
  await menu.waitFor();
  assert(await focused(action("Find")));
  for (const [label, icon] of [
    ["Find", "search"], ["Older output", "history"], ["Take control of size", "take-size"],
    ["Interrupt process", "interrupt"], ["Copy selection", "copy"], ["Paste from clipboard", "clipboard"],
    ["Replace agent", "settings"], ["Close terminal", "close"],
  ]) {
    const row = action(label);
    assert((await row.boundingBox()).height >= 44);
    const mask = await row.evaluate((node) => getComputedStyle(node, "::before").maskImage);
    assert(mask.includes("/workbench-icons/" + icon + ".svg"));
  }
  await page.keyboard.press("ArrowDown");
  assert(await focused(action("Older output")));
  await page.keyboard.press("Home");
  await page.keyboard.press("Enter");
  await menu.waitFor({ state: "hidden" });
  assert(await focused(page.getByRole("searchbox", { name: "Find terminal text" })));
  await page.keyboard.press("Escape");

  await opener.press("Enter");
  const input = menu.getByLabel("Terminal input", { exact: true });
  await input.focus();
  await input.fill("draft");
  await input.press("Home");
  assert(await focused(input));
  await page.setViewportSize({ width: 320, height: 300 });
  await action("Find").focus();
  await page.keyboard.press("End");
  assert(await focused(action("Close terminal")));
  assert(await action("Close").evaluate((node) => {
    const rect = node.getBoundingClientRect();
    return node.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
  }));
  await page.keyboard.press("Enter");
  const confirm = page.getByRole("dialog", { name: "Close terminal?", exact: true });
  const cancel = confirm.getByRole("button", { name: "Cancel", exact: true });
  await confirm.waitFor();
  assert(await focused(cancel));
  await page.keyboard.press("ArrowRight");
  assert(await focused(confirm.getByRole("button", { name: "Close terminal", exact: true })));
  await page.keyboard.press("ArrowLeft");
  assert(await focused(cancel));
  await page.keyboard.press("Escape");
  assert(await focused(opener));
});

test("selected tab closes by identity and keeps keyboard focus and touch targets", async (t) => {
  const workspace = { ...userWorkspace, panes: [
    { ...userWorkspace.panes[0], session_name: "Release editor" },
    { ...userWorkspace.panes[1], session_name: "Unit tests", status: { exited: { code: 9 } } },
  ] };
  const closed = [];
  const { page, state } = await start(t, workspace, async (page, state) => {
    await page.route("**/api/v2/actions/terminal.close", async (route) => {
      const target = route.request().postDataJSON().request.pane_id;
      closed.push(target);
      state.workspace = { ...state.workspace, panes: state.workspace.panes.filter(({ id }) => id !== target) };
      await route.fulfill({ json: { cursor: fixture.cursor, result: { type: "rpc", value: "Ok" } } });
    });
  });
  const tabs = page.getByRole("navigation", { name: "Terminals" });
  const agent = tabs.getByRole("button", { name: "Release editor", exact: true });
  const runner = tabs.getByRole("button", { name: "Exited 9 · Unit tests", exact: true });
  const closeAgent = tabs.getByRole("button", { name: "Close Release editor terminal", exact: true });
  const closeRunner = tabs.getByRole("button", { name: "Close Exited 9 · Unit tests terminal", exact: true });
  const confirm = page.getByRole("dialog", { name: "Close terminal?" });
  const expectFocus = async (control) => page.waitForFunction((node) => node === document.activeElement, await control.elementHandle());
  await page.setViewportSize({ width: 1440, height: 900 });
  await closeAgent.waitFor();
  assert.equal(await closeRunner.count(), 0);
  await closeAgent.press("Enter");
  await confirm.locator("#close-pane-target").getByText("Release editor", { exact: true }).waitFor();
  await page.keyboard.press("Escape");
  await expectFocus(closeAgent);
  assert.deepEqual(closed, []);
  state.settings.document.layout.split_view = true;
  state.settings.revision++;
  await page.evaluate(() => refreshWorkspaceSurface(workspaceId, true));
  await closeAgent.waitFor({ state: "hidden" });
  await expectFocus(agent);
  await page.getByRole("button", { name: "Focus terminal", exact: true }).click();
  await page.setViewportSize({ width: 320, height: 720 });
  assert(await agent.locator(".terminal-tab-name").evaluate((name) => name.scrollWidth <= name.clientWidth));
  const add = page.getByRole("button", { name: "Add agent", exact: true });
  const addAgent = await add.boundingBox();
  const pill = await add.getByText("Add agent", { exact: true }).boundingBox();
  assert(addAgent.width >= 44 && addAgent.height >= 44 && pill.height === 29);
  const toolbar = await page.locator("#terminal-actions").boundingBox();
  assert(Math.abs(addAgent.y - toolbar.y) <= 1);

  await runner.click();
  await closeRunner.waitFor();
  for (const control of [runner, closeRunner]) {
    const rect = await control.boundingBox();
    assert(rect.width >= 44 && rect.height >= 44);
  }
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await closeRunner.press("Enter");
  await confirm.getByText("This terminal has already exited.", { exact: true }).waitFor();
  await confirm.locator("#close-pane-target").getByText("Exited 9 · Unit tests", { exact: true }).waitFor();
  await confirm.getByRole("button", { name: "Close terminal", exact: true }).click();
  await runner.waitFor({ state: "detached" });
  assert.deepEqual(closed, [secondPane]);
  assert.equal(await agent.getAttribute("aria-current"), "true");
  await expectFocus(agent);

  await closeAgent.press("Enter");
  state.workspace = { ...state.workspace, panes: [] };
  await page.evaluate(() => refreshWorkspace(true));
  await confirm.getByRole("button", { name: "Close terminal", exact: true }).click();
  await confirm.getByText("This terminal is no longer available.").waitFor();
  assert.deepEqual(closed, [secondPane]);
  await page.keyboard.press("Escape");
  await confirm.waitFor({ state: "hidden" });
  await expectFocus(page.getByRole("button", { name: "Launch and workspace actions" }));
});


test("terminal close names its target, wraps errors, and rejects a disappeared terminal from the menu", async (t) => {
  const name = "Review".repeat(16);
  const [agent, runner] = userWorkspace.panes;
  const workspace = { ...userWorkspace, panes: [{ ...agent, session_name: name }, runner] };
  const error = "Unavailable".repeat(24);
  let attempts = 0;
  const { page, state } = await start(t, workspace, async (page) => {
    await page.route("**/api/v2/actions/terminal.close", (route) => {
      attempts++;
      return route.fulfill({ status: 500, json: { error: { code: "io_error", message: error } } });
    });
  });
  const tools = page.getByRole("button", { name: "Terminal actions", exact: true });
  const dialog = page.getByRole("dialog", { name: "Close terminal?", exact: true });
  const close = dialog.getByRole("button", { name: "Close terminal", exact: true });
  const open = async () => {
    await tools.press("Enter");
    await page.getByRole("dialog", { name: "Terminal actions", exact: true })
      .getByRole("button", { name: "Close terminal", exact: true }).press("Enter");
  };
  await open();
  await dialog.locator("#close-pane-target").getByText(name, { exact: true }).waitFor();
  assert(await dialog.evaluate((node) => node.scrollWidth <= node.clientWidth));
  await close.press("Enter");
  await dialog.getByText(error, { exact: true }).waitFor();
  await page.waitForFunction((node) => node === document.activeElement, await close.elementHandle());
  assert(await dialog.evaluate((node) => node.scrollWidth <= node.clientWidth));
  await page.keyboard.press("Escape");
  await page.getByTestId("terminal-" + runner.id).press("Enter");
  await open();
  await dialog.locator("#close-pane-target").getByText("Runner", { exact: true }).waitFor();
  state.workspace = { ...workspace, panes: [workspace.panes[0]] };
  await page.evaluate(() => refreshWorkspace(true));
  await close.press("Enter");
  await dialog.getByText("This terminal is no longer available.", { exact: true }).waitFor();
  assert.equal(attempts, 1);
});

test("Split restores focus by pane identity when Agent names change or a pane closes", async (t) => {
  const workspace = { ...userWorkspace, panes: [userWorkspace.panes[1], ...[fixture.pane, spawnedPane, replacementPane].map((id) => ({
    ...userWorkspace.panes[0], id,
  }))] };
  const { page, state } = await start(t, workspace);
  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  const focus = (id) => page.locator(`#split-terminals [data-pane="${id}"] button`);
  await focus(spawnedPane).focus();
  state.workspace = { ...workspace, panes: workspace.panes.filter(({ id }) => id !== fixture.pane) };
  await page.evaluate(async () => { await refreshWorkspace(true); renderSplitLayout(); });
  assert.equal(await focus(spawnedPane).getAttribute("aria-label"), "Focus Agent 1 terminal");
  await page.keyboard.press("Enter");
  assert.equal(await page.locator("#pane-id").textContent(), spawnedPane);

  await focus(replacementPane).focus();
  state.workspace = { ...state.workspace, panes: state.workspace.panes.filter(({ id }) => id !== replacementPane) };
  await page.evaluate(async () => { await refreshWorkspace(true); renderSplitLayout(); });
  assert(await page.getByRole("button", { name: "Focus terminal", exact: true }).evaluate((node) => node === document.activeElement));
});

for (const action of ["workspace.list", "workspace.state"]) {
  test(`a recovered ${action} clears its connection notice and leaves operation errors`, async (t) => {
    const { page, state } = await start(t);
    await page.getByRole("heading", { name: userWorkspace.name }).waitFor();
    await page.route(`**/api/v2/actions/${action}`, (route) => route.abort(), { times: 1 });
    await page.evaluate(() => refreshWorkspace(true));
    const warning = page.getByText("Cannot reach the daemon. Check that it is running, then refresh.", { exact: true });
    await warning.waitFor();
    await page.evaluate(() => announce("Project action failed.", true));
    assert.equal(await warning.count(), 1);
    state.workspace = { ...userWorkspace, name: "Recovered workspace" };
    await page.evaluate(() => refreshWorkspace(true));
    await page.getByRole("heading", { name: "Recovered workspace" }).waitFor();
    assert.equal(await warning.count(), 0);
    await page.getByTestId("workbench-status").getByText("Project action failed.").waitFor();
  });
}
