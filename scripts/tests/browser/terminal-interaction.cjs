const assert = require("node:assert/strict");
const { test } = require("node:test");
const { captureScreenshot, screenshotPath } = require("../docs-screenshot.cjs");
const { afterBrowserReply, fixture, mutates, poll, replacementPane, row, secondPane, start, userWorkspace, uuid } = require("./fixture.cjs");
const { selectTerminalRange } = require("./interactions.cjs");

test("the terminal fills the desktop work area and fits the PTY it controls", async (t) => {
  const { page, calls } = await start(t);
  await page.setViewportSize({ width: 2400, height: 1000 });
  const viewport = page.locator("#terminal-viewport");
  await viewport.getByText("Initial text", { exact: false }).waitFor();
  const rail = await page.locator(".rail").boundingBox();
  const surface = await page.locator("#terminal-area").boundingBox();
  const box = await viewport.boundingBox();
  assert.equal(surface.x, rail.x + rail.width, "the terminal meets the workspace rail");
  assert.equal(surface.y, rail.y, "the terminal and rail begin on the same row");
  assert.equal(surface.x + surface.width, 2400, "the terminal reaches the right edge of the window");
  assert.equal(surface.y + surface.height, 1000, "the terminal reaches the bottom of the window");
  assert(box.x + box.width > 2350, "the terminal reaches the right edge of the work area");
  assert(box.y + box.height > 925, "the terminal reaches the bottom of the work area");

  await page.getByRole("button", { name: "Take control of size" }).click();
  const sizes = () => calls.filter(({ request }) => request.action === "terminal.resize").map(({ request }) => request);
  await poll(() => sizes().length === 1);
  await page.waitForFunction(() => document.activeElement?.id === "terminal-capture");
  const initial = sizes()[0];
  await page.setViewportSize({ width: 1440, height: 820 });
  await poll(() => sizes().length === 2);
  assert(sizes()[1].cols < initial.cols);
  assert(sizes()[1].rows < initial.rows);
});

test("Split keeps the active terminal in its role slot at intermediate widths", async (t) => {
  const { page, calls } = await start(t);
  await page.setViewportSize({ width: 900, height: 760 });
  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  const capture = page.locator("#terminal-capture");
  const runner = page.getByRole("region", { name: "Runner terminal", exact: true });
  const empty = page.getByRole("region", { name: "Service terminal", exact: true });
  const primary = page.locator("#terminal-area");
  const before = await runner.boundingBox();
  assert(before.x > (await primary.boundingBox()).x);
  assert(before.y + before.height <= 760);
  assert((await empty.boundingBox()).y < before.y);
  const input = await capture.elementHandle();
  await runner.getByRole("button", { name: "Focus Runner terminal" }).press("Enter");
  await page.waitForFunction(() => document.getElementById("terminal-layout").dataset.activeRole === "runner");
  const after = await primary.boundingBox();
  assert(Math.abs(after.x - before.x) <= 1 && Math.abs(after.y - before.y) <= 1);
  assert(await input.evaluate((node) => node.isConnected && document.activeElement === node));
  assert(!calls.some(({ request }) => request.action === "terminal.resize"));

  await page.setViewportSize({ width: 320, height: 760 });
  const agent = page.getByRole("region", { name: "Agent terminal", exact: true });
  assert((await agent.boundingBox()).y < (await empty.boundingBox()).y);
  assert((await empty.boundingBox()).y < (await primary.boundingBox()).y);
  assert(await input.evaluate((node) => document.activeElement === node));
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await page.getByRole("button", { name: "Focus terminal", exact: true }).click();
  assert.equal(await page.locator("#terminal-layout").getAttribute("data-active-role"), null);
});

for (const rightRow of [150, 620, 850]) {
  test(`the service and runner use the saved vertical split ${rightRow} without overlap`, async (t) => {
    const [agent, runner] = userWorkspace.panes;
    const service = { ...runner, id: "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb", role: "service" };
    const workspace = { ...userWorkspace, panes: [agent, runner, service] };
    const { page } = await start(t, workspace, (_page, state) => {
      state.settings.document.layout = { split_view: true, splits: { right_row: rightRow } };
    });
    await page.setViewportSize({ width: 1440, height: 610 });
    const companion = page.getByRole("complementary", { name: "Other terminals" });
    await companion.getByRole("button", { name: "Focus Service terminal" }).waitFor();
    const geometry = await companion.locator(".split-pane").evaluateAll(([upper, lower]) => {
      const service = upper.getBoundingClientRect();
      const runner = lower.getBoundingClientRect();
      return {
        order: [upper, lower].map((pane) => pane.getAttribute("aria-label")),
        fraction: service.height / (service.height + runner.height),
        gap: runner.top - service.bottom,
      };
    });
    assert.deepEqual(geometry.order, ["Service terminal", "Runner terminal"]);
    assert(Math.abs(geometry.fraction - rightRow / 1000) < 0.01);
    assert.equal(geometry.gap, 8);
    assert.equal(await page.locator(".terminal-header").evaluate((node) => node.offsetHeight), 36);
    await page.emulateMedia({ forcedColors: "active" });
    const find = page.getByRole("button", { name: "Find", exact: true });
    assert.equal(await find.evaluate((node) => getComputedStyle(node, "::before").forcedColorAdjust), "none");
  });
}

test("ANSI backgrounds paint to the boundary of neighboring terminal rows", async (t) => {
  const { page } = await start(t);
  const runs = page.getByText("Claude-style background", { exact: true });
  await runs.last().waitFor();
  const bounds = await runs.evaluateAll((nodes) => nodes.map((node) => {
    const { top, bottom } = node.getBoundingClientRect();
    const row = node.parentElement.getBoundingClientRect();
    return { top, bottom, rowTop: row.top, rowBottom: row.bottom, color: getComputedStyle(node).backgroundColor };
  }));
  assert.equal(bounds.length, 2);
  for (const run of bounds) {
    assert.equal(run.color, "rgb(39, 51, 68)");
    assert.equal(run.top, run.rowTop);
    assert.equal(run.bottom, run.rowBottom);
  }
  assert.equal(bounds[0].bottom, bounds[1].top);
});

test("Terminal keeps theme-default ink readable over ANSI backgrounds", async (t) => {
  const { page } = await start(t, userWorkspace, (_, state) => {
    const colored = (text, fg, bg, flags = "") => {
      const line = row(text, 0, 12);
      for (const cell of line.cells) Object.assign(cell, { fg, bg, flags });
      return line;
    };
    const linked = colored("Linked line Explicit ink", "Default", { Rgb: [39, 51, 68] });
    linked.links = [{ start: 0, end: 11, url: "https://example.test/guide" }];
    for (const cell of linked.cells.slice(12)) cell.fg = { Rgb: [41, 52, 69] };
    state.copyRows = [
      colored("RGB background", "Default", { Rgb: [39, 51, 68] }),
      colored("Indexed background", "Default", { Indexed: 0 }),
      colored("Inverse background", { Indexed: 231 }, "Default", "INVERSE"),
      linked,
    ].map((line, index) => ({ ...line, row_index: index, abs_row: 12 + index }));
  });
  const screen = page.locator("#screen");
  const rgb = screen.locator('[data-row="12"] .terminal-cells').last();
  const indexed = screen.getByText("Indexed background", { exact: true });
  const inverse = screen.getByText("Inverse background", { exact: true });
  const link = screen.getByRole("link", { name: "Linked line", exact: true });
  const explicit = screen.getByText("Explicit ink", { exact: true });
  const colors = (run) => run.evaluate((node) => {
    const style = getComputedStyle(node);
    return [style.color, style.backgroundColor];
  });
  await page.emulateMedia({ colorScheme: "dark" });
  await rgb.waitFor();
  assert.deepEqual(await colors(rgb), ["rgb(237, 242, 248)", "rgb(39, 51, 68)"]);
  assert.deepEqual(await colors(indexed), ["rgb(237, 242, 248)", "rgb(33, 38, 45)"]);
  assert.deepEqual(await colors(inverse), ["rgb(11, 16, 21)", "rgb(255, 255, 255)"]);
  assert.deepEqual(await colors(link), ["rgb(59, 255, 158)", "rgb(39, 51, 68)"]);
  await page.getByRole("button", { name: "Switch to light theme", exact: true }).click();
  assert.deepEqual(await colors(rgb), ["rgb(255, 255, 255)", "rgb(39, 51, 68)"]);
  assert.deepEqual(await colors(indexed), ["rgb(255, 255, 255)", "rgb(7, 54, 66)"]);
  assert.deepEqual(await colors(inverse), ["rgb(0, 0, 0)", "rgb(255, 255, 255)"]);
  assert.deepEqual(await colors(link), ["rgb(255, 255, 255)", "rgb(39, 51, 68)"]);
  assert.deepEqual(await colors(explicit), ["rgb(41, 52, 69)", "rgb(39, 51, 68)"]);

  await page.route("**/api/v2/actions/terminal.search", async (route) => {
    const response = await route.fetch();
    const body = await response.json();
    body.result.value.SearchMatches.matches = [{ abs_row: 13, start_col: 0, end_col: 18 }];
    await route.fulfill({ response, json: body });
  });
  await page.getByRole("button", { name: "Find", exact: true }).click();
  const query = page.getByLabel("Find terminal text");
  await query.fill("Indexed background");
  await query.press("Enter");
  const match = screen.locator(".terminal-match-active");
  await match.waitFor();
  assert.deepEqual(await colors(match), ["rgb(255, 255, 255)", "rgb(7, 54, 66)"]);
  assert.deepEqual(await match.evaluate((node) => {
    const { backgroundImage, boxShadow, color } = getComputedStyle(node);
    return [backgroundImage, boxShadow.startsWith(color)];
  }), ["none", true], "Find marks ANSI backgrounds without tinting beneath the terminal ink");
});

for (const rejectEveryAttempt of [false, true]) {
  test(`an owned resize retries unchanged dimensions with a bounded allowance (${rejectEveryAttempt ? "failure" : "recovery"})`, async (t) => {
    const { page, calls } = await start(t);
    let attempts = 0;
    await page.route("**/api/v2/actions/terminal.resize", async (route) => {
      const response = await route.fetch();
      if (++attempts === 1 || rejectEveryAttempt) {
        await route.fulfill({ status: 400, json: { error: { code: "io_error", message: "Resize failed." } } });
      } else {
        await route.fulfill({ response });
      }
    });
    await page.getByRole("button", { name: "Take control of size" }).click();
    const resizes = () => calls.filter(({ request }) => request.action === "terminal.resize").map(({ request }) => request);
    await poll(() => resizes().length === 2);
    assert.deepEqual(resizes()[0], resizes()[1]);
    // Another observer notification for the same geometry cannot restart the retry budget.
    await page.evaluate(() => scheduleResize());
    await page.waitForTimeout(400);
    assert.equal(resizes().length, 2);
  });
}

test("losing resize ownership suppresses the pending failure and retry", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const { page, calls, state } = await start(t);
  await page.route("**/api/v2/actions/terminal.resize", async (route) => {
    await route.fetch();
    await held;
    await route.fulfill({ status: 400, json: { error: { code: "io_error", message: "Old resize failed." } } });
  });
  await page.getByRole("button", { name: "Take control of size" }).click();
  const resizes = () => calls.filter(({ request }) => request.action === "terminal.resize");
  await poll(() => resizes().length === 1);
  state.owner = "77777777-7777-4777-8777-777777777777";
  await page.getByText(/Size controlled by another session/).waitFor();
  const failed = page.waitForResponse((response) => response.url().endsWith("/terminal.resize"));
  release();
  await afterBrowserReply(page, await failed);
  assert.equal(await page.locator("#status").textContent(), "");
  await page.evaluate(() => scheduleResize());
  await page.waitForTimeout(400);
  assert.equal(resizes().length, 1);
});

test("owned resize flights are independent across panes and ordered on return", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const { page, calls } = await start(t);
  const resizes = () => calls.filter(({ request }) => request.action === "terminal.resize").map(({ request }) => request);
  await page.setViewportSize({ width: 1700, height: 950 });
  await page.route("**/api/v2/actions/terminal.resize", async (route) => {
    const first = resizes().length === 0;
    const response = await route.fetch();
    if (first) await held;
    await route.fulfill({ response });
  });
  await page.getByTestId("terminal-output").getByText("Initial text").waitFor();
  await page.getByRole("button", { name: "Take control of size" }).click();
  await poll(() => resizes().length === 1);
  await page.getByRole("button", { name: "Runner", exact: true }).click();
  await poll(() => resizes().some(({ pane_id }) => pane_id === secondPane));
  await page.setViewportSize({ width: 1440, height: 820 });
  await page.getByRole("button", { name: "Agent", exact: true }).click();
  await page.getByTestId("terminal-output").getByText("Initial text").waitFor();
  await page.evaluate(() => resizeOwnedTerminal());
  assert.equal(resizes().filter(({ pane_id }) => pane_id === fixture.pane).length, 1);
  release();
  await poll(() => resizes().filter(({ pane_id }) => pane_id === fixture.pane).length === 2);
  const [older, newer] = resizes().filter(({ pane_id }) => pane_id === fixture.pane);
  assert(newer.cols < older.cols && newer.rows < older.rows);
});

for (const heldAction of ["terminal.updates", "terminal.snapshot"]) {
  test(`a held ${heldAction} reply cannot delay reads for a newly selected pane`, async (t) => {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    let firstHeld = false;
    const { page, calls } = await start(t, userWorkspace, async (page, state) => {
      state.snapshotFallback = heldAction === "terminal.snapshot";
      await page.route(`**/api/v2/actions/${heldAction}`, async (route) => {
        const request = route.request().postDataJSON().request;
        assert.equal(request.pane_id, fixture.pane);
        const response = await route.fetch();
        firstHeld = true;
        await held;
        await route.fulfill({ response });
      }, { times: 1 });
    });
    await poll(() => firstHeld);
    await page.getByRole("button", { name: "Runner", exact: true }).click();
    await page.getByTestId("terminal-output").getByText("Initial text").waitFor();
    assert(calls.some(({ request }) => request.action === "terminal.updates" && request.pane_id === secondPane));
    const previousReply = page.waitForResponse((response) => response.url().endsWith(`/${heldAction}`) &&
      response.request().postDataJSON()?.request.pane_id === fixture.pane);
    release();
    await afterBrowserReply(page, await previousReply);
    assert.equal(await page.getByTestId("terminal-output").getByText("Fallback snapshot").count(), 0);
    assert.equal(await page.locator("#pane-id").textContent(), secondPane);
  });
}

test("input availability follows exited, live and unselected panes immediately", async (t) => {
  const workspace = { ...userWorkspace, panes: [userWorkspace.panes[0], {
    ...userWorkspace.panes[1], status: { exited: { code: 0 } },
  }] };
  const { page, calls, state } = await start(t, workspace);
  const live = page.getByRole("button", { name: "Agent", exact: true });
  const exited = page.getByRole("button", { name: "Exited 0 · Runner", exact: true });
  const capture = page.getByRole("textbox", { name: "Interactive terminal" });
  await exited.click();
  assert.equal(await capture.getAttribute("readonly"), "");
  await live.click();
  assert.equal(await capture.getAttribute("readonly"), null);
  await capture.press("a");
  await exited.click();
  assert.equal(await capture.getAttribute("readonly"), "");
  await capture.press("b");
  const writes = () => calls.filter(({ request }) => request.action === "terminal.input").map(({ request }) => request);
  await poll(() => writes().length >= 1);
  assert.deepEqual(writes().map(({ pane_id, text }) => [pane_id, text]), [[fixture.pane, "a"]]);
  state.workspace = userWorkspace;
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await capture.getAttribute("readonly"), null);
  assert.equal(await page.locator("#pane-id").textContent(), secondPane);
  state.workspace = { ...workspace, panes: [] };
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await page.locator("#terminal-capture").getAttribute("readonly"), "");
});

function terminalClipboardEvent(surface) {
  return surface.evaluate((node) => {
    const clipboardData = new DataTransfer();
    clipboardData.setData("text/plain", "Untouched");
    const event = new ClipboardEvent("copy", { bubbles: true, cancelable: true, clipboardData });
    node.dispatchEvent(event);
    return { prevented: event.defaultPrevented, text: clipboardData.getData("text/plain") };
  });
}

test("terminal Copy normalizes soft wraps through DOM, keyboard, and menu", async (t) => {
  const { page } = await start(t, userWorkspace, (_, state) => {
    state.copyRows = [
      { ...row("path/   ", 0, 12), wraps: true, wrap_column: 5 },
      row("file ", 1, 13), row("next", 2, 14), row("unused", 3, 15),
    ];
  });
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
  const output = page.getByTestId("terminal-output");
  await output.getByText("next", { exact: true }).waitFor();
  const expected = "path/file \nnext";
  await selectTerminalRange(page, "#screen", [0, 0], [2, 4]);
  assert.deepEqual(await terminalClipboardEvent(output), { prevented: true, text: expected });

  await page.getByRole("textbox", { name: "Interactive terminal" }).focus();
  await selectTerminalRange(page, "#screen", [0, 0], [2, 4]);
  await page.keyboard.press("Control+c");
  await page.getByTestId("workbench-status").getByText("Terminal selection copied.").waitFor();
  assert.equal(await page.evaluate(() => navigator.clipboard.readText()), expected);

  await page.evaluate(() => navigator.clipboard.writeText("Untouched"));
  await selectTerminalRange(page, "#screen", [0, 0], [2, 4]);
  await page.getByRole("button", { name: "Terminal actions" }).click();
  await page.getByRole("button", { name: "Copy selection" }).click();
  await page.waitForFunction(async (text) => await navigator.clipboard.readText() === text, expected);
});

test("terminal Copy honors UTF-16 cell offsets, legacy padding, and independent Split selections", async (t) => {
  const wide = "👩‍💻";
  const first = row("x     ", 0, 12);
  first.wraps = true;
  first.wrap_column = 4;
  first.cells[1] = { ...first.cells[1], text: wide, width: 2 };
  first.cells[2] = { ...first.cells[2], text: "", width: 0 };
  const next = row("file  ", 1, 13);
  next.wraps = true;
  const third = row("Z ", 2, 14);
  const { page } = await start(t, userWorkspace, (_, state) => {
    state.copyRows = [first, next, third, row("tail", 3, 15)];
  });
  const output = page.getByTestId("terminal-output");
  await output.getByText("tail", { exact: true }).waitFor();
  await selectTerminalRange(page, "#screen", [0, 1], [3, 2], true);
  assert.deepEqual(await terminalClipboardEvent(output), { prevented: true, text: wide + " file  Z \nta" });
  await selectTerminalRange(page, "#screen", [0, 3], [0, 1 + wide.length]);
  assert.deepEqual(await terminalClipboardEvent(output), { prevented: true, text: wide.slice(2) });
  await selectTerminalRange(page, "#screen", [0, 2 + wide.length], [0, 4 + wide.length]);
  assert.deepEqual(await terminalClipboardEvent(output), { prevented: true, text: "" });

  await page.evaluate(() => getSelection().removeAllRanges());
  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  const passive = page.getByRole("region", { name: "Runner terminal" }).locator("pre");
  await passive.getByText("tail", { exact: true }).waitFor();
  await selectTerminalRange(page, "#split-terminals pre", [0, 1], [3, 2]);
  assert.deepEqual(await terminalClipboardEvent(passive), { prevented: true, text: wide + " file  Z \nta" });
  await passive.evaluate((node) => {
    const first = document.querySelector("#screen .terminal-cells").firstChild;
    const last = node.querySelector(".terminal-cells").firstChild;
    getSelection().setBaseAndExtent(first, 0, last, last.length);
  });
  assert.deepEqual(await terminalClipboardEvent(passive), { prevented: false, text: "Untouched" });

  await page.getByRole("button", { name: "Find", exact: true }).click();
  const query = page.getByLabel("Find terminal text");
  await query.fill("query text");
  await query.selectText();
  await selectTerminalRange(page, "#screen", [1, 0], [1, 4]);
  assert.deepEqual(await terminalClipboardEvent(query), { prevented: false, text: "Untouched" });
});

test("terminal cursor keys honor application mode in snapshots and deltas", async (t) => {
  const { page, calls, state } = await start(t, userWorkspace, (_, state) => { state.applicationCursor = true; });
  const output = page.getByTestId("terminal-output");
  await output.getByText("Initial text").waitFor();
  const capture = page.getByRole("textbox", { name: "Interactive terminal" });
  const bytes = () => calls.filter(({ request }) => request.action === "terminal.send_bytes")
    .map(({ request }) => Buffer.from(request.data).toString()).join("");
  for (const key of ["ArrowUp", "ArrowDown", "ArrowRight", "ArrowLeft", "Home", "End",
    "Shift+ArrowUp", "Control+Home", "Alt+End"]) await capture.press(key);
  const application = "\x1bOA\x1bOB\x1bOC\x1bOD\x1bOH\x1bOF\x1b[1;2A\x1b[1;5H\x1b[1;3F";
  await poll(() => bytes().length >= application.length);
  assert.equal(bytes(), application);
  state.applicationCursor = false;
  state.sendDelta = true;
  await output.getByText("Delta arrived").waitFor();
  for (const key of ["ArrowUp", "Home", "End"]) await capture.press(key);
  const normal = "\x1b[A\x1b[H\x1b[F";
  await poll(() => bytes().length >= application.length + normal.length);
  assert.equal(bytes(), application + normal);
});

test("the close shortcut confirms the selected terminal without forwarding Ctrl+X", async (t) => {
  const { page, calls } = await start(t, userWorkspace);
  const capture = page.getByRole("textbox", { name: "Interactive terminal" });
  await page.getByTestId("terminal-output").getByText("Initial text").waitFor();
  const writes = () => calls.filter(({ request }) => request.action === "terminal.send_bytes")
    .map(({ request }) => request.data);
  await capture.press("Control+x");
  await poll(() => writes().length > 0);
  assert.deepEqual(writes(), [[24]]);

  const dialog = page.getByRole("dialog", { name: "Close terminal?" });
  await capture.press("Control+Shift+X");
  await dialog.waitFor();
  const cancel = dialog.getByRole("button", { name: "Cancel", exact: true });
  await cancel.focus();
  await page.keyboard.down("Control");
  await page.keyboard.down("Shift");
  await page.keyboard.down("X");
  await page.keyboard.down("X");
  await page.keyboard.up("X");
  await page.keyboard.up("Shift");
  await page.keyboard.up("Control");
  assert(await cancel.evaluate((node) => node === document.activeElement));
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  await page.waitForFunction(() => document.activeElement === document.getElementById("terminal-capture"));
  await capture.press("Control+x");
  await poll(() => writes().flat().length >= 2);
  assert.deepEqual(writes().flat(), [24, 24]);
  assert(!calls.some(({ request }) => request.action === "terminal.close"));
});

test("terminal tabs leave modified arrow navigation to the browser", async (t) => {
  const { page } = await start(t);
  const agent = page.getByTestId("terminal-" + fixture.pane);
  const runner = page.getByTestId("terminal-" + secondPane);
  await agent.waitFor();
  await agent.focus();
  const focusIsOn = (tab) => tab.evaluate((node) => node === document.activeElement);
  const dispatch = (tab, properties) => tab.evaluate((node, properties) => node.dispatchEvent(
    new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...properties }),
  ), properties);
  assert(await dispatch(agent, { key: "ArrowLeft", altKey: true }));
  assert(await dispatch(agent, { key: "ArrowRight", isComposing: true }));
  assert.equal(await agent.getAttribute("aria-current"), "true");
  assert(await focusIsOn(agent));
  await page.keyboard.press("ArrowRight");
  assert.equal(await runner.getAttribute("aria-current"), "true");
  assert(await focusIsOn(runner));
  assert(await dispatch(runner, { key: "ArrowRight", ctrlKey: true }));
  assert.equal(await runner.getAttribute("aria-current"), "true");
  assert(await focusIsOn(runner));
});

test("Find remembers Match case per workspace across workspace changes and reload", async (t) => {
  const workspaceId = "77777777-7777-4777-8777-777777777777";
  const paneId = "abcdef00-0000-4000-8000-000000000001";
  const other = { ...userWorkspace, id: workspaceId, name: "Other workspace", root_dir: "/fixture/other",
    panes: [{ ...userWorkspace.panes[0], id: paneId, workspace_id: workspaceId, cwd: "/fixture/other" }] };
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.workspaces = [userWorkspace, other];
  });
  await page.setViewportSize({ width: 1200, height: 720 });
  const button = page.getByRole("button", { name: "Find", exact: true });
  const query = page.getByRole("searchbox", { name: "Find terminal text" });
  const matchCase = page.getByRole("checkbox", { name: "Match case", exact: true });
  const open = async () => {
    if (await button.getAttribute("aria-expanded") !== "true") await button.press("Enter");
    await query.waitFor();
  };
  const switchTo = async (target) => {
    await page.getByRole("navigation", { name: "Workspaces", exact: true })
      .getByRole("button", { name: target.name, exact: true }).press("Enter");
    await page.getByRole("heading", { name: target.name, exact: true }).waitFor();
    await page.getByTestId("terminal-" + target.panes[0].id).waitFor();
    await open();
  };

  await page.getByTestId("terminal-" + fixture.pane).waitFor();
  await open();
  assert(!await matchCase.isChecked());
  await query.press("F4");
  assert(await matchCase.isChecked());
  await switchTo(other);
  assert(!await matchCase.isChecked());
  await query.fill("Initial");
  await query.press("Enter");
  await poll(() => calls.some(({ request }) => request.action === "terminal.search" && request.pane_id === paneId));
  assert.equal(calls.find(({ request }) => request.action === "terminal.search" && request.pane_id === paneId).request.case_sensitive, false);
  await switchTo(userWorkspace);
  assert(await matchCase.isChecked());
  await page.reload();
  await page.getByTestId("terminal-" + fixture.pane).waitFor();
  await open();
  assert(await matchCase.isChecked());
});

test("Agent Board does not route the close shortcut to its hidden terminal", async (t) => {
  const { page, calls } = await start(t);
  await page.getByTestId("terminal-output").getByText("Initial text", { exact: true }).waitFor();
  await page.getByRole("button", { name: "Agent Board", exact: true }).press("Enter");
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const title = board.getByRole("heading", { name: "Agent Board", exact: true });
  await title.waitFor();
  const confirmation = page.getByRole("dialog", { name: "Close terminal?", exact: true });
  await title.focus();
  await page.keyboard.press("Control+Shift+X");
  assert(!await confirmation.isVisible());
  assert(await title.evaluate((node) => node === document.activeElement));
  assert(!calls.some(({ request }) => ["terminal.close", "terminal.send_bytes"].includes(request.action)));
  await page.getByRole("navigation", { name: "Workspace views" })
    .getByRole("button", { name: "Terminals", exact: true }).press("Enter");
  await page.getByRole("textbox", { name: "Interactive terminal" }).press("Control+Shift+X");
  await confirmation.waitFor();
});

test("an exited terminal keeps keyboard Find, Copy, and history review without PTY writes", async (t) => {
  const workspace = structuredClone(userWorkspace);
  workspace.panes[1].status = { exited: { code: 0 } };
  const { page, calls } = await start(t, workspace);
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
  await page.getByTestId("terminal-" + secondPane).click();
  const output = page.getByTestId("terminal-output");
  await output.getByText("Initial text").waitFor();
  const capture = page.getByRole("textbox", { name: "Interactive terminal" });
  assert(await capture.evaluate((node) => node.readOnly));
  const find = page.getByLabel("Find terminal text");
  for (const key of ["Control+f", "Meta+f"]) {
    await capture.press(key);
    assert(await find.isVisible());
    await find.press("Escape");
    assert(!await find.isVisible());
  }

  await capture.focus();
  await output.getByText("Rendered live row", { exact: true }).evaluate((node) => {
    const range = document.createRange();
    range.selectNodeContents(node);
    getSelection().removeAllRanges();
    getSelection().addRange(range);
  });
  await page.keyboard.press("Control+c");
  await page.getByTestId("workbench-status").getByText("Terminal selection copied.").waitFor();
  assert.equal(await page.evaluate(() => navigator.clipboard.readText()), "Rendered live row");
  await page.evaluate(() => getSelection().removeAllRanges());

  await capture.press("Shift+PageUp");
  await output.getByText("Earlier row", { exact: true }).waitFor();
  const history = calls.find(({ request }) => request.action === "terminal.scrollback");
  assert.equal(history.request.pane_id, secondPane);
  await capture.press("Shift+PageDown");
  await output.getByText("Initial text").waitFor();
  await capture.press("Shift+PageUp");
  await output.getByText("Earlier row", { exact: true }).waitFor();
  await capture.press("Shift+End");
  await output.getByText("Initial text").waitFor();
  await capture.press("x");
  await capture.press("Enter");
  await capture.press("ArrowUp");
  await capture.press("Control+c");
  await capture.evaluate((node) => {
    const data = new DataTransfer();
    data.setData("text/plain", "attempted paste");
    node.dispatchEvent(new ClipboardEvent("paste", { bubbles: true, clipboardData: data, cancelable: true }));
  });
  await page.waitForTimeout(75);
  assert(!calls.some(({ request }) => ["terminal.input", "terminal.send_bytes", "terminal.paste"].includes(request.action)));
});

test("typing in the live terminal invalidates pending scrollback", async (t) => {
  const { page, calls } = await start(t);
  const output = page.getByTestId("terminal-output");
  await output.getByText("Initial text", { exact: true }).waitFor();
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let awaiting = false;
  await page.route("**/api/v2/actions/terminal.scrollback", async (route) => {
    const response = await route.fetch();
    awaiting = true;
    await held;
    await route.fulfill({ response });
  }, { times: 1 });
  const input = page.getByRole("textbox", { name: "Interactive terminal" });
  await input.press("Shift+PageUp");
  await poll(() => awaiting);
  await input.press("a");
  await poll(() => calls.some(({ request }) => request.action === "terminal.input" && request.text === "a"));
  const scrolled = page.waitForResponse((response) => response.url().endsWith("/terminal.scrollback"));
  release();
  await afterBrowserReply(page, await scrolled);
  assert(await output.getByText("Initial text", { exact: true }).isVisible());
  assert.equal(await output.getByText("Earlier row", { exact: true }).count(), 0);
});

test("a passive browser applies daemon terminal updates and sends ordered PTY input", async (t) => {
  const { page, calls, state, errors } = await start(t);
  const screen = page.getByTestId("terminal-output");
  await screen.getByText("Initial text", { exact: false }).waitFor();
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  const input = page.getByRole("textbox", { name: "Interactive terminal" });
  await screen.click({ position: { x: 16, y: 8 }, modifiers: ["Shift"] });
  await input.press("ArrowUp");
  await input.press("Control+c");
  await input.evaluate((node) => {
    node.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true, data: "" }));
    node.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true, data: "漢字" }));
    const data = new DataTransfer();
    data.setData("text/plain", "pasted\ntext");
    node.dispatchEvent(new ClipboardEvent("paste", { bubbles: true, clipboardData: data, cancelable: true }));
  });
  await poll(() => calls.some(({ request }) => request.action === "terminal.paste"));
  const writes = calls.filter(({ request }) => ["terminal.send_bytes", "terminal.input", "terminal.paste"].includes(request.action));
  assert.equal(writes.filter(({ request }) => request.action === "terminal.send_bytes")
    .map(({ request }) => Buffer.from(request.data).toString()).join(""), "\x1b[A\x03");
  assert.deepEqual(writes.filter(({ request }) => request.action === "terminal.input").map(({ request }) => request.text), ["漢字"]);
  assert.equal(writes.at(-1).request.text, "pasted\ntext");
  await screen.click({ position: { x: 25, y: 18 } });
  await poll(() => /\x1b\[<0;\d+;\d+M\x1b\[<0;\d+;\d+m/.test(
    calls.filter(({ request }) => request.action === "terminal.send_bytes")
      .map(({ request }) => Buffer.from(request.data).toString()).join("")));
  state.sendDelta = true;
  await screen.getByText("Delta arrived", { exact: false }).waitFor();
  await screen.getByText("Initial text", { exact: false }).waitFor();
  state.replace = true;
  await screen.getByText("Recovered snapshot", { exact: false }).waitFor();

  await page.setViewportSize({ width: 1440, height: 900 });
  assert(!calls.some(({ request }) => request.action === "terminal.resize"));
  await page.getByRole("button", { name: "Take control of size" }).click();
  await poll(() => calls.some(({ request }) => request.action === "terminal.resize"));
  for (const { request, request_id, session_id } of calls) {
    assert.match(session_id, uuid);
    if (mutates.has(request.action)) assert.match(request_id, uuid);
    else assert.equal(request_id, null);
    assert.equal(session_id, calls[0].session_id);
  }
  assert(!new URL(page.url()).hash);
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  assert.deepEqual(errors, []);
});

test("a held write cannot delay another pane's input or interrupt", async (t) => {
  const { page, calls } = await start(t);
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.getByTestId("terminal-output").getByText("Initial text", { exact: false }).waitFor();
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  await page.route("**/api/v2/actions/terminal.input", async (route) => {
    const request = route.request().postDataJSON().request;
    const response = await route.fetch();
    if (request.pane_id === fixture.pane) await held;
    await route.fulfill({ response });
  });
  const writes = () => calls.filter(({ request }) =>
    ["terminal.input", "terminal.send_bytes"].includes(request.action)).map(({ request }) => request);
  const input = page.getByRole("textbox", { name: "Interactive terminal" });
  await input.press("a");
  await poll(() => writes().length === 1);
  await page.getByRole("button", { name: "Runner", exact: true }).click();
  await poll(() => calls.some(({ request }) => request.action === "terminal.updates" && request.pane_id === secondPane));
  await input.press("b");
  await page.getByRole("button", { name: "Terminal actions" }).click();
  await page.getByRole("button", { name: "Interrupt process" }).click();
  await poll(() => writes().length === 3);
  assert.deepEqual(writes().map(({ pane_id, text, data }) => [pane_id, text ?? data]),
    [[fixture.pane, "a"], [secondPane, "b"], [secondPane, [3]]]);
});

test("Send with Enter preserves rejected drafts and counts Unicode characters", async (t) => {
  const { page, calls } = await start(t);
  await page.getByRole("button", { name: "Terminal actions" }).click();
  const input = page.getByTestId("terminal-input");
  const writes = () => calls.filter(({ request }) => request.action === "terminal.input");
  for (const [draft, error] of [["x".repeat(4097), "4096 characters"], ["one\ntwo", "one line"]]) {
    await input.fill("");
    await page.keyboard.insertText(draft);
    await input.press("Enter");
    await page.locator("#terminal-input-status").filter({ hasText: error }).waitFor();
    assert.equal(await input.inputValue(), draft);
    assert.equal(writes().length, 0);
  }
  const exact = "😀".repeat(4096);
  await input.fill("");
  await page.keyboard.insertText(exact);
  await input.press("Enter");
  await input.waitFor({ state: "hidden" });
  assert.deepEqual(writes().map(({ request }) => [request.text, request.submit]), [[exact, true]]);
});

test("Send with Enter follows queued interactive terminal input", async (t) => {
  const { page, calls } = await start(t);
  await page.getByTestId("terminal-output").getByText("Initial text", { exact: false }).waitFor();
  let releaseFirst;
  const firstReply = new Promise((resolve) => { releaseFirst = resolve; });
  t.after(releaseFirst);
  await page.route("**/api/v2/actions/terminal.input", async (route) => {
    const response = await route.fetch();
    if (route.request().postDataJSON().request.text === "a") await firstReply;
    await route.fulfill({ response });
  });
  const input = page.getByRole("textbox", { name: "Interactive terminal" });
  const writes = () => calls.filter(({ request }) => request.action === "terminal.input").map(({ request }) => request);
  await input.press("a");
  await poll(() => writes().length === 1);
  await input.press("b");
  await page.getByRole("button", { name: "Terminal actions" }).click();
  const dialog = page.getByRole("dialog", { name: "Terminal actions" });
  await dialog.getByLabel("Terminal input").fill("modal");
  await dialog.getByRole("button", { name: "Send with Enter" }).click();
  releaseFirst();
  await poll(() => writes().length === 3);
  await dialog.waitFor({ state: "hidden" });
  assert.deepEqual(writes().map(({ text, submit }) => [text, submit]),
    [["a", false], ["b", false], ["modal", true]]);
});

test("Send with Enter keeps its draft when earlier terminal input is unconfirmed", async (t) => {
  const { page, calls } = await start(t);
  await page.getByTestId("terminal-output").getByText("Initial text", { exact: false }).waitFor();
  let releaseFirst;
  const firstReply = new Promise((resolve) => { releaseFirst = resolve; });
  t.after(releaseFirst);
  await page.route("**/api/v2/actions/terminal.input", async (route) => {
    const response = await route.fetch();
    if (route.request().postDataJSON().request.text === "a") {
      await firstReply;
      await route.abort("failed");
    } else await route.fulfill({ response });
  });
  const input = page.getByRole("textbox", { name: "Interactive terminal" });
  const writes = () => calls.filter(({ request }) => request.action === "terminal.input");
  await input.press("a");
  await poll(() => writes().length === 1);
  await input.press("b");
  await page.getByRole("button", { name: "Terminal actions" }).click();
  const dialog = page.getByRole("dialog", { name: "Terminal actions" });
  const draft = dialog.getByLabel("Terminal input");
  await draft.fill("modal");
  const send = dialog.getByRole("button", { name: "Send with Enter" });
  await send.click();
  releaseFirst();
  await dialog.getByText("Earlier terminal input could not be confirmed. Review the terminal before sending again.").waitFor();
  assert.equal(await draft.inputValue(), "modal");
  assert.equal(writes().length, 2);
  assert.deepEqual(writes()[0], writes()[1]);
  await send.click();
  await dialog.waitFor({ state: "hidden" });
  assert.equal(writes().length, 3);
  assert.deepEqual(writes()[2].request, {
    action: "terminal.input", pane_id: fixture.pane, text: "modal", submit: true,
  });
});

test("delayed terminal Paste is scoped to the workspace and pane visit", async (t) => {
  const { page, calls } = await start(t, userWorkspace, async (page) => {
    await page.addInitScript(() => {
      Object.defineProperty(navigator.clipboard, "readText", {
        value: () => new Promise((resolve) => { window.finishPaste = resolve; }),
      });
    });
  });
  await page.locator("#pane-id").getByText(fixture.pane, { exact: true }).waitFor();
  const paste = async () => {
    await page.getByRole("button", { name: "Terminal actions" }).click();
    await page.getByRole("button", { name: "Paste clipboard text" }).click();
    await page.waitForFunction(() => typeof window.finishPaste === "function");
  };
  await paste();
  await page.getByRole("button", { name: "Runner", exact: true }).click();
  await page.getByRole("button", { name: "Agent", exact: true }).click();
  await page.evaluate(() => {
    window.finishPaste("abandoned clipboard text");
    delete window.finishPaste;
  });
  await paste();
  await page.evaluate(() => window.finishPaste("clipboard text for this visit"));
  const writes = () => calls.filter(({ request }) => request.action === "terminal.paste").map(({ request }) => request);
  await poll(() => writes().some(({ text }) => text === "clipboard text for this visit"));
  assert.deepEqual(writes().map(({ pane_id, text }) => [pane_id, text]), [[fixture.pane, "clipboard text for this visit"]]);
});

test("replacing a terminal during trusted Chromium IME preserves ordinary input", async (t) => {
  const { page, state, calls } = await start(t);
  await page.getByTestId("terminal-output").getByText("Initial text", { exact: false }).waitFor();
  const input = page.getByRole("textbox", { name: "Interactive terminal" });
  await input.focus();
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Input.imeSetComposition", { text: "漢", selectionStart: 1, selectionEnd: 1 });
  state.workspace = { ...userWorkspace, panes: [userWorkspace.panes[1]] };
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await page.locator("#pane-id").textContent(), secondPane);
  await input.press("b");
  const writes = () => calls.filter(({ request }) => request.action === "terminal.input").map(({ request }) => request);
  await poll(() => writes().some(({ pane_id, text }) => pane_id === secondPane && text === "b"));
  assert.deepEqual(writes().map(({ pane_id, text }) => [pane_id, text]), [[secondPane, "b"]]);
});

// A tab activation that keeps keyboard focus leaves the native IME range alive.
// Automatic pane removal is covered separately because it deliberately blurs the input.
test("a trusted Chromium IME commit cannot reach a newer visit to the same terminal", async (t) => {
  const { page, calls } = await start(t);
  await page.getByTestId("terminal-output").getByText("Initial text", { exact: false }).waitFor();
  const input = page.getByRole("textbox", { name: "Interactive terminal" });
  await input.evaluate((node) => {
    window.terminalInputEvents = [];
    for (const type of ["compositionend", "input"]) {
      node.addEventListener(type, ({ data, inputType, isComposing, isTrusted }) => {
        window.terminalInputEvents.push({ type, data, inputType, isComposing, isTrusted });
      });
    }
  });
  const cdp = await page.context().newCDPSession(page);
  await input.focus();
  await cdp.send("Input.imeSetComposition", { text: "漢", selectionStart: 1, selectionEnd: 1 });
  await page.getByRole("button", { name: "Runner", exact: true }).evaluate((tab) => tab.click());
  await page.getByRole("button", { name: "Agent", exact: true }).evaluate((tab) => tab.click());
  assert.equal(await page.locator("#pane-id").textContent(), fixture.pane);
  await input.press("b");
  // Blink still routes the composition commit to the original range after ordinary typing.
  await cdp.send("Input.insertText", { text: "漢字" });
  const writes = () => calls.filter(({ request }) => request.action === "terminal.input").map(({ request }) => request);
  await poll(() => writes().some(({ text }) => text.includes("b")));
  const events = await page.evaluate(() => window.terminalInputEvents);
  assert(events.some(({ type, data, inputType, isComposing, isTrusted }) =>
    type === "input" && data === "漢字" && inputType === "insertCompositionText" && isComposing && isTrusted),
    JSON.stringify(events));
  assert(events.some(({ type, data }) => type === "compositionend" && data === "漢字"), JSON.stringify(events));
  assert.deepEqual(writes().map(({ pane_id, text }) => [pane_id, text]), [[fixture.pane, "b"]]);
  await cdp.send("Input.imeSetComposition", { text: "新", selectionStart: 1, selectionEnd: 1 });
  await cdp.send("Input.insertText", { text: "新規" });
  await poll(() => writes().some(({ text }) => text.includes("新規")));
  assert.deepEqual(writes().map(({ pane_id, text }) => [pane_id, text]), [[fixture.pane, "b"], [fixture.pane, "新規"]]);
});

test("a native deletion after a pane change cannot send old composition text", async (t) => {
  const { page, calls } = await start(t);
  await page.getByTestId("terminal-output").getByText("Initial text", { exact: false }).waitFor();
  const input = page.getByRole("textbox", { name: "Interactive terminal" });
  await input.evaluate((node) => {
    node.addEventListener("input", (event) => {
      if (event.inputType === "deleteContentBackward") {
        window.terminalDeletion = { data: event.data, trusted: event.isTrusted, composing: event.isComposing, value: node.value };
      }
    }, { capture: true });
  });
  const cdp = await page.context().newCDPSession(page);
  await input.focus();
  await cdp.send("Input.imeSetComposition", { text: "漢字", selectionStart: 2, selectionEnd: 2 });
  await page.getByRole("button", { name: "Runner", exact: true }).evaluate((tab) => tab.click());
  assert.equal(await page.locator("#pane-id").textContent(), secondPane);
  await cdp.send("Input.dispatchKeyEvent", { type: "rawKeyDown", key: "Unidentified", commands: ["deleteBackward"] });
  assert.deepEqual(await page.evaluate(() => window.terminalDeletion),
    { data: null, trusted: true, composing: false, value: "漢" });
  await input.press("b");
  const writes = () => calls.filter(({ request }) => request.action === "terminal.input").map(({ request }) => request);
  await poll(() => writes().some(({ text }) => text.includes("b")));
  assert.deepEqual(writes().map(({ pane_id, text }) => [pane_id, text]), [[secondPane, "b"]]);
});

test("short Terminal actions keeps Send with Enter feedback visible", async (t) => {
  for (const newerDraft of [false, true]) {
    const { page } = await start(t, userWorkspace, undefined, { hasTouch: true });
    await page.setViewportSize({ width: 320, height: 262 });
    let release, notify;
    const held = new Promise((resolve) => { release = resolve; });
    const started = new Promise((resolve) => { notify = resolve; });
    t.after(release);
    const failure = "Terminal is no longer available.";
    await page.route("**/api/v2/actions/terminal.input", async (route) => {
      notify();
      await held;
      if (newerDraft) await route.continue();
      else await route.fulfill({ status: 404, json: { error: { code: "pane_not_found", message: failure } } });
    }, { times: 1 });
    await page.getByRole("button", { name: "Terminal actions", exact: true }).tap();
    const menu = page.getByRole("dialog", { name: "Terminal actions", exact: true });
    const input = menu.getByRole("textbox", { name: "Terminal input", exact: true });
    const send = menu.getByRole("button", { name: "Send with Enter", exact: true });
    await input.fill("git status --short");
    await send.tap();
    await started;
    if (newerDraft) await input.fill("newer draft");
    release();
    const feedback = menu.getByText(newerDraft ? "Text sent. Your newer draft is ready to send." : failure, { exact: true });
    await feedback.waitFor();
    assert(await feedback.evaluate((node) => {
      const notice = node.getBoundingClientRect();
      const dialog = node.closest("dialog").getBoundingClientRect();
      return notice.top >= dialog.top && notice.bottom <= dialog.bottom;
    }), "the reply should be fully visible without another scroll");
    assert.equal(await input.inputValue(), newerDraft ? "newer draft" : "git status --short");
    if (newerDraft) assert(await input.evaluate((node) => node === document.activeElement));
  }
});

test("Send with Enter preserves an edit made while the submitted draft is pending", async (t) => {
  const { page, state, calls } = await start(t);
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  state.beforeActionReply = ({ action, text }) => action === "terminal.input" && text === "first draft" ? held : undefined;
  await page.getByRole("button", { name: "Terminal actions" }).click();
  const dialog = page.getByRole("dialog", { name: "Terminal actions" });
  const draft = dialog.getByLabel("Terminal input");
  const send = dialog.getByRole("button", { name: "Send with Enter" });
  const writes = () => calls.filter(({ request }) => request.action === "terminal.input").map(({ request }) => request);
  await draft.fill("first draft");
  await send.click();
  await poll(() => writes().length === 1);
  await draft.fill("new draft");
  release();
  await page.waitForFunction(() => !document.getElementById("terminal-menu").dataset.busy);
  assert.equal(await dialog.count(), 1);
  assert.equal(await draft.inputValue(), "new draft");
  await send.click();
  await dialog.waitFor({ state: "hidden" });
  assert.deepEqual(writes().map(({ text, submit }) => [text, submit]), [["first draft", true], ["new draft", true]]);
});

test("command_palette_context_and_shortcuts prioritizes the current view and confirms closing", async (t) => {
  const { page, state, calls } = await start(t);
  const opener = page.getByRole("button", { name: "Search commands", exact: true });
  const palette = page.getByRole("dialog", { name: "Command palette" });
  const buttons = palette.getByTestId("command-results").getByRole("button");
  const query = palette.getByRole("searchbox", { name: "Search commands" });
  await opener.click();
  await buttons.first().waitFor();
  assert.equal(await buttons.first().getAttribute("data-agent-action"), "terminal.search");
  await palette.getByRole("group", { name: "Terminal" }).waitFor();
  assert.match(await buttons.first().getAttribute("aria-keyshortcuts"), /(?:Control|Meta)\+F/);
  assert.match(await buttons.first().locator("kbd").textContent(), /(?:Ctrl|Cmd)\+F/);
  await query.fill("find terminal text");
  await query.press("Enter");
  await page.getByLabel("Find terminal text", { exact: true }).waitFor();
  await page.keyboard.press("Escape");

  await opener.click();
  const closeRow = palette.getByRole("button", { name: "Close terminal", exact: true });
  assert.match(await closeRow.getAttribute("aria-description"), /stop/i);
  assert.match(await closeRow.getAttribute("aria-keyshortcuts"), /(?:Control|Meta)\+Shift\+X/);
  await closeRow.click();
  const close = page.locator("#confirm-close");
  await close.waitFor();
  await close.getByRole("button", { name: "Cancel", exact: true }).click();
  await opener.click();
  await query.fill("close terminal");
  await query.press("Enter");
  await close.waitFor();
  await close.getByRole("button", { name: "Cancel", exact: true }).click();
  assert.equal(calls.some(({ request }) => request.action === "terminal.close"), false);

  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  await opener.click();
  await palette.getByRole("group", { name: "Workspace" }).waitFor();
  await buttons.first().filter({ hasText: "Terminals" }).waitFor();
  assert.equal(await palette.getByRole("button", { name: "Close terminal", exact: true }).count(), 0);
  await query.press("Enter");
  await page.getByRole("region", { name: "Agent Board", exact: true }).waitFor({ state: "hidden" });

  await opener.click();
  await palette.getByRole("button", { name: "Close terminal", exact: true }).focus();
  state.workspace = { ...userWorkspace, panes: [] };
  await page.evaluate(() => refreshWorkspace(true));
  await palette.getByRole("button", { name: "Close terminal", exact: true }).waitFor({ state: "hidden" });
  assert(await query.evaluate((node) => node === document.activeElement));
});

test("command_palette_context_and_shortcuts keeps workspace creation first when empty", async (t) => {
  const { page } = await start(t, null, (page) => page.emulateMedia({ colorScheme: "light" }));
  await page.getByRole("button", { name: "Search commands", exact: true }).click();
  const palette = page.getByRole("dialog", { name: "Command palette" });
  const groups = palette.getByRole("group");
  assert.deepEqual(await groups.evaluateAll((nodes) => nodes.map((node) => node.getAttribute("aria-label"))),
    ["Workspace", "App"]);
  const first = groups.first().getByRole("button").first();
  assert.equal(await first.textContent(), "New workspace");
  await palette.getByRole("button", { name: "Switch to dark theme", exact: true }).waitFor();
  await page.emulateMedia({ colorScheme: "dark" });
  await palette.getByRole("button", { name: "Switch to light theme", exact: true }).waitFor();
});

test("wide touch devices keep Find and command palette controls comfortable to tap", async (t) => {
  const { page } = await start(t);
  await page.setViewportSize({ width: 1100, height: 720 });
  const commands = page.getByRole("button", { name: "Search commands", exact: true });
  await commands.press("Enter");
  const results = page.locator("#command-results");
  const query = page.locator("#command-query");
  const dismiss = page.locator("#dismiss-commands");
  assert.equal((await query.boundingBox()).height, 34);
  assert.equal((await dismiss.boundingBox()).height, 29);
  for (const control of await results.getByRole("button").all()) {
    assert.equal((await control.boundingBox()).height, 29);
    assert(await control.evaluate((node) => getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/")));
  }
  const screenshot = screenshotPath("browser-command-palette.png");
  if (screenshot) {
    await page.emulateMedia({ colorScheme: "dark" });
    await results.getByRole("button", { name: "Switch to light theme", exact: true }).waitFor();
    await page.setViewportSize({ width: 900, height: 720 });
    await captureScreenshot(page, page, { path: screenshot });
  }
  await page.keyboard.press("Escape");
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  await page.setViewportSize({ width: 1100, height: 720 });
  assert(await page.evaluate(() => matchMedia("(pointer: coarse)").matches));
  const touchSize = async (control) => {
    const { width, height } = await control.boundingBox();
    assert(width >= 44 && height >= 44, `expected a touch target, got ${width} × ${height}`);
  };
  const tap = async (control) => {
    await control.scrollIntoViewIfNeeded();
    const { x, y, width, height } = await control.boundingBox();
    await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: x + width / 2, y: y + height / 2 }] });
    await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  };
  const find = page.getByRole("button", { name: "Find", exact: true });
  await touchSize(find);
  await tap(find);
  const toolbar = page.locator("#search-form");
  await toolbar.waitFor();
  for (const control of await toolbar.locator("#search, button, .checkbox").all()) await touchSize(control);
  await page.keyboard.press("Escape");
  await toolbar.waitFor({ state: "hidden" });

  await tap(commands);
  await touchSize(query);
  await touchSize(dismiss);
  for (const control of await results.getByRole("button").all()) await touchSize(control);
  await page.setViewportSize({ width: 320, height: 500 });
  await results.evaluate((list) => { list.scrollTop = list.scrollHeight; });
  assert(await results.evaluate((list) => list.scrollTop > 0));
  assert(await dismiss.evaluate((node) => {
    const rect = node.getBoundingClientRect();
    return node.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
  }));
  await tap(dismiss);
  await dismiss.waitFor({ state: "hidden" });
  assert(await commands.evaluate((node) => document.activeElement === node));

  await page.setViewportSize({ width: 1100, height: 720 });
  await tap(page.getByRole("button", { name: "Workspace settings", exact: true }));
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.waitFor();
  await touchSize(settings.getByRole("button", { name: "Close", exact: true }));
  await page.keyboard.press("Escape");
  await settings.waitFor({ state: "hidden" });

  await tap(page.getByRole("button", { name: "Launch and workspace actions" }));
  const launch = page.getByRole("dialog", { name: "Workspace actions" });
  await launch.waitFor();
  for (const control of await launch.getByRole("button").all()) await touchSize(control);
});

test("tapping Passed selects the workspace on a short touch screen", async (t) => {
  const active = { ...userWorkspace, name: "Release workspace" };
  const target = {
    ...userWorkspace, id: "b2b1ad10-4a14-4851-8247-4ab989bbc101", name: "Backend verification", root_dir: "/fixture/backend",
    panes: [{ ...userWorkspace.panes[1], id: replacementPane, last_exit_code: 0, has_failure_trace: true, status: { Exited: { exit_code: 0 } } }],
  };
  const { page, calls } = await start(t, active, (_, state) => {
    state.workspaces = [active, target, {
      ...target, id: "b2b1ad10-4a14-4851-8247-4ab989bbc102", name: "Another project", root_dir: "/fixture/another", panes: [],
    }];
  }, { hasTouch: true, ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.setViewportSize({ width: 320, height: 262 });
  const card = page.getByRole("button", { name: target.name, exact: true });
  const badge = card.locator("..").getByText("Passed", { exact: true });
  await badge.scrollIntoViewIfNeeded();
  const bounds = await badge.boundingBox();
  await page.touchscreen.tap(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2);
  await page.getByRole("heading", { name: target.name, exact: true }).waitFor();
  assert(calls.some(({ request }) => request.action === "workspace.state" && request.workspace_id === target.id));
});

test("a long mobile workspace rail keeps the active terminal on screen", async (t) => {
  const { page } = await start(t, userWorkspace, (_, state) => {
    state.workspaces = [userWorkspace, ...Array.from({ length: 5 }, (_, i) => ({
      ...userWorkspace, id: `11223344-5566-4777-8999-00000000000${i}`, name: `Extra project ${i + 1}`,
      root_dir: `/fixture/extra-${i}`, panes: [],
    }))];
  });
  const rail = page.getByRole("navigation", { name: "Workspaces" });
  const terminal = page.locator("#terminal-viewport");
  const last = rail.getByRole("button", { name: "Extra project 5", exact: true });
  await last.waitFor();
  await terminal.waitFor();
  assert(await terminal.evaluate((node) => node.getBoundingClientRect().top < innerHeight));
  await last.scrollIntoViewIfNeeded();
  assert(await rail.evaluate((node) => node.scrollTop > 0));
  const status = last.getByText("No Agent terminal", { exact: true });
  await status.scrollIntoViewIfNeeded();
  assert(await status.evaluate((node) => {
    const scrollport = node.closest("#workspace-rail");
    const viewport = scrollport.getBoundingClientRect();
    const bounds = node.getBoundingClientRect();
    const heading = scrollport.previousElementSibling.getBoundingClientRect();
    const rail = scrollport.parentElement.getBoundingClientRect();
    return viewport.top >= heading.bottom + 8 && viewport.bottom <= rail.bottom - 8
      && bounds.top >= viewport.top && bounds.bottom <= viewport.bottom
      && getComputedStyle(node).textDecorationLine === "none";
  }));
  const toggle = page.getByRole("button", { name: "Workspaces", exact: true });
  await toggle.press("Enter");
  await rail.waitFor({ state: "hidden" });
  assert(await toggle.evaluate((node) => {
    const header = node.closest(".rail-header");
    const rail = header.parentElement;
    const style = getComputedStyle(rail);
    return rail.offsetHeight <= header.offsetHeight + parseFloat(style.paddingBlockEnd)
      + parseFloat(style.borderBlockEndWidth) + 1;
  }));
});

test("keyboard copy mode moves either edge and consumes terminal input", async (t) => {
  const first = { ...row("x   ", 0, 12), wraps: true, wrap_column: 3 };
  first.cells[1] = { ...first.cells[1], text: "👩‍💻", width: 2 };
  first.cells[2] = { ...first.cells[2], text: "", width: 0 };
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.copyHistory = [row("Earlier row", 0, 8), row("x", 1, 9), row("y", 2, 10), row("z", 3, 11)];
    state.copyRows = [first, row("ab", 1, 13), row("cd", 2, 14), row("tail", 3, 15)];
  });
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
  await page.getByTestId("terminal-output").getByText("tail").waitFor();
  await page.locator("#terminal-capture").focus();
  for (const key of ["Control+Shift+Space", "Space", "ArrowRight", "Tab", "ArrowLeft", "x", "Enter"]) {
    await page.keyboard.press(key);
  }
  await page.waitForFunction(async () => await navigator.clipboard.readText() === "x👩‍💻a", null, { timeout: 2500 });
  assert.equal(await page.evaluate(() => navigator.clipboard.readText()), "x👩‍💻a");
  await page.keyboard.press("Control+a");
  await page.keyboard.press("Control+c");
  await page.waitForFunction(() => document.getElementById("status").textContent === "Terminal selection copied.");
  assert.equal(await page.evaluate(() => navigator.clipboard.readText()), "Earlier row\nx\ny\nz\nx👩‍💻ab\ncd\ntail");
  await page.keyboard.press("PageUp");
  await page.getByTestId("terminal-output").getByText("Earlier row").waitFor();
  await page.keyboard.press("End");
  assert.equal(await page.evaluate(() => getSelection().toString()), "Earlier row\nx\ny\nz");
  await page.keyboard.press("PageDown");
  await page.getByTestId("terminal-output").getByText("tail").waitFor();
  await page.keyboard.press("Escape");
  await page.keyboard.press("z");
  const writes = () => calls.map(({ request }) => request).filter(({ action }) =>
    ["terminal.input", "terminal.paste", "terminal.send_bytes"].includes(action));
  await poll(() => writes().length > 0);
  assert.deepEqual(writes().map(({ text }) => text), ["z"]);
});

test("keyboard copy mode keeps the display column when moving past wide cells", async (t) => {
  const first = row("界 x", 0);
  first.cells[0].width = 2;
  first.cells[1] = { ...first.cells[1], text: "", width: 0 };
  const { page } = await start(t, userWorkspace, (_, state) => {
    state.copyRows = [first, row("abc", 1), row("de", 2), row("tail", 3)];
  });
  await page.getByTestId("terminal-output").getByText("tail").waitFor();
  await page.locator("#terminal-capture").focus();
  for (const key of ["Control+Shift+Space", "End", "Space", "ArrowDown", "Space"]) {
    await page.keyboard.press(key);
  }
  assert.equal(await page.evaluate(() => getSelection().toString()), "c");
});

test("right_click_route keeps Program local to one terminal and Shift opens Terminal actions", async (t) => {
  let reporting = true;
  const { page, calls } = await start(t, userWorkspace, async (page) => {
    await page.route("**/api/v2/actions/terminal.updates", async (route) => {
      if (reporting) return route.continue();
      const response = await route.fetch();
      const body = await response.json();
      const grid = body.result.value.snapshot;
      if (grid) grid.terminal_modes.mouse = "Off";
      await route.fulfill({ response, json: body });
    });
  });
  const output = page.getByTestId("terminal-output");
  const menu = page.locator("#terminal-menu");
  const click = async (shift = false) => {
    await output.getByText("Initial text").waitFor();
    await output.click({ button: "right", position: { x: 2, y: 2 }, modifiers: shift ? ["Shift"] : [] });
  };
  const writes = () => calls.filter(({ request }) => request.action === "terminal.send_bytes")
    .map(({ request }) => Buffer.from(request.data).toString()).join("");
  await click();
  assert(await menu.isVisible());
  await menu.getByRole("button", { name: "Send right-click to program" }).click();
  await page.reload();
  await click();
  await poll(() => writes().endsWith("m"));
  assert.equal(writes(), "\x1b[<2;1;1M\x1b[<2;1;1m");
  assert(!await menu.isVisible());
  await page.mouse.down({ button: "right" });
  await page.keyboard.press("Control+Shift+Space");
  await poll(() => writes() === "\x1b[<2;1;1M\x1b[<2;1;1m".repeat(2));
  await page.mouse.up({ button: "right" });
  await page.keyboard.press("Escape");
  await click(true);
  assert(await menu.getByRole("button", { name: "Open menu on right-click" }).isVisible());
  await page.keyboard.press("Escape");
  const runner = page.getByTestId("terminal-" + secondPane);
  await page.mouse.down({ button: "right" });
  await runner.evaluate((tab) => tab.click());
  await page.mouse.up({ button: "right" });
  await click();
  assert(await menu.getByRole("button", { name: "Send right-click to program" }).isVisible());
  await page.keyboard.press("Escape");
  await page.getByTestId("terminal-" + fixture.pane).click();
  reporting = false;
  await page.reload();
  await click();
  await menu.getByRole("button", { name: "Open menu on right-click" }).click();
  await click();
  assert(await menu.isVisible());
  await page.keyboard.press("Escape");
  await menu.waitFor({ state: "hidden" });
  assert.equal(writes(), "\x1b[<2;1;1M\x1b[<2;1;1m".repeat(3));
  assert(calls.filter(({ request }) => request.action === "terminal.send_bytes")
    .every(({ request }) => request.pane_id === fixture.pane));
});

test("right_click_route releases a legacy drag at its last encodable cell", async (t) => {
  const { page, calls } = await start(t, userWorkspace, async (page) => {
    await page.setViewportSize({ width: 3200, height: 900 });
    await page.route("**/api/v2/actions/terminal.updates", async (route) => {
      const response = await route.fetch();
      const body = await response.json();
      const grid = body.result.value.snapshot;
      if (grid) {
        grid.cols = 240;
        grid.terminal_modes = { mouse: "Drag", sgr_mouse: false };
      }
      await route.fulfill({ response, json: body });
    });
  });
  const output = page.getByTestId("terminal-output");
  await output.getByText("Initial text").waitFor();
  await output.click({ button: "right", position: { x: 2, y: 2 } });
  await page.getByRole("button", { name: "Send right-click to program" }).click();
  const box = await output.boundingBox();
  const cell = await page.locator("#terminal-measure").evaluate((node) => node.getBoundingClientRect().width);
  const move = (column) => page.mouse.move(box.x + (column - 0.5) * cell, box.y + 2);
  await move(220);
  await page.mouse.down({ button: "right" });
  await move(222);
  await move(224);
  await page.mouse.up({ button: "right" });
  // Wait for an ordered write after the physical release.
  await page.keyboard.press("Enter");
  const bytes = () => calls.filter(({ request }) => request.action === "terminal.send_bytes")
    .flatMap(({ request }) => request.data);
  await poll(() => bytes().at(-1) === 13);
  assert.deepEqual(bytes(), [
    27, 91, 77, 34, 252, 33,
    27, 91, 77, 66, 254, 33,
    27, 91, 77, 35, 254, 33,
    13,
  ]);
  assert(!await page.locator("#terminal-menu").isVisible());
});
