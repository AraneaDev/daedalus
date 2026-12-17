const assert = require("node:assert/strict");
const { spawn } = require("node:child_process");
const { randomUUID } = require("node:crypto");
const { mkdtempSync, rmSync } = require("node:fs");
const { readFile } = require("node:fs/promises");
const { tmpdir } = require("node:os");
const { join } = require("node:path");
const { test } = require("node:test");
const { chromium } = require(process.env.DAEDALUS_PLAYWRIGHT_MODULE || "playwright");
const { captureScreenshot, screenshotPath } = require("./docs-screenshot.cjs");

const bin = process.env.DAEDALUS_TEST_BIN_DIR || join(__dirname, "..", "..", "target", "debug");
const toml = 'version = 1\nname = "Disposable café"\n';

async function daemon(t) {
  const directory = mkdtempSync(join(tmpdir(), "daedalus-local-"));
  const child = spawn(join(bin, "daedalusd"), [
    "--socket", join(directory, "rpc.sock"), "--runtime-dir", join(directory, "run"),
    "--events-socket", join(directory, "events.sock"), "--state-file", join(directory, "state.json"),
    "--web-port", "0", "--automation-token", "browser-local-fixture",
  ], { stdio: ["ignore", "ignore", "pipe"] });
  const exited = new Promise((resolve) => child.once("close", resolve));
  t.after(async () => {
    child.kill();
    await exited;
    rmSync(directory, { recursive: true, force: true });
  });
  return new Promise((resolve, reject) => {
    let output = "";
    child.once("error", reject);
    child.once("exit", (code) => reject(new Error("Daemon exited before binding: " + code)));
    child.stderr.on("data", (chunk) => {
      output += chunk;
      const match = output.match(/Web workbench: (http:\/\/127\.0\.0\.1:\d+\/#\w+)/);
      if (match) resolve(new URL(match[1]));
    });
  });
}

test("pane view targets one connected browser and acknowledges focus and zoom", { timeout: 45000 }, async (t) => {
  const launch = await daemon(t);
  const browser = await chromium.launch({ executablePath: process.env.DAEDALUS_CHROMIUM });
  t.after(() => browser.close());
  const project = mkdtempSync(join(tmpdir(), "daedalus-view-"));
  t.after(() => rmSync(project, { recursive: true, force: true }));
  const post = (request, session_id, token = launch.hash.slice(1)) => fetch(
    launch.origin + "/api/v2/actions/" + request.action, {
      method: "POST",
      headers: { Authorization: "Bearer " + token, "Content-Type": "application/json" },
      body: JSON.stringify({ request, session_id, request_id: randomUUID() }),
    });
  const action = async (request, session) => {
    const response = await post(request, session);
    assert.equal(response.status, 200, await response.clone().text());
    return (await response.json()).result.value;
  };
  const waitFor = async (read, ready) => {
    for (let i = 0; i < 80; ++i) {
      const result = await read();
      if (ready(result)) return result;
      await new Promise((resolve) => setTimeout(resolve, 100));
    }
    assert.fail("Timed out waiting for viewer");
  };
  const workspace_id = (await action({ action: "workspace.create_manual", name: "View", root_dir: project })).WorkspaceCreated.id;
  const spawn = async (role) => (await action({
    action: "terminal.spawn", workspace_id, role, shell: "/bin/sh", command: null, env: {}, cols: 80, rows: 24,
  })).PaneSpawned.id;
  const panes = [await spawn("agent"), await spawn("service")];
  const read = () => action({ action: "terminal.tasks", workspace_id });
  const tasks = await read();
  tasks.tabs.push({ id: randomUUID(), name: "Review", panes, ratio: 50, vertical: false });
  const saved = await action({ action: "terminal.save_tasks", workspace_id, tasks });
  const open = async () => {
    const page = await browser.newPage({ viewport: { width: 1400, height: 900 } });
    await page.goto(launch.href);
    await page.locator('[data-task-count="2"]').waitFor();
    await page.getByTestId("terminal-" + panes[0]).click();
    return page;
  };
  const one = await open();
  const [target] = await waitFor(() => action({ action: "client.sessions.list" }),
    (sessions) => sessions.some((session) => session.capabilities.includes("pane.view")));
  const two = await open();
  const request = { action: "pane.view", workspace_id, pane_id: panes[1], revision: saved.revision, zoom: true };
  assert.equal((await post(request, target.session_id, "browser-local-fixture")).status, 403);
  const send = async (changes) => {
    const receipt = await action({ ...request, ...changes }, target.session_id);
    return waitFor(() => action({ action: "client.request.status", receipt }),
      ({ state }) => !["pending", "running"].includes(state));
  };
  const active = (page, id) => page.locator('#terminals [aria-current="true"][data-id="' + id + '"]').waitFor();
  assert.equal((await send({ revision: saved.revision - 1 })).state, "declined");
  await active(one, panes[0]);
  assert.deepEqual(await send({}), { state: "completed", result: { type: "done" } });
  await active(one, panes[1]);
  await active(two, panes[0]);
  assert.equal(await one.locator("#split-terminals").isVisible(), false);
  assert.equal(await two.locator("#split-terminals").isVisible(), true);
  assert.equal(await one.evaluate((id) => localStorage.getItem("daedalus.browser.pane." + id), workspace_id), panes[0]);
  assert.equal((await send({ zoom: false })).state, "completed");
  assert.equal((await send({ pane_id: panes[0], zoom: null })).state, "completed");
  await active(one, panes[0]);
  assert.deepEqual(await read(), saved);
});

test("browser approval requires activation and handles clipboard, TOML, links and editor restriction", { timeout: 45000 }, async (t) => {
  const launch = await daemon(t);
  const browser = await chromium.launch({ executablePath: process.env.DAEDALUS_CHROMIUM });
  t.after(() => browser.close());
  const context = await browser.newContext({ acceptDownloads: true });
  await context.grantPermissions(["clipboard-read", "clipboard-write"], { origin: launch.origin });
  const page = await context.newPage();
  // A legacy daemon registers a private credential without viewer negotiation.
  await page.route("**/api/v2/client/register", async (route) => {
    const response = await route.fetch();
    const { credential } = await response.json();
    await route.fulfill({ response, json: { credential } });
  });
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.goto(launch.href);

  const headers = { Authorization: "Bearer browser-local-fixture", "Content-Type": "application/json" };
  const action = (request, session_id = null, request_id = null) => fetch(
    launch.origin + "/api/v2/actions/" + request.action,
    { method: "POST", headers, body: JSON.stringify({ session_id, request_id, request }) },
  );
  const value = async (response) => {
    assert.equal(response.status, 200, await response.clone().text());
    return (await response.json()).result.value;
  };
  const until = async (read, ready) => {
    for (let attempt = 0; attempt < 80; attempt++) {
      const result = await read();
      if (ready(result)) return result;
      await new Promise((resolve) => setTimeout(resolve, 100));
    }
    assert.fail("Timed out waiting for local action");
  };
  const sessions = () => action({ action: "client.sessions.list" }).then(value);
  const [session] = await until(sessions, (items) => items.length > 0);
  assert.deepEqual(Object.keys(session).sort(), ["capabilities", "client_type", "session_id"]);
  assert.equal(session.client_type, "browser");
  assert(session.capabilities.includes("clipboard.read_text"));
  assert(!session.capabilities.includes("app.open_editor"));
  const catalog = await fetch(launch.origin + "/api/v2/actions?session_id=" + session.session_id, { headers });
  const editor = (await catalog.json()).actions.find(({ id }) => id === "app.open_editor");
  assert.equal(editor.available, false);
  assert.equal((await action({ action: "app.open_editor", path: "/private/test.txt" }, session.session_id, randomUUID())).status, 400);

  const submit = (request) => action(request, session.session_id, randomUUID()).then(value);
  const status = (receipt) => action({ action: "client.request.status", receipt }).then(value);
  const settled = (receipt) => until(() => status(receipt), ({ state }) => !["pending", "running"].includes(state));
  const dialog = (name) => page.getByRole("dialog", { name });
  const click = (name, button) => dialog(name).getByRole("button", { name: button, exact: true }).click();

  // Keep the real browser APIs in the call path and capture activation at the boundary.
  await page.evaluate(() => {
    window.clipboardActivation = [];
    for (const method of ["readText", "writeText"]) {
      const real = navigator.clipboard[method].bind(navigator.clipboard);
      navigator.clipboard[method] = (...args) => {
        window.clipboardActivation.push([method, navigator.userActivation.isActive]);
        return real(...args);
      };
    }
  });
  const declined = await submit({ action: "clipboard.write_text", text: "must never be written" });
  await dialog("Write clipboard text").getByText("Requested by Automation (authenticated)").waitFor();
  assert.equal((await status(declined)).state, "pending");
  await click("Write clipboard text", "Decline");
  assert.deepEqual(await settled(declined), { state: "declined" });
  assert.deepEqual(await page.evaluate(() => window.clipboardActivation), []);

  const write = await submit({ action: "clipboard.write_text", text: toml });
  await click("Write clipboard text", "Replace clipboard once");
  assert.deepEqual(await settled(write), { state: "completed", result: { type: "done" } });
  const read = await submit({ action: "clipboard.read_text" });
  await dialog("Read clipboard text").getByText("Clipboard text will be returned to the requester.").waitFor();
  const screenshot = screenshotPath("browser-local-approval.png");
  if (screenshot) {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.waitForFunction(() => document.documentElement.dataset.theme === "dark");
    await captureScreenshot(page, dialog("Read clipboard text"), { path: screenshot });
  }
  await click("Read clipboard text", "Share clipboard once");
  assert.deepEqual(await settled(read), { state: "completed", result: { type: "clipboard_text", text: toml } });
  assert.deepEqual(await page.evaluate(() => window.clipboardActivation), [["writeText", true], ["readText", true]]);

  const cdp = await context.newCDPSession(page);
  const { targetInfo: { browserContextId } } = await cdp.send("Target.getTargetInfo");
  await cdp.send("Browser.setPermission", {
    permission: { name: "clipboard-read" }, setting: "denied", origin: launch.origin, browserContextId,
  });
  assert.equal(await page.evaluate(async () => (await navigator.permissions.query({ name: "clipboard-read" })).state), "denied");
  const denied = await submit({ action: "clipboard.read_text" });
  await click("Read clipboard text", "Share clipboard once");
  assert.deepEqual(await settled(denied), { state: "failed", result: "permission_denied" });
  assert.deepEqual(await page.evaluate(() => window.clipboardActivation), [["writeText", true], ["readText", true], ["readText", true]]);

  const open = await submit({ action: "file.pick_open", kind: "workspace" });
  await dialog("Open Workspace TOML").getByText(/selected filename and file text will be returned/).waitFor();
  const [picker] = await Promise.all([page.waitForEvent("filechooser"), click("Open Workspace TOML", "Choose TOML file")]);
  await picker.setFiles({ name: "disposable.toml", mimeType: "application/toml", buffer: Buffer.from(toml) });
  assert.deepEqual(await settled(open), {
    state: "completed", result: { type: "selected_file", basename: "disposable.toml", text: toml },
  });

  const invalid = await submit({ action: "file.pick_open", kind: "widget_template" });
  const [invalidPicker] = await Promise.all([page.waitForEvent("filechooser"), click("Open Widget-template TOML", "Choose TOML file")]);
  await invalidPicker.setFiles({ name: "disposable.toml", mimeType: "application/toml", buffer: Buffer.from([255]) });
  assert.deepEqual(await settled(invalid), { state: "failed", result: "invalid_text" });

  const cancel = await submit({ action: "file.pick_open", kind: "widget_template" });
  const [cancelPicker] = await Promise.all([page.waitForEvent("filechooser"), click("Open Widget-template TOML", "Choose TOML file")]);
  // Playwright intercepts native choosers. Deliver the browser's cancel event to that input.
  await cancelPicker.element().dispatchEvent("cancel");
  assert.deepEqual(await settled(cancel), { state: "cancelled" });

  await page.evaluate(() => Object.defineProperty(window, "showSaveFilePicker", { value: undefined }));
  const save = await submit({ action: "file.pick_save", kind: "widget_template", basename: "disposable-save.toml", text: toml });
  const [download] = await Promise.all([page.waitForEvent("download"), click("Save Widget-template TOML", "Save TOML once")]);
  assert.equal(download.suggestedFilename(), "disposable-save.toml");
  assert.equal(await readFile(await download.path(), "utf8"), toml);
  assert.deepEqual(await settled(save), { state: "completed", result: { type: "download_started" } });

  const link = launch.origin + "/?test=approved-link";
  const openUrl = await submit({ action: "app.open_url", url: link });
  await dialog("Open link").getByText(link, { exact: true }).waitFor();
  const [popup] = await Promise.all([page.waitForEvent("popup"), click("Open link", "Open link once")]);
  await popup.waitForURL(link);
  assert.equal(await popup.evaluate(() => window.opener), null);
  await popup.close();
  assert.deepEqual(await settled(openUrl), { state: "completed", result: { type: "done" } });
  assert(!(await sessions()).find((item) => item.session_id === session.session_id).capabilities.includes("pane.view"));
  assert.deepEqual(errors, []);
});

async function interactiveViewer(t) {
  const launch = await daemon(t);
  const browser = await chromium.launch({ executablePath: process.env.DAEDALUS_CHROMIUM });
  t.after(() => browser.close());
  const context = await browser.newContext();
  const page = await context.newPage();
  const other = await page.context().newPage();
  page.setDefaultTimeout(5000);
  await other.goto(launch.href);
  let pending;
  const commands = [];
  await page.route("**/api/v2/client/register", (route) =>
    route.fulfill({ json: { credential: "test-tab", poll_viewer: true, poll_interactive: true } }));
  await page.route("**/api/v2/client/command", (route) => {
    const command = route.request().postDataJSON();
    if (command.command === "poll_interactive") {
      const value = pending ?? null;
      pending = null;
      return route.fulfill({ json: { value } });
    }
    commands.push(command);
    return route.fulfill({ json: {} });
  });
  await page.goto(launch.href);
  async function send(request, expires_in_ms = 5000) {
    const approval_id = randomUUID();
    pending = { request, approval_id, expires_in_ms };
    await page.waitForResponse((response) => response.url().endsWith("/client/command") &&
      response.request().postDataJSON().command === "finish", { timeout: 5000 });
    const [begin, finish] = commands.splice(0);
    assert.deepEqual(begin, { command: "begin", approval_id });
    assert.equal(finish.approval_id, approval_id);
    return finish.outcome;
  }
  return { page, other, send };
}

test("custom_alert_once keeps notifications private and separate from the inbox", async (t) => {
  const { page, other, send } = await interactiveViewer(t);
  await page.evaluate(() => { window.AudioContext = undefined; });
  const request = { action: "notification.show", event_id: "one", title: "Build", body: "<b>Ready</b>", corner: "top-left", sound: true };
  const failed = { state: "failed", result: "unavailable" };
  assert.deepEqual(await send(request, 0), failed);
  assert.deepEqual(await send({ ...request, title: "bad\u202e" }), failed);
  assert.deepEqual(await send({ ...request, title: "é".repeat(65) }), failed);
  assert.equal((await send(request)).state, "completed");
  assert.equal((await send(request)).state, "completed");
  const alerts = page.locator('#custom-alerts [data-corner="top-left"] article');
  assert.equal(await alerts.count(), 1);
  assert.match(await alerts.innerText(), /<b>Ready<\/b>/);
  assert.match(await alerts.innerText(), /Sound unavailable/);
  assert.equal(await page.locator("#inbox-alerts > *").count(), 0);
  assert.equal(await other.locator("#custom-alerts article").count(), 0);
  await alerts.getByRole("button", { name: "Dismiss" }).click();
  await page.evaluate(() => document.getElementById("alert-custom").click());
  assert.equal(await page.locator("#custom-alerts article").count(), 0);
  assert.deepEqual(await send({ ...request, event_id: "muted" }), failed);
  await page.evaluate(() => document.getElementById("alert-custom").click());
  await page.evaluate(() => {
    window.AudioContext = class {
      constructor() { throw new Error("Audio denied"); }
    };
  });
  assert.equal((await send({ ...request, event_id: "denied" })).state, "completed");
  assert.match(await alerts.first().innerText(), /Sound unavailable/);
  await page.evaluate(() => {
    window.AudioContext = class {
      state = "suspended";
      createOscillator() { window.queuedAudio = true; }
    };
  });
  assert.equal((await send({ ...request, event_id: "suspended" })).state, "completed");
  assert.match(await alerts.first().innerText(), /Sound unavailable/);
  assert.equal(await page.evaluate(() => window.queuedAudio), undefined);
  assert.equal((await send({ ...request, event_id: "quiet", sound: false })).state, "completed");
  assert.doesNotMatch(await alerts.first().innerText(), /Sound unavailable/);
  assert.deepEqual(await send({ ...request, event_id: "limited" }), failed);
});

test("feedback_draft_review requires a trusted handoff to the fixed destination", async (t) => {
  const { page, other, send } = await interactiveViewer(t);
  await page.evaluate(() => {
    window.effects = [];
    window.open = () => ({ location: { replace: (url) => window.effects.push(["open", url]) } });
    navigator.clipboard.writeText = async (text) => window.effects.push(["copy", text]);
  });
  const effects = () => page.evaluate(() => window.effects);
  const request = { action: "feedback.draft", origin: "agent", text: "https://invalid.example/\n\t<script>bad()</script>" };
  const dialog = page.locator("#feedback-draft");
  const input = dialog.locator("#feedback-text");
  assert.equal((await send(request)).state, "completed");
  assert.match(await dialog.innerText(), /agent/i);
  assert.equal(await input.inputValue(), request.text);
  assert.equal(await other.locator("#feedback-text").inputValue(), "");
  await dialog.getByText("Copy and open GitHub").evaluate((node) => node.click());
  await dialog.getByText("Cancel").click();
  assert.deepEqual(await effects(), []);
  assert.equal((await send({ ...request, origin: "person" })).state, "completed");
  assert.match(await dialog.innerText(), /Requester marked this draft as personal/);
  const oversized = "x".repeat(4097);
  await input.fill("");
  await page.keyboard.insertText(oversized);
  await dialog.getByText("Copy and open GitHub").click();
  await dialog.locator("#feedback-status").filter({ hasText: "4096 UTF-8 bytes" }).waitFor();
  assert.equal(await input.inputValue(), oversized);
  assert.deepEqual(await effects(), []);
  await input.fill("Reviewed");
  await dialog.getByText("Copy and open GitHub").click();
  await dialog.waitFor({ state: "hidden" });
  assert.deepEqual(await effects(), [["copy", "Reviewed"], ["open", "https://github.com/AraneaDev/daedalus/issues/new"]]);
  await page.waitForFunction(() => document.getElementById("feedback-text").value === "");
  assert.equal((await send(request)).state, "completed");
  await input.fill("Private copy");
  await dialog.getByRole("button", { name: "Copy", exact: true }).click();
  await dialog.waitFor({ state: "hidden" });
  assert.deepEqual((await effects()).slice(2), [["copy", "Private copy"]]);
});

test("feedback_draft_review cancellation invalidates delayed clipboard handoffs", async (t) => {
  const { page, send } = await interactiveViewer(t);
  await page.evaluate(() => {
    window.opens = 0;
    window.open = () => { window.opens++; };
    window.pendingWrites = [];
    navigator.clipboard.writeText = () => new Promise((resolve) => window.pendingWrites.push(resolve));
  });
  const dialog = page.locator("#feedback-draft");
  const input = dialog.locator("#feedback-text");
  const request = { action: "feedback.draft", origin: "agent", text: "First" };
  assert.equal((await send(request)).state, "completed");
  await dialog.getByText("Copy and open GitHub").click();
  await dialog.getByText("Cancel").click();
  await dialog.waitFor({ state: "hidden" });
  assert.equal((await send({ ...request, text: "Second" })).state, "completed");
  await dialog.getByText("Copy and open GitHub").click();
  await page.evaluate(() => window.pendingWrites.shift()());
  assert.equal(await page.evaluate(() => window.opens), 0);
  assert.equal(await input.inputValue(), "Second");
  assert.equal(await input.isEditable(), false);
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  await page.evaluate(() => window.pendingWrites.shift()());
  assert.equal(await page.evaluate(() => window.opens), 0);
  assert.equal((await send(request)).state, "completed");
  assert.equal(await input.isEditable(), true);
});
