const assert = require("node:assert/strict");
const { test } = require("node:test");
const { fixture, secondPane, start, userWorkspace, uuid } = require("./fixture.cjs");

const png = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=", "base64");
const file = (buffer) => ({ name: "test.png", mimeType: "image/png", buffer });

async function openImage(t) {
  const result = await start(t, userWorkspace, (_, state) => {
    state.tasks = { revision: 1, tabs: [], names: {}, parked: [] };
    state.images = true;
  });
  const { page } = result;
  await page.waitForSelector("#task-shell");
  await page.click("#terminal-tools");
  await page.click("#paste-image");
  await page.setInputFiles("#image-file", file(png));
  return result;
}

test("image paste confirms the workspace and exact pane before sending PNG bytes", async (t) => {
  const { page, calls, errors } = await openImage(t);
  const target = await page.textContent("#image-target");
  for (const id of [fixture.workspace, fixture.pane, "Agent", userWorkspace.name]) assert(target.includes(id));
  const uploads = () => calls.filter(({ request }) => request.action === "terminal.paste_image");
  assert.equal(uploads().length, 0);
  await page.click("#image-upload-confirm");
  await page.locator("#image-upload").waitFor({ state: "hidden" });
  assert.equal(uploads().length, 1);
  assert.match(uploads()[0].request_id, uuid);
  assert.deepEqual(uploads()[0].request, { action: "terminal.paste_image", workspace_id: fixture.workspace,
    pane_id: fixture.pane, png: png.toString("base64") });
  assert(!calls.some(({ request }) => ["terminal.input", "terminal.paste", "terminal.send_bytes"].includes(request.action)));
  assert.deepEqual(errors, []);
});

test("image paste rejects invalid and oversized files before transfer", async (t) => {
  const { page, calls } = await openImage(t);
  for (const buffer of [Buffer.alloc(64), Buffer.alloc(1048577)]) {
    await page.setInputFiles("#image-file", file(buffer));
    await page.click("#image-upload-confirm");
    await page.locator("#image-upload-status").getByText(/Select a/).waitFor();
  }
  assert(!calls.some(({ request }) => request.action === "terminal.paste_image"));
});

for (const change of ["reselected", "closed", "restarted"]) {
  test("image paste refuses a " + change + " destination", async (t) => {
    const { page, calls, state } = await openImage(t);
    if (change === "reselected") {
      await page.evaluate(([other, id]) => { setPane(other); setPane(id); }, [secondPane, fixture.pane]);
    } else if (change === "closed") state.workspace = { ...userWorkspace, panes: userWorkspace.panes.slice(1) };
    else state.daemonCursor = { ...fixture.cursor, epoch: crypto.randomUUID() };
    await page.click("#image-upload-confirm");
    await page.locator("#image-upload-status").getByText(/changed|closed/).waitFor();
    assert(!calls.some(({ request }) => request.action === "terminal.paste_image"));
  });
}

for (const failure of ["denied", "disconnected"]) {
  test("image paste remains unsubmitted after upload " + failure, async (t) => {
    const { page } = await openImage(t);
    let attempts = 0;
    await page.route("**/api/v2/actions/terminal.paste_image", (route) => {
      attempts++;
      return failure === "disconnected" ? route.abort() :
        route.fulfill({ status: 403, json: { error: { code: "unauthorized", message: "Unauthorized" } } });
    });
    await page.click("#image-upload-confirm");
    await page.locator("#image-upload-status").getByText(/Unauthorized|did not confirm/).waitFor();
    assert.equal(attempts, 1);
    assert(await page.isVisible("#image-upload"));
  });
}

async function preferences(page) {
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  await page.click('[data-settings-section="preferences"]');
  await page.click("#terminal-preferences summary");
}
for (const width of [320, 1440]) {
  test("terminal preferences validate, persist and reset at " + width + "px", async (t) => {
    const { page, calls, errors } = await start(t);
    await page.setViewportSize({ width, height: 800 });
    const dimensions = () => page.locator("#terminal-measure").evaluate((node) => {
      const { width, height } = node.getBoundingClientRect();
      return { width, height, ink: getComputedStyle(node).getPropertyValue("--ansi-1") };
    });
    await page.waitForSelector("#screen .terminal-row");
    const initial = await dimensions();
    await preferences(page);
    const apply = () => page.getByRole("button", { name: "Apply terminal preferences" }).click();
    await page.fill("#personal-height", "1.5");
    await page.fill("#personal-width", "1.2");
    await page.fill("#personal-scroll", "3");
    await page.fill("#personal-palette", Array(16).fill("#123456").join(" "));
    await page.selectOption("#personal-sound", "silent");
    await page.fill("#personal-key-close", "H");
    await apply();
    await page.locator("#personal-status").getByText(/saved/).waitFor();
    const next = await dimensions();
    assert(next.width > initial.width && next.height > initial.height);
    assert.equal(next.ink, "#123456");
    await page.fill("#personal-key-close", "F");
    await page.fill("#personal-height", "2");
    await apply();
    await page.locator("#personal-status").getByText(/conflicts/).waitFor();
    assert.deepEqual(await dimensions(), next);
    await page.fill("#personal-key-close", "Q");
    await apply();
    await page.locator("#personal-status").getByText(/reserved/).waitFor();
    await page.fill("#personal-scroll", "12");
    await apply();
    await page.locator("#personal-status").getByText(/Scroll speed/).waitFor();
    await page.reload();
    await page.waitForSelector("#screen .terminal-row");
    assert.deepEqual(await dimensions(), next);
    await page.locator("#terminal-capture").press("Control+Shift+H");
    await page.waitForSelector("#confirm-close");
    await page.keyboard.press("Escape");
    assert(!calls.some(({ request }) => ["terminal.close", "terminal.send_bytes"].includes(request.action)));
    await preferences(page);
    assert.equal(await page.inputValue("#personal-scroll"), "3");
    assert.equal(await page.inputValue("#personal-sound"), "silent");
    await page.click("#personal-reset");
    assert.deepEqual(await dimensions(), initial);
    assert(await page.locator("#settings-content").evaluate((node) => node.scrollWidth <= node.clientWidth));
    assert.deepEqual(errors, []);
  });
}

test("clipboard PNG reviews the host and pane, blocks stale focus and sends only on confirmation", async (t) => {
  const { page, calls, errors } = await start(t, userWorkspace, (_, state) => {
    state.tasks = { revision: 1, tabs: [], names: {}, parked: [] };
    state.images = true;
  });
  await page.waitForSelector("#task-shell");
  const paste = (size = 0) => page.locator("#terminal-capture").evaluate((node, [bytes, size]) => {
    node.focus();
    const clipboardData = new DataTransfer();
    clipboardData.setData("text/plain", "never send this");
    clipboardData.items.add(new File([new Uint8Array(size || bytes)], "image.png", { type: "image/png" }));
    node.dispatchEvent(new ClipboardEvent("paste", { bubbles: true, cancelable: true, clipboardData }));
  }, [[...png], size]);
  const writes = () => calls.filter(({ request }) => ["terminal.paste", "terminal.paste_image", "terminal.input"].includes(request.action));
  await paste();
  assert(await page.isVisible("#image-upload"));
  const label = await page.textContent("#image-target");
  assert(label.includes(new URL(page.url()).host) && label.includes(fixture.pane));
  await page.evaluate(([other, id]) => { setPane(other); setPane(id); }, [secondPane, fixture.pane]);
  await page.click("#image-upload-confirm");
  await page.locator("#image-upload-status").getByText(/changed/).waitFor();
  await page.keyboard.press("Escape");
  await paste(1048577);
  await page.click("#image-upload-confirm");
  await page.locator("#image-upload-status").getByText(/1 MiB/).waitFor();
  await page.keyboard.press("Escape");
  await paste();
  assert.equal(writes().length, 0);
  await page.click("#image-upload-confirm");
  await page.locator("#image-upload").waitFor({ state: "hidden" });
  assert.deepEqual(writes().map(({ request }) => request), [{ action: "terminal.paste_image", workspace_id: fixture.workspace,
    pane_id: fixture.pane, png: png.toString("base64") }]);
  assert.deepEqual(errors, []);
});

test("copy mode blocks terminal menu input including image uploads", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.tasks = { revision: 1, tabs: [], names: {}, parked: [] };
    state.images = true;
  });
  await page.waitForSelector("#screen > *");
  await page.locator("#terminal-capture").focus();
  await page.keyboard.press("Control+Shift+Space");
  await page.click("#terminal-tools");
  assert(await page.isHidden("#paste-image"));
  assert(await page.isDisabled("#paste-clipboard"));
  assert(await page.isDisabled("#interrupt"));
  assert(await page.isHidden("#terminal-input-form"));
  assert(!calls.some(({ request }) => request.action === "terminal.paste_image"));
});
