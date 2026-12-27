const assert = require("node:assert/strict");
const { test } = require("node:test");
const { fixture, poll, row, secondPane, spawnedPane, replacementPane, installerPane, start, userWorkspace } = require("./fixture.cjs");

const task = (panes) => ({ id: crypto.randomUUID(), name: "Review", panes, vertical: false, ratio: 50 });
const empty = () => ({ revision: 1, tabs: [], names: {}, parked: [] });
const launch = (t, tasks, ids = [fixture.pane, secondPane]) =>
  start(t, { ...userWorkspace, panes: ids.map((id) => ({ ...userWorkspace.panes[0], id })) }, async (page, state) => {
    await page.setViewportSize({ width: 1400, height: 900 });
    state.tasks = tasks;
  });
const organize = (page) => page.click("#organize-terminals");
const select = (page, id) => page.selectOption("#task-panes", id);
const active = (page, id) => page.locator('#terminals [aria-current="true"][data-id="' + id + '"]').waitFor();

test("terminal tasks move rename swap split peek park and restore by pane ID", async (t) => {
  const { page, state, calls, errors } = await launch(t, empty());
  state.terminalTail = (id) => ["Only " + id];
  await organize(page);
  await page.fill("#task-name", "Build");
  await page.click("#task-create");
  await page.getByRole("button", { name: "Build", exact: true }).waitFor();
  await organize(page);
  await select(page, secondPane);
  await page.click("#task-move");
  await page.locator('[data-task-axis="horizontal"]').waitFor();
  await organize(page);
  await select(page, secondPane);
  await page.fill("#task-label", "Worker");
  await page.click("#task-rename-pane");
  await page.getByRole("button", { name: "Focus Worker terminal" }).waitFor();
  await organize(page);
  await page.fill("#task-search", "Worker");
  await page.click("#task-swap");
  await page.locator('[data-active-slot="service"]').waitFor();
  assert.deepEqual(state.tasks.tabs[0].panes, [secondPane, fixture.pane]);
  await organize(page);
  await page.click("#task-vertical");
  const divider = page.locator('#terminal-divider[aria-orientation="horizontal"]');
  await divider.press("ArrowDown");
  await poll(() => state.tasks.tabs[0].ratio === 53);
  await page.locator('#terminal-divider[aria-valuenow="53"]').waitFor();
  await organize(page);
  await page.fill("#task-search", secondPane);
  await page.click("#task-peek");
  await page.getByText("Only " + secondPane).waitFor();
  await active(page, fixture.pane);
  await page.click("#task-park");
  await page.locator("#split-terminals").waitFor({ state: "hidden" });
  assert.deepEqual(state.tasks.parked, [secondPane]);
  assert(!calls.some(({ request }) => request.action === "terminal.close"));
  await organize(page);
  await select(page, secondPane);
  await page.getByRole("button", { name: "Restore", exact: true }).click();
  await page.locator('[data-task-axis="vertical"]').waitFor();
  await organize(page);
  await select(page, secondPane);
  await page.click("#task-open");
  await active(page, secondPane);
  await page.keyboard.press("a");
  await poll(() => calls.some(({ request }) => request.action === "terminal.input" && request.pane_id === secondPane));
  assert.deepEqual(errors, []);
});

test("terminal tasks preserve independent focus and zoom across viewers", async (t) => {
  const ids = [fixture.pane, secondPane, replacementPane, installerPane];
  const { page, state, calls, errors } = await launch(t, { ...empty(), tabs: [task(ids)] }, ids);
  await page.locator('[data-task-count="3"]').waitFor();
  assert.equal(await page.locator("#split-terminals .split-pane").count(), 2);
  const viewer = await page.context().browser().newPage();
  viewer.setDefaultTimeout(4000);
  await viewer.goto(page.url() + "#" + "b".repeat(32));
  await viewer.locator('[data-task-count="3"]').waitFor();
  await viewer.getByTestId("terminal-" + installerPane).click();
  await viewer.click("#toggle-split");
  await active(viewer, installerPane);
  await active(page, fixture.pane);
  await organize(page);
  await page.fill("#task-current-name", "Build");
  await page.click("#task-rename");
  await poll(() => state.tasks.tabs[0].name === "Build");
  await viewer.click("#task-tabs [aria-current]");
  await viewer.getByRole("button", { name: "Build", exact: true }).waitFor();
  assert.equal(await viewer.locator("#split-terminals").isVisible(), false);
  await active(viewer, installerPane);
  await page.locator('[data-task-count="3"]').waitFor();
  assert.equal(calls.filter(({ request }) => request.action === "terminal.save_tasks").length, 1);
  assert(!calls.find(({ request, request_id }) => request.action === "terminal.tasks" && request_id !== null));
  assert.deepEqual(errors, []);
});

async function assertShellFits(page, calls) {
  await active(page, spawnedPane);
  const { request } = calls.find(({ request }) => request.action === "terminal.new_shell");
  const measured = await page.locator("#terminal-viewport").evaluate((surface) => {
    const css = getComputedStyle(surface);
    const cell = document.getElementById("terminal-measure").getBoundingClientRect();
    return [
      Math.floor((surface.clientWidth - parseFloat(css.paddingLeft) - parseFloat(css.paddingRight)) / cell.width),
      Math.floor((surface.clientHeight - parseFloat(css.paddingTop) - parseFloat(css.paddingBottom)) / cell.height),
    ];
  });
  assert.deepEqual([request.cols, request.rows], measured);
}

test("split_launch_keeps_owner sizes a new shell for the joined nested task", async (t) => {
  const { page, calls, ids, errors, state } = await nestedTask(t, 63);
  await page.getByTestId("terminal-" + ids[1]).click();
  await active(page, ids[1]);
  await page.click("#task-shell");
  await page.click("#start-terminal");
  await page.locator('[data-task-count="4"]').waitFor();
  await assertShellFits(page, calls);
  const launcher = calls.find(({ request }) => request.action === "terminal.new_shell").session_id;
  state.owner = launcher;
  for (const reopen of [false, true]) {
    const viewer = await page.context().browser().newPage({ viewport: { width: 1880, height: 1100 } });
    viewer.setDefaultTimeout(5000);
    await viewer.goto(page.url() + "#" + "b".repeat(32));
    await viewer.getByTestId("terminal-" + spawnedPane).click();
    await active(viewer, spawnedPane);
    await viewer.waitForFunction((owner) => terminal.owner === owner, launcher);
    await viewer.evaluate(() => resizeOwnedTerminal());
    assert.equal(state.owner, launcher);
    assert(!calls.some(({ request, session_id }) => session_id !== launcher &&
      ["terminal.take_resize_ownership", "terminal.resize"].includes(request.action)));
    if (reopen) {
      await viewer.click("#take-size");
      await poll(() => calls.some(({ request, session_id }) => session_id !== launcher &&
        request.action === "terminal.resize" && request.pane_id === spawnedPane));
      assert.notEqual(state.owner, launcher);
    }
    await viewer.close();
  }
  assert.deepEqual(errors, []);
});

for (const zoom of [false, true]) {
  test("task shell launched from an image preview fits its " + (zoom ? "zoomed pane" : "unequal split"), async (t) => {
    const tab = { ...task([fixture.pane, secondPane]), ratio: 37 };
    const { page, calls, errors } = await start(t, userWorkspace, async (page, state) => {
      await page.setViewportSize({ width: 1400, height: 900 });
      state.tasks = { ...empty(), tabs: [tab] };
      state.copyRows = [row("reports/plot.png", 0, 12)];
    });
    await page.locator('[data-task-count="2"]').waitFor();
    if (zoom) await page.click("#toggle-split");
    await page.locator('#screen a[data-preview-image="reports/plot.png"]').first().press("Enter");
    await page.locator("#image-peek").waitFor();
    let previewRestored;
    await page.route("**/api/v2/actions/terminal.new_shell", async (route) => {
      previewRestored = await page.locator("#image-peek").isVisible();
      await route.continue();
    });
    await page.click("#task-shell");
    await page.click("#start-terminal");
    await page.locator("#image-peek").waitFor({ state: "hidden" });
    assert.equal(previewRestored, true);
    await assertShellFits(page, calls);
    assert.deepEqual(errors, []);
  });
}

test("adjacent shells fit the last track of an unequal vertical task", async (t) => {
  const tab = { ...task([fixture.pane, secondPane]), vertical: true, ratio: 38 };
  const { page, calls, errors } = await launch(t, { ...empty(), tabs: [tab] });
  await page.click("#task-shell");
  await page.click("#start-terminal");
  await page.locator('[data-task-count="3"]').waitFor();
  await assertShellFits(page, calls);
  assert.deepEqual(errors, []);
});

for (const cwd of [null, "/tmp/test workspace "]) {
  test(cwd ? "adjacent shells honor absolute paths on the host" : "adjacent shells inherit a sibling or use the chosen directory", async (t) => {
    const { page, state, calls, errors } = await launch(t, { ...empty(), tabs: [task([fixture.pane])] });
    await page.click("#task-shell");
    if (cwd) await page.fill("#pane-cwd", cwd);
    await page.click("#start-terminal");
    await assertShellFits(page, calls);
    assert.deepEqual(state.tasks.tabs[0].panes, [fixture.pane, spawnedPane]);
    const { request } = calls.find(({ request }) => request.action === "terminal.new_shell");
    assert.equal(request.sibling, fixture.pane);
    assert.equal(request.cwd, cwd);
    assert.equal(request.workspace_id, fixture.workspace);
    assert.deepEqual(errors, []);
  });
}

test("stale adjacent shell selections do not launch or retarget", async (t) => {
  const { page, calls } = await launch(t, empty());
  await page.click("#task-shell");
  await page.evaluate((id) => setPane(id), secondPane);
  await page.click("#start-terminal");
  await page.locator("#pane-status").getByText(/selection/).waitFor();
  assert(!calls.some(({ request }) => ["terminal.new_shell", "terminal.spawn"].includes(request.action)));
});

test("task conflicts preserve remote membership and do not replay stale edits", async (t) => {
  const { page, state, calls } = await launch(t, empty());
  await organize(page);
  await page.fill("#task-name", "Local edit");
  await page.route("**/api/v2/actions/terminal.save_tasks", async (route) => {
    state.tasks = { ...empty(), revision: 2, tabs: [task([secondPane])] };
    await route.continue();
  });
  await page.click("#task-create");
  await page.locator("#task-status").getByText(/changed/).waitFor();
  await page.keyboard.press("Escape");
  await page.locator("#task-tabs").getByText("Review").click();
  await active(page, secondPane);
  assert.equal(calls.filter(({ request }) => request.action === "terminal.save_tasks").length, 1);
});

test("compact tasks keep parked jobs separate and preserve dormant IDs when restoring", async (t) => {
  const { page, state, errors, calls } = await launch(t, {
    ...empty(), parked: [fixture.pane, secondPane], tabs: [task([fixture.pane, replacementPane])],
  });
  await page.setViewportSize({ width: 320, height: 720 });
  await page.locator("#empty-state").getByText("No visible terminals").waitFor();
  assert(!calls.some(({ request }) => ["terminal.snapshot", "terminal.updates", "terminal.resize"].includes(request.action)));
  const organizeEmpty = page.getByRole("button", { name: "Organize terminals", exact: true });
  await organizeEmpty.press("Enter");
  await page.locator("#terminal-organizer").waitFor();
  await page.keyboard.press("Escape");
  assert(await organizeEmpty.evaluate((button) => document.activeElement === button));
  await page.locator("#task-tabs").getByText("Review").click();
  await organize(page);
  await select(page, fixture.pane);
  assert(await page.locator("#terminal-organizer").evaluate((dialog) => dialog.scrollWidth <= dialog.clientWidth));
  await page.click("#task-park");
  await active(page, fixture.pane);
  assert.deepEqual(state.tasks.parked, [secondPane]);
  assert.deepEqual(state.tasks.tabs[0].panes, [fixture.pane, replacementPane]);
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  assert.deepEqual(errors, []);
});

test("compact task tabs switch groups and reveal the selected split inside the viewport", async (t) => {
  const tabs = [task([fixture.pane, secondPane]), { ...task([installerPane]), name: "Build" }];
  const { page, errors } = await launch(t, { ...empty(), tabs }, [fixture.pane, secondPane, installerPane]);
  await page.setViewportSize({ width: 320, height: 720 });
  await page.locator('[data-task-axis="horizontal"]').waitFor();
  await page.getByTestId("terminal-" + secondPane).click();
  await active(page, secondPane);
  const area = await page.locator("#terminal-area").boundingBox();
  assert(area.x >= -1 && area.x + area.width <= 321, JSON.stringify(area));
  await page.locator("#task-tabs").getByText("Build").click();
  await active(page, installerPane);
  await page.locator("#task-tabs").getByText("Review").click();
  await active(page, secondPane);
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  assert.deepEqual(errors, []);
});

test("failed task read cannot select or resize a potentially parked terminal", async (t) => {
  const { page, state, calls } = await start(t, userWorkspace, async (_, state) => {
    state.tasks = { ...empty(), parked: [fixture.pane, secondPane] };
    state.tasksError = true;
  });
  await poll(() => calls.some(({ request }) => request.action === "terminal.tasks"));
  await page.getByText(/Cannot check parked terminals/).first().waitFor();
  state.tasksError = false;
  await page.reload();
  await page.locator("#empty-state").getByText("No visible terminals").waitFor();
  assert(!calls.some(({ request }) => ["terminal.snapshot", "terminal.updates", "terminal.resize", "terminal.input"].includes(request.action)));
});

test("remote removal of the focused pane suspends typing until deliberate selection", async (t) => {
  const { page, state, calls } = await launch(t, { ...empty(), tabs: [task([fixture.pane, secondPane])] });
  await active(page, fixture.pane);
  await page.locator("#terminal-capture").focus();
  state.workspace.panes = state.workspace.panes.filter(({ id }) => id !== fixture.pane);
  state.eventGap = true;
  await active(page, secondPane);
  await page.keyboard.press("a");
  assert.notEqual(await page.evaluate(() => document.activeElement.id), "terminal-capture");
  assert(!calls.some(({ request }) => request.action === "terminal.input"));
});

test("remote parking retires trusted IME text before focus changes", async (t) => {
  const { page, state, calls } = await launch(t, empty());
  await active(page, fixture.pane);
  await page.locator("#terminal-capture").focus();
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Input.imeSetComposition", { text: "漢", selectionStart: 1, selectionEnd: 1 });
  state.tasks = { ...empty(), revision: 2, parked: [fixture.pane] };
  state.eventGap = true;
  await active(page, secondPane);
  await page.keyboard.press("a");
  assert.notEqual(await page.evaluate(() => document.activeElement.id), "terminal-capture");
  assert(!calls.some(({ request }) => request.action === "terminal.input"));
});

test("nested task splits persist mixed axes and restore parked panes", async (t) => {
  const ids = [fixture.pane, secondPane, replacementPane, installerPane];
  const tab = task(ids);
  const { page, state, errors } = await start(t,
    { ...userWorkspace, panes: ids.map((id) => ({ ...userWorkspace.panes[0], id })) }, async (page, state) => {
      await page.setViewportSize({ width: 1400, height: 900 });
      state.tasks = { ...empty(), tabs: [tab] };
      state.trees = {};
    });
  const edit = async (id, command) => {
    await organize(page);
    await select(page, id);
    await page.click("#task-" + command);
    await page.locator("#terminal-organizer").waitFor({ state: "hidden" });
  };
  await edit(secondPane, "open");
  await page.locator("#toggle-split").press("Enter");
  await page.locator("#organize-terminals").focus();
  assert.equal(await page.locator("#split-terminals").isVisible(), false);
  await edit(replacementPane, "below");
  assert.equal(await page.locator("#split-terminals").isVisible(), true);
  await active(page, secondPane);
  const mixed = async () => {
    await page.locator('[data-task-count="4"]').waitFor();
    const [left, top, bottom] = await Promise.all(ids.slice(0, 3).map((id) =>
      page.locator('#terminals [aria-current="true"]').getAttribute("data-id").then((focused) =>
        page.locator(id === focused ? "#terminal-area" : '[data-pane="' + id + '"]').boundingBox())));
    assert(left.x < top.x && top.x === bottom.x && top.y < bottom.y && left.height > top.height);
  };
  await mixed();
  const saved = structuredClone(state.trees);
  await page.reload();
  await mixed();
  await edit(replacementPane, "park");
  await page.locator('[data-task-count="3"]').waitFor();
  await edit(replacementPane, "park");
  await mixed();
  assert.deepEqual(state.trees, saved);
  await edit(secondPane, "flatten");
  assert.deepEqual(state.trees, {});
  assert.deepEqual(errors, []);
});

test("a rejected nested split keeps the initiating terminal zoomed", async (t) => {
  const ids = [fixture.pane, secondPane];
  const { page, state } = await start(t,
    { ...userWorkspace, panes: ids.map((id) => ({ ...userWorkspace.panes[0], id })) }, async (page, state) => {
      await page.setViewportSize({ width: 1400, height: 900 });
      state.tasks = { ...empty(), tabs: [task(ids)] };
      state.trees = {};
    });
  await active(page, fixture.pane);
  await page.locator("#toggle-split").press("Enter");
  await page.locator("#organize-terminals").press("Enter");
  await select(page, secondPane);
  await page.route("**/api/v2/actions/terminal.save_task_trees", async (route) => {
    state.tasks = { ...state.tasks, revision: state.tasks.revision + 1 };
    await route.continue();
  });
  await page.click("#task-right");
  await page.locator("#task-status").getByText(/changed/).waitFor();
  await page.keyboard.press("Escape");
  assert.equal(await page.locator("#split-terminals").isVisible(), false);
  await active(page, fixture.pane);
});

test("Escape restores the flat task divider before pointer release", async (t) => {
  const tab = task([fixture.pane, secondPane]);
  const { page, calls, errors } = await launch(t, { ...empty(), tabs: [tab] });
  const divider = page.locator('#terminal-divider[data-split-key="taskWidth"]');
  await divider.waitFor();
  const box = await divider.boundingBox();
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  await page.mouse.move(box.x + 120, box.y + box.height / 2);
  assert.notEqual(await divider.getAttribute("aria-valuenow"), "50");
  await page.keyboard.press("Escape");
  assert.equal(await divider.getAttribute("aria-valuenow"), "50");
  await page.mouse.up();
  assert(!calls.some(({ request }) => request.action.startsWith("terminal.save_task")));
  assert.deepEqual(errors, []);
});

function navigationKeys(page) {
  return page.addInitScript(() => localStorage.setItem("daedalus.browser.personal-terminal", JSON.stringify({
    height: 1, width: 1, scroll: 1, sound: "ping", palette: null,
    keys: { commands: "k", find: "f", close: "x", zoom: "", actions: "", focusRight: "h", swapUp: "u", swapRight: "r", swapLeft: "l" },
  })));
}

test("flat task navigation stops at the third displayed pane", async (t) => {
  const ids = [fixture.pane, secondPane, replacementPane, spawnedPane];
  const { page, state, errors } = await start(t,
    { ...userWorkspace, panes: ids.map((id) => ({ ...userWorkspace.panes[0], id })) }, async (page, state) => {
      await page.setViewportSize({ width: 1400, height: 900 });
      state.tasks = { ...empty(), tabs: [task(ids)] };
      await navigationKeys(page);
    });
  await page.locator('#terminal-layout[data-task-count="3"]').waitFor();
  await page.locator("#terminal-capture").focus();
  await page.keyboard.press("Control+Shift+H");
  await active(page, ids[1]);
  await page.keyboard.press("Control+Shift+H");
  await active(page, ids[2]);
  await page.keyboard.press("Control+Shift+R");
  await page.keyboard.press("Control+Shift+H");
  await active(page, ids[2]);
  await page.keyboard.press("Control+Shift+L");
  await poll(() => state.tasks.revision === 2);
  assert.deepEqual(state.tasks.tabs[0].panes, [ids[0], ids[2], ids[1], ids[3]]);
  assert.deepEqual(errors, []);
});

async function nestedTask(t, ratio) {
  const ids = [fixture.pane, secondPane, replacementPane];
  const tab = task(ids);
  const { page, state, errors, calls } = await start(t,
    { ...userWorkspace, panes: ids.map((id) => ({ ...userWorkspace.panes[0], id })) }, async (page, state) => {
      await page.setViewportSize({ width: 1400, height: 900 });
      state.tasks = { ...empty(), tabs: [tab] };
      state.trees = { [tab.id]: { split: { axis: "horizontal", ratio: 50, first: { leaf: ids[0] },
        second: { split: { axis: "vertical", ratio, first: { leaf: ids[1] }, second: { leaf: ids[2] } } } } } };
      await navigationKeys(page);
    });
  await page.locator("#terminal-layout[data-tree] .tree-divider").first().waitFor();
  await active(page, ids[0]);
  return { page, state, errors, calls, ids, tab };
}

test("equal logical edges use traversal order despite a subpixel offset", async (t) => {
  const { page, ids, errors } = await nestedTask(t, 50);
  await page.locator('.split-pane[data-pane="' + ids[1] + '"]').evaluate((card) => card.style.translate = "0.5px");
  await page.locator("#terminal-capture").focus();
  await page.keyboard.press("Control+Shift+H");
  await active(page, ids[1]);
  assert.deepEqual(errors, []);
});

test("nested task keyboard focus swap and revision checked divider drags", async (t) => {
  const { page, state, errors, calls, ids, tab } = await nestedTask(t, 35);
  await page.locator("#terminal-capture").focus();
  await page.keyboard.press("Control+Shift+H");
  await active(page, ids[2]);
  await page.keyboard.press("Control+Shift+H");
  await active(page, ids[2]);
  await page.keyboard.press("Control+Shift+U");
  await poll(() => state.tasks.revision === 2);
  assert.deepEqual(state.tasks.tabs[0].panes, [ids[0], ids[2], ids[1]]);
  await page.waitForFunction((id) => {
    const lower = document.querySelector('.split-pane[data-pane="' + id + '"]');
    return lower && document.getElementById("terminal-area").getBoundingClientRect().top < lower.getBoundingClientRect().top;
  }, ids[1]);
  const divider = page.locator('.tree-divider[aria-orientation="horizontal"]');
  async function drag(y) {
    const box = await divider.boundingBox();
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await page.mouse.down();
    await page.mouse.move(box.x + box.width / 2, y);
  }
  await drag(0);
  await page.mouse.up();
  await poll(() => state.tasks.revision === 3);
  assert.equal(state.trees[tab.id].split.second.split.ratio, 15);
  assert.equal(state.trees[tab.id].split.ratio, 50);
  await page.locator('.tree-divider[aria-valuenow="15"]').waitFor();
  await page.locator("#terminal-capture").focus();
  await drag(895);
  await page.keyboard.down("Escape");
  await page.keyboard.down("Escape");
  await page.keyboard.up("Escape");
  await page.mouse.up();
  await drag(895);
  state.tasks = { ...state.tasks, revision: 4 };
  state.trees[tab.id].split.second.split.ratio = 67;
  await page.mouse.up();
  await page.locator('.tree-divider[aria-valuenow="67"]').waitFor();
  await drag(0);
  await page.evaluate(() => document.getElementById("open-board").click());
  await page.locator("#agent-board").waitFor();
  assert.equal(await divider.evaluate((node) => node.style.translate), "");
  await page.mouse.up();
  assert.equal(calls.filter(({ request }) => request.action === "terminal.save_task_trees").length, 3);
  assert(!calls.some(({ request }) => request.action === "terminal.input"));
  assert.deepEqual(errors, []);
});

test("overflowing task tabs reorder without changing focused terminal", async (t) => {
  const tabs = Array.from({ length: 14 }, (_, i) => ({ ...task(i ? [] : [fixture.pane]), name: "Long task number " + i }));
  const { page, state, errors } = await launch(t, { ...empty(), tabs });
  const button = (n) => page.locator('#task-tabs [data-id="' + tabs[n].id + '"]');
  await page.selectOption("#task-overflow", tabs[13].id);
  await button(13).press("Alt+Shift+ArrowLeft");
  await poll(() => state.tasks.tabs[12].id === tabs[13].id);
  await page.selectOption("#task-overflow", tabs[0].id);
  await active(page, fixture.pane);
  await button(0).dragTo(button(2), { targetPosition: { x: 2, y: 8 } });
  await poll(() => state.tasks.tabs[1].id === tabs[0].id);
  await active(page, fixture.pane);
  await page.reload();
  await active(page, fixture.pane);
  assert.equal(await page.locator("#task-tabs button").nth(2).getAttribute("data-id"), tabs[0].id);
  assert.deepEqual(errors, []);
});

test("task tab focus survives remote reordering and a conflicting keyboard move", async (t) => {
  const first = task([fixture.pane]);
  const second = task([secondPane]);
  const { page, state, errors } = await launch(t, { ...empty(), tabs: [first, second] });
  await active(page, fixture.pane);
  const button = page.locator('#task-tabs [data-id="' + second.id + '"]');
  await button.focus();
  state.tasks = { ...state.tasks, revision: 2, tabs: [second, first] };
  state.eventGap = true;
  await page.locator('#task-tabs button:nth-child(2)[data-id="' + second.id + '"]').waitFor();
  assert(await button.evaluate((node) => node === document.activeElement));

  await page.route("**/api/v2/actions/terminal.save_tasks", async (route) => {
    state.tasks = { ...state.tasks, revision: 3, tabs: [first, second] };
    await route.continue();
  }, { times: 1 });
  await page.keyboard.press("Alt+Shift+ArrowRight");
  await page.locator('#task-tabs button:nth-child(3)[data-id="' + second.id + '"]').waitFor();
  assert(await button.evaluate((node) => node === document.activeElement));
  await page.keyboard.press("Alt+Shift+ArrowLeft");
  await poll(() => state.tasks.revision === 4 && state.tasks.tabs[0].id === second.id);
  await active(page, fixture.pane);
  assert.deepEqual(errors, []);
});

test("nested task edits round-trip exact u64 revisions from reads and saves", async (t) => {
  const sent = [];
  const { page, errors } = await start(t, userWorkspace, async (page, state) => {
    await page.setViewportSize({ width: 1400, height: 900 });
    state.tasks = { ...empty(), tabs: [task([fixture.pane])] };
    state.trees = {};
    let revision = 9007199254740993n;
    await page.route(/actions\/terminal\.(save_)?task_trees$/, async (route) => {
      const request = route.request();
      if (request.postDataJSON().request.layout) {
        sent.push(request.postData());
        state.tasks = request.postDataJSON().request.layout.tasks;
        revision += 2n;
      }
      const result = { type: "task_trees", value: { tasks: state.tasks, trees: {} } };
      const body = JSON.stringify({ cursor: fixture.cursor, result }).replace(/"revision":\d+/, `"revision":${revision}`);
      await route.fulfill({ contentType: "application/json", body });
    });
  });
  for (const name of ["Build", "Deploy"]) {
    await organize(page);
    await page.fill("#task-current-name", name);
    await page.click("#task-rename");
    await page.getByRole("button", { name, exact: true }).waitFor();
  }
  assert.match(sent[0], /"revision":9007199254740993\b/);
  assert.match(sent[1], /"revision":9007199254740995\b/);
  assert.deepEqual(errors, []);
});

test("automatic titles follow activity and keep manual names across reload", async (t) => {
  const tab = task([fixture.pane]);
  const { page, state } = await launch(t, { ...empty(), tabs: [tab] });
  page.setDefaultNavigationTimeout(10000);
  const title = page.locator("#workspace-name");
  await page.locator("#task-tabs").getByText("Review").click();
  await organize(page);
  await page.fill("#task-workspace-title", "My project");
  await page.click("#task-set-title");
  await page.reload();
  await page.getByText("My project", { exact: true }).first().waitFor();
  assert.equal(await title.textContent(), "My project");
  assert.equal(state.workspace.name, "Fixture project");
  Object.assign(state.workspace.panes[0], { cwd: "/fixture/project/ui", status: "busy" });
  await organize(page);
  await page.fill("#task-workspace-title", "");
  await page.click("#task-set-title");
  await page.locator("#task-tabs").getByText("Review").click();
  await organize(page);
  await page.fill("#task-current-name", "");
  await page.click("#task-rename");
  await page.reload();
  await page.locator("#task-tabs").getByText("Agent · ui · Running").waitFor();
  assert.equal(await title.textContent(), "Agent · ui · Running");
  assert.equal(state.tasks.tabs[0].name, "Review");
  await page.locator("#task-tabs").getByText("Agent · ui · Running").click();
  await organize(page);
  await page.fill("#task-current-name", "Pinned");
  await page.click("#task-rename");
  await page.locator("#task-tabs").getByText("Pinned").waitFor();
  state.workspace.panes[0].cwd = "/fixture/project/api";
  await page.reload();
  await page.locator("#task-tabs").getByText("Pinned").waitFor();
  assert.equal(await title.textContent(), "Agent · api · Running");
  state.workspace.panes[0].status = "idle";
  state.eventGap = true;
  await title.filter({ hasText: "Fixture project" }).waitFor({ timeout: 10000 });
  assert.equal(await page.locator("#task-tabs").getByText("Pinned").count(), 1);
});

test("temporary views substitute in place and wake once for this viewer only", async (t) => {
  const review = task([fixture.pane, secondPane]);
  const tasks = { ...empty(), tabs: [review] };
  const expected = structuredClone(tasks);
  const { page, state, calls, errors } = await launch(t, tasks, [...review.panes, spawnedPane]);
  const other = await page.context().browser().newPage();
  other.setDefaultTimeout(5000);
  await other.goto(page.url() + "#" + "b".repeat(32));
  await active(other, fixture.pane);
  await organize(page);
  await select(page, spawnedPane);
  await page.click("#task-temporary");
  await active(page, spawnedPane);
  await page.locator('[data-task-count="2"][data-active-slot="agent"]').waitFor();
  await active(other, fixture.pane);
  await organize(page);
  await page.click("#task-return");
  await active(page, fixture.pane);
  const tab = '#task-tabs [data-id="' + review.id + '"]';
  const refresh = () => page.evaluate(() => refreshWorkspace(true));
  await organize(page);
  await page.click("#task-hide");
  await active(page, spawnedPane);
  assert.equal(await page.locator(tab).count(), 0);
  assert.equal(await other.locator(tab).count(), 1);
  state.workspace.panes[1].tab_activity = { attention_seq: 1, working_frame: null };
  await refresh();
  await page.locator(tab).waitFor();
  await active(page, spawnedPane);
  await page.click(tab);
  await organize(page);
  await page.click("#task-hide");
  await refresh();
  assert.equal(await page.locator(tab).count(), 0);
  assert.deepEqual(state.tasks, expected);
  assert(!calls.some(({ request }) => request.action?.startsWith("terminal.save_")));
  assert.deepEqual(errors, []);
});

test("temporary view handles lost return targets and agent terminal wake", async (t) => {
  const { page, state, errors } = await launch(t, empty());
  await organize(page);
  await page.click("#task-hide");
  await active(page, secondPane);
  assert.equal(await page.getByTestId("terminal-" + fixture.pane).count(), 0);
  state.workspace.panes[0].tab_activity = { attention_seq: 1, working_frame: null };
  await page.evaluate(() => refreshWorkspace(true));
  await page.getByTestId("terminal-" + fixture.pane).waitFor();
  await active(page, secondPane);
  await organize(page);
  await select(page, fixture.pane);
  await page.click("#task-temporary");
  await active(page, fixture.pane);
  state.workspace.panes.pop();
  await page.evaluate(() => refreshWorkspace(true));
  await active(page, fixture.pane);
  await organize(page);
  assert.equal(await page.locator("#task-return").isVisible(), false);
  assert.deepEqual(errors, []);
});

test("terminal placement targets all neighbors with the reviewed destination revision", async (t) => {
  const destination = crypto.randomUUID();
  const ids = Array.from({ length: 5 }, () => crypto.randomUUID());
  const { page, calls, state, errors } = await start(t, userWorkspace, async (page, state) => {
    await page.setViewportSize({ width: 1400, height: 900 });
    state.tasks = empty();
    state.workspaces = [state.workspace, { ...userWorkspace, id: destination, name: "Other",
      panes: ids.map((id) => ({ ...userWorkspace.panes[0], id, workspace_id: destination })) }];
    state.destinationTasks = { [destination]: { ...empty(), revision: 42, tabs: [task(ids)] } };
    state.placeShell = () => ({ workspace_id: destination });
  });
  await organize(page);
  await page.selectOption("#task-place-workspace", destination);
  await page.selectOption("#task-neighbor", ids[4]);
  assert.equal(await page.locator("#task-neighbor option").count(), ids.length);
  state.destinationTasks[destination].revision++;
  await page.selectOption("#task-direction", "up");
  await page.fill("#task-share", "35");
  await page.click("#task-place");
  await poll(() => calls.some(({ request }) => request.action === "terminal.place_pane"));
  assert.deepEqual(calls.find(({ request }) => request.action === "terminal.place_pane").request, {
    action: "terminal.place_pane", pane_id: fixture.pane, workspace_id: fixture.workspace, revision: 1,
    destination: { kind: "split", workspace_id: destination, revision: 42, neighbor: ids[4], direction: "up", ratio: 35 },
  });
  for (const target of [
    { kind: "new_tab", workspace_id: fixture.workspace, revision: 1, name: "Review" },
    { kind: "new_workspace", name: "Investigation" },
  ]) {
    await page.locator("#terminal-organizer").waitFor({ state: "hidden" });
    await organize(page);
    await page.selectOption("#task-place-kind", target.kind);
    await page.fill("#task-place-name", target.name);
    await page.click("#task-place");
    await poll(() => calls.some(({ request }) => request.destination?.kind === target.kind));
    const { request } = calls.find(({ request }) => request.destination?.kind === target.kind);
    assert.deepEqual(request.destination, target);
  }
  assert.deepEqual(errors, []);
});

for (const layoutFirst of [true, false]) {
  test("terminal placement repairs focus with " + (layoutFirst ? "layout" : "membership") + " first", async (t) => {
    const destination = crypto.randomUUID();
    const source = task([fixture.pane, secondPane]);
    const borrowed = { ...task([spawnedPane]), name: "Other" };
    const ws = { ...userWorkspace, panes: [...source.panes, spawnedPane].map((id) => ({ ...userWorkspace.panes[0], id })) };
    const moved = { ...empty(), revision: 2, tabs: [{ ...source, name: "After move", panes: [secondPane] }, borrowed] };
    const reply = Promise.withResolvers();
    const { page, state, errors } = await start(t, ws, async (page, state) => {
      await page.setViewportSize({ width: 1400, height: 900 });
      state.tasks = { ...empty(), tabs: [source, borrowed] };
      state.placeShell = ({ pane_id }) => {
        const pane = state.workspace.panes.find(({ id }) => id === pane_id);
        state.workspace = { ...ws, panes: ws.panes.filter(({ id }) => id !== pane_id) };
        state.workspaces = [state.workspace, { ...ws, id: destination, panes: [{ ...pane, workspace_id: destination }] }];
        if (layoutFirst) state.tasks = moved;
        return { workspace_id: destination };
      };
      state.beforeActionReply = ({ action }) => action === "terminal.place_pane" && reply.promise;
    });
    const viewer = await page.context().browser().newPage();
    viewer.setDefaultTimeout(5000);
    await viewer.goto(page.url() + "#" + "b".repeat(32));
    await viewer.getByTestId("terminal-" + secondPane).click();
    await organize(viewer);
    await select(viewer, spawnedPane);
    await viewer.click("#task-temporary");
    await active(viewer, spawnedPane);
    await active(page, fixture.pane);
    await organize(page);
    await page.selectOption("#task-place-kind", "new_workspace");
    await page.fill("#task-place-name", "Investigation");
    const notify = (client) => client.evaluate((workspace_id) => {
      document.dispatchEvent(new CustomEvent("workbench:events", {
        detail: { events: [{ workspace_id, action: "terminal.place_pane" }] },
      }));
    }, fixture.workspace);
    try {
      await page.click("#task-place");
      await poll(() => state.workspace.panes.length === 2);
      if (layoutFirst) await notify(page);
      else await page.evaluate(() => refreshWorkspace(true));
      await active(page, secondPane);
      state.tasks = moved;
    } finally {
      reply.resolve();
    }
    await page.locator("#terminal-organizer").waitFor({ state: "hidden" });
    await active(page, secondPane);
    await viewer.evaluate(() => refreshWorkspace(true));
    await notify(viewer);
    for (const client of [page, viewer]) {
      await client.locator('#task-tabs [aria-current]').filter({ hasText: "After move" }).waitFor();
    }
    await active(viewer, spawnedPane);
    await organize(viewer);
    await viewer.click("#task-return");
    await active(viewer, secondPane);
    assert.deepEqual(errors, []);
  });
}

test("move a running shell to a workspace on this machine", async (t) => {
  const destination = crypto.randomUUID();
  const { page, calls, errors } = await start(t, userWorkspace, async (page, state) => {
    await page.setViewportSize({ width: 1400, height: 900 });
    state.tasks = empty();
    const target = { ...userWorkspace, name: "Other", id: destination, panes: [] };
    state.workspaces = [state.workspace, target];
    state.moveShell = ({ pane_id }) => {
      const pane = state.workspace.panes.find(({ id }) => id === pane_id);
      state.workspace = { ...state.workspace, panes: state.workspace.panes.filter((item) => item !== pane) };
      state.workspaces = [state.workspace, { ...target, panes: [{ ...pane, workspace_id: destination }] }];
      state.tasks = { ...state.tasks, revision: 2 };
      return { tasks: state.tasks, trees: {} };
    };
  });
  await organize(page);
  await select(page, secondPane);
  assert(await page.locator("#task-transfer").isHidden());
  await select(page, fixture.pane);
  await page.selectOption("#task-workspace", destination);
  await page.click("#task-transfer");
  await active(page, secondPane);
  const moves = calls.filter(({ request }) => request.action === "terminal.move_pane");
  assert.equal(moves.length, 1);
  assert.deepEqual(moves[0].request, { action: "terminal.move_pane", workspace_id: fixture.workspace,
    pane_id: fixture.pane, revision: 1, destination, destination_revision: 1 });
  assert.deepEqual(errors, []);
});

test("terminal labels filter live and finished records without relaunch", async (t) => {
  const { page, state, calls, errors } = await start(t, userWorkspace, async (_page, state) => {
    state.tasks = empty();
    state.records = { revision: 1, labels: {}, finished: [
      { pane_id: secondPane, role: "runner", code: 4, kept: false, labels: ["Regression"] },
    ] };
  });
  await organize(page);
  await page.fill("#task-labels", "Build, Local");
  await page.click("#task-save-labels");
  await poll(() => state.records.labels[fixture.pane]?.length === 2);
  await organize(page);
  await page.locator("#terminal-records").waitFor();
  await page.fill("#task-search", "local");
  assert.equal(await page.locator("#task-panes option").count(), 1);
  await page.fill("#task-search", "regression");
  assert.equal(await page.locator("#task-panes option").count(), 0);
  assert.equal(await page.inputValue("#task-record-labels"), "Regression");
  await page.fill("#task-record-labels", "Verified, Archived");
  await page.click("#task-save-record-labels");
  await poll(() => state.records.finished[0].labels[0] === "Verified");
  assert.deepEqual(state.records.labels[fixture.pane], ["Build", "Local"]);
  await organize(page);
  await page.fill("#task-search", "archived");
  await page.click("#task-retain");
  await poll(() => state.records.finished[0].kept);
  await organize(page);
  await page.getByRole("button", { name: "Release record" }).click();
  await poll(() => !state.records.finished[0].kept);
  await organize(page);
  await page.click("#task-forget");
  await poll(() => state.records.finished.length === 0);
  assert(!calls.some(({ request }) => ["terminal.close", "terminal.spawn", "recovery.open"].includes(request.action)));
  assert.deepEqual(errors, []);
});

for (const recordsFirst of [true, false]) {
  test("organizer keeps Peek and draft name with " + (recordsFirst ? "records" : "snapshot") + " first", async (t) => {
    const records = Promise.withResolvers();
    const snapshot = Promise.withResolvers();
    const { page, errors } = await start(t, userWorkspace, async (_page, state) => {
      state.tasks = { ...empty(), names: { [fixture.pane]: "Original", [secondPane]: "Other" } };
      state.records = { revision: 1, labels: { [fixture.pane]: ["Build"] }, finished: [] };
      state.terminalTail = (id) => ["Only " + id];
      state.beforeActionReply = ({ action }) => {
        if (action === "terminal.records") return records.promise;
        if (action === "terminal.snapshot") return snapshot.promise;
      };
    });
    const preview = page.locator("#task-preview");
    const ready = () => preview.filter({ hasText: "Only " + fixture.pane }).waitFor();
    try {
      await organize(page);
      await page.fill("#task-label", "Draft");
      await page.click("#task-peek");
      await preview.waitFor();
      if (!recordsFirst) {
        snapshot.resolve();
        await ready();
      }
      records.resolve();
      await page.locator("#terminal-records").waitFor();
      assert.equal(await page.inputValue("#task-labels"), "Build");
      assert.equal(await page.inputValue("#task-label"), "Draft");
      snapshot.resolve();
      await ready();
    } finally {
      records.resolve();
      snapshot.resolve();
    }
    await page.click("#terminal-organizer [data-close]");
    await organize(page);
    assert(await preview.isHidden());
    assert.equal(await page.inputValue("#task-label"), "Original");
    await page.fill("#task-label", "Another draft");
    await page.click("#task-peek");
    await ready();
    await select(page, secondPane);
    assert(await preview.isHidden());
    assert.equal(await page.inputValue("#task-label"), "Other");
    assert.deepEqual(errors, []);
  });
}

test("terminal addresses peek by live identity and ignore stale or disconnected targets", async (t) => {
  const { row } = require("./fixture.cjs");
  const address = "daedalus://peek/" + fixture.cursor.epoch + "/" + fixture.workspace + "/" + secondPane;
  const stale = address.replace(fixture.cursor.epoch, replacementPane);
  const other = address.replace(fixture.workspace, installerPane);
  const { page, calls, errors } = await start(t, {
    ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })),
  }, async (page, state) => {
    await page.setViewportSize({ width: 1400, height: 900 });
    await page.addInitScript(() => {
      Object.defineProperty(navigator, "clipboard", { value: { writeText: (s) => { window.copied = s; } } });
    });
    state.tasks = empty();
    state.records = { revision: 1, labels: {}, finished: [] };
    state.copyRows = [{ ...row(address.slice(0, 60), 0, 12), wraps: true },
      row(address.slice(60), 1, 13), row(stale, 2, 14), row(other, 3, 15)];
    state.terminalTail = (id) => ["Only " + id];
  });
  const link = (url) => page.locator('a[data-peek-address="' + url + '"]').first();
  await page.waitForSelector("#organize-terminals:enabled");
  await link(stale).click();
  await link(other).click();
  await page.evaluate(() => {
    const empty = document.getElementById("empty-state");
    const kind = empty.dataset.kind;
    empty.dataset.kind = "unavailable";
    document.querySelector("a[data-peek-address]").click();
    empty.dataset.kind = kind;
  });
  assert.equal(await page.locator("#terminal-organizer").isVisible(), false);
  assert(!calls.some(({ request }) => request.action === "terminal.snapshot"));
  await link(address).click();
  await page.getByText("Only " + secondPane).waitFor();
  await active(page, fixture.pane);
  await page.click("#task-copy-address");
  assert.equal(await page.evaluate(() => window.copied), address);
  assert(!calls.some(({ request }) => request.action === "terminal.input"));
  assert.deepEqual(errors, []);
});

test("task shell depth limit blocks launch even when zoomed", async (t) => {
  const ids = [fixture.pane, ...Array.from({ length: 16 }, () => crypto.randomUUID())];
  const tab = task(ids);
  const tree = ids.map((leaf) => ({ leaf })).reduceRight((second, first) =>
    ({ split: { axis: "horizontal", ratio: 50, first, second } }));
  const { page, calls, errors } = await start(t,
    { ...userWorkspace, panes: ids.map((id) => ({ ...userWorkspace.panes[0], id })) }, async (page, state) => {
      await page.setViewportSize({ width: 1400, height: 900 });
      state.tasks = { ...empty(), tabs: [tab] };
      state.trees = { [tab.id]: tree };
    });
  await page.locator("#terminal-layout[data-tree] .tree-divider").first().waitFor();
  await page.getByTestId("terminal-" + ids.at(-1)).click();
  await active(page, ids.at(-1));
  for (const zoomed of [false, true]) {
    if (zoomed) await page.click("#toggle-split");
    await page.click("#task-shell");
    await page.click("#start-terminal");
    await page.locator("#pane-status").filter({ hasText: "Flatten" }).waitFor();
    assert(!calls.some(({ request }) => request.action === "terminal.new_shell"));
    await page.keyboard.press("Escape");
  }
  assert.deepEqual(errors, []);
});
