const assert = require("node:assert/strict");
const { execFileSync, spawn } = require("node:child_process");
const { mkdtempSync, mkdirSync, rmSync } = require("node:fs");
const { tmpdir } = require("node:os");
const { join } = require("node:path");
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

    await page.setViewportSize({ width: 1440, height: 900 });
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
    if (capture) {
      await page.screenshot({ path: join(capture, "daedalus-workbench-wide.png"), fullPage: true });
      await page.setViewportSize({ width: 320, height: 720 });
      await page.screenshot({ path: join(capture, "daedalus-workbench-narrow.png"), fullPage: true });
    }
    const closed = rpc({ action: "terminal.close", pane_id: remaining });
    assert.equal(closed.pane_id, remaining);
    await page.getByRole("button", { name: "Agent 2" }).waitFor({ state: "hidden" });
    await page.getByText("Closed terminal · CLI (declared)").waitFor();
    await page.getByRole("button", { name: "Terminal actions" }).click();
    await page.getByRole("button", { name: "Close terminal" }).click();
    const dialog = page.getByRole("dialog", { name: "Close terminal?" });
    await dialog.getByRole("button", { name: "Close terminal" }).click();
    await page.getByText("This workspace has no open terminals.").waitFor();
    assert.deepEqual(rpc({ action: "workspace.state", workspace_id: workspace }).pane_ids, []);
    const events = JSON.parse(cli(["rpc", "events", "--after", "0"]));
    assert(events.events.some((event) => event.action === "terminal.close" && event.origin === "cli_declared"));
    assert(events.events.some((event) => event.action === "terminal.close" && event.origin === "http"));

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
    assert.deepEqual(pageErrors, []);
    console.log("Browser smoke passed: 320px layout, palette, theme, terminal input and search, attributed CLI update, browser close, creation and retry parity.");
  } finally {
    if (browser) await browser.close();
    daemon.kill("SIGTERM");
    await ended;
    rmSync(directory, { recursive: true, force: true });
  }
}

main().catch((error) => { console.error(error); process.exitCode = 1; });
