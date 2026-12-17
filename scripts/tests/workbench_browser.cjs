const assert = require("node:assert/strict");
const { execFileSync, spawn } = require("node:child_process");
const { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } = require("node:fs");
const { tmpdir } = require("node:os");
const { join } = require("node:path");
const { randomUUID } = require("node:crypto");
const { chromium } = require(process.env.DAEDALUS_PLAYWRIGHT_MODULE || "playwright");
const { captureScreenshot, screenshotPath } = require("./docs-screenshot.cjs");
const { clickRefresh } = require("./browser/fixture.cjs");

const bin = process.env.DAEDALUS_TEST_BIN_DIR || join(__dirname, "..", "..", "target", "debug");
const directory = mkdtempSync(join(tmpdir(), "ddweb-"));
const socket = join(directory, "rpc.sock");
const project = join(directory, "project");
mkdirSync(project);
const nextProject = join(directory, "new-project");
mkdirSync(nextProject);
const executable = (name) => join(bin, name + (process.platform === "win32" ? ".exe" : ""));
const daemon = spawn(executable("daedalusd"), [
  "--socket", socket, "--runtime-dir", join(directory, "run"),
  "--events-socket", join(directory, "events.sock"), "--state-file", join(directory, "state.json"),
  "--web-port", "0",
], { stdio: ["ignore", "ignore", "pipe"] });
const ended = new Promise((resolve) => daemon.once("close", resolve));

const url = new Promise((resolve, reject) => {
  let text = "";
  const timeout = setTimeout(() => reject(new Error("Daemon did not print a workbench URL")), 10000);
  function failed(error) {
    clearTimeout(timeout);
    reject(error);
  }
  daemon.once("error", failed);
  daemon.once("exit", (code) => failed(new Error("Daemon exited before binding, code " + code)));
  daemon.stderr.on("data", (chunk) => {
    text += chunk.toString();
    const match = text.match(/Web workbench: (http:\/\/127\.0\.0\.1:\d+\/#\w+)/);
    if (match) {
      clearTimeout(timeout);
      resolve(match[1]);
    }
  });
});
function cli(args, input) {
  return execFileSync(executable("daedalus-ctl"), ["--socket", socket, ...args],
    { encoding: "utf8", input, timeout: 10000 }).trim();
}
function rpc(action) {
  return JSON.parse(cli(["rpc", "run"], JSON.stringify(action))).result;
}

async function main() {
  let browser;
  try {
    const launchUrl = await url;
    const baseUrl = new URL(launchUrl);
    const token = baseUrl.hash.slice(1);
    const bad = await fetch(baseUrl.origin + "/api/v1/actions");
    assert.equal(bad.status, 401);
    const catalog = await fetch(baseUrl.origin + "/api/v1/actions", {
      headers: { Authorization: "Bearer " + token },
    });
    assert.equal(catalog.status, 200);
    assert.deepEqual(await catalog.json(), JSON.parse(cli(["rpc", "list"])));

    browser = await chromium.launch({ executablePath: process.env.DAEDALUS_CHROMIUM, headless: true });
    const page = await browser.newPage({ viewport: { width: 320, height: 720 } });
    const pageErrors = [];
    page.on("pageerror", (error) => pageErrors.push(error.message));
    await page.goto(launchUrl);
    const iconPath = await page.locator('link[rel="icon"][type="image/png"]').getAttribute("href");
    assert.equal(iconPath, "/daedalus.png");
    const iconResponse = await page.request.get(new URL(iconPath, launchUrl).href);
    assert.equal(iconResponse.status(), 200);
    assert.equal(iconResponse.headers()["content-type"], "image/png");
    assert.deepEqual(await iconResponse.body(), readFileSync(join(__dirname, "../../packaging/daedalus.png")));
    const vectorPath = await page.locator('link[rel="icon"][type="image/svg+xml"]').getAttribute("href");
    assert.equal(vectorPath, "/favicon.svg");
    const vectorResponse = await page.request.get(new URL(vectorPath, launchUrl).href);
    assert.equal(vectorResponse.status(), 200);
    assert.equal(vectorResponse.headers()["content-type"], "image/svg+xml; charset=utf-8");
    assert.deepEqual(await vectorResponse.body(), readFileSync(join(__dirname, "../../packaging/daedalus.svg")));
    for (const icon of ["command-search", "split", "focus", "board", "sun", "moon", "settings", "launch", "check", "save", "refresh",
      "agent-claude", "agent-codex", "agent-agy", "agent-shell"]) {
      const path = `/workbench-icons/${icon}.svg`;
      const response = await page.request.get(new URL(path, launchUrl).href);
      assert.equal(response.status(), 200);
      assert.equal(response.headers()["content-type"], "image/svg+xml; charset=utf-8");
      assert.deepEqual(await response.body(), readFileSync(join(__dirname, "../../assets", path)));
    }
    const brandIcon = page.locator("img.brand-mark");
    assert.equal(await brandIcon.getAttribute("src"), iconPath);
    assert.equal(await brandIcon.evaluate(async (icon) => {
      await icon.decode();
      return icon.naturalWidth;
    }), 256);
    await page.getByRole("heading", { name: "No workspaces open", exact: true }).waitFor();
    const emptyImage = screenshotPath("browser-empty.png");
    if (emptyImage) {
      await page.getByRole("button", { name: "Create workspace", exact: true }).waitFor();
      await captureScreenshot(page, page, { path: emptyImage });
    }
    const workspace = cli(["workspace", "create", "Orbit services", "--dir", project]);
    const shell = "/bin/sh";
    const first = cli(["pane", "spawn", workspace, "--shell", shell]);
    const other = cli(["pane", "spawn", workspace, "--shell", shell]);
    await page.getByRole("heading", { name: "Orbit services" }).waitFor();
    await page.getByRole("button", { name: "Agent 2", exact: true }).waitFor();
    assert(!new URL(page.url()).hash);
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));

    await page.keyboard.press("Control+k");
    await page.getByRole("dialog", { name: "Command palette" }).waitFor();
    await page.getByRole("searchbox", { name: "Search commands" }).fill("change theme");
    await page.keyboard.press("Enter");
    await page.getByRole("dialog", { name: "Command palette" }).waitFor({ state: "hidden" });

    const command = "printf 'health: %s\\n' ok";
    const input = page.getByRole("textbox", { name: "Interactive terminal" });
    await input.focus();
    await page.keyboard.type(command);
    await page.keyboard.press("Enter");
    try {
      await page.waitForFunction(() => document.getElementById("screen").textContent.includes("health: ok"), null, { timeout: 10000 });
    } catch (error) {
      const detail = await page.evaluate(() => {
        const rows = [...document.querySelectorAll("#screen .terminal-row")].map((row) => row.textContent.trimEnd()).filter(Boolean);
        return { rows: rows.slice(-8), status: document.getElementById("status").textContent };
      });
      throw new Error("Browser command output was missing. " + JSON.stringify(detail), { cause: error });
    }
    const pane = await page.locator("#pane-id").textContent();
    const remaining = pane === first ? other : first;
    await page.getByRole("button", { name: "Find", exact: true }).click();
    await page.getByLabel("Find terminal text").fill("health: ok");
    await page.getByRole("button", { name: "Search terminal" }).click();
    await page.getByText(/match(?:es)? · rows?/).waitFor();
    assert.equal(rpc({ action: "terminal.search", pane_id: pane, query: "health: ok", case_sensitive: false }).matches.length, 1);

    for (const width of [320, 360, 420, 421, 780, 781, 1024, 1440, 1920]) {
      await page.setViewportSize({ width, height: 900 });
      assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), `viewport ${width}px overflows`);
    }
    await page.setViewportSize({ width: 1440, height: 900 });
    if (process.platform !== "win32") {
      const sample = join(project, "review notes");
      mkdirSync(sample);
      writeFileSync(join(sample, "example.txt"), "<b>plain text</b>\n");
      writeFileSync(join(sample, "example.bin"), Buffer.from([0, 1, 2]));
      await page.click("#toggle-files");
      await page.getByText("review notes", { exact: true }).click();
      await page.getByText("example.txt", { exact: true }).click();
      await page.waitForFunction(() => document.querySelector("#file-content")?.textContent === "<b>plain text</b>\n");
      assert.equal(await page.locator("#file-content b").count(), 0);
      await page.getByText("example.bin", { exact: true }).click();
      await page.getByText(/Binary file/).waitFor();
      assert.equal(await page.textContent("#file-content"), "");
      execFileSync("git", ["init", "-q", "-b", "review", project]);
      execFileSync("git", ["-C", project, "add", "--", "review notes/example.txt"]);
      writeFileSync(join(sample, "example.txt"), "working copy\n");
      await page.click("#changes-mode");
      const changes = page.locator("#files-list button");
      await changes.filter({ hasText: "Unstaged" }).click();
      await page.locator("#file-content").filter({ hasText: "+working copy" }).waitFor();
      await changes.filter({ hasText: "Staged · A" }).click();
      await page.locator("#file-content").filter({ hasText: "+<b>plain text</b>" }).waitFor();
      assert.equal(await page.locator("#file-content b").count(), 0);
      const git = (...args) => execFileSync("git", ["-C", project, ...args], { encoding: "utf8" });
      git("config", "user.name", "Workspace fixture");
      git("config", "user.email", "fixture@example.org");
      git("config", "commit.gpgSign", "false");
      git("config", "core.hooksPath", ".git/hooks");
      await page.click("#commit-review");
      await page.fill("#commit-message", "Include reviewed changes");
      await page.click("#commit-confirm");
      await page.locator("#files-status").filter({ hasText: /Committed [0-9a-f]{12}/ }).waitFor();
      assert.equal(git("show", "HEAD:review notes/example.txt"), "working copy\n");
      assert.equal(git("log", "-1", "--format=%s").trim(), "Include reviewed changes");
      assert.equal(git("status", "--porcelain"), "");
      await page.keyboard.press("Escape");
      await page.locator("#review").waitFor({ state: "hidden" });
      assert.equal(await page.textContent("#pane-id"), pane);
    }
    const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
    if (capture) {
      await page.screenshot({ path: join(capture, "daedalus-workbench-wide.png"), fullPage: true });
    }
    const sidebarImage = screenshotPath("browser-sidebar.png");
    if (sidebarImage) {
      for (const id of ["workspace-details", "activity"]) {
        await page.locator("#" + id + " summary").click();
      }
      await captureScreenshot(page, page, {
        path: sidebarImage, clip: { x: 0, y: 0, width: 740, height: 720 },
      });
      for (const id of ["activity", "workspace-details"]) {
        await page.locator("#" + id + " summary").click();
      }
    }
    if (capture) {
      await page.setViewportSize({ width: 320, height: 720 });
      await page.screenshot({ path: join(capture, "daedalus-workbench-narrow.png"), fullPage: true });
      await page.setViewportSize({ width: 1440, height: 900 });
    }
    await page.getByRole("button", { name: "Agent 2", exact: true }).click();
    assert.equal(await page.locator("#pane-id").textContent(), remaining);
    // Exercise several real scrollback pages, including the join to the live grid.
    await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
    await input.focus();
    await page.keyboard.type("i=1; while [ $i -le 530 ]; do echo copy-row-$i; i=$((i+1)); done");
    await page.keyboard.press("Enter");
    await page.waitForFunction(() => document.getElementById("screen").textContent.includes("copy-row-530"));
    await page.keyboard.press("Control+Shift+Space");
    await page.keyboard.press("Control+a");
    await page.keyboard.press("Enter");
    await page.waitForFunction(() => document.getElementById("status").textContent === "Terminal selection copied.");
    const copied = await page.evaluate(() => navigator.clipboard.readText());
    assert.deepEqual(copied.match(/copy-row-\d+/g), Array.from({ length: 530 }, (_, i) => "copy-row-" + (i + 1)));
    await page.keyboard.press("Escape");
    await page.getByRole("button", { name: "Terminal actions" }).click();
    const closed = rpc({ action: "terminal.close", pane_id: remaining });
    assert.equal(closed.pane_id, remaining);
    await page.getByRole("button", { name: "Agent 2", exact: true }).waitFor({ state: "hidden" });
    await page.getByRole("button", { name: "Replace agent", exact: true }).click();
    await page.getByText("The terminal selection changed. Reopen terminal actions.").waitFor();
    assert.deepEqual(rpc({ action: "workspace.state", workspace_id: workspace }).pane_ids, [pane]);
    const recent = page.getByTestId("action-activity");
    if ((await recent.getAttribute("open")) === null) await recent.locator("summary").click();
    await page.getByText("Closed terminal · CLI (declared)").waitFor();
    await page.getByRole("navigation", { name: "Terminals" })
      .getByRole("button", { name: "Close Agent terminal", exact: true }).click();
    const dialog = page.getByRole("dialog", { name: "Close terminal?" });
    const closeReply = page.waitForResponse((response) =>
      new URL(response.url()).pathname === "/api/v2/actions/terminal.close" &&
      response.request().method() === "POST");
    await dialog.getByRole("button", { name: "Close terminal" }).click();
    const closedInBrowser = await closeReply;
    assert(closedInBrowser.ok(), await closedInBrowser.text());
    await page.getByRole("heading", { name: "No terminals open", exact: true }).waitFor();
    assert.deepEqual(rpc({ action: "workspace.state", workspace_id: workspace }).pane_ids, []);
    const events = JSON.parse(cli(["rpc", "events", "--after", "0"]));
    assert.deepEqual(events.events
      .filter((event) => event.action === "terminal.close" && event.workspace_id === workspace)
      .map((event) => event.origin), ["cli_declared", "http"]);

    await page.getByRole("button", { name: "New workspace" }).click();
    const create = page.getByRole("dialog", { name: "New workspace" });
    await create.getByLabel("Name (optional)", { exact: true }).fill("Created in browser");
    await create.getByLabel("Directory on daemon host").fill(nextProject);
    await create.getByText("Advanced workspace options", { exact: true }).click();
    await create.getByRole("button", { name: "Open with default terminals" }).click();
    await page.getByRole("heading", { name: "Created in browser" }).waitFor();
    await page.getByRole("navigation", { name: "Terminals" }).getByRole("button", { name: "Runner" }).waitFor();
    const newId = new URL(page.url()).searchParams.get("workspace");
    const created = rpc({ action: "workspace.state", workspace_id: newId });
    assert.equal(created.pane_ids.length, 3);
    assert(!created.provision_pending);
    const retried = rpc({ action: "workspace.provision", workspace_id: newId,
      options: { agent: "shell", cols: 120, rows: 40, launch_project_commands: false } });
    assert.deepEqual(retried.outcomes.map((outcome) => outcome.state), ["existing", "existing", "existing"]);
    const active = await page.locator("#pane-id").textContent();
    await page.getByRole("button", { name: "Terminal actions" }).click();
    await page.getByLabel("Terminal input").fill("unfinished draft");
    rpc({ action: "terminal.close", pane_id: active });
    await page.waitForFunction((old) => document.getElementById("pane-id").textContent !== old, active);
    assert.equal(await page.getByLabel("Terminal input").inputValue(), "");
    await page.keyboard.press("Escape");
    await exerciseWorkspaceFeatures(page, baseUrl.origin, token, newId, shell);
    await exerciseGoalPlan(page, browser, launchUrl, newId, shell, pageErrors);
    await exerciseNamedSessions(page, browser, launchUrl, shell, pageErrors);
    assert.deepEqual(pageErrors, []);
    console.log("Browser smoke passed: responsive terminal, workspace setup, shared settings, widget, import, standalone tasks, Agent Board plans, and named sessions.");
  } finally {
    try {
      await browser?.close();
    } finally {
      daemon.kill("SIGTERM");
      const deadline = setTimeout(() => daemon.kill("SIGKILL"), 5000);
      try {
        await ended;
      } finally {
        clearTimeout(deadline);
        rmSync(directory, { recursive: true, force: true });
      }
    }
  }
}

async function exerciseNamedSessions(page, browser, launchUrl, shell, pageErrors) {
  const project = join(directory, "named-sessions");
  mkdirSync(project);
  const workspace = cli(["workspace", "create", "Named sessions", "--dir", project]);
  const location = new URL(launchUrl);
  location.searchParams.set("workspace", workspace);
  const token = location.hash.slice(1);
  const sessionId = randomUUID();
  const rolePreset = (id, name, role) => ({ id, name, role, argv: [shell, "-c", "exec cat"] });
  const runner = rolePreset("unit", "Unit tests", "runner");
  const saved = [rolePreset("review", "Review partner", "agent"), rolePreset("api", "API watcher", "service"), runner];

  async function saveSetup(expected, assignments, launch) {
    const response = await fetch(location.origin + "/api/v2/actions/setup.save_and_launch", {
      method: "POST",
      headers: { Authorization: "Bearer " + token, "Content-Type": "application/json" },
      body: JSON.stringify({
        request_id: randomUUID(), session_id: sessionId,
        request: { action: "setup.save_and_launch", workspace_id: workspace, expected: { assignments: expected },
          assignments, launch, cols: 80, rows: 24 },
      }),
    });
    const result = await response.json();
    assert(response.ok, JSON.stringify(result));
    assert.equal(result.result.value.committed, true, JSON.stringify(result));
    assert(result.result.value.outcomes.every(({ pane }) => pane), JSON.stringify(result));
  }

  await saveSetup(null, saved, [runner.id]);
  const tab = (view, name) =>
    view.getByRole("navigation", { name: "Terminals" }).getByRole("button", { name, exact: true });
  await page.goto(location.href);
  await tab(page, runner.name).waitFor({ timeout: 5000 });
  const identities = new Map([[runner.name, await tab(page, runner.name).getAttribute("data-id")]]);
  for (const assignment of saved.slice(0, 2)) {
    await page.getByRole("button", { name: "Launch and workspace actions" }).click();
    await page.getByRole("button", { name: "Launch or stop sessions", exact: true }).click();
    const launch = page.waitForResponse((response) =>
      new URL(response.url()).pathname === "/api/v2/actions/setup.launch_assignment");
    const picker = page.getByRole("dialog", { name: "Workspace sessions", exact: true });
    await picker.getByRole("button", { name: `Launch ${assignment.name} · ${assignment.role}`, exact: true }).press("Enter");
    const response = await launch;
    const result = await response.json();
    assert(response.ok(), JSON.stringify(result));
    const { id, session_name: name } = result.result.value.PaneSpawned;
    assert.equal(name, assignment.name);
    await tab(page, name).waitFor();
    identities.set(name, id);
    assert.equal(await tab(page, name).getAttribute("data-id"), id);
  }
  await page.getByTestId("action-activity").getByText(/Started saved terminal/).first().waitFor({ state: "attached" });

  const review = tab(page, saved[0].name);
  const reviewId = identities.get(saved[0].name);
  await tab(page, runner.name).press("Enter");
  const bell = await fetch(location.origin + "/api/v2/actions/terminal.send_bytes", {
    method: "POST",
    headers: { Authorization: "Bearer " + token, "Content-Type": "application/json" },
    body: JSON.stringify({
      request_id: randomUUID(), session_id: sessionId,
      request: { action: "terminal.send_bytes", pane_id: reviewId, data: [7, 10] },
    }),
  });
  assert(bell.ok, await bell.text());
  await page.waitForFunction((id) => {
    return document.querySelector('[data-id="' + id + '"]')?.getAttribute("aria-description") === "Unread notification";
  }, reviewId);
  await review.press("Enter");
  assert.notEqual(await review.getAttribute("aria-description"), "Unread notification");

  // Renaming a preset leaves the running terminal's launch name intact.
  await saveSetup(saved, [{ ...saved[0], name: "Review again" }, ...saved.slice(1)], []);
  const fresh = await browser.newPage({ viewport: { width: 390, height: 780 } });
  fresh.on("pageerror", (error) => pageErrors.push(error.message));
  try {
    await fresh.goto(location.href);
    for (const [name, id] of identities) {
      await tab(fresh, name).waitFor();
      assert.equal(await tab(fresh, name).getAttribute("data-id"), id);
    }
  } finally {
    await fresh.close();
  }
}

// The browser-worker's drawer, where its Claim next and claim blockers are.
const workerDrawer = (region) => region.getByRole("region", { name: "browser-worker", exact: true });
const openWorker = (region) => region.locator('[data-agent-card][data-focus-group="browser-worker"]')
  .getByRole("button", { name: "Details · browser-worker", exact: true }).click();

async function exerciseWorkspaceFeatures(page, origin, token, workspace, shell) {
  const sessionId = randomUUID();
  async function read(action, fields) {
    const response = await fetch(origin + "/api/v2/actions/" + action, {
      method: "POST",
      headers: { Authorization: "Bearer " + token, "Content-Type": "application/json" },
      body: JSON.stringify({ request_id: null, session_id: sessionId, request: { action, ...fields } }),
    });
    const body = await response.json();
    assert(response.ok, JSON.stringify(body));
    return body.result.value;
  }

  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByLabel("Workspace name").fill("Saved from browser");
  await settings.getByRole("button", { name: "Save shared settings" }).click();
  await settings.getByText("Shared settings saved.").waitFor({ timeout: 10000 });
  const before = (await read("settings.get", { workspace_id: workspace })).Workbench;
  assert.equal(before.document.name, "Saved from browser");

  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  const heading = settings.getByRole("heading", { name: "Launch presets", exact: true });
  assert(await heading.evaluate((node) => {
    const icon = getComputedStyle(node, "::before");
    return icon.content === '""' && parseFloat(icon.width) > 0 &&
      icon.maskImage.includes("/workbench-icons/launch.svg");
  }), "Launch presets should render the shared launch icon beside its heading");
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await settings.getByRole("button", { name: "Add command", exact: true }).click();
    await settings.getByRole("textbox", { name: "Assignment name", exact: true }).fill("Unit tests");
    await settings.getByRole("textbox", { name: "Executable", exact: true }).fill("cargo");
    await settings.getByRole("button", { name: "Add argument", exact: true }).click();
    await settings.getByRole("textbox", { name: "Argument 1", exact: true }).fill("test");
    await settings.screenshot({ path: join(capture, "browser-launch-presets.png") });
  }
  const preferencesImage = screenshotPath("browser-preferences.png");
  if (preferencesImage) {
    await settings.getByRole("button", { name: "Close", exact: true }).click();
    await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
    await settings.getByRole("button", { name: "Preferences", exact: true }).click();
    await settings.getByRole("heading", { name: "Preferences", exact: true }).waitFor();
    await captureScreenshot(page, settings, { path: preferencesImage });
    if (process.env.DAEDALUS_DOCS_CAPTURE_DIR) {
      const lightPreferencesImage = screenshotPath("browser-preferences-light.png");
      await captureScreenshot(page, settings, { path: lightPreferencesImage }, "light");
    }
  }
  await settings.getByRole("button", { name: "Close", exact: true }).click();
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget" }).click();
  const widget = page.getByRole("dialog", { name: "New widget" });
  await widget.getByLabel("Widget name").fill("Browser widget");
  assert(await widget.getByLabel("Pin to workspace").isChecked());
  if (capture) await widget.screenshot({ path: join(capture, "browser-widget-editor.png") });
  await widget.getByRole("button", { name: "Elements", exact: true }).click();
  await widget.getByRole("button", { name: "Add label", exact: true }).click();
  await widget.getByLabel("Label text").fill("Browser marker");
  await widget.getByRole("button", { name: "Save widget" }).click();
  await settings.getByRole("heading", { name: "Browser widget" }).waitFor({ timeout: 10000 });
  const saved = (await read("settings.get", { workspace_id: workspace })).Workbench;
  assert.equal(saved.revision, before.revision + 1);
  assert.equal(saved.document.widgets[0].pinned, true);
  assert.equal(saved.document.widgets[0].definition.display.elements[0].text, "Browser marker");
  const widgetsImage = screenshotPath("browser-custom-widgets.png");
  if (widgetsImage) {
    await settings.getByRole("button", { name: "Duplicate", exact: true }).click();
    await settings.getByRole("heading", { name: "Browser widget copy", exact: true }).waitFor();
    await settings.getByRole("button", { name: "Browser widget", exact: true }).click();
    await captureScreenshot(page, settings, { path: widgetsImage });
    await settings.getByRole("button", { name: "Browser widget copy", exact: true }).click();
    await settings.getByRole("button", { name: "Remove widget", exact: true }).click();
    await settings.getByText("Widget removed.", { exact: true }).waitFor();
  }
  await settings.getByRole("button", { name: "Close", exact: true }).click();
  await page.getByRole("region", { name: "Pinned widgets" }).getByText("Browser marker").waitFor();

  await page.getByRole("button", { name: "Sharing", exact: true }).click();
  const sharing = page.getByRole("dialog", { name: "Workspace settings" });
  await sharing.locator("#sharing-file").setInputFiles({
    name: "import.toml", mimeType: "application/toml", buffer: Buffer.from('version = 1\nname = "Browser import"\n'),
  });
  await sharing.getByRole("button", { name: "Preview import" }).click();
  await sharing.getByRole("button", { name: "Apply reviewed import" }).click({ timeout: 10000 });
  await sharing.getByText("Workspace settings imported.").waitFor({ timeout: 10000 });
  const imported = (await read("settings.get", { workspace_id: workspace })).Workbench;
  assert.equal(imported.document.name, "Browser import");
  await sharing.getByRole("button", { name: "Close", exact: true }).click();

  const lead = cli(["pane", "spawn", workspace, "--shell", shell]);
  const worker = cli(["pane", "spawn", workspace, "--shell", shell]);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const control = (name, parent = board) => parent.getByRole("button", { name, exact: true });
  const readBoard = async () => (await read("agent.board", { workspace_id: workspace })).AgentBus;
  const registration = board.getByRole("region", { name: "Add an open terminal", exact: true });
  for (const [name, pane] of [["browser-lead", lead], ["browser-worker", worker]]) {
    await control("Add an open terminal").click();
    await registration.getByLabel("Agent terminal").selectOption(pane);
    await registration.getByLabel("Name", { exact: true }).fill(name);
    await control("Add to board", registration).click();
    await board.locator(`[data-agent-card][data-focus-group="${name}"]`).waitFor();
  }
  // The agent drawer's More actions makes an agent the orchestrator.
  await control("Details · browser-lead").click();
  await board.locator("#board-agent-more").click();
  await board.getByRole("menuitem", { name: "Make orchestrator", exact: true }).click();
  await board.getByText("Orchestrator selected.").waitFor();
  await page.keyboard.press("Escape");

  const completion = "Smoke passes";
  const artifact = "reports/browser.txt";
  const compose = board.getByRole("region", { name: "Propose task" });
  const details = board.getByRole("region", { name: "Task details" });
  const taskReview = (goal) => board.getByRole("region", { name: "Needs you", exact: true })
    .getByRole("article").filter({ has: page.getByRole("heading", { name: goal, exact: true }) })
    .getByRole("button", { name: "Review task", exact: true });
  for (const goal of ["Check browser parity", "Check terminal output"]) {
    await control("Propose task").click();
    await compose.getByLabel("Recipient").selectOption("browser-worker");
    await compose.getByLabel("Goal", { exact: true }).fill(goal);
    await compose.getByLabel("Done when").fill(completion);
    await compose.getByLabel(/Artifact references/).fill(artifact);
    await control("Propose task", compose).click();
    await taskReview(goal).waitFor();
  }
  const proposed = await readBoard();
  assert.equal(proposed.mode, "require_approval");
  assert.equal(proposed.proposals.length, 2);
  assert.equal(proposed.tasks.length, 0);
  const participantTasks = control("Show tasks for browser-worker");
  await participantTasks.click();
  await board.getByText("Showing tasks for browser-worker", { exact: true }).waitFor();
  const review = taskReview("Check terminal output");
  // A board refresh can replace a row between resolving its button and evaluating it.
  // Match the exact task and keyboard focus in the same DOM query.
  const focusedReview = review.and(page.locator(":focus"));
  await review.click();
  await details.getByText("Check terminal output", { exact: true }).waitFor();
  await details.getByText(completion, { exact: true }).waitFor();
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await control("Close", details).click();
  await details.waitFor({ state: "hidden" });
  await focusedReview.waitFor();
  await review.press("Enter");
  await details.waitFor();
  await page.keyboard.press("Escape");
  await details.waitFor({ state: "hidden" });
  await focusedReview.waitFor();

  await page.setViewportSize({ width: 1440, height: 900 });
  for (const goal of ["Check terminal output", "Check browser parity"]) {
    await taskReview(goal).click();
    await details.getByText(completion, { exact: true }).waitFor();
    await details.getByText(artifact, { exact: true }).waitFor();
    await control("Approve task", details).click();
    await control("Approve task", details).waitFor({ state: "hidden" });
  }
  // Claim next is in the agent's drawer, which its card's Details opens.
  await openWorker(board);
  await control("Claim next", workerDrawer(board)).click();
  await board.getByText("Claimed Check terminal output.").waitFor();
  const claimed = (await readBoard()).tasks.find((task) => task.claimed);
  assert.equal(claimed.goal, "Check terminal output");
  await control("Report result", details).click();
  const report = board.getByRole("region", { name: "Report result" });
  await report.getByLabel("Result", { exact: true }).fill("Terminal output verified");
  await control("Save task outcome", report).click();
  await report.waitFor({ state: "hidden" });
  assert(!(await readBoard()).tasks.some((task) => task.id === claimed.id));
  await control("Results").click();
  // The result is a card in the conversation; its Details opens the result drawer.
  await control("Details", board.getByRole("log")
    .getByRole("article", { name: `Completed · browser-worker · ${claimed.goal}`, exact: true })).click();
  const resultDetails = board.getByRole("region", { name: "Result details" });
  await resultDetails.getByText("Terminal output verified", { exact: true }).waitFor();
  await control("Follow-up task", resultDetails).click();
  await compose.waitFor();
  assert.equal(await compose.getByLabel("Goal", { exact: true }).inputValue(), claimed.goal);
  assert.equal(await compose.getByLabel("Done when").inputValue(), completion);
  assert.equal(await compose.getByLabel(/Artifact references/).inputValue(), artifact);
  await compose.getByText("Terminal output verified", { exact: true }).waitFor();
  const terminal = await page.locator("#pane-id").textContent();
  await page.getByRole("navigation", { name: "Workspace views" }).getByRole("button", { name: "Terminals", exact: true }).click();
  await board.waitFor({ state: "hidden" });
  assert.equal(await page.locator("#pane-id").textContent(), terminal);
  await page.waitForFunction(() => document.activeElement?.id === "terminal-capture");
}

async function fillGoalDraft(board, title, reviewerPane) {
  await board.getByRole("button", { name: "New goal", exact: true }).click();
  const goal = board.getByRole("region", { name: "New goal", exact: true });
  await goal.getByLabel("Goal", { exact: true }).fill(title);
  await goal.getByLabel("Lead", { exact: true }).selectOption("browser-lead");
  await goal.getByRole("checkbox", { name: "browser-worker" }).check();
  if (reviewerPane) {
    await goal.getByRole("button", { name: "Add an open terminal", exact: true }).click();
    const register = board.getByRole("region", { name: "Add an open terminal", exact: true });
    await register.getByLabel("Agent terminal").selectOption(reviewerPane);
    await register.getByLabel("Name", { exact: true }).fill("browser-reviewer");
    await register.getByRole("button", { name: "Add to board", exact: true }).click();
    await goal.waitFor();
    assert.equal(await goal.getByLabel("Goal", { exact: true }).inputValue(), title);
    assert.equal(await goal.getByLabel("Lead", { exact: true }).inputValue(), "browser-lead");
    assert(await goal.getByRole("checkbox", { name: "browser-worker" }).isChecked());
    assert(!(await goal.getByRole("checkbox", { name: "browser-reviewer" }).isChecked()));
  }
  await goal.getByRole("checkbox", { name: "browser-reviewer" }).check();
  return goal;
}

// The created goal opens in the goal drawer with its lead's terminal and brief; Close returns to the board.
async function waitForGoalHandoff(board, goal) {
  await goal.waitFor({ state: "hidden" });
  const drawer = board.getByRole("dialog", { name: "Details", exact: true });
  await drawer.getByText("Waiting for plan", { exact: true }).waitFor();
  await drawer.getByRole("button", { name: "Open lead terminal", exact: true }).waitFor();
  await drawer.getByRole("button", { name: "Copy lead brief", exact: true }).waitFor();
  await board.locator("#board-plan-overview").click();
  await drawer.waitFor({ state: "hidden" });
}

async function exerciseGoalPlan(page, browser, launchUrl, workspace, shell, pageErrors) {
  const plan = (args, data) => JSON.parse(cli(["agent", "plan", ...args, "--workspace", workspace],
    data === undefined ? undefined : JSON.stringify(data)));
  const pane = cli(["pane", "spawn", workspace, "--role", "agent", "--shell", shell]);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const goal = await fillGoalDraft(board, "Build and review the workspace patch", pane);
  const planApply = "**/api/v2/actions/agent.plan.apply";
  const planRead = "**/api/v2/actions/agent.plan.get";
  const submitted = [];
  const refreshAllowed = Promise.withResolvers();
  await page.route(planRead, async (route) => {
    if (submitted.length) await refreshAllowed.promise;
    await route.continue();
  });
  await page.route(planApply, async (route) => {
    submitted.push(route.request().postDataJSON().request.command);
    const response = await route.fetch({ maxRetries: 0 });
    assert(response.ok());
    await route.abort("failed");
  });
  try {
    await goal.getByRole("button", { name: "Create goal" }).click();
    await goal.getByText(/daemon did not confirm the action/i).waitFor();
    await clickRefresh(board);
    refreshAllowed.resolve();
    await waitForGoalHandoff(board, goal);
  } finally {
    refreshAllowed.resolve();
    await page.unroute(planRead);
    await page.unroute(planApply);
  }
  const pending = plan(["status"]).board.active;
  assert.deepEqual(submitted.map(({ kind, plan_id }) => [kind, plan_id]), [["create", pending.id]]);
  assert.equal(pending.lead, "browser-lead");
  assert.deepEqual([...pending.team].sort(), ["browser-reviewer", "browser-worker"]);
  const tasks = [
    { id: "build", assignee: "browser-worker", goal: "Build patch", done_when: "Patch and checks are available",
      dependencies: [], access: "write", expected_outputs: ["Commit and test summary"] },
    { id: "review", assignee: "browser-reviewer", goal: "Review patch", done_when: "Record the review verdict",
      dependencies: ["build"], access: "read", expected_outputs: ["Verdict"] },
  ];
  const proposed = plan(["propose", pending.id, String(pending.revision), "browser-lead"], tasks);
  assert.equal(proposed.board.active.status, "awaiting_approval");
  assert.equal(plan(["claim", pending.id, "browser-worker"]).claim, null);
  const attention = (panel) => panel.getByRole("region", { name: "Needs you", exact: true });
  // Review opens the goal drawer on the plan; a task's goal opens its details, the decision kept below.
  await attention(board).getByRole("button", { name: "Review", exact: true }).click();
  const goalDrawer = board.getByRole("dialog", { name: "Details", exact: true });
  assert(await board.locator("#board-plan-overview").evaluate((button) => button === document.activeElement));
  await goalDrawer.locator(".board-goal-table").getByRole("button", { name: "Build patch", exact: true }).click();
  await goalDrawer.getByText("Commit and test summary", { exact: true }).waitFor();
  await goalDrawer.getByRole("button", { name: "Approve revision 1" }).click();
  await board.getByText("Revision 1 approved.").waitFor();
  await board.locator("#board-plan-overview").click();
  await attention(board).locator('[data-attention-kind="revision"]').waitFor({ state: "detached" });
  assert.equal(plan(["status"]).board.active.approval.origin, "http");
  assert.equal(plan(["claim", pending.id, "browser-reviewer"]).claim, null);

  const build = plan(["claim", pending.id, "browser-worker"]).claim;
  assert.equal(build.task.id, "build");
  await openWorker(board);
  await workerDrawer(board).getByText("browser-worker has a managed task to finish or recover.", { exact: true }).waitFor();
  assert.equal(await workerDrawer(board).getByRole("button", { name: "Claim next", exact: true }).count(), 0);
  // The goal drawer shows each task's state.
  await board.locator("#board-goal-line").click();
  await goalDrawer.locator(".board-goal-table").getByText("In progress", { exact: true }).waitFor();
  await board.locator("#board-plan-overview").click();
  const reconnected = await browser.newPage({ viewport: { width: 390, height: 780 } });
  reconnected.on("pageerror", (error) => pageErrors.push(error.message));
  try {
    const location = new URL(launchUrl);
    location.searchParams.set("workspace", workspace);
    await reconnected.goto(location.href);
    await reconnected.getByRole("button", { name: "Agent Board", exact: true }).click();
    const second = reconnected.getByRole("region", { name: "Agent Board", exact: true });
    const secondDrawer = second.getByRole("dialog", { name: "Details", exact: true });
    const secondTable = secondDrawer.locator(".board-goal-table");
    await second.locator("#board-goal-line").click();
    await secondTable.getByText("In progress", { exact: true }).waitFor();

    const commit = "0939e8f09de61bde87684380798b952f180a158e";
    const evidence = { summary: "Build checks passed", artifacts: [
      { kind: "git_commit", value: commit }, { kind: "test_summary", value: "All 12 tests passed" },
    ] };
    plan(["report", pending.id, "build", build.attempt_id, "browser-worker", "completed"], evidence);
    await secondTable.getByRole("button", { name: "Review patch", exact: true }).click();
    await secondDrawer.getByText(commit, { exact: true }).waitFor();
    await second.locator("#board-plan-overview").click();
    await openWorker(second);
    await workerDrawer(second).getByRole("button", { name: "Claim next", exact: true }).waitFor();
    const review = plan(["claim", pending.id, "browser-reviewer"]).claim;
    assert.deepEqual(review.prerequisites, [{ task_id: "build", result: evidence }]);
    plan(["report", pending.id, "review", review.attempt_id, "browser-reviewer", "completed"],
      { summary: "Approved the exact commit", artifacts: [] });
    // The finished goal is in the goal drawer's history; its plan opens in the drawer.
    await second.locator("#board-goal-line").filter({ hasNotText: "Build and review" }).waitFor();
    await second.locator("#board-goal-line").click();
    await secondDrawer.getByRole("button", {
      name: "View plan details · Build and review the workspace patch", exact: true,
    }).click();
    await secondDrawer.locator("#board-drawer-title").getByText("Build and review the workspace patch", { exact: true })
      .waitFor();
    await secondTable.getByRole("button", { name: "Review patch", exact: true }).click();
    await secondDrawer.getByText("Approved the exact commit", { exact: true }).waitFor();
    await second.locator("#board-plan-overview").click();

    const nextGoal = await fillGoalDraft(second, "Recover an interrupted patch");
    await nextGoal.getByRole("button", { name: "Create goal" }).click();
    await waitForGoalHandoff(second, nextGoal);
    const interrupted = plan(["status"]).board.active;
    plan(["propose", interrupted.id, "0", "browser-lead"], tasks);
    await attention(second).getByRole("button", { name: "Review", exact: true }).click();
    await second.getByRole("button", { name: "Approve revision 1" }).click();
    await second.getByText("Revision 1 approved.").waitFor();
    await second.locator("#board-plan-overview").click();
    const old = plan(["claim", interrupted.id, "browser-worker"]).claim;
    rpc({ action: "terminal.close", pane_id: old.pane });
    const recoveryDecision = attention(second).getByRole("button", { name: "Review recovery", exact: true });
    await recoveryDecision.waitFor();
    const write = plan(["status"]).board.active.tasks.find(({ spec }) => spec.id === "build");
    assert.equal(write.status, "interrupted");
    assert.equal(write.attempts.at(-1).id, old.attempt_id);
    assert.equal(plan(["claim", interrupted.id, "browser-reviewer"]).claim, null);
    // Review recovery opens the goal drawer on the interrupted task.
    await recoveryDecision.click();
    await second.locator("#board-drawer-title").getByText("Build patch", { exact: true }).waitFor();
    await second.getByRole("button", { name: "Reassign", exact: true }).click();
    const recovery = second.getByRole("region", { name: "Reassign task", exact: true });
    await recovery.getByLabel("New assignee").selectOption("browser-lead");
    assert.equal(await recovery.getByRole("checkbox").count(), 0);
    await recovery.getByRole("button", { name: "Reassign", exact: true }).click();
    await second.getByText("Task reassigned.").waitFor();
    const replacement = plan(["claim", interrupted.id, "browser-lead"]).claim;
    assert.notEqual(replacement.attempt_id, old.attempt_id);
    plan(["report", interrupted.id, "build", replacement.attempt_id, "browser-lead", "completed"], evidence);
    assert.equal(plan(["claim", interrupted.id, "browser-reviewer"]).claim.task.id, "review");
  } finally {
    await reconnected.close();
  }
}

main().catch((error) => { console.error(error); process.exitCode = 1; });
