const assert = require("node:assert/strict");
const { join } = require("node:path");
const { test } = require("node:test");
const { fixture, poll, rpc, start, userWorkspace, uuid } = require("./fixture.cjs");

test("widget editor keeps full touch targets at tablet and phone widths", async (t) => {
  const { page } = await start(t);
  await page.setViewportSize({ width: 900, height: 720 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const footer = page.locator("#widget-editor-footer");
  const actions = ["Back to Settings", "Preview widget", "Save widget"]
    .map((name) => footer.getByRole("button", { name, exact: true }));
  const buttons = [...actions];
  for (const id of ["#load-widget-template", "#save-template-from-widget"]) buttons.push(page.locator(id));
  for (const button of buttons) {
    assert.equal((await button.boundingBox()).height, 29);
    assert(await button.evaluate((node) => getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/")));
  }
  const definition = page.getByRole("navigation", { name: "Widget editor sections" })
    .getByRole("button", { name: "Definition", exact: true });
  assert.equal((await definition.boundingBox()).height, 29);
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.screenshot({ path: join(capture, "browser-widget-shared-buttons.png") });
  }

  await page.setViewportSize({ width: 320, height: 640 });
  const compact = await Promise.all(actions.map((button) => button.boundingBox()));
  assert(compact.every((row) => row.y === compact[0].y && row.height === 29));
  assert(compact[0].x + compact[0].width < compact[1].x && compact[1].x + compact[1].width < compact[2].x);
  assert.deepEqual(await Promise.all(actions.map((button) => button.innerText())), ["Back", "Preview", "Save"]);
  await page.getByText("Advanced field selectors", { exact: true }).click();
  const barFields = page.getByRole("textbox", { name: "Bar fields", exact: true });
  await barFields.scrollIntoViewIfNeeded();
  const fieldBounds = await barFields.locator("xpath=..").boundingBox();
  const footerBounds = await footer.boundingBox();
  assert(fieldBounds.y + fieldBounds.height <= footerBounds.y + 0.5,
    `Bar fields ends at ${fieldBounds.y + fieldBounds.height}, footer starts at ${footerBounds.y}`);
  assert.equal(await barFields.getAttribute("placeholder"), "source:field");
  if (capture) {
    await page.mouse.move(0, 0);
    await page.screenshot({ path: join(capture, "browser-widget-footer-compact.png") });
  }
  await page.setViewportSize({ width: 900, height: 720 });

  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  assert(await page.evaluate(() => matchMedia("(pointer: coarse)").matches));
  for (const button of [...buttons, definition]) {
    const { face, target } = await button.evaluate((node) => {
      const after = getComputedStyle(node, "::after");
      return {
        face: parseFloat(after.height) + parseFloat(after.borderTopWidth) + parseFloat(after.borderBottomWidth),
        target: node.getBoundingClientRect().height,
      };
    });
    assert.equal(face, 29);
    assert(target >= 44);
  }
  const pin = page.locator("#widget-pinned-label");
  const fields = ["#widget-name", "#widget-executable", "#widget-command-output"].map((id) => page.locator(id));
  for (const width of [900, 744, 320]) {
    await page.setViewportSize({ width, height: 720 });
    for (const control of [...buttons, pin, ...fields]) {
      await control.scrollIntoViewIfNeeded();
      const bounds = await control.boundingBox();
      assert(bounds.height >= 44 && bounds.width >= 44, `Touch target measured ${bounds.width} × ${bounds.height} at ${width}px`);
      assert(await control.evaluate((node) => {
        const { x, y, width, height } = node.getBoundingClientRect();
        return node.contains(document.elementFromPoint(x + width / 2, y + height / 2));
      }));
    }
  }
});

test("short widget and template editors keep Save visible while the form scrolls", async (t) => {
  const { page } = await start(t, userWorkspace, undefined, { deviceScaleFactor: 1.5 });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 320, height: 640 });
  await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  for (const [section, kind] of [["Custom widgets", "widget"], ["Templates", "template"]]) {
    await settings.getByRole("button", { name: section, exact: true }).click();
    await settings.getByRole("button", { name: "New " + kind, exact: true }).click();
    const editor = page.getByRole("dialog", { name: "New " + kind, exact: true });
    const body = editor.locator("#widget-editor-content");
    const save = editor.getByRole("button", { name: "Save " + kind, exact: true });
    const hit = (target) => target.evaluate((button) => {
      const { x, y, width, height } = button.getBoundingClientRect();
      return button.contains(document.elementFromPoint(x + width / 2, y + height / 2));
    });
    for (const height of [420, 480, 519]) {
      await page.setViewportSize({ width: 320, height });
      // Measure after the viewport resize handler has updated the page scrollbar gutter.
      await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
      await editor.getByLabel("Widget name", { exact: true }).focus();
      const bounds = await save.boundingBox();
      assert(await hit(save), `Save ${kind} must be visible from the top of the editor at ${height}px`);
      assert.equal(bounds.height, 29);
      await editor.getByLabel("Open URL", { exact: true }).focus();
      assert(await body.evaluate((node) => node.scrollTop > 0));
      assert.deepEqual(await save.boundingBox(), bounds);
      assert(await hit(save));
      if (capture && height === 420) await page.screenshot({ path: join(capture, `browser-${kind}-short-editor.png`) });
    }
    await editor.getByRole("button", { name: "Back to Settings", exact: true }).click();
    await page.setViewportSize({ width: 320, height: 640 });
  }
});

test("long live widget previews preserve the editor form and Save action", async (t) => {
  const { page } = await start(t, userWorkspace, undefined, { ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.route("**/api/v2/actions/widget.preview", (route) => route.fulfill({ json: {
    cursor: fixture.cursor, result: rpc("WidgetResult", {
      label: "Preview ready", level: "ok",
      details: Array.from({ length: 40 }, (_, i) => ["Reading " + (i + 1), "Value " + (i + 1)]),
    }),
  } }));
  await page.setViewportSize({ width: 1100, height: 720 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "New widget" });
  await editor.getByLabel("Widget name", { exact: true }).fill("Release checks");
  await editor.getByLabel("Executable", { exact: true }).fill("cargo");
  await editor.getByRole("button", { name: "Preview widget", exact: true }).click();
  const result = editor.locator("#widget-preview-result");
  await result.locator("summary").click();
  const finalReading = result.getByText("Value 40", { exact: true });
  const save = editor.getByRole("button", { name: "Save widget", exact: true });
  for (const [width, height] of [[1100, 720], [744, 480], [568, 320]]) {
    await page.setViewportSize({ width, height });
    await finalReading.scrollIntoViewIfNeeded();
    assert(await result.evaluate((node) => node.scrollTop > 0),
      `Preview details should scroll inside the result at ${width} × ${height}`);
    assert((await editor.locator("#widget-editor-content").boundingBox()).height > 0);
    assert(await save.evaluate((node) => {
      const area = node.getBoundingClientRect();
      return node.contains(document.elementFromPoint(area.x + area.width / 2, area.y + area.height / 2));
    }), `Save should remain usable at ${width} × ${height}`);
    const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
    if (capture && width === 1100) {
      await editor.screenshot({ path: join(capture, "browser-widget-long-preview.png") });
    }
  }
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  await page.setViewportSize({ width: 320, height: 420 });
  await finalReading.scrollIntoViewIfNeeded();
  assert(await finalReading.evaluate((node) => {
    const reading = node.getBoundingClientRect();
    const preview = node.closest("#widget-preview-result").getBoundingClientRect();
    return reading.top >= preview.top && reading.bottom <= preview.bottom;
  }));
  const linkField = editor.getByRole("textbox", { name: "Open URL", exact: true });
  await linkField.focus();
  assert(await linkField.evaluate((node) => {
    const field = node.getBoundingClientRect();
    const form = node.closest("#widget-editor-content").getBoundingClientRect();
    return field.height >= 44 && field.top >= form.top && field.bottom <= form.bottom + 1;
  }), "the focused touch field fits above an expanded preview");
  assert(await save.evaluate((node) => {
    const bounds = node.getBoundingClientRect();
    return node.contains(document.elementFromPoint(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2));
  }));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-widget-touch-preview.png") });
});

test("Settings and Sharing keep full-size fields and actions on wide touch screens", async (t) => {
  const { page } = await start(t);
  await page.setViewportSize({ width: 900, height: 720 });
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  assert(await page.evaluate(() => matchMedia("(pointer: coarse)").matches));
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const targets = async (selectors) => {
    for (const selector of selectors) {
      const area = await settings.locator(selector).boundingBox();
      assert(area && area.height >= 44 && area.width >= 44, `Small touch target ${selector}`);
    }
  };
  await targets(["#settings-workspace-name", "#settings-split-width"]);
  await settings.getByRole("button", { name: "Preferences", exact: true }).click();
  await targets(["#preference-theme", "#preference-agent"]);
  await settings.getByRole("button", { name: "Templates", exact: true }).click();
  await targets(['[data-file-picker="template-file"]']);
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await targets(["#open-settings-sharing"]);
  await settings.getByRole("button", { name: "Import / export", exact: true }).click();
  await targets(["#sharing-target", "#sharing-file-picker", "#sharing-preview", "#export-workspace", "#sharing-back"]);
  assert.equal(await settings.locator("#sharing-file-picker").evaluate((node) =>
    getComputedStyle(node, "::after").content), "none");
});

test("the widget Definition form aligns captions on wide screens and groups template controls", async (t) => {
  const { page } = await start(t, userWorkspace, (_, state) => {
    state.library.templates = [{ id: "git-worktree", name: "Git Worktree", definition: { display: {} } }];
  }, { deviceScaleFactor: 1.5, ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 1100, height: 800 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "New widget" });
  const definition = editor.locator("#widget-editor-definition");
  await definition.getByText("Advanced field selectors", { exact: true }).click();
  const values = definition.locator(".workspace-composer-field :is(input, select):not(#widget-template):visible");
  const offsets = await values.evaluateAll((fields) => fields.map((field) =>
    field.getBoundingClientRect().x - field.closest("label").getBoundingClientRect().x));
  assert.equal(offsets.length, 10);
  assert(Math.max(...offsets) - Math.min(...offsets) <= 1, "Definition fields should share a caption width");
  const picker = editor.getByRole("combobox", { name: "Template", exact: true });
  const load = editor.getByRole("button", { name: "Load template", exact: true });
  const pin = editor.getByRole("checkbox", { name: "Pin to workspace", exact: true }).locator("..");
  await picker.selectOption("git-worktree");
  const [widePin, wideLoad] = await Promise.all([pin.boundingBox(), load.boundingBox()]);
  assert(Math.abs(widePin.y + widePin.height / 2 - wideLoad.y - wideLoad.height / 2) <= 1);
  assert(widePin.x > wideLoad.x);

  const executable = editor.getByRole("textbox", { name: "Executable", exact: true });
  const published = editor.getByRole("textbox", { name: "Published status key", exact: true });
  const source = editor.getByRole("combobox", { name: "Source type", exact: true });
  assert((await executable.boundingBox()).y > (await source.boundingBox()).y);
  assert(!await published.isVisible());
  await page.setViewportSize({ width: 816, height: 720 });
  await source.selectOption("published");
  assert((await published.boundingBox()).y > (await source.boundingBox()).y);
  assert(!await executable.isVisible());
  await source.selectOption("command");
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.setViewportSize({ width: 920, height: 568 });
    await picker.focus();
    await editor.screenshot({ path: join(capture, "browser-widget-template-choice.png") });
  }
  await pin.getByRole("checkbox").uncheck();
  await page.setViewportSize({ width: 744, height: 720 });
  assert((await executable.boundingBox()).y >= (await source.boundingBox()).y + (await source.boundingBox()).height);
  assert(await definition.evaluate((node) => node.scrollWidth <= node.clientWidth + 1));

  await page.setViewportSize({ width: 600, height: 720 });
  const tabletTemplate = await picker.boundingBox();
  const tabletLoad = await load.boundingBox();
  const tabletPin = await pin.boundingBox();
  assert(tabletTemplate.y + tabletTemplate.height <= tabletLoad.y && tabletLoad.y + tabletLoad.height <= tabletPin.y);
  await page.setViewportSize({ width: 320, height: 720 });
  const pickerBounds = await picker.boundingBox();
  const loadBounds = await load.boundingBox();
  const pinBounds = await pin.boundingBox();
  assert(pickerBounds.y + pickerBounds.height <= loadBounds.y);
  assert(loadBounds.y + loadBounds.height <= pinBounds.y);
  assert.equal(pickerBounds.height, 34);
  assert.equal(pinBounds.height, 36);
  const pinControl = await pin.getByRole("checkbox").boundingBox();
  assert(Math.abs(pinControl.x - pinBounds.x - 9) <= 1);
  const detailOffsets = await values.evaluateAll((fields) => fields.map((field) =>
    field.getBoundingClientRect().x - field.closest("label").getBoundingClientRect().x));
  assert(Math.max(...detailOffsets) - Math.min(...detailOffsets) <= 1, "Compact fields should share a caption width");
  assert.equal((await executable.boundingBox()).y - (await source.boundingBox()).y, 42);
  assert(await editor.getByRole("combobox", { name: "Output", exact: true }).evaluate((select) => {
    const style = getComputedStyle(select);
    const context = document.createElement("canvas").getContext("2d");
    context.font = style.font;
    const available = select.clientWidth - parseFloat(style.paddingInlineEnd) - parseFloat(style.paddingInlineStart);
    return context.measureText(select.selectedOptions[0].textContent).width <= available;
  }), "The selected Output value should fit beside its caption.");
  assert.equal(loadBounds.height, 29);
  assert(await definition.evaluate((node) => node.scrollWidth <= node.clientWidth + 1));
  await load.press("Enter");
  assert(await pin.getByRole("checkbox").evaluate((node) => !node.checked));
  await pin.getByRole("checkbox").press("Space");
  assert(await pin.getByRole("checkbox").isChecked());
});

test("widget Elements focuses one card, keeps every draft, and reveals an invalid hidden element", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (page) => page.emulateMedia({ colorScheme: "dark" }),
    { ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.setViewportSize({ width: 320, height: 640 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "New widget" });
  await editor.getByLabel("Widget name").fill("Element navigation");
  await editor.getByRole("button", { name: "Elements", exact: true }).click();
  const add = editor.getByRole("button", { name: "Add label", exact: true });
  const first = editor.locator("#widget-elements fieldset").nth(0);
  const second = editor.locator("#widget-elements fieldset").nth(1);
  await add.press("Enter");
  await add.press("Enter");
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.mouse.move(0, 0);
    await editor.locator("#widget-editor-content").evaluate((area) => { area.scrollTop = 0; });
    await page.screenshot({ path: join(capture, "browser-elements-compact.png") });
    await page.setViewportSize({ width: 900, height: 720 });
    await page.screenshot({ path: join(capture, "browser-elements-wide.png") });
    await page.setViewportSize({ width: 320, height: 640 });
  }
  await second.getByLabel("Label text").fill("Second");
  assert.equal(await first.isVisible(), false);
  assert.equal(await second.isVisible(), true);
  const previous = editor.getByRole("button", { name: "Previous element", exact: true });
  const next = editor.getByRole("button", { name: "Next element", exact: true });
  const addButton = editor.getByRole("button", { name: "Add button", exact: true });
  const toggle = editor.getByRole("button", { name: "Show all elements", exact: true });
  const remove = second.getByRole("button", { name: "Remove element", exact: true });
  await editor.locator("#widget-editor-content").evaluate((area) => { area.scrollTop = 0; });
  for (const control of [add, addButton, previous, next, toggle, remove]) {
    assert.equal((await control.boundingBox()).height, 29);
  }
  assert((await addButton.boundingBox()).width >= 2 * (await add.boundingBox()).width);
  assert.equal(await previous.innerText(), "Previous");
  assert.equal(await next.innerText(), "Next");
  assert.equal(await remove.innerText(), "Remove");
  const body = await editor.locator("#widget-editor-content").boundingBox();
  const removeBounds = await remove.boundingBox();
  assert(removeBounds.y + removeBounds.height <= body.y + body.height);
  await previous.press("Enter");
  assert.equal(await first.isVisible(), true);
  assert(await next.evaluate((node) => node === document.activeElement));
  await next.press("Enter");
  assert.equal(await first.isVisible(), false);
  assert.equal(await second.getByLabel("Label text").inputValue(), "Second");

  await editor.getByRole("button", { name: "Appearance", exact: true }).click();
  await editor.getByRole("button", { name: "Save widget", exact: true }).press("Enter");
  await first.getByLabel("Label text").waitFor();
  assert(await first.getByLabel("Label text").evaluate((node) => node === document.activeElement));
  assert(!calls.some(({ request }) => request.action === "widget.create"));
  await first.getByLabel("Label text").fill("First");
  const showAll = editor.getByRole("button", { name: "Show all elements", exact: true });
  await showAll.press("Enter");
  assert.equal(await first.isVisible(), true);
  assert.equal(await second.isVisible(), true);
  await editor.getByRole("button", { name: "Show selected element", exact: true }).press("Enter");
  assert.equal(await first.isVisible(), true);
  assert.equal(await second.isVisible(), false);

  await editor.getByRole("button", { name: "Save widget", exact: true }).press("Enter");
  await settings.getByText("Widget saved.", { exact: true }).waitFor();
  const { definition } = calls.find(({ request }) => request.action === "widget.create").request.widget;
  assert.deepEqual(definition.display.elements.map(({ text }) => text), ["First", "Second"]);
});

test("widget Elements keeps compact button faces inside touch targets", async (t) => {
  const { page } = await start(t, userWorkspace, null, { hasTouch: true });
  await page.setViewportSize({ width: 320, height: 640 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "New widget" });
  await editor.getByRole("button", { name: "Elements", exact: true }).click();
  const add = editor.getByRole("button", { name: "Add label", exact: true });
  await add.tap();
  await add.tap();
  const previous = editor.getByRole("button", { name: "Previous element", exact: true });
  for (const control of [add, previous, editor.getByRole("button", { name: "Move up", exact: true })]) {
    assert((await control.boundingBox()).height >= 44);
    assert.equal(await control.evaluate((node) => {
      const after = getComputedStyle(node, "::after");
      return parseFloat(after.height) + parseFloat(after.borderTopWidth) + parseFloat(after.borderBottomWidth);
    }), 29);
  }
  await previous.tap();
  await editor.getByText("Label · 1 of 2").waitFor();
});

test("widget Elements can add by type and jump to the same draft after reordering", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.widgets = [{
      id: "worktree", name: "Worktree", pinned: true,
      definition: {
        sources: [{ id: "git", kind: "git" }],
        actions: [{ id: "diff", kind: "diff", label: "View diff" }],
        display: { elements: [
          { kind: "label", text: "Worktree" },
          { kind: "status" },
          { kind: "counter", source: "git", field: "changed_files", label: "Changed" },
          { kind: "button", action: "diff" },
        ] },
      },
    }];
  }, { deviceScaleFactor: 1.5, ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 320, height: 720 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  await page.setViewportSize({ width: 920, height: 568 });
  await settings.getByRole("button", { name: "Worktree", exact: true }).click();
  await settings.getByRole("button", { name: "Edit widget", exact: true }).click();
  const savedEditor = page.getByRole("dialog", { name: "Edit widget" });
  await savedEditor.getByRole("button", { name: "Elements", exact: true }).click();
  await savedEditor.getByRole("group", { name: "Element 1", exact: true }).getByLabel("Label text").waitFor();
  await savedEditor.getByRole("button", { name: "Show selected element", exact: true }).click();
  await savedEditor.getByRole("combobox", { name: "Go to element", exact: true })
    .selectOption({ label: "Element 4 · Button" });
  const jump = savedEditor.getByRole("button", { name: "Go to selected element", exact: true });
  await jump.click();
  if (capture) {
    await savedEditor.getByRole("combobox", { name: "Action", exact: true }).focus();
    await page.mouse.move(0, 0);
    await savedEditor.screenshot({ path: join(capture, "browser-widget-elements.png") });
  }
  await savedEditor.getByRole("button", { name: "Show all elements", exact: true }).click();
  if (capture) {
    await page.mouse.move(0, 0);
    await savedEditor.screenshot({ path: join(capture, "browser-widget-elements-all.png") });
  }
  const heading = savedEditor.getByRole("heading", { name: "Elements", exact: true });
  const actions = savedEditor.locator("#widget-editor-footer .dialog-actions");
  const body = savedEditor.locator("#widget-editor-content");
  const savedActionId = savedEditor.getByRole("group", { name: "Element 4", exact: true }).getByLabel("Action ID");
  const verifyJump = async () => {
    await body.evaluate((area) => { area.scrollTop = 0; });
    const headingBefore = await heading.boundingBox();
    const actionsBefore = await actions.boundingBox();
    await jump.click();
    assert(await body.evaluate((area) => area.scrollTop > 0));
    const focused = await savedActionId.boundingBox();
    assert.deepEqual(await heading.boundingBox(), headingBefore);
    assert.deepEqual(await actions.boundingBox(), actionsBefore);
    assert(focused.y >= headingBefore.y + headingBefore.height);
    assert(focused.y + focused.height <= actionsBefore.y);
    assert(await savedActionId.evaluate((input) => input === document.activeElement));
  };
  await verifyJump();
  if (capture) {
    await page.mouse.move(0, 0);
    await savedEditor.screenshot({ path: join(capture, "browser-widget-elements-scroll.png") });
  }
  await page.setViewportSize({ width: 320, height: 720 });
  // Wait for the resize handler to recalculate the modal scrollbar gutter.
  await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(resolve)));
  await verifyJump();
  await savedEditor.getByRole("button", { name: "Appearance", exact: true }).click();
  const appearanceHeading = savedEditor.getByRole("heading", { name: "Appearance", exact: true });
  assert.equal(await appearanceHeading.getAttribute("data-icon"), "sun");
  await savedEditor.getByRole("button", { name: "Elements", exact: true }).click();
  assert.equal(await heading.getAttribute("data-icon"), "board");
  assert.equal(await body.evaluate((area) => area.scrollTop), 0);
  await savedEditor.getByRole("button", { name: "Back to Settings", exact: true }).click();
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "New widget" });
  await editor.getByLabel("Widget name").fill("Element example");
  await editor.getByLabel("Source type", { exact: true }).selectOption("published");
  await editor.getByLabel("Published status key").fill("ci.health");
  await editor.getByLabel("Open URL").fill("https://example.test/health");
  await editor.getByRole("button", { name: "Elements", exact: true }).click();
  const element = (number) => editor.getByRole("group", { name: "Element " + number, exact: true });
  const goTo = editor.getByRole("combobox", { name: "Go to element", exact: true });
  assert.equal(await goTo.count(), 0);

  const kinds = ["label", "status", "counter", "progress", "button"];
  for (const [index, kind] of kinds.entries()) {
    const add = editor.getByRole("button", { name: "Add " + kind, exact: true });
    assert.equal((await add.boundingBox()).height, 29);
    await add.press("Enter");
    assert.equal(await element(index + 1).getByLabel("Element type").inputValue(), kind);
  }
  await editor.getByRole("button", { name: "Show all elements", exact: true }).press("Enter");
  await element(1).getByLabel("Label text").fill("Service health");
  assert.equal(await element(3).getByLabel("Source ID").inputValue(), "main");
  assert.equal(await element(3).getByLabel("Field", { exact: true }).inputValue(), "count");
  assert.equal(await element(4).getByLabel("Maximum").inputValue(), "100");
  assert(await element(5).getByLabel("Action ID").inputValue());

  await goTo.selectOption({ label: "Element 4 · Progress" });
  assert((await goTo.boundingBox()).width >= 160);
  const target = await goTo.inputValue();
  const go = editor.getByRole("button", { name: "Go to selected element", exact: true });
  await go.press("Enter");
  const field = element(4).getByLabel("Field", { exact: true });
  assert(await field.evaluate((node) => node === document.activeElement));
  await field.fill("passed");
  await element(4).getByLabel("Field label").fill("Passing checks");
  const type = element(4).getByLabel("Element type");
  await type.selectOption("counter");
  assert.equal(await field.inputValue(), "passed");
  await type.selectOption("progress");
  assert.equal(await field.inputValue(), "passed");
  assert.equal(await element(4).getByLabel("Field label").inputValue(), "Passing checks");
  const actionId = element(5).getByLabel("Action ID", { exact: true });
  const originalAction = await actionId.inputValue();
  await actionId.clear();
  await element(5).getByLabel("Action", { exact: true }).selectOption({ label: "Open link" });
  assert.equal(await actionId.inputValue(), originalAction);
  await element(4).getByRole("button", { name: "Move up" }).press("Enter");
  assert.equal(await goTo.inputValue(), target);
  assert.equal(await goTo.locator("option:checked").textContent(), "Element 3 · Progress");
  await go.press("Enter");
  assert.equal(await element(3).getByLabel("Field", { exact: true }).inputValue(), "passed");
  await element(2).getByRole("button", { name: "Remove element" }).press("Enter");
  assert.equal(await goTo.inputValue(), target);
  assert.equal(await goTo.locator("option:checked").textContent(), "Element 2 · Progress");
  assert(await element(2).getByLabel("Field", { exact: true }).evaluate((node) => node === document.activeElement));

  await editor.getByRole("button", { name: "Save widget", exact: true }).press("Enter");
  await settings.getByText("Widget saved.", { exact: true }).waitFor();
  const { definition } = calls.find(({ request }) => request.action === "widget.create").request.widget;
  assert.deepEqual(definition.display.elements.map(({ kind }) => kind), ["label", "progress", "counter", "button"]);
  assert.equal(definition.display.elements[1].field, "passed");
  assert.equal(definition.display.elements[3].action, definition.actions[0].id);
});

test("widget Appearance keeps the common control face and stacks compact fields", async (t) => {
  const { page } = await start(t, userWorkspace, (page) => page.emulateMedia({ colorScheme: "dark" }),
    { ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.setViewportSize({ width: 900, height: 720 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "New widget" });
  await editor.getByRole("button", { name: "Appearance", exact: true }).click();
  const footer = editor.locator("#widget-editor-footer");
  const icon = editor.getByRole("textbox", { name: "Icon", exact: true });
  const widthField = editor.getByRole("spinbutton", { name: "Width (px)" });
  const choices = editor.getByRole("radio");
  const faceHeights = () => choices.evaluateAll((inputs) =>
    inputs.map((input) => input.nextElementSibling.getBoundingClientRect().height));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  for (const [width, height, size] of [[320, 640, "compact"], [900, 720, "wide"]]) {
    await page.setViewportSize({ width, height });
    if (capture) {
      await page.mouse.move(0, 0);
      await page.screenshot({ path: join(capture, `browser-appearance-${size}.png`) });
    }
    assert.deepEqual(await faceHeights(), Array(12).fill(29));
    const [iconBounds, widthBounds] = await Promise.all([icon.boundingBox(), widthField.boundingBox()]);
    if (size === "compact") assert(iconBounds.y + iconBounds.height < widthBounds.y);
    else assert.equal(iconBounds.y, widthBounds.y);
    assert(widthBounds.y + widthBounds.height <= (await footer.boundingBox()).y);
  }
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  await page.setViewportSize({ width: 320, height: 640 });
  assert.deepEqual(await faceHeights(), Array(12).fill(29));
  assert(await choices.evaluateAll((inputs) =>
    inputs.every((input) => input.getBoundingClientRect().height >= 44)));
});

test("widget Definition edits common sources and Appearance previews locally", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.widgets = [{
      id: "worktree", name: "Worktree", pinned: true,
      definition: { display: { style: "badge", appearance: { accent: "#88B8FF", status: "light" } } },
    }];
  }, { deviceScaleFactor: 1.5, ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 350, height: 780 });
  await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.setViewportSize({ width: 816, height: 568 });
    await settings.getByRole("button", { name: "Worktree", exact: true }).click();
    await settings.getByRole("button", { name: "Edit widget", exact: true }).click();
    const savedEditor = page.getByRole("dialog", { name: "Edit widget" });
    await savedEditor.getByRole("button", { name: "Appearance", exact: true }).click();
    await savedEditor.getByRole("region", { name: "Appearance preview" })
      .getByText("Worktree", { exact: true }).waitFor();
    await savedEditor.screenshot({ path: join(capture, "browser-widget-appearance.png") });
    await savedEditor.getByRole("button", { name: "Back to Settings", exact: true }).click();
    await page.setViewportSize({ width: 350, height: 780 });
  }
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "New widget" });
  const save = editor.getByRole("button", { name: "Save widget" });
  assert(await save.evaluate((node) => {
    const rect = node.getBoundingClientRect();
    return document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2) === node;
  }));
  assert(await editor.evaluate((dialog) => dialog.scrollWidth <= dialog.clientWidth + 1));
  await editor.getByLabel("Widget name").fill("Project checks");
  await editor.getByLabel("Executable", { exact: true }).fill("cargo");
  await editor.getByLabel("Arguments (JSON)", { exact: true }).fill('["test","two words",""]');
  await editor.getByLabel("Refresh seconds").fill("120");
  await editor.getByLabel("Output", { exact: true }).selectOption("json");
  await editor.getByText("Advanced field selectors", { exact: true }).click();
  await editor.getByLabel("Bar fields").fill("main:json.result");
  await editor.getByLabel("Open URL").fill("https://example.test/checks");
  await editor.getByLabel("On click").selectOption({ label: "Open link" });
  await editor.getByRole("button", { name: "Appearance", exact: true }).click();
  const style = editor.getByRole("group", { name: "Style", exact: true });
  const density = editor.getByRole("group", { name: "Density", exact: true });
  const surface = editor.getByRole("group", { name: "Surface", exact: true });
  const status = editor.getByRole("group", { name: "Status display", exact: true });
  for (const group of [style, density, surface, status]) {
    assert.equal(await group.getByRole("radio").count(), 3);
  }
  await style.getByRole("radio", { name: "Badge", exact: true }).focus();
  await page.keyboard.press("ArrowRight");
  const buttonStyle = style.getByRole("radio", { name: "Button", exact: true });
  assert(await buttonStyle.isChecked());
  assert(await buttonStyle.evaluate((input) => {
    const style = getComputedStyle(input.nextElementSibling);
    return input === document.activeElement && style.outlineStyle === "none" && style.boxShadow.includes("0px -2px");
  }));
  await page.keyboard.press("Tab");
  assert(await density.getByRole("radio", { name: "Standard", exact: true })
    .evaluate((radio) => document.activeElement === radio));
  await surface.getByRole("radio", { name: "Outline", exact: true }).check();
  const sample = editor.getByRole("region", { name: "Appearance preview" });
  await sample.getByText("Project checks", { exact: true }).waitFor();
  assert.equal(await sample.locator("article").getAttribute("data-surface"), "outline");
  assert.equal(await sample.locator("article").evaluate((node) => getComputedStyle(node).outlineWidth), "1px");
  assert(!calls.some(({ request }) => request.action === "widget.preview"));
  await editor.getByRole("button", { name: "Elements", exact: true }).click();
  const add = editor.getByRole("button", { name: "Add label" });
  await add.click();
  await editor.getByLabel("Label text").fill("First");
  await add.click();
  const second = editor.getByRole("group", { name: "Element 2" });
  await second.getByLabel("Label text").fill("Second");
  await second.getByRole("button", { name: "Move up" }).press("Enter");
  const first = editor.getByRole("group", { name: "Element 1" });
  assert.equal(await first.getByLabel("Label text").inputValue(), "Second");
  assert(await first.getByRole("button", { name: "Move down" }).evaluate((node) => node === document.activeElement));
  await editor.getByRole("button", { name: "Save widget" }).click();
  await settings.getByRole("heading", { name: "Project checks", exact: true }).waitFor();
  const { definition } = calls.find(({ request }) => request.action === "widget.create").request.widget;
  assert.deepEqual(definition.sources, [{
    id: "main", kind: "command", command: { argv: ["cargo", "test", "two words", ""] },
    refresh: { interval_seconds: 120 }, output: { kind: "json" },
  }]);
  assert.deepEqual(definition.display.summary, [{ source: "main", field: "json.result" }]);
  assert.equal(definition.display.primary_action, definition.actions[0].id);
  assert.equal(definition.actions[0].url, "https://example.test/checks");
  assert.equal(definition.display.appearance.surface, "outline");
});

test("the widget Definition editor can review a library template before saving", async (t) => {
  const definition = {
    sources: [{ id: "health", kind: "published", key: "ci.health" }],
    rules: [], actions: [],
    display: { style: "led", elements: [{ kind: "label", text: "Build status" }] },
  };
  const reviewed = { id: "health-template", name: "Team health", definition };
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const { page, calls, state } = await start(t, userWorkspace, (_, state) => {
    state.library.templates = [reviewed];
  });
  await page.setViewportSize({ width: 320, height: 720 });
  await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "New widget" });
  const template = editor.getByRole("combobox", { name: "Template", exact: true });
  const load = editor.getByRole("button", { name: "Load template", exact: true });
  const id = await editor.getByLabel("Widget ID").inputValue();
  const name = editor.getByLabel("Widget name");
  await name.fill("My draft");
  await editor.getByLabel("Pin to workspace").check();
  await template.selectOption("health-template");
  assert.equal(await name.inputValue(), "My draft");
  assert.equal((await load.boundingBox()).height, 29);
  let previewPending = false;
  await page.route("**/api/v2/actions/widget.preview", async (route) => {
    previewPending = true;
    await held;
    await route.abort();
  }, { times: 1 });
  await editor.getByRole("button", { name: "Preview widget", exact: true }).press("Enter");
  await poll(() => previewPending);
  await load.press("Enter");
  release();
  await page.waitForFunction(() => !document.getElementById("widget-editor").dataset.busy);
  assert.equal(await editor.getByRole("status").innerText(), "Template loaded. Review the draft before saving.");
  assert.equal(await name.inputValue(), "Team health");
  assert.equal(await editor.getByLabel("Published status key").inputValue(), "ci.health");
  assert.equal(await editor.getByLabel("Widget ID").inputValue(), id);
  assert(await editor.getByLabel("Pin to workspace").isChecked());
  assert.equal(calls.filter(({ request }) => ["settings.update", "widget.create", "widget.template.update"].includes(request.action)).length, 0);
  await editor.getByRole("button", { name: "Appearance", exact: true }).click();
  assert(await editor.getByRole("radio", { name: "LED", exact: true }).isChecked());
  await editor.getByRole("button", { name: "Definition", exact: true }).click();
  await name.fill("Pinned team status");
  state.library = { revision: state.library.revision + 1, templates: [
    { ...reviewed, definition: { ...definition, sources: [{ id: "new", kind: "published", key: "unreviewed" }] } },
  ] };
  await editor.getByRole("button", { name: "Save widget", exact: true }).press("Enter");
  await settings.getByText("Widget saved.", { exact: true }).waitFor();
  const request = calls.find(({ request }) => request.action === "settings.update").request;
  assert.equal(request.scope, "widgets");
  assert.deepEqual(request.document.templates, [reviewed]);
  assert.deepEqual(request.document.widgets, [
    { id, name: "Pinned team status", pinned: true, template: "health-template" },
  ]);
});

test("loading another widget template during Save preserves the newer draft", async (t) => {
  const sources = (key) => [{ id: "status", kind: "published", key }];
  const first = { id: "first-template", name: "First template", definition: { sources: sources("ci.first") } };
  const second = { id: "second-template", name: "Second template", definition: { sources: sources("ci.second") } };
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const { page, state, calls } = await start(t, userWorkspace, (_, state) => {
    state.library.templates = [first, second];
    state.beforeActionReply = (data) => data.action === "settings.update" &&
      data.document.widgets[0]?.template === first.id ? held : undefined;
  });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const editor = page.locator("#widget-editor");
  const template = editor.getByRole("combobox", { name: "Template", exact: true });
  const load = editor.getByRole("button", { name: "Load template", exact: true });
  const save = editor.getByRole("button", { name: "Save widget", exact: true });
  const writes = () => calls.filter(({ request }) => request.action === "settings.update").map(({ request }) => request);
  await template.selectOption(first.id);
  await load.press("Enter");
  await save.press("Enter");
  await poll(() => writes().length === 1);
  await template.selectOption(second.id);
  await load.press("Enter");
  await editor.getByLabel("Source type", { exact: true }).selectOption("published");
  await editor.getByLabel("Published status key").fill("ci.custom");
  release();
  await editor.getByText("Widget saved. Your newer edits are still in this draft.", { exact: true }).waitFor();
  assert.equal(await editor.getByLabel("Widget name").inputValue(), second.name);
  await save.press("Enter");
  await settings.getByText("Widget saved.", { exact: true }).waitFor();
  assert.deepEqual(writes().map(({ scope, revision }) => [scope, revision]), [["widgets", 3], ["widgets", 4]]);
  assert.deepEqual(state.settings.document.templates, [first, second]);
  assert.equal(state.settings.document.widgets.length, 1);
  const [widget] = state.settings.document.widgets;
  assert.equal(widget.template, second.id);
  assert.deepEqual(widget.definition.sources, sources("ci.custom"));
});

test("Save as template copies the widget draft and retains it through a library conflict", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const existing = { id: "shared", name: "Shared template", definition: { display: {} } };
  const { page, state, calls } = await start(t, userWorkspace, (_, state) => {
    state.library.templates = [existing];
    state.beforeActionReply = (data) => data.action === "widget.template.update" ? held : undefined;
  });
  await page.setViewportSize({ width: 320, height: 720 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "New widget" });
  const button = editor.getByRole("button", { name: "Save as template", exact: true });
  const status = editor.getByRole("status");
  const template = editor.getByRole("combobox", { name: "Template", exact: true });
  await template.locator('option[value="shared"]').waitFor({ state: "attached" });
  assert.equal((await button.boundingBox()).height, 29);
  await button.press("Enter");
  assert(!calls.some(({ request }) => request.action === "widget.template.update"));

  const name = editor.getByLabel("Widget name");
  await name.fill("Reviewed draft");
  await editor.getByLabel("Source type", { exact: true }).selectOption("published");
  await editor.getByLabel("Published status key").fill("ci.health");
  await editor.getByLabel("Pin to workspace").check();
  await editor.getByRole("button", { name: "Advanced", exact: true }).click();
  const id = editor.getByLabel("Widget ID");
  await id.fill("");
  await editor.getByRole("button", { name: "Definition", exact: true }).click();

  const concurrent = { id: "concurrent", name: "New from another window", definition: { display: {} } };
  state.library = { revision: 3, templates: [existing, concurrent] };
  await page.route("**/api/v2/actions/widget.template.update", async (route) => {
    assert.equal(route.request().postDataJSON().request.revision, 2);
    await route.fulfill({ json: { cursor: fixture.cursor, result: rpc("WidgetLibraryConflict", state.library) } });
  }, { times: 1 });
  await button.press("Enter");
  await status.getByText("Template library changed", { exact: false }).waitFor();
  assert.equal(await name.inputValue(), "Reviewed draft");
  assert(await button.evaluate((node) => node === document.activeElement));
  assert.equal(await template.inputValue(), "");

  await button.press("Enter");
  await poll(() => calls.some(({ request }) => request.action === "widget.template.update"));
  await name.fill("Later edit");
  release();
  await status.getByText("Template saved.", { exact: true }).waitFor();
  assert(await editor.isVisible());
  assert.equal(await name.inputValue(), "Later edit");
  assert(await name.evaluate((node) => node === document.activeElement));
  assert.equal(await id.inputValue(), "");
  assert.equal(await template.inputValue(), "");
  assert(await editor.getByLabel("Pin to workspace").isChecked());
  const writes = calls.filter(({ request }) => /^(settings.update|widget.create|widget.update|widget.template.update)$/.test(request.action));
  assert.equal(writes.length, 1);
  const { revision, templates } = writes[0].request;
  assert.equal(revision, 3);
  assert.deepEqual(templates.slice(0, 2), [existing, concurrent]);
  const saved = templates[2];
  assert(/^template-[a-f0-9-]+$/.test(saved.id));
  assert.equal(saved.name, "Reviewed draft");
  assert.deepEqual(saved.definition.sources, [{ id: "main", kind: "published", key: "ci.health" }]);
  assert.deepEqual(Object.keys(saved).sort(), ["definition", "id", "name"]);
  assert.deepEqual(state.settings.document.widgets, []);
});

test("Save as template retries against the current library after reconnect", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const { page, state, calls } = await start(t);
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "New widget" });
  const button = editor.getByRole("button", { name: "Save as template", exact: true });
  const name = editor.getByLabel("Widget name");
  await name.fill("Keep my draft");
  let pending = false;
  await page.route("**/api/v2/actions/widget.template.update", async (route) => {
    const { request } = route.request().postDataJSON();
    assert.equal(request.revision, 2);
    pending = true;
    await held;
    await route.fulfill({ json: {
      cursor: fixture.cursor, result: rpc("WidgetLibrary", { revision: 3, templates: request.templates }),
    } });
  }, { times: 1 });
  await button.press("Enter");
  await poll(() => pending);
  const current = { id: "current", name: "Current library template", definition: { display: {} } };
  state.daemonCursor = { ...fixture.cursor, epoch: "77777777-7777-4777-8777-777777777777" };
  state.library = { revision: 1, templates: [current] };
  await page.evaluate(() => refreshAll());
  release();
  await editor.getByRole("status").getByText("The daemon reconnected.", { exact: false }).waitFor();
  assert.equal(await name.inputValue(), "Keep my draft");
  await button.press("Enter");
  await editor.getByRole("status").getByText("Template saved.", { exact: true }).waitFor();
  const { request } = calls.find(({ request }) => request.action === "widget.template.update");
  assert.equal(request.revision, 1);
  assert.deepEqual(request.templates.map(({ name }) => name), [current.name, "Keep my draft"]);
});

test("widget Advanced applies or discards complete JSON without losing the existing fields", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (page, state) => {
    state.settings.document.widgets = [{ id: "saved-health", name: "Saved health", pinned: false }];
    return page.emulateMedia({ colorScheme: "dark" });
  },
    { ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.setViewportSize({ width: 320, height: 640 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "New widget" });
  await editor.getByLabel("Widget name").fill("Advanced health");
  await editor.getByLabel("Source type", { exact: true }).selectOption("published");
  await editor.getByLabel("Published status key").fill("ci.health");
  await editor.getByLabel("Pin to workspace").check();
  await editor.getByRole("button", { name: "Advanced", exact: true }).press("Enter");
  await editor.getByLabel("Widget ID").fill("advanced-health");
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  const sourceEditor = editor.getByLabel("Sources (JSON)", { exact: true });
  assert.equal((await sourceEditor.boundingBox()).height, 82);
  if (capture) {
    await page.mouse.move(0, 0);
    await page.screenshot({ path: join(capture, "browser-advanced-compact.png") });
    await page.setViewportSize({ width: 900, height: 720 });
    await page.screenshot({ path: join(capture, "browser-advanced-wide.png") });
    await page.setViewportSize({ width: 320, height: 640 });
  }
  const openJson = editor.getByRole("button", { name: "Edit full definition", exact: true });
  await openJson.press("Enter");
  const json = editor.getByRole("textbox", { name: "Widget definition (JSON)", exact: true });
  const apply = editor.getByRole("button", { name: "Apply draft", exact: true });
  const discard = editor.getByRole("button", { name: "Discard JSON edits", exact: true });
  const save = editor.getByRole("button", { name: "Save widget", exact: true });
  assert(await json.evaluate((node) => node === document.activeElement));
  assert.deepEqual(await json.evaluate((node) => [node.selectionStart, node.scrollTop, node.scrollLeft]), [0, 0, 0]);
  assert.equal((await apply.boundingBox()).height, 29);
  const [applyBounds, discardBounds] = await Promise.all([apply.boundingBox(), discard.boundingBox()]);
  assert(Math.abs(applyBounds.y - discardBounds.y) <= 1);
  if (capture) {
    await page.mouse.move(0, 0);
    await page.screenshot({ path: join(capture, "browser-json-compact.png") });
    await page.setViewportSize({ width: 900, height: 720 });
    await page.screenshot({ path: join(capture, "browser-json-wide.png") });
    await page.setViewportSize({ width: 320, height: 640 });
  }
  const footer = editor.locator("#widget-editor-footer");
  assert.equal(await footer.getByRole("button", { name: "Apply draft", exact: true }).count(), 1);
  const saveBounds = await save.boundingBox();
  assert(saveBounds.y - applyBounds.y >= 29 && saveBounds.y - applyBounds.y <= 40);
  await json.evaluate((node) => { node.scrollTop = node.scrollHeight; });
  assert.deepEqual(await apply.boundingBox(), applyBounds);
  const original = JSON.parse(await json.inputValue());
  assert.equal(original.sources[0].key, "ci.health");
  await page.setViewportSize({ width: 320, height: 360 });
  await json.fill("{ invalid");
  await apply.press("Enter");
  assert.equal(await json.inputValue(), "{ invalid");
  assert(await json.evaluate((node) => node === document.activeElement));
  assert(await json.evaluate((node) => {
    const rect = node.getBoundingClientRect();
    return rect.top < innerHeight && rect.bottom > 0 && node.closest("dialog").scrollWidth <= node.closest("dialog").clientWidth + 1;
  }));
  await page.setViewportSize({ width: 320, height: 720 });
  await editor.getByRole("button", { name: "Appearance", exact: true }).press("Enter");
  assert(await json.isVisible());
  await save.press("Enter");
  await editor.getByRole("button", { name: "Preview widget", exact: true }).press("Enter");
  assert(!calls.some(({ request }) => ["widget.create", "widget.preview"].includes(request.action)));
  await json.press("Escape");
  assert(await json.isVisible());
  assert.equal(await json.inputValue(), "{ invalid");
  for (const [display, option] of [
    [{ style: "unknown" }, "style"],
    [{ appearance: { density: "unknown" } }, "density"],
    [{ appearance: { surface: "unknown" } }, "surface"],
    [{ appearance: { status: "unknown" } }, "status option"],
  ]) {
    const text = JSON.stringify({ display });
    await json.fill(text);
    await apply.press("Enter");
    await editor.getByRole("status").getByText("Select a supported " + option + " in the definition.").waitFor();
    assert.equal(await json.inputValue(), text);
  }
  await json.fill('{"display":{"elements":[null]}}');
  await apply.press("Enter");
  await editor.getByRole("status").getByText("Elements must be a JSON array of objects.").waitFor();
  assert.equal(await json.getAttribute("aria-invalid"), "true");
  await discard.press("Enter");
  assert(await openJson.isVisible());
  await openJson.press("Enter");
  assert.deepEqual(JSON.parse(await json.inputValue()), original);

  const changed = {
    ...original,
    display: { ...original.display, elements: [{ kind: "progress", source: "main", field: "count", max: "REPLACE_MAX" }] },
  };
  await json.fill(JSON.stringify(changed).replace('"REPLACE_MAX"', "9007199254740993"));
  await apply.press("Enter");
  assert.equal(await editor.getByLabel("Widget ID").inputValue(), "advanced-health");
  await editor.getByLabel("Widget ID").fill("saved-health");
  await save.press("Enter");
  await editor.getByRole("status").getByText("A widget with that ID already exists.").waitFor();
  assert(!calls.some(({ request }) => ["widget.create", "widget.update"].includes(request.action)));
  await editor.getByLabel("Widget ID").fill("advanced-health");
  await editor.getByRole("button", { name: "Elements", exact: true }).press("Enter");
  assert.equal(await editor.getByLabel("Maximum").inputValue(), "9007199254740993");
  await editor.getByLabel("Maximum").fill("75");
  await editor.getByRole("button", { name: "Save widget", exact: true }).press("Enter");
  await settings.getByText("Widget saved.", { exact: true }).waitFor();
  const { widget, revision } = calls.find(({ request }) => request.action === "widget.create").request;
  assert.equal(revision, 3);
  assert.equal(widget.id, "advanced-health");
  assert.equal(widget.name, "Advanced health");
  assert.equal(widget.pinned, true);
  assert.equal(widget.definition.display.elements[0].max, 75);
});

test("widget_source_preview_and_reorder uses observed keys and keeps the selected element while moving it", async (t) => {
  const { page, state, calls } = await start(t);
  await page.setViewportSize({ width: 1100, height: 720 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "New widget", exact: true });
  const source = editor.getByRole("combobox", { name: "Source type", exact: true });
  await editor.getByLabel("Widget name", { exact: true }).fill("Build health");
  await source.selectOption("command");
  await editor.getByLabel("Executable", { exact: true }).fill("fixture-check");
  await editor.getByLabel("Arguments (JSON)", { exact: true }).fill('["one argument"]');
  assert(!await editor.getByLabel("Published status key", { exact: true }).isVisible());
  const preview = editor.getByRole("button", { name: "Preview widget", exact: true });
  state.previewWidgetResult = { label: "Checks passing", level: "ok", details: [],
    observed_keys: { main: ["exit_code", "json.ready"] } };
  await preview.press("Enter");
  const keys = editor.getByRole("combobox", { name: "Observed output keys", exact: true });
  await keys.selectOption("main:json.ready");
  assert.deepEqual(calls.find(({ request }) => request.action === "widget.preview").request.definition.sources[0].command.argv,
    ["fixture-check", "one argument"]);
  await editor.getByRole("button", { name: "Use for bar", exact: true }).press("Enter");
  await editor.getByText("Preview is out of date. Preview again to check the current draft.", { exact: true }).waitFor();

  await source.selectOption("published");
  await editor.getByLabel("Published status key", { exact: true }).fill("ci.health");
  assert(!await editor.getByLabel("Executable", { exact: true }).isVisible());
  state.previewWidgetResult = { label: "Unavailable", level: "error", details: [] };
  await preview.press("Enter");
  await editor.getByText("Preview reported an error.", { exact: true }).waitFor();
  assert.equal(await editor.getByLabel("Published status key", { exact: true }).inputValue(), "ci.health");

  await editor.getByRole("button", { name: "Elements", exact: true }).press("Enter");
  await editor.getByRole("button", { name: "Add label", exact: true }).press("Enter");
  await editor.getByRole("button", { name: "Add status", exact: true }).press("Enter");
  const elements = editor.getByRole("navigation", { name: "Widget elements", exact: true });
  await elements.getByRole("button", { name: "Status element 2", exact: true }).press("Enter");
  await editor.getByRole("button", { name: "Move up", exact: true }).last().press("Enter");
  await elements.getByRole("button", { name: "Status element 1", exact: true }).waitFor();
  assert.equal(await elements.getByRole("button", { name: "Status element 1", exact: true }).getAttribute("aria-current"), "true");
});

test("widget Advanced validation reveals the invalid field and keeps its text", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (page) => page.emulateMedia({ colorScheme: "dark" }),
    { ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.setViewportSize({ width: 320, height: 640 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "New widget" });
  await editor.getByLabel("Widget name").fill("Health");
  await editor.getByRole("button", { name: "Advanced", exact: true }).press("Enter");
  const actions = editor.getByLabel("Actions (JSON)", { exact: true });
  const openJson = editor.getByRole("button", { name: "Edit full definition", exact: true });
  const preview = editor.getByRole("button", { name: "Preview widget", exact: true });
  const save = editor.getByRole("button", { name: "Save widget", exact: true });
  const status = editor.getByRole("status");
  const error = "Actions must be a JSON array of objects.";
  await actions.fill("[null]");
  await openJson.press("Enter");
  await status.getByText(error, { exact: true }).waitFor();
  assert.equal(await actions.inputValue(), "[null]");
  assert.equal(await actions.getAttribute("aria-invalid"), "true");
  assert(await actions.evaluate((node) => node === document.activeElement));

  await actions.fill("[{");
  assert.equal(await actions.getAttribute("aria-invalid"), null);
  await editor.getByRole("button", { name: "Appearance", exact: true }).press("Enter");
  assert(await editor.getByRole("heading", { name: "Appearance", exact: true }).isVisible());
  await preview.press("Enter");
  await status.getByText(error, { exact: true }).waitFor();
  assert(await editor.getByRole("heading", { name: "Advanced", exact: true }).isVisible());
  assert(await actions.evaluate((node) => node === document.activeElement));
  assert.equal(await actions.inputValue(), "[{");
  assert(await actions.evaluate((node) => {
    const field = node.closest(".widget-json-field").getBoundingClientRect();
    const content = node.closest("#widget-editor-content").getBoundingClientRect();
    return field.top >= content.top - 1 && field.bottom <= content.bottom + 1;
  }));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.mouse.move(0, 0);
    await page.screenshot({ path: join(capture, "browser-advanced-invalid.png") });
  }
  await page.setViewportSize({ width: 320, height: 360 });
  await save.press("Enter");
  await status.getByText(error, { exact: true }).waitFor();
  assert(await actions.evaluate((node) => {
    const rect = node.getBoundingClientRect();
    return node === document.activeElement && rect.bottom > 0 && rect.top < innerHeight;
  }));
  assert(!calls.some(({ request }) => ["widget.preview", "widget.create"].includes(request.action)));
  await actions.fill("[]");
  assert.equal(await actions.getAttribute("aria-invalid"), null);
  await save.press("Enter");
  await settings.getByText("Widget saved.", { exact: true }).waitFor();
  assert.deepEqual(calls.find(({ request }) => request.action === "widget.create").request.widget.definition.actions, []);
});

test("widget selector validation reveals the invalid Definition input from Appearance", async (t) => {
  const { page, calls } = await start(t);
  await page.setViewportSize({ width: 320, height: 560 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).press("Enter");
  const settings = page.getByRole("dialog", { name: "Workspace settings", exact: true });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).press("Enter");
  await settings.getByRole("button", { name: "New widget", exact: true }).press("Enter");
  const editor = page.getByRole("dialog", { name: "New widget", exact: true });
  await editor.getByLabel("Widget name", { exact: true }).fill("Build health");
  const definition = editor.getByRole("button", { name: "Definition", exact: true });
  const appearance = editor.getByRole("button", { name: "Appearance", exact: true });
  const advanced = editor.getByRole("button", { name: "Advanced", exact: true });
  await editor.getByText("Advanced field selectors", { exact: true }).click();
  for (const [label, value] of [["Bar fields", "main:count"], ["Detail fields", "main:summary"]]) {
    await definition.press("Enter");
    const field = editor.getByLabel(label, { exact: true });
    await field.fill("missing-field");
    await appearance.press("Enter");
    assert.equal(await field.isVisible(), false);
    await advanced.press("Enter");
    await editor.getByRole("status").getByText(/comma-separated source:field selectors/i).waitFor();
    assert.equal(await definition.getAttribute("aria-current"), "true");
    assert.equal(await field.getAttribute("aria-invalid"), "true");
    assert.equal(await field.getAttribute("aria-errormessage"), "widget-editor-status");
    assert.equal(await field.inputValue(), "missing-field");
    assert(await field.evaluate((node) => node === document.activeElement));
    await field.fill(value);
    assert.equal(await field.getAttribute("aria-invalid"), null);
    await advanced.press("Enter");
    assert.equal(await advanced.getAttribute("aria-current"), "true");
  }
  assert(!calls.some(({ request }) => request.action === "widget.create"));
});

test("widget Definition retains advanced source metadata and compound definitions", async (t) => {
  const command = {
    id: "cargo", kind: "command", command: { argv: ["cargo", "check", "one two", ""], env: ["RUST_LOG"], timeout_seconds: 30 },
    refresh: { interval_seconds: 60, on_runner_completion: true }, output: { kind: "text", contains: "Finished" },
  };
  const display = { summary: [{ source: "cargo", field: "stdout", label: "Compiler output" }] };
  const compound = {
    sources: [command, { id: "result", kind: "published", key: "external.result" }],
    actions: [{ id: "open", kind: "open_url", label: "Open report", url: "https://example.test/" }],
    rules: [], display: { ...display, primary_action: "open" },
  };
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.widgets = [
      { id: "simple", name: "Single command", pinned: false, definition: { ...compound, sources: [command] } },
      { id: "compound", name: "Compound sources", pinned: false, definition: compound },
    ];
  });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  const edit = async (name) => {
    await settings.getByRole("group", { name: "Choose widget" }).getByRole("button", { name, exact: true }).click();
    await settings.locator("article").filter({ has: page.getByRole("heading", { name, exact: true }) })
      .getByRole("button", { name: "Edit widget" }).click();
  };
  const editor = page.getByRole("dialog", { name: "Edit widget" });
  await edit("Single command");
  await editor.getByLabel("Refresh seconds").fill("90");
  await editor.getByText("Advanced field selectors", { exact: true }).click();
  await editor.getByLabel("Bar fields").fill("cargo:stdout, cargo:exit_code");
  await editor.getByRole("button", { name: "Save widget" }).click();
  await editor.waitFor({ state: "hidden" });
  assert.deepEqual(calls.find(({ request }) => request.action === "widget.update").request.widget.definition.sources,
    [{ ...command, refresh: { ...command.refresh, interval_seconds: 90 } }]);
  assert.deepEqual(calls.find(({ request }) => request.action === "widget.update").request.widget.definition.display.summary,
    [...display.summary, { source: "cargo", field: "exit_code" }]);
  await edit("Compound sources");
  assert(!await editor.getByLabel("Executable", { exact: true }).isVisible());
  await editor.getByRole("button", { name: "Advanced", exact: true }).click();
  assert.deepEqual(JSON.parse(await editor.getByLabel("Sources (JSON)").inputValue()), compound.sources);
  await editor.getByRole("button", { name: "Definition", exact: true }).click();
  await editor.getByLabel("Widget name").fill("Compound tools");
  await editor.getByRole("button", { name: "Save widget" }).click();
  await settings.getByRole("heading", { name: "Compound tools", exact: true }).waitFor();
  const { definition } = calls.find(({ request }) => request.action === "widget.update" && request.widget.id === "compound").request.widget;
  assert.deepEqual(definition.sources, compound.sources);
  assert.deepEqual(definition.actions, compound.actions);
  assert.deepEqual(definition.display.summary, display.summary);
  assert.equal(definition.display.primary_action, "open");
});

test("settings preserve a stale draft and widget preview and create use the reviewed revision", async (t) => {
  const { page, calls, state } = await start(t);
  state.settingsConflict = true;
  await page.getByRole("heading", { name: userWorkspace.name }).waitFor();
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByLabel("Workspace name").fill("My draft");
  await settings.getByRole("button", { name: "Save shared settings" }).click();
  await settings.getByText(/changed since you opened settings/i).waitFor();
  assert.equal(await settings.getByLabel("Workspace name").inputValue(), "My draft");
  await settings.getByRole("button", { name: "Load current settings" }).click();
  assert.equal(await settings.getByLabel("Workspace name").inputValue(), "Changed in another client");
  await settings.getByLabel("Workspace name").fill("Reviewed name");
  await settings.getByRole("button", { name: "Save shared settings" }).click();
  await settings.getByText("Shared settings saved.").waitFor();
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget" }).click();
  const editor = page.getByRole("dialog", { name: "New widget" });
  assert(await editor.getByLabel("Widget name").evaluate((node) => node === document.activeElement));
  await editor.getByLabel("Widget name").fill("Build health");
  await editor.getByRole("button", { name: "Appearance", exact: true }).click();
  await editor.getByLabel("Accent (#RRGGBB)").fill("invalid");
  await editor.getByRole("button", { name: "Elements", exact: true }).click();
  await editor.getByRole("button", { name: "Save widget" }).click();
  assert(await editor.getByLabel("Accent (#RRGGBB)").evaluate((node) => node === document.activeElement));
  await editor.getByLabel("Accent (#RRGGBB)").clear();
  await editor.getByRole("button", { name: "Elements", exact: true }).click();
  await editor.getByRole("button", { name: "Add label" }).click();
  await editor.getByLabel("Label text").fill("Checks");
  await editor.getByRole("button", { name: "Preview widget" }).click();
  await editor.getByText(/Checks passing/).waitFor();
  await editor.getByRole("button", { name: "Save widget" }).click();
  await settings.getByRole("heading", { name: "Build health" }).waitFor();
  const mutation = calls.find(({ request }) => request.action === "widget.create");
  assert.equal(mutation.request.revision, 5);
  assert.deepEqual(mutation.request.widget.definition.display.elements, [{ kind: "label", text: "Checks" }]);
  assert.match(mutation.request_id, uuid);
});
