const assert = require("node:assert/strict");
const { execFileSync, spawn } = require("node:child_process");
const { mkdtempSync, mkdirSync, rmSync } = require("node:fs");
const { tmpdir } = require("node:os");
const { join } = require("node:path");
const { randomUUID } = require("node:crypto");
const { chromium } = require(process.env.DAEDALUS_PLAYWRIGHT_MODULE || "playwright");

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
const ended = new Promise((resolve) => daemon.once("exit", resolve));

const url = new Promise((resolve, reject) => {
  let text = "";
  const timeout = setTimeout(() => reject(new Error("Daemon did not print a workbench URL")), 10000);
  daemon.once("error", reject);
  daemon.once("exit", (code) => reject(new Error("Daemon exited before binding, code " + code)));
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
    await page.getByText("No open workspaces.").waitFor();
    const workspace = cli(["workspace", "create", "Browser parity", "--dir", project]);
    const shell = "/bin/sh";
    const first = cli(["pane", "spawn", workspace, "--shell", shell]);
    const other = cli(["pane", "spawn", workspace, "--shell", shell]);
    await page.getByRole("heading", { name: "Browser parity" }).waitFor();
    await page.getByRole("button", { name: "Agent 2" }).waitFor();
    assert(!new URL(page.url()).hash);
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));

    await page.keyboard.press("Control+k");
    await page.getByRole("dialog", { name: "Command palette" }).waitFor();
    await page.getByLabel("Search commands").fill("change theme");
    await page.keyboard.press("Enter");
    await page.getByRole("dialog", { name: "Command palette" }).waitFor({ state: "hidden" });

    const command = "printf '%s\\n' 'daedalus-browser-'42";
    const input = page.getByRole("textbox", { name: "Interactive terminal" });
    await input.focus();
    await page.keyboard.type(command);
    await page.keyboard.press("Enter");
    try {
      await page.waitForFunction(() => document.getElementById("screen").textContent.includes("daedalus-browser-42"), null, { timeout: 10000 });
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
    await page.getByLabel("Find terminal text").fill("daedalus-browser-42");
    await page.getByRole("button", { name: "Search terminal" }).click();
    await page.getByText(/match(?:es)? · rows?/).waitFor();
    assert.equal(rpc({ action: "terminal.search", pane_id: pane, query: "daedalus-browser-42", case_sensitive: false }).matches.length, 1);

    for (const width of [320, 360, 420, 421, 780, 781, 1024, 1440, 1920]) {
      await page.setViewportSize({ width, height: 900 });
      assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), `viewport ${width}px overflows`);
    }
    await page.setViewportSize({ width: 1440, height: 900 });
    const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
    if (capture) {
      await page.screenshot({ path: join(capture, "daedalus-workbench-wide.png"), fullPage: true });
      await page.setViewportSize({ width: 320, height: 720 });
      await page.screenshot({ path: join(capture, "daedalus-workbench-narrow.png"), fullPage: true });
    }
    await page.getByRole("button", { name: "Agent 2" }).click();
    assert.equal(await page.locator("#pane-id").textContent(), remaining);
    await page.getByRole("button", { name: "Terminal actions" }).click();
    const closed = rpc({ action: "terminal.close", pane_id: remaining });
    assert.equal(closed.pane_id, remaining);
    await page.getByRole("button", { name: "Agent 2" }).waitFor({ state: "hidden" });
    await page.getByRole("button", { name: "Replace agent", exact: true }).click();
    await page.getByText("The terminal selection changed. Reopen terminal actions.").waitFor();
    assert.deepEqual(rpc({ action: "workspace.state", workspace_id: workspace }).pane_ids, [pane]);
    const recent = page.getByTestId("action-activity");
    if ((await recent.getAttribute("open")) === null) await recent.locator("summary").click();
    await page.getByText("Closed terminal · CLI (declared)").waitFor();
    await page.getByRole("button", { name: "Terminal actions" }).click();
    await page.getByRole("button", { name: "Close terminal" }).click();
    const dialog = page.getByRole("dialog", { name: "Close terminal?" });
    const closeReply = page.waitForResponse((response) =>
      new URL(response.url()).pathname === "/api/v2/actions/terminal.close" &&
      response.request().method() === "POST");
    await dialog.getByRole("button", { name: "Close terminal" }).click();
    const closedInBrowser = await closeReply;
    assert(closedInBrowser.ok(), await closedInBrowser.text());
    await page.getByText("This workspace has no open terminals.").waitFor();
    assert.deepEqual(rpc({ action: "workspace.state", workspace_id: workspace }).pane_ids, []);
    const events = JSON.parse(cli(["rpc", "events", "--after", "0"]));
    assert.deepEqual(events.events
      .filter((event) => event.action === "terminal.close" && event.workspace_id === workspace)
      .map((event) => event.origin), ["cli_declared", "http"]);

    await page.getByRole("button", { name: "New workspace" }).click();
    const create = page.getByRole("dialog", { name: "New workspace" });
    await create.getByLabel("Name", { exact: true }).fill("Created in browser");
    await create.getByLabel("Directory on daemon host").fill(nextProject);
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
    await exerciseWave2(page, baseUrl.origin, token, newId, shell);
    assert.deepEqual(pageErrors, []);
    console.log("Browser smoke passed: responsive terminal, workspace setup, shared settings, widget, import, and approval-gated Agent Board.");
  } finally {
    if (browser) await browser.close();
    daemon.kill("SIGTERM");
    await ended;
    rmSync(directory, { recursive: true, force: true });
  }
}

async function exerciseWave2(page, origin, token, workspace, shell) {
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

  await page.getByRole("button", { name: "Settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Settings" });
  await settings.getByLabel("Workspace name").fill("Saved from browser");
  await settings.getByRole("button", { name: "Save shared settings" }).click();
  await settings.getByText("Shared settings saved.").waitFor({ timeout: 10000 });
  const before = (await read("settings.get", { workspace_id: workspace })).Workbench;
  assert.equal(before.document.name, "Saved from browser");

  await settings.getByRole("button", { name: "Widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget" }).click();
  const widget = page.getByRole("dialog", { name: "New widget" });
  await widget.getByLabel("Widget name").fill("Browser widget");
  await widget.getByLabel("Pin to workspace").check();
  await widget.getByRole("button", { name: "Add element" }).click();
  await widget.getByLabel("Label text").fill("Browser marker");
  await widget.getByRole("button", { name: "Save widget" }).click();
  await settings.getByRole("heading", { name: "Browser widget" }).waitFor({ timeout: 10000 });
  const saved = (await read("settings.get", { workspace_id: workspace })).Workbench;
  assert.equal(saved.revision, before.revision + 1);
  assert.equal(saved.document.widgets[0].definition.display.elements[0].text, "Browser marker");
  await settings.getByRole("button", { name: "Close", exact: true }).click();
  await page.getByRole("region", { name: "Pinned widgets" }).getByText("Browser marker").waitFor();

  await page.getByRole("button", { name: "Sharing", exact: true }).click();
  const sharing = page.getByRole("dialog", { name: "Sharing" });
  await sharing.getByLabel("Workspace TOML file").setInputFiles({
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
  const board = page.getByRole("dialog", { name: "Agent Board" });
  await board.getByRole("button", { name: "Agents", exact: true }).click();
  await board.getByLabel("Agent terminal").selectOption(lead);
  await board.getByLabel("Participant name").fill("browser-lead");
  await board.getByRole("button", { name: "Register participant" }).click({ timeout: 10000 });
  await board.getByRole("heading", { name: "browser-lead" }).waitFor({ timeout: 10000 });
  await board.getByLabel("Participant name").fill("browser-worker");
  await board.getByLabel("Agent terminal").selectOption(worker);
  await board.getByRole("button", { name: "Register participant" }).click();
  await board.getByRole("heading", { name: "browser-worker" }).waitFor({ timeout: 10000 });
  await board.getByRole("button", { name: "Make browser-lead orchestrator" }).click();
  await board.getByText("Orchestrator selected.").waitFor();
  await board.getByRole("button", { name: "Tasks", exact: true }).click();
  await board.getByRole("button", { name: "Dispatch work" }).click();
  const dispatch = page.getByRole("dialog", { name: "Dispatch work" });
  await dispatch.getByLabel("Recipient").selectOption("browser-worker");
  await dispatch.getByLabel("Goal").fill("Check browser parity");
  await dispatch.getByLabel("Done when").fill("Smoke passes");
  await dispatch.getByRole("button", { name: "Dispatch task" }).click();
  await board.getByRole("heading", { name: "Check browser parity" }).waitFor();
  const proposed = (await read("agent.board", { workspace_id: workspace })).AgentBus;
  assert.equal(proposed.mode, "require_approval");
  assert.equal(proposed.proposals.length, 1);
  assert.equal(proposed.tasks.length, 0);
  await board.getByRole("button", { name: "Approve task · Check browser parity" }).click();
  await board.getByRole("button", { name: "Claim next task · browser-worker" }).click();
  await board.getByText("Claimed Check browser parity.").waitFor();
  const claimed = (await read("agent.board", { workspace_id: workspace })).AgentBus;
  assert.equal(claimed.tasks[0].claimed, true);
}

main().catch((error) => { console.error(error); process.exitCode = 1; });
