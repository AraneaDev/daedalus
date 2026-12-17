const assert = require("node:assert/strict");
const { createServer } = require("node:http");
const { chromium } = require(process.env.DAEDALUS_PLAYWRIGHT_MODULE || "playwright");
const fixture = require("../fixtures/workbench-actions-v2.json");
const { agentBoardReply, emptyAgentBoard } = require("../fixtures/agent-board.cjs");
const { assets, serveFixtureAsset } = require("./fixture-assets.cjs");

const token = "b".repeat(32);
const secondPane = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const spawnedPane = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
const replacementPane = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
const installerPane = "dddddddd-dddd-4ddd-8ddd-dddddddddddd";
const templateToml = 'version = 1\n[template]\nid = "review-health"\nname = "Imported health"\n[template.definition.display]\nelements = [{ kind = "label", text = "Checks" }]\n';
const reviewedTemplateToml = templateToml.replace("Imported health", "Reviewed health");
const rpc = (key, data) => ({ type: "rpc", value: { [key]: data } });
const row = (text, num, abs = num) => ({
  row_index: num, abs_row: abs, wraps: false,
  cells: Array.from(text, (text) => ({ text, fg: "Default", bg: "Default", flags: "", width: 1 })),
});
function recordFixtureActivity(state, workspace, kind) {
  const entries = state.activity.get(workspace) ?? [];
  entries.push({ seq: entries.length + 1, at_ms: entries.length + 1, kind });
  state.activity.set(workspace, entries);
}
function fixtureAgentOutput(pane = fixture.pane, row = 12) {
  return { AgentOutput: { pane_id: pane, abs_row: row, pane_seq: 1, history_generation: 0 } };
}
const coloredRow = (index) => {
  const line = row("Claude-style background", index, index + 12);
  for (const cell of line.cells) cell.bg = { Rgb: [39, 51, 68] };
  return line;
};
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
  rows_data: [row("Initial text", 0, 12), row("Rendered live row", 1, 13), coloredRow(2), coloredRow(3)],
};
const delta = {
  pane_id: snapshot.pane_id, seq: 9, cols: snapshot.cols, rows: snapshot.rows, cursor: snapshot.cursor,
  history_generation: 0, scrollback_len: 12, terminal_modes: snapshot.terminal_modes,
  dirty_rows: [row("Delta arrived", 1, 13)],
};
// The guide links `SetupInspection::with_setup_recipes()` sends, from daedalus-proto's setup_recipes.rs.
const setupGuides = {
  codex: "https://developers.openai.com/codex/cli/",
  claude: "https://code.claude.com/docs/en/setup",
  agy: "https://antigravity.google/docs/cli/tutorial/",
  cargo: "https://rust-lang.org/install",
  rustc: "https://rust-lang.org/install",
  npm: "https://nodejs.org/en/download",
  node: "https://nodejs.org/en/download",
  docker: "https://docs.docker.com/get-started/get-docker/",
  composer: "https://getcomposer.org/download/",
  python: "https://www.python.org/downloads/",
  python3: "https://www.python.org/downloads/",
  make: "https://www.gnu.org/software/make/",
};
// The recipe fields the daemon adds for a host with `available` tools: a guide for every
// known tool it lacks, and the install commands the caller expects for that host.
function setupRecipes(available, installCommands = {}) {
  const guides = Object.fromEntries(Object.entries(setupGuides).filter(([tool]) => !available.includes(tool)));
  return { available, install_commands: installCommands, guides };
}
const inspection = {
  commands: [["service", ["serve", "--address", "one two"]], ["runner", ["test"]]],
  ...setupRecipes(["serve", "test", "sh"]), dependency_install: null, host: "Fixture host", platform: "linux",
};
const mutates = new Set([
  "terminal.input", "terminal.send_bytes", "terminal.paste", "terminal.resize",
  "terminal.take_resize_ownership", "workspace.create_manual", "setup.save_and_launch", "setup.launch_reviewed",
  "terminal.forward_failure", "worktree.create", "workspace.close", "setup.launch_runner",
  "workspace.stop", "workspace.start",
  "workspace.set_project_order",
]);
const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

async function start(t, workspace = userWorkspace, configurePage, browserOptions = {}) {
  const calls = [];
  const document = { version: 1, name: "Fixture project", layout: { split_view: false, splits: {} }, assignments: [], templates: [], widgets: [] };
  const state = {
    settings: { revision: 3, document }, settingsConflict: false, sharingConflict: false,
    library: { revision: 2, templates: [] }, board: emptyAgentBoard(), agentBoards: new Map(),
    plans: { lead: null, active: null, history: [], write_holds: [] },
    workspace, appliedCreation: null, activity: new Map(), owner: null, sendDelta: false, replace: false, launches: 0, failResponse: false, treeAttempts: 0 };
  const paneOutput = new Map([
    [spawnedPane, "Started runner output"], [replacementPane, "Replacement output"], [installerPane, "Installer output"],
  ]);
  const numberedRows = (start, end) => Array.from({ length: end - start }, (_, index) => {
    const abs = start + index;
    return row(abs === state.tallTerminal.match ? "Needle" : "Row " + abs, index, abs);
  });
  const addPane = (id, role, { cols, rows }, name) => {
    const pane = { ...userWorkspace.panes[0], id, role, cols, rows, cwd: state.workspace.root_dir };
    if (name) pane.session_name = name;
    state.workspace = { ...state.workspace, panes: [...state.workspace.panes, pane] };
    return rpc("PaneSpawned", pane);
  };
  const { deviceScaleFactor = 1, hasTouch = false, exposeBindings = true, ...launchOptions } = browserOptions;
  const server = createServer(async (request, response) => {
    const path = new URL(request.url, "http://localhost").pathname;
    if (serveFixtureAsset(path, response, exposeBindings)) return;
    const send = (body, status = 200) => {
      response.writeHead(status, { "Content-Type": "application/json" });
      response.end(JSON.stringify(body));
    };
    if (request.headers.authorization !== "Bearer " + token) {
      send({ error: { code: "unauthorized", message: "Missing token" } }, 401);
      return;
    }
    if (path === "/api/v2/actions") {
      const actions = [];
      if (state.commitAll) actions.push({ id: "changes.commit_all" });
      if (state.changes) actions.push({ id: "changes.list" }, { id: "changes.diff" });
      if (state.files) actions.push({ id: "files.list" }, { id: "files.preview" });
      if (state.images) actions.push({ id: "terminal.paste_image" });
      if (state.placeShell) actions.push({ id: "terminal.place_pane" });
      if (state.moveShell) actions.push({ id: "terminal.move_pane" });
      if (state.records) actions.push({ id: "terminal.records" }, { id: "terminal.save_records" });
      if (state.trees) actions.push({ id: "terminal.task_trees" }, { id: "terminal.save_task_trees" });
      if (state.tasks) actions.push({ id: "terminal.tasks" }, { id: "terminal.save_tasks" }, { id: "terminal.new_shell" });
      if (state.checkedDispatch) actions.push({ id: "agent.dispatch_checked" });
      if (state.anchoredHistory) actions.push({ id: "terminal.scrollback_at" });
      send({ version: 2, actions });
      return;
    }
    if (path === "/api/v2/events") {
      const initial = !new URL(request.url, "http://localhost").searchParams.has("after");
      send({ cursor: state.daemonCursor ?? fixture.cursor, gap: Boolean(state.eventGap),
        events: initial ? state.actionEvents ?? [] : [] });
      state.eventGap = false;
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
    // Agent team actions, answered by `state.teamReply` (board-fixture.cjs `useTeamFixture`).
    const teamAction = data.action.startsWith("team.") ||
      ["agent.start", "agent.request.start", "agent.request.decline"].includes(data.action);
    if (teamAction && state.teamReply) {
      const fail = (message) => send({ error: { code: "invalid_request", message } }, 400);
      const failure = await state.teamBeforeRequest?.(data);
      if (failure) {
        fail(failure);
        return;
      }
      try {
        result = rpc("AgentTeam", structuredClone(state.teamReply(data)));
      } catch (error) {
        fail(error.message);
        return;
      }
      if (await state.teamAfterRequest?.(data, result) === false) {
        response.destroy();
        return;
      }
      send({ result, cursor: state.daemonCursor ?? fixture.cursor });
      return;
    }
    if (data.action.startsWith("agent.") && !data.action.startsWith("agent.plan.")) {
      const cursor = state.daemonCursor ?? fixture.cursor;
      const fail = (message) => send({ error: { code: "invalid_request", message } }, 400);
      const failure = await state.agentBeforeRequest?.(data);
      if (failure) {
        fail(failure);
        return;
      }
      const workspace = (state.workspaces ?? [state.workspace]).find((entry) => entry?.id === data.workspace_id);
      if (!workspace) {
        fail("This workspace is unavailable");
        return;
      }
      let board = data.workspace_id === fixture.workspace ? state.board : state.agentBoards.get(data.workspace_id);
      if (!board) {
        board = emptyAgentBoard();
        state.agentBoards.set(data.workspace_id, board);
      }
      if (data.action === "agent.list" && board === state.board && state.agentList) {
        board.participants = state.agentList;
        state.agentList = null;
      }
      try {
        // Capture replies before the delivery hook simulates a slow connection.
        let boardRequest = data;
        if (data.action === "agent.dispatch_checked") {
          if (data.expected_mode !== board.mode) {
            fail("The approval policy changed. Review the draft and submit again.");
            return;
          }
          boardRequest = { ...data, action: "agent.dispatch" };
        }
        result = structuredClone(agentBoardReply(board, workspace, boardRequest));
      } catch (error) {
        fail(error.message);
        return;
      }
      if (await state.agentAfterRequest?.(data, result) === false) {
        response.destroy();
        return;
      }
      send({ result, cursor });
      return;
    }
    switch (data.action) {
      case "settings.get": result = rpc("Workbench", state.settings); break;
      case "settings.update":
        if (state.settingsConflict) {
          state.settingsConflict = false;
          state.settings = { revision: 4, document: { ...state.settings.document, name: "Changed in another client" } };
          result = rpc("WorkbenchConflict", state.settings);
          break;
        }
        assert.equal(data.revision, state.settings.revision);
        state.settings = { revision: data.revision + 1, document: data.document };
        result = rpc("Workbench", state.settings);
        break;
      case "widget.create":
        assert.equal(data.revision, state.settings.revision);
        if (data.widget.template) {
          const template = state.library.templates.find(({ id }) => id === data.widget.template);
          assert(template);
          assert.equal(data.widget.definition, undefined);
          state.settings.document.templates.push(template);
        }
        state.settings = { revision: data.revision + 1, document: { ...state.settings.document, widgets: [...state.settings.document.widgets, data.widget] } };
        result = rpc("Workbench", state.settings);
        break;
      case "widget.preview":
        result = rpc("WidgetResult", state.previewWidgetResult ??
          { label: "Checks passing", level: "ok", details: [["Branch", "main"]] });
        break;
      case "widget.update":
      case "widget.duplicate":
      case "widget.move":
      case "widget.remove": {
        assert.equal(data.revision, state.settings.revision);
        const widgets = [...state.settings.document.widgets];
        const index = widgets.findIndex(({ id }) => id === (data.widget?.id ?? data.widget_id));
        assert(index >= 0);
        if (data.action === "widget.update") widgets[index] = data.widget;
        if (data.action === "widget.duplicate") {
          const { name } = widgets[index];
          widgets.splice(index + 1, 0, { ...widgets[index], id: data.new_id, name: name + " copy" });
        }
        if (data.action === "widget.move") {
          const [widget] = widgets.splice(index, 1);
          widgets.splice(data.position - 1, 0, widget);
        }
        if (data.action === "widget.remove") widgets.splice(index, 1);
        state.settings = { revision: data.revision + 1, document: { ...state.settings.document, widgets } };
        result = rpc("Workbench", state.settings);
        break;
      }
      case "widget.refresh":
        result = rpc("WidgetResults", [{ id: data.widget, result: { label: "Checks just refreshed", level: "ok", details: [] } }]);
        break;
      case "widget.results": result = rpc("WidgetResults", state.settings.document.widgets.map(({ id }) => ({ id, result: { label: "Healthy", level: "ok", details: [] } }))); break;
      case "widget.pin": {
        assert.equal(data.revision, state.settings.revision);
        state.settings.document.widgets.find(({ id }) => id === data.widget_id).pinned = data.pinned;
        state.settings.revision++;
        result = rpc("Workbench", state.settings);
        break;
      }
      case "widget.activate": result = rpc("WidgetAction", { Output: { label: "Action performed", level: "ok", details: [] } }); break;
      case "widget.invoke": result = rpc("WidgetAction", { Output: { label: "Declared action performed", level: "ok", details: [] } }); break;
      case "widget.template.list": result = rpc("WidgetLibrary", state.library); break;
      case "widget.template.decode":
        result = rpc("WidgetTemplate", {
          id: "review-health", name: "Imported health", definition: { display: { elements: [{ kind: "label", text: "Checks" }] } },
        });
        break;
      case "widget.template.encode": result = rpc("WorkbenchToml", reviewedTemplateToml); break;
      case "widget.template.update":
        assert.equal(data.revision, state.library.revision);
        state.library = { revision: data.revision + 1, templates: data.templates };
        result = rpc("WidgetLibrary", state.library);
        break;
      case "sharing.repo_status": result = rpc("WorkspaceRepoStatus", true); break;
      case "sharing.preview_import":
        result = rpc("WorkspaceImportPreview", {
          workspace_id: fixture.workspace, revision: state.settings.revision, linked: data.linked,
          incoming: { ...state.settings.document, name: "Imported project" },
          current: state.settings.document, proposed: state.settings.document,
          conflicts: [{ path: "name", base: '"Base"', local: '"Fixture project"', incoming: '"Imported project"' }],
        });
        break;
      case "sharing.resolve_import":
        result = rpc("WorkspaceImportPreview", {
          workspace_id: fixture.workspace, revision: data.revision, linked: data.linked, incoming: data.incoming,
          current: state.settings.document, proposed: data.incoming, conflicts: [],
        });
        break;
      case "sharing.apply_import":
        assert.equal(data.revision, state.settings.revision);
        assert.deepEqual(data.resolutions, { name: "incoming" });
        state.settings = { revision: data.revision + 1, document: data.incoming };
        result = rpc("Workbench", state.settings);
        break;
      case "sharing.export": result = rpc("WorkbenchToml", 'version = 1\nname = "Fixture project"\n'); break;
      case "sharing.preview_creation":
        result = rpc("WorkspaceCreationPreview", {
          root_dir: data.root_dir, linked: data.linked, incoming: { ...state.settings.document, name: "Shared checkout" },
        });
        break;
      case "sharing.apply_creation":
        state.appliedCreation = data.preview;
        state.workspace = { ...userWorkspace, name: data.preview.incoming.name, root_dir: data.preview.root_dir, panes: [] };
        result = rpc("WorkbenchCreated", state.workspace);
        break;
      case "status.publish":
        state.workspace = { ...state.workspace, external_statuses: [
          ...state.workspace.external_statuses,
          { source: data.source, label: data.label, level: data.level, detail: data.detail, updated_at_ms: 1 },
        ] };
        recordFixtureActivity(state, data.workspace_id, { External: { level: data.level } });
        result = { type: "rpc", value: "Ok" };
        break;
      case "status.clear":
        state.workspace = { ...state.workspace, external_statuses: state.workspace.external_statuses.filter(({ source }) => data.source && data.source !== source) };
        recordFixtureActivity(state, data.workspace_id, "ExternalCleared");
        result = { type: "rpc", value: "Ok" };
        break;
      case "status.set_agent":
        state.workspace = { ...state.workspace, panes: state.workspace.panes.map((pane) => pane.id === data.pane_id ? { ...pane, agent_state: data.state } : pane) };
        recordFixtureActivity(state, state.workspace.id, { Agent: { pane_id: data.pane_id, state: data.state } });
        result = { type: "rpc", value: "Ok" };
        break;
      case "workspace.activity": {
        const entries = state.activity.get(data.workspace_id) ?? [];
        const cursor = { epoch: fixture.workspace, seq: entries.at(-1)?.seq ?? 0 };
        const gap = Boolean(data.after && (data.after.epoch !== cursor.epoch || data.after.seq > cursor.seq));
        result = rpc("Activity", {
          workspace_id: data.workspace_id, cursor, gap,
          entries: data.after ? entries.filter((entry) => gap || entry.seq > data.after.seq) : [],
        });
        break;
      }
      // Without the team fixture the daemon still lists a workspace's team worktrees: none.
      case "team.worktrees":
        result = rpc("AgentTeam", { kind: "worktrees", worktrees: [] });
        break;
      case "agent.plan.get":
        if (state.planReadError) {
          send({ error: { code: "io_error", message: state.planReadError } }, 500);
          return;
        }
        if (state.planUnsupported) {
          send({ error: { code: "invalid_request", message: "Unknown action agent.plan.get" } }, 400);
          return;
        }
        result = rpc("AgentPlan", { board: {
          participants: data.workspace_id === fixture.workspace ? state.board.participants :
            state.agentBoards.get(data.workspace_id)?.participants ?? [],
          ...state.plans,
        }, claim: null, revision: null });
        if (state.afterPlanRead) {
          result = structuredClone(result);
          await state.afterPlanRead();
        }
        break;
      case "agent.plan.apply": {
        const command = data.command;
        const plan = state.plans.active;
        if (command.kind === "approve" && state.nextApprovalRevision) {
          Object.assign(plan, state.nextApprovalRevision);
          state.nextApprovalRevision = null;
        }
        if (command.kind === "create") {
          const { plan_id: id, goal, lead, team } = command;
          state.plans.active = state.nextCreatePlan ?? {
            id, goal, lead, team, status: "waiting_for_plan", revision: 0,
            approval: null, feedback: null, cancellation_reason: null, tasks: [],
          };
          state.nextCreatePlan = null;
        } else if (["approve", "send_back", "cancel"].includes(command.kind) && command.revision !== plan.revision) {
          send({ error: { code: "invalid_request", message: "Current revision is " + plan.revision } }, 400);
          return;
        } else if (command.kind === "approve") {
          plan.status = "running";
          plan.approval = { revision: plan.revision, origin: "http" };
          plan.tasks[0].status = "ready";
        } else if (command.kind === "send_back") {
          plan.status = "waiting_for_plan";
          plan.feedback = command.note;
        } else if (command.kind === "recover") {
          const task = plan.tasks.find(({ spec }) => spec.id === command.task_id);
          task.status = "ready";
          task.spec.assignee = command.assignee ?? task.spec.assignee;
          task.recoveries.push({ attempt_id: command.attempt_id, assignee: task.spec.assignee, origin: "http" });
          if (command.confirm_stopped) {
            state.plans.write_holds = state.plans.write_holds.filter(({ pane }) => pane !== task.attempts.at(-1).pane);
          }
        } else if (command.kind === "cancel") {
          plan.status = "cancelled";
          plan.cancellation_reason = command.reason;
          for (const task of plan.tasks) {
            if (task.status !== "done") task.status = "cancelled";
          }
          state.plans.active = null;
          state.plans.history.unshift(plan);
        } else {
          send({ error: { code: "invalid_request", message: "Unexpected fixture command." } }, 400);
          return;
        }
        result = rpc("AgentPlan", {
          board: { participants: state.board.participants, ...state.plans },
          claim: null, revision: state.plans.active?.revision ?? null,
        });
        break;
      }
      case "workspace.list":
        result = rpc("Workspaces", state.workspaces ?? (state.workspace ? [state.workspace] : []));
        if (state.beforeWorkspaceList) await state.beforeWorkspaceList(response);
        break;
      case "workspace.state":
        if (state.beforeWorkspaceState) await state.beforeWorkspaceState(response);
        result = rpc("WorkspaceResolved", state.workspaces?.find(({ id }) => id === data.workspace_id) ?? state.workspace);
        break;
      case "session.inspect":
        result = { type: "session", value: { session_id: call.session_id, origin: "human_authenticated", persistence_health: state.persistenceHealth } };
        break;
      case "workspace.inspect":
        result = { type: "workspace", value: {
          workspace: state.workspace, workbench_revision: state.workbenchRevision ?? 12,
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
        result = rpc("RecentProjects", [{
          name: userWorkspace.name, root_dir: userWorkspace.root_dir,
          last_used: Math.floor(Date.now() / 1000) - 60, has_setup: false,
        }]);
        break;
      case "workspace.create_and_provision":
        state.workspace = { ...userWorkspace, name: data.name, root_dir: data.root_dir };
        result = { type: "provisioned", value: { workspace_id: state.workspace.id, outcomes: [] } };
        break;
      case "workspace.create":
      case "workspace.create_manual":
        state.workspace = {
          ...userWorkspace, name: data.name, root_dir: data.root_dir, panes: [],
          default_panes_pending: data.action === "workspace.create", injected_env: data.env ?? {},
        };
        result = rpc("WorkspaceCreated", state.workspace);
        break;
      case "workspace.provision":
        state.workspace = { ...state.workspace, default_panes_pending: false, panes: userWorkspace.panes };
        result = { type: "provisioned", value: { workspace_id: state.workspace.id, outcomes: [] } };
        break;
      case "workspace.run_manifest_action": result = { type: "rpc", value: "Ok" }; break;
      case "workspace.stop": {
        // Like the daemon: the workspace stays listed, stopped and without terminals.
        const stopped = { ...state.workspace, stopped: true, default_panes_pending: false, panes: [] };
        state.stoppedPanes = state.workspace.panes;
        state.workspace = stopped;
        if (state.workspaces) state.workspaces = state.workspaces.map((ws) => ws.id === stopped.id ? stopped : ws);
        result = { type: "rpc", value: "Ok" };
        break;
      }
      case "workspace.start": {
        const started = { ...state.workspace, stopped: false, panes: state.stoppedPanes ?? userWorkspace.panes };
        state.workspace = started;
        if (state.workspaces) state.workspaces = state.workspaces.map((ws) => ws.id === started.id ? started : ws);
        result = { type: "provisioned", value: { workspace_id: started.id, outcomes: started.panes.map(({ id, role }) => ({ role, pane_id: id, state: "started" })) } };
        break;
      }
      case "workspace.set_project_order": {
        // Like the daemon: listed repositories in order, then other repositories, then loose folders.
        const rank = ({ project }) => !project?.repository ? 2 * data.repositories.length + 1
          : data.repositories.includes(project.repository) ? data.repositories.indexOf(project.repository)
            : data.repositories.length;
        if (state.workspaces) state.workspaces = [...state.workspaces].sort((a, b) => rank(a) - rank(b));
        result = { type: "rpc", value: "Ok" };
        break;
      }
      case "setup.inspect": result = rpc("SetupInspection", state.inspection ?? inspection); break;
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
        if (data.action === "setup.save_and_launch" && !data.launch.length) {
          state.settings = {
            revision: state.settings.revision ? state.settings.revision + 1 : 0,
            document: { ...state.settings.document, assignments },
          };
        }
        result = { type: "setup", value: { committed: true, baseline: { assignments }, outcomes } };
        break;
      }
      case "terminal.updates": {
        const value = { ...fixture.terminal.result.value, resize_owner: state.owner };
        if (state.tallTerminal) {
          const { rows, scrollback, resizeSeq = snapshot.seq } = state.tallTerminal;
          if (data.after == null || data.after < resizeSeq) value.snapshot = {
            ...snapshot, seq: resizeSeq, pane_id: data.pane_id, rows, scrollback_len: scrollback,
            cursor: { ...snapshot.cursor, row: state.tallTerminal.cursorRow ?? snapshot.cursor.row },
            rows_data: numberedRows(scrollback, scrollback + rows),
          };
          else if (state.tallTerminal.liveTarget && data.after === snapshot.seq) value.deltas = [{ ...delta,
            dirty_rows: [row("Fresh live row", rows - 1, state.tallTerminal.liveTarget)],
          }];
          result = { type: "terminal", value };
          break;
        }
        const output = paneOutput.get(data.pane_id);
        const terminalModes = state.applicationCursor == null ? snapshot.terminal_modes :
          { ...snapshot.terminal_modes, application_cursor: state.applicationCursor };
        const activeSnapshot = {
          ...snapshot, pane_id: data.pane_id, terminal_modes: terminalModes,
          insight: state.paneInsights?.get(data.pane_id),
          rows_data: output ? [row(output, 0, 12), ...snapshot.rows_data.slice(1)] : snapshot.rows_data,
        };
        if (state.copyRows) activeSnapshot.rows_data = state.copyRows;
        if (state.copyHistory) activeSnapshot.scrollback_len = state.copyHistory.length;
        if (state.copySnapshot && (data.after == null || data.after < state.copySnapshot.seq)) {
          value.snapshot = { ...activeSnapshot, ...state.copySnapshot };
          result = { type: "terminal", value };
          break;
        }
        if (state.replace) value.snapshot = { ...activeSnapshot, seq: 20, rows_data: [row("Recovered snapshot", 0, 12), ...snapshot.rows_data.slice(1)] };
        else if (data.after == null && !state.snapshotFallback) value.snapshot = activeSnapshot;
        else if (state.sendDelta && data.after === snapshot.seq) value.deltas = [{ ...delta, terminal_modes: terminalModes }];
        result = { type: "terminal", value };
        break;
      }
      case "terminal.snapshot":
        // An agent drawer's terminal tail: the rows a test sets for that pane, or its refusal.
        if (state.terminalTail) {
          const tail = await state.terminalTail(data.pane_id);
          if (tail?.error) {
            send({ error: { code: "invalid_request", message: tail.error } }, 400);
            return;
          }
          if (tail) {
            result = rpc("Snapshot", { ...snapshot, pane_id: data.pane_id, rows: tail.length,
              rows_data: tail.map((text, index) => row(text, index)) });
            break;
          }
        }
        state.snapshotFallback = false;
        result = rpc("Snapshot", {
          ...snapshot, pane_id: data.pane_id, rows_data: [row("Fallback snapshot", 0, 12), ...snapshot.rows_data.slice(1)],
        });
        break;
      case "changes.commit_all": {
        const value = await state.commitAll(data);
        if (!value) {
          response.destroy();
          return;
        }
        result = { type: "committed", value };
        break;
      }
      case "changes.list":
      case "changes.diff":
        result = { type: data.action === "changes.list" ? "changes" : "file_preview", value: await state.changes(data) };
        break;
      case "files.list":
      case "files.preview":
        result = { type: data.action === "files.list" ? "files" : "file_preview", value: await state.files(data) };
        break;
      case "terminal.place_pane":
        result = { type: "pane_placed", value: state.placeShell(data) };
        break;
      case "terminal.move_pane":
        result = { type: "task_trees", value: state.moveShell(data) };
        break;
      case "terminal.records":
      case "terminal.save_records":
        if (data.action === "terminal.save_records") {
          state.records.revision++;
          if (data.labels) {
            const row = state.records.finished.find((r) => r.pane_id === data.pane_id);
            if (row) row.labels = data.labels;
            if (state.workspace.panes.some((pane) => pane.id === data.pane_id)) state.records.labels[data.pane_id] = data.labels;
          }
          if (data.remove) state.records.finished = state.records.finished.filter((r) => r.pane_id !== data.pane_id);
          if (data.kept != null) state.records.finished.find((r) => r.pane_id === data.pane_id).kept = data.kept;
        }
        result = { type: "records", value: state.records };
        break;
      case "terminal.task_trees":
      case "terminal.save_task_trees":
        if (data.layout) {
          if (state.tasks.revision !== data.layout.tasks.revision) {
            send({ error: { code: "invalid_request", message: "Terminal tasks changed." } }, 400);
            return;
          }
          state.tasks = { ...data.layout.tasks, revision: state.tasks.revision + 1 };
          state.trees = data.layout.trees;
        }
        result = { type: "task_trees", value: { tasks: state.tasks, trees: state.trees } };
        break;
      case "terminal.tasks":
        if (state.tasksError) {
          send({ error: { code: "unavailable", message: "Unavailable" } }, 503);
          return;
        }
        result = { type: "tasks", value: state.destinationTasks?.[data.workspace_id] ?? state.tasks };
        break;
      case "terminal.save_tasks":
        if (state.tasks.revision !== data.tasks.revision) {
          send({ error: { code: "invalid_request", message: "Terminal tasks changed." } }, 400);
          return;
        }
        state.tasks = { ...data.tasks, revision: data.tasks.revision + 1 };
        result = { type: "tasks", value: state.tasks };
        break;
      case "terminal.new_shell": result = addPane(spawnedPane, "agent", data); break;
      case "terminal.spawn": result = addPane(spawnedPane, data.role, data); break;
      case "terminal.replace_agent":
        state.workspace.panes = state.workspace.panes.filter(({ id }) => id !== data.old_pane_id);
        result = addPane(replacementPane, "agent", data);
        break;
      case "terminal.preview_image": result = rpc("ImagePreview", { width: 1, height: 1, rgba: [17, 93, 185, 255] }); break;
      case "terminal.take_resize_ownership":
        state.owner = call.session_id;
        result = { type: "resize_owner", value: { owner: state.owner } };
        break;
      case "terminal.search":
        if (state.tallTerminal) {
          const { scrollback, match } = state.tallTerminal;
          result = rpc("SearchMatches", { pane_id: data.pane_id, total_scrollback: scrollback,
            matches: [{ abs_row: match, start_col: 0, end_col: 6 }] });
          break;
        }
        result = rpc("SearchMatches", { pane_id: fixture.pane, total_scrollback: 12, matches: [
          { abs_row: 3, start_col: 0, end_col: 7 }, { abs_row: 13, start_col: 0, end_col: 7 },
        ] });
        break;
      case "terminal.scrollback":
        if (state.copyHistory) {
          const rows = [...state.copyHistory, ...state.copyRows];
          const end = rows.length - data.offset_from_bottom;
          result = rpc("ScrollbackRows", {
            pane_id: data.pane_id, total_scrollback: state.copyHistory.length,
            rows: rows.slice(Math.max(0, end - Math.min(data.count, 4)), end),
          });
          break;
        }
        if (state.historyPageWindow) {
          if (!Number.isInteger(data.offset_from_bottom)) {
            send({ error: { code: "invalid_request", message: "Scrollback offset must be an integer." } }, 400);
            return;
          }
          const { rows, scrollback, maxRows } = state.historyPageWindow;
          const count = Math.min(data.count, maxRows);
          const total = scrollback + rows;
          const oldest = total - count;
          const offset = Math.min(data.offset_from_bottom, oldest);
          const end = total - offset;
          result = rpc("ScrollbackRows", {
            pane_id: data.pane_id, total_scrollback: scrollback,
            rows: numberedRows(end - count, end),
            page: {
              offset_from_bottom: offset, oldest_offset: oldest,
              older_offset: Math.min(oldest, offset + count), newer_offset: Math.max(0, offset - count),
            },
          });
          break;
        }
        if (state.anchoredHistory) {
          result = rpc("ScrollbackRows", { pane_id: data.pane_id, total_scrollback: 114,
            rows: numberedRows(92, 96) });
          break;
        }
        if (state.tallTerminal) {
          const { rows, scrollback } = state.tallTerminal;
          const limit = scrollback + Math.max(0, rows - data.count);
          const end = scrollback + rows - Math.min(data.offset_from_bottom, limit);
          result = rpc("ScrollbackRows", { pane_id: data.pane_id, total_scrollback: scrollback,
            rows: numberedRows(Math.max(0, end - data.count), end) });
          break;
        }
        result = rpc("ScrollbackRows", {
          pane_id: fixture.pane, total_scrollback: 12,
          rows: [row("Earlier row", 0, 3), row("Older output", 1, 4), row("", 2, 5), row("", 3, 6)],
        });
        break;
      case "terminal.scrollback_at": {
        if (state.anchoredHistory.copy) {
          const rows = [...state.copyHistory, ...state.copyRows];
          const end = rows.findIndex((row) => row.abs_row === data.abs_row) + 1;
          result = rpc("ScrollbackAt", {
            pane_id: data.pane_id, history_generation: 0, total_scrollback: state.copyHistory.length,
            rows: rows.slice(Math.max(0, end - 4), end), offset_from_bottom: rows.length - end,
          });
          break;
        }
        const { target, missing, live, movesToHistory, page } = state.anchoredHistory;
        const found = data.abs_row === target && data.history_generation === 0 && !missing;
        if (found && live) {
          state.tallTerminal.liveTarget = movesToHistory ? target + 1 : target;
          if (movesToHistory) state.anchoredHistory.live = false;
        }
        result = rpc("ScrollbackAt", { pane_id: data.pane_id, history_generation: 0, total_scrollback: 114,
          offset_from_bottom: found ? live ? 0 : 3 : null,
          rows: !found ? [] : page ? [row("Needle", 0, target), row("Row 114", 1, 114)] :
            [row("Row 112", 0, 112), row("Row 113", 1, 113), row("Needle", 2, target), row("Row 114", 3, 114)],
          page: found ? page : undefined,
        });
        break;
      }
      case "terminal.failure_trace":
        result = rpc("FailureTrace", {
          pane_id: secondPane, command: "run-check", exit_code: 4, cwd: state.workspace.root_dir,
          output: "Expected marker was absent", captured_at_ms: 1, git_branch: "main",
          git_diff_stat: null,
        });
        break;
      case "terminal.forward_failure": result = { type: "forwarded", value: { exit_code: 4 } }; break;
      case "setup.install": result = addPane(installerPane, "runner", data); break;
      case "setup.launch_runner": result = addPane(secondPane, "runner", data); break;
      case "setup.launch_assignment": result = addPane(spawnedPane, data.expected.role, data, data.expected.name); break;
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
      case "terminal.paste_image":
      case "terminal.resize": result = { type: "rpc", value: "Ok" }; break;
      default: send({ error: { code: "invalid_request", message: data.action + " is unsupported in this fixture" } }, 400); return;
    }
    if (state.beforeActionReply) await state.beforeActionReply(data);
    send({ result, cursor: state.daemonCursor ?? fixture.cursor });
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  let browser;
  let page;
  t.after(async () => {
    try {
      // Polling routes can still hold requests when the test ends.
      await page?.unrouteAll({ behavior: "ignoreErrors" });
    } finally {
      try {
        await browser?.close();
      } finally {
        server.close();
      }
    }
  });
  browser = await chromium.launch({ executablePath: process.env.DAEDALUS_CHROMIUM, headless: true, ...launchOptions });
  page = await browser.newPage({ viewport: { width: 320, height: 720 }, deviceScaleFactor, hasTouch });
  page.setDefaultTimeout(3000);
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await configurePage?.(page, state);
  await page.goto("http://127.0.0.1:" + server.address().port + "/#" + token, { timeout: 10000 });
  return { page, calls, state, errors };
}


async function poll(fn) {
  for (let i = 0; i < 100 && !fn(); i++) await new Promise((resolve) => setTimeout(resolve, 30));
  assert(fn());
}


async function afterBrowserReply(page, response) {
  await response.finished();
  await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
}

// Refresh board: the header's button, or its "More actions" item where a narrow board moved it.
async function clickRefresh(board) {
  const button = board.locator("#reload-board");
  if (await button.isVisible()) return button.click();
  await board.locator("#board-more-actions-button").click();
  await board.getByRole("menuitem", { name: "Refresh board", exact: true }).click();
}

module.exports = {
  afterBrowserReply, assets, clickRefresh, delta, emptyAgentBoard, fixture, fixtureAgentOutput, inspection,
  installerPane, mutates, poll, recordFixtureActivity, replacementPane, reviewedTemplateToml, row,
  rpc, secondPane, setupRecipes, snapshot, spawnedPane, start, templateToml, userWorkspace, uuid,
};
