const assert = require("node:assert/strict");
const { execFileSync, spawn } = require("node:child_process");
const { mkdtempSync, mkdirSync, readFileSync, rmSync } = require("node:fs");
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
    const iconPath = await page.locator('link[rel="icon"]').getAttribute("href");
    assert.equal(iconPath, "/daedalus.png");
    const iconResponse = await page.request.get(new URL(iconPath, launchUrl).href);
    assert.equal(iconResponse.status(), 200);
    assert.equal(iconResponse.headers()["content-type"], "image/png");
    assert.deepEqual(await iconResponse.body(), readFileSync(join(__dirname, "../../packaging/daedalus.png")));
    const brandIcon = page.locator("img.brand-mark");
    assert.equal(await brandIcon.getAttribute("src"), iconPath);
    assert.equal(await brandIcon.evaluate(async (icon) => {
      await icon.decode();
      return icon.naturalWidth;
    }), 256);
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
    await exerciseGoalPlan(page, browser, launchUrl, newId, shell, pageErrors);
    assert.deepEqual(pageErrors, []);
    console.log("Browser smoke passed: responsive terminal, workspace setup, shared settings, widget, import, standalone tasks, and Agent Board plans.");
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
  cli(["agent", "finish", "browser-worker", claimed.tasks[0].id, "completed", "Smoke passed", "--workspace", workspace]);
}

async function submitGoal(page, board, title) {
  await board.getByRole("button", { name: "Agents", exact: true }).click();
  await board.getByRole("button", { name: "New goal" }).click();
  const goal = page.getByRole("dialog", { name: "New goal" });
  await goal.getByLabel("Goal", { exact: true }).fill(title);
  await goal.getByLabel("Lead", { exact: true }).selectOption("browser-lead");
  await goal.getByRole("checkbox", { name: "browser-worker" }).check();
  await goal.getByRole("checkbox", { name: "browser-reviewer" }).check();
  await goal.getByRole("button", { name: "Create goal" }).click();
  await board.getByText("Waiting for plan", { exact: true }).waitFor();
}

async function exerciseGoalPlan(page, browser, launchUrl, workspace, shell, pageErrors) {
  const plan = (args, data) => JSON.parse(cli(["agent", "plan", ...args, "--workspace", workspace],
    data === undefined ? undefined : JSON.stringify(data)));
  const pane = cli(["pane", "spawn", workspace, "--shell", shell]);
  const board = page.getByRole("dialog", { name: "Agent Board" });
  await board.getByRole("button", { name: "Agents", exact: true }).click();
  await board.getByLabel("Agent terminal").selectOption(pane);
  await board.getByLabel("Participant name").fill("browser-reviewer");
  await board.getByRole("button", { name: "Register participant" }).click();
  await board.getByText("Participant registered.", { exact: true }).waitFor();
  await submitGoal(page, board, "Build and review the workspace patch");
  const pending = plan(["status"]).board.active;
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
  await board.getByRole("button", { name: "Review revision 1" }).click();
  await board.getByText("Commit and test summary", { exact: true }).waitFor();
  await board.getByRole("button", { name: "Approve revision 1" }).click();
  await board.getByText("Revision 1 approved.").waitFor();
  assert.equal(plan(["status"]).board.active.approval.origin, "http");
  assert.equal(plan(["claim", pending.id, "browser-reviewer"]).claim, null);

  const build = plan(["claim", pending.id, "browser-worker"]).claim;
  assert.equal(build.task.id, "build");
  await board.getByRole("heading", { name: "In progress (1)", exact: true }).waitFor();
  const reconnected = await browser.newPage({ viewport: { width: 390, height: 780 } });
  reconnected.on("pageerror", (error) => pageErrors.push(error.message));
  try {
    const location = new URL(launchUrl);
    location.searchParams.set("workspace", workspace);
    await reconnected.goto(location.href);
    await reconnected.getByRole("button", { name: "Agent Board", exact: true }).click();
    const second = reconnected.getByRole("dialog", { name: "Agent Board" });
    await second.getByRole("button", { name: "View plan details" }).click();
    await second.getByRole("heading", { name: "In progress (1)", exact: true }).waitFor();

    const commit = "0939e8f09de61bde87684380798b952f180a158e";
    const evidence = { summary: "Build checks passed", artifacts: [
      { kind: "git_commit", value: commit }, { kind: "test_summary", value: "All 12 tests passed" },
    ] };
    plan(["report", pending.id, "build", build.attempt_id, "browser-worker", "completed"], evidence);
    await second.getByRole("button", { name: "Task details · Review patch" }).click();
    await second.getByText(commit, { exact: true }).waitFor();
    const review = plan(["claim", pending.id, "browser-reviewer"]).claim;
    assert.deepEqual(review.prerequisites, [{ task_id: "build", result: evidence }]);
    plan(["report", pending.id, "review", review.attempt_id, "browser-reviewer", "completed"],
      { summary: "Approved the exact commit", artifacts: [] });
    await second.getByRole("button", { name: "Plan history" }).click();
    await second.getByRole("button", { name: "Plan details · Build and review the workspace patch" }).waitFor();
    await second.getByText("Approved the exact commit", { exact: true }).waitFor();

    await submitGoal(reconnected, second, "Recover an interrupted patch");
    const interrupted = plan(["status"]).board.active;
    plan(["propose", interrupted.id, "0", "browser-lead"], tasks);
    await second.getByRole("button", { name: "Review revision 1" }).click();
    await second.getByRole("button", { name: "Approve revision 1" }).click();
    await second.getByText("Revision 1 approved.").waitFor();
    const old = plan(["claim", interrupted.id, "browser-worker"]).claim;
    rpc({ action: "terminal.close", pane_id: old.pane });
    await second.getByRole("heading", { name: "Interrupted (1)", exact: true }).waitFor();
    assert.equal(plan(["claim", interrupted.id, "browser-reviewer"]).claim, null);
    await second.getByRole("button", { name: "Task details · Build patch" }).click();
    await second.getByRole("button", { name: "Reassign", exact: true }).click();
    const recovery = reconnected.getByRole("dialog", { name: "Reassign task" });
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
