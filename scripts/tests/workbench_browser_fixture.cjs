const assert = require("node:assert/strict");
const { createServer } = require("node:http");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const { test } = require("node:test");
const { chromium } = require(process.env.DAEDALUS_PLAYWRIGHT_MODULE || "playwright");
const fixture = require("./fixtures/workbench-actions-v2.json");

const assets = join(__dirname, "../../crates/daedalusd/src/server/web");
const token = "b".repeat(32);
const secondPane = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const rpc = (key, data) => ({ type: "rpc", value: { [key]: data } });
const row = (text, num, abs = num) => ({
  row_index: num, abs_row: abs, wraps: false,
  cells: Array.from(text, (text) => ({ text, fg: "Default", bg: "Default", flags: "", width: 1 })),
});
const userWorkspace = {
  id: fixture.workspace, root_dir: "/fixture/project", name: "Fixture project",
  slot_index: 0, injected_env: {}, port_offset: 0, compose_project_name: null,
  git_branch: "main", git_status: null, bound_ports: [], containers: [], external_statuses: [],
  project: { repository: "/fixture/project", tools: [] }, manifest: null, setup: null,
  panes: [fixture.pane, secondPane].map((id, index) => ({
    id, role: index ? "runner" : "agent", workspace_id: fixture.workspace, status: "idle",
    cwd: "/fixture/project", cols: 24, rows: 4, last_exit_code: null, has_failure_trace: false, agent_state: null,
  })),
};
const snapshot = {
  pane_id: fixture.pane, seq: 8, cols: 24, rows: 4, scrollback_len: 12, history_generation: 0,
  cursor: { visible: true, col: 1, row: 0 },
  terminal_modes: { mouse: "Drag", sgr_mouse: true, bracketed_paste: true },
  rows_data: [row("Initial text", 0, 12), row("Rendered live row", 1, 13), row("", 2, 14), row("", 3, 15)],
};
const delta = {
  pane_id: snapshot.pane_id, seq: 9, cols: snapshot.cols, rows: snapshot.rows, cursor: snapshot.cursor,
  history_generation: 0, scrollback_len: 12, terminal_modes: snapshot.terminal_modes,
  dirty_rows: [row("Delta arrived", 1, 13)],
};
const inspection = {
  commands: [["service", ["serve", "--address", "one two"]], ["runner", ["test"]]],
  available: ["serve", "test", "sh"], dependency_install: null, host: "Fixture host", platform: "linux",
};
const mutates = new Set([
  "terminal.input", "terminal.send_bytes", "terminal.paste", "terminal.resize",
  "terminal.take_resize_ownership", "workspace.create_manual", "setup.save_and_launch", "setup.launch_reviewed",
  "terminal.forward_failure", "worktree.create", "workspace.close", "setup.launch_runner",
]);
const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

async function start(t, workspace = userWorkspace) {
  const calls = [];
  const state = { workspace, owner: null, sendDelta: false, replace: false, launches: 0, failResponse: false, treeAttempts: 0 };
  const server = createServer(async (request, response) => {
    const path = new URL(request.url, "http://localhost").pathname;
    const asset = { "/": ["index.html", "text/html"], "/workbench.css": ["workbench.css", "text/css"], "/workbench.js": ["workbench.js", "text/javascript"] }[path];
    if (asset) {
      response.writeHead(200, {
        "Content-Type": asset[1],
        "Content-Security-Policy": "default-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'",
      });
      response.end(readFileSync(join(assets, asset[0])));
      return;
    }
    const send = (body, status = 200) => {
      response.writeHead(status, { "Content-Type": "application/json" });
      response.end(JSON.stringify(body));
    };
    if (request.headers.authorization !== "Bearer " + token) {
      send({ error: { code: "unauthorized", message: "Missing token" } }, 401);
      return;
    }
    if (path === "/api/v2/actions") {
      send({ version: 2, actions: [] });
      return;
    }
    if (path === "/api/v2/events") {
      send({ cursor: fixture.cursor, gap: false, events: [] });
      return;
    }
    if (path === "/api/v1/workspaces") {
      send({ workspaces: [[fixture.workspace, userWorkspace.name]] });
      return;
    }
    if (path.startsWith("/api/v1/workspaces/")) {
      send({ result: { ...userWorkspace, pane_ids: [fixture.pane], provision_pending: false } });
      return;
    }
    if (path === "/api/v1/actions/terminal.snapshot") {
      send({ result: { rows: ["Initial text"] } });
      return;
    }
    if (!path.startsWith("/api/v2/actions/") || request.method !== "POST") {
      send({ error: { code: "invalid_request", message: "Expected a v2 action" } }, 404);
      return;
    }
    const parts = [];
    for await (const part of request) parts.push(part);
    const call = JSON.parse(Buffer.concat(parts));
    calls.push(call);
    const data = call.request;
    let result;
    switch (data.action) {
      case "workspace.list": result = rpc("Workspaces", state.workspace ? [state.workspace] : []); break;
      case "workspace.state": result = rpc("WorkspaceResolved", state.workspace); break;
      case "session.inspect":
        result = { type: "session", value: { session_id: call.session_id, origin: "human_authenticated" } };
        break;
      case "workspace.inspect":
        result = { type: "workspace", value: {
          workspace: state.workspace, workbench_revision: 12,
          board: { orchestrator: null, approval_mode: "required", participants: 0, proposals: 0, tasks: 0 },
        } };
        break;
      case "worktree.list":
        result = rpc("Worktrees", [{ path: state.workspace.root_dir, branch: "main", head: "abc", is_primary: true, is_detached: false }]);
        break;
      case "worktree.create":
        if (state.treeAttempts++ === 0) {
          send({ error: { code: "invalid_request", message: "Branch already exists." } }, 400);
          return;
        }
        state.workspace = {
          ...state.workspace, name: data.branch, git_branch: data.branch, compose_project_name: "fixture-tests",
          git_status: { is_worktree: true, dirty: true, ahead: 0, behind: 0 },
        };
        result = { type: "provisioned", value: { workspace_id: state.workspace.id, outcomes: [] } };
        break;
      case "workspace.close":
        if (data.remove_worktree && !data.force_remove_worktree) {
          send({ error: { code: "invalid_request", message: "The daemon could not execute the action. Refresh the workspace and retry." } }, 400);
          return;
        }
        state.workspace = null;
        result = { type: "rpc", value: "Ok" };
        break;
      case "workspace.recent":
        result = rpc("RecentProjects", [{ name: userWorkspace.name, root_dir: userWorkspace.root_dir, last_used: 1, has_setup: false }]);
        break;
      case "workspace.create_manual":
        state.workspace = { ...userWorkspace, name: data.name, root_dir: data.root_dir, panes: [] };
        result = rpc("WorkspaceCreated", state.workspace);
        break;
      case "setup.inspect": result = rpc("SetupInspection", inspection); break;
      case "setup.save_and_launch":
      case "setup.launch_reviewed": {
        state.launches++;
        const assignments = data.assignments ?? state.workspace.setup;
        if (state.launches === 1) {
          state.workspace = { ...state.workspace, setup: assignments };
          result = { type: "setup", value: { committed: false, baseline: { assignments }, outcomes: [] } };
          break;
        }
        const outcomes = data.launch.map((id) => {
          const role = assignments.find((a) => a.id === id).role;
          const pane = role === "runner" && state.launches === 2 ? null : { ...userWorkspace.panes[role === "runner" ? 1 : 0], role };
          return { assignment_id: id, role, pane, error_code: pane ? null : "spawn_failed" };
        });
        state.workspace = { ...state.workspace, setup: assignments, panes: [...state.workspace.panes, ...outcomes.flatMap(({ pane }) => pane ?? [])] };
        result = { type: "setup", value: { committed: true, baseline: { assignments }, outcomes } };
        break;
      }
      case "terminal.updates": {
        const value = { ...fixture.terminal.result.value, resize_owner: state.owner };
        const activeSnapshot = { ...snapshot, pane_id: data.pane_id };
        if (state.replace) value.snapshot = { ...activeSnapshot, seq: 20, rows_data: [row("Recovered snapshot", 0, 12), ...snapshot.rows_data.slice(1)] };
        else if (data.after == null) value.snapshot = activeSnapshot;
        else if (state.sendDelta && data.after === snapshot.seq) value.deltas = [delta];
        result = { type: "terminal", value };
        break;
      }
      case "terminal.take_resize_ownership":
        state.owner = call.session_id;
        result = { type: "resize_owner", value: { owner: state.owner } };
        break;
      case "terminal.search":
        result = rpc("SearchMatches", { pane_id: fixture.pane, total_scrollback: 12, matches: [
          { abs_row: 3, start_col: 0, end_col: 7 }, { abs_row: 13, start_col: 0, end_col: 7 },
        ] });
        break;
      case "terminal.scrollback":
        result = rpc("ScrollbackRows", {
          pane_id: fixture.pane, total_scrollback: 12,
          rows: [row("Earlier row", 0, 3), row("Older output", 1, 4), row("", 2, 5), row("", 3, 6)],
        });
        break;
      case "terminal.failure_trace":
        result = rpc("FailureTrace", {
          pane_id: secondPane, command: "run-check", exit_code: 4, cwd: state.workspace.root_dir,
          output: "Expected marker was absent", captured_at_ms: 1, git_branch: "main",
          git_diff_stat: null,
        });
        break;
      case "terminal.forward_failure": result = { type: "forwarded", value: { exit_code: 4 } }; break;
      case "setup.launch_runner": result = rpc("PaneSpawned", userWorkspace.panes[1]); break;
      case "terminal.input":
        if (state.failResponse) {
          state.failResponse = false;
          response.writeHead(200, { "Content-Type": "application/json", "Content-Length": 400 });
          response.write("{");
          setTimeout(() => response.destroy(), 25);
          return;
        }
        result = { type: "rpc", value: "Ok" };
        break;
      case "terminal.send_bytes":
      case "terminal.paste":
      case "terminal.resize": result = { type: "rpc", value: "Ok" }; break;
      default: send({ error: { code: "invalid_request", message: data.action + " is unsupported in this fixture" } }, 400); return;
    }
    send({ result, cursor: fixture.cursor });
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => server.close());
  const browser = await chromium.launch({ executablePath: process.env.DAEDALUS_CHROMIUM, headless: true });
  t.after(() => browser.close());
  const page = await browser.newPage({ viewport: { width: 320, height: 720 } });
  page.setDefaultTimeout(3000);
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.goto("http://127.0.0.1:" + server.address().port + "/#" + token);
  return { page, calls, state, errors };
}

async function poll(fn) {
  for (let i = 0; i < 100 && !fn(); i++) await new Promise((resolve) => setTimeout(resolve, 30));
  assert(fn());
}

test("a passive browser applies daemon terminal updates and sends ordered PTY input", async (t) => {
  const { page, calls, state, errors } = await start(t);
  const screen = page.getByTestId("terminal-output");
  await screen.getByText("Initial text", { exact: false }).waitFor();
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  const input = page.getByRole("textbox", { name: "Interactive terminal" });
  await screen.click({ position: { x: 16, y: 8 }, modifiers: ["Shift"] });
  await input.press("ArrowUp");
  await input.press("Control+c");
  await input.evaluate((node) => {
    node.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true, data: "" }));
    node.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true, data: "漢字" }));
    const data = new DataTransfer();
    data.setData("text/plain", "pasted\ntext");
    node.dispatchEvent(new ClipboardEvent("paste", { bubbles: true, clipboardData: data, cancelable: true }));
  });
  await poll(() => calls.some(({ request }) => request.action === "terminal.paste"));
  const writes = calls.filter(({ request }) => ["terminal.send_bytes", "terminal.input", "terminal.paste"].includes(request.action));
  assert.equal(writes.filter(({ request }) => request.action === "terminal.send_bytes")
    .map(({ request }) => Buffer.from(request.data).toString()).join(""), "\x1b[A\x03");
  assert.deepEqual(writes.filter(({ request }) => request.action === "terminal.input").map(({ request }) => request.text), ["漢字"]);
  assert.equal(writes.at(-1).request.text, "pasted\ntext");
  await screen.click({ position: { x: 25, y: 18 } });
  await poll(() => /\x1b\[<0;\d+;\d+M\x1b\[<0;\d+;\d+m/.test(
    calls.filter(({ request }) => request.action === "terminal.send_bytes")
      .map(({ request }) => Buffer.from(request.data).toString()).join("")));
  state.sendDelta = true;
  await screen.getByText("Delta arrived", { exact: false }).waitFor();
  await screen.getByText("Initial text", { exact: false }).waitFor();
  state.replace = true;
  await screen.getByText("Recovered snapshot", { exact: false }).waitFor();

  await page.setViewportSize({ width: 1440, height: 900 });
  assert(!calls.some(({ request }) => request.action === "terminal.resize"));
  await page.getByRole("button", { name: "Take control of size" }).click();
  await poll(() => calls.some(({ request }) => request.action === "terminal.resize"));
  for (const { request, request_id, session_id } of calls) {
    assert.match(session_id, uuid);
    if (mutates.has(request.action)) assert.match(request_id, uuid);
    else assert.equal(request_id, null);
    assert.equal(session_id, calls[0].session_id);
  }
  assert(!new URL(page.url()).hash);
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  assert.deepEqual(errors, []);
});

test("terminal search moves between history and live rows without sending input", async (t) => {
  const { page, calls, state } = await start(t);
  state.sendDelta = true;
  await page.getByRole("button", { name: "Find", exact: true }).click();
  await page.getByLabel("Find terminal text").fill("earlier");
  await page.getByLabel("Match case").check();
  await page.getByRole("button", { name: "Search terminal" }).click();
  await page.getByTestId("terminal-output").getByText("Earlier row", { exact: false }).waitFor();
  await page.getByRole("button", { name: "Next match" }).click();
  await page.getByTestId("terminal-output").getByText("Delta arrived", { exact: false }).waitFor();
  assert.equal(calls.find(({ request }) => request.action === "terminal.search").request.case_sensitive, true);
  const history = calls.find(({ request }) => request.action === "terminal.scrollback");
  assert(history.request.offset_from_bottom > 0 && history.request.count <= 200);
});

test("a stale setup can adopt the current baseline and retry only failed assignments", async (t) => {
  const { page, calls } = await start(t, null);
  await page.getByRole("button", { name: "New workspace" }).click();
  await page.getByRole("dialog", { name: "New workspace" }).getByRole("button", { name: "Fixture project" }).click();
  await page.getByRole("button", { name: "Review setup" }).click();
  const review = page.getByRole("dialog", { name: "Review setup" });
  await review.getByLabel("Development server arguments").inputValue().then((value) => assert.equal(value, "--address\none two"));
  await review.getByLabel("Start tests").check();
  await review.getByRole("button", { name: "Save and launch" }).click();
  await review.getByText(/changed since you reviewed/).waitFor();
  await review.getByRole("button", { name: "Load current setup" }).click();
  await review.getByLabel("Start tests").check();
  await review.getByRole("button", { name: "Save and launch" }).click();
  await review.getByText(/spawn failed/i).waitFor();
  await review.getByRole("button", { name: "Retry failed launches" }).click();
  await review.waitFor({ state: "hidden" });
  const [first, second, retry] = calls.filter(({ request }) => request.action.startsWith("setup.") && request.action !== "setup.inspect");
  assert.equal(first.request.expected.assignments, null);
  assert.deepEqual(second.request.expected.assignments, first.request.assignments);
  const failed = second.request.assignments.find(({ role }) => role === "runner");
  assert.deepEqual(retry.request.launch, [failed.id]);
  assert.equal(retry.request.action, "setup.launch_reviewed");
  assert.equal(calls.filter(({ request }) => request.action === "workspace.create_manual").length, 1);
});

test("worktree retry uses explicit branch intent and dirty removal requires confirmation", async (t) => {
  const { page, calls } = await start(t);
  await page.getByRole("button", { name: "Workspace actions" }).click();
  await page.getByRole("button", { name: "Worktrees" }).click();
  const dialog = page.getByRole("dialog", { name: "Worktrees" });
  await dialog.getByRole("button", { name: /main · Primary checkout/ }).waitFor();
  await dialog.getByLabel("Branch", { exact: true }).fill("feature");
  await dialog.getByRole("button", { name: "Create worktree" }).click();
  await dialog.getByText("Branch already exists.").waitFor();
  await dialog.getByRole("radio", { name: "Use an existing branch" }).check();
  await dialog.getByRole("button", { name: "Create worktree" }).click();
  await page.getByRole("heading", { name: "feature" }).waitFor();
  assert.deepEqual(calls.filter(({ request }) => request.action === "worktree.create")
    .map(({ request }) => [request.repo_dir, request.branch, request.intent]),
  [[userWorkspace.root_dir, "feature", "create"], [userWorkspace.root_dir, "feature", "existing"]]);

  await page.getByRole("button", { name: "Workspace actions" }).click();
  await page.getByRole("button", { name: "Close workspace" }).click();
  const close = page.getByRole("dialog", { name: "Close workspace?" });
  const teardown = close.getByLabel("Stop Compose services");
  await teardown.check();
  await close.getByLabel("Remove Git worktree").check();
  const confirm = close.getByLabel("Confirm removal of a worktree with local changes");
  assert.equal(await confirm.isChecked(), false);
  await close.getByRole("button", { name: "Close workspace" }).click();
  await close.getByText("Confirm removal of the worktree with local changes before closing.").waitFor();
  assert(!calls.some(({ request }) => request.action === "workspace.close"));
  await confirm.check();
  await close.getByRole("button", { name: "Close workspace" }).click();
  await page.getByText("No open workspaces.", { exact: false }).waitFor();
  const data = calls.find(({ request }) => request.action === "workspace.close").request;
  assert.equal(data.workspace_id, fixture.workspace);
  assert(data.compose_down && data.remove_worktree && data.force_remove_worktree);
});

test("runner traces are forwarded to the chosen agent and diagnostics show authenticated origin", async (t) => {
  const { page, calls } = await start(t);
  await page.getByRole("button", { name: "Runner" }).click();
  await page.getByRole("button", { name: "Terminal actions" }).click();
  await page.getByRole("button", { name: "Inspect runner failure" }).click();
  const failure = page.getByRole("dialog", { name: "Runner failure" });
  await failure.getByText("Expected marker was absent", { exact: false }).waitFor();
  await failure.getByRole("button", { name: "Forward failure" }).click();
  await page.waitForFunction((pane) => document.getElementById("pane-id").textContent === pane, fixture.pane);
  const data = calls.find(({ request }) => request.action === "terminal.forward_failure").request;
  assert.equal(data.runner_pane_id, secondPane);
  assert.equal(data.agent_pane_id, fixture.pane);
  await page.getByRole("button", { name: "Workspace actions" }).click();
  await page.getByRole("button", { name: "Diagnostics" }).click();
  const diagnostics = page.getByRole("dialog", { name: "Diagnostics" });
  await diagnostics.getByText("Session origin · Human (authenticated)").waitFor();
  await diagnostics.getByText("Workbench revision · 12").waitFor();
});

test("an ambiguous write reconciles workspace state and reuses its mutation ID", async (t) => {
  const { page, calls, state } = await start(t);
  await page.getByTestId("terminal-output").getByText("Initial text", { exact: false }).waitFor();
  state.failResponse = true;
  const input = page.getByRole("textbox", { name: "Interactive terminal" });
  await input.press("a");
  await poll(() => calls.filter(({ request }) => request.action === "terminal.input").length === 2);
  const before = calls.findIndex(({ request }) => request.action === "terminal.input");
  const after = calls.findLastIndex(({ request }) => request.action === "terminal.input");
  assert.deepEqual(calls[before], calls[after]);
  assert(calls.slice(before + 1, after).some(({ request }) => request.action === "workspace.state"));
});
