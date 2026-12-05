const assert = require("node:assert/strict");
const { test } = require("node:test");
const { captureScreenshot, screenshotPath } = require("../docs-screenshot.cjs");
const { afterBrowserReply, fixture, poll, rpc, spawnedPane, start, userWorkspace } = require("./fixture.cjs");

test("sharing_review_scope keeps file, workspace and export distinct", async (t) => {
  const { page, calls } = await start(t);
  await page.locator("#open-settings").click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const workspace = settings.getByRole("group", { name: "This workspace", exact: true });
  const sharing = workspace.getByRole("button", { name: "Sharing", exact: true });
  assert(await sharing.isVisible());
  await sharing.click();
  const panel = settings.getByRole("region", { name: "Workspace sharing", exact: true });
  await panel.waitFor();
  assert.equal(await sharing.getAttribute("aria-current"), "true");
  const source = 'version = 1\nname = "Imported project"\n';
  const importer = panel.getByRole("region", { name: "Import", exact: true });
  await importer.locator("#sharing-file").setInputFiles({
    name: "reviewed.toml", mimeType: "application/toml", buffer: Buffer.from(source),
  });
  await importer.getByRole("button", { name: "Preview import" }).click();
  const review = panel.getByRole("region", { name: "Import review", exact: true });
  const scope = review.getByRole("group", { name: "Reviewed import scope", exact: true });
  assert.match(await scope.textContent(), /reviewed\.toml/);
  assert.match(await scope.textContent(), /Fixture project.*\/fixture\/project/s);
  await review.getByRole("radio", { name: "Use incoming" }).check();
  await review.getByRole("button", { name: "Review resolutions" }).click();
  assert.match(await scope.textContent(), /reviewed\.toml/);
  const download = page.waitForEvent("download");
  await panel.getByRole("region", { name: "Export", exact: true })
    .getByRole("button", { name: "Export workspace TOML" }).click();
  assert.equal((await download).suggestedFilename(), "daedalus-workspace.toml");
  assert(await scope.isVisible());
  assert.equal(calls.filter(({ request }) => request.action === "sharing.apply_import").length, 0);
  assert.deepEqual(calls.find(({ request }) => request.action === "sharing.preview_import").request.source, { Text: source });
  assert.equal(calls.find(({ request }) => request.action === "sharing.export").request.workspace_id, fixture.workspace);
});

test("sharing_review_scope invalidates the reviewed repository destination after editing it", async (t) => {
  const { page, calls } = await start(t);
  await page.getByRole("button", { name: "Sharing", exact: true }).click();
  const panel = page.getByRole("region", { name: "Workspace sharing", exact: true });
  await panel.getByLabel("Apply to").selectOption("new");
  const destination = panel.getByLabel("Directory on daemon host");
  await destination.fill("/fixture/reviewed-checkout");
  await panel.getByRole("radio", { name: "Repository configuration", exact: true }).check();
  await panel.getByRole("button", { name: "Preview import" }).click();
  const review = panel.getByRole("region", { name: "Import review", exact: true });
  await review.waitFor();
  const scope = review.getByRole("group", { name: "Reviewed import scope", exact: true });
  assert(await scope.isVisible());
  assert.match(await scope.textContent(), /Repository configuration/);
  assert.match(await scope.textContent(), /\/fixture\/reviewed-checkout/);
  await destination.fill("/fixture/replacement-checkout");
  await review.waitFor({ state: "hidden" });
  assert.equal(await panel.getByRole("button", { name: "Create reviewed workspace" }).count(), 0);
  assert.deepEqual(calls.find(({ request }) => request.action === "sharing.preview_creation").request,
    { action: "sharing.preview_creation", root_dir: "/fixture/reviewed-checkout", source: "Repo", linked: false });
  assert.equal(calls.filter(({ request }) => request.action === "sharing.apply_creation").length, 0);
});

test("sharing previews a browser file and requires a reviewed conflict resolution before apply", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.assignments = [{ id: "agent", name: "Coding agent", role: "agent", argv: ["codex", "one two"] }];
    state.settings.document.templates = [{ id: "checks-template", name: "Checks template", definition: {
      sources: [{ id: "check", kind: "command", command: { argv: ["cargo", "check"], env: ["RUST_LOG"], timeout_seconds: 30 },
        refresh: { interval_seconds: 120, on_runner_completion: true } }],
      actions: [{ id: "test", label: "Run tests", kind: "command", command: { argv: ["cargo", "test"] }, run_in_runner: true }],
    } }];
    state.settings.document.widgets = [{ id: "checks", name: "Checks", template: "checks-template", pinned: false }];
  });
  await page.setViewportSize({ width: 1200, height: 800 });
  await page.getByRole("heading", { name: userWorkspace.name }).waitFor();
  await page.getByRole("button", { name: "Sharing", exact: true }).click();
  const sharing = page.getByRole("dialog", { name: "Workspace settings" });
  await sharing.getByText("Repository configuration is available to review.").waitFor();
  assert.equal((await sharing.boundingBox()).width, 940);
  const panel = sharing.getByRole("region", { name: "Workspace sharing" });
  const rail = sharing.getByRole("navigation", { name: "Settings sections" });
  assert.equal(await rail.getByRole("button", { name: "Sharing", exact: true }).getAttribute("aria-current"), "true");
  assert((await panel.boundingBox()).x > (await rail.boundingBox()).x);
  await sharing.getByRole("button", { name: "Back", exact: true }).click();
  const internalEntry = sharing.getByRole("button", { name: "Import / export", exact: true });
  assert(await internalEntry.evaluate((node) => node === document.activeElement));
  await rail.getByRole("button", { name: "Workspace", exact: true }).click();
  await sharing.getByLabel("Workspace name").fill("Unsaved workspace draft");
  await rail.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await internalEntry.press("Enter");
  assert(await panel.getByRole("heading", { name: "Workspace sharing" }).evaluate((node) => node === document.activeElement));
  const previewButton = await sharing.getByRole("button", { name: "Preview import" }).boundingBox();
  const exportButton = await sharing.getByRole("button", { name: "Export workspace TOML" }).boundingBox();
  assert.equal(previewButton.height, 29);
  assert.equal(exportButton.height, 29);
  assert(previewButton.x < exportButton.x);
  assert.deepEqual(calls.find(({ request }) => request.action === "sharing.repo_status").request,
    { action: "sharing.repo_status", workspace_id: fixture.workspace });
  const contents = 'version = 1\nname = "Imported project"\n';
  await sharing.locator("#sharing-file").setInputFiles({
    name: "shared.toml", mimeType: "application/toml", buffer: Buffer.from("\ufeff" + contents),
  });
  await sharing.getByText("shared.toml", { exact: true }).waitFor();
  const screenshot = screenshotPath("browser-sharing-file.png");
  if (screenshot) await captureScreenshot(page, sharing, { path: screenshot });
  await sharing.getByRole("button", { name: "Preview import" }).click();
  await sharing.getByText("A choice is required for each conflict.").waitFor();
  const summary = sharing.getByRole("region", { name: "Proposed setup" });
  await summary.getByText('["codex","one two"]', { exact: true }).waitFor();
  await summary.getByText("Every 120s and on runner completion", { exact: false }).waitFor();
  await summary.getByText("Environment names · RUST_LOG", { exact: false }).waitFor();
  await summary.getByText("Manual runner launch", { exact: false }).waitFor();
  assert(await sharing.getByRole("button", { name: "Apply reviewed import" }).isDisabled());
  const local = sharing.getByRole("radio", { name: "Keep local" });
  const incoming = sharing.getByRole("radio", { name: "Use incoming" });
  assert.equal((await local.boundingBox()).y, (await incoming.boundingBox()).y);
  await page.setViewportSize({ width: 350, height: 720 });
  assert(await sharing.evaluate((node) => node.scrollWidth <= node.clientWidth));
  assert((await local.boundingBox()).y < (await incoming.boundingBox()).y);
  await sharing.getByRole("radio", { name: "Use incoming" }).check();
  await sharing.getByRole("button", { name: "Review resolutions" }).click();
  await sharing.getByText("Review complete. Apply the proposed workspace settings.").waitFor();
  await sharing.getByRole("button", { name: "Apply reviewed import" }).click();
  await sharing.getByText("Workspace settings imported.").waitFor();
  const preview = calls.find(({ request }) => request.action === "sharing.preview_import");
  const applied = calls.find(({ request }) => request.action === "sharing.apply_import");
  assert.deepEqual(preview.request.source, { Text: contents });
  assert.equal(applied.request.revision, 3);
  assert.deepEqual(applied.request.resolutions, { name: "incoming" });
  const download = page.waitForEvent("download");
  await sharing.getByRole("button", { name: "Export workspace TOML" }).click();
  assert.equal((await download).suggestedFilename(), "daedalus-workspace.toml");
  await rail.getByRole("button", { name: "Workspace", exact: true }).click();
  assert.equal(await sharing.getByLabel("Workspace name").inputValue(), "Unsaved workspace draft");
  await sharing.getByRole("button", { name: "Load current settings" }).click();
  assert.equal(await sharing.getByLabel("Workspace name").inputValue(), "Imported project");
  await rail.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await internalEntry.click();
  await panel.getByText("Select TOML file", { exact: true }).waitFor();
  assert.equal(await sharing.locator("#sharing-file").inputValue(), "");
});

test("Sharing restores focus to Preview import when a conflict retires the review", async (t) => {
  for (const moveFocus of [false, true]) {
    const { page } = await start(t);
    let release;
    let received = false;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    await page.route("**/api/v2/actions/sharing.apply_import", async (route) => {
      const { request } = route.request().postDataJSON();
      received = true;
      await held;
      await route.fulfill({ json: {
        cursor: fixture.cursor, result: rpc("WorkbenchConflict", { revision: 8, document: { ...request.incoming } }),
      } });
    }, { times: 1 });
    await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
    await page.getByRole("button", { name: "Sharing", exact: true }).press("Enter");
    const settings = page.getByRole("dialog", { name: "Workspace settings" });
    await settings.locator("#sharing-file").setInputFiles({
      name: "shared.toml", mimeType: "application/toml", buffer: Buffer.from('version = 1\nname = "Imported project"\n'),
    });
    const preview = settings.getByRole("button", { name: "Preview import", exact: true });
    await preview.press("Enter");
    await settings.getByRole("radio", { name: "Use incoming", exact: true }).check();
    await settings.getByRole("button", { name: "Review resolutions", exact: true }).press("Enter");
    const apply = settings.getByRole("button", { name: "Apply reviewed import", exact: true });
    await apply.waitFor();
    await page.waitForFunction(() => !document.getElementById("settings").dataset.busy);
    await apply.press("Enter");
    await poll(() => received);
    const status = settings.locator("#sharing-status");
    const focus = (control) => control.evaluate((node) => node === document.activeElement);
    const picker = settings.getByRole("button", { name: "Select TOML file for workspace import", exact: true });
    assert(await focus(status));
    if (moveFocus) await picker.focus();
    release();
    await status.getByText("Workspace settings changed. Preview the import again.", { exact: true }).waitFor();
    await settings.getByRole("region", { name: "Import review", exact: true }).waitFor({ state: "hidden" });
    assert(await preview.isEnabled());
    assert(await focus(moveFocus ? picker : preview));
  }
});

test("a delayed Sharing preview cannot publish after leaving its settings section", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let pending = false;
  const { page } = await start(t);
  await page.route("**/api/v2/actions/sharing.preview_import", async (route) => {
    const response = await route.fetch();
    pending = true;
    await held;
    await route.fulfill({ response, headers: { ...response.headers(), "x-fixture-held": "true" } });
  }, { times: 1 });
  await page.getByRole("button", { name: "Sharing", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("radio", { name: "Repository configuration" }).check();
  await settings.getByRole("button", { name: "Preview import" }).click();
  await poll(() => pending);
  await settings.getByRole("button", { name: "Preferences", exact: true }).click();
  await settings.getByRole("heading", { name: "Preferences" }).waitFor();
  const late = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
  release();
  await afterBrowserReply(page, await late);
  assert.equal(await settings.locator("#sharing-status").textContent(), "");
  assert.equal(await settings.locator("#sharing-review").isVisible(), false);
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "Import / export" }).click();
  assert.equal(await settings.getByRole("region", { name: "Import review" }).count(), 0);
});

for (const conflict of [false, true]) {
  test(`a delayed Sharing ${conflict ? "conflict" : "success"} cannot adopt settings in the replacement workspace`, async (t) => {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    let submitted;
    const { page, state } = await start(t);
    await page.getByRole("heading", { name: userWorkspace.name }).waitFor();
    await page.route("**/api/v2/actions/sharing.apply_import", async (route) => {
      const request = route.request().postDataJSON().request;
      const key = conflict ? "WorkbenchConflict" : "Workbench";
      submitted = request.workspace_id;
      await held;
      await route.fulfill({ headers: { "x-fixture-held": "true" }, json: {
        cursor: fixture.cursor, result: rpc(key, { revision: 8, document: { ...request.incoming } }),
      } });
    }, { times: 1 });
    await page.getByRole("button", { name: "Sharing", exact: true }).click();
    const sharing = page.getByRole("dialog", { name: "Workspace settings" });
    await sharing.locator("#sharing-file").setInputFiles({
      name: "shared.toml", mimeType: "application/toml", buffer: Buffer.from('version = 1\nname = "Imported project"\n'),
    });
    await sharing.getByRole("button", { name: "Preview import" }).click();
    await sharing.getByRole("radio", { name: "Use incoming" }).check();
    await sharing.getByRole("button", { name: "Review resolutions" }).click();
    const apply = sharing.getByRole("button", { name: "Apply reviewed import" });
    await apply.click();
    await poll(() => submitted === fixture.workspace);
    state.workspace = { ...userWorkspace, id: spawnedPane, name: "Replacement workspace", panes: [] };
    state.settings = { revision: 2, document: { ...state.settings.document, name: "Replacement settings" } };
    await page.evaluate(() => refreshWorkspace(true));
    await page.locator("#workspace-name").getByText("Replacement workspace").waitFor();
    const late = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
    release();
    await afterBrowserReply(page, await late);
    const dialogFeedback = await page.locator("#sharing-status").textContent();
    await sharing.getByRole("button", { name: "Close" }).click();
    await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
    const settings = page.getByRole("dialog", { name: "Workspace settings" });
    await settings.getByRole("button", { name: "Save shared settings" }).waitFor();
    assert.equal(await settings.getByLabel("Workspace name").inputValue(), "Replacement settings");
    assert.equal(dialogFeedback, "");
  });
}

for (const template of [false, true]) {
  test(`malformed UTF-8 stops a ${template ? "template" : "workspace"} TOML import before the daemon request`, async (t) => {
    const { page, calls } = await start(t);
    const file = {
      name: "bad.toml", mimeType: "application/toml",
      buffer: Buffer.concat([Buffer.from('version = 1\nname = "Bad '), Buffer.from([0xff]), Buffer.from('"\n')]),
    };
    await page.getByRole("button", { name: template ? "Workspace settings" : "Sharing", exact: true }).click();
    const dialog = page.getByRole("dialog", { name: "Workspace settings" });
    if (template) await dialog.getByRole("button", { name: "Templates", exact: true }).click();
    const input = dialog.locator(template ? "#template-file" : "#sharing-file");
    const field = dialog.getByRole("button", {
      name: template ? "Select TOML file for template import" : "Select TOML file for workspace import",
    });
    const filename = field.locator("[data-file-name]");
    const submit = dialog.getByRole("button", { name: template ? "Review template file" : "Preview import" });
    const chrome = () => field.evaluate((control) => {
      const row = control.closest(".workspace-composer-field");
      const style = getComputedStyle(row ?? control);
      return style.outlineStyle + " " + style.boxShadow;
    });
    const unfocused = await chrome();
    assert.equal(await input.isVisible(), false, "the native file input should not be rendered");
    await submit.click();
    await dialog.getByText(template ? "Choose a template file first." : "Choose a workspace TOML file.", { exact: true }).waitFor();
    await field.focus();
    await page.keyboard.press("Tab");
    await page.keyboard.press("Shift+Tab");
    assert.equal(await filename.textContent(), "Select TOML file");
    assert(await field.evaluate((control) => control.matches(":focus-visible")));
    const focused = await chrome();
    assert.match(focused, /^none .* -2px .* inset$/);
    assert.notEqual(focused, unfocused);
    const [picker] = await Promise.all([
      page.waitForEvent("filechooser", { timeout: 10000 }),
      field.press("Enter"),
    ]);
    await picker.setFiles(file);
    assert.equal(await filename.textContent(), "bad.toml");
    await input.setInputFiles([]);
    assert.equal(await filename.textContent(), "Select TOML file");
    const [pointerPicker] = await Promise.all([
      page.waitForEvent("filechooser", { timeout: 10000 }),
      (template ? field : dialog.getByText("Workspace TOML file", { exact: true })).click(),
    ]);
    await pointerPicker.setFiles([]);
    await field.evaluate((control) => {
      const dataTransfer = new DataTransfer();
      dataTransfer.items.add(new File([new Uint8Array([0xff])], "dropped.toml", { type: "application/toml" }));
      control.dispatchEvent(new DragEvent("drop", { bubbles: true, cancelable: true, dataTransfer }));
    });
    assert.equal(await filename.textContent(), "dropped.toml");
    await submit.click();
    await dialog.getByText("The selected file is not UTF-8.", { exact: true }).waitFor();
    assert(!calls.some(({ request }) => request.action === (template ? "widget.template.decode" : "sharing.preview_import")));
  });
}
