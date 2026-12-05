const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const { test } = require("node:test");
const { afterBrowserReply, fixture, poll, reviewedTemplateToml, rpc, start, templateToml, userWorkspace, uuid } = require("./fixture.cjs");

test("Templates adopts a lower revision after daemon reconnect while an older library read is held", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const old = { id: "old-template", name: "Previous daemon template", definition: { display: { elements: [] } } };
  const replacement = { ...old, id: "replacement-template", name: "Current daemon template" };
  const { page, state } = await start(t, userWorkspace, (_, state) => {
    state.library = { revision: 20, templates: [old] };
  });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const templates = settings.getByRole("button", { name: "Templates", exact: true });
  await templates.click();
  await settings.getByRole("button", { name: old.name, exact: true }).waitFor();
  let pending = false;
  await page.route("**/api/v2/actions/widget.template.list", async (route) => {
    const response = await route.fetch();
    pending = true;
    await held;
    await route.fulfill({ response, headers: { ...response.headers(), "x-fixture-held": "true" } });
  }, { times: 1 });
  await settings.getByRole("button", { name: "Preferences", exact: true }).click();
  await templates.click();
  await poll(() => pending);
  state.daemonCursor = { ...fixture.cursor, epoch: "77777777-7777-4777-8777-777777777777" };
  state.library = { revision: 1, templates: [replacement] };
  await page.evaluate(() => refreshAll());
  await templates.click();
  await settings.getByRole("button", { name: replacement.name, exact: true }).waitFor();
  const delayed = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
  release();
  await afterBrowserReply(page, await delayed);
  assert.equal(await settings.getByRole("button", { name: replacement.name, exact: true }).count(), 1);
  assert.equal(await settings.getByRole("button", { name: old.name, exact: true }).count(), 0);
});

for (const inFlight of [false, true]) {
  test(`a template editor keeps its draft when the daemon changes ${inFlight ? "during" : "before"} save`, async (t) => {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    const template = { id: "old-template", name: "Previous daemon template", definition: { display: { elements: [] } } };
    let writes = 0;
    const { page, state } = await start(t, userWorkspace, async (page, state) => {
      state.library = { revision: 20, templates: [template] };
      await page.route("**/api/v2/actions/widget.template.update", async (route) => {
        const request = route.request().postDataJSON().request;
        writes++;
        if (inFlight) await held;
        await route.fulfill({ headers: { "x-fixture-held": "true" }, json: {
          cursor: fixture.cursor, result: rpc("WidgetLibrary", { revision: 21, templates: request.templates }),
        } });
      }, { times: 1 });
    });
    await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
    const settings = page.getByRole("dialog", { name: "Workspace settings" });
    await settings.getByRole("button", { name: "Templates", exact: true }).click();
    await settings.getByRole("button", { name: "Edit template" }).click();
    const editor = page.getByRole("dialog", { name: "Edit template" });
    const draft = editor.getByLabel("Widget name");
    await draft.fill("Unsaved draft");
    const save = editor.getByRole("button", { name: "Save template" });
    if (inFlight) {
      await save.click();
      await poll(() => writes === 1);
    }
    state.daemonCursor = { ...fixture.cursor, epoch: "77777777-7777-4777-8777-777777777777" };
    state.library = { revision: 1, templates: [{ ...template, name: "Current daemon template" }] };
    await page.evaluate(() => refreshAll());
    if (inFlight) release();
    else await save.click();
    await editor.getByText("The daemon reconnected. Reopen the template editor to continue.").waitFor();
    assert.equal(writes, inFlight ? 1 : 0);
    assert.equal(await draft.inputValue(), "Unsaved draft");
    await editor.getByRole("button", { name: "Back to Settings" }).click();
    await editor.getByRole("button", { name: "Discard draft", exact: true }).click();
    await settings.getByRole("button", { name: "Current daemon template", exact: true }).waitFor();
  });
}

for (const trigger of ["library refresh", "baseline adoption"]) {
  test(`template Remove focus stays with its template during ${trigger}`, async (t) => {
    const first = { id: "first-template", name: "First template", definition: { display: { elements: [] } } };
    const second = { ...first, id: "second-template", name: "Second template" };
    const { page, state, calls } = await start(t, userWorkspace, (_, state) => {
      state.library = { revision: 2, templates: [first, second] };
    });
    await page.getByRole("heading", { name: userWorkspace.name }).waitFor();
    await page.evaluate(() => refreshWorkspaceSurface(workspaceId, true));
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    if (trigger === "baseline adoption") {
      await page.route("**/api/v2/actions/settings.get", async (route) => {
        const response = await route.fetch();
        await held;
        await route.fulfill({ response });
      }, { times: 1 });
    }
    await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
    const settings = page.getByRole("dialog", { name: "Workspace settings" });
    const tab = settings.getByRole("button", { name: "Templates", exact: true });
    await tab.click();
    const choice = settings.getByRole("button", { name: second.name, exact: true });
    await choice.click();
    const remove = settings.getByRole("button", { name: "Remove template" });
    await remove.focus();
    if (trigger === "baseline adoption") {
      release();
      await settings.getByText("Loading workspace settings…").waitFor({ state: "hidden" });
    } else {
      state.library = { revision: 3, templates: [second, first] };
      await page.evaluate(() => refreshLibrary());
    }
    assert(await remove.evaluate((node) => node === document.activeElement));
    assert.equal(await choice.getAttribute("aria-current"), "true");
    state.library = { revision: 4, templates: [first] };
    await page.evaluate(() => refreshLibrary());
    assert(await tab.evaluate((node) => node === document.activeElement));
    assert(!calls.some(({ request }) => request.action === "widget.template.update"));
  });
}

test("template library reads and writes still accept replies without an epoch", async (t) => {
  const { page } = await start(t, userWorkspace, async (page, state) => {
    state.library = { revision: 2, templates: [{
      id: "legacy-template", name: "Legacy template", definition: { display: { elements: [] } },
    }] };
    for (const action of ["list", "update"]) {
      await page.route(`**/api/v2/actions/widget.template.${action}`, async (route) => {
        const response = await route.fetch();
        const { result } = await response.json();
        await route.fulfill({ response, json: { result } });
      }, { times: 1 });
    }
  });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Templates", exact: true }).click();
  await settings.getByRole("button", { name: "Legacy template", exact: true }).waitFor();
  await settings.getByRole("button", { name: "Edit template" }).click();
  const editor = page.getByRole("dialog", { name: "Edit template" });
  await editor.getByLabel("Widget name").fill("Updated legacy template");
  await editor.getByRole("button", { name: "Save template" }).click();
  await settings.getByRole("button", { name: "Updated legacy template", exact: true }).waitFor();
});

test("workbench preserves exact signed and unsigned settings integers in unrelated and widget editor saves", async (t) => {
  const exactMax = "9007199254740993";
  const signedMin = "-9223372036854775808";
  const largeRevision = "18446744073709551613";
  const stringRule = { field: { source: "build", field: "name" }, condition: { kind: "equals", value: signedMin }, level: "warn" };
  const document = {
    version: 1, name: "Fixture project", layout: { split_view: false, splits: {} }, assignments: [], templates: [],
    widgets: [{ id: "health", name: "Health", pinned: true, definition: {
      sources: [], actions: [], rules: [stringRule, {
        field: { source: "build", field: "count" }, condition: { kind: "greater_than", value: "SIGNED_FIXTURE" }, level: "warn",
      }], display: { elements: [{ kind: "progress", source: "build", field: "count", label: "Count", max: "MAX_FIXTURE" }] },
    } }],
  };
  const fixtureDocument = JSON.stringify(document).replace('"SIGNED_FIXTURE"', signedMin).replace('"MAX_FIXTURE"', exactMax);
  const reply = (revision, documentValue = fixtureDocument) =>
    `{"cursor":${JSON.stringify(fixture.cursor)},"result":{"type":"rpc","value":{"Workbench":{"revision":${revision},"document":${documentValue}}}}}`;
  let sentSettings;
  let sentWidget;
  const { page } = await start(t, userWorkspace, async (page) => {
    await page.route("**/api/v2/actions/settings.get", (route) => route.fulfill({ contentType: "application/json", body: reply(largeRevision) }));
    await page.route("**/api/v2/actions/widget.results", (route) => route.fulfill({ json: {
      cursor: fixture.cursor, result: rpc("WidgetResults", [{ id: "health", result: {
        label: "Healthy", level: "ok", details: [], element_values: { build: { count: exactMax } },
      } }]),
    } }));
    await page.route("**/api/v2/actions/settings.update", async (route) => {
      sentSettings = route.request().postData();
      await route.fulfill({ contentType: "application/json", body: reply("18446744073709551614", fixtureDocument.replace("Fixture project", "Renamed project")) });
    }, { times: 1 });
    await page.route("**/api/v2/actions/widget.update", async (route) => {
      sentWidget = route.request().postData();
      await route.fulfill({ contentType: "application/json", body: reply("18446744073709551615") });
    }, { times: 1 });
  });
  await page.setViewportSize({ width: 960, height: 720 });
  const pinned = page.getByRole("region", { name: "Pinned widgets" });
  await pinned.getByText("Count: " + exactMax + "/" + exactMax).waitFor();
  assert.equal(await pinned.getByRole("progressbar", { name: "Count" }).evaluate((node) => node.value / node.max), 1);
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByLabel("Workspace name").fill("Renamed project");
  await settings.getByRole("button", { name: "Save shared settings" }).click();
  await poll(() => sentSettings);
  assert.match(sentSettings, new RegExp('"max":' + exactMax + '[,}]'));
  assert.match(sentSettings, new RegExp('"revision":' + largeRevision + '[,}]'));
  assert.match(sentSettings, new RegExp('"value":' + signedMin + '[,}]'));
  assert.match(sentSettings, new RegExp('"value":"' + signedMin + '"'));
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "Edit widget" }).click();
  const editor = page.getByRole("dialog", { name: "Edit widget" });
  await editor.getByRole("button", { name: "Elements", exact: true }).click();
  assert.equal(await editor.getByLabel("Maximum").inputValue(), exactMax);
  await editor.getByLabel("Maximum").fill("9223372036854775807");
  await editor.getByRole("button", { name: "Advanced", exact: true }).click();
  const rules = editor.getByLabel("Rules (JSON)");
  const rawRules = await rules.inputValue();
  assert.match(rawRules, new RegExp('"value":\\s*' + signedMin));
  await rules.fill(`[{${exactMax}: "unquoted key"}]`);
  await editor.getByRole("button", { name: "Save widget" }).click();
  await editor.getByText("Rules must be a JSON array of objects.").waitFor();
  assert.equal(sentWidget, undefined);
  await rules.fill(rawRules);
  await editor.getByRole("button", { name: "Save widget" }).click();
  await poll(() => sentWidget);
  assert.match(sentWidget, /"max":9223372036854775807[,}]/);
  assert.match(sentWidget, /"revision":18446744073709551614[,}]/);
  assert.match(sentWidget, new RegExp('"value":' + signedMin + '[,}]'));
});

for (const kind of ["new widget", "widget", "template"]) {
  test(`saving a ${kind} preserves later editor changes and advances its reviewed revision`, async (t) => {
    const { page, calls, state } = await start(t);
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    const definition = { sources: [], actions: [], rules: [], display: { elements: [] } };
    const old = { id: "health", name: "Health", definition };
    const template = kind === "template";
    const existing = kind !== "new widget";
    if (template) state.library.templates = [old];
    else if (existing) state.settings.document.widgets = [{ ...old, pinned: false }];
    const firstAction = template ? "widget.template.update" : existing ? "widget.update" : "widget.create";
    state.beforeActionReply = (data) => {
      const submitted = template ? data.templates?.[0] : data.widget;
      return data.action === firstAction && submitted?.name === "Submitted name" ? held : undefined;
    };
    const revision = template ? state.library.revision : state.settings.revision;
    await page.waitForFunction((id) => activeWorkspace?.id === id, fixture.workspace);
    await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
    const settings = page.getByRole("dialog", { name: "Workspace settings" });
    await settings.getByRole("button", { name: template ? "Templates" : "Custom widgets", exact: true }).click();
    const noun = template ? "template" : "widget";
    await settings.getByRole("button", { name: existing ? "Edit " + noun : "New widget", exact: true }).click();
    const editor = page.locator("#widget-editor");
    const name = editor.getByLabel("Widget name");
    const save = editor.getByRole("button", { name: "Save " + noun });
    const writes = () => calls.filter(({ request }) => [firstAction, "widget.update"].includes(request.action)).map(({ request }) => request);
    if (!template) {
      assert.equal(await editor.getByRole("checkbox", { name: "Pin to workspace" }).isChecked(), !existing);
    }
    await name.fill("Submitted name");
    await save.click();
    await poll(() => writes().length === 1);
    if (!template) assert.equal(writes()[0].widget.pinned, !existing);
    await editor.getByRole("status").getByText("Saving " + noun + "…", { exact: true }).waitFor();
    assert(!await save.isEnabled());
    await name.fill("Later edit");
    release();
    await page.waitForFunction(() => !document.getElementById("widget-editor").dataset.busy);
    assert.equal(await editor.evaluate((node) => node.open), true);
    assert.equal(await name.inputValue(), "Later edit");
    assert.equal(await editor.getByLabel("Widget ID").evaluate((node) => node.readOnly), true);
    await save.click();
    await settings.getByText(template ? "Template saved." : "Widget saved.").waitFor();
    assert.deepEqual(writes().map((request) => [request.action, request.revision, (template ? request.templates[0] : request.widget).name]),
      [[firstAction, revision, "Submitted name"], [template ? firstAction : "widget.update", revision + 1, "Later edit"]]);
  });
}

for (const kind of ["widget", "template"]) {
  test(`new ${kind} prompts before leaving an unsaved draft`, async (t) => {
    const { page, calls } = await start(t, userWorkspace, (page) => page.emulateMedia({ colorScheme: "dark" }));
    const write = kind === "widget" ? "widget.create" : "widget.template.update";
    await page.setViewportSize({ width: 320, height: 640 });
    await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
    const settings = page.getByRole("dialog", { name: "Workspace settings" });
    await settings.getByRole("button", { name: kind === "widget" ? "Custom widgets" : "Templates", exact: true }).click();
    const open = settings.getByRole("button", { name: "New " + kind, exact: true });
    const editor = page.getByRole("dialog", { name: "New " + kind, exact: true });
    const back = editor.getByRole("button", { name: "Back to Settings", exact: true });
    const keep = editor.getByRole("button", { name: "Keep editing", exact: true });
    const discard = editor.getByRole("button", { name: "Discard draft", exact: true });
    const name = editor.getByLabel("Widget name");

    await open.click();
    for (const pageName of ["Elements", "Appearance", "Advanced", "Definition"]) {
      await editor.getByRole("button", { name: pageName, exact: true }).click();
    }
    await back.click();
    await settings.waitFor({ timeout: 3000 });

    await open.click();
    await name.fill("Build status");
    await back.click();
    await editor.getByRole("status").getByText("Discard unsaved changes?", { exact: true }).waitFor({ timeout: 3000 });
    assert(await keep.evaluate((node) => node === document.activeElement));
    assert(!await back.isVisible());
    assert(!await editor.getByRole("button", { name: "Save " + kind, exact: true }).isVisible());
    const boxes = await Promise.all([keep, discard].map((control) => control.boundingBox()));
    assert.equal(boxes[0].y, boxes[1].y);
    assert(Math.abs(boxes[0].width - boxes[1].width) < 1);
    assert(boxes.every(({ height }) => height === 29));
    const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
    if (capture) await page.screenshot({ path: join(capture, `browser-${kind}-discard-draft.png`) });
    assert(await editor.locator("#widget-editor-content").evaluate((body) => body.inert));
    assert(await editor.locator("#widget-editor-pages").evaluate((navigation) => navigation.inert));
    await keep.press("Tab");
    assert(await discard.evaluate((node) => node === document.activeElement));
    await discard.press("Tab");
    assert(await keep.evaluate((node) => node === document.activeElement));
    await keep.press("Shift+Tab");
    assert(await discard.evaluate((node) => node === document.activeElement));
    await discard.press("Shift+Tab");
    assert(await keep.evaluate((node) => node === document.activeElement));
    const cdp = await page.context().newCDPSession(page);
    await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
    for (const control of [keep, discard]) {
      assert(await control.evaluate((node) => {
        const rect = node.getBoundingClientRect();
        const face = getComputedStyle(node, "::after");
        return rect.height >= 44 && parseFloat(face.height) + parseFloat(face.borderTopWidth) +
          parseFloat(face.borderBottomWidth) === 29;
      }));
    }
    await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: false });

    await keep.press("Enter");
    await back.waitFor();
    assert(await back.evaluate((node) => node === document.activeElement));
    assert.equal(await name.inputValue(), "Build status");
    await name.press("Escape");
    await keep.waitFor();
    assert(await keep.evaluate((node) => node === document.activeElement));
    await keep.press("Escape");
    await back.waitFor();
    assert(await name.evaluate((node) => node === document.activeElement));
    assert.equal(await name.inputValue(), "Build status");

    await editor.getByRole("button", { name: "Advanced", exact: true }).click();
    const sources = editor.getByLabel("Sources (JSON)", { exact: true });
    await sources.fill("{incomplete");
    await sources.press("Escape");
    await keep.waitFor();
    await keep.click();
    assert.equal(await sources.inputValue(), "{incomplete");
    await back.click();
    await discard.click();
    await settings.waitFor({ timeout: 3000 });
    assert(!calls.some(({ request }) => request.action === write));
    await open.click();
    assert.equal(await name.inputValue(), "");
  });
}

for (const kind of ["widget", "template"]) {
  test(`new ${kind} Save reveals required fields on other tabs`, async (t) => {
    const { page, calls } = await start(t, userWorkspace, (page) => page.emulateMedia({ colorScheme: "dark" }));
    const write = kind === "widget" ? "widget.create" : "widget.template.update";
    await page.setViewportSize({ width: 320, height: 640 });
    await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
    const settings = page.getByRole("dialog", { name: "Workspace settings" });
    await settings.getByRole("button", { name: kind === "widget" ? "Custom widgets" : "Templates", exact: true }).click();
    await settings.getByRole("button", { name: "New " + kind, exact: true }).click();
    const editor = page.getByRole("dialog", { name: "New " + kind, exact: true });
    const name = editor.getByLabel("Widget name");
    const id = editor.getByLabel("Widget ID");
    const status = editor.locator("#widget-editor-status");
    const save = editor.getByRole("button", { name: "Save " + kind, exact: true });
    await editor.getByRole("button", { name: "Advanced", exact: true }).click();
    const sources = editor.getByLabel("Sources (JSON)", { exact: true });
    const source = '[{"id":"main","kind":"published","key":"ci.health"}]';
    await sources.fill(source);
    await editor.getByRole("button", { name: "Edit full definition", exact: true }).click();
    const raw = editor.getByRole("textbox", { name: "Widget definition (JSON)", exact: true });
    const unapplied = (await raw.inputValue()) + "\n";
    await raw.fill(unapplied);
    await save.press("Enter");
    await status.getByText("Apply the definition to the draft or discard JSON edits first.", { exact: true }).waitFor({ timeout: 3000 });
    assert(await raw.evaluate((node) => node === document.activeElement));
    assert.equal(await raw.inputValue(), unapplied);
    await editor.getByRole("button", { name: "Discard JSON edits", exact: true }).click();
    await save.press("Enter");
    await status.getByText(`Enter a name for the ${kind}.`, { exact: true }).waitFor({ timeout: 3000 });
    assert(await name.evaluate((node) => node === document.activeElement));
    assert.equal(await name.getAttribute("aria-invalid"), "true");
    const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
    if (capture) await page.screenshot({ path: join(capture, `browser-${kind}-required-name.png`) });
    await name.fill("Draft name");
    assert.equal(await name.getAttribute("aria-invalid"), null);
    assert.equal(await status.textContent(), "");
    await editor.getByRole("button", { name: "Advanced", exact: true }).click();
    assert.deepEqual(JSON.parse(await sources.inputValue()), JSON.parse(source));
    for (const invalidId of ["", "   "]) {
      await id.fill(invalidId);
      await editor.getByRole("button", { name: "Appearance", exact: true }).click();
      await save.press("Enter");
      await status.getByText(`Enter an ID for the ${kind}.`, { exact: true }).waitFor({ timeout: 3000 });
      assert(await id.evaluate((node) => node === document.activeElement));
    }
    assert(!calls.some(({ request }) => request.action === write));
    await id.fill("draft-name");
    await save.press("Enter");
    await settings.getByText(kind === "widget" ? "Widget saved." : "Template saved.", { exact: true }).waitFor();
  });
}

for (const kind of ["widget", "template"]) {
  test(`new ${kind} ID conflict keeps the draft and reveals the ID field`, async (t) => {
    const action = kind === "widget" ? "widget.create" : "widget.template.update";
    const collision = { id: "shared-id", name: "Saved elsewhere", definition: { display: {} }, ...(kind === "widget" ? { pinned: false } : {}) };
    const { page, state, calls } = await start(t, userWorkspace, (page) => page.emulateMedia({ colorScheme: "dark" }));
    await page.route(`**/api/v2/actions/${action}`, async (route) => {
      if (kind === "widget") {
        state.settings = { revision: state.settings.revision + 1, document: { ...state.settings.document, widgets: [collision] } };
        await route.fulfill({ json: { cursor: fixture.cursor, result: rpc("WorkbenchConflict", state.settings) } });
      } else {
        state.library = { revision: state.library.revision + 1, templates: [collision] };
        await route.fulfill({ json: { cursor: fixture.cursor, result: rpc("WidgetLibraryConflict", state.library) } });
      }
    }, { times: 1 });
    await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
    const settings = page.getByRole("dialog", { name: "Workspace settings" });
    await settings.getByRole("button", { name: kind === "widget" ? "Custom widgets" : "Templates", exact: true }).click();
    await settings.getByRole("button", { name: "New " + kind, exact: true }).click();
    const editor = page.getByRole("dialog", { name: "New " + kind, exact: true });
    const name = editor.getByLabel("Widget name");
    const id = editor.getByLabel("Widget ID");
    await name.fill("My draft");
    await editor.getByRole("button", { name: "Advanced", exact: true }).click();
    await id.fill("shared-id");
    await editor.getByRole("button", { name: "Definition", exact: true }).click();
    await page.setViewportSize({ width: 320, height: 640 });
    const save = editor.getByRole("button", { name: "Save " + kind, exact: true });
    await save.press("Enter");
    await editor.getByRole("button", { name: "Keep as new " + kind, exact: true }).press("Enter", { timeout: 3000 });
    assert(await id.evaluate((node) => node === document.activeElement));
    assert.equal(await id.getAttribute("aria-invalid"), "true");
    assert.equal(await name.inputValue(), "My draft");
    assert.equal(await id.inputValue(), "shared-id");
    assert(!calls.some(({ request }) => request.action === action));
    const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
    if (capture) await page.screenshot({ path: join(capture, `browser-${kind}-id-conflict.png`) });
    await editor.getByRole("button", { name: "Definition", exact: true }).click();
    await save.press("Enter");
    assert(await id.evaluate((node) => node === document.activeElement));
    assert(!calls.some(({ request }) => request.action === action));
    await id.fill("my-new-id");
    assert.equal(await id.getAttribute("aria-invalid"), null);
    await save.press("Enter");
    await settings.getByText(kind === "widget" ? "Widget saved." : "Template saved.", { exact: true }).waitFor();
    const entries = kind === "widget" ? state.settings.document.widgets : state.library.templates;
    assert.deepEqual(entries.map(({ id, name }) => [id, name]), [["shared-id", "Saved elsewhere"], ["my-new-id", "My draft"]]);
  });
}

test("widget exit ignores quick fields derived from an earlier Advanced value", async (t) => {
  const { page, state } = await start(t);
  state.settings.document.widgets = [{
    id: "checks", name: "Checks", pinned: false, definition: {
      sources: [{ id: "main", kind: "command", command: { argv: ["cargo"] }, output: { kind: "exit_status" } }],
    },
  }];
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "Edit widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "Edit widget" });
  const advanced = editor.getByRole("button", { name: "Advanced", exact: true });
  const executable = editor.getByLabel("Executable", { exact: true });
  const back = editor.getByRole("button", { name: "Back to Settings", exact: true });
  assert.equal(await executable.inputValue(), "cargo");
  await advanced.click();
  const sources = editor.getByLabel("Sources (JSON)", { exact: true });
  const originalSources = await sources.inputValue();
  await sources.fill(originalSources.replace('"cargo"', '"make"'));
  await editor.getByRole("button", { name: "Definition", exact: true }).click();
  assert.equal(await executable.inputValue(), "make");
  await advanced.click();
  await sources.fill(originalSources);
  await back.click();
  await settings.waitFor({ timeout: 3000 });
});

for (const kind of ["widget", "template"]) {
  test(`keeping a deleted ${kind} as new protects the only draft`, async (t) => {
    const { page, state } = await start(t);
    const old = { id: "health", name: "Health", definition: { display: { elements: [] } } };
    const template = kind === "template";
    const action = template ? "widget.template.update" : "widget.update";
    if (template) state.library.templates = [old];
    else state.settings.document.widgets = [{ ...old, pinned: false }];
    await page.route(`**/api/v2/actions/${action}`, async (route) => {
      if (template) {
        state.library = { revision: state.library.revision + 1, templates: [] };
        await route.fulfill({ json: { cursor: fixture.cursor, result: rpc("WidgetLibraryConflict", state.library) } });
      } else {
        state.settings = { revision: state.settings.revision + 1, document: { ...state.settings.document, widgets: [] } };
        await route.fulfill({ json: { cursor: fixture.cursor, result: rpc("WorkbenchConflict", state.settings) } });
      }
    }, { times: 1 });
    await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
    const settings = page.getByRole("dialog", { name: "Workspace settings" });
    await settings.getByRole("button", { name: template ? "Templates" : "Custom widgets", exact: true }).click();
    await settings.getByRole("button", { name: "Edit " + kind, exact: true }).click();
    const editor = page.locator("#widget-editor");
    await editor.getByRole("button", { name: "Save " + kind, exact: true }).click();
    await editor.getByRole("button", { name: "Keep as new " + kind, exact: true }).click();
    assert.equal(await editor.getByLabel("Widget name").inputValue(), "Health");
    await editor.getByRole("button", { name: "Back to Settings", exact: true }).click();
    await editor.getByRole("button", { name: "Keep editing", exact: true }).waitFor({ timeout: 3000 });
  });
}

test("leaving the widget editor keeps keyboard focus in the selected widget", async (t) => {
  const { page, state } = await start(t);
  const definition = { display: { elements: [] } };
  state.settings.document.widgets = [
    { id: "health", name: "Health", pinned: false, definition },
    { id: "checks", name: "Checks", pinned: false, definition },
  ];
  const opener = page.getByRole("button", { name: "Workspace settings", exact: true });
  await opener.press("Enter");
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).press("Enter");
  const checks = settings.getByRole("button", { name: "Checks", exact: true });
  await checks.press("Enter");
  const edit = settings.getByRole("button", { name: "Edit widget", exact: true });
  const editor = page.getByRole("dialog", { name: "Edit widget", exact: true });
  const back = editor.getByRole("button", { name: "Back to Settings", exact: true });
  const assertReturn = async () => {
    await settings.waitFor();
    assert.equal(await checks.getAttribute("aria-current"), "true");
    assert(await checks.evaluate((node) => node === document.activeElement));
  };

  await edit.press("Enter");
  await back.press("Enter");
  await assertReturn();
  await edit.press("Enter");
  await editor.getByRole("textbox", { name: "Widget name", exact: true }).fill("Changed Checks");
  await back.press("Enter");
  await editor.getByRole("button", { name: "Discard draft", exact: true }).press("Enter");
  await assertReturn();
  await settings.getByRole("button", { name: "Close", exact: true }).press("Enter");
  await settings.waitFor({ state: "hidden" });
  assert(await opener.evaluate((node) => node === document.activeElement));
});

test("widget exit protects a pending return to template inheritance", async (t) => {
  const { page, state } = await start(t);
  const template = { id: "checks-template", name: "Checks", definition: { display: { elements: [] } } };
  state.library.templates = [template];
  state.settings.document.templates = [template];
  state.settings.document.widgets = [
    { id: "inline", name: template.name, pinned: false, template: template.id, definition: template.definition },
    { id: "inherited", name: template.name, pinned: false, template: template.id },
  ];
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "Edit widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "Edit widget" });
  const load = editor.getByRole("button", { name: "Load template", exact: true });
  const back = editor.getByRole("button", { name: "Back to Settings", exact: true });
  const keep = editor.getByRole("button", { name: "Keep editing", exact: true });
  await load.click();
  await back.click();
  await keep.waitFor({ timeout: 3000 });
  await editor.getByRole("button", { name: "Discard draft", exact: true }).click();
  await settings.getByRole("group", { name: "Choose widget" }).getByRole("button", { name: "Checks", exact: true }).nth(1).click();
  await settings.getByRole("button", { name: "Edit widget", exact: true }).click();
  await load.click();
  await back.click();
  await settings.waitFor({ timeout: 3000 });
});

test("loading the current template during Save protects the newer inheritance choice", async (t) => {
  const { page, state, calls } = await start(t);
  const template = { id: "checks-template", name: "Checks", definition: { display: { elements: [] } } };
  state.library.templates = [template];
  state.settings.document.templates = [template];
  state.settings.document.widgets = [
    { id: "checks", name: template.name, pinned: false, template: template.id, definition: template.definition },
  ];
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  state.beforeActionReply = ({ action }) => action === "widget.update" ? held : undefined;
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "Edit widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "Edit widget" });
  await editor.getByRole("button", { name: "Save widget", exact: true }).click();
  await poll(() => calls.some(({ request }) => request.action === "widget.update" && request.widget.definition));
  await editor.getByRole("button", { name: "Load template", exact: true }).click();
  release();
  await editor.getByText("Widget saved. Your newer edits are still in this draft.", { exact: true }).waitFor({ timeout: 3000 });
  await editor.getByRole("button", { name: "Back to Settings", exact: true }).click();
  await editor.getByRole("button", { name: "Keep editing", exact: true }).waitFor({ timeout: 3000 });
});

test("widget conflict reloads the newest saved definition and focuses the name", async (t) => {
  const { page, state, calls } = await start(t);
  const old = { id: "health", name: "Original widget", pinned: false, definition: { display: { elements: [] } } };
  state.settings.document.widgets = [old];
  const snapshot = (revision, name) => ({ revision, document: { ...state.settings.document, widgets: [{ ...old, name }] } });
  await page.route("**/api/v2/actions/widget.update", async (route) => {
    state.settings = snapshot(4, "First external edit");
    await route.fulfill({ json: { cursor: fixture.cursor, result: rpc("WorkbenchConflict", state.settings) } });
  }, { times: 1 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "Edit widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "Edit widget" });
  const name = editor.getByLabel("Widget name");
  await name.fill("Local draft");
  await editor.getByRole("button", { name: "Save widget", exact: true }).click();
  const reload = editor.getByRole("button", { name: "Load current definition", exact: true });
  await reload.waitFor();
  await page.setViewportSize({ width: 320, height: 640 });
  const recovery = await reload.boundingBox();
  const back = await editor.getByRole("button", { name: "Back to Settings", exact: true }).boundingBox();
  const save = await editor.getByRole("button", { name: "Save widget", exact: true }).boundingBox();
  assert(recovery.y + recovery.height < back.y && back.y === save.y);
  state.settings = snapshot(5, "Latest external edit");
  await page.evaluate((snapshot) => recordSettings(workspaceId, snapshot), state.settings);
  assert.equal(await name.inputValue(), "Local draft");
  await reload.press("Enter");
  assert.equal(await name.inputValue(), "Latest external edit");
  assert(await name.evaluate((node) => node === document.activeElement));
  await name.fill("Reviewed widget");
  await editor.getByRole("button", { name: "Save widget", exact: true }).click();
  await settings.getByText("Widget saved.", { exact: true }).waitFor();
  assert.equal(calls.findLast(({ request }) => request.action === "widget.update").request.revision, 5);
});

test("a completed widget duplicate preserves a newer widget selection and focus", async (t) => {
  const { page, state } = await start(t);
  const definition = { sources: [], actions: [], rules: [], display: { elements: [] } };
  state.settings.document.widgets = [
    { id: "health", name: "Health", pinned: false, definition },
    { id: "quality", name: "Quality", pinned: false, definition },
  ];
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  let release;
  let entered;
  const held = new Promise((resolve) => { release = resolve; });
  const began = new Promise((resolve) => { entered = resolve; });
  t.after(release);
  await page.route("**/api/v2/actions/widget.duplicate", async (route) => {
    entered();
    await held;
    await route.continue();
  });
  await settings.getByRole("button", { name: "Health", exact: true }).click();
  await settings.getByRole("button", { name: "Duplicate", exact: true }).click();
  await began;
  const quality = settings.getByRole("button", { name: "Quality", exact: true });
  await quality.click();
  assert.equal(await quality.getAttribute("aria-current"), "true");
  release();
  await settings.getByRole("button", { name: "Health copy", exact: true }).waitFor();
  assert.equal(await quality.getAttribute("aria-current"), "true");
  assert(await quality.evaluate((button) => button === document.activeElement));
});

test("widget controls edit, duplicate, move, refresh and remove a widget at its reviewed revision", async (t) => {
  const { page, calls, state } = await start(t);
  await page.emulateMedia({ colorScheme: "dark" });
  const definition = { sources: [], actions: [], rules: [], display: { elements: [] } };
  state.settings.document.widgets = [
    { id: "health", name: "Health", pinned: false, definition },
    { id: "quality", name: "Quality", pinned: false, definition },
  ];
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  const cards = settings.getByRole("region", { name: "Workspace widgets" }).getByRole("article");
  const chooser = settings.getByRole("group", { name: "Choose widget" });
  const quality = chooser.getByRole("button", { name: "Quality", exact: true });
  await quality.press("Enter");
  assert.equal(await quality.getAttribute("aria-current"), "true");
  assert(await quality.evaluate((node) => node === document.activeElement));
  assert.deepEqual(await cards.getByRole("heading").allTextContents(), ["Quality"]);
  await chooser.getByRole("button", { name: "Health", exact: true }).click();
  const health = cards.filter({ has: page.getByRole("heading", { name: "Health", exact: true }) });
  const viewport = page.viewportSize();
  await page.setViewportSize({ width: 1200, height: 800 });
  const management = health.getByRole("group", { name: "Manage widget" });
  assert.deepEqual(await management.getByRole("button").allTextContents(), [
    "Edit widget", "Duplicate", "Pin to bar", "Move earlier", "Move later", "Save as template", "Remove widget",
  ]);
  const positions = await management.getByRole("button").evaluateAll((buttons) =>
    buttons.map((button) => {
      const { x, y } = button.getBoundingClientRect();
      return { x, y };
    }));
  for (const [index, position] of positions.entries()) {
    assert.equal(position.x, positions[index % 3].x);
    assert.equal(position.y, positions[index - index % 3].y);
  }
  assert(positions[0].y < positions[3].y && positions[3].y < positions[6].y);
  for (const [label, icon] of [
    ["Edit widget", "edit"], ["Duplicate", "copy"], ["Pin to bar", "pin"],
    ["Refresh result", "refresh"], ["Save as template", "save"], ["Remove widget", "close"],
  ]) {
    const control = health.getByRole("button", { name: label, exact: true });
    assert(await control.evaluate((node, id) =>
      getComputedStyle(node, "::before").maskImage.includes(`/workbench-icons/${id}.svg`), icon),
    `${label} should render the shared ${icon} icon`);
    assert(await control.evaluate((node) => node.scrollWidth <= node.clientWidth + 1));
  }
  await page.setViewportSize(viewport);
  await health.getByRole("button", { name: "Edit widget" }).click();
  const editor = page.getByRole("dialog", { name: "Edit widget" });
  await editor.getByLabel("Widget name").fill("Build health");
  await editor.getByRole("button", { name: "Save widget" }).click();
  await settings.getByText("Widget saved.").waitFor();
  const original = cards.filter({ has: page.getByRole("heading", { name: "Build health", exact: true }) });
  await original.getByRole("button", { name: "Duplicate", exact: true }).click();
  await settings.getByText("Widget duplicated.").waitFor();
  const duplicate = cards.filter({ has: page.getByRole("heading", { name: "Build health copy", exact: true }) });
  const earlier = duplicate.getByRole("button", { name: "Move earlier" });
  const later = duplicate.getByRole("button", { name: "Move later" });
  assert.equal(await earlier.getAttribute("data-icon"), "chevron-up");
  assert.equal(await later.getAttribute("data-icon"), "chevron-down");
  await earlier.click();
  await settings.getByText("Widget moved.").waitFor();
  assert.deepEqual(await chooser.getByRole("button").allTextContents(), ["Build health copy", "Build health", "Quality"]);
  const selectedCopy = chooser.getByRole("button", { name: "Build health copy", exact: true });
  assert.equal(await selectedCopy.getAttribute("aria-current"), "true");
  assert(await selectedCopy.evaluate((node) => node === document.activeElement));
  assert(await earlier.isDisabled());
  await later.click();
  await settings.getByText("Widget moved.").waitFor();
  assert.deepEqual(await chooser.getByRole("button").allTextContents(), ["Build health", "Build health copy", "Quality"]);
  assert.equal(await selectedCopy.getAttribute("aria-current"), "true");
  assert(await later.evaluate((node) => node === document.activeElement));

  const resultCalls = calls.filter(({ request }) => request.action === "widget.results").length;
  const refreshList = settings.getByRole("button", { name: "Refresh widget list" });
  await refreshList.press("Enter");
  await settings.getByText("Widget results loaded.").waitFor();
  assert(await refreshList.evaluate((node) => node === document.activeElement));
  await duplicate.getByText("Healthy", { exact: false }).waitFor();
  assert(calls.filter(({ request }) => request.action === "widget.results").length > resultCalls);
  assert.deepEqual(calls.findLast(({ request }) => request.action === "widget.results").request,
    { action: "widget.results", workspace_id: fixture.workspace });
  const refreshResult = duplicate.getByRole("button", { name: "Refresh result" });
  await refreshResult.press("Enter");
  await duplicate.getByText("Checks just refreshed", { exact: false }).waitFor();
  await settings.getByText("Widget result refreshed.", { exact: true }).waitFor();
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    const viewport = page.viewportSize();
    await page.setViewportSize({ width: 1200, height: 800 });
    await settings.screenshot({ path: join(capture, "browser-footer-widget-refresh.png") });
    if (viewport) await page.setViewportSize(viewport);
  }
  assert(await refreshResult.evaluate((node) => node === document.activeElement));
  let finishRefresh;
  let refreshStarted;
  const delayed = new Promise((resolve) => { finishRefresh = resolve; });
  const started = new Promise((resolve) => { refreshStarted = resolve; });
  await page.route("**/api/v2/actions/widget.refresh", async (route) => {
    refreshStarted();
    await delayed;
    const response = await route.fetch();
    const snapshot = await response.json();
    snapshot.result = rpc("WidgetResults", [{ id: route.request().postDataJSON().request.widget, result: {
      label: "Background result retained", level: "ok", details: [],
    } }]);
    await route.fulfill({ response, json: snapshot });
  }, { times: 1 });
  await refreshResult.press("Enter");
  await started;
  const status = settings.locator("#settings-status");
  const pendingRefresh = duplicate.getByText("Refreshing widget result…", { exact: true });
  await pendingRefresh.waitFor();
  assert(await refreshResult.evaluate((node) => node === document.activeElement));
  try {
    const quality = chooser.getByRole("button", { name: "Quality", exact: true });
    await quality.click();
    assert.equal(await status.textContent(), "");
    await pendingRefresh.waitFor({ state: "hidden" });
    finishRefresh();
    await page.waitForFunction(() =>
      !document.querySelector('#widget-settings-list [data-agent-action="widget.refresh"]').hasAttribute("aria-disabled"));
    assert.equal(await status.textContent(), "");
    assert(await quality.evaluate((node) => node === document.activeElement));
    await selectedCopy.click();
    await duplicate.getByText("OK · Background result retained", { exact: true }).waitFor();
  } finally {
    finishRefresh();
  }
  await duplicate.getByRole("button", { name: "Remove widget" }).click();
  await settings.getByText("Widget removed.").waitFor();
  await duplicate.waitFor({ state: "hidden" });

  const action = (name) => calls.find(({ request }) => request.action === "widget." + name).request;
  const update = action("update");
  assert.equal(update.workspace_id, fixture.workspace);
  assert.equal(update.revision, 3);
  assert.equal(update.widget.id, "health");
  assert.equal(update.widget.name, "Build health");
  const { new_id } = action("duplicate");
  assert.match(new_id, uuid);
  assert.deepEqual(action("duplicate"), {
    action: "widget.duplicate", workspace_id: fixture.workspace, revision: 4, widget_id: "health", new_id,
  });
  assert.deepEqual(calls.filter(({ request }) => request.action === "widget.move").map(({ request }) => request), [
    { action: "widget.move", workspace_id: fixture.workspace, revision: 5, widget_id: new_id, position: 1 },
    { action: "widget.move", workspace_id: fixture.workspace, revision: 6, widget_id: new_id, position: 2 },
  ]);
  assert.deepEqual(action("refresh"), { action: "widget.refresh", workspace_id: fixture.workspace, widget: new_id });
  assert.deepEqual(action("remove"), {
    action: "widget.remove", workspace_id: fixture.workspace, revision: 7, widget_id: new_id,
  });
});

test("short Templates shows the entire validation error with the selected file and Review", async (t) => {
  const { page } = await start(t, userWorkspace, async (page, state) => {
    state.library.templates = Array.from({ length: 10 }, (_, index) => ({
      id: "check-" + index, name: "Review step " + index, definition: { display: {} },
    }));
    await page.route("**/api/v2/actions/widget.template.decode", (route) => route.fulfill({
      status: 400,
      json: { error: {
        code: "invalid_request",
        message: "TOML parse error at line 1, column 1\n  |\n1 | version = 1\n  | ^^^^^^^^^^^\nmissing field `template`",
      } },
    }), { times: 1 });
  }, { hasTouch: true });
  await page.setViewportSize({ width: 320, height: 262 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).tap();
  const settings = page.getByRole("dialog", { name: "Workspace settings", exact: true });
  await settings.getByRole("button", { name: "Templates", exact: true }).tap();
  const file = settings.locator("#template-file");
  await file.setInputFiles({
    name: "workspace.toml", mimeType: "application/toml", buffer: Buffer.from('version = 1\nname = "Fixture workspace"\n'),
  });
  const review = settings.getByRole("button", { name: "Review template file", exact: true });
  await review.tap();
  const error = settings.getByRole("status").filter({ hasText: "missing field `template`" });
  await error.waitFor();
  const picker = settings.getByRole("button", { name: "Select TOML file for template import", exact: true });
  assert.match(await picker.textContent(), /workspace\.toml/);
  for (const control of [error, picker, review]) {
    assert(await control.evaluate((node) => {
      const bounds = node.getBoundingClientRect();
      const dialog = node.closest("dialog");
      const header = dialog.querySelector("header").getBoundingClientRect();
      const hit = document.elementFromPoint(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2);
      return bounds.top >= header.bottom && bounds.bottom <= dialog.getBoundingClientRect().bottom && node.contains(hit);
    }), "all import controls and feedback should be visible");
  }
  await file.setInputFiles({ name: "template.toml", mimeType: "application/toml", buffer: Buffer.from(templateToml) });
  await error.waitFor({ state: "hidden" });
  await review.tap();
  await page.getByRole("dialog", { name: "New template", exact: true }).waitFor();
});

test("template controls decode a local file, commit the reviewed definition and export its TOML", async (t) => {
  const { page, calls } = await start(t);
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Templates", exact: true }).click();
  await settings.locator("#template-file").setInputFiles({
    name: "widget.toml", mimeType: "application/toml", buffer: Buffer.from("\ufeff" + templateToml),
  });
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await settings.screenshot({ path: join(capture, "browser-template-file.png") });
  }
  await settings.getByRole("button", { name: "Review template file" }).click();
  const editor = page.getByRole("dialog", { name: "New template" });
  await page.setViewportSize({ width: 320, height: 640 });
  const save = editor.getByRole("button", { name: "Save template", exact: true });
  assert.equal(await save.innerText(), "Save");
  assert.equal(await save.getAttribute("title"), "Save template");
  assert.equal(await editor.getByLabel("Widget ID").inputValue(), "review-health");
  assert.equal(await editor.getByLabel("Widget name").inputValue(), "Imported health");
  assert(!calls.some(({ request }) => request.action === "widget.template.update"));
  await editor.getByLabel("Widget name").fill("Reviewed health");
  await editor.getByRole("button", { name: "Save template" }).click();
  await settings.getByText("Template saved.").waitFor();
  await settings.getByRole("button", { name: "Reviewed health", exact: true }).waitFor();
  const pending = page.waitForEvent("download");
  await settings.getByRole("button", { name: "Export template TOML" }).click();
  const download = await pending;
  assert.equal(download.suggestedFilename(), "daedalus-widget-template.toml");
  assert.equal(readFileSync(await download.path(), "utf8"), reviewedTemplateToml);
  assert.deepEqual(calls.find(({ request }) => request.action === "widget.template.decode").request,
    { action: "widget.template.decode", text: templateToml });
  const update = calls.find(({ request }) => request.action === "widget.template.update").request;
  assert.equal(update.revision, 2);
  assert.equal(update.templates.length, 1);
  assert.equal(update.templates[0].id, "review-health");
  assert.equal(update.templates[0].name, "Reviewed health");
  assert.deepEqual(update.templates[0].definition.display.elements, [{ kind: "label", text: "Checks" }]);
  assert.deepEqual(calls.find(({ request }) => request.action === "widget.template.encode").request,
    { action: "widget.template.encode", template: update.templates[0] });
});
