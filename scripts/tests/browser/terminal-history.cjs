const assert = require("node:assert/strict");
const { join } = require("node:path");
const { test } = require("node:test");
const { captureScreenshot, screenshotPath } = require("../docs-screenshot.cjs");
const { afterBrowserReply, delta, fixture, fixtureAgentOutput, poll, recordFixtureActivity, row, secondPane, snapshot, spawnedPane, start, userWorkspace } = require("./fixture.cjs");

test("terminal search moves between history and live rows without sending input", async (t) => {
  const { page, calls, state } = await start(t);
  await page.setViewportSize({ width: 1440, height: 900 });
  state.sendDelta = true;
  const find = page.getByRole("button", { name: "Find", exact: true });
  assert.equal((await find.boundingBox()).height, 29);
  const addAgent = page.getByRole("button", { name: "Add agent", exact: true });
  assert.equal((await addAgent.boundingBox()).height, 29);
  assert(await addAgent.locator("span").evaluate((node) =>
    getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/add.svg")));
  await find.click();
  const query = page.getByLabel("Find terminal text");
  assert.equal((await query.boundingBox()).height, 34);
  assert(await query.evaluate((node) => {
    const style = getComputedStyle(node);
    return node === document.activeElement && style.outlineStyle === "none"
      && style.boxShadow === getComputedStyle(node.form.querySelector("#search-result")).color + " 0px -2px 0px 0px inset";
  }));
  for (const [name, icon] of [["Search terminal", "search"], ["Previous match", "chevron-up"], ["Next match", "chevron-down"]]) {
    const control = page.getByRole("button", { name, exact: true });
    assert.equal((await control.boundingBox()).height, 29);
    const mask = await control.evaluate((node) => getComputedStyle(node, "::before").maskImage);
    assert(mask.includes(`/workbench-icons/${icon}.svg`));
    assert((await page.request.get(new URL(`/workbench-icons/${icon}.svg`, page.url()).href)).ok());
  }
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.setViewportSize({ width: 900, height: 720 });
  }
  await query.fill("earlier");
  await query.press("F4");
  assert(await page.getByLabel("Match case").isChecked());
  await query.press("Enter");
  await page.getByTestId("terminal-output").getByText("Earlier row", { exact: false }).waitFor();
  await query.press("Enter");
  assert.equal(await page.getByRole("button", { name: "Next match" }).innerText(), "");
  await page.getByTestId("terminal-output").getByText("Delta arrived", { exact: false }).waitFor();
  const position = page.locator("#search-position");
  await position.getByText("(2/2)", { exact: true }).waitFor();
  const activeMatch = page.getByTestId("terminal-output").locator(".terminal-match-active");
  const matchContrast = () => activeMatch.evaluate((node) => {
    const canvas = document.createElement("canvas");
    canvas.width = 2;
    canvas.height = 1;
    const sample = canvas.getContext("2d", { willReadFrequently: true });
    const style = getComputedStyle(node);
    sample.fillStyle = getComputedStyle(node.closest(".terminal-viewport")).backgroundColor;
    sample.fillRect(0, 0, 1, 1);
    sample.fillStyle = style.backgroundImage.match(/color\(srgb [^)]+\)/)[0];
    sample.fillRect(0, 0, 1, 1);
    sample.fillStyle = style.color;
    sample.fillRect(1, 0, 1, 1);
    const luminanceAt = (x) => {
      const channels = [...sample.getImageData(x, 0, 1, 1).data].slice(0, 3).map((channel) => {
        const value = channel / 255;
        return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
      });
      return 0.2126 * channels[0] + 0.7152 * channels[1] + 0.0722 * channels[2];
    };
    const text = luminanceAt(1);
    const background = luminanceAt(0);
    return (Math.max(text, background) + 0.05) / (Math.min(text, background) + 0.05);
  });
  for (const scheme of ["light", "dark"]) {
    await page.emulateMedia({ colorScheme: scheme });
    await page.waitForFunction((theme) => document.documentElement.dataset.theme === theme, scheme);
    const ratio = await matchContrast();
    assert(ratio >= 4.5, `active Find matches in ${scheme} have ${ratio.toFixed(2)}:1 text contrast`);
  }
  const screenshot = screenshotPath("browser-terminal-find.png");
  if (screenshot) await captureScreenshot(page, page, { path: screenshot });
  assert(await position.evaluate((node) =>
    node.scrollWidth <= node.clientWidth && node.getAttribute("aria-hidden") === "true"));
  assert.match(await page.getByRole("status").filter({ hasText: "2 of 2" }).textContent(), /row \d+.*2 of 2/);
  await query.press("Shift+Enter");
  await page.getByTestId("terminal-output").getByText("Earlier row", { exact: false }).waitFor();
  await position.getByText("(1/2)", { exact: true }).waitFor();
  assert(await query.evaluate((node) => node === document.activeElement));
  const searches = calls.filter(({ request }) => request.action === "terminal.search");
  assert.equal(searches.length, 1);
  assert.equal(searches[0].request.case_sensitive, true);
  assert(!calls.some(({ request }) => ["terminal.input", "terminal.send_bytes", "terminal.paste"].includes(request.action)));
  const history = calls.find(({ request }) => request.action === "terminal.scrollback");
  assert(history.request.offset_from_bottom > 0 && history.request.count <= 200);
  await page.setViewportSize({ width: 320, height: 720 });
  assert(await position.isHidden());
  assert(await page.locator("#search-result").evaluate((node) => node.clientWidth > 100 && node.scrollWidth <= node.clientWidth));
  await page.route("**/api/v2/actions/terminal.search", async (route) => {
    const response = await route.fetch();
    const body = await response.json();
    body.result.value.SearchMatches.matches = [];
    await route.fulfill({ response, json: body });
  });
  await query.fill("not found");
  await query.press("Enter");
  await page.getByText("No matching terminal text.", { exact: true }).waitFor();
  await page.setViewportSize({ width: 1440, height: 900 });
  await position.getByText("No matches", { exact: true }).waitFor();
});

for (const [heldAction, change] of [["terminal.search", "query"], ["terminal.search", "case"],
  ["terminal.scrollback", "Escape"], ["terminal.scrollback", "query"]]) {
  test(`Find ignores a held ${heldAction} reply after changing ${change}`, async (t) => {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    let awaiting = false;
    const { page, calls } = await start(t, userWorkspace, async (page) => {
      await page.route(`**/api/v2/actions/${heldAction}`, async (route) => {
        const response = await route.fetch();
        awaiting = true;
        await held;
        await route.fulfill({ response });
      });
    });
    const output = page.getByTestId("terminal-output");
    await output.getByText("Initial text").waitFor();
    await page.getByRole("button", { name: "Find", exact: true }).click();
    const query = page.getByLabel("Find terminal text");
    await query.fill("Earlier");
    await page.getByRole("button", { name: "Search terminal" }).click();
    await poll(() => awaiting);
    if (change === "query") await query.fill("Replacement");
    else if (change === "case") await page.getByLabel("Match case").check();
    else await query.press("Escape");
    const pending = page.waitForResponse((response) => response.url().endsWith(`/${heldAction}`));
    release();
    await afterBrowserReply(page, await pending);
    if (heldAction === "terminal.search") assert(!calls.some(({ request }) => request.action === "terminal.scrollback"));
    assert.equal(await output.getByText("Initial text").count(), 1);
    assert.equal(await output.locator(".terminal-match").count(), 0);
    assert.equal(await page.locator("#search-result").textContent(), "");
  });
}

test("a Find result in live output returns keyboard focus when Live output hides", async (t) => {
  let release;
  let received = false;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    state.tallTerminal = { rows: 4, scrollback: 114, match: 116 };
    await page.route("**/api/v2/actions/terminal.search", async (route) => {
      const response = await route.fetch();
      received = true;
      await held;
      await route.fulfill({ response });
    }, { times: 1 });
  });
  const output = page.getByTestId("terminal-output");
  await output.getByText("Needle", { exact: true }).waitFor();
  const older = page.getByRole("button", { name: "Older output", exact: true });
  const live = page.getByRole("button", { name: "Live output", exact: true });
  await older.press("Enter");
  await live.waitFor();
  await output.getByText("Row 113", { exact: true }).waitFor();
  await page.getByRole("button", { name: "Find", exact: true }).press("Enter");
  const query = page.getByRole("searchbox", { name: "Find terminal text" });
  await query.fill("Needle");
  await query.press("Enter");
  await poll(() => received);
  for (let hop = 0; hop < 12 && !await live.evaluate((node) => node === document.activeElement); hop++) {
    await page.keyboard.press("Shift+Tab");
  }
  assert(await live.evaluate((node) => node === document.activeElement && node.matches(":focus-visible")));
  release();
  await output.locator(".terminal-match").getByText("Needle", { exact: true }).waitFor();
  await live.waitFor({ state: "hidden" });
  assert(await older.evaluate((node) => node === document.activeElement));
  assert(!calls.some(({ request }) => request.action === "terminal.send_bytes"));
});

test("editing Find leaves a pending manual history page active", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let awaiting = false;
  const { page } = await start(t, userWorkspace, async (page) => {
    await page.route("**/api/v2/actions/terminal.scrollback", async (route) => {
      const response = await route.fetch();
      awaiting = true;
      await held;
      await route.fulfill({ response });
    });
  });
  await page.getByRole("button", { name: "Find", exact: true }).click();
  await page.getByRole("button", { name: "Older output" }).click();
  await poll(() => awaiting);
  await page.getByLabel("Find terminal text").fill("Replacement");
  release();
  await page.getByTestId("terminal-output").getByText("Earlier row").waitFor();
});

test("a held Find reply cannot replace a newer manual history page", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let awaiting = false;
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    state.tallTerminal = { rows: 400, scrollback: 350, match: 240 };
    await page.route("**/api/v2/actions/terminal.search", async (route) => {
      const response = await route.fetch();
      awaiting = true;
      await held;
      await route.fulfill({ response });
    });
  });
  await page.getByRole("button", { name: "Find", exact: true }).click();
  await page.getByLabel("Find terminal text").fill("Needle");
  await page.getByRole("button", { name: "Search terminal" }).click();
  await poll(() => awaiting);
  await page.getByRole("button", { name: "Older output" }).click();
  const output = page.getByTestId("terminal-output");
  await output.getByText("Row 350", { exact: true }).waitFor({ state: "attached" });
  const reply = page.waitForResponse((response) => response.url().endsWith("/terminal.search"));
  release();
  await afterBrowserReply(page, await reply);
  assert.deepEqual(calls.filter(({ request }) => request.action === "terminal.scrollback")
    .map(({ request }) => request.offset_from_bottom), [200]);
  assert.equal(await output.getByText("Row 350", { exact: true }).count(), 1);
  assert.equal(await page.locator("#search-result").textContent(), "");
});

test("Find highlights every row of a wrapped result and counts it once", async (t) => {
  let includeOther = false;
  const { page } = await start(t, userWorkspace, async (page) => {
    await page.route("**/api/v2/actions/terminal.search", async (route) => {
      const response = await route.fetch();
      const body = await response.json();
      body.result.value.SearchMatches.matches = [{ abs_row: 12, start_col: 8, end_col: 12,
        continuations: [{ abs_row: 13, start_col: 0, end_col: 8 }] }];
      if (includeOther) body.result.value.SearchMatches.matches.push({ abs_row: 12, start_col: 0, end_col: 7 });
      await route.fulfill({ response, json: body });
    });
  });
  await page.getByTestId("terminal-output").getByText("Initial text").waitFor();
  await page.getByRole("button", { name: "Find", exact: true }).click();
  await page.getByLabel("Find terminal text").fill("textRendered");
  await page.getByRole("button", { name: "Search terminal" }).click();
  await page.locator("#search-result").getByText("1 match · row 13").waitFor();
  assert.deepEqual(await page.getByTestId("terminal-output").locator(".terminal-match").allTextContents(), ["text", "Rendered"]);
  assert(await page.getByRole("button", { name: "Next match" }).isDisabled());
  includeOther = true;
  await page.getByRole("button", { name: "Search terminal" }).click();
  await page.locator("#search-result").getByText(/2 matches.*1 of 2/).waitFor();
  const output = page.getByTestId("terminal-output");
  assert.deepEqual(await output.locator(".terminal-match-active").allTextContents(), ["text", "Rendered"]);
  assert.equal((await output.locator(".terminal-match:not(.terminal-match-active)").allTextContents()).join(""), "Initial");
  await page.getByRole("button", { name: "Next match" }).click();
  assert.equal((await output.locator(".terminal-match-active").allTextContents()).join(""), "Initial");
});

test("passive Split keeps focus as its link moves and falls back only when the link disappears", async (t) => {
  let step = 0;
  const href = "https://example.test/document";
  const docs = (index) => ({ ...row("Docs", index, 13), links: [{ start: 0, end: 4, url: href }] });
  const { page } = await start(t, userWorkspace, async (page) => {
    await page.route("**/api/v2/actions/terminal.updates", async (route) => {
      const request = route.request().postDataJSON().request;
      const response = await route.fetch();
      if (request.pane_id !== secondPane) return route.fulfill({ response });
      const body = await response.json();
      if (request.after == null) {
        body.result.value.snapshot.rows_data[1] = docs(1);
      } else if (step > 0 && request.after === snapshot.seq) {
        body.result.value.deltas = [{ ...delta, dirty_rows: [row("Changed passive row", 0, 12)] }];
      } else if (step > 1 && request.after === delta.seq) {
        body.result.value.deltas = [{ ...delta, seq: delta.seq + 1, dirty_rows: [
          docs(0), { ...row("Same URL", 1, 14), links: [{ start: 0, end: 8, url: href }] },
          row("Scrolled row", 2, 15), row("New bottom row", 3, 16),
        ] }];
      } else if (step > 2 && request.after === delta.seq + 1) {
        body.result.value.deltas = [{ ...delta, seq: delta.seq + 2, dirty_rows: [row("Link removed", 0, 13)] }];
      }
      await route.fulfill({ response, json: body });
    });
  });
  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  const passive = page.getByRole("region", { name: "Runner terminal" }).locator("pre");
  const link = passive.getByRole("link", { name: "Docs" });
  await link.focus();
  const focused = await link.elementHandle();
  step = 1;
  await passive.getByText("Changed passive row").waitFor();
  assert(await focused.evaluate((node) => node === document.activeElement && node.isConnected));
  step = 2;
  await passive.getByRole("link", { name: "Same URL" }).waitFor();
  assert(await link.evaluate((node) => node === document.activeElement));
  assert(!(await focused.evaluate((node) => node.isConnected)));
  step = 3;
  await passive.getByText("Link removed").waitFor();
  assert(await passive.evaluate((node) => node === document.activeElement));
});

test("HTTPS PNG links in focused and split terminal output open in the browser", async (t) => {
  const href = "https://example.test/build-duration.png";
  const { page, calls, errors } = await start(t, userWorkspace, async (page) => {
    await page.context().route(href, (route) => route.fulfill({ body: "External image fixture" }));
    await page.route("**/api/v2/actions/terminal.updates", async (route) => {
      const request = route.request().postDataJSON().request;
      const response = await route.fetch();
      if (request.after != null) return route.fulfill({ response });
      const body = await response.json();
      body.result.value.snapshot.rows_data[1] = {
        ...row("Build chart", 1, 13),
        links: [{ start: 0, end: 11, url: href }],
      };
      await route.fulfill({ response, json: body });
    });
  });

  const openLink = async (link, activate) => {
    const [popup] = await Promise.all([page.waitForEvent("popup"), activate(link)]);
    try {
      assert.equal(popup.url(), href);
      assert.equal(await popup.evaluate(() => window.opener), null);
    } finally {
      await popup.close();
    }
  };
  await openLink(page.getByTestId("terminal-output").getByRole("link", { name: "Build chart" }),
    (link) => link.press("Enter"));
  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  await openLink(page.getByRole("region", { name: "Runner terminal" }).getByRole("link", { name: "Build chart" }),
    (link) => link.click());
  assert(!calls.some(({ request }) => request.action === "terminal.preview_image"));
  assert.deepEqual(errors, []);
});

test("plain URLs wrapped across terminal rows are clickable in Focus and Split", async (t) => {
  const href = "https://example.test/a_(b)";
  const { page } = await start(t, userWorkspace, async (page) => {
    await page.route("**/api/v2/actions/terminal.updates", async (route) => {
      const request = route.request().postDataJSON().request;
      const response = await route.fetch();
      if (request.after != null) return route.fulfill({ response });
      const body = await response.json();
      const current = body.result.value.snapshot;
      current.terminal_modes.mouse = "Off";
      current.rows_data.splice(0, 3,
        { ...row("作: (https://", 0, 12), wraps: true, wrap_column: 13 },
        row("example.test/a_(b)), rest", 1, 13),
        { ...row("https://visible.test/path", 2, 14),
          links: [{ start: 0, end: 25, url: "https://actual.test/" }] },
      );
      await route.fulfill({ response, json: body });
    });
  });
  const inspect = async (terminal) => {
    const tail = terminal.getByRole("link", { name: "example.test/a_(b)", exact: true });
    await tail.waitFor({ state: "attached" });
    assert.equal(await tail.getAttribute("href"), href);
    assert.equal(await terminal.getByRole("link", { name: "https://", exact: true }).getAttribute("href"), href);
    assert.equal(await terminal.getByRole("link", { name: "https://visible.test/path", exact: true }).getAttribute("href"),
      "https://actual.test/");
  };
  const output = page.getByTestId("terminal-output");
  await inspect(output);
  const tail = await output.getByRole("link", { name: "example.test/a_(b)", exact: true }).boundingBox();
  await page.mouse.move(tail.x + 3, tail.y + tail.height / 2);
  await page.mouse.down();
  await page.mouse.move(tail.x + tail.width - 3, tail.y + tail.height / 2, { steps: 6 });
  await page.mouse.up();
  assert.match(await output.evaluate(() => getSelection().toString()), /example\.test/);
  await output.evaluate(() => getSelection().removeAllRanges());
  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  await inspect(page.getByRole("region", { name: "Runner terminal" }));
});

for (const role of ["agent", "service", "runner"]) {
  test(`compact Split Find keeps ${role} output visible without overlapping other panes`, async (t) => {
    const service = { ...userWorkspace.panes[1], role: "service", id: spawnedPane };
    const workspace = { ...userWorkspace, panes: [userWorkspace.panes[0], service, userWorkspace.panes[1]] };
    const { page, state } = await start(t, workspace, undefined, { hasTouch: true, ignoreDefaultArgs: ["--hide-scrollbars"] });
    await page.setViewportSize({ width: 320, height: 640 });
    await page.getByRole("button", { name: "Split terminals", exact: true }).click();
    await page.locator(`#terminals button[data-role="${role}"]`).click();
    const split = page.locator("#terminal-layout");
    assert.equal(await split.getAttribute("data-active-role"), role);
    const railHeight = () => page.locator("#workspace-rail").evaluate((rail) => rail.clientHeight);
    const baselineRail = await railHeight();
    const initialHeight = (await split.boundingBox()).height;
    await page.getByRole("button", { name: "Find", exact: true }).click();
    const query = page.getByLabel("Find terminal text");
    await query.fill("earlier");
    await query.press("Enter");
    await page.locator("#search-result").getByText(/matches/).waitFor();
    const check = async () => {
      assert(await split.evaluate(() => {
        const active = document.getElementById("terminal-area");
        const viewport = document.getElementById("terminal-viewport");
        const footer = active.querySelector("footer");
        const style = getComputedStyle(viewport);
        const content = viewport.clientHeight - parseFloat(style.paddingTop) - parseFloat(style.paddingBottom);
        return content + 1 >= parseFloat(style.lineHeight) &&
          footer.getBoundingClientRect().bottom <= active.getBoundingClientRect().bottom + 1;
      }), "one full output row and the footer fit inside the active pane");
      assert.equal(await railHeight(), baselineRail);
    };
    await check();
    if (role === "service") {
      const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
      if (capture) await page.screenshot({ path: join(capture, "browser-phone-split-find.png") });
      for (const [label, field, movement] of [["Agent height", "upper", -44], ["Runner divider", "lower", 44]]) {
        const divider = page.getByRole("separator", { name: label });
        await divider.scrollIntoViewIfNeeded();
        const before = await divider.boundingBox();
        const initialRatio = Number(await divider.getAttribute("aria-valuenow"));
        await page.mouse.move(before.x + before.width / 2, before.y + before.height / 2);
        await page.mouse.down();
        await page.mouse.move(before.x + before.width / 2, before.y + before.height / 2 + movement, { steps: 4 });
        const savedRatio = Number(await divider.getAttribute("aria-valuenow"));
        const after = await divider.boundingBox();
        await page.mouse.up();
        assert.notEqual(savedRatio, initialRatio);
        assert(Math.abs(after.y - before.y) > 4, `${label} visibly moves`);
        await poll(() => state.settings.document.layout.splits?.[field] === Math.round(savedRatio * 10));
        await check();
      }
    }
    await page.evaluate(async () => {
      document.documentElement.style.setProperty("--terminal-font-size", "32px");
      // Let the split layout's ResizeObserver apply the new terminal measurement.
      await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    });
    await check();
    await query.press("Escape");
    await query.waitFor({ state: "hidden" });
    assert.equal((await split.boundingBox()).height, initialHeight);
    await check();
  });
}

test("a healthy passive Split card keeps refreshing during another card's held read", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const service = { ...userWorkspace.panes[0], role: "service", id: spawnedPane };
  const { page, state } = await start(t, { ...userWorkspace, panes: [...userWorkspace.panes, service] });
  let pending = false;
  await page.route("**/api/v2/actions/terminal.updates", async (route) => {
    const request = route.request().postDataJSON().request;
    if (pending || request.pane_id !== secondPane) return route.continue();
    pending = true;
    const response = await route.fetch();
    await held;
    await route.fulfill({ response });
  });
  try {
    await page.getByRole("button", { name: "Split terminals", exact: true }).click();
    const healthy = page.getByRole("region", { name: "Service terminal" });
    await healthy.getByText("Started runner output").waitFor();
    await poll(() => pending);
    state.sendDelta = true;
    await healthy.getByText("Delta arrived").waitFor();
    assert.equal(await page.getByRole("region", { name: "Runner terminal" }).getByText("Loading terminal…").count(), 1);
  } finally {
    release();
    await page.unrouteAll({ behavior: "wait" });
  }
});

test("browser history pages and scrolls without gaps in a tall terminal", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.tallTerminal = { rows: 240, scrollback: 600 };
  });
  const output = page.getByTestId("terminal-output");
  await output.getByText("Row 600", { exact: true }).waitFor({ state: "attached" });
  const history = () => calls.filter(({ request }) => request.action === "terminal.scrollback").map(({ request }) => request);

  await page.getByRole("button", { name: "Older output" }).click();
  await poll(() => history().length === 1);
  assert.deepEqual([history()[0].offset_from_bottom, history()[0].count], [200, 200]);
  await output.getByText("Row 440", { exact: true }).waitFor({ state: "attached" });
  await output.getByText("Row 639", { exact: true }).waitFor({ state: "attached" });

  await page.getByRole("textbox", { name: "Interactive terminal" }).press("Shift+PageUp");
  await poll(() => history().length === 2);
  assert.deepEqual([history()[1].offset_from_bottom, history()[1].count], [400, 200]);
  await output.getByText("Row 240", { exact: true }).waitFor({ state: "attached" });
  await output.getByText("Row 439", { exact: true }).waitFor({ state: "attached" });

  const viewport = page.locator("#terminal-viewport");
  await viewport.evaluate((node) => { node.scrollTop = 0; });
  await viewport.dispatchEvent("wheel", { deltaY: -8000, deltaMode: 0, cancelable: true });
  await poll(() => history().length === 3);
  assert.deepEqual([history()[2].offset_from_bottom, history()[2].count], [600, 200]);
  await output.getByText("Row 40", { exact: true }).waitFor({ state: "attached" });
  await output.getByText("Row 239", { exact: true }).waitFor({ state: "attached" });
});

test("browser follows short scrollback pages after a terminal resize", async (t) => {
  const { page, state, calls } = await start(t, userWorkspace, (_, state) => {
    state.tallTerminal = { rows: 8, scrollback: 12 };
  });
  const output = page.getByTestId("terminal-output");
  await output.getByText("Row 19", { exact: true }).waitFor();
  // The daemon has resized, but the client has yet to receive that terminal update.
  state.historyPageWindow = { rows: 4, scrollback: 16, maxRows: 3 };
  const older = page.getByRole("button", { name: "Older output" });
  const input = page.getByRole("textbox", { name: "Interactive terminal" });
  const viewport = page.locator("#terminal-viewport");
  const wheelOlder = async (deltaY) => {
    await viewport.evaluate((node) => { node.scrollTop = 0; });
    await viewport.dispatchEvent("wheel", { deltaY, deltaMode: 0, cancelable: true });
  };
  const reads = () => calls.filter(({ request }) => request.action === "terminal.scrollback")
    .map(({ request }) => request);
  const expectPage = async (offset, start) => {
    await page.locator("#terminal-history").getByText("[SCROLL -" + offset + "]", { exact: true }).waitFor();
    assert.deepEqual(await output.locator(".terminal-row").allTextContents(),
      [start, start + 1, start + 2].map((row) => "Row " + row));
  };
  await older.click();
  await expectPage(8, 9);
  state.tallTerminal = { rows: 4, scrollback: 16, resizeSeq: snapshot.seq + 1 };
  await page.waitForFunction(() => terminal.grid?.rows === 4);
  await input.press("Shift+PageUp");
  await expectPage(11, 6);
  await wheelOlder(-8000);
  await expectPage(14, 3);
  await input.press("Shift+PageUp");
  await expectPage(17, 0);
  assert(await older.isDisabled());
  await input.press("Shift+PageDown");
  await expectPage(14, 3);
  await wheelOlder(-1);
  await expectPage(15, 2);
  for (const [offset, start] of [[12, 5], [9, 8], [6, 11], [3, 14]]) {
    await input.press("Shift+PageDown");
    await expectPage(offset, start);
  }
  await input.press("Shift+PageDown");
  await page.locator("#terminal-history").waitFor({ state: "hidden" });
  await output.getByText("Row 19", { exact: true }).waitFor();
  assert.deepEqual(reads().map(({ offset_from_bottom }) => offset_from_bottom), [8, 11, 14, 17, 14, 15, 12, 9, 6, 3]);
  assert(reads().every(({ count }) => count === 8));
});

test("browser history displays the offset clamped by the daemon", async (t) => {
  const { page, state } = await start(t, userWorkspace, (_, state) => {
    state.tallTerminal = { rows: 8, scrollback: 12 };
  });
  const output = page.getByTestId("terminal-output");
  await output.getByText("Row 19", { exact: true }).waitFor();
  state.historyPageWindow = { rows: 4, scrollback: 4, maxRows: 3 };
  const older = page.getByRole("button", { name: "Older output" });
  await older.click();
  await output.getByText("Row 0", { exact: true }).waitFor();
  assert.deepEqual(await output.locator(".terminal-row").allTextContents(), ["Row 0", "Row 1", "Row 2"]);
  assert.equal(await page.locator("#terminal-history").textContent(), "[SCROLL -5]");
  assert(await older.isDisabled());
});

test("browser wheel gestures stop at adjacent short scrollback pages", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.tallTerminal = { rows: 120, scrollback: 300 };
    state.historyPageWindow = { ...state.tallTerminal, maxRows: 64 };
  });
  const output = page.getByTestId("terminal-output");
  await output.getByText("Row 300", { exact: true }).waitFor({ state: "attached" });
  const viewport = page.locator("#terminal-viewport");
  const wheel = async (deltaY) => {
    await viewport.evaluate((node, older) => { node.scrollTop = older ? 0 : node.scrollHeight; }, deltaY < 0);
    await viewport.dispatchEvent("wheel", { deltaY, deltaMode: 1, cancelable: true });
  };
  const expectPage = async (offset, start, end) => {
    await page.locator("#terminal-history").getByText("[SCROLL -" + offset + "]", { exact: true }).waitFor();
    const rows = output.locator(".terminal-row");
    assert.equal(await rows.first().textContent(), "Row " + start);
    assert.equal(await rows.last().textContent(), "Row " + end);
  };
  await page.getByRole("button", { name: "Older output" }).click();
  await expectPage(120, 236, 299);
  await wheel(-70);
  await expectPage(184, 172, 235);
  await wheel(70);
  await expectPage(120, 236, 299);
  await wheel(-1);
  await expectPage(121, 235, 298);
  await wheel(-1.25);
  const offsets = () => calls.filter(({ request }) => request.action === "terminal.scrollback")
    .map(({ request }) => request.offset_from_bottom);
  await poll(() => offsets().length === 5);
  assert.deepEqual(offsets(), [120, 184, 120, 121, 123]);
  await expectPage(123, 233, 296);
});

for (const transition of ["Live output", "terminal input", "Shift+End"]) {
  test(`${transition} reveals the cursor when returning from a tall terminal's history`, async (t) => {
    const { page, calls } = await start(t, userWorkspace, (_, state) => {
      state.tallTerminal = { rows: 100, scrollback: 200, cursorRow: 98 };
    });
    await page.setViewportSize({ width: 1200, height: 760 });
    const output = page.getByTestId("terminal-output");
    const cursor = output.locator(".terminal-cursor");
    await cursor.waitFor({ state: "attached" });
    const viewport = page.locator("#terminal-viewport");
    await viewport.evaluate((node) => {
      node.style.flex = "0 0 300px";
      node.style.overflowAnchor = "none";
      node.scrollTop = 0;
    });
    assert(await cursor.evaluate((node) => node.getBoundingClientRect().top >
      document.getElementById("terminal-viewport").getBoundingClientRect().bottom));
    const scrollPosition = page.locator(".terminal-header").getByRole("status");
    await page.getByRole("button", { name: "Older output" }).click();
    await scrollPosition.getByText(/^\[SCROLL -\d+\]$/).waitFor();
    await viewport.evaluate((node) => { node.scrollTop = 0; });
    if (transition === "Live output") await page.getByRole("button", { name: transition }).click();
    else if (transition === "Shift+End") {
      await page.getByRole("textbox", { name: "Interactive terminal" }).press("Shift+End");
      await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
      assert(!calls.some(({ request }) => request.action === "terminal.send_bytes"));
    } else {
      await page.getByRole("textbox", { name: "Interactive terminal" }).press("a");
      await poll(() => calls.some(({ request }) => request.action === "terminal.input"));
    }
    await cursor.waitFor({ state: "attached" });
    await scrollPosition.waitFor({ state: "hidden" });
    await page.waitForFunction(() => {
      const node = document.querySelector("#screen .terminal-cursor");
      if (!node) return false;
      const view = document.getElementById("terminal-viewport");
      const top = view.getBoundingClientRect().top + view.clientTop;
      const cursorBounds = node.getBoundingClientRect();
      return cursorBounds.top >= top - 1 && cursorBounds.bottom <= top + view.clientHeight + 1;
    });
    await viewport.evaluate((node) => { node.scrollTop = 0; });
    await page.evaluate(() => pollTerminal());
    assert.equal(await viewport.evaluate((node) => node.scrollTop), 0);
  });
}

test("browser history reaches the oldest retained output below a taller live grid", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.tallTerminal = { rows: 300, scrollback: 100 };
  });
  const output = page.getByTestId("terminal-output");
  await output.getByText("Row 100", { exact: true }).waitFor({ state: "attached" });
  const older = page.getByRole("button", { name: "Older output" });
  await older.click();
  const history = () => calls.find(({ request }) => request.action === "terminal.scrollback")?.request;
  await poll(() => Boolean(history()));
  assert.deepEqual([history().offset_from_bottom, history().count], [200, 200]);
  await output.getByText("Row 0", { exact: true }).waitFor({ state: "attached" });
  assert.equal(await older.isDisabled(), true);
  await page.getByRole("button", { name: "Live output" }).click();
  await output.getByText("Row 399", { exact: true }).waitFor({ state: "attached" });
  assert.equal(await older.isEnabled(), true);
});

test("browser history centers a search match inside the bounded page of a tall terminal", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.tallTerminal = { rows: 400, scrollback: 350, match: 240 };
  });
  await page.getByRole("button", { name: "Find", exact: true }).click();
  await page.getByLabel("Find terminal text").fill("Needle");
  await page.getByRole("button", { name: "Search terminal" }).click();
  const history = () => calls.find(({ request }) => request.action === "terminal.scrollback")?.request;
  await poll(() => Boolean(history()));
  assert.deepEqual([history().offset_from_bottom, history().count], [409, 200]);
  const match = page.getByTestId("terminal-output").locator(".terminal-match");
  await match.waitFor({ state: "attached" });
  assert.equal(await match.textContent(), "Needle");
});

for (const action of ["Find", "Activity", "missing Activity row"]) {
  test(`${action} resolves reordered physical history through the anchored read`, async (t) => {
    const target = action === "Find" ? 103 : 150;
    const { page, calls, state } = await start(t, userWorkspace, (_, state) => {
      state.tallTerminal = { rows: 4, scrollback: 114, match: target };
      state.anchoredHistory = { target, missing: action === "missing Activity row" };
    });
    const output = page.getByTestId("terminal-output");
    await output.getByText("Row 117", { exact: true }).waitFor();
    if (action === "Find") {
      await page.getByRole("button", { name: "Find", exact: true }).click();
      await page.getByLabel("Find terminal text").fill("Needle");
      await page.getByRole("button", { name: "Search terminal" }).click();
    } else {
      await page.getByRole("button", { name: "Activity", exact: true }).click();
      const activity = page.getByRole("dialog", { name: "Workspace activity" });
      await activity.getByText("This workspace has no recorded activity.").waitFor();
      recordFixtureActivity(state, fixture.workspace, fixtureAgentOutput(fixture.pane, target));
      await activity.getByRole("button", { name: "Check for new activity" }).click();
      await activity.getByRole("button", { name: "View recorded output" }).click();
    }
    const anchored = () => calls.find(({ request }) => request.action === "terminal.scrollback_at")?.request;
    await poll(() => anchored());
    assert.deepEqual(anchored(), { action: "terminal.scrollback_at", pane_id: fixture.pane, abs_row: target, history_generation: 0, count: 4 });
    assert.equal(calls.find(({ request }) => request === anchored()).request_id, null);
    assert(!calls.some(({ request }) => request.action === "terminal.scrollback"));
    if (state.anchoredHistory.missing) {
      await page.getByTestId("workbench-status").getByText("The terminal no longer retains that output.").waitFor();
      assert.equal(await output.getByText("Row 117", { exact: true }).count(), 1);
    } else {
      await output.getByText("Needle", { exact: true }).waitFor();
      if (action === "Find") assert.equal(await output.locator(".terminal-match").textContent(), "Needle");
      assert.equal(await page.evaluate(() => terminal.historyOffset), 3);
    }
  });
}

test("browser adopts page cursors from an anchored history response", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.tallTerminal = { rows: 4, scrollback: 114, match: 103 };
    state.anchoredHistory = {
      target: 103,
      page: { offset_from_bottom: 3, oldest_offset: 116, older_offset: 5, newer_offset: 1 },
    };
    state.historyPageWindow = { rows: 4, scrollback: 114, maxRows: 2 };
  });
  const output = page.getByTestId("terminal-output");
  await output.getByText("Row 117", { exact: true }).waitFor();
  assert(await page.evaluate(() => showTerminalRow(103)));
  await output.getByText("Needle", { exact: true }).waitFor();
  await page.getByRole("button", { name: "Older output" }).click();
  await output.getByText("Row 112", { exact: true }).waitFor();
  const history = calls.find(({ request }) => request.action === "terminal.scrollback");
  assert.equal(history.request.offset_from_bottom, 5);
  assert.equal(await page.locator("#terminal-history").textContent(), "[SCROLL -5]");
});

test("an anchored row reported as live waits for a fresh terminal viewport", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.tallTerminal = { rows: 4, scrollback: 114 };
    state.anchoredHistory = { target: 118, live: true };
  });
  const output = page.getByTestId("terminal-output");
  await output.getByText("Row 117", { exact: true }).waitFor();
  let pending = false;
  await page.route("**/api/v2/actions/terminal.updates", async (route) => {
    const response = await route.fetch();
    pending = true;
    await held;
    await route.fulfill({ response });
  }, { times: 1 });
  const previous = page.evaluate(() => pollTerminal());
  await poll(() => pending);
  const anchored = page.waitForResponse((response) => response.url().endsWith("/terminal.scrollback_at"));
  const showing = page.evaluate(async () => {
    const located = await showTerminalRow(118);
    return { located, row: screen.querySelector('[data-row="118"]')?.textContent, history: terminal.history };
  });
  await poll(() => calls.some(({ request }) => request.action === "terminal.scrollback_at"));
  await afterBrowserReply(page, await anchored);
  release();
  await previous;
  assert.deepEqual(await showing, { located: true, row: "Fresh live row", history: null });
});

test("a transient capability discovery failure does not substitute legacy history arithmetic", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.tallTerminal = { rows: 4, scrollback: 114, match: 103 };
    state.anchoredHistory = { target: 103 };
  });
  const output = page.getByTestId("terminal-output");
  await output.getByText("Row 117", { exact: true }).waitFor();
  // Target Find after initial terminal task discovery has started.
  await page.route("**/api/v2/actions", (route) => route.fulfill({ status: 503,
    json: { error: { code: "io_error", message: "Action catalog temporarily unavailable." } },
  }), { times: 1 });
  await page.getByRole("button", { name: "Find", exact: true }).click();
  await page.getByLabel("Find terminal text").fill("Needle");
  const search = page.getByRole("button", { name: "Search terminal" });
  await search.click();
  await page.getByTestId("workbench-status").getByText("Action catalog temporarily unavailable.").waitFor();
  assert.equal(await output.getByText("Row 117", { exact: true }).count(), 1);
  assert(!calls.some(({ request }) => request.action.startsWith("terminal.scrollback")));
  await search.click();
  await output.getByText("Needle", { exact: true }).waitFor();
  assert(calls.some(({ request }) => request.action === "terminal.scrollback_at"));
  assert(!calls.some(({ request }) => request.action === "terminal.scrollback"));
});

test("an anchored Find row moving from live into history is re-resolved once", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.tallTerminal = { rows: 4, scrollback: 114, match: 118 };
    state.anchoredHistory = { target: 118, live: true, movesToHistory: true };
  });
  const output = page.getByTestId("terminal-output");
  await output.getByText("Row 117", { exact: true }).waitFor();
  await page.getByRole("button", { name: "Find", exact: true }).click();
  await page.getByLabel("Find terminal text").fill("Needle");
  await page.getByRole("button", { name: "Search terminal" }).click();
  await output.locator(".terminal-match").getByText("Needle", { exact: true }).waitFor();
  const reads = calls.filter(({ request }) => request.action === "terminal.scrollback_at").map(({ request }) => request);
  assert.equal(reads.length, 2);
  assert.deepEqual(reads[0], reads[1]);
  assert.deepEqual(await page.evaluate(() => ({ live: terminal.grid.rows_data.at(-1).abs_row, offset: terminal.historyOffset })),
    { live: 119, offset: 3 });
});

test("an anchored Find reply cannot reveal a row after the query changes", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let pending = false;
  const { page } = await start(t, userWorkspace, async (page, state) => {
    state.tallTerminal = { rows: 4, scrollback: 114, match: 103 };
    state.anchoredHistory = { target: 103 };
    await page.route("**/api/v2/actions/terminal.scrollback_at", async (route) => {
      const response = await route.fetch();
      pending = true;
      await held;
      await route.fulfill({ response, headers: { ...response.headers(), "x-fixture-held": "true" } });
    }, { times: 1 });
  });
  const output = page.getByTestId("terminal-output");
  await output.getByText("Row 117", { exact: true }).waitFor();
  await page.getByRole("button", { name: "Find", exact: true }).click();
  const query = page.getByLabel("Find terminal text");
  await query.fill("Needle");
  await page.getByRole("button", { name: "Search terminal" }).click();
  await poll(() => pending);
  await query.fill("Replacement query");
  const delayed = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
  release();
  await afterBrowserReply(page, await delayed);
  assert.equal(await output.getByText("Row 117", { exact: true }).count(), 1);
  assert.equal(await output.getByText("Needle", { exact: true }).count(), 0);
});

test("keyboard copy mode keeps a wrapped history anchor through searches, output and resize", async (t) => {
  const { page, calls, state } = await start(t, userWorkspace, (_, state) => {
    const wide = row("A界 ", 3, 11);
    wide.cells[1].width = 2;
    wide.cells[2] = { ...wide.cells[2], width: 0, text: "" };
    state.copyHistory = [row("past", 0, 8), row("", 1, 9), row("word two", 2, 10),
      { ...wide, wraps: true, wrap_column: 3 }];
    state.copyRows = [row("B!", 0, 12), row("past", 1, 13), row("", 2, 14), row("tail", 3, 15)];
  });
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
  await page.getByTestId("terminal-output").getByText("tail").waitFor();
  await page.locator("#terminal-capture").focus();
  async function press(...keys) {
    for (const key of keys) await page.keyboard.press(key);
  }
  async function copied(expected) {
    await press("Enter");
    await page.waitForFunction(() => document.getElementById("status").textContent === "Terminal selection copied.");
    assert.equal(await page.evaluate(() => navigator.clipboard.readText()), expected);
  }
  await press("Control+Shift+Space", "PageUp");
  await page.getByTestId("terminal-output").getByText("past").waitFor();
  await press("Home");
  await copied("past\n\nword two\nA界B!");
  state.copySnapshot = { seq: 10, cols: 40, scrollback_len: 5,
    rows_data: [...state.copyRows.slice(1), row("new", 3, 16)] };
  await page.evaluate(() => window.pollTerminal());
  await press("/", "p", "a", "s", "t", "Enter");
  await copied("!\np");
  await press("N");
  await copied("past\n\nword two\nA界B!");
  await press("}", "w");
  await copied("two\nA界B!");
  await press("b");
  await copied("word two\nA界B!");
  await press("?");
  await page.keyboard.insertText("A界B");
  await press("Enter");
  await copied("A界B!");
  state.copySnapshot = { ...state.copySnapshot, seq: 11, scrollback_len: 0 };
  await page.evaluate(() => window.pollTerminal());
  await page.locator("#status").filter({ hasText: /no longer retained/ }).waitFor();
  await press("x", "Enter");
  assert(!calls.some(({ request }) => ["terminal.input", "terminal.paste", "terminal.send_bytes"].includes(request.action)));
});

test("keyboard copy mode never fetches primary history on the alternate screen", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.copySnapshot = { seq: 9, terminal_modes: { ...snapshot.terminal_modes, alternate_screen: true },
      rows_data: ["one", "two", "three", "four"].map((text, i) => row(text, i, 20 + i)) };
  });
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
  await page.getByTestId("terminal-output").getByText("four").waitFor();
  await page.locator("#terminal-capture").focus();
  for (const key of ["Control+Shift+Space", "PageUp", "Control+a", "Enter"]) await page.keyboard.press(key);
  await page.waitForFunction(async () => await navigator.clipboard.readText() === "one\ntwo\nthree\nfour");
  assert.equal(await page.evaluate(() => navigator.clipboard.readText()), "one\ntwo\nthree\nfour");
  assert(!calls.some(({ request }) => request.action.startsWith("terminal.scrollback")));
});

test("keyboard copy mode pins a history page and rejects a replaced generation", async (t) => {
  const { page, state } = await start(t, userWorkspace, (_, state) => {
    state.copyHistory = ["first", "second", "third", "fourth"].map((text, i) => row(text, i, 8 + i));
    state.copyRows = ["one", "two", "three", "four"].map((text, i) => row(text, i, 12 + i));
  });
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
  await page.getByTestId("terminal-output").getByText("four", { exact: true }).waitFor();
  await page.locator("#terminal-capture").focus();
  await page.keyboard.press("Shift+PageUp");
  await page.getByTestId("terminal-output").getByText("first").waitFor();
  for (const key of ["Control+Shift+Space", "PageDown", "End", "Enter"]) await page.keyboard.press(key);
  await page.waitForFunction(() => document.getElementById("status").textContent === "Terminal selection copied.");
  assert.equal(await page.evaluate(() => navigator.clipboard.readText()), "first\nsecond\nthird\nfourth\none");
  state.copySnapshot = { seq: 10, history_generation: 1 };
  await page.evaluate(() => window.pollTerminal());
  await page.locator("#status").filter({ hasText: /no longer retained/ }).waitFor();
  await page.evaluate(() => navigator.clipboard.writeText("unchanged"));
  await page.keyboard.press("Enter");
  assert.equal(await page.evaluate(() => navigator.clipboard.readText()), "unchanged");
});

test("keyboard copy mode rejects an evicted anchored page before queued copy", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.anchoredHistory = { target: 12, missing: true };
  });
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
  await page.getByTestId("terminal-output").getByText("Initial text", { exact: false }).waitFor();
  await page.evaluate(() => navigator.clipboard.writeText("unchanged"));
  await page.locator("#terminal-capture").focus();
  for (const key of ["Control+Shift+Space", "Control+a", "Enter"]) await page.keyboard.press(key);
  await page.locator("#status").filter({ hasText: /no longer retained/ }).waitFor();
  assert.equal(await page.evaluate(() => navigator.clipboard.readText()), "unchanged");
  assert.deepEqual(calls.find(({ request }) => request.action === "terminal.scrollback_at")?.request,
    { action: "terminal.scrollback_at", pane_id: fixture.pane, abs_row: 12, history_generation: 0, count: 256 });
  assert(!calls.some(({ request }) => request.action === "terminal.scrollback"));
});

async function copyAndCheck(page, expected) {
  // Clear the previous success announcement before queuing Enter. A history
  // response can arrive after the keystroke and before the clipboard write.
  await page.evaluate(async () => {
    await navigator.clipboard.writeText("before");
    window.announce("");
  });
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => document.getElementById("status").textContent === "Terminal selection copied.");
  assert.equal(await page.evaluate(() => navigator.clipboard.readText()), expected);
}

for (const anchored of [false, true]) {
  test("keyboard copy mode keeps primary history across row ID gaps " + (anchored ? "with anchors" : "with offsets"), async (t) => {
    const { page, state, calls } = await start(t, userWorkspace, (_, state) => {
      // The alternate screen used IDs 2 and 3. Further gaps cross a page boundary.
      state.copyHistory = [0, 1, 4, 5, 6, 9].map((id, i) => row("saved " + id, i, id));
      state.copyRows = [12, 13].map((id, i) => row("live " + id, i, id));
      state.copySnapshot = { seq: 9, rows: 2 };
      if (anchored) state.anchoredHistory = { copy: true };
    });
    await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
    await page.getByTestId("terminal-output").getByText("live 13").waitFor();
    await page.locator("#terminal-capture").focus();
    for (const key of ["Control+Shift+Space", "Control+a", "Enter"]) await page.keyboard.press(key);
    await page.waitForFunction(() => document.getElementById("status").textContent === "Terminal selection copied.");
    const expected = "saved 0\nsaved 1\nsaved 4\nsaved 5\nsaved 6\nsaved 9\nlive 12\nlive 13";
    assert.equal(await page.evaluate(() => navigator.clipboard.readText()), expected);
    if (!anchored) assert.deepEqual(calls.filter(({ request }) => request.action === "terminal.scrollback")
      .map(({ request }) => request.offset_from_bottom), [1, 4]);
    // No row is shared with the next live viewport. Verify the pinned anchor.
    state.copyHistory.push(...state.copyRows);
    state.copyRows = [20, 21].map((id, i) => row("new " + id, i, id));
    state.copySnapshot = { seq: 10, rows: 2, rows_data: state.copyRows };
    await page.evaluate(() => window.pollTerminal());
    await poll(() => calls.filter(({ request }) => request.action.startsWith("terminal.scrollback")).length === 3);
    await copyAndCheck(page, expected);
    state.copySnapshot = { seq: 11, cols: 40, history_generation: 1, rows: 2,
      rows_data: [row("resized", 0, 20), row("new", 1, 21)] };
    await page.evaluate(() => window.pollTerminal());
    await copyAndCheck(page, expected);
  });
}

test("keyboard copy mode keeps pinned words and never joins uncaptured history after a reflow", async (t) => {
  const { page, state, calls } = await start(t);
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
  await page.getByTestId("terminal-output").getByText("Initial text", { exact: false }).waitFor();
  await page.locator("#terminal-capture").focus();
  for (const key of ["Control+Shift+Space", "Home", "Space", "ArrowRight"]) await page.keyboard.press(key);
  state.copySnapshot = { seq: 10, cols: 40, history_generation: 1,
    rows_data: [row("new text", 0, 12), ...snapshot.rows_data.slice(1)] };
  await page.evaluate(() => window.pollTerminal());
  // An in-flight poll can finish with the snapshot from before the resize.
  await page.waitForFunction(() => terminal.grid?.history_generation === 1);
  await page.keyboard.press("w");
  await copyAndCheck(page, "Initial t");
  await page.keyboard.press("PageUp");
  await page.locator("#status").filter({ hasText: /unavailable after the terminal resized/ }).waitFor();
  await copyAndCheck(page, "Initial t");
  for (const key of ["/", "x", "Enter"]) await page.keyboard.press(key);
  await page.locator("#status").filter({ hasText: /unavailable after the terminal resized/ }).waitFor();
  await copyAndCheck(page, "Initial t");
  assert(!calls.some(({ request }) => request.action.startsWith("terminal.scrollback")));
});

test("keyboard copy mode retries a displaced legacy page after a burst", async (t) => {
  const { page, state, calls } = await start(t, userWorkspace, (_, state) => {
    state.copyHistory = Array.from({ length: 6 }, (_, i) => row("saved " + i, i, 6 + i));
    state.copyRows = [row("selected", 0, 12), row("last", 1, 13)];
    state.copySnapshot = { seq: 9, rows: 2 };
  });
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
  await page.getByTestId("terminal-output").getByText("last").waitFor();
  await page.locator("#terminal-capture").focus();
  for (const key of ["Control+Shift+Space", "Home", "Space", "End"]) await page.keyboard.press(key);
  state.copyHistory = [...state.copyRows, ...[14, 15, 16, 17].map((id, i) => row("burst " + id, i + 2, id))];
  state.copyRows = [row("new", 0, 18), row("newer", 1, 19)];
  state.copySnapshot = { seq: 10, rows: 2, rows_data: state.copyRows };
  await page.evaluate(() => window.pollTerminal());
  // pollTerminal can join a read that started before the burst.
  await page.waitForFunction(() => terminal.grid?.seq === 10);
  await copyAndCheck(page, "selected");
  assert.deepEqual(calls.filter(({ request }) => request.action === "terminal.scrollback")
    .map(({ request }) => request.offset_from_bottom), [3, 6]);
});
