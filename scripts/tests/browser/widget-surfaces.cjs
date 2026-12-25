const assert = require("node:assert/strict");
const { join } = require("node:path");
const { test } = require("node:test");
const { captureScreenshot, screenshotPath } = require("../docs-screenshot.cjs");
const { afterBrowserReply, fixture, poll, rpc, start, userWorkspace } = require("./fixture.cjs");

test("light-only composed widgets keep their status and Details icon readable in forced colors", async (t) => {
  const { page } = await start(t, userWorkspace, async (page, state) => {
    state.settings.document.widgets = ["explicit", "implicit"].map((id) => ({
      id, name: id + " checks", pinned: true,
      definition: {
        sources: [], rules: [], actions: [],
        display: {
          appearance: { status: "light" },
          elements: [
            { kind: "label", text: id + " checks" },
            ...(id === "explicit" ? [{ kind: "status" }] : []),
          ],
        },
      },
    }));
    await page.route("**/api/v2/actions/widget.results", (route) => route.fulfill({ json: {
      cursor: fixture.cursor,
      result: rpc("WidgetResults", ["explicit", "implicit"].map((id) => ({
        id, result: { label: "Needs review", level: "error", details: [] },
      }))),
    } }));
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  const strip = page.getByRole("region", { name: "Pinned widgets" });
  const cards = strip.locator("article");
  await cards.last().waitFor();
  for (const colorScheme of ["dark", "light"]) {
    await page.emulateMedia({ colorScheme, forcedColors: "active" });
    await page.waitForFunction(() => [...document.querySelectorAll("#pinned-widgets > article")].every((card) =>
      card.querySelector(".widget-result:not([hidden])")?.clientWidth > 100));
    assert.equal(await strip.evaluate((node) => node.offsetHeight), 34);
    for (const card of await cards.all()) {
      const detail = card.locator(".widget-strip-detail-icon");
      assert(await detail.evaluate((node) => {
        const icon = getComputedStyle(node, "::before");
        return icon.forcedColorAdjust === "none" && icon.backgroundColor === getComputedStyle(node).color;
      }));
      const status = card.locator(".widget-result").getByText("Error · Needs review", { exact: true });
      assert(await status.evaluate((node) => node.clientWidth >= node.scrollWidth && node.clientWidth > 0));
    }
    const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
    if (capture) await strip.screenshot({ path: join(capture, "browser-widget-forced-colors-" + colorScheme + ".png") });
  }
  await page.emulateMedia({ forcedColors: "none" });
  await page.waitForFunction(() => [...document.querySelectorAll("#pinned-widgets > article")].every((card) =>
    card.querySelector(".widget-result:not([hidden])")?.clientWidth === 24));
});

test("custom widget strip and preview honor appearance and keep configured actions", async (t) => {
  const definition = (display, label = "Run tests") => ({
    sources: [], rules: [], actions: [{ id: "run", label, kind: "diff" }], display,
  });
  const button = { kind: "button", action: "run" };
  const counter = { kind: "counter", source: "build", field: "passed", label: "Passed" };
  const progress = { kind: "progress", source: "build", field: "verified", label: "Verified", max: 10 };
  const pending = { ...progress, field: "pending", label: "Pending" };
  const status = { kind: "status" };
  const checks = definition({
    icon: "✓", appearance: { accent: "#B6A3F7", surface: "automatic", density: "compact", width: 364, status: "light_and_text" },
    elements: [{ kind: "label", text: "Checks" }, status, counter, button],
  });
  const values = { build: { passed: "3", verified: "7.5", pending: "0x10" } };
  const results = [
    { id: "checks", result: { label: "Tests passing", level: "ok", details: [], element_values: values } },
    { id: "service", result: { label: "Ready", level: "info", details: [] } },
    { id: "release", result: { label: "In progress", level: "warn", details: [], element_values: values } },
    { id: "validate", result: { label: "Needs review", level: "error", details: [["Check", "Config paths"]] } },
    { id: "logs", result: { label: "Open logs", level: "info", details: [] } },
  ];
  const widgets = [
    { id: "checks", name: "Checks", definition: checks },
    { id: "service", name: "Health API", definition: definition({ style: "led", primary_action: "run", appearance: { accent: "#67D0AC", width: 164, status: "light" } }, "Health API") },
    { id: "release", name: "Release checklist", definition: definition({ appearance: { accent: "#F4C27C", surface: "flat", density: "spacious", status: "text" }, elements: [status, progress, pending] }) },
    { id: "validate", name: "Validate config", definition: definition({ icon: "↻", style: "button", primary_action: "run", appearance: { accent: "#70C9E3", status: "text" } }, "Validate config") },
    { id: "logs", name: "Open logs", definition: definition({ style: "button", primary_action: "run", appearance: { width: 174, status: "light_and_text" } }, "Open logs") },
  ].map((widget) => ({ ...widget, pinned: true }));
  const latePreview = Promise.withResolvers();
  const currentPreview = Promise.withResolvers();
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    state.settings.document.widgets = widgets;
    await page.emulateMedia({ colorScheme: "dark" });
    await page.route("**/api/v2/actions/widget.results", (route) => route.fulfill({ json: {
      cursor: fixture.cursor, result: rpc("WidgetResults", results),
    } }));
    await page.route("**/api/v2/actions/widget.preview", async (route) => {
      const name = route.request().postDataJSON().request.name;
      if (name === "Check stale preview") await latePreview.promise;
      if (name === "Health API") await currentPreview.promise;
      const id = { "Release checklist": "release", "Health API": "service" }[name] ?? "checks";
      const { result } = results.find((report) => report.id === id);
      return route.fulfill({ json: {
        cursor: fixture.cursor,
        result: rpc("WidgetResult", id === "service" ? { ...result, level: "ok" } : result),
      } });
    });
  });
  await page.setViewportSize({ width: 1920, height: 800 });
  const strip = page.getByRole("region", { name: "Pinned widgets" });
  const checksCard = strip.locator("article").filter({ hasText: "Tests passing" });
  await checksCard.waitFor();
  const footer = page.locator("#workbench-footer");
  assert(await footer.evaluate((node) =>
    node.previousElementSibling.matches(".layout") && node.offsetWidth === document.body.clientWidth));
  assert.equal(await strip.evaluate((node) => node.offsetHeight), 34);
  assert.equal(await checksCard.evaluate((node) => node.offsetHeight), 24);
  assert.equal(await checksCard.getByRole("button", { name: "Run tests" }).evaluate((node) => node.offsetHeight), 24);
  await checksCard.getByText("Passed: 3").waitFor();
  assert.equal(await checksCard.locator(".widget-strip-counter").evaluate((node) =>
    getComputedStyle(node).backgroundColor), "rgba(0, 0, 0, 0)");
  assert(await checksCard.evaluate((node) => node.offsetWidth >= 364));
  assert(await checksCard.getByRole("button", { name: "Run tests" }).evaluate((node) => node.offsetWidth >= 46));
  assert.deepEqual(await checksCard.evaluate((node) => {
    const style = getComputedStyle(node);
    return [style.backgroundColor, style.outlineStyle];
  }), ["rgba(0, 0, 0, 0)", "none"]);
  assert.equal(await checksCard.getByRole("button", { name: "Run tests" }).evaluate((node) =>
    getComputedStyle(node, "::before").borderTopWidth), "0px");
  assert.equal(await checksCard.evaluate((node) => node.style.getPropertyValue("--widget-accent")), "#B6A3F7");
  const checksDetails = checksCard.getByRole("button", { name: "Details for Checks" });
  assert(await checksDetails.evaluate((node) => getComputedStyle(node, "::before").maskImage.includes("output.svg")));
  assert.deepEqual(await checksCard.locator(":scope > *").evaluateAll((nodes) =>
    nodes.filter((node) => !node.hidden && !node.classList.contains("sr-only")).map((node) => node.textContent.trim())),
  ["✓ Checks", "OK · Tests passing", "Passed: 3", "Run tests", "Details"]);
  const led = strip.locator("article").filter({ hasText: "Status · Ready" });
  assert.equal(await led.getByText("Status · Ready").getAttribute("class"), "sr-only");
  assert.equal(await led.locator(".widget-indicator").getAttribute("aria-hidden"), "true");
  assert.equal(await led.locator(".widget-indicator").evaluate((dot) => dot.getBoundingClientRect().width), 6);
  assert.equal(await led.locator(":scope > .widget-strip-label").count(), 0);
  assert.deepEqual(await led.evaluate((node) => {
    const style = getComputedStyle(node);
    return [style.backgroundColor, style.outlineStyle];
  }), ["rgba(0, 0, 0, 0)", "none"]);
  const health = led.getByRole("button", { name: "Health API", exact: true });
  assert(await health.getByText("Status · Ready").count());
  assert.equal(await health.getAttribute("aria-describedby"), await health.locator(".widget-status-line").getAttribute("id"));
  const logs = strip.locator("article").filter({ has: page.getByRole("button", { name: "Open logs", exact: true }) });
  assert.equal(await logs.count(), 1);
  assert(await logs.getByRole("button").evaluate((node) => node.parentElement.dataset.layout === "standalone" &&
    node.offsetWidth === node.parentElement.clientWidth && node.offsetHeight === 24 &&
    getComputedStyle(node).borderTopWidth === "0px"));
  assert.equal(await logs.evaluate((node) => getComputedStyle(node).outlineStyle), "none");
  assert.equal(await logs.getByRole("button").textContent(), "Open logs");
  assert.equal(await logs.getByText("Status · Open logs").count(), 0);
  assert.equal(await strip.getByText("Error · Needs review").count(), 1);
  await page.emulateMedia({ forcedColors: "active" });
  assert.equal(await led.getByText("Status · Ready").evaluate((node) => getComputedStyle(node).clipPath), "none");
  await page.emulateMedia({ forcedColors: "none" });
  const release = strip.locator("article").filter({ hasText: "Release checklist" });
  assert.equal(await release.evaluate((node) => getComputedStyle(node).backgroundColor), "rgba(0, 0, 0, 0)");
  assert.equal(await release.evaluate((node) => getComputedStyle(node).borderTopWidth), "0px");
  await release.getByText("Verified: 7.5/10").waitFor();
  assert.equal(await release.getByRole("progressbar", { name: "Verified" }).evaluate((node) => node.value / node.max), .75);
  const pendingMetric = release.locator(".widget-strip-progress").filter({ hasText: "Pending:" });
  assert(await pendingMetric.getByText("—", { exact: true }).isVisible());
  assert.equal(await pendingMetric.getByText("—", { exact: true }).getAttribute("aria-hidden"), "true");
  assert.equal(await pendingMetric.getByText("Unavailable", { exact: true }).getAttribute("class"), "sr-only");
  const pendingTrack = pendingMetric.locator("progress");
  assert.equal(await pendingTrack.getAttribute("aria-hidden"), "true");
  assert.equal(await pendingTrack.evaluate((track) => track.offsetHeight), 2);
  assert.equal(await checksCard.locator(".widget-status-line:visible").evaluate((node) => getComputedStyle(node).color), "rgb(165, 179, 188)");
  assert.equal(await release.locator(".widget-status-line:visible").evaluate((node) => getComputedStyle(node).color), "rgb(234, 189, 118)");
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await strip.screenshot({ path: join(capture, "browser-footer-widgets.png") });
  const widgetSettings = page.getByRole("dialog", { name: "Workspace settings" });
  await release.getByRole("button", { name: "Details for Release checklist" }).click();
  const checklistReport = widgetSettings.getByRole("article").filter({
    has: page.getByRole("heading", { name: "Release checklist", exact: true }),
  });
  const readings = checklistReport.locator("dl");
  await readings.getByText("7.5/10", { exact: true }).waitFor({ timeout: 5000 });
  assert.equal(await readings.locator("dd").filter({ hasText: "Unavailable" }).count(), 1);
  if (capture) await checklistReport.screenshot({ path: join(capture, "browser-footer-widget-readings.png") });
  await page.keyboard.press("Escape");
  await widgetSettings.waitFor({ state: "hidden" });
  await checksDetails.click();
  const checksReport = widgetSettings.getByRole("article").filter({
    has: page.getByRole("heading", { name: "Checks", exact: true }),
  });
  await checksReport.locator("dl").getByText("3", { exact: true }).waitFor();
  await page.keyboard.press("Escape");
  await widgetSettings.waitFor({ state: "hidden" });
  const primary = strip.getByRole("button", { name: "Validate config", exact: true });
  assert.equal(await primary.evaluate((node) => node.parentElement.dataset.layout), "standalone");
  const statusId = await primary.getAttribute("aria-describedby");
  assert(statusId);
  assert.equal(await primary.locator("[id=" + JSON.stringify(statusId) + "]").textContent(), "Error · Needs review");
  assert.equal(await primary.locator(".widget-strip-icon").getAttribute("aria-hidden"), "true");
  const details = primary.locator("..").getByRole("button", { name: "Details for Validate config" });
  await details.click();
  const detailSettings = page.getByRole("dialog", { name: "Workspace settings" });
  const report = detailSettings.getByRole("article").filter({
    has: page.getByRole("heading", { name: "Validate config", exact: true }),
  });
  await report.getByText("Config paths").waitFor({ timeout: 5000 });
  if (capture) await report.screenshot({ path: join(capture, "browser-footer-widget-details.png") });
  assert(!calls.some(({ request }) => request.action === "widget.activate"));
  await page.keyboard.press("Escape");
  await detailSettings.waitFor({ state: "hidden" });
  assert(await details.evaluate((node) => node === document.activeElement));
  await primary.focus();
  await page.keyboard.press("Enter");
  await page.getByTestId("workbench-status").getByText("OK · Action performed", { exact: true }).waitFor();
  assert(await primary.evaluate((node) => node === document.activeElement));
  assert(!await page.getByRole("dialog", { name: "Widget output" }).isVisible());
  assert(calls.some(({ request }) => request.action === "widget.activate" && request.widget === "validate" && request.action_id === null));
  await checksCard.getByRole("button", { name: "Run tests" }).click();
  await poll(() => calls.some(({ request }) => request.action === "widget.activate" && request.widget === "checks"));
  assert(calls.some(({ request }) => request.action === "widget.activate" && request.widget === "checks" && request.action_id === "run"));
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  await strip.waitFor({ state: "hidden" });
  await page.locator("#workspace-views").getByRole("button", { name: "Terminals", exact: true }).click();
  await strip.waitFor();
  await page.locator("#theme").click();
  await page.waitForFunction(() => document.documentElement.dataset.theme === "light");
  await page.setViewportSize({ width: 350, height: 800 });
  const narrowChecks = checksCard.getByRole("button", { name: "Details for Checks", exact: true });
  await narrowChecks.waitFor();
  assert(await strip.evaluate((node) => node.scrollWidth <= node.clientWidth));
  assert(await narrowChecks.evaluate((node) => node.matches(".widget-strip-compact") && node.offsetHeight >= 44));
  assert(!(await primary.isVisible()));
  await page.setViewportSize({ width: 1600, height: 800 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("group", { name: "Choose widget" }).getByRole("button", { name: "Checks", exact: true }).click();
  await settings.getByRole("article").filter({ has: page.getByRole("heading", { name: "Checks", exact: true }) })
    .getByRole("button", { name: "Edit widget" }).click();
  const editor = page.getByRole("dialog", { name: "Edit widget" });
  await editor.getByRole("button", { name: "Preview widget" }).click();
  const preview = editor.locator("#widget-preview-result article");
  await preview.getByText("Passed: 3").waitFor();
  assert.equal(await preview.getAttribute("data-surface"), "automatic");
  assert.equal(await preview.evaluate((node) => getComputedStyle(node).backgroundColor), "rgba(0, 0, 0, 0)");
  assert.equal(await preview.getByRole("button", { name: "Run tests" }).isDisabled(), true);
  await editor.getByRole("button", { name: "Back to Settings" }).click();
  await settings.getByRole("group", { name: "Choose widget" })
    .getByRole("button", { name: "Release checklist", exact: true }).click();
  await settings.getByRole("article").filter({ has: page.getByRole("heading", { name: "Release checklist", exact: true }) })
    .getByRole("button", { name: "Edit widget" }).click();
  await editor.getByRole("button", { name: "Preview widget" }).click();
  await preview.getByText("Warning · In progress").waitFor();
  await preview.getByText("Verified: 7.5/10").waitFor();
  const pendingPreview = preview.locator(".widget-strip-progress").filter({ hasText: "Pending:" });
  assert(await pendingPreview.getByText("—", { exact: true }).isVisible());
  assert.equal(await pendingPreview.locator("progress").getAttribute("aria-hidden"), "true");
  if (capture) await preview.screenshot({ path: join(capture, "browser-widget-live-preview.png") });
  await editor.getByRole("button", { name: "Back to Settings" }).click();
  await settings.getByRole("group", { name: "Choose widget" })
    .getByRole("button", { name: "Health API", exact: true }).click();
  await settings.getByRole("article").filter({ has: page.getByRole("heading", { name: "Health API", exact: true }) })
    .getByRole("button", { name: "Edit widget" }).click();
  const previewButton = editor.getByRole("button", { name: "Preview widget" });
  const previewStatus = editor.locator("#widget-editor-status");
  try {
    await previewButton.press("Enter");
    await previewStatus.getByText("Previewing widget…", { exact: true }).waitFor({ timeout: 3000 });
    assert(await previewStatus.evaluate((node) => node === document.activeElement));
  } finally {
    currentPreview.resolve();
  }
  await preview.getByRole("button", { name: "Health API" }).waitFor();
  await previewStatus.getByText("Preview ready.", { exact: true }).waitFor();
  assert(await previewButton.evaluate((node) => node === document.activeElement));
  assert(await preview.getByRole("button", { name: "Health API" }).isDisabled());
  assert(await preview.locator(".widget-indicator").isVisible());
  if (capture) await preview.screenshot({ path: join(capture, "browser-standalone-widget-preview.png") });
  const name = editor.getByRole("textbox", { name: "Widget name" });
  await name.fill("Check stale preview");
  assert.equal(await preview.count(), 0);
  assert.equal(await previewStatus.textContent(), "Preview is out of date. Preview again to check the current draft.");
  try {
    const request = page.waitForRequest((request) => request.url().endsWith("/api/v2/actions/widget.preview"));
    await previewButton.press("Enter");
    await request;
    await previewStatus.getByText("Previewing widget…", { exact: true }).waitFor({ timeout: 3000 });
    await name.fill("Current draft");
  } finally {
    latePreview.resolve();
  }
  await page.waitForFunction(() => !document.getElementById("preview-widget-editor").disabled);
  assert.equal(await preview.count(), 0);
  assert.equal(await previewStatus.textContent(), "Preview is out of date. Preview again to check the current draft.");
  assert(await name.evaluate((node) => node === document.activeElement));
});

test("pinned widget chips give their action labels room before status text", async (t) => {
  const widget = {
    id: "worktree", name: "Worktree", pinned: true,
    definition: {
      actions: [{ id: "diff", label: "View diff", kind: "diff" }],
      display: { primary_action: "diff", appearance: { width: 130 } },
    },
  };
  let result = { label: widget.name, level: "info", details: [] };
  const { page } = await start(t, userWorkspace, async (page, state) => {
    state.settings.document.widgets = [widget];
    await page.route("**/api/v2/actions/widget.results", (route) => route.fulfill({ json: {
      cursor: fixture.cursor, result: rpc("WidgetResults", [{ id: widget.id, result }]),
    } }));
  });
  await page.setViewportSize({ width: 1440, height: 800 });
  const pinned = page.getByRole("region", { name: "Pinned widgets" });
  const control = pinned.getByRole("button", { name: "Worktree · View diff" });
  const label = control.locator(".widget-strip-label");
  await label.waitFor();
  assert.equal(await label.textContent(), "View diff");
  await control.focus();
  result = { label: "A long reported warning ".repeat(30), level: "warn", details: [] };
  await page.evaluate(() => refreshWorkspaceSurface(workspaceId, true));
  const widths = await label.evaluate((node) => ({
    rendered: node.clientWidth,
    required: node.scrollWidth,
    button: node.parentElement.clientWidth,
    status: node.nextElementSibling?.clientWidth,
    icon: getComputedStyle(node.parentElement, "::before").width,
  }));
  assert(widths.rendered >= widths.required, JSON.stringify(widths));
  const severity = control.locator(".widget-status-severity");
  assert.equal(await severity.textContent(), "Warning");
  assert(await severity.evaluate((node) =>
    node.getBoundingClientRect().right <= node.parentElement.getBoundingClientRect().right));
  assert(await control.evaluate((node) => node === document.activeElement));
  assert.equal(await pinned.evaluate((node) => node.offsetHeight), 34);
  const descriptionId = await control.getAttribute("aria-describedby");
  assert.equal(await page.locator('[id=' + JSON.stringify(descriptionId) + ']').textContent(),
    "Warning · " + result.label);
  await page.setViewportSize({ width: 320, height: 720 });
  assert(await control.evaluate((node) => node.offsetHeight >= 44 && node.offsetHeight <= 64));
  assert(await pinned.evaluate((node) => node.scrollWidth <= node.clientWidth));
});

for (const explicit of [true, false]) {
  test(`composed widgets keep ${explicit ? "explicit" : "implicit"} status and Details focus when the footer resizes`, async (t) => {
    const name = "Pipeline";
    let status = "Needs review";
    const { page, calls } = await start(t, userWorkspace, async (page, state) => {
      await page.emulateMedia({ colorScheme: "dark" });
      state.settings.document.widgets = [{
        id: "pipeline", name, pinned: true,
        definition: {
          actions: [{ id: "run", label: "Run checks", kind: "diff" }],
          display: {
            icon: "✓", appearance: { width: 140 },
            elements: [
              { kind: "label", text: "Build and test ".repeat(8) },
              ...(explicit ? [{ kind: "status" }] : []), { kind: "button", action: "run" },
            ],
          },
        },
      }];
      await page.route("**/api/v2/actions/widget.results", (route) => route.fulfill({ json: {
        cursor: fixture.cursor, result: rpc("WidgetResults", [{ id: "pipeline", result: {
          label: status, level: "error", details: [],
        } }]),
      } }));
    });
    const pinned = page.getByRole("region", { name: "Pinned widgets" });
    const details = pinned.getByRole("button", { name: "Details for " + name });
    await page.setViewportSize({ width: 2000, height: 800 });
    await details.waitFor();
    await details.focus();
    await page.setViewportSize({ width: 900, height: 800 });
    await page.waitForFunction(() => document.activeElement?.matches(".widget-strip-compact"));
    await details.getByText("Error", { exact: true }).waitFor();
    assert.equal(await details.locator(".widget-indicator[aria-hidden=true]").count(), 1);
    assert(await details.getByText("✓ Pipeline", { exact: true }).isVisible());
    assert(await details.evaluate((node) => getComputedStyle(node, "::before").content === "none"));
    assert.equal(await details.evaluate((node) =>
      document.getElementById(node.getAttribute("aria-describedby"))?.textContent), "Error · Needs review");
    status = "Review failed";
    await page.evaluate(() => refreshWorkspaceSurface(workspaceId, true));
    assert.equal(await details.evaluate((node) =>
      document.getElementById(node.getAttribute("aria-describedby"))?.textContent), "Error · Review failed");
    assert(await details.evaluate((node) => node === document.activeElement));
    const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
    if (capture && explicit) await pinned.screenshot({ path: join(capture, "browser-compact-footer-widgets.png") });
    await page.setViewportSize({ width: 2000, height: 800 });
    await page.waitForFunction(() => document.activeElement?.matches(".widget-strip-detail:not(.widget-strip-compact)"));
    assert.equal(await details.evaluate((node) => node === document.activeElement), true);
    assert(!calls.some(({ request }) => request.action === "widget.activate"));
  });
}

test("pinned widgets keep one touch row and open overflow actions in Settings", async (t) => {
  const release = {
    id: "release", name: "Release checklist", pinned: true,
    definition: {
      actions: [{ id: "review", label: "Review release notes", kind: "diff" }],
      display: { elements: [
        { kind: "label", text: "Release checklist" },
        { kind: "label", text: "Review build, integration tests, and deployment results" },
        { kind: "button", action: "review" },
      ] },
    },
  };
  const overflow = ["Check tests", "Check service"].map((name, index) => ({
    id: "check-" + index, name, pinned: true,
    definition: {
      actions: [{ id: "run", label: name, kind: "diff" }],
      display: { style: "button", primary_action: "run" },
    },
  }));
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    state.settings.document.widgets = [release, ...overflow];
    await page.emulateMedia({ colorScheme: "dark" });
    await page.route("**/api/v2/actions/widget.activate", async (route) => {
      const response = await route.fetch();
      const payload = await response.json();
      payload.result = rpc("WidgetAction", {
        Output: { label: "Detailed check", level: "ok", details: [["Status", "Ready"]] },
      });
      await route.fulfill({ response, json: payload });
    });
  });
  await page.setViewportSize({ width: 1440, height: 800 });
  const strip = page.getByRole("region", { name: "Pinned widgets" });
  const details = strip.getByRole("button", { name: "Details for Release checklist", exact: true });
  const more = strip.getByRole("button", { name: "More widgets", exact: true });
  await details.focus();
  await page.setViewportSize({ width: 320, height: 720 });
  await more.waitFor({ timeout: 5000 });
  await page.waitForFunction(() => document.activeElement?.matches(".widget-strip-compact"));
  const [detailBox, moreBox] = await Promise.all([details.boundingBox(), more.boundingBox()]);
  assert.equal(detailBox.y, moreBox.y);
  assert(detailBox.height >= 44 && moreBox.height >= 44);
  assert(await more.evaluate((button) =>
    getComputedStyle(button, "::before").maskImage.includes("/workbench-icons/board.svg")));
  assert(await strip.evaluate((node) => node.scrollWidth <= node.clientWidth && node.scrollHeight <= node.clientHeight));
  assert(!(await strip.getByRole("button", { name: "Review release notes", exact: true }).isVisible()));

  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await details.press("Enter");
  const releaseReport = settings.getByRole("article").filter({
    has: page.getByRole("heading", { name: "Release checklist", exact: true }),
  });
  await releaseReport.getByRole("button", { name: "Review release notes", exact: true }).waitFor();
  await page.keyboard.press("Escape");
  await settings.waitFor({ state: "hidden" });
  await details.and(page.locator(":focus")).waitFor();

  await more.press("Enter");
  await settings.getByRole("group", { name: "Choose widget" }).getByRole("button", { name: "Check service", exact: true }).press("Enter");
  await settings.getByRole("article").getByRole("button", { name: "Check service", exact: true }).press("Enter");
  await settings.getByRole("region", { name: "Action output" }).getByText("Ready", { exact: true }).waitFor();
  const request = calls.find(({ request }) => request.action === "widget.activate").request;
  assert.deepEqual([request.workspace_id, request.widget, request.action_id], [userWorkspace.id, "check-1", null]);
  await page.keyboard.press("Escape");
  await settings.waitFor({ state: "hidden" });
  await more.and(page.locator(":focus")).waitFor();

  // Capture the desktop layout after the compact focus checks, since resizing replaces the opener.
  const screenshot = screenshotPath("browser-phone-widget-footer.png");
  if (screenshot) await captureScreenshot(page, strip, { path: screenshot });
});

test("fitting composed widget actions stay tappable on a coarse pointer", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.widgets = [{
      id: "ci", name: "CI", pinned: true,
      definition: {
        actions: [{ id: "run", label: "Run", kind: "diff" }],
        display: {
          appearance: { status: "light" },
          elements: [{ kind: "label", text: "CI" }, { kind: "button", action: "run" }],
        },
      },
    }];
  }, { hasTouch: true });
  const strip = page.getByRole("region", { name: "Pinned widgets" });
  const action = strip.getByRole("button", { name: "Run", exact: true });
  const details = strip.getByRole("button", { name: "Details for CI", exact: true });
  for (const width of [320, 1000]) {
    await page.setViewportSize({ width, height: 720 });
    await action.waitFor();
    await details.waitFor();
    const [actionBox, detailBox] = await Promise.all([action.boundingBox(), details.boundingBox()]);
    assert(actionBox && detailBox, `composed actions disappeared at ${width}px`);
    assert.equal(actionBox.y, detailBox.y);
    assert(actionBox.width >= 44 && actionBox.height >= 44);
    assert(detailBox.width >= 44 && detailBox.height >= 44);
    assert(await strip.evaluate((node) => node.scrollWidth <= node.clientWidth));
  }
  await action.tap();
  await page.getByTestId("workbench-status").getByText("OK · Action performed", { exact: true }).waitFor();
  const request = calls.find(({ request }) => request.action === "widget.activate").request;
  assert.deepEqual([request.workspace_id, request.widget, request.action_id], [userWorkspace.id, "ci", "run"]);
});

test("pinned widget overflow keeps a compact desktop row and returns keyboard focus", async (t) => {
  const widgets = Array.from({ length: 7 }, (_, index) => {
    const name = "Check " + (index + 1);
    return {
      id: "check-" + (index + 1), name, pinned: true,
      definition: {
        sources: [], rules: [], actions: [{ id: "run", label: name, kind: "diff" }],
        display: { style: "button", primary_action: "run", appearance: { width: 164 } },
      },
    };
  });
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.widgets = widgets;
  });
  await page.setViewportSize({ width: 1440, height: 800 });
  const strip = page.getByRole("region", { name: "Pinned widgets" });
  const last = strip.getByRole("button", { name: "Check 7", exact: true });
  await last.focus();
  await page.setViewportSize({ width: 790, height: 800 });
  const more = strip.getByRole("button", { name: "More widgets", exact: true });
  await more.waitFor();
  assert(await more.evaluate((node) => node === document.activeElement));
  assert.equal(await strip.evaluate((node) => node.offsetHeight), 34);
  assert(!(await last.isVisible()));
  await more.press("Enter");
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.waitFor();
  assert.equal(await settings.getByRole("button", { name: "Custom widgets", exact: true }).getAttribute("aria-current"), "true");
  await settings.getByRole("group", { name: "Choose widget" }).getByRole("button", { name: "Check 7", exact: true }).press("Enter");
  await settings.getByRole("article").getByRole("heading", { name: "Check 7", exact: true }).waitFor();
  assert(await settings.getByRole("article").getByRole("button", { name: "Check 7", exact: true }).isEnabled());
  assert(!calls.some(({ request }) => request.action === "widget.activate"));
  await page.keyboard.press("Escape");
  await settings.waitFor({ state: "hidden" });
  assert(await more.evaluate((node) => node === document.activeElement));
  await page.setViewportSize({ width: 1440, height: 800 });
  await last.waitFor();
  assert(!await more.isVisible());
  assert(await strip.evaluate((node) => node.contains(document.activeElement)));
  await page.setViewportSize({ width: 350, height: 800 });
  await more.waitFor();
  assert(await strip.evaluate((node) => node.scrollWidth <= node.clientWidth));
  assert(!(await last.isVisible()));
  const first = strip.getByRole("button", { name: "Check 1", exact: true });
  assert(await first.evaluate((node) => node.offsetHeight >= 44));
  await first.click();
  await page.getByTestId("workbench-status").getByText("OK · Action performed", { exact: true }).waitFor();
  assert(!await page.getByRole("dialog", { name: "Widget output" }).isVisible());
  const invocation = calls.find(({ request }) => request.action === "widget.activate").request;
  assert.deepEqual([invocation.workspace_id, invocation.revision, invocation.widget, invocation.action_id],
    [userWorkspace.id, 3, "check-1", null]);
});

test("widget dismissal restores More widgets after reordering and falls back when the footer is removed", async (t) => {
  const widgets = Array.from({ length: 7 }, (_, index) => {
    const name = "Check " + (index + 1);
    return {
      id: "check-" + (index + 1), name, pinned: true,
      definition: {
        sources: [], rules: [], actions: [{ id: "run", label: name, kind: "diff" }],
        display: { style: "button", primary_action: "run", appearance: { width: 164 } },
      },
    };
  });
  const { page, state } = await start(t, userWorkspace, async (page, state) => {
    state.settings.document.widgets = widgets;
    await page.route("**/api/v2/actions/widget.activate", async (route) => {
      const response = await route.fetch();
      const payload = await response.json();
      payload.result = rpc("WidgetAction", {
        Output: { label: "Detailed check", level: "ok", details: [["Status", "Ready"]] },
      });
      await route.fulfill({ response, json: payload });
    });
  });
  await page.setViewportSize({ width: 320, height: 400 });
  const strip = page.getByRole("region", { name: "Pinned widgets" });
  const opener = strip.getByRole("button", { name: "Check 1", exact: true });
  const more = strip.getByRole("button", { name: "More widgets", exact: true });
  const output = page.getByRole("dialog", { name: "Widget output" });
  const updateWidgets = async (widgets) => {
    state.settings = { ...state.settings, revision: state.settings.revision + 1,
      document: { ...state.settings.document, widgets } };
    await page.evaluate(() => refreshWorkspaceSurface(workspaceId, true));
  };
  await opener.press("Enter");
  await output.getByText("Ready", { exact: true }).waitFor();
  await updateWidgets([...widgets].reverse());
  assert(!(await opener.isVisible()));
  await page.keyboard.press("Escape");
  await output.waitFor({ state: "hidden" });
  await page.waitForFunction((node) => node === document.activeElement, await more.elementHandle());
  await updateWidgets(widgets);
  await opener.press("Enter");
  await output.waitFor();
  await updateWidgets([]);
  await strip.waitFor({ state: "hidden" });
  await page.keyboard.press("Escape");
  await output.waitFor({ state: "hidden" });
  await page.waitForFunction(() => document.activeElement?.id === "terminal-capture");
});

test("pinned widget readout opens its result and restores a refreshed shortcut", async (t) => {
  const widget = { id: "health", name: "Service health", pinned: true, definition: { sources: [] } };
  let label = "Healthy";
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    state.settings.document.widgets = [widget];
    await page.route("**/api/v2/actions/widget.results", (route) => route.fulfill({ json: {
      cursor: fixture.cursor, result: rpc("WidgetResults", [{ id: widget.id, result: {
        label, level: "ok", details: [["Local server", "Listening"]],
      } }]),
    } }));
  });
  await page.setViewportSize({ width: 900, height: 800 });
  const pinned = page.getByRole("region", { name: "Pinned widgets" });
  const shortcut = pinned.getByRole("button", { name: widget.name, exact: true });
  await pinned.getByText("OK · Healthy", { exact: true }).waitFor();
  assert.equal(await shortcut.locator(":scope > .widget-indicator:first-child").count(), 1);
  assert.equal(await pinned.locator('article[data-layout="standalone"]').count(), 1);
  const original = await shortcut.elementHandle();
  await shortcut.press("Enter");
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const selected = settings.getByRole("group", { name: "Choose widget" }).getByRole("button", { name: widget.name, exact: true });
  await settings.getByRole("article").getByRole("heading", { name: widget.name, exact: true }).waitFor();
  assert.equal(await selected.getAttribute("aria-current"), "true");
  await settings.getByText("Listening", { exact: true }).waitFor();
  label = "Healthy after refresh " + "long reported status ".repeat(20);
  await page.evaluate(() => refreshWorkspaceSurface(workspaceId, true));
  assert(!(await original.evaluate((node) => node.isConnected)));
  await page.keyboard.press("Escape");
  await settings.waitFor({ state: "hidden" });
  await page.waitForFunction((name) =>
    document.activeElement?.matches("#pinned-widgets .widget-strip-detail") && document.activeElement.querySelector(".widget-strip-label")?.textContent === name, widget.name);
  assert.equal(await pinned.evaluate((node) => node.offsetHeight), 34);
  assert(!calls.some(({ request }) => request.action === "widget.activate"));
});

test("widget reports scroll from the settings header in compact viewports", async (t) => {
  const name = "Service readings";
  const { page } = await start(t, userWorkspace, async (page, state) => {
    state.settings.document.widgets = [{ id: "service", name, pinned: true, definition: { sources: [] } }];
    await page.emulateMedia({ colorScheme: "dark" });
    await page.route("**/api/v2/actions/widget.results", (route) => route.fulfill({ json: {
      cursor: fixture.cursor, result: rpc("WidgetResults", [{ id: "service", result: {
        label: "Ready", level: "ok",
        details: Array.from({ length: 18 }, (_, i) => ["Reading " + (i + 1), i === 17
          ? "Check the configured workspace. ".repeat(18) + "End of the report." : "Value " + (i + 1)]),
      } }]),
    } }));
  }, { ignoreDefaultArgs: ["--hide-scrollbars"] });
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const scrollerId = "settings-content";
  const scroller = settings.locator("#" + scrollerId);
  for (const width of [768, 390]) {
    await page.setViewportSize({ width, height: 480 });
    await page.getByRole("region", { name: "Pinned widgets" }).getByRole("button", { name, exact: true }).click();
    await settings.getByText("Reading 1", { exact: true }).waitFor();
    const close = settings.getByRole("button", { name: "Close", exact: true });
    await close.focus();
    await page.keyboard.press("Home");
    const heading = settings.getByRole("heading", { name: "Custom widgets", exact: true });
    const headingBefore = await heading.boundingBox();
    assert(await close.evaluate((node) => node.matches(":focus-visible")));
    await page.keyboard.press("PageDown");
    await page.waitForFunction((id) => document.getElementById(id).scrollTop > 0, scrollerId, { timeout: 5000 });
    assert.deepEqual(await heading.boundingBox(), headingBefore);
    await page.keyboard.press("End");
    await page.waitForFunction((id) => {
      const area = document.getElementById(id);
      return Math.abs(area.scrollTop + area.clientHeight - area.scrollHeight) < 2;
    }, scrollerId, { timeout: 5000 });
    const reportTail = await settings.locator("dd").filter({ hasText: "End of the report." }).evaluate((node, id) => {
      const area = document.getElementById(id).getBoundingClientRect();
      const lastLine = document.createRange();
      const text = node.lastChild;
      lastLine.setStart(text, text.length - "End of the report.".length);
      lastLine.setEnd(text, text.length);
      const tail = lastLine.getBoundingClientRect();
      const dialog = node.closest("dialog");
      const header = dialog.querySelector(":scope > header").getBoundingClientRect();
      return {
        top: Math.max(area.top, header.bottom),
        bottom: Math.min(area.bottom, dialog.getBoundingClientRect().bottom),
        tailTop: tail.top,
        tailBottom: tail.bottom,
      };
    }, scrollerId);
    assert(reportTail.tailTop >= reportTail.top && reportTail.tailBottom <= reportTail.bottom,
      `report tail at ${width}px: ${JSON.stringify(reportTail)}`);
    const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
    if (capture && width === 768) {
      await settings.screenshot({ path: join(capture, "browser-widget-report-keyboard-end.png") });
    }
    await page.keyboard.press("Home");
    assert.equal(await scroller.evaluate((node) => node.scrollTop), 0);
    assert(await close.evaluate((node) => node === document.activeElement));
    await page.keyboard.press("Escape");
    await settings.waitFor({ state: "hidden" });
  }
});

test("widget refresh keeps Settings dismissible and adopts the result after reopening", async (t) => {
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    await page.emulateMedia({ colorScheme: "dark" });
    state.settings.document.widgets = [{
      id: "checks", name: "Checks", pinned: true,
      definition: { sources: [], rules: [], actions: [], display: {} },
    }];
  }, { deviceScaleFactor: 1.5 });
  await page.setViewportSize({ width: 940, height: 720 });
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  const opener = page.getByRole("button", { name: "Workspace settings", exact: true });
  const settings = page.getByRole("dialog", { name: "Workspace settings", exact: true });
  const openWidget = async () => {
    await opener.press("Enter");
    await settings.getByRole("button", { name: "Custom widgets", exact: true }).press("Enter");
  };
  await page.waitForFunction((id) => activeWorkspace?.id === id, userWorkspace.id);
  await openWidget();
  const report = settings.locator("#widget-settings-list");
  await report.getByText("OK · Healthy", { exact: true }).waitFor();
  const refresh = report.getByRole("button", { name: "Refresh result", exact: true });
  const pending = report.getByText("Refreshing widget result…", { exact: true });
  let release;
  let entered = false;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const completed = page.waitForResponse((response) =>
    response.headers()["x-fixture-widget-refresh"] === "complete");
  await page.route("**/api/v2/actions/widget.refresh", async (route) => {
    entered = true;
    await held;
    const response = await route.fetch();
    const snapshot = await response.json();
    snapshot.result = rpc("WidgetResults", [{ id: "checks", result: {
      label: "Refreshed without blocking Settings", level: "ok", details: [],
    } }]);
    await route.fulfill({ response, json: snapshot, headers: { "x-fixture-widget-refresh": "complete" } });
  }, { times: 1 });
  await refresh.press("Enter");
  await poll(() => entered);
  await pending.waitFor();
  if (capture) await page.screenshot({ path: join(capture, "browser-widget-refresh-dismissible.png") });
  assert(await refresh.evaluate((node) => node === document.activeElement));
  await page.keyboard.press("Escape");
  await settings.waitFor({ state: "hidden" });
  assert(await opener.evaluate((node) => node === document.activeElement));

  await openWidget();
  await pending.waitFor();
  assert(await refresh.isDisabled());
  await refresh.press("Enter");
  assert(!calls.some(({ request }) => request.action === "widget.refresh"));
  await settings.getByRole("button", { name: "Close", exact: true }).click();
  await settings.waitFor({ state: "hidden" });

  await openWidget();
  await pending.waitFor();
  release();
  await afterBrowserReply(page, await completed);
  await report.getByText("OK · Refreshed without blocking Settings", { exact: true }).waitFor();
  await pending.waitFor({ state: "hidden" });
  assert(await refresh.isEnabled());
  assert.equal(await settings.locator("#settings-status").textContent(), "");
  assert(await settings.getByRole("button", { name: "Custom widgets", exact: true })
    .evaluate((node) => node === document.activeElement));
  assert.equal(calls.filter(({ request }) => request.action === "widget.refresh").length, 1);
  if (capture) await page.screenshot({ path: join(capture, "browser-widget-refresh-restored.png") });
});

test("a changed widget clears its last-read timestamp before the next result", async (t) => {
  const { page } = await start(t, userWorkspace, async (_page, state) => {
    state.settings.document.widgets = [{
      id: "checks", name: "Checks", pinned: true,
      definition: { sources: [], rules: [], actions: [], display: {} },
    }];
  });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings", exact: true });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  const report = settings.locator("#widget-settings-list");
  await report.getByText(/^Last read · \d\d:\d\d:\d\d UTC$/).waitFor();
  await page.route("**/api/v2/actions/widget.results", (route) => route.abort());
  await report.getByRole("button", { name: "Edit widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "Edit widget" });
  await editor.getByLabel("Widget name").fill("Renamed checks");
  await editor.getByRole("button", { name: "Save widget", exact: true }).click();
  await settings.getByText("Widget saved.", { exact: true }).waitFor();
  assert.equal(await report.getByRole("heading").first().textContent(), "Renamed checks");
  assert.equal(await report.locator(".widget-result-freshness").textContent(), "Last read · Unavailable");
});

test("widget refresh keeps focus on the same action when other widgets share its label", async (t) => {
  const widgets = ["Unit checks", "Service checks"].map((name, index) => ({
    id: `checks-${index}`, name, pinned: true,
    definition: {
      sources: [], rules: [], actions: [{ id: "run", label: "Run tests", kind: "diff" }],
      display: { style: "button", primary_action: "run" },
    },
  }));
  let status = "Ready";
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    state.settings.document.widgets = widgets;
    await page.route("**/api/v2/actions/widget.results", (route) => route.fulfill({ json: {
      cursor: fixture.cursor,
      result: rpc("WidgetResults", widgets.map(({ id }) => ({ id, result: { label: status, level: "ok", details: [] } }))),
    } }));
  });
  const pinned = page.getByRole("region", { name: "Pinned widgets" });
  const control = pinned.getByRole("button", { name: "Service checks · Run tests", exact: true });
  await control.focus();
  status = "Rechecked";
  await page.evaluate(() => refreshWorkspaceSurface(workspaceId, true));
  await control.getByText("OK · Rechecked", { exact: true }).waitFor();
  assert(await control.evaluate((node) => node === document.activeElement));
  await page.keyboard.press("Enter");
  await poll(() => calls.some(({ request }) => request.action === "widget.activate" && request.widget === "checks-1"));
});

test("settings and widget editor navigation and headings keep shared icons and visible names", async (t) => {
  const { page } = await start(t);
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const editor = page.getByRole("dialog", { name: "New widget" });
  const settingsRail = settings.getByRole("navigation", { name: "Settings sections" });
  const widgetRail = editor.getByRole("navigation", { name: "Widget editor sections" });
  const settingsIcons = {
    Workspace: "folder", "Launch presets": "launch", "Pane widgets": "split", "Custom widgets": "board",
    Diagnostics: "activity", Preferences: "settings", Templates: "copy",
  };
  const widgetIcons = { Definition: "output", Appearance: "sun", Elements: "board", Advanced: "settings" };
  const settingsHeadings = {
    Diagnostics: "Diagnostics and activity", Templates: "Widget templates",
  };
  const checkIcon = async (control, label, icon) => {
    assert.equal(await control.innerText(), label);
    assert(await control.evaluate((node, icon) => {
      const glyph = getComputedStyle(node, "::before");
      return glyph.maskImage.includes("/workbench-icons/" + icon + ".svg")
        && glyph.height === "14px" && node.scrollWidth <= node.clientWidth + 1;
    }, icon), `Missing or clipped icon for ${label}`);
  };
  const checkWideRail = async (rail, boardShortcut = false) => {
    const sizes = await rail.evaluate((node) => {
      const rail = node.getBoundingClientRect();
      const dialog = node.closest("dialog");
      const modal = dialog.getBoundingClientRect();
      const header = dialog.firstElementChild.getBoundingClientRect();
      return {
        inset: rail.left - modal.left,
        gap: rail.top - header.bottom,
        buttons: [...node.querySelectorAll("button")].map((button) => {
          const rect = button.getBoundingClientRect();
          return { x: rect.x - rail.x, y: rect.y - rail.y, height: rect.height };
        }),
      };
    });
    assert.equal(sizes.inset, 13);
    assert.equal(sizes.gap, 12);
    if (boardShortcut) {
      for (const name of ["This workspace", "This client"]) {
        await rail.getByRole("group", { name, exact: true }).getByText(name, { exact: true }).waitFor();
      }
      for (const [i, button] of sizes.buttons.entries()) {
        assert.equal(button.x, 9);
        assert.equal(button.height, 29);
        if (i > 0) assert(button.y >= sizes.buttons[i - 1].y + 35);
      }
    } else {
      for (const [index, button] of sizes.buttons.entries()) {
        assert.deepEqual(button, { x: 9, y: 9 + index * 35, height: 29 });
      }
    }
  };
  const check = async (dialog, rail, icons, headings = {}) => {
    for (const [label, icon] of Object.entries(icons)) {
      const button = rail.getByRole("button", { name: label, exact: true });
      await checkIcon(button, label, icon);
      await button.press("Enter");
      const name = headings[label] ?? label;
      const heading = dialog.getByRole("heading", { name, exact: true });
      await checkIcon(heading, name, icon);
      assert.equal(await heading.evaluate((node) => getComputedStyle(node).fontSize), "14px", name);
    }
  };
  await page.setViewportSize({ width: 1100, height: 800 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  assert.deepEqual(await page.locator("dialog[aria-labelledby]").evaluateAll((dialogs) =>
    dialogs.flatMap((dialog) => {
      const heading = document.getElementById(dialog.getAttribute("aria-labelledby"));
      return heading?.classList.contains("dialog-icon") && heading.dataset.icon ? [] : [dialog.id];
    })), []);
  await checkWideRail(settingsRail, true);
  await check(settings, settingsRail, settingsIcons, settingsHeadings);
  for (const [id, icon] of [
    ["new-widget", "add"], ["open-settings-sharing", "sharing"],
    ["sharing-heading", "sharing"], ["status-editor-heading", "activity"],
    ["apply-sharing", "check"], ["add-widget-element", "add"],
  ]) {
    assert.equal(await page.locator("#" + id).getAttribute("data-icon"), icon);
  }
  await page.setViewportSize({ width: 320, height: 720 });
  await check(settings, settingsRail, settingsIcons, settingsHeadings);
  for (const [width, columns] of [[320, 2], [470, 3], [584, 4], [640, 4], [743, 5]]) {
    await page.setViewportSize({ width, height: 720 });
    const buttons = settingsRail.getByRole("button");
    const mismatched = await buttons.evaluateAll((items) => items.flatMap((button) => {
      const height = button.getBoundingClientRect().height;
      const overflow = button.scrollWidth - button.clientWidth;
      return overflow > 1 || height !== 29 ? [{ label: button.textContent, height, overflow }] : [];
    }));
    assert.deepEqual(mismatched, [], `Settings navigation at ${width}px`);
    for (const name of ["This workspace", "This client"]) {
      const group = settingsRail.getByRole("group", { name, exact: true });
      const tops = await group.getByRole("button").evaluateAll((items) => items.map((button) => button.getBoundingClientRect().top));
      assert.deepEqual(tops.map((top) => Math.round(top - tops[0])),
        tops.map((_, index) => Math.floor(index / columns) * 37), `Settings navigation rows at ${width}px for ${name}`);
    }
    const current = settingsRail.getByRole("button", { name: "Templates", exact: true });
    assert(await current.evaluate((button) => {
      const style = getComputedStyle(button);
      return button.getAttribute("aria-current") === "true" && style.boxShadow.startsWith("rgb") &&
        style.boxShadow.endsWith("2px 0px 0px 0px inset") && style.outlineStyle === "none";
    }));
  }
  await page.setViewportSize({ width: 320, height: 720 });
  await settingsRail.getByRole("button", { name: "Custom widgets", exact: true }).press("Enter");
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  assert.equal((await editor.boundingBox()).height, 696, "compact Widget Editor shell");
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.setViewportSize({ width: 320, height: 640 });
    await page.screenshot({ path: join(capture, "browser-widget-frame-compact.png") });
    await page.setViewportSize({ width: 320, height: 720 });
  }
  await check(editor, widgetRail, widgetIcons);
  for (const [label, icon] of [["Back to Settings", "chevron-left"], ["Preview widget", "search"], ["Save widget", "save"]]) {
    const button = editor.getByRole("button", { name: label, exact: true });
    assert.equal(await button.getAttribute("data-icon"), icon);
    assert((await page.request.get(new URL("/workbench-icons/" + icon + ".svg", page.url()).href)).ok());
  }
  await page.setViewportSize({ width: 1100, height: 800 });
  await checkWideRail(widgetRail);
  await check(editor, widgetRail, widgetIcons);
});

test("Preferences keeps labels and controls aligned at phone and desktop widths", async (t) => {
  const { page } = await start(t);
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Preferences", exact: true }).click();
  const theme = settings.getByRole("combobox", { name: "Theme", exact: true });
  const agent = settings.getByRole("combobox", { name: "Default agent for new workspaces" });
  const font = settings.getByRole("slider", { name: "Terminal font size" });
  for (const [width, compact] of [[320, true], [1100, false]]) {
    await page.setViewportSize({ width, height: 720 });
    const measurements = await Promise.all([theme, agent, font].map((control) =>
      control.evaluate((input) => {
        const label = input.labels[0].getBoundingClientRect();
        const field = input.getBoundingClientRect();
        return { x: field.x, stacked: label.bottom <= field.top, inline: label.right <= field.left };
      })));
    assert(measurements.every(({stacked, inline}) => compact ? stacked : inline), `${width}px`);
    if (!compact) {
      assert(measurements.every(({x}) => Math.abs(x - measurements[0].x) <= 1));
      // The row draws the frame, so the exact value needs none that would touch it.
      assert.equal(await settings.locator("#preference-font-value")
        .evaluate((input) => getComputedStyle(input).borderTopWidth), "0px", `${width}px`);
    }
    assert(await font.evaluate((input) => {
      const exact = input.parentElement.querySelector("#preference-font-value");
      const bounds = exact.getBoundingClientRect();
      return bounds.left >= input.getBoundingClientRect().right &&
        bounds.right <= input.parentElement.getBoundingClientRect().right &&
        getComputedStyle(input).accentColor !== "auto";
    }));
  }
  await theme.selectOption("light");
  await agent.selectOption("claude");
  assert.equal(await font.inputValue(), "14");
  await font.press("Home");
  assert.equal(await font.inputValue(), "8");
  await font.press("End");
  assert.equal(await settings.locator("#preference-font-value").inputValue(), "32");
  await font.press("ArrowLeft");
  assert.equal(await settings.locator("#preference-font-value").inputValue(), "31.5");
  const fieldFocused = (input) => document.activeElement === input &&
    getComputedStyle(input).outlineStyle === "solid";
  assert(await font.evaluate(fieldFocused));
  await font.press("Tab");
  assert(await settings.locator("#preference-font-value").evaluate(fieldFocused));
  for (const summary of await settings.locator("#settings-preference-fields > details > summary").all()) {
    assert(await summary.evaluate((node) => getComputedStyle(node).cursor === "pointer"));
    await summary.press("Enter");
    assert(await summary.evaluate((node) => node.parentElement.open));
    await summary.press("Enter");
  }
  await page.reload();
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  await settings.getByRole("button", { name: "Preferences", exact: true }).click();
  assert.equal(await theme.inputValue(), "light");
  assert.equal(await agent.inputValue(), "claude");
  assert.equal(await font.inputValue(), "31.5");
});

test("Workspace settings stack labels on phones and align fields at wider widths", async (t) => {
  const { page } = await start(t);
  await page.emulateMedia({ colorScheme: "dark" });
  await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
  await page.getByRole("button", { name: "Workspace settings", exact: true }).press("Enter");
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const close = settings.getByRole("button", { name: "Close", exact: true });
  const name = settings.getByRole("textbox", { name: "Workspace name" });
  const percent = settings.getByRole("spinbutton", { name: "Agent column width (%)" });
  await percent.waitFor();
  for (const [width, compact] of [[320, true], [1100, false]]) {
    await page.setViewportSize({ width, height: 640 });
    const shell = await settings.boundingBox();
    assert.equal(shell.height, 616, `Settings height at ${width}px`);
    assert.equal(shell.y, 12, `Settings top at ${width}px`);
    if (compact) {
      const cancel = await settings.getByRole("button", { name: "Cancel", exact: true }).boundingBox();
      const save = await settings.getByRole("button", { name: "Save shared settings", exact: true }).boundingBox();
      assert.equal(save.width, cancel.width);
      assert(Math.abs(shell.y + shell.height - (save.y + save.height) - 13) <= 1);
    }
    const fields = await name.or(percent).evaluateAll((inputs) => inputs.map((input) => {
      const label = input.labels[0].getBoundingClientRect();
      const rect = input.getBoundingClientRect();
      return { x: rect.x, height: rect.height, above: label.bottom <= rect.top, beside: label.right <= rect.left };
    }));
    assert.equal(fields.length, 2);
    assert.equal(fields[0].x, fields[1].x);
    assert(fields.every((field) => compact ? field.above : field.beside), `${width}px`);
    assert(fields.every((field) => field.height === 34), `${width}px`);
    await close.focus();
    const button = await close.evaluate((node) => {
      const rect = node.getBoundingClientRect();
      const header = node.parentElement.getBoundingClientRect();
      const dialog = node.closest("dialog").getBoundingClientRect();
      const style = getComputedStyle(node);
      const icon = getComputedStyle(node, "::before");
      const underline = getComputedStyle(node, "::after");
      return {
        target: Math.min(rect.width, rect.height),
        inset: dialog.right - rect.x - rect.width / 2,
        verticalOffset: rect.y + rect.height / 2 - header.y - header.height / 2,
        usesCloseIcon: icon.maskImage.includes("/workbench-icons/close.svg") && icon.height === "14px",
        focusUnderlined: node.matches(":focus-visible") && underline.width === "10px" &&
          style.outlineStyle === "none" && style.borderTopWidth === "0px" &&
          style.backgroundColor === "rgba(0, 0, 0, 0)",
      };
    });
    assert.equal(button.target, compact ? 44 : 29);
    assert(Math.abs(button.inset - (compact ? 35 : 27.5)) <= 1, JSON.stringify(button));
    assert(Math.abs(button.verticalOffset) <= 1, JSON.stringify(button));
    assert(button.usesCloseIcon && button.focusUnderlined, JSON.stringify(button));
    const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
    if (capture) {
      const screenshot = compact ? "browser-settings-navigation-compact.png" : "browser-workspace-settings-close.png";
      await page.screenshot({ path: join(capture, screenshot) });
    }
  }
  await page.setViewportSize({ width: 320, height: 420 });
  const title = settings.getByRole("heading", { name: "Workspace settings", exact: true });
  // The resize handler can recenter the dialog when it changes the scrollbar gutter.
  const shortHeader = await title.evaluate((heading) => {
    const dialog = heading.closest("dialog").getBoundingClientRect();
    const title = heading.getBoundingClientRect();
    const close = heading.parentElement.querySelector("[data-close]").getBoundingClientRect();
    const titleCenter = title.y + title.height / 2;
    return {
      inset: title.x - dialog.x,
      verticalInset: titleCenter - dialog.y,
      closeCenterOffset: titleCenter - close.y - close.height / 2,
    };
  });
  assert.equal(shortHeader.inset, 13);
  assert(Math.abs(shortHeader.verticalInset - 27.5) <= 1);
  assert(Math.abs(shortHeader.closeCenterOffset) <= 1);
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-short-settings-header.png") });
  await close.press("Enter");
  await settings.waitFor({ state: "hidden" });
});

test("settings opens the current workspace Agent Board with keyboard focus", async (t) => {
  const { page, calls } = await start(t);
  const terminal = page.getByRole("textbox", { name: "Interactive terminal" });
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const rail = settings.getByRole("navigation", { name: "Settings sections" });
  const shortcut = rail.getByRole("button", { name: "Agent Board", exact: true });
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const heading = board.getByRole("heading", { name: "Agent Board", exact: true });
  for (const width of [1100, 320]) {
    await page.setViewportSize({ width, height: 720 });
    await page.getByRole("button", { name: "Workspace settings", exact: true }).press("Enter");
    await shortcut.waitFor({ timeout: 1500 });
    assert(await shortcut.evaluate((node) =>
      getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/board.svg") &&
      !node.hasAttribute("aria-current") && node.scrollWidth <= node.clientWidth + 1));
    assert.equal((await shortcut.boundingBox()).height, 29);
    await shortcut.press("Enter");
    await settings.waitFor({ state: "hidden" });
    await heading.waitFor();
    assert(await heading.evaluate((node) => node === document.activeElement));
    assert.equal(await page.locator("#workspace-name").textContent(), userWorkspace.name);
    await poll(() => calls.some(({ request }) =>
      request.action === "agent.board" && request.workspace_id === userWorkspace.id));
    await page.locator("#workspace-views").getByRole("button", { name: "Terminals", exact: true }).press("Enter");
    assert(await terminal.evaluate((node) => node === document.activeElement));
  }
  assert(!calls.some(({ request }) => request.action === "agent.dispatch"));
});

test("settings disables the Agent Board shortcut until a pending save finishes", async (t) => {
  const { page } = await start(t);
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  await page.route("**/api/v2/actions/settings.update", async (route) => {
    await held;
    await route.continue();
  });
  await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const shortcut = settings.getByRole("button", { name: "Agent Board", exact: true });
  await page.waitForFunction(() => !document.getElementById("settings-open-board").disabled);
  await settings.getByRole("button", { name: "Save shared settings" }).click();
  await page.waitForFunction(() => document.getElementById("settings").dataset.busy === "true");
  assert(await shortcut.isDisabled());
  release();
  await settings.getByText("Shared settings saved.", { exact: true }).waitFor();
  await page.waitForFunction(() => !document.getElementById("settings").dataset.busy);
  assert(await shortcut.isEnabled());
});
