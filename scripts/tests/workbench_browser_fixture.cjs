const assert = require("node:assert/strict");
const { createServer } = require("node:http");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const { test } = require("node:test");
const { chromium } = require(process.env.DAEDALUS_PLAYWRIGHT_MODULE || "playwright");
const { screenshotPath } = require("./docs-screenshot.cjs");
const fixture = require("./fixtures/workbench-actions-v2.json");
const { board_destination_baseline: boardBaseline } = require("./fixtures/workbench-ux-scenarios.json");
const { agentBoardReply, emptyAgentBoard } = require("./fixtures/agent-board.cjs");

const assets = join(__dirname, "../../crates/daedalusd/src/server/web");
// Publish live bindings only when the fixture serves the modules.
const moduleProbes = {
  "/workbench.js": [
    "activeWorkspace", "announce", "chooseWorkspace", "daemonEpoch", "eventCursor", "pollTerminal",
    "refreshAll", "refreshEvents", "refreshWorkspace", "resizeOwnedTerminal", "scheduleResize", "screen",
    "setPane", "setWorkspaceRail", "showDialog", "showTerminalRow", "stateFlight", "swapDialog", "terminal", "workspaceId",
  ],
  "/workbench-ui.js": ["byId"],
  "/workbench-settings.js": ["recordSettings", "refreshLibrary", "refreshWorkspaceSurface"],
  "/workbench-split-layout.js": ["renderSplitLayout"],
  "/workbench-agent-board.js": ["boardView", "refreshBoard"],
};
const probeModule = Object.keys(moduleProbes).flatMap((path, index) => [
  `import { fixtureProbe as probe${index} } from "${path}";`,
  `Object.defineProperties(window, Object.getOwnPropertyDescriptors(probe${index}));`,
]).join("\n");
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
    const asset = {
      "/": ["index.html", "text/html"], "/workbench.css": ["workbench.css", "text/css"],
      "/workbench-agent-board.css": ["workbench-agent-board.css", "text/css"],
      "/daedalus.png": ["../../../../../packaging/daedalus.png", "image/png"],
      "/favicon.svg": ["../../../../../packaging/daedalus.svg", "image/svg+xml"],
      "/workbench-entry.js": ["workbench-entry.js", "text/javascript"],
      "/workbench-ui.js": ["workbench-ui.js", "text/javascript"],
      "/workbench.js": ["workbench.js", "text/javascript"],
      "/workbench-terminal-input.js": ["workbench-terminal-input.js", "text/javascript"],
      "/workbench-setup.js": ["workbench-setup.js", "text/javascript"],
      "/workbench-split-layout.js": ["workbench-split-layout.js", "text/javascript"],
      "/workbench-widget-surfaces.js": ["workbench-widget-surfaces.js", "text/javascript"],
      "/workbench-settings.js": ["workbench-settings.js", "text/javascript"],
      "/workbench-coordination.js": ["workbench-coordination.js", "text/javascript"],
      "/workbench-client-local.js": ["workbench-client-local.js", "text/javascript"],
      "/workbench-icons/tasks.svg": ["../../../../../assets/workbench-icons/tasks.svg", "image/svg+xml"],
      "/workbench-icons/participants.svg": ["../../../../../assets/workbench-icons/participants.svg", "image/svg+xml"],
      "/workbench-icons/inbox.svg": ["../../../../../assets/workbench-icons/inbox.svg", "image/svg+xml"],
      "/workbench-icons/activity.svg": ["../../../../../assets/workbench-icons/activity.svg", "image/svg+xml"],
      "/workbench-icons/command-search.svg": ["../../../../../assets/workbench-icons/command-search.svg", "image/svg+xml"],
      "/workbench-icons/split.svg": ["../../../../../assets/workbench-icons/split.svg", "image/svg+xml"],
      "/workbench-icons/forward.svg": ["../../../../../assets/workbench-icons/forward.svg", "image/svg+xml"],
      "/workbench-icons/focus.svg": ["../../../../../assets/workbench-icons/focus.svg", "image/svg+xml"],
      "/workbench-icons/board.svg": ["../../../../../assets/workbench-icons/board.svg", "image/svg+xml"],
      "/workbench-icons/sun.svg": ["../../../../../assets/workbench-icons/sun.svg", "image/svg+xml"],
      "/workbench-icons/moon.svg": ["../../../../../assets/workbench-icons/moon.svg", "image/svg+xml"],
      "/workbench-icons/settings.svg": ["../../../../../assets/workbench-icons/settings.svg", "image/svg+xml"],
      "/workbench-icons/folder.svg": ["../../../../../assets/workbench-icons/folder.svg", "image/svg+xml"],
      "/workbench-icons/branch.svg": ["../../../../../assets/workbench-icons/branch.svg", "image/svg+xml"],
      "/workbench-icons/add.svg": ["../../../../../assets/workbench-icons/add.svg", "image/svg+xml"],
      "/workbench-icons/launch.svg": ["../../../../../assets/workbench-icons/launch.svg", "image/svg+xml"],
      "/workbench-icons/close.svg": ["../../../../../assets/workbench-icons/close.svg", "image/svg+xml"],
      "/workbench-icons/check.svg": ["../../../../../assets/workbench-icons/check.svg", "image/svg+xml"],
      "/workbench-icons/save.svg": ["../../../../../assets/workbench-icons/save.svg", "image/svg+xml"],
      "/workbench-icons/refresh.svg": ["../../../../../assets/workbench-icons/refresh.svg", "image/svg+xml"],
      "/workbench-icons/output.svg": ["../../../../../assets/workbench-icons/output.svg", "image/svg+xml"],
      "/workbench-icons/history.svg": ["../../../../../assets/workbench-icons/history.svg", "image/svg+xml"],
      "/workbench-icons/clipboard.svg": ["../../../../../assets/workbench-icons/clipboard.svg", "image/svg+xml"],
      "/workbench-icons/copy.svg": ["../../../../../assets/workbench-icons/copy.svg", "image/svg+xml"],
      "/workbench-icons/edit.svg": ["../../../../../assets/workbench-icons/edit.svg", "image/svg+xml"],
      "/workbench-icons/pin.svg": ["../../../../../assets/workbench-icons/pin.svg", "image/svg+xml"],
      "/workbench-icons/image.svg": ["../../../../../assets/workbench-icons/image.svg", "image/svg+xml"],
      "/workbench-icons/sharing.svg": ["../../../../../assets/workbench-icons/sharing.svg", "image/svg+xml"],
      "/workbench-icons/warning.svg": ["../../../../../assets/workbench-icons/warning.svg", "image/svg+xml"],
      "/workbench-icons/terminal-actions.svg": ["../../../../../assets/workbench-icons/terminal-actions.svg", "image/svg+xml"],
      "/workbench-icons/agent-claude.svg": ["../../../../../assets/workbench-icons/agent-claude.svg", "image/svg+xml"],
      "/workbench-icons/agent-codex.svg": ["../../../../../assets/workbench-icons/agent-codex.svg", "image/svg+xml"],
      "/workbench-icons/agent-agy.svg": ["../../../../../assets/workbench-icons/agent-agy.svg", "image/svg+xml"],
      "/workbench-icons/agent-shell.svg": ["../../../../../assets/workbench-icons/agent-shell.svg", "image/svg+xml"],
      "/workbench-icons/search.svg": ["../../../../../assets/workbench-icons/search.svg", "image/svg+xml"],
      "/workbench-icons/chevron-up.svg": ["../../../../../assets/workbench-icons/chevron-up.svg", "image/svg+xml"],
      "/workbench-icons/chevron-down.svg": ["../../../../../assets/workbench-icons/chevron-down.svg", "image/svg+xml"],
      "/workbench-icons/chevron-left.svg": ["../../../../../assets/workbench-icons/chevron-left.svg", "image/svg+xml"],
      "/workbench-icons/chevron-right.svg": ["../../../../../assets/workbench-icons/chevron-right.svg", "image/svg+xml"],
      "/workbench-agent-board.js": ["workbench-agent-board.js", "text/javascript"],
      "/workbench-agent-plans.js": ["workbench-agent-plans.js", "text/javascript"],
    }[path];
    if (exposeBindings && path === "/fixture-probes.js") {
      response.writeHead(200, { "Content-Type": "text/javascript" });
      response.end(probeModule);
      return;
    }
    if (asset) {
      response.writeHead(200, {
        "Content-Type": asset[1],
        "Content-Security-Policy": "default-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'",
      });
      const source = readFileSync(join(assets, asset[0]));
      if (exposeBindings && path === "/") {
        response.end(source.toString().replace("</head>",
          '<script type="module" src="/fixture-probes.js"></script></head>'));
      } else if (exposeBindings && Object.hasOwn(moduleProbes, path)) {
        const accessors = moduleProbes[path].map((name) => `get ${name}() { return ${name}; }`);
        response.end(source.toString() + `\nexport const fixtureProbe = { ${accessors.join(", ")} };\n`);
      } else {
        response.end(source);
      }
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
      const actions = [];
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
    if (data.action.startsWith("agent.") && !data.action.startsWith("agent.plan.")) {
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
      send({ result, cursor: fixture.cursor });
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
        result = rpc("WidgetResult", { label: "Checks passing", level: "ok", details: [["Branch", "main"]] });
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
          state.plans.write_holds = [];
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
          const { rows, scrollback } = state.tallTerminal;
          if (data.after == null) value.snapshot = {
            ...snapshot, pane_id: data.pane_id, rows, scrollback_len: scrollback,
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
        if (state.replace) value.snapshot = { ...activeSnapshot, seq: 20, rows_data: [row("Recovered snapshot", 0, 12), ...snapshot.rows_data.slice(1)] };
        else if (data.after == null && !state.snapshotFallback) value.snapshot = activeSnapshot;
        else if (state.sendDelta && data.after === snapshot.seq) value.deltas = [{ ...delta, terminal_modes: terminalModes }];
        result = { type: "terminal", value };
        break;
      }
      case "terminal.snapshot":
        state.snapshotFallback = false;
        result = rpc("Snapshot", {
          ...snapshot, pane_id: data.pane_id, rows_data: [row("Fallback snapshot", 0, 12), ...snapshot.rows_data.slice(1)],
        });
        break;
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
        const { target, missing, live, movesToHistory } = state.anchoredHistory;
        const found = data.abs_row === target && data.history_generation === 0 && !missing;
        if (found && live) {
          state.tallTerminal.liveTarget = movesToHistory ? target + 1 : target;
          if (movesToHistory) state.anchoredHistory.live = false;
        }
        result = rpc("ScrollbackAt", { pane_id: data.pane_id, history_generation: 0, total_scrollback: 114,
          offset_from_bottom: found ? live ? 0 : 3 : null,
          rows: found ? [row("Row 112", 0, 112), row("Row 113", 1, 113), row("Needle", 2, target), row("Row 114", 3, 114)] : [],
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
  await page.goto("http://127.0.0.1:" + server.address().port + "/#" + token);
  return { page, calls, state, errors };
}

test("board_destination_baseline selects each supported destination and keeps its labels", async (t) => {
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    await page.setViewportSize(boardBaseline.viewport.compact);
    state.board.participants = boardBaseline.seed.participants.map((name, index) => ({
      name, pane: userWorkspace.panes[index].id, online: true,
    }));
    state.board.orchestrator = boardBaseline.seed.participants[0];
  }, { hasTouch: true });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByText("Orchestrator · " + boardBaseline.seed.participants[0] + " · Online", { exact: true }).waitFor();
  const nav = board.getByRole("navigation", { name: "Agent Board destinations" });
  assert.deepEqual(await nav.getByRole("button").allTextContents(), boardBaseline.expected.destinations);
  for (const name of boardBaseline.expected.destinations) {
    const destination = nav.getByRole("button", { name, exact: true });
    await destination.press("Enter");
    assert.equal(await destination.getAttribute("aria-current"), "true");
    await board.getByRole("region", { name, exact: true }).waitFor();
  }
  await poll(() => boardBaseline.expected.requiredReads.every((action) =>
    calls.some(({ request }) => request.action === action)));
});

test("the workbench starts from one module with private application bindings", async (t) => {
  const { page, errors } = await start(t, userWorkspace, undefined, { exposeBindings: false });
  await page.getByRole("heading", { name: userWorkspace.name }).waitFor();
  assert.deepEqual(await page.locator("script[src]").evaluateAll((scripts) =>
    scripts.map(({ type, src }) => [type, new URL(src).pathname])), [["module", "/workbench-entry.js"]]);
  assert.equal(await page.evaluate(() => typeof refreshAll), "undefined");
  assert.deepEqual(errors, []);
});

async function suppressBackgroundWorkspacePoll(page) {
  await page.addInitScript(() => {
    // Leave terminal polling active while a test reserves a workspace reply for preflight.
    const schedule = window.setInterval;
    window.setInterval = (callback, delay, ...args) =>
      delay === 1250 ? null : schedule(callback, delay, ...args);
  });
}

async function poll(fn) {
  for (let i = 0; i < 100 && !fn(); i++) await new Promise((resolve) => setTimeout(resolve, 30));
  assert(fn());
}

test("Workbench scrollbars share the desktop thumb and track in both themes", async (t) => {
  const { page } = await start(t);
  await page.locator(".terminal-viewport").first().waitFor();
  for (const theme of ["dark", "light"]) {
    const styles = await page.evaluate((theme) => {
      document.documentElement.dataset.theme = theme;
      const sample = document.createElement("span");
      sample.style.color = "var(--scrollbar-thumb)";
      sample.style.backgroundColor = "var(--scrollbar-track)";
      document.body.append(sample);
      const expected = getComputedStyle(sample);
      const surfaces = ["html", ".terminal-viewport", "#settings-content", "#board-destinations", "#widget-action-result"];
      const actual = surfaces.map((selector) => {
        const element = document.querySelector(selector);
        const sizing = getComputedStyle(element, "::-webkit-scrollbar");
        const track = getComputedStyle(element, "::-webkit-scrollbar-track");
        const thumb = getComputedStyle(element, "::-webkit-scrollbar-thumb");
        return [sizing.width, track.backgroundColor, thumb.backgroundColor, thumb.borderRadius];
      });
      return { expected: ["10px", expected.backgroundColor, expected.color, "6px"], actual };
    }, theme);
    for (const style of styles.actual) assert.deepEqual(style, styles.expected, theme);
  }
});

test("Workbench utilities share icons and keep keyboard labels and actions", async (t) => {
  const { page, errors } = await start(t, userWorkspace, (page) => page.emulateMedia({ colorScheme: "dark" }));
  const utility = (name) => page.getByRole("button", { name, exact: true });
  const assertIcon = async (control, icon) => {
    const mask = await control.evaluate((node) => getComputedStyle(node, "::before").maskImage);
    assert(mask.includes(`/workbench-icons/${icon}.svg`));
  };
  const tooltip = async (control) => page.locator("#" + await control.getAttribute("aria-labelledby"));

  await page.getByRole("button", { name: "Split terminals", exact: true }).waitFor();
  assert.deepEqual(await page.locator(".workbench-utilities button").evaluateAll((buttons) => buttons.map((node) => node.id)),
    ["open-commands", "toggle-split", "theme", "open-settings"]);
  assert.deepEqual(await page.locator("#workspace-views button").evaluateAll((buttons) => buttons.map((node) => node.id)),
    ["back-to-terminals", "open-board"]);

  const command = utility("Search commands");
  assert.equal(await page.locator("#open-commands").getAttribute("aria-keyshortcuts"), "Control+K Meta+K");
  await assertIcon(command, "command-search");
  assert.equal(await command.innerText(), "");
  const commandTooltip = await tooltip(command);
  assert(!(await commandTooltip.isVisible()));
  await command.hover();
  await commandTooltip.waitFor();
  await commandTooltip.hover();
  assert(await commandTooltip.isVisible());
  await page.keyboard.press("Escape");
  await commandTooltip.waitFor({ state: "hidden" });
  await page.mouse.move(0, 0);
  await page.keyboard.press("Tab");
  await page.keyboard.press("Tab");
  assert(await page.locator("#back-to-terminals").evaluate((node) => node === document.activeElement));
  await page.keyboard.press("Tab");
  assert(await page.locator("#open-board").evaluate((node) => node === document.activeElement));
  await page.keyboard.press("Tab");
  assert(await command.evaluate((node) => {
    const style = getComputedStyle(node);
    const surface = getComputedStyle(node, "::after");
    return node === document.activeElement && node.matches(":focus-visible") &&
      style.outlineStyle === "none" && style.boxShadow === "none" &&
      surface.height === "29px" && surface.boxShadow.includes("0px -2px");
  }));
  await page.emulateMedia({ forcedColors: "active" });
  assert(await command.evaluate((node) => {
    const style = getComputedStyle(node);
    const surface = getComputedStyle(node, "::after");
    return style.outlineStyle === "none" && style.borderBlockEndWidth === "0px" &&
      surface.borderBlockEndWidth === "2px" && surface.borderBlockStartWidth === "0px";
  }));
  await page.emulateMedia({ forcedColors: "none" });
  await commandTooltip.waitFor();
  await page.keyboard.press("Enter");
  const palette = page.getByRole("dialog", { name: "Command palette" });
  await palette.waitFor();
  assert.equal(await palette.evaluate((node) => node.offsetWidth), 296);
  await palette.getByRole("searchbox", { name: "Search commands" }).fill("No matching command");
  await page.keyboard.press("Escape");
  await palette.waitFor({ state: "hidden" });
  assert(await command.evaluate((node) => node === document.activeElement));

  const light = utility("Switch to light theme");
  await assertIcon(light, "sun");
  await light.press("Space");
  const dark = utility("Switch to dark theme");
  await assertIcon(dark, "moon");
  assert.equal(await page.locator("html").getAttribute("data-theme"), "light");
  await dark.press("Enter");
  assert.equal(await page.locator("html").getAttribute("data-theme"), "dark");

  const split = utility("Split terminals");
  await assertIcon(split, "split");
  await split.press("Enter");
  const focus = utility("Focus terminal");
  await assertIcon(focus, "focus");
  assert(await page.getByRole("complementary", { name: "Other terminals" }).isVisible());
  const terminal = page.getByRole("textbox", { name: "Interactive terminal" });
  const focusStyle = () => page.locator(".terminal-header").evaluate((node) => {
    const indicator = getComputedStyle(node, "::before");
    const viewport = getComputedStyle(document.getElementById("terminal-viewport"));
    return { marker: indicator.opacity, height: parseFloat(indicator.height), viewportOutline: viewport.outlineStyle };
  });
  await terminal.focus();
  assert.equal((await focusStyle()).marker, "1");
  await focus.press("Space");
  assert(await split.isVisible());
  assert.equal((await focusStyle()).marker, "0");
  await terminal.focus();
  const focused = await focusStyle();
  assert.equal(focused.marker, "0");
  assert(focused.height >= 12 && focused.height <= 32);
  assert.equal(focused.viewportOutline, "none");
  const currentTab = page.locator('#terminals button[aria-current="true"]');
  assert.equal(await currentTab.evaluate((node) => getComputedStyle(node.parentElement, "::after").height), "2px");

  const settings = utility("Workspace settings");
  await page.setViewportSize({ width: 1440, height: 900 });
  await assertIcon(settings, "settings");
  await settings.press("Enter");
  const dialog = page.getByRole("dialog", { name: "Workspace settings" });
  await dialog.waitFor();
  assert.deepEqual(await dialog.evaluate((node) => ({
    width: node.offsetWidth,
    height: node.offsetHeight,
    rail: node.querySelector("nav").offsetWidth,
  })), { width: 940, height: 710, rail: 186 });
  await dialog.getByRole("button", { name: "Workspace", exact: true }).click();
  const save = dialog.getByRole("button", { name: "Save shared settings" });
  await save.waitFor();
  assert(await save.evaluate((node) => node.form?.id === "shared-settings-form" &&
    !document.getElementById("settings-content").contains(node)));
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  assert(await settings.evaluate((node) => node === document.activeElement));

  const board = utility("Agent Board");
  assert.equal(await board.innerText(), "Agent Board");
  await assertIcon(board, "board");
  await board.press("Enter");
  const boardRegion = page.getByRole("region", { name: "Agent Board", exact: true });
  await boardRegion.waitFor();
  await page.locator("#workspace-views").getByRole("button", { name: "Terminals", exact: true }).press("Enter");
  assert(await terminal.evaluate((node) => node === document.activeElement));
  assert.equal(await currentTab.evaluate((node) => getComputedStyle(node.parentElement, "::after").height), "2px");
  await command.hover();
  await commandTooltip.waitFor();
  await page.keyboard.press("Escape");
  await commandTooltip.waitFor({ state: "hidden" });
  assert(await terminal.evaluate((node) => node === document.activeElement));

  for (const width of [320, 800, 1440]) {
    await page.setViewportSize({ width, height: 900 });
    if (width === 320) {
      const controls = await page.locator(".workbench-utilities button").evaluateAll((buttons) =>
        buttons.map((node) => {
          const rect = node.getBoundingClientRect();
          return [rect.y, rect.width, rect.height];
        }));
      assert(controls.every(([y, w, h]) => y === controls[0][0] && w >= 44 && h >= 44));
    }
    for (const control of [command, light, split, settings]) {
      await control.hover();
      const notice = await (await tooltip(control)).boundingBox();
      assert(notice && notice.x >= 0 && notice.x + notice.width <= width);
    }
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  }
  await page.setViewportSize({ width: 320, height: 220 });
  await settings.focus();
  const viewport = page.locator("#terminal-viewport");
  await viewport.evaluate((node) => window.scrollBy(0, node.getBoundingClientRect().top + 12));
  const header = await page.locator(".terminal-header").boundingBox();
  assert(header.y + header.height <= 0);
  const scrolled = await viewport.boundingBox();
  assert(scrolled.y <= 0 && scrolled.y + scrolled.height > 32);
  await page.mouse.click(scrolled.x + 32, 32);
  assert(await terminal.evaluate((node) => node === document.activeElement));
  assert.equal((await viewport.boundingBox()).y, scrolled.y);
  const assertLeadingEdge = async () => {
    const edge = await viewport.evaluate((node) => {
      const style = getComputedStyle(node);
      const header = getComputedStyle(document.querySelector(".terminal-header"), "::before");
      return [style.borderInlineStartWidth, style.borderInlineStartColor, header.backgroundColor];
    });
    assert.equal(edge[0], "1px");
    assert.equal(edge[1], edge[2]);
  };
  await assertLeadingEdge();
  await page.emulateMedia({ forcedColors: "active" });
  await assertLeadingEdge();
  assert.equal(await command.evaluate((node) => getComputedStyle(node, "::before").forcedColorAdjust), "none");
  assert.deepEqual(errors, []);
});

test("utility tooltips leave the narrow workspace view tabs visible and tappable", async (t) => {
  const { page } = await start(t, userWorkspace, undefined, { hasTouch: true });
  const settings = page.getByRole("button", { name: "Workspace settings", exact: true });
  const tooltip = page.locator("#settings-tooltip");
  const command = page.getByRole("button", { name: "Search commands", exact: true });
  const commandTooltip = page.locator("#commands-tooltip");
  const views = page.getByRole("navigation", { name: "Workspace views" });
  const board = views.getByRole("button", { name: "Agent Board", exact: true });
  const terminals = views.getByRole("button", { name: "Terminals", exact: true });
  for (const width of [320, 420, 520]) {
    await page.setViewportSize({ width, height: 640 });
    await settings.press("Enter");
    const dialog = page.getByRole("dialog", { name: "Workspace settings" });
    await dialog.waitFor();
    await page.keyboard.press("Escape");
    await dialog.waitFor({ state: "hidden" });
    await tooltip.waitFor();
    const [label, tabs] = await Promise.all([tooltip.boundingBox(), views.boundingBox()]);
    assert(label.y >= tabs.y + tabs.height || label.x >= tabs.x + tabs.width, JSON.stringify({ width, label, tabs }));
    await command.hover();
    assert(await tooltip.isHidden());
    const [trigger, commandLabel] = await Promise.all([command.boundingBox(), commandTooltip.boundingBox()]);
    const gap = (trigger.y + trigger.height + commandLabel.y) / 2;
    await page.mouse.move(trigger.x + trigger.width / 2, gap, { steps: 4 });
    await page.mouse.move(commandLabel.x + commandLabel.width / 2, gap, { steps: 8 });
    await commandTooltip.hover();
    assert(await tooltip.isHidden());
    await page.mouse.move(0, 0);
    await tooltip.waitFor();
    await board.tap();
    await page.getByRole("region", { name: "Agent Board", exact: true }).waitFor();
    await terminals.tap();
  }
});

test("live session names reach tabs, split panes and recipient options without losing focus", async (t) => {
  const [agent, runner] = userWorkspace.panes;
  const longName = "Deployment acceptance " + "x".repeat(150);
  const workspace = { ...userWorkspace, panes: [
    { ...agent, session_name: "Release editor" },
    { ...runner, session_name: longName, status: "busy" },
  ] };
  const { page, state } = await start(t, workspace);
  const agentTab = page.getByTestId("terminal-" + agent.id);
  const runnerTab = page.getByTestId("terminal-" + runner.id);
  await agentTab.getByText("Release editor", { exact: true }).waitFor();
  assert.equal(await runnerTab.textContent(), longName);
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await agentTab.press("Control+k");
  const commands = page.getByRole("dialog", { name: "Command palette", exact: true });
  await commands.waitFor();
  const original = await agentTab.elementHandle();
  state.workspace = { ...workspace, panes: [{ ...workspace.panes[0], session_name: "Release author" }, workspace.panes[1]] };
  await page.evaluate(() => refreshWorkspace(true));
  assert(await original.evaluate((node) => node.isConnected && node.textContent === "Release author"));
  await page.keyboard.press("Escape");
  await commands.waitFor({ state: "hidden" });
  await page.waitForFunction((id) => document.activeElement?.dataset.id === id, agent.id);
  assert.equal(await agentTab.getAttribute("aria-current"), "true");
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  const split = page.getByRole("region", { name: longName + " terminal", exact: true });
  await split.getByRole("button", { name: "Focus " + longName + " terminal", exact: true }).waitFor();
  assert.equal(await split.locator(".split-pane-status").textContent(), "· Running");
  await runnerTab.click();
  await page.getByRole("button", { name: "Terminal actions", exact: true }).click();
  await page.getByRole("button", { name: "Inspect runner failure", exact: true }).click();
  const recipient = page.getByLabel("Send to agent");
  await page.getByText("Expected marker was absent").waitFor();
  assert.equal(await recipient.inputValue(), agent.id);
  assert.equal(await recipient.locator("option:checked").textContent(), "Release author");
  await page.keyboard.press("Escape");
  state.workspace.panes[1] = { ...state.workspace.panes[1], status: { exited: { code: 4 } } };
  await page.setViewportSize({ width: 320, height: 720 });
  await page.evaluate(() => refreshWorkspace(true));
  await runnerTab.getByText("Exited 4 ·", { exact: true }).waitFor();
  assert.equal(await runnerTab.textContent(), "Exited 4 · " + longName);
  assert.equal(await runnerTab.getAttribute("data-exit"), "failed");
  assert(await runnerTab.locator(".terminal-tab-name").evaluate((name) =>
    name.clientWidth >= 64 && name.closest("button").offsetHeight >= 44));
  assert.match(await runnerTab.getAttribute("title"), /Exited 4/);
  await page.getByRole("button", { name: "Focus terminal", exact: true }).click();
  assert(await runnerTab.locator(".terminal-tab-name").evaluate((name) =>
    name.clientWidth >= 64 && name.closest("button").offsetHeight >= 44));
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));

  state.workspace.panes[1] = { ...state.workspace.panes[1], status: { exited: { code: null } }, last_exit_code: 7 };
  await page.evaluate(() => refreshWorkspace(true));
  await runnerTab.getByText("Exited ·", { exact: true }).waitFor();
  assert.equal(await runnerTab.getAttribute("data-exit"), null);
});

test("Service and Runner tabs follow live process status in Focus and Split", async (t) => {
  const [agent, runner] = userWorkspace.panes;
  const service = { ...runner, id: spawnedPane, role: "service", status: "busy" };
  const workspace = { ...userWorkspace, panes: [agent, { ...runner, session_name: "R" }, service] };
  const { page, state } = await start(t, workspace);
  const tab = page.getByTestId("terminal-" + runner.id);
  const serviceTab = page.getByTestId("terminal-" + service.id);
  const indicator = (button) => button.evaluate((node) => getComputedStyle(node, "::before").backgroundColor);
  const color = (value) => page.evaluate((value) => {
    const swatch = document.createElement("span");
    swatch.style.color = value;
    document.body.append(swatch);
    const resolved = getComputedStyle(swatch).color;
    swatch.remove();
    return resolved;
  }, value);
  const idle = "color-mix(in srgb, var(--success) 75%, black)";
  await tab.waitFor();
  assert.equal(await indicator(tab), await color(idle));
  assert.equal(await indicator(serviceTab), await color("var(--warning)"));
  for (const processTab of [tab, serviceTab]) {
    assert.equal(await processTab.evaluate((node) => getComputedStyle(node, "::before").marginInlineEnd), "8px");
  }
  assert.equal(await tab.getAttribute("aria-description"), "Idle");

  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  const passive = page.getByRole("button", { name: "Focus R terminal", exact: true });
  await passive.waitFor();
  assert((await tab.boundingBox()).width >= 44);
  await tab.focus();
  const original = await tab.elementHandle();
  const scroll = () => page.locator("#terminals").evaluate((node) => node.scrollLeft);
  const before = await scroll();
  for (const [status, description, ink] of [
    ["starting", "Starting", "var(--accent)"],
    ["busy", "Busy", "var(--warning)"],
    ["idle", "Idle", idle],
  ]) {
    state.workspace.panes[1] = { ...state.workspace.panes[1], status };
    await page.evaluate(() => refreshWorkspace(true));
    assert.equal(await indicator(tab), await color(ink));
    assert.equal(await indicator(passive), await indicator(tab));
    assert.equal(await tab.getAttribute("aria-description"), description);
    assert(await original.evaluate((node) => node.isConnected && node === document.activeElement));
    assert.equal(await scroll(), before);
  }

  state.workspace.panes[1] = { ...state.workspace.panes[1], status: { exited: { code: 4 } } };
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await indicator(tab), await color("var(--muted)"));
  assert.equal(await tab.getAttribute("aria-description"), null);
  await tab.press("Enter");
  await page.getByRole("button", { name: "Focus terminal", exact: true }).click();
  assert.equal(await tab.getAttribute("aria-current"), "true");
  assert.equal(await tab.evaluate((node) => getComputedStyle(node).color), await color("var(--danger)"));
  await page.emulateMedia({ forcedColors: "active" });
  assert.equal(await indicator(tab), await color("ButtonText"));
});

test("Agent tab attention survives pane switches and clears on a visible visit", async (t) => {
  const agent = { ...userWorkspace.panes[0], launch_preset: "codex", tab_activity: { attention_seq: 4, working_frame: "◐" } };
  const other = { ...agent, id: spawnedPane, launch_preset: "claude",
    tab_activity: { attention_seq: 7, working_frame: null } };
  const { page, state } = await start(t, { ...userWorkspace, panes: [agent, other] });
  const codex = page.getByRole("button", { name: "Codex", exact: true });
  const claude = page.getByRole("button", { name: "Claude", exact: true });
  const marker = claude.locator(".terminal-tab-attention");
  const glyph = () => marker.evaluate((node) => getComputedStyle(node, "::before").content);
  const update = async (seq, working_frame) => {
    state.workspace.panes[1] = { ...other, tab_activity: { attention_seq: seq, working_frame } };
    await page.evaluate(() => refreshWorkspace(true));
  };
  await codex.waitFor();
  assert.equal(await codex.getAttribute("aria-description"), "Working");
  assert.equal(await claude.getAttribute("aria-description"), null);
  const original = await codex.elementHandle();
  await codex.focus();
  const idleTabWidth = (await claude.boundingBox()).width;
  await update(7, "⠋");
  assert.equal((await claude.boundingBox()).width, idleTabWidth);
  assert.equal(await claude.getAttribute("aria-description"), "Working");
  await page.emulateMedia({ reducedMotion: "reduce" });
  assert.equal(await glyph(), '"•"');
  await update(8, "⠹");
  assert.equal(await claude.getAttribute("aria-description"), "Unread notification");
  assert.equal(await glyph(), '"●"');
  const label = claude.locator(".terminal-tab-name");
  const [markBox, labelBox] = await Promise.all([marker.boundingBox(), label.boundingBox()]);
  assert(labelBox.x - (markBox.x + markBox.width) >= 4);
  assert(await original.evaluate((node) => document.activeElement === node));
  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  assert.equal(await claude.getAttribute("aria-description"), "Unread notification");
  await claude.press("Enter");
  assert.equal(await claude.getAttribute("aria-description"), "Working");
  await codex.press("Enter");
  await update(6, null);
  await update(8, null);
  assert.equal(await claude.getAttribute("aria-description"), null);

  await claude.press("Enter");
  await page.getByRole("button", { name: "Search commands", exact: true }).click();
  const palette = page.getByRole("dialog", { name: "Command palette" });
  await palette.waitFor();
  await update(9, null);
  assert.equal(await claude.getAttribute("aria-description"), "Unread notification");
  await page.keyboard.press("Escape");
  await palette.waitFor({ state: "hidden" });
  await page.waitForFunction((id) => !document.querySelector('[data-id="' + id + '"]').hasAttribute("aria-description"), spawnedPane);

  await codex.press("Enter");
  await update(10, null);
  assert.equal(await claude.getAttribute("aria-description"), "Unread notification");
  state.daemonCursor = { ...fixture.cursor, epoch: "77777777-7777-4777-8777-777777777777" };
  await update(1, null);
  assert.equal(await claude.getAttribute("aria-description"), null);
  await update(2, null);
  assert.equal(await claude.getAttribute("aria-description"), "Unread notification");
});

test("terminal tabs use native preset names and numbering without application artwork", async (t) => {
  const agent = userWorkspace.panes[0];
  const runner = userWorkspace.panes[1];
  const panes = [
    { ...agent, launch_preset: " CLAUDE ", session_name: "Release editor" },
    { ...agent, launch_preset: "claude" },
    { ...agent, launch_preset: "codex" },
    { ...agent, launch_preset: "agy" },
    { ...agent, launch_preset: "shell", session_name: "   " },
    { ...agent, launch_preset: "Custom launcher" },
    { ...runner, launch_preset: "cargo-test" },
    { ...runner, launch_preset: "cargo-check" },
  ].map((pane, index) => ({ ...pane, id: "00000000-0000-4000-8000-" + (index + 1).toString().padStart(12, "0") }));
  const { page } = await start(t, { ...userWorkspace, panes });
  await page.setViewportSize({ width: 1440, height: 900 });
  const tabs = panes.map(({ id }) => page.getByTestId("terminal-" + id));
  await tabs[0].getByText("Release editor", { exact: true }).waitFor();
  assert.deepEqual(await Promise.all(tabs.map((tab) => tab.textContent())), [
    "Release editor", "Claude 2", "Codex", "Antigravity", "Agent 1", "Agent 2", "Cargo Test", "Cargo Check",
  ]);
  for (const agent of tabs.slice(0, 6)) {
    assert(await agent.evaluate((node) => getComputedStyle(node, "::before").content === "none"));
  }
});

test("Terminal actions share toolbar shortcuts and keyboard navigation", async (t) => {
  const { page } = await start(t);
  const opener = page.getByRole("button", { name: "Terminal actions", exact: true });
  const menu = page.getByRole("dialog", { name: "Terminal actions", exact: true });
  const action = (name) => menu.getByRole("button", { name, exact: true });
  const focused = (control) => control.evaluate((node) => node === document.activeElement);
  await page.waitForFunction(() => !document.getElementById("older-output").disabled);
  await opener.press("Enter");
  await menu.waitFor();
  assert(await focused(action("Find")));
  for (const [label, icon] of [
    ["Find", "search"], ["Older output", "history"], ["Take control of size", "take-size"],
    ["Interrupt process", "interrupt"], ["Copy selection", "copy"], ["Paste from clipboard", "clipboard"],
    ["Replace agent", "settings"], ["Close terminal", "close"],
  ]) {
    const row = action(label);
    assert((await row.boundingBox()).height >= 44);
    const mask = await row.evaluate((node) => getComputedStyle(node, "::before").maskImage);
    assert(mask.includes("/workbench-icons/" + icon + ".svg"));
  }
  await page.keyboard.press("ArrowDown");
  assert(await focused(action("Older output")));
  await page.keyboard.press("Home");
  await page.keyboard.press("Enter");
  await menu.waitFor({ state: "hidden" });
  assert(await focused(page.getByRole("searchbox", { name: "Find terminal text" })));
  await page.keyboard.press("Escape");

  await opener.press("Enter");
  const input = menu.getByLabel("Terminal input", { exact: true });
  await input.focus();
  await input.fill("draft");
  await input.press("Home");
  assert(await focused(input));
  await page.setViewportSize({ width: 320, height: 300 });
  await action("Find").focus();
  await page.keyboard.press("End");
  assert(await focused(action("Close terminal")));
  assert(await action("Close").evaluate((node) => {
    const rect = node.getBoundingClientRect();
    return node.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
  }));
  await page.keyboard.press("Enter");
  const confirm = page.getByRole("dialog", { name: "Close terminal?", exact: true });
  const cancel = confirm.getByRole("button", { name: "Cancel", exact: true });
  await confirm.waitFor();
  assert(await focused(cancel));
  await page.keyboard.press("ArrowRight");
  assert(await focused(confirm.getByRole("button", { name: "Close terminal", exact: true })));
  await page.keyboard.press("ArrowLeft");
  assert(await focused(cancel));
  await page.keyboard.press("Escape");
  assert(await focused(opener));
});

test("selected tab closes by identity and keeps keyboard focus and touch targets", async (t) => {
  const workspace = { ...userWorkspace, panes: [
    { ...userWorkspace.panes[0], session_name: "Release editor" },
    { ...userWorkspace.panes[1], session_name: "Unit tests", status: { exited: { code: 9 } } },
  ] };
  const closed = [];
  const { page, state } = await start(t, workspace, async (page, state) => {
    await page.route("**/api/v2/actions/terminal.close", async (route) => {
      const target = route.request().postDataJSON().request.pane_id;
      closed.push(target);
      state.workspace = { ...state.workspace, panes: state.workspace.panes.filter(({ id }) => id !== target) };
      await route.fulfill({ json: { cursor: fixture.cursor, result: { type: "rpc", value: "Ok" } } });
    });
  });
  const tabs = page.getByRole("navigation", { name: "Terminals" });
  const agent = tabs.getByRole("button", { name: "Release editor", exact: true });
  const runner = tabs.getByRole("button", { name: "Exited 9 · Unit tests", exact: true });
  const closeAgent = tabs.getByRole("button", { name: "Close Release editor terminal", exact: true });
  const closeRunner = tabs.getByRole("button", { name: "Close Exited 9 · Unit tests terminal", exact: true });
  const confirm = page.getByRole("dialog", { name: "Close terminal?" });
  const expectFocus = async (control) => page.waitForFunction((node) => node === document.activeElement, await control.elementHandle());
  await page.setViewportSize({ width: 1440, height: 900 });
  await closeAgent.waitFor();
  assert.equal(await closeRunner.count(), 0);
  await closeAgent.press("Enter");
  await confirm.locator("#close-pane-target").getByText("Release editor", { exact: true }).waitFor();
  await page.keyboard.press("Escape");
  await expectFocus(closeAgent);
  assert.deepEqual(closed, []);
  state.settings.document.layout.split_view = true;
  state.settings.revision++;
  await page.evaluate(() => refreshWorkspaceSurface(workspaceId, true));
  await closeAgent.waitFor({ state: "hidden" });
  await expectFocus(agent);
  await page.getByRole("button", { name: "Focus terminal", exact: true }).click();
  await page.setViewportSize({ width: 320, height: 720 });
  assert(await agent.locator(".terminal-tab-name").evaluate((name) => name.scrollWidth <= name.clientWidth));
  const add = page.getByRole("button", { name: "Add agent", exact: true });
  const addAgent = await add.boundingBox();
  const pill = await add.getByText("Add agent", { exact: true }).boundingBox();
  assert(addAgent.width >= 44 && addAgent.height >= 44 && pill.height === 29);
  const toolbar = await page.locator("#terminal-actions").boundingBox();
  assert(Math.abs(addAgent.y - toolbar.y) <= 1);

  await runner.click();
  await closeRunner.waitFor();
  for (const control of [runner, closeRunner]) {
    const rect = await control.boundingBox();
    assert(rect.width >= 44 && rect.height >= 44);
  }
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await closeRunner.press("Enter");
  await confirm.getByText("This terminal has already exited.", { exact: true }).waitFor();
  await confirm.locator("#close-pane-target").getByText("Exited 9 · Unit tests", { exact: true }).waitFor();
  await confirm.getByRole("button", { name: "Close terminal", exact: true }).click();
  await runner.waitFor({ state: "detached" });
  assert.deepEqual(closed, [secondPane]);
  assert.equal(await agent.getAttribute("aria-current"), "true");
  await expectFocus(agent);

  await closeAgent.press("Enter");
  state.workspace = { ...state.workspace, panes: [] };
  await page.evaluate(() => refreshWorkspace(true));
  await confirm.getByRole("button", { name: "Close terminal", exact: true }).click();
  await confirm.getByText("This terminal is no longer available.").waitFor();
  assert.deepEqual(closed, [secondPane]);
  await page.keyboard.press("Escape");
  await confirm.waitFor({ state: "hidden" });
  await expectFocus(page.getByRole("button", { name: "Launch and workspace actions" }));
});


test("terminal close names its target, wraps errors, and rejects a disappeared terminal from the menu", async (t) => {
  const name = "Review".repeat(16);
  const [agent, runner] = userWorkspace.panes;
  const workspace = { ...userWorkspace, panes: [{ ...agent, session_name: name }, runner] };
  const error = "Unavailable".repeat(24);
  let attempts = 0;
  const { page, state } = await start(t, workspace, async (page) => {
    await page.route("**/api/v2/actions/terminal.close", (route) => {
      attempts++;
      return route.fulfill({ status: 500, json: { error: { code: "io_error", message: error } } });
    });
  });
  const tools = page.getByRole("button", { name: "Terminal actions", exact: true });
  const dialog = page.getByRole("dialog", { name: "Close terminal?", exact: true });
  const close = dialog.getByRole("button", { name: "Close terminal", exact: true });
  const open = async () => {
    await tools.press("Enter");
    await page.getByRole("dialog", { name: "Terminal actions", exact: true })
      .getByRole("button", { name: "Close terminal", exact: true }).press("Enter");
  };
  await open();
  await dialog.locator("#close-pane-target").getByText(name, { exact: true }).waitFor();
  assert(await dialog.evaluate((node) => node.scrollWidth <= node.clientWidth));
  await close.press("Enter");
  await dialog.getByText(error, { exact: true }).waitFor();
  await page.waitForFunction((node) => node === document.activeElement, await close.elementHandle());
  assert(await dialog.evaluate((node) => node.scrollWidth <= node.clientWidth));
  await page.keyboard.press("Escape");
  await page.getByTestId("terminal-" + runner.id).press("Enter");
  await open();
  await dialog.locator("#close-pane-target").getByText("Runner", { exact: true }).waitFor();
  state.workspace = { ...workspace, panes: [workspace.panes[0]] };
  await page.evaluate(() => refreshWorkspace(true));
  await close.press("Enter");
  await dialog.getByText("This terminal is no longer available.", { exact: true }).waitFor();
  assert.equal(attempts, 1);
});

test("Split restores focus by pane identity when Agent names change or a pane closes", async (t) => {
  const workspace = { ...userWorkspace, panes: [userWorkspace.panes[1], ...[fixture.pane, spawnedPane, replacementPane].map((id) => ({
    ...userWorkspace.panes[0], id,
  }))] };
  const { page, state } = await start(t, workspace);
  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  const focus = (id) => page.locator(`#split-terminals [data-pane="${id}"] button`);
  await focus(spawnedPane).focus();
  state.workspace = { ...workspace, panes: workspace.panes.filter(({ id }) => id !== fixture.pane) };
  await page.evaluate(async () => { await refreshWorkspace(true); renderSplitLayout(); });
  assert.equal(await focus(spawnedPane).getAttribute("aria-label"), "Focus Agent 1 terminal");
  await page.keyboard.press("Enter");
  assert.equal(await page.locator("#pane-id").textContent(), spawnedPane);

  await focus(replacementPane).focus();
  state.workspace = { ...state.workspace, panes: state.workspace.panes.filter(({ id }) => id !== replacementPane) };
  await page.evaluate(async () => { await refreshWorkspace(true); renderSplitLayout(); });
  assert(await page.getByRole("button", { name: "Focus terminal", exact: true }).evaluate((node) => node === document.activeElement));
});

for (const action of ["workspace.list", "workspace.state"]) {
  test(`a recovered ${action} clears its connection notice and leaves operation errors`, async (t) => {
    const { page, state } = await start(t);
    await page.getByRole("heading", { name: userWorkspace.name }).waitFor();
    await page.route(`**/api/v2/actions/${action}`, (route) => route.abort(), { times: 1 });
    await page.evaluate(() => refreshWorkspace(true));
    const warning = page.getByText("Cannot reach the daemon. Check that it is running, then refresh.", { exact: true });
    await warning.waitFor();
    await page.evaluate(() => announce("Project action failed.", true));
    assert.equal(await warning.count(), 1);
    state.workspace = { ...userWorkspace, name: "Recovered workspace" };
    await page.evaluate(() => refreshWorkspace(true));
    await page.getByRole("heading", { name: "Recovered workspace" }).waitFor();
    assert.equal(await warning.count(), 0);
    await page.getByTestId("workbench-status").getByText("Project action failed.").waitFor();
  });
}

async function openDiagnostics(page) {
  await page.getByRole("button", { name: "Launch and workspace actions" }).click();
  await page.getByRole("button", { name: "Diagnostics", exact: true }).click();
  return page.getByRole("dialog", { name: "Workspace settings" });
}

test("Diagnostics stays in Workspace settings and discards a read after leaving the tab", async (t) => {
  const { page, state } = await start(t);
  const opener = page.getByRole("button", { name: "Workspace settings", exact: true });
  await opener.click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const tab = settings.getByRole("button", { name: "Diagnostics", exact: true });
  const diagnostics = settings.getByRole("region", { name: "Diagnostics and activity" });

  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let pending = false;
  await page.route("**/api/v2/actions/workspace.inspect", async (route) => {
    const response = await route.fetch();
    pending = true;
    await held;
    await route.fulfill({ response, headers: { ...response.headers(), "x-fixture-held": "true" } });
  }, { times: 1 });
  await tab.press("Enter");
  await poll(() => pending);
  assert.equal(await tab.getAttribute("aria-current"), "true");
  await settings.getByRole("button", { name: "Preferences", exact: true }).press("Enter");
  const late = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
  release();
  await afterBrowserReply(page, await late);
  const hiddenPanel = settings.locator("#settings-diagnostics");
  assert.equal(await hiddenPanel.getByText("Workbench revision · 12", { exact: true }).count(), 0);

  state.workbenchRevision = 42;
  await tab.press("Enter");
  await diagnostics.getByText("Workbench revision · 42", { exact: true }).waitFor();
  const theme = diagnostics.getByRole("button", { name: /^Theme · daedalus-/ });
  const previous = await theme.textContent();
  await theme.press("Enter");
  assert.notEqual(await theme.textContent(), previous);
  const workspaceStatus = diagnostics.getByRole("button", { name: "Workspace status" });
  await workspaceStatus.press("Enter");
  const status = settings.getByRole("region", { name: "Publish workspace status", exact: true });
  await status.waitFor();
  assert.equal(await page.locator("dialog[open]").count(), 1);
  assert.equal(await tab.getAttribute("aria-current"), "true");
  const publish = status.getByRole("form", { name: "External status" });
  const agentState = status.getByRole("form", { name: "Agent state" });
  for (const [control, icon] of [
    [publish.getByRole("button", { name: "Publish status" }), "check"],
    [publish.getByRole("button", { name: "Clear source" }), "close"],
    [agentState.getByRole("button", { name: "Set agent state" }), "check"],
  ]) {
    assert(await control.evaluate((node, icon) =>
      getComputedStyle(node, "::before").maskImage.includes(`/workbench-icons/${icon}.svg`), icon));
  }
  const publishButton = publish.getByRole("button", { name: "Publish status" });
  const clearButton = publish.getByRole("button", { name: "Clear source" });
  const assertAligned = async () => {
    const [publishBounds, clearBounds] = await Promise.all([publishButton.boundingBox(), clearButton.boundingBox()]);
    assert.equal(publishBounds.y, clearBounds.y);
    assert.equal(publishBounds.height, clearBounds.height);
  };
  await assertAligned();
  const source = status.getByLabel("Source", { exact: true });
  assert(await source.evaluate((control) => control === document.activeElement));
  assert.equal(await source.inputValue(), "desktop.manual");
  assert(await clearButton.isEnabled());
  await source.fill("");
  assert(await clearButton.isDisabled());
  await source.fill("ci");
  assert(await clearButton.isEnabled());
  await page.setViewportSize({ width: 320, height: 420 });
  assert(await settings.evaluate((control) => control.scrollWidth <= control.clientWidth));
  assert.equal((await status.getByRole("button", { name: "Publish status" }).boundingBox()).height, 29);
  await assertAligned();
  for (const button of [publishButton, clearButton]) {
    assert.equal(await button.evaluate((node) => {
      const text = document.createRange();
      text.selectNodeContents(node);
      return text.getClientRects().length;
    }), 1, "The action label fits on one line at 320px");
  }
  await settings.getByRole("button", { name: "Back", exact: true }).press("Enter");
  assert(await settings.isVisible());
  await page.waitForFunction(() => document.activeElement?.id === "diagnostics-workspace-status");
  await settings.getByRole("button", { name: "Cancel", exact: true }).press("Enter");
  await page.waitForFunction(() => document.activeElement?.id === "open-settings");

  await page.getByRole("button", { name: "Search commands", exact: true }).press("Enter");
  const palette = page.getByRole("dialog", { name: "Command palette" });
  await palette.getByRole("searchbox", { name: "Search commands" }).fill("Diagnostics");
  await palette.getByRole("button", { name: "Diagnostics", exact: true }).press("Enter");
  await diagnostics.getByText("Workbench revision · 42", { exact: true }).waitFor();
  await settings.getByRole("button", { name: "Cancel", exact: true }).press("Enter");
  await page.waitForFunction(() => document.activeElement?.id === "open-commands");
});

test("Workspace Diagnostics reaches recent activity through the Settings scrollbar", async (t) => {
  const { page } = await start(t, userWorkspace, (_, state) => {
    state.actionEvents = [
      "workspace.create_manual", "terminal.spawn", "terminal.spawn", "settings.update",
      "agent.join", "agent.join", "agent.dispatch", "widget.refresh", "agent.dispatch", "agent.approve",
    ].map((action, index) => ({
      action, workspace_id: fixture.workspace, origin: "human_authenticated",
      cursor: { ...fixture.cursor, sequence: index + 1 },
    }));
    state.daemonCursor = state.actionEvents.at(-1).cursor;
  }, { deviceScaleFactor: 1.5, ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 900, height: 420 });
  const dialog = await openDiagnostics(page);
  const report = dialog.getByRole("region", { name: "Diagnostics report", exact: true });
  const activity = report.getByRole("heading", { name: "Recent workspace activity", exact: true });
  const content = dialog.locator("#settings-content");
  const diagnostics = dialog.getByRole("button", { name: "Diagnostics", exact: true });
  const diagnosticsFocus = () => diagnostics.evaluate((control) => {
    const style = getComputedStyle(control);
    return [style.outlineStyle, style.textDecorationLine];
  });
  assert.deepEqual(await diagnosticsFocus(), ["none", "none"]);
  await diagnostics.press("Tab");
  await page.keyboard.press("Shift+Tab");
  assert.deepEqual(await diagnosticsFocus(), ["none", "underline"]);
  await activity.waitFor();
  const heading = dialog.getByRole("heading", { name: "Diagnostics and activity", exact: true });
  const guidance = dialog.getByText("Daemon, session and attributed activity.", { exact: true });
  const footer = dialog.locator("#diagnostics-footer");
  const headingBefore = await heading.boundingBox();
  const guidanceBefore = await guidance.boundingBox();
  const footerBefore = await footer.boundingBox();
  await activity.scrollIntoViewIfNeeded();
  await report.getByText("Approved task · Human (authenticated)", { exact: true }).waitFor();
  assert.notEqual(await page.getByTestId("workbench-status").getAttribute("data-error"), "true");
  assert(await content.evaluate((node) => node.scrollTop > 0));
  assert.deepEqual(await heading.boundingBox(), headingBefore);
  assert.deepEqual(await guidance.boundingBox(), guidanceBefore);
  assert.deepEqual(await footer.boundingBox(), footerBefore);
  const close = dialog.getByRole("button", { name: "Close", exact: true });
  await close.press("Home");
  assert.equal(await content.evaluate((node) => node.scrollTop), 0);
  await close.press("End");
  assert(await content.evaluate((node) => node.scrollTop + node.clientHeight >= node.scrollHeight - 1));
  const refresh = dialog.getByRole("button", { name: "Refresh diagnostics", exact: true });
  await content.evaluate((area) => {
    const control = area.querySelector("#diagnostics-refresh").getBoundingClientRect();
    area.scrollTop += control.top - area.getBoundingClientRect().top;
  });
  await refresh.focus();
  assert(await refresh.evaluate((control) => {
    const rect = control.getBoundingClientRect();
    return control.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
  }), "Keyboard focus should reveal a control under the pinned heading");
  assert(await diagnostics.isVisible());
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.setViewportSize({ width: 816, height: 493 });
    await content.evaluate((area) => { area.scrollTop = 0; });
    await activity.scrollIntoViewIfNeeded();
    assert(await content.evaluate((node) => node.scrollHeight > node.clientHeight));
    await page.screenshot({ path: join(capture, "browser-diagnostics-scroll.png") });
  }
});

test("Diagnostics refreshes in place and copies only the current structured report", async (t) => {
  const { page, state } = await start(t, userWorkspace, (page) => page.addInitScript(() => {
    Object.defineProperty(navigator, "clipboard", { value: {
      writeText: async (text) => { window.fixtureDiagnosticsCopy = text; },
    } });
  }));
  const dialog = await openDiagnostics(page);
  const workspace = dialog.getByRole("region", { name: "Workspace", exact: true });
  await workspace.getByText("Fixture project · /fixture/project", { exact: true }).waitFor();
  await workspace.getByText("Workbench revision · 12", { exact: true }).waitFor();
  const refresh = dialog.getByRole("button", { name: "Refresh diagnostics" });
  const copy = dialog.getByRole("button", { name: "Copy diagnostics" });
  assert(await copy.isEnabled());
  for (const [control, icon] of [[refresh, "refresh"], [copy, "copy"]]) {
    assert.equal(await control.innerText(), "");
    assert(await control.evaluate((node, icon) =>
      getComputedStyle(node, "::before").maskImage.includes(`/workbench-icons/${icon}.svg`), icon));
  }
  await refresh.press("Tab");
  await dialog.locator("#diagnostics-copy-tooltip").waitFor();
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  await page.setViewportSize({ width: 320, height: 720 });
  for (const control of [refresh, copy]) {
    const target = await control.boundingBox();
    assert(target.width >= 44 && target.width < 58 && target.height >= 44);
  }

  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let pending = false;
  await page.route("**/api/v2/actions/workspace.inspect", async (route) => {
    const response = await route.fetch();
    pending = true;
    await held;
    await route.fulfill({ response, headers: { ...response.headers(), "x-fixture-held": "true" } });
  }, { times: 1 });
  await refresh.press("Enter");
  await poll(() => pending);
  assert(await copy.isDisabled());
  state.workbenchRevision = 42;
  await refresh.press("Enter");
  await workspace.getByText("Workbench revision · 42", { exact: true }).waitFor();
  const late = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
  release();
  await afterBrowserReply(page, await late);
  assert.equal(await workspace.getByText("Workbench revision · 12", { exact: true }).count(), 0);
  await copy.press("Enter");
  await dialog.getByText("Copied diagnostics to clipboard.", { exact: true }).waitFor();
  const statusControl = dialog.getByRole("button", { name: "Workspace status", exact: true });
  const report = dialog.getByRole("region", { name: "Diagnostics report", exact: true });
  await statusControl.press("Tab");
  await report.waitFor();
  assert(await report.evaluate((node) => node === document.activeElement));
  assert.deepEqual(await report.getByRole("heading").allTextContents(),
    ["Workspace", "Daemon session", "Recent workspace activity"]);
  const clipboard = await page.evaluate(() => window.fixtureDiagnosticsCopy);
  assert.match(clipboard, /^Workspace\n/);
  assert.match(clipboard, /\n\nDaemon session\n/);
  assert.match(clipboard, /\n\nRecent workspace activity\n/);
  assert.match(clipboard, /Fixture project · \/fixture\/project/);
  assert.match(clipboard, /Workbench revision · 42/);
  assert.match(clipboard, /Session origin · Human \(authenticated\)/);
  assert.doesNotMatch(clipboard, /Workbench revision · 12/);

  state.daemonCursor = { ...fixture.cursor, epoch: "77777777-7777-4777-8777-777777777777" };
  state.workbenchRevision = 43;
  await page.evaluate(() => refreshAll());
  await dialog.getByText("The daemon connection changed while reading diagnostics. Refresh diagnostics to try again.").waitFor();
  assert(await copy.isDisabled());
  assert(await refresh.evaluate((node) => node === document.activeElement));
  assert.equal(await workspace.getByText("Workbench revision · 42", { exact: true }).count(), 0);
  await refresh.press("Enter");
  await workspace.getByText("Workbench revision · 43", { exact: true }).waitFor();
});

for (const outcome of ["success", "failure"]) {
  test(`a delayed Diagnostics ${outcome} cannot publish into a reopened dialog`, async (t) => {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    const { page, state } = await start(t);
    let awaiting = false;
    await page.route("**/api/v2/actions/workspace.inspect", async (route) => {
      const response = await route.fetch();
      awaiting = true;
      await held;
      const headers = { ...response.headers(), "x-fixture-held": "true" };
      if (outcome === "success") await route.fulfill({ response, headers });
      else await route.fulfill({ status: 500, headers: { "x-fixture-held": "true" },
        json: { error: { code: "io_error", message: "Older Diagnostics failed." } } });
    }, { times: 1 });
    const dialog = await openDiagnostics(page);
    await poll(() => awaiting);
    await dialog.getByRole("button", { name: "Close" }).click();
    state.workbenchRevision = 42;
    await openDiagnostics(page);
    await dialog.getByText("Workbench revision · 42").waitFor();
    const late = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
    release();
    await afterBrowserReply(page, await late);
    assert.equal(await dialog.getByText("Workbench revision · 42").count(), 1);
    assert.equal(await dialog.getByText("Older Diagnostics failed.").count(), 0);
  });
}

for (const action of ["session.inspect", "workspace.inspect"]) {
  test(`a delayed Diagnostics ${action} cannot display the previous daemon epoch`, async (t) => {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    const { page, state } = await start(t, userWorkspace, (_, state) => {
      state.persistenceHealth = "TemporarySnapshotRejected";
    });
    const warning = "Workspace changes are temporary. Repair the rejected snapshot and restart the daemon.";
    const notice = page.locator("#persistence-status").getByText(warning, { exact: true });
    await notice.waitFor();
    let pending = false;
    await page.route(`**/api/v2/actions/${action}`, async (route) => {
      const response = await route.fetch();
      pending = true;
      await held;
      await route.fulfill({ response, headers: { ...response.headers(), "x-fixture-held": "true" } });
    }, { times: 1 });
    const dialog = await openDiagnostics(page);
    await poll(() => pending);
    state.daemonCursor = { ...fixture.cursor, epoch: "77777777-7777-4777-8777-777777777777" };
    state.persistenceHealth = "Durable";
    state.workbenchRevision = 42;
    await page.evaluate(() => refreshAll());
    await notice.waitFor({ state: "hidden" });
    const delayed = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
    release();
    await afterBrowserReply(page, await delayed);
    assert.equal(await dialog.getByText(warning, { exact: true }).count(), 0);
    assert.equal(await dialog.getByText("Workbench revision · 12", { exact: true }).count(), 0);
    await dialog.getByText("The daemon connection changed while reading diagnostics. Refresh diagnostics to try again.").waitFor();
    await dialog.getByRole("button", { name: "Close" }).click();
    await openDiagnostics(page);
    await dialog.getByText("Workspace changes are saved.", { exact: true }).waitFor();
    await dialog.getByText("Workbench revision · 42", { exact: true }).waitFor();
  });
}

test("Diagnostics rejects mixed reply epochs before the event feed observes a reconnect", async (t) => {
  const { page } = await start(t);
  await page.route("**/api/v2/actions/workspace.inspect", async (route) => {
    const response = await route.fetch();
    const body = await response.json();
    body.cursor.epoch = "77777777-7777-4777-8777-777777777777";
    await route.fulfill({ response, json: body });
  }, { times: 1 });
  const dialog = await openDiagnostics(page);
  await dialog.getByText("The daemon connection changed while reading diagnostics. Refresh diagnostics to try again.").waitFor();
  assert.equal(await dialog.getByText("Workbench revision · 12", { exact: true }).count(), 0);
});

test("persistence warning survives operation notices and clears on a healthy daemon epoch", async (t) => {
  const { page, calls, state } = await start(t, userWorkspace, (_, state) => {
    state.persistenceHealth = "TemporarySnapshotRejected";
  });
  const notice = page.locator("#persistence-status");
  const warning = "Workspace changes are temporary. Repair the rejected snapshot and restart the daemon.";
  await notice.getByText(warning, { exact: true }).waitFor();
  assert.equal(await notice.getAttribute("role"), "status");
  await page.emulateMedia({ colorScheme: "dark" });
  await page.locator('html[data-theme="dark"]').waitFor();
  await page.setViewportSize({ width: 1440, height: 900 });
  const bar = await notice.evaluate((node) => {
    const style = getComputedStyle(node);
    return [node.offsetHeight, style.borderInlineStartWidth, style.borderInlineStartColor, style.color];
  });
  assert.deepEqual(bar, [25, "2px", "rgb(234, 189, 118)", "rgb(234, 189, 118)"]);
  await page.setViewportSize({ width: 320, height: 720 });
  await notice.getByText(warning, { exact: true }).waitFor();
  assert((await notice.boundingBox()).height > 25);
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await page.evaluate(() => announce("Independent operation failed.", true));
  await notice.getByText(warning, { exact: true }).waitFor();
  const dialog = await openDiagnostics(page);
  await dialog.getByText(warning, { exact: true }).waitFor();
  await dialog.getByRole("button", { name: "Close" }).click();
  const inspections = () => calls.filter(({ request }) => request.action === "session.inspect").length;
  const previousInspections = inspections();
  await page.evaluate(async () => { await refreshAll(); await refreshAll(); });
  assert.equal(inspections(), previousInspections);
  state.daemonCursor = { ...fixture.cursor, epoch: "77777777-7777-4777-8777-777777777777" };
  state.persistenceHealth = "Durable";
  await page.evaluate(() => refreshAll());
  await notice.getByText(warning, { exact: true }).waitFor({ state: "hidden" });
  assert.equal(inspections(), previousInspections + 1);
  await page.getByTestId("workbench-status").getByText("Independent operation failed.").waitFor();
});

test("a daemon that omits persistence health settles after one session inspection", async (t) => {
  const { page, calls } = await start(t);
  const count = () => calls.filter(({ request }) => request.action === "session.inspect").length;
  await poll(() => count() === 1);
  await page.evaluate(async () => { await refreshAll(); await refreshAll(); });
  assert.equal(count(), 1);
  assert.equal(await page.locator("#persistence-status").textContent(), "");
  const dialog = await openDiagnostics(page);
  await dialog.getByText("Workbench revision · 12", { exact: true }).waitFor();
});

test("a daemon that omits persistence health clears the previous epoch's warning", async (t) => {
  const { page, state } = await start(t, userWorkspace, (_, state) => {
    state.persistenceHealth = "TemporarySnapshotRejected";
  });
  const notice = page.locator("#persistence-status");
  await notice.getByText("Workspace changes are temporary. Repair the rejected snapshot and restart the daemon.", { exact: true }).waitFor();
  state.daemonCursor = { ...fixture.cursor, epoch: "77777777-7777-4777-8777-777777777777" };
  delete state.persistenceHealth;
  const current = page.waitForResponse(async (response) => {
    if (!response.url().endsWith("/session.inspect")) return false;
    const reply = await response.json();
    return reply.cursor.epoch === state.daemonCursor.epoch && !Object.hasOwn(reply.result.value, "persistence_health");
  });
  await page.evaluate(() => refreshAll());
  await afterBrowserReply(page, await current);
  assert.equal(await notice.textContent(), "");
});

test("an older persistence inspection cannot publish after a healthy reconnect", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let pending = false;
  const { page, state } = await start(t, userWorkspace, async (page, state) => {
    state.persistenceHealth = "TemporarySnapshotRejected";
    await page.route("**/api/v2/actions/session.inspect", async (route) => {
      const response = await route.fetch();
      pending = true;
      await held;
      await route.fulfill({ response, headers: { ...response.headers(), "x-fixture-held": "true" } });
    }, { times: 1 });
  });
  await poll(() => pending);
  state.daemonCursor = { ...fixture.cursor, epoch: "77777777-7777-4777-8777-777777777777" };
  state.persistenceHealth = "NotConfigured";
  const current = page.waitForResponse((response) => response.url().endsWith("/session.inspect") && !response.headers()["x-fixture-held"]);
  await page.evaluate(() => refreshAll());
  await afterBrowserReply(page, await current);
  const delayed = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
  release();
  await afterBrowserReply(page, await delayed);
  assert.equal(await page.locator("#persistence-status").textContent(), "");
});

test("empty workbench keeps creation and connection recovery reachable with a collapsed rail", async (t) => {
  let unavailable = true;
  const { page, state } = await start(t, null, async (page) => {
    await page.addInitScript(() => localStorage.setItem("daedalus.browser.show-workspaces", "false"));
    await page.route("**/api/v2/actions/workspace.list", (route) =>
      unavailable ? route.abort() : route.continue());
  });
  const empty = page.locator("#empty-state");
  await empty.getByRole("heading", { name: "Workspaces are unavailable", exact: true }).waitFor();
  assert.equal(await empty.getByRole("button", { name: "Create workspace" }).count(), 0);
  unavailable = false;
  await empty.getByRole("button", { name: "Retry" }).press("Enter");
  await empty.getByRole("heading", { name: "No workspaces open", exact: true }).waitFor();
  const create = empty.getByRole("button", { name: "Create workspace", exact: true });
  assert(await create.evaluate((node) => node === document.activeElement));
  assert(await empty.evaluate((node) => {
    const rail = node.closest(".layout").querySelector(".rail");
    const header = rail.querySelector(".rail-header");
    return rail.getBoundingClientRect().height <= header.getBoundingClientRect().height + 12;
  }));
  await create.press("Enter");
  const composer = page.getByRole("dialog", { name: "New workspace" });
  await composer.waitFor();
  await page.keyboard.press("Escape");
  assert(await create.evaluate((node) => node === document.activeElement));
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));

  state.workspace = { ...userWorkspace, panes: [] };
  await page.evaluate(() => refreshWorkspace(true));
  await empty.getByRole("heading", { name: "No terminals open", exact: true }).waitFor();
  await empty.getByRole("button", { name: "Open launch options" }).press("Enter");
  await page.getByRole("dialog", { name: "Workspace actions" }).waitFor();
});

test("command search leaves composing keys to the input method", async (t) => {
  const { page } = await start(t);
  await page.getByRole("button", { name: "Search commands", exact: true }).press("Enter");
  const palette = page.getByRole("dialog", { name: "Command palette" });
  const query = palette.getByRole("searchbox", { name: "Search commands" });
  await query.fill("New workspace");
  for (const key of ["ArrowDown", "ArrowUp", "Escape", "Enter"]) {
    const accepted = await query.evaluate((node, key) => node.dispatchEvent(new KeyboardEvent("keydown", {
      key, isComposing: true, bubbles: true, cancelable: true,
    })), key);
    assert(accepted, key);
    assert(await query.evaluate((node) => document.activeElement === node), key);
  }
  await query.press("Enter");
  await page.getByRole("dialog", { name: "New workspace" }).waitFor();
});

test("workspace review reports progress and restores the keyboard trigger after a failed check", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let requested = false;
  const { page } = await start(t, userWorkspace, async (page) => {
    await page.route("**/api/v2/actions/setup.inspect", async (route) => {
      requested = true;
      await held;
      await route.fulfill({ status: 500, json: { error: { code: "io_error", message: "Project check failed." } } });
    }, { times: 1 });
  });
  const create = page.getByRole("dialog", { name: "New workspace" });
  await page.getByRole("button", { name: "New workspace", exact: true }).press("Enter");
  await create.getByLabel("Directory on daemon host").fill("/fixture/focus");
  await create.getByLabel("Name (optional)", { exact: true }).fill("Focus project");
  const review = create.getByRole("button", { name: "Review setup", exact: true });
  const status = create.getByRole("status");
  try {
    await review.press("Enter");
    await poll(() => requested);
    assert(await review.isDisabled());
    assert.notEqual(await create.getAttribute("aria-busy"), "true");
    assert.match(await status.textContent(), /Checking project/);
    assert(await status.evaluate((node) => document.activeElement === node));
  } finally {
    release();
  }
  await review.waitFor();
  await page.waitForFunction(() => document.activeElement?.id === "submit-create");
  assert.match(await status.textContent(), /Project check failed/);
  assert(await review.isEnabled());
  await review.press("Enter");
  await page.getByRole("dialog", { name: "Review setup" }).waitFor();
});

test("setup_open_outcomes on a remote daemon host", async (t) => {
  const { page, calls, state } = await start(t);
  state.inspection = {
    ...inspection,
    host: "remote-build",
    commands: [["agent", ["codex"]], ["service", ["serve"]], ["runner", ["unavailable-command"]]],
    available: ["codex", "serve"],
    dependency_install: null,
  };
  await page.setViewportSize({ width: 320, height: 420 });
  await page.getByRole("button", { name: "New workspace", exact: true }).click();
  const create = page.getByRole("dialog", { name: "New workspace" });
  await create.getByLabel("Directory on daemon host").fill("/fixture/remote-project");
  await create.getByRole("button", { name: "Review setup", exact: true }).click();
  const review = page.getByRole("dialog", { name: "Review setup" });
  await review.getByText(/remote-build/).waitFor();
  const choices = review.getByRole("region", { name: "Terminal launch choices" });
  await choices.getByText("Missing", { exact: true }).waitFor();
  const details = review.locator("#review-command-details");
  assert.equal(await details.getAttribute("open"), null);
  await choices.getByRole("checkbox", { name: "Start development server" }).check();
  const startTerminals = review.getByRole("button", { name: "Open and start 2 terminals", exact: true });
  const disclose = details.locator("summary");
  const executable = review.getByLabel("Development server executable", { exact: true });
  await disclose.click();
  await executable.fill("");
  await disclose.click();
  await startTerminals.click();
  assert.equal(await details.getAttribute("open"), "");
  assert(!calls.some(({ request }) => request.action === "setup.save_and_launch"));
  await executable.fill("serve");
  await disclose.click();
  await startTerminals.click();
  await review.getByRole("button", { name: "Load current setup" }).click();
  await choices.getByRole("checkbox", { name: "Start coding agent" }).uncheck();
  await review.getByRole("button", { name: "Open without starting terminals", exact: true }).click();
  await review.waitFor({ state: "hidden" });
  const requests = calls.filter(({ request }) => request.action === "setup.save_and_launch").map(({ request }) => request);
  assert.deepEqual(requests.map(({ assignments, launch }) => assignments.filter(({ id }) => launch.includes(id)).map(({ role }) => role)),
    [["agent", "service"], []]);
});

test("setup review keeps actions visible above a long touch draft", async (t) => {
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  const screenshot = screenshotPath("browser-new-workspace.png");
  const { page } = await start(t, userWorkspace, (capture || screenshot) ? (page) => page.emulateMedia({ colorScheme: "dark" }) : undefined);
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  await page.setViewportSize({ width: 320, height: 420 });
  assert(await page.evaluate(() => matchMedia("(pointer: coarse)").matches));
  const create = page.getByRole("dialog", { name: "New workspace" });
  await page.getByRole("button", { name: "New workspace", exact: true }).click();
  if (screenshot) {
    await create.waitFor();
    await page.screenshot({ path: screenshot });
  }
  await create.getByLabel("Directory on daemon host").fill("/fixture/long-review");
  await create.getByLabel("Name (optional)", { exact: true }).fill("Long review");
  await create.getByRole("button", { name: "Review setup", exact: true }).click();
  const review = page.getByRole("dialog", { name: "Review setup" });
  const footer = review.locator(".dialog-actions");
  const primary = footer.getByRole("button", { name: "Open and start 1 terminal", exact: true });
  const draft = review.locator("#review-draft");
  const hit = (node) => {
    const rect = node.getBoundingClientRect();
    return node.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
  };
  await review.waitFor();
  if (capture) await page.screenshot({ path: join(capture, "browser-setup-review.png") });
  assert(await primary.evaluate(hit));
  assert(await primary.locator(".review-action-compact").evaluate((node) => node.scrollWidth <= node.clientWidth));
  const actions = footer.getByRole("button");
  const controls = await actions.evaluateAll((buttons) => buttons.map((button) => {
    const { x, y, width, height } = button.getBoundingClientRect();
    const face = getComputedStyle(button, "::after");
    const paintedHeight = Number.parseFloat(face.height) + Number.parseFloat(face.borderTopWidth) +
      Number.parseFloat(face.borderBottomWidth);
    return { label: button.innerText, x, y, width, height, paintedHeight };
  }));
  assert.deepEqual(controls.map(({ label }) => label), ["Back", "Cancel", "Check", "Start 1 terminal"]);
  assert.deepEqual(controls.map(({ y }) => y), [controls[0].y, controls[0].y, controls[2].y, controls[2].y]);
  assert(controls[2].y > controls[0].y && controls[1].x > controls[0].x);
  assert(controls.every(({ width, height, paintedHeight }) =>
    width === controls[0].width && height === 44 && paintedHeight === 29), JSON.stringify(controls));
  const names = ["Back", "Cancel", "Check executables", "Open and start 1 terminal"];
  assert(names.every((name, index) => name.toLowerCase().includes(controls[index].label.toLowerCase())));
  await footer.getByRole("button", { name: names[0], exact: true }).focus();
  for (const name of names.slice(1)) {
    await page.keyboard.press("Tab");
    assert(await footer.getByRole("button", { name, exact: true }).evaluate((node) => node === document.activeElement));
  }
  const heading = review.getByRole("heading", { name: "Review setup" });
  const headingBox = await heading.boundingBox();
  const reviewBox = await review.boundingBox();
  assert.equal(reviewBox.x, 12);
  assert.equal(headingBox.height, 38);
  assert.equal(await heading.evaluate((node) =>
    node.getBoundingClientRect().x + Number.parseFloat(getComputedStyle(node).paddingLeft)), reviewBox.x + 13);
  const before = headingBox.y;
  await review.getByText("Command details", { exact: true }).click();
  assert(await draft.evaluate((node) => {
    node.scrollTop = node.scrollHeight;
    return node.scrollTop > 0;
  }));
  assert.equal((await heading.boundingBox()).y, before);
  assert.equal((await primary.boundingBox()).y, controls[3].y);
  assert(await primary.evaluate(hit));
  if (capture) await page.screenshot({ path: join(capture, "browser-setup-review-scrolled.png") });
  assert(await review.evaluate((node) => node.scrollWidth <= node.clientWidth));

  await page.setViewportSize({ width: 1100, height: 640 });
  assert.deepEqual(await actions.allInnerTexts(), ["Back", "Cancel", "Check executables", "Open and start 1 terminal"]);
  assert.equal(await actions.evaluateAll((buttons) => new Set(buttons.map((button) => button.offsetTop)).size), 1);
  const visibleControls = review.locator("button:visible, input:visible:not([type=checkbox]), select:visible, textarea:visible, .review-choice .checkbox:visible, #review-command-details summary");
  assert(await visibleControls.evaluateAll((nodes) => nodes.every((node) => node.offsetHeight >= 44)));
  await page.setViewportSize({ width: 320, height: 280 });
  await primary.scrollIntoViewIfNeeded();
  assert(await primary.evaluate(hit));
  await footer.getByRole("button", { name: "Back", exact: true }).click();
  await create.waitFor();
});

test("Enter in workspace composer reviews setup and explicit create-only still validates", async (t) => {
  const { page, calls } = await start(t);
  const opener = page.getByRole("button", { name: "New workspace", exact: true });
  const create = page.getByRole("dialog", { name: "New workspace", exact: true });
  const folder = create.getByLabel("Directory on daemon host");
  const name = create.getByLabel("Name (optional)", { exact: true });
  const mutations = () => calls.filter(({ request }) =>
    ["workspace.create", "workspace.create_manual", "workspace.create_and_provision"].includes(request.action));

  await opener.press("Enter");
  assert.equal(await create.locator("#workspace-advanced").getAttribute("open"), null);
  await folder.fill("/fixture/keyboard-review");
  await name.fill("Keyboard review");
  await name.press("Enter");
  const review = page.getByRole("dialog", { name: "Review setup", exact: true });
  await review.waitFor();
  assert(calls.some(({ request }) => request.action === "setup.inspect" && request.root_dir === "/fixture/keyboard-review"));
  assert.deepEqual(mutations(), []);

  await review.getByRole("button", { name: "Back", exact: true }).press("Enter");
  const createOnly = create.getByRole("button", { name: "Create only", exact: true });
  await folder.clear();
  await createOnly.press("Enter");
  assert(await folder.evaluate((node) => !node.validity.valid && document.activeElement === node));
  assert.deepEqual(mutations(), []);
  await folder.fill("/fixture/keyboard-create");
  await name.clear();
  await createOnly.press("Enter");
  await create.waitFor({ state: "hidden" });
  assert.deepEqual(mutations().map(({ request }) => [request.action, request.root_dir, request.name]),
    [["workspace.create_manual", "/fixture/keyboard-create", "keyboard-create"]]);
});

for (const [colorScheme, focusInk] of [
  ["dark", "rgb(165, 179, 188)"], ["light", "rgb(73, 89, 93)"],
]) {
  test(`focused form controls use an underline in the ${colorScheme} theme`, async (t) => {
    const { page } = await start(t, userWorkspace, (page) => page.emulateMedia({ colorScheme }),
      { deviceScaleFactor: 1.5 });
    const create = page.getByRole("dialog", { name: "New workspace" });
    await page.getByRole("button", { name: "New workspace" }).press("Enter");
    const folder = create.getByLabel("Directory on daemon host");
    await folder.focus();
    const fieldStyle = (node) => {
      const field = node.closest(".workspace-composer-field") ?? node;
      return [document.activeElement === node, getComputedStyle(field).boxShadow,
        getComputedStyle(field).outlineStyle, getComputedStyle(node).outlineStyle];
    };
    const underline = focusInk + " 0px -2px 0px 0px inset";
    assert.deepEqual(await folder.evaluate(fieldStyle), [true, underline, "none", "none"]);
    await create.getByText("Advanced workspace options", { exact: true }).press("Enter");
    const preset = create.getByLabel("Default agent");
    await preset.focus();
    assert.deepEqual(await preset.evaluate(fieldStyle), [true, underline, "none", "none"]);
    const cancel = create.getByRole("button", { name: "Cancel", exact: true });
    await cancel.focus();
    assert.deepEqual(await cancel.evaluate((node) => {
      const style = getComputedStyle(node);
      return [node.matches(":focus-visible"), style.outlineStyle, style.boxShadow];
    }), [true, "none", underline]);
    await page.emulateMedia({ forcedColors: "active" });
    assert(await preset.evaluate((node) => {
      node.focus();
      const style = getComputedStyle(node.closest(".workspace-composer-field") ?? node);
      return style.outlineStyle === "none" && style.borderBlockEndColor !== style.borderBlockStartColor;
    }));
    await page.emulateMedia({ forcedColors: "none" });
    await cancel.press("Enter");
    await page.getByRole("button", { name: "New Git worktree" }).press("Enter");
    const worktree = page.getByRole("dialog", { name: "New Git Worktree" });
    const heading = worktree.getByRole("heading", { name: "New Git Worktree" });
    const header = await heading.evaluate((node) => {
      const row = node.getBoundingClientRect();
      const dialog = node.closest("dialog").getBoundingClientRect();
      const style = getComputedStyle(node);
      const icon = getComputedStyle(node, "::before");
      return {
        inset: row.left - dialog.left + parseFloat(style.paddingLeft),
        height: row.height,
        alignment: style.alignItems,
        iconHeight: icon.height,
        gap: style.columnGap,
      };
    });
    assert.deepEqual(header, { inset: 13, height: 38, alignment: "center", iconHeight: "14px", gap: "7px" });
    const branch = worktree.getByLabel("Branch", { exact: true });
    assert.deepEqual(await branch.evaluate(fieldStyle), [true, underline, "none", "none"]);
    const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
    if (capture) {
      await page.setViewportSize({ width: 816, height: 493 });
      await page.screenshot({ path: join(capture, `browser-worktree-focus-${colorScheme}.png`) });
    }
  });
}

async function assertDialogActionsVisible(dialog, expected) {
  const actions = dialog.locator(".dialog-actions button");
  assert.equal(await actions.count(), expected);
  assert(await actions.evaluateAll((buttons) => buttons.every((button) => {
    const { x, y, width, height } = button.getBoundingClientRect();
    const dialog = button.closest("dialog").getBoundingClientRect();
    return x >= dialog.left && x + width <= dialog.right && y >= dialog.top && y + height <= dialog.bottom &&
      button.contains(document.elementFromPoint(x + width / 2, y + height / 2));
  })), "all dialog actions are visible and reachable");
}

test("short New workspace keeps all actions visible with advanced options open", async (t) => {
  const { page } = await start(t, userWorkspace, undefined, { hasTouch: true });
  await page.setViewportSize({ width: 320, height: 420 });
  await page.getByRole("button", { name: "New workspace" }).click();
  const dialog = page.getByRole("dialog", { name: "New workspace" });
  await dialog.getByText("Advanced workspace options", { exact: true }).click();
  await assertDialogActionsVisible(dialog, 3);
  const footer = dialog.locator(".dialog-actions");
  const bounds = await footer.boundingBox();
  await dialog.getByRole("button", { name: "Open and set up later" }).focus();
  await assertDialogActionsVisible(dialog, 3);
  assert.deepEqual(await footer.boundingBox(), bounds);
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-new-workspace-short.png") });
});

test("long saved Agent presets wrap on phones and launch the exact tapped choice", async (t) => {
  const assignments = ["Europe", "US"].map((region, index) => ({
    name: "Backend staging review with remote tools · " + region,
    id: "agent-saved-" + index, role: "agent", argv: ["codex"],
  }));
  const { page, calls } = await start(t, { ...userWorkspace, setup: assignments }, undefined, { hasTouch: true });
  await page.setViewportSize({ width: 320, height: 420 });
  await page.getByRole("button", { name: "Add agent", exact: true }).tap();
  const dialog = page.getByRole("dialog", { name: "Add agent", exact: true });
  const preset = dialog.getByRole("listbox", { name: "Launch preset" });
  await preset.press("End");
  const option = preset.getByRole("option", { name: /Europe/ });
  assert(await option.evaluate((node) => {
    const style = getComputedStyle(node);
    return style.whiteSpace === "normal" && style.overflowWrap === "anywhere";
  }));
  await assertDialogActionsVisible(dialog, 2);
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-add-agent-saved-presets.png") });
  const { x, y, width, height } = await option.boundingBox();
  assert(height >= 44);
  await page.touchscreen.tap(x + width / 2, y + height / 2);
  assert.equal(await preset.inputValue(), "saved:agent-saved-0");
  await dialog.getByRole("button", { name: "Start terminal", exact: true }).tap();
  await dialog.waitFor({ state: "hidden" });
  assert.equal(calls.find(({ request }) => request.action === "setup.launch_assignment").request.expected.id,
    "agent-saved-0");
});

test("short Add terminal keeps actions visible and restores focus after a failed launch", async (t) => {
  const { page } = await start(t, userWorkspace, undefined, { hasTouch: true });
  await page.setViewportSize({ width: 320, height: 420 });
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  await page.route("**/api/v2/actions/terminal.spawn", async (route) => {
    await held;
    await route.fulfill({ status: 400, json: { error: { code: "spawn_failed", message: "Could not start fixture terminal." } } });
  }, { times: 1 });
  await page.getByRole("button", { name: "Add agent", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Add agent" });
  await assertDialogActionsVisible(dialog, 2);
  await dialog.getByLabel("Launch preset").selectOption("custom");
  const executable = dialog.getByLabel("Executable");
  await executable.fill("fixture-command");
  await dialog.getByText("Advanced launch options", { exact: true }).click();
  await dialog.getByLabel("Environment, NAME=value per line").fill("MODE=fixture");
  await assertDialogActionsVisible(dialog, 2);
  const launch = dialog.getByRole("button", { name: "Start terminal" });
  const status = dialog.locator("#pane-status");
  await launch.press("Enter");
  await status.getByText("Starting terminal…").waitFor();
  assert(await status.evaluate((node) => node === document.activeElement));
  await assertDialogActionsVisible(dialog, 2);
  release();
  await status.getByText("Could not start fixture terminal.").waitFor();
  assert(await launch.evaluate((button) => button === document.activeElement));
  assert.equal(await executable.inputValue(), "fixture-command");
  await assertDialogActionsVisible(dialog, 2);
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-add-terminal-short.png") });
});

test("workspace composer uses compact folder-first fields and omits the empty recent list", async (t) => {
  const { page, calls } = await start(t, userWorkspace, async (page) => {
    await page.route("**/api/v2/actions/workspace.recent", (route) => route.fulfill({ json: {
      cursor: fixture.cursor, result: rpc("RecentProjects", []),
    } }));
  });
  await page.setViewportSize({ width: 1200, height: 820 });
  const [recents] = await Promise.all([
    page.waitForResponse((response) => response.url().endsWith("/workspace.recent")),
    page.getByRole("button", { name: "New workspace" }).click(),
  ]);
  await afterBrowserReply(page, recents);
  const create = page.getByRole("dialog", { name: "New workspace" });
  await create.waitFor();
  const folder = create.getByLabel("Directory on daemon host");
  const name = create.getByLabel("Name (optional)", { exact: true });
  assert(await folder.evaluate((node) => node === document.activeElement));
  assert((await folder.boundingBox()).y < (await name.boundingBox()).y);
  assert.equal(await create.locator("#recent-projects").isVisible(), false);
  const bounds = await create.boundingBox();
  assert.equal(bounds.width, 520);
  assert(bounds.height <= 258);
  const fields = create.locator("#workspace-form .dialog-form-fields > .workspace-composer-field");
  const fieldHeights = () => fields.evaluateAll((nodes) => nodes.map((node) => node.offsetHeight));
  assert.deepEqual(await fieldHeights(), [34, 34]);
  const actions = create.locator(".dialog-actions button");
  const actionSizes = await actions.evaluateAll((nodes) =>
    nodes.map((node) => [node.getBoundingClientRect().top, node.offsetHeight]));
  assert.equal(new Set(actionSizes.map(([top]) => top)).size, 1);
  assert(actionSizes.every(([, height]) => height === 29));
  await page.setViewportSize({ width: 350, height: 720 });
  assert(await create.evaluate((node) => node.scrollWidth <= node.clientWidth));
  assert.deepEqual(await fieldHeights(), [34, 34]);
  assert(await actions.evaluateAll((nodes) => nodes.every((node) => node.offsetHeight === 29)));
  assert.equal(await create.getByRole("button", { name: "Open with default terminals" }).isVisible(), false);
  await create.getByText("Advanced workspace options", { exact: true }).click();
  const agent = create.getByLabel("Default agent");
  const agentHeight = () => agent.evaluate((node) => node.parentElement.offsetHeight);
  assert.equal(await agentHeight(), 34);
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  assert(await page.evaluate(() => matchMedia("(pointer: coarse)").matches));
  assert.deepEqual(await fieldHeights(), [44, 44]);
  assert.equal(await agentHeight(), 44);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: false });
  await agent.selectOption("codex");
  await folder.fill("/fixture/compact");
  await name.fill("Compact project");
  await create.getByRole("button", { name: "Open with default terminals" }).click();
  await page.getByRole("heading", { name: "Compact project" }).waitFor();
  assert.equal(calls.find(({ request }) => request.action === "workspace.create_and_provision").request.options.agent, "codex");
});

test("workspace composer scrolls to older projects without moving the form actions", async (t) => {
  const epoch = 1_800_000_000;
  const projects = [0, 60, 120, 3_600, 7_200, 86_400, 172_800, -60].map((age, index) => ({
    name: `Project ${index + 1}`,
    root_dir: `/long/workspaces/organization/department/team/projects/${index + 1}`,
    last_used: epoch - age,
    has_setup: index === 1,
  }));
  const { page, calls } = await start(t, userWorkspace, async (page) => {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.clock.setFixedTime(new Date(epoch * 1000));
    await page.route("**/api/v2/actions/workspace.recent", (route) => route.fulfill({ json: {
      cursor: fixture.cursor, result: rpc("RecentProjects", projects),
    } }));
  });
  await page.setViewportSize({ width: 440, height: 630 });
  await page.getByRole("button", { name: "New workspace" }).click();
  const dialog = page.getByRole("dialog", { name: "New workspace" });
  const first = dialog.getByRole("button", { name: "Project 1", exact: true });
  const last = dialog.getByRole("button", { name: "Project 8", exact: true });
  await last.waitFor();
  const rows = dialog.locator("#recent-list").getByRole("button");
  const ages = ["just now", "1 minute ago", "2 minutes ago", "1 hour ago", "2 hours ago", "yesterday", "2 days ago", "just now"];
  for (const [index, project] of projects.entries()) {
    const row = rows.nth(index);
    const age = row.getByText(ages[index], { exact: true });
    const path = row.getByText(project.root_dir, { exact: true });
    assert(await path.isVisible(), "A recent project should show its folder");
    assert(await age.isVisible(), "A recent project should show when it was used");
    assert.equal(await row.getAttribute("aria-label"), project.name + (project.has_setup ? " · Open saved setup" : ""));
    assert.equal(await row.getAttribute("aria-description"), project.root_dir + " · " + ages[index]);
    assert.equal((await row.boundingBox()).height, 29);
  }
  await page.setViewportSize({ width: 320, height: 630 });
  assert(await last.evaluate((node) => {
    const row = node.getBoundingClientRect();
    const [name, path, age] = node.children;
    return name.getBoundingClientRect().right <= path.getBoundingClientRect().left &&
      path.getBoundingClientRect().right <= age.getBoundingClientRect().left &&
      age.getBoundingClientRect().right <= row.right &&
      path.scrollWidth > path.clientWidth && getComputedStyle(path).direction === "rtl";
  }), "The compact row keeps the folder suffix and the last-used time visible");
  await page.setViewportSize({ width: 440, height: 630 });
  const actions = dialog.locator(".dialog-actions");
  const actionsBefore = await actions.boundingBox();
  assert(actionsBefore.y + actionsBefore.height <= 630);
  await first.focus();
  for (let index = 1; index < projects.length; index++) await page.keyboard.press("ArrowDown");
  assert(await last.evaluate((node) => node === document.activeElement));
  assert(await last.evaluate((node) => {
    const row = node.getBoundingClientRect();
    const list = node.parentElement.getBoundingClientRect();
    return row.top >= list.top && row.bottom <= list.bottom;
  }));
  assert.deepEqual(await actions.boundingBox(), actionsBefore);
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-workspace-recent-projects.png") });
  await last.press("Enter");
  assert.equal(await dialog.getByLabel("Directory on daemon host").inputValue(), projects[7].root_dir);
  await dialog.getByRole("button", { name: "Project 2 · Open saved setup", exact: true }).click();
  await page.getByRole("dialog", { name: "Review setup" }).waitFor();
  assert(calls.some(({ request }) => request.action === "setup.inspect" && request.root_dir === projects[1].root_dir));
});

test("recent projects with the same name show their distinguishing folders at phone width", async (t) => {
  const epoch = 1_800_000_000;
  const folders = ["team-a", "team-b"];
  const projects = folders.map((team) => ({
    name: "API", root_dir: `/srv/${team}/projects/daedalus-suite/services/api`,
    last_used: epoch, has_setup: true,
  }));
  const { page, calls } = await start(t, userWorkspace, async (page) => {
    await page.clock.setFixedTime(new Date(epoch * 1000));
    await page.route("**/api/v2/actions/workspace.recent", (route) => route.fulfill({ json: {
      cursor: fixture.cursor, result: rpc("RecentProjects", projects),
    } }));
  }, { hasTouch: true });
  await page.setViewportSize({ width: 320, height: 640 });
  await page.getByRole("button", { name: "New workspace", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "New workspace", exact: true });
  const rows = dialog.getByRole("button", { name: "API · Open saved setup", exact: true });
  await rows.last().waitFor();
  assert.equal(await rows.count(), 2);

  for (const [index, team] of folders.entries()) {
    const row = rows.nth(index);
    assert.equal(await row.getAttribute("aria-description"), projects[index].root_dir + " · just now");
    assert.equal(await row.locator(".recent-project-name").textContent(), "API");
    assert(await row.evaluate((node) => getComputedStyle(node, "::before").maskImage.includes("/save.svg")));
    const path = row.locator(".recent-project-path");
    assert(await path.evaluate((node, prefix) => {
      const text = node.querySelector("bdi").firstChild;
      const start = text.textContent.indexOf(prefix);
      if (start < 0) return false;
      const range = document.createRange();
      range.setStart(text, start);
      range.setEnd(text, start + prefix.length);
      const full = node.getBoundingClientRect();
      const visible = range.getBoundingClientRect();
      return visible.left >= full.left && visible.right <= full.right;
    }, team), `${team} is fully visible inside its path column`);
  }
  await assertDialogActionsVisible(dialog, 3);
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-recent-project-folders.png") });
  await rows.last().press("Enter");
  await page.getByRole("dialog", { name: "Review setup" }).waitFor();
  assert(calls.some(({ request }) => request.action === "setup.inspect" && request.root_dir === projects[1].root_dir));
});

test("recent project refresh keeps cached rows and the workspace draft through failure and retry", async (t) => {
  const { page } = await start(t, userWorkspace, (page) => page.emulateMedia({ colorScheme: "dark" }));
  await page.setViewportSize({ width: 320, height: 640 });
  const opener = page.getByRole("button", { name: "New workspace", exact: true });
  const dialog = page.getByRole("dialog", { name: "New workspace", exact: true });
  const cached = dialog.getByRole("button", { name: userWorkspace.name, exact: true });
  await opener.click();
  await cached.waitFor();
  await dialog.getByRole("button", { name: "Cancel", exact: true }).click();

  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  await page.route("**/api/v2/actions/workspace.recent", async (route) => {
    await held;
    await route.fulfill({ status: 500, json: { error: { code: "io_error", message: "Fixture recent history unavailable." } } });
  }, { times: 1 });
  await opener.click();
  const status = dialog.locator("#recent-status");
  await status.getByText("Loading recent projects…", { exact: true }).waitFor({ timeout: 3000 });
  assert(await cached.isVisible());
  const folder = dialog.getByLabel("Directory on daemon host");
  await folder.fill("/fixture/draft");
  release();
  await status.getByText("Could not load recent projects.", { exact: true }).waitFor();
  assert(await cached.isVisible());
  assert.equal(await folder.inputValue(), "/fixture/draft");
  assert(await folder.evaluate((node) => node === document.activeElement));
  const retry = dialog.getByRole("button", { name: "Retry recent projects", exact: true });
  assert(await retry.evaluate((node) => {
    const text = document.createRange();
    text.selectNodeContents(node);
    return [...text.getClientRects()].filter((line) => line.width > 0).length === 1;
  }));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-recent-projects-failed.png") });

  await page.route("**/api/v2/actions/workspace.recent", (route) => route.fulfill({ json: {
    cursor: fixture.cursor,
    result: rpc("RecentProjects", [{ name: "Refreshed project", root_dir: "/fixture/refreshed", has_setup: false }]),
  } }), { times: 1 });
  await retry.press("Enter");
  await dialog.getByRole("button", { name: "Refreshed project", exact: true }).waitFor();
  assert.equal(await status.textContent(), "");
  assert.equal(await folder.inputValue(), "/fixture/draft");
  assert(await folder.evaluate((node) => node === document.activeElement));
});

for (const action of ["workspace.recent", "worktree.list"]) {
  for (const outcome of ["success", "failure"]) {
    test(`an older ${action} ${outcome} cannot overwrite a reopened dialog`, async (t) => {
      let release;
      const held = new Promise((resolve) => { release = resolve; });
      t.after(release);
      const { page } = await start(t);
      const recent = action === "workspace.recent";
      const opener = recent ? page.getByRole("button", { name: "New workspace" }) : page.locator("#quick-worktrees");
      const dialog = page.getByRole("dialog", { name: recent ? "New workspace" : "New Git Worktree", exact: true });
      let pending = false;
      await page.route(`**/api/v2/actions/${action}`, async (route) => {
        pending = true;
        await held;
        const headers = { "x-fixture-held": "true" };
        if (outcome === "failure") {
          await route.fulfill({ headers, status: 500, json: { error: { code: "io_error", message: "Old directory request failed." } } });
        } else {
          const stale = recent ? rpc("RecentProjects", [{ name: "Old project", root_dir: "/fixture/old", has_setup: false }]) :
            rpc("Worktrees", [{ path: "/fixture/old", branch: "old-branch", head: "abc", is_primary: false, is_detached: false }]);
          await route.fulfill({ headers, json: { result: stale, cursor: fixture.cursor } });
        }
      }, { times: 1 });
      await opener.click();
      await poll(() => pending);
      await dialog.getByRole("button", { name: "Cancel" }).click();
      await opener.click();
      const current = dialog.getByRole("button", { name: recent ? userWorkspace.name : /main · Primary checkout/ });
      await current.waitFor();
      const late = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
      release();
      await afterBrowserReply(page, await late);
      assert.equal(await current.count(), 1);
      assert.equal(await dialog.getByText(/Old project|old-branch|Old directory request failed/).count(), 0);
    });
  }
}

test("Use template updates while the workspace baseline loads and when Settings is reopened", async (t) => {
  const { page } = await start(t, userWorkspace, (_, state) => {
    state.library = { revision: 2, templates: [{ id: "health", name: "Health", definition: { display: { elements: [] } } }] };
  });
  await page.getByRole("heading", { name: userWorkspace.name }).waitFor();
  await page.evaluate(() => refreshWorkspaceSurface(workspaceId, true));
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  for (let visit = 0; visit < 2; visit++) {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    await page.route("**/api/v2/actions/settings.get", async (route) => {
      const response = await route.fetch();
      await held;
      await route.fulfill({ response });
    }, { times: 1 });
    await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
    await settings.getByRole("button", { name: "Templates", exact: true }).click();
    const use = settings.getByRole("button", { name: "Use template" });
    await use.waitFor();
    assert(await use.isDisabled());
    release();
    await settings.getByText("Loading workspace settings…").waitFor({ state: "hidden" });
    assert(await use.isEnabled());
    await settings.getByRole("button", { name: "Close" }).click();
  }
});

test("Templates lists the same built-in choices shown in desktop Settings", async (t) => {
  const builtins = [
    ["git-worktree", "Git Worktree"], ["cargo-test", "Cargo Test"], ["cargo-check", "Cargo Check"],
    ["clippy", "Clippy"], ["dev-server", "Dev Server"], ["docker-compose", "Docker Compose"],
    ["custom-status", "Custom Status"],
  ];
  const { page } = await start(t, userWorkspace, (_, state) => {
    state.library = {
      revision: 0,
      templates: builtins.map(([id, name]) => ({ id, name, definition: { display: { elements: [] } } })),
    };
  }, { deviceScaleFactor: 1.5, ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 816, height: 568 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Templates", exact: true }).click();
  const library = settings.getByRole("region", { name: "Widget template library" });
  const newTemplate = await library.getByRole("button", { name: "New template", exact: true }).boundingBox();
  const review = await library.getByRole("button", { name: "Review template file", exact: true }).boundingBox();
  assert(newTemplate.x < review.x && newTemplate.y === review.y && newTemplate.height === review.height);
  const choices = library.getByRole("group", { name: "Choose template" });
  await choices.getByRole("button", { name: "Custom Status" }).waitFor();
  assert.deepEqual(await choices.getByRole("button").allTextContents(), builtins.map(([, name]) => name));
  const cargo = choices.getByRole("button", { name: "Cargo Test", exact: true });
  await cargo.press("Enter");
  assert.equal(await cargo.getAttribute("aria-current"), "true");
  assert(await cargo.evaluate((choice) => choice === document.activeElement));
  const actions = library.getByRole("group", { name: "Manage template" });
  const expected = [
    ["Use template", "add"], ["Edit template", "edit"], ["Export template TOML", "sharing"], ["Remove template", "close"],
  ];
  assert.deepEqual(await Promise.all((await actions.getByRole("button").all()).map((control) => control.innerText())), expected.map(([label]) => label));
  const boxes = [];
  for (const [label, icon] of expected) {
    const control = actions.getByRole("button", { name: label, exact: true });
    assert.equal(await control.getAttribute("data-icon"), icon);
    boxes.push(await control.boundingBox());
  }
  assert(boxes[0].x < boxes[1].x && boxes[0].y === boxes[1].y);
  assert(boxes[2].x < boxes[3].x && boxes[2].y === boxes[3].y && boxes[2].y > boxes[0].y);
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  const compact = [
    ["Review template file", "Review file", "folder"], ["Export template TOML", "Export TOML", "sharing"],
    ["Remove template", "Remove", "close"],
  ];
  for (const width of [320, 360, 400]) {
    await page.setViewportSize({ width, height: 640 });
    for (const [label, caption, glyph] of compact) {
      const control = library.getByRole("button", { name: label, exact: true });
      assert.equal(await control.innerText(), caption, `caption at ${width}px`);
      assert(await control.evaluate((button, icon) => {
        const rect = button.getBoundingClientRect();
        const text = document.createRange();
        const painted = [...button.children].find((child) => child.getClientRects().length);
        text.selectNodeContents(painted ?? button);
        return rect.height === 29 && text.getClientRects().length === 1 &&
          getComputedStyle(button, "::before").maskImage.includes(`/workbench-icons/${icon}.svg`);
      }, glyph), `${label} should fit in the standard button at ${width}px`);
    }
    if (capture && width === 320) {
      await actions.scrollIntoViewIfNeeded();
      await page.screenshot({ path: join(capture, "browser-widget-templates-compact.png") });
    }
  }
  await page.setViewportSize({ width: 816, height: 568 });
  const editor = page.getByRole("dialog", { name: "Edit template", exact: true });
  await actions.getByRole("button", { name: "Edit template", exact: true }).press("Enter");
  assert.equal(await editor.getByLabel("Widget name").inputValue(), "Cargo Test");
  for (const [left, right] of [
    ["Executable", "Published status key"], ["Refresh seconds", "Output"],
  ]) {
    const first = await editor.getByLabel(left, { exact: true }).boundingBox();
    const second = await editor.getByLabel(right, { exact: true }).boundingBox();
    assert(first.x < second.x && Math.abs(first.y - second.y) < 1, `${left} and ${right} should share a row`);
  }
  const caption = editor.getByLabel("Published status key", { exact: true }).locator("..").getByText("Published status key");
  assert(await caption.evaluate((node) => {
    const range = document.createRange();
    range.selectNodeContents(node);
    return range.getClientRects().length === 1;
  }), "The published status key caption should fit on one line");
  await editor.getByRole("button", { name: "Back to Settings", exact: true }).click();
  assert(await cargo.evaluate((choice) => choice === document.activeElement));
  await choices.getByRole("button", { name: "Git Worktree", exact: true }).click();
  const screenshot = screenshotPath("browser-widget-templates.png");
  if (screenshot) await settings.screenshot({ path: screenshot });
  const editorImage = screenshotPath("browser-template-editor.png");
  if (editorImage) {
    await library.getByRole("button", { name: "New template", exact: true }).click();
    const draft = page.getByRole("dialog", { name: "New template", exact: true });
    await draft.getByLabel("Widget name").waitFor();
    await draft.screenshot({ path: editorImage });
  }
});

test("the terminal fills the desktop work area and fits the PTY it controls", async (t) => {
  const { page, calls } = await start(t);
  await page.setViewportSize({ width: 2400, height: 1000 });
  const viewport = page.locator("#terminal-viewport");
  await viewport.getByText("Initial text", { exact: false }).waitFor();
  const rail = await page.locator(".rail").boundingBox();
  const surface = await page.locator("#terminal-area").boundingBox();
  const box = await viewport.boundingBox();
  assert.equal(surface.x, rail.x + rail.width, "the terminal meets the workspace rail");
  assert.equal(surface.y, rail.y, "the terminal and rail begin on the same row");
  assert.equal(surface.x + surface.width, 2400, "the terminal reaches the right edge of the window");
  assert.equal(surface.y + surface.height, 1000, "the terminal reaches the bottom of the window");
  assert(box.x + box.width > 2350, "the terminal reaches the right edge of the work area");
  assert(box.y + box.height > 925, "the terminal reaches the bottom of the work area");

  await page.getByRole("button", { name: "Take control of size" }).click();
  const sizes = () => calls.filter(({ request }) => request.action === "terminal.resize").map(({ request }) => request);
  await poll(() => sizes().length === 1);
  await page.waitForFunction(() => document.activeElement?.id === "terminal-capture");
  const initial = sizes()[0];
  await page.setViewportSize({ width: 1440, height: 820 });
  await poll(() => sizes().length === 2);
  assert(sizes()[1].cols < initial.cols);
  assert(sizes()[1].rows < initial.rows);
});

test("Split keeps the active terminal in its role slot at intermediate widths", async (t) => {
  const { page, calls } = await start(t);
  await page.setViewportSize({ width: 900, height: 760 });
  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  const capture = page.locator("#terminal-capture");
  const runner = page.getByRole("region", { name: "Runner terminal", exact: true });
  const empty = page.getByRole("region", { name: "Service terminal", exact: true });
  const primary = page.locator("#terminal-area");
  const before = await runner.boundingBox();
  assert(before.x > (await primary.boundingBox()).x);
  assert(before.y + before.height <= 760);
  assert((await empty.boundingBox()).y < before.y);
  const input = await capture.elementHandle();
  await runner.getByRole("button", { name: "Focus Runner terminal" }).press("Enter");
  await page.waitForFunction(() => document.getElementById("terminal-layout").dataset.activeRole === "runner");
  const after = await primary.boundingBox();
  assert(Math.abs(after.x - before.x) <= 1 && Math.abs(after.y - before.y) <= 1);
  assert(await input.evaluate((node) => node.isConnected && document.activeElement === node));
  assert(!calls.some(({ request }) => request.action === "terminal.resize"));

  await page.setViewportSize({ width: 320, height: 760 });
  const agent = page.getByRole("region", { name: "Agent terminal", exact: true });
  assert((await agent.boundingBox()).y < (await empty.boundingBox()).y);
  assert((await empty.boundingBox()).y < (await primary.boundingBox()).y);
  assert(await input.evaluate((node) => document.activeElement === node));
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await page.getByRole("button", { name: "Focus terminal", exact: true }).click();
  assert.equal(await page.locator("#terminal-layout").getAttribute("data-active-role"), null);
});

for (const rightRow of [150, 620, 850]) {
  test(`the service and runner use the saved vertical split ${rightRow} without overlap`, async (t) => {
    const [agent, runner] = userWorkspace.panes;
    const service = { ...runner, id: "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb", role: "service" };
    const workspace = { ...userWorkspace, panes: [agent, runner, service] };
    const { page } = await start(t, workspace, (_page, state) => {
      state.settings.document.layout = { split_view: true, splits: { right_row: rightRow } };
    });
    await page.setViewportSize({ width: 1440, height: 610 });
    const companion = page.getByRole("complementary", { name: "Other terminals" });
    await companion.getByRole("button", { name: "Focus Service terminal" }).waitFor();
    const geometry = await companion.locator(".split-pane").evaluateAll(([upper, lower]) => {
      const service = upper.getBoundingClientRect();
      const runner = lower.getBoundingClientRect();
      return {
        order: [upper, lower].map((pane) => pane.getAttribute("aria-label")),
        fraction: service.height / (service.height + runner.height),
        gap: runner.top - service.bottom,
      };
    });
    assert.deepEqual(geometry.order, ["Service terminal", "Runner terminal"]);
    assert(Math.abs(geometry.fraction - rightRow / 1000) < 0.01);
    assert.equal(geometry.gap, 8);
    assert.equal(await page.locator(".terminal-header").evaluate((node) => node.offsetHeight), 36);
    await page.emulateMedia({ forcedColors: "active" });
    const find = page.getByRole("button", { name: "Find", exact: true });
    assert.equal(await find.evaluate((node) => getComputedStyle(node, "::before").forcedColorAdjust), "none");
  });
}

test("ANSI backgrounds paint to the boundary of neighboring terminal rows", async (t) => {
  const { page } = await start(t);
  const runs = page.getByText("Claude-style background", { exact: true });
  await runs.last().waitFor();
  const bounds = await runs.evaluateAll((nodes) => nodes.map((node) => {
    const { top, bottom } = node.getBoundingClientRect();
    const row = node.parentElement.getBoundingClientRect();
    return { top, bottom, rowTop: row.top, rowBottom: row.bottom, color: getComputedStyle(node).backgroundColor };
  }));
  assert.equal(bounds.length, 2);
  for (const run of bounds) {
    assert.equal(run.color, "rgb(39, 51, 68)");
    assert.equal(run.top, run.rowTop);
    assert.equal(run.bottom, run.rowBottom);
  }
  assert.equal(bounds[0].bottom, bounds[1].top);
});

test("Terminal keeps theme-default ink readable over ANSI backgrounds", async (t) => {
  const { page } = await start(t, userWorkspace, (_, state) => {
    const colored = (text, fg, bg, flags = "") => {
      const line = row(text, 0, 12);
      for (const cell of line.cells) Object.assign(cell, { fg, bg, flags });
      return line;
    };
    const linked = colored("Linked line Explicit ink", "Default", { Rgb: [39, 51, 68] });
    linked.links = [{ start: 0, end: 11, url: "https://example.test/guide" }];
    for (const cell of linked.cells.slice(12)) cell.fg = { Rgb: [41, 52, 69] };
    state.copyRows = [
      colored("RGB background", "Default", { Rgb: [39, 51, 68] }),
      colored("Indexed background", "Default", { Indexed: 0 }),
      colored("Inverse background", { Indexed: 231 }, "Default", "INVERSE"),
      linked,
    ].map((line, index) => ({ ...line, row_index: index, abs_row: 12 + index }));
  });
  const screen = page.locator("#screen");
  const rgb = screen.locator('[data-row="12"] .terminal-cells').last();
  const indexed = screen.getByText("Indexed background", { exact: true });
  const inverse = screen.getByText("Inverse background", { exact: true });
  const link = screen.getByRole("link", { name: "Linked line", exact: true });
  const explicit = screen.getByText("Explicit ink", { exact: true });
  const colors = (run) => run.evaluate((node) => {
    const style = getComputedStyle(node);
    return [style.color, style.backgroundColor];
  });
  await page.emulateMedia({ colorScheme: "dark" });
  await rgb.waitFor();
  assert.deepEqual(await colors(rgb), ["rgb(237, 242, 248)", "rgb(39, 51, 68)"]);
  assert.deepEqual(await colors(indexed), ["rgb(237, 242, 248)", "rgb(16, 20, 25)"]);
  assert.deepEqual(await colors(inverse), ["rgb(11, 16, 21)", "rgb(255, 255, 255)"]);
  assert.deepEqual(await colors(link), ["rgb(59, 255, 158)", "rgb(39, 51, 68)"]);
  await page.getByRole("button", { name: "Switch to light theme", exact: true }).click();
  assert.deepEqual(await colors(rgb), ["rgb(255, 255, 255)", "rgb(39, 51, 68)"]);
  assert.deepEqual(await colors(indexed), ["rgb(255, 255, 255)", "rgb(22, 35, 48)"]);
  assert.deepEqual(await colors(inverse), ["rgb(0, 0, 0)", "rgb(255, 255, 255)"]);
  assert.deepEqual(await colors(link), ["rgb(255, 255, 255)", "rgb(39, 51, 68)"]);
  assert.deepEqual(await colors(explicit), ["rgb(41, 52, 69)", "rgb(39, 51, 68)"]);

  await page.route("**/api/v2/actions/terminal.search", async (route) => {
    const response = await route.fetch();
    const body = await response.json();
    body.result.value.SearchMatches.matches = [{ abs_row: 13, start_col: 0, end_col: 18 }];
    await route.fulfill({ response, json: body });
  });
  await page.getByRole("button", { name: "Find", exact: true }).click();
  const query = page.getByLabel("Find terminal text");
  await query.fill("Indexed background");
  await query.press("Enter");
  const match = screen.locator(".terminal-match-active");
  await match.waitFor();
  assert.deepEqual(await colors(match), ["rgb(255, 255, 255)", "rgb(22, 35, 48)"]);
  assert.deepEqual(await match.evaluate((node) => {
    const { backgroundImage, boxShadow, color } = getComputedStyle(node);
    return [backgroundImage, boxShadow.startsWith(color)];
  }), ["none", true], "Find marks ANSI backgrounds without tinting beneath the terminal ink");
});

for (const rejectEveryAttempt of [false, true]) {
  test(`an owned resize retries unchanged dimensions with a bounded allowance (${rejectEveryAttempt ? "failure" : "recovery"})`, async (t) => {
    const { page, calls } = await start(t);
    let attempts = 0;
    await page.route("**/api/v2/actions/terminal.resize", async (route) => {
      const response = await route.fetch();
      if (++attempts === 1 || rejectEveryAttempt) {
        await route.fulfill({ status: 400, json: { error: { code: "io_error", message: "Resize failed." } } });
      } else {
        await route.fulfill({ response });
      }
    });
    await page.getByRole("button", { name: "Take control of size" }).click();
    const resizes = () => calls.filter(({ request }) => request.action === "terminal.resize").map(({ request }) => request);
    await poll(() => resizes().length === 2);
    assert.deepEqual(resizes()[0], resizes()[1]);
    // Another observer notification for the same geometry cannot restart the retry budget.
    await page.evaluate(() => scheduleResize());
    await page.waitForTimeout(400);
    assert.equal(resizes().length, 2);
  });
}

test("losing resize ownership suppresses the pending failure and retry", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const { page, calls, state } = await start(t);
  await page.route("**/api/v2/actions/terminal.resize", async (route) => {
    await route.fetch();
    await held;
    await route.fulfill({ status: 400, json: { error: { code: "io_error", message: "Old resize failed." } } });
  });
  await page.getByRole("button", { name: "Take control of size" }).click();
  const resizes = () => calls.filter(({ request }) => request.action === "terminal.resize");
  await poll(() => resizes().length === 1);
  state.owner = "77777777-7777-4777-8777-777777777777";
  await page.getByText(/Size controlled by another session/).waitFor();
  const failed = page.waitForResponse((response) => response.url().endsWith("/terminal.resize"));
  release();
  await afterBrowserReply(page, await failed);
  assert.equal(await page.locator("#status").textContent(), "");
  await page.evaluate(() => scheduleResize());
  await page.waitForTimeout(400);
  assert.equal(resizes().length, 1);
});

test("owned resize flights are independent across panes and ordered on return", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const { page, calls } = await start(t);
  const resizes = () => calls.filter(({ request }) => request.action === "terminal.resize").map(({ request }) => request);
  await page.setViewportSize({ width: 1700, height: 950 });
  await page.route("**/api/v2/actions/terminal.resize", async (route) => {
    const first = resizes().length === 0;
    const response = await route.fetch();
    if (first) await held;
    await route.fulfill({ response });
  });
  await page.getByTestId("terminal-output").getByText("Initial text").waitFor();
  await page.getByRole("button", { name: "Take control of size" }).click();
  await poll(() => resizes().length === 1);
  await page.getByRole("button", { name: "Runner", exact: true }).click();
  await poll(() => resizes().some(({ pane_id }) => pane_id === secondPane));
  await page.setViewportSize({ width: 1440, height: 820 });
  await page.getByRole("button", { name: "Agent", exact: true }).click();
  await page.getByTestId("terminal-output").getByText("Initial text").waitFor();
  await page.evaluate(() => resizeOwnedTerminal());
  assert.equal(resizes().filter(({ pane_id }) => pane_id === fixture.pane).length, 1);
  release();
  await poll(() => resizes().filter(({ pane_id }) => pane_id === fixture.pane).length === 2);
  const [older, newer] = resizes().filter(({ pane_id }) => pane_id === fixture.pane);
  assert(newer.cols < older.cols && newer.rows < older.rows);
});

for (const heldAction of ["terminal.updates", "terminal.snapshot"]) {
  test(`a held ${heldAction} reply cannot delay reads for a newly selected pane`, async (t) => {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    let firstHeld = false;
    const { page, calls } = await start(t, userWorkspace, async (page, state) => {
      state.snapshotFallback = heldAction === "terminal.snapshot";
      await page.route(`**/api/v2/actions/${heldAction}`, async (route) => {
        const request = route.request().postDataJSON().request;
        assert.equal(request.pane_id, fixture.pane);
        const response = await route.fetch();
        firstHeld = true;
        await held;
        await route.fulfill({ response });
      }, { times: 1 });
    });
    await poll(() => firstHeld);
    await page.getByRole("button", { name: "Runner", exact: true }).click();
    await page.getByTestId("terminal-output").getByText("Initial text").waitFor();
    assert(calls.some(({ request }) => request.action === "terminal.updates" && request.pane_id === secondPane));
    const previousReply = page.waitForResponse((response) => response.url().endsWith(`/${heldAction}`) &&
      response.request().postDataJSON()?.request.pane_id === fixture.pane);
    release();
    await afterBrowserReply(page, await previousReply);
    assert.equal(await page.getByTestId("terminal-output").getByText("Fallback snapshot").count(), 0);
    assert.equal(await page.locator("#pane-id").textContent(), secondPane);
  });
}

test("input availability follows exited, live and unselected panes immediately", async (t) => {
  const workspace = { ...userWorkspace, panes: [userWorkspace.panes[0], {
    ...userWorkspace.panes[1], status: { exited: { code: 0 } },
  }] };
  const { page, calls, state } = await start(t, workspace);
  const live = page.getByRole("button", { name: "Agent", exact: true });
  const exited = page.getByRole("button", { name: "Exited 0 · Runner", exact: true });
  const capture = page.getByRole("textbox", { name: "Interactive terminal" });
  await exited.click();
  assert.equal(await capture.getAttribute("readonly"), "");
  await live.click();
  assert.equal(await capture.getAttribute("readonly"), null);
  await capture.press("a");
  await exited.click();
  assert.equal(await capture.getAttribute("readonly"), "");
  await capture.press("b");
  const writes = () => calls.filter(({ request }) => request.action === "terminal.input").map(({ request }) => request);
  await poll(() => writes().length >= 1);
  assert.deepEqual(writes().map(({ pane_id, text }) => [pane_id, text]), [[fixture.pane, "a"]]);
  state.workspace = userWorkspace;
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await capture.getAttribute("readonly"), null);
  assert.equal(await page.locator("#pane-id").textContent(), secondPane);
  state.workspace = { ...workspace, panes: [] };
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await page.locator("#terminal-capture").getAttribute("readonly"), "");
});

async function selectTerminalRange(page, surface, start, end, reverse = false) {
  await page.locator(surface).evaluate((output, { start, end, reverse }) => {
    const boundary = ([index, offset]) => {
      const walker = document.createTreeWalker(output.children[index], NodeFilter.SHOW_TEXT);
      for (let node = walker.nextNode(); node; node = walker.nextNode()) {
        if (offset <= node.length) return [node, offset];
        offset -= node.length;
      }
      throw new Error("The terminal selection fixture has an invalid offset.");
    };
    const first = boundary(start);
    const last = boundary(end);
    getSelection().setBaseAndExtent(...(reverse ? [...last, ...first] : [...first, ...last]));
  }, { start, end, reverse });
}

function terminalClipboardEvent(surface) {
  return surface.evaluate((node) => {
    const clipboardData = new DataTransfer();
    clipboardData.setData("text/plain", "Untouched");
    const event = new ClipboardEvent("copy", { bubbles: true, cancelable: true, clipboardData });
    node.dispatchEvent(event);
    return { prevented: event.defaultPrevented, text: clipboardData.getData("text/plain") };
  });
}

test("terminal Copy normalizes soft wraps through DOM, keyboard, and menu", async (t) => {
  const { page } = await start(t, userWorkspace, (_, state) => {
    state.copyRows = [
      { ...row("path/   ", 0, 12), wraps: true, wrap_column: 5 },
      row("file ", 1, 13), row("next", 2, 14), row("unused", 3, 15),
    ];
  });
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
  const output = page.getByTestId("terminal-output");
  await output.getByText("next", { exact: true }).waitFor();
  const expected = "path/file \nnext";
  await selectTerminalRange(page, "#screen", [0, 0], [2, 4]);
  assert.deepEqual(await terminalClipboardEvent(output), { prevented: true, text: expected });

  await page.getByRole("textbox", { name: "Interactive terminal" }).focus();
  await selectTerminalRange(page, "#screen", [0, 0], [2, 4]);
  await page.keyboard.press("Control+c");
  await page.getByTestId("workbench-status").getByText("Terminal selection copied.").waitFor();
  assert.equal(await page.evaluate(() => navigator.clipboard.readText()), expected);

  await page.evaluate(() => navigator.clipboard.writeText("Untouched"));
  await selectTerminalRange(page, "#screen", [0, 0], [2, 4]);
  await page.getByRole("button", { name: "Terminal actions" }).click();
  await page.getByRole("button", { name: "Copy selection" }).click();
  await page.waitForFunction(async (text) => await navigator.clipboard.readText() === text, expected);
});

test("terminal Copy honors UTF-16 cell offsets, legacy padding, and independent Split selections", async (t) => {
  const wide = "👩‍💻";
  const first = row("x     ", 0, 12);
  first.wraps = true;
  first.wrap_column = 4;
  first.cells[1] = { ...first.cells[1], text: wide, width: 2 };
  first.cells[2] = { ...first.cells[2], text: "", width: 0 };
  const next = row("file  ", 1, 13);
  next.wraps = true;
  const third = row("Z ", 2, 14);
  const { page } = await start(t, userWorkspace, (_, state) => {
    state.copyRows = [first, next, third, row("tail", 3, 15)];
  });
  const output = page.getByTestId("terminal-output");
  await output.getByText("tail", { exact: true }).waitFor();
  await selectTerminalRange(page, "#screen", [0, 1], [3, 2], true);
  assert.deepEqual(await terminalClipboardEvent(output), { prevented: true, text: wide + " file  Z \nta" });
  await selectTerminalRange(page, "#screen", [0, 3], [0, 1 + wide.length]);
  assert.deepEqual(await terminalClipboardEvent(output), { prevented: true, text: wide.slice(2) });
  await selectTerminalRange(page, "#screen", [0, 2 + wide.length], [0, 4 + wide.length]);
  assert.deepEqual(await terminalClipboardEvent(output), { prevented: true, text: "" });

  await page.evaluate(() => getSelection().removeAllRanges());
  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  const passive = page.getByRole("region", { name: "Runner terminal" }).locator("pre");
  await passive.getByText("tail", { exact: true }).waitFor();
  await selectTerminalRange(page, "#split-terminals pre", [0, 1], [3, 2]);
  assert.deepEqual(await terminalClipboardEvent(passive), { prevented: true, text: wide + " file  Z \nta" });
  await passive.evaluate((node) => {
    const first = document.querySelector("#screen .terminal-cells").firstChild;
    const last = node.querySelector(".terminal-cells").firstChild;
    getSelection().setBaseAndExtent(first, 0, last, last.length);
  });
  assert.deepEqual(await terminalClipboardEvent(passive), { prevented: false, text: "Untouched" });

  await page.getByRole("button", { name: "Find", exact: true }).click();
  const query = page.getByLabel("Find terminal text");
  await query.fill("query text");
  await query.selectText();
  await selectTerminalRange(page, "#screen", [1, 0], [1, 4]);
  assert.deepEqual(await terminalClipboardEvent(query), { prevented: false, text: "Untouched" });
});

test("terminal cursor keys honor application mode in snapshots and deltas", async (t) => {
  const { page, calls, state } = await start(t, userWorkspace, (_, state) => { state.applicationCursor = true; });
  const output = page.getByTestId("terminal-output");
  await output.getByText("Initial text").waitFor();
  const capture = page.getByRole("textbox", { name: "Interactive terminal" });
  const bytes = () => calls.filter(({ request }) => request.action === "terminal.send_bytes")
    .map(({ request }) => Buffer.from(request.data).toString()).join("");
  for (const key of ["ArrowUp", "ArrowDown", "ArrowRight", "ArrowLeft", "Home", "End",
    "Shift+ArrowUp", "Control+Home", "Alt+End"]) await capture.press(key);
  const application = "\x1bOA\x1bOB\x1bOC\x1bOD\x1bOH\x1bOF\x1b[1;2A\x1b[1;5H\x1b[1;3F";
  await poll(() => bytes().length >= application.length);
  assert.equal(bytes(), application);
  state.applicationCursor = false;
  state.sendDelta = true;
  await output.getByText("Delta arrived").waitFor();
  for (const key of ["ArrowUp", "Home", "End"]) await capture.press(key);
  const normal = "\x1b[A\x1b[H\x1b[F";
  await poll(() => bytes().length >= application.length + normal.length);
  assert.equal(bytes(), application + normal);
});

test("the close shortcut confirms the selected terminal without forwarding Ctrl+X", async (t) => {
  const { page, calls } = await start(t, userWorkspace);
  const capture = page.getByRole("textbox", { name: "Interactive terminal" });
  await page.getByTestId("terminal-output").getByText("Initial text").waitFor();
  const writes = () => calls.filter(({ request }) => request.action === "terminal.send_bytes")
    .map(({ request }) => request.data);
  await capture.press("Control+x");
  await poll(() => writes().length > 0);
  assert.deepEqual(writes(), [[24]]);

  const dialog = page.getByRole("dialog", { name: "Close terminal?" });
  await capture.press("Control+Shift+X");
  await dialog.waitFor();
  const cancel = dialog.getByRole("button", { name: "Cancel", exact: true });
  await cancel.focus();
  await page.keyboard.down("Control");
  await page.keyboard.down("Shift");
  await page.keyboard.down("X");
  await page.keyboard.down("X");
  await page.keyboard.up("X");
  await page.keyboard.up("Shift");
  await page.keyboard.up("Control");
  assert(await cancel.evaluate((node) => node === document.activeElement));
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  await page.waitForFunction(() => document.activeElement === document.getElementById("terminal-capture"));
  await capture.press("Control+x");
  await poll(() => writes().flat().length >= 2);
  assert.deepEqual(writes().flat(), [24, 24]);
  assert(!calls.some(({ request }) => request.action === "terminal.close"));
});

test("terminal tabs leave modified arrow navigation to the browser", async (t) => {
  const { page } = await start(t);
  const agent = page.getByTestId("terminal-" + fixture.pane);
  const runner = page.getByTestId("terminal-" + secondPane);
  await agent.waitFor();
  await agent.focus();
  const focusIsOn = (tab) => tab.evaluate((node) => node === document.activeElement);
  const dispatch = (tab, properties) => tab.evaluate((node, properties) => node.dispatchEvent(
    new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...properties }),
  ), properties);
  assert(await dispatch(agent, { key: "ArrowLeft", altKey: true }));
  assert(await dispatch(agent, { key: "ArrowRight", isComposing: true }));
  assert.equal(await agent.getAttribute("aria-current"), "true");
  assert(await focusIsOn(agent));
  await page.keyboard.press("ArrowRight");
  assert.equal(await runner.getAttribute("aria-current"), "true");
  assert(await focusIsOn(runner));
  assert(await dispatch(runner, { key: "ArrowRight", ctrlKey: true }));
  assert.equal(await runner.getAttribute("aria-current"), "true");
  assert(await focusIsOn(runner));
});

test("Find remembers Match case per workspace across workspace changes and reload", async (t) => {
  const workspaceId = "77777777-7777-4777-8777-777777777777";
  const paneId = "abcdef00-0000-4000-8000-000000000001";
  const other = { ...userWorkspace, id: workspaceId, name: "Other workspace", root_dir: "/fixture/other",
    panes: [{ ...userWorkspace.panes[0], id: paneId, workspace_id: workspaceId, cwd: "/fixture/other" }] };
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.workspaces = [userWorkspace, other];
  });
  await page.setViewportSize({ width: 1200, height: 720 });
  const button = page.getByRole("button", { name: "Find", exact: true });
  const query = page.getByRole("searchbox", { name: "Find terminal text" });
  const matchCase = page.getByRole("checkbox", { name: "Match case", exact: true });
  const open = async () => {
    if (await button.getAttribute("aria-expanded") !== "true") await button.press("Enter");
    await query.waitFor();
  };
  const switchTo = async (target) => {
    await page.getByRole("navigation", { name: "Workspaces", exact: true })
      .getByRole("button", { name: target.name, exact: true }).press("Enter");
    await page.getByRole("heading", { name: target.name, exact: true }).waitFor();
    await page.getByTestId("terminal-" + target.panes[0].id).waitFor();
    await open();
  };

  await page.getByTestId("terminal-" + fixture.pane).waitFor();
  await open();
  assert(!await matchCase.isChecked());
  await query.press("F4");
  assert(await matchCase.isChecked());
  await switchTo(other);
  assert(!await matchCase.isChecked());
  await query.fill("Initial");
  await query.press("Enter");
  await poll(() => calls.some(({ request }) => request.action === "terminal.search" && request.pane_id === paneId));
  assert.equal(calls.find(({ request }) => request.action === "terminal.search" && request.pane_id === paneId).request.case_sensitive, false);
  await switchTo(userWorkspace);
  assert(await matchCase.isChecked());
  await page.reload();
  await page.getByTestId("terminal-" + fixture.pane).waitFor();
  await open();
  assert(await matchCase.isChecked());
});

test("Agent Board does not route the close shortcut to its hidden terminal", async (t) => {
  const { page, calls } = await start(t);
  await page.getByTestId("terminal-output").getByText("Initial text", { exact: true }).waitFor();
  await page.getByRole("button", { name: "Agent Board", exact: true }).press("Enter");
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const title = board.getByRole("heading", { name: "Agent Board", exact: true });
  await title.waitFor();
  const confirmation = page.getByRole("dialog", { name: "Close terminal?", exact: true });
  await title.focus();
  await page.keyboard.press("Control+Shift+X");
  assert(!await confirmation.isVisible());
  assert(await title.evaluate((node) => node === document.activeElement));
  assert(!calls.some(({ request }) => ["terminal.close", "terminal.send_bytes"].includes(request.action)));
  await page.getByRole("navigation", { name: "Workspace views" })
    .getByRole("button", { name: "Terminals", exact: true }).press("Enter");
  await page.getByRole("textbox", { name: "Interactive terminal" }).press("Control+Shift+X");
  await confirmation.waitFor();
});

test("an exited terminal keeps keyboard Find, Copy, and history review without PTY writes", async (t) => {
  const workspace = structuredClone(userWorkspace);
  workspace.panes[1].status = { exited: { code: 0 } };
  const { page, calls } = await start(t, workspace);
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
  await page.getByTestId("terminal-" + secondPane).click();
  const output = page.getByTestId("terminal-output");
  await output.getByText("Initial text").waitFor();
  const capture = page.getByRole("textbox", { name: "Interactive terminal" });
  assert(await capture.evaluate((node) => node.readOnly));
  const find = page.getByLabel("Find terminal text");
  for (const key of ["Control+f", "Meta+f"]) {
    await capture.press(key);
    assert(await find.isVisible());
    await find.press("Escape");
    assert(!await find.isVisible());
  }

  await capture.focus();
  await output.getByText("Rendered live row", { exact: true }).evaluate((node) => {
    const range = document.createRange();
    range.selectNodeContents(node);
    getSelection().removeAllRanges();
    getSelection().addRange(range);
  });
  await page.keyboard.press("Control+c");
  await page.getByTestId("workbench-status").getByText("Terminal selection copied.").waitFor();
  assert.equal(await page.evaluate(() => navigator.clipboard.readText()), "Rendered live row");
  await page.evaluate(() => getSelection().removeAllRanges());

  await capture.press("Shift+PageUp");
  await output.getByText("Earlier row", { exact: true }).waitFor();
  const history = calls.find(({ request }) => request.action === "terminal.scrollback");
  assert.equal(history.request.pane_id, secondPane);
  await capture.press("Shift+PageDown");
  await output.getByText("Initial text").waitFor();
  await capture.press("Shift+PageUp");
  await output.getByText("Earlier row", { exact: true }).waitFor();
  await capture.press("Shift+End");
  await output.getByText("Initial text").waitFor();
  await capture.press("x");
  await capture.press("Enter");
  await capture.press("ArrowUp");
  await capture.press("Control+c");
  await capture.evaluate((node) => {
    const data = new DataTransfer();
    data.setData("text/plain", "attempted paste");
    node.dispatchEvent(new ClipboardEvent("paste", { bubbles: true, clipboardData: data, cancelable: true }));
  });
  await page.waitForTimeout(75);
  assert(!calls.some(({ request }) => ["terminal.input", "terminal.send_bytes", "terminal.paste"].includes(request.action)));
});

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

test("a held write cannot delay another pane's input or interrupt", async (t) => {
  const { page, calls } = await start(t);
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.getByTestId("terminal-output").getByText("Initial text", { exact: false }).waitFor();
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  await page.route("**/api/v2/actions/terminal.input", async (route) => {
    const request = route.request().postDataJSON().request;
    const response = await route.fetch();
    if (request.pane_id === fixture.pane) await held;
    await route.fulfill({ response });
  });
  const writes = () => calls.filter(({ request }) =>
    ["terminal.input", "terminal.send_bytes"].includes(request.action)).map(({ request }) => request);
  const input = page.getByRole("textbox", { name: "Interactive terminal" });
  await input.press("a");
  await poll(() => writes().length === 1);
  await page.getByRole("button", { name: "Runner", exact: true }).click();
  await poll(() => calls.some(({ request }) => request.action === "terminal.updates" && request.pane_id === secondPane));
  await input.press("b");
  await page.getByRole("button", { name: "Terminal actions" }).click();
  await page.getByRole("button", { name: "Interrupt process" }).click();
  await poll(() => writes().length === 3);
  assert.deepEqual(writes().map(({ pane_id, text, data }) => [pane_id, text ?? data]),
    [[fixture.pane, "a"], [secondPane, "b"], [secondPane, [3]]]);
});

test("Send with Enter follows queued interactive terminal input", async (t) => {
  const { page, calls } = await start(t);
  await page.getByTestId("terminal-output").getByText("Initial text", { exact: false }).waitFor();
  let releaseFirst;
  const firstReply = new Promise((resolve) => { releaseFirst = resolve; });
  t.after(releaseFirst);
  await page.route("**/api/v2/actions/terminal.input", async (route) => {
    const response = await route.fetch();
    if (route.request().postDataJSON().request.text === "a") await firstReply;
    await route.fulfill({ response });
  });
  const input = page.getByRole("textbox", { name: "Interactive terminal" });
  const writes = () => calls.filter(({ request }) => request.action === "terminal.input").map(({ request }) => request);
  await input.press("a");
  await poll(() => writes().length === 1);
  await input.press("b");
  await page.getByRole("button", { name: "Terminal actions" }).click();
  const dialog = page.getByRole("dialog", { name: "Terminal actions" });
  await dialog.getByLabel("Terminal input").fill("modal");
  await dialog.getByRole("button", { name: "Send with Enter" }).click();
  releaseFirst();
  await poll(() => writes().length === 3);
  await dialog.waitFor({ state: "hidden" });
  assert.deepEqual(writes().map(({ text, submit }) => [text, submit]),
    [["a", false], ["b", false], ["modal", true]]);
});

test("Send with Enter keeps its draft when earlier terminal input is unconfirmed", async (t) => {
  const { page, calls } = await start(t);
  await page.getByTestId("terminal-output").getByText("Initial text", { exact: false }).waitFor();
  let releaseFirst;
  const firstReply = new Promise((resolve) => { releaseFirst = resolve; });
  t.after(releaseFirst);
  await page.route("**/api/v2/actions/terminal.input", async (route) => {
    const response = await route.fetch();
    if (route.request().postDataJSON().request.text === "a") {
      await firstReply;
      await route.abort("failed");
    } else await route.fulfill({ response });
  });
  const input = page.getByRole("textbox", { name: "Interactive terminal" });
  const writes = () => calls.filter(({ request }) => request.action === "terminal.input");
  await input.press("a");
  await poll(() => writes().length === 1);
  await input.press("b");
  await page.getByRole("button", { name: "Terminal actions" }).click();
  const dialog = page.getByRole("dialog", { name: "Terminal actions" });
  const draft = dialog.getByLabel("Terminal input");
  await draft.fill("modal");
  const send = dialog.getByRole("button", { name: "Send with Enter" });
  await send.click();
  releaseFirst();
  await dialog.getByText("Earlier terminal input could not be confirmed. Review the terminal before sending again.").waitFor();
  assert.equal(await draft.inputValue(), "modal");
  assert.equal(writes().length, 2);
  assert.deepEqual(writes()[0], writes()[1]);
  await send.click();
  await dialog.waitFor({ state: "hidden" });
  assert.equal(writes().length, 3);
  assert.deepEqual(writes()[2].request, {
    action: "terminal.input", pane_id: fixture.pane, text: "modal", submit: true,
  });
});

test("delayed terminal Paste is scoped to the workspace and pane visit", async (t) => {
  const { page, calls } = await start(t, userWorkspace, async (page) => {
    await page.addInitScript(() => {
      Object.defineProperty(navigator.clipboard, "readText", {
        value: () => new Promise((resolve) => { window.finishPaste = resolve; }),
      });
    });
  });
  await page.locator("#pane-id").getByText(fixture.pane, { exact: true }).waitFor();
  const paste = async () => {
    await page.getByRole("button", { name: "Terminal actions" }).click();
    await page.getByRole("button", { name: "Paste from clipboard" }).click();
    await page.waitForFunction(() => typeof window.finishPaste === "function");
  };
  await paste();
  await page.getByRole("button", { name: "Runner", exact: true }).click();
  await page.getByRole("button", { name: "Agent", exact: true }).click();
  await page.evaluate(() => {
    window.finishPaste("abandoned clipboard text");
    delete window.finishPaste;
  });
  await paste();
  await page.evaluate(() => window.finishPaste("clipboard text for this visit"));
  const writes = () => calls.filter(({ request }) => request.action === "terminal.paste").map(({ request }) => request);
  await poll(() => writes().some(({ text }) => text === "clipboard text for this visit"));
  assert.deepEqual(writes().map(({ pane_id, text }) => [pane_id, text]), [[fixture.pane, "clipboard text for this visit"]]);
});

test("replacing a terminal during trusted Chromium IME preserves ordinary input", async (t) => {
  const { page, state, calls } = await start(t);
  await page.getByTestId("terminal-output").getByText("Initial text", { exact: false }).waitFor();
  const input = page.getByRole("textbox", { name: "Interactive terminal" });
  await input.focus();
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Input.imeSetComposition", { text: "漢", selectionStart: 1, selectionEnd: 1 });
  state.workspace = { ...userWorkspace, panes: [userWorkspace.panes[1]] };
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await page.locator("#pane-id").textContent(), secondPane);
  await input.press("b");
  const writes = () => calls.filter(({ request }) => request.action === "terminal.input").map(({ request }) => request);
  await poll(() => writes().some(({ pane_id, text }) => pane_id === secondPane && text === "b"));
  assert.deepEqual(writes().map(({ pane_id, text }) => [pane_id, text]), [[secondPane, "b"]]);
});

test("a trusted Chromium IME commit cannot reach a newer visit to the same terminal", async (t) => {
  const { page, state, calls } = await start(t);
  await page.getByTestId("terminal-output").getByText("Initial text", { exact: false }).waitFor();
  const input = page.getByRole("textbox", { name: "Interactive terminal" });
  await input.evaluate((node) => {
    window.terminalInputEvents = [];
    for (const type of ["compositionend", "input"]) {
      node.addEventListener(type, ({ data, inputType, isComposing, isTrusted }) => {
        window.terminalInputEvents.push({ type, data, inputType, isComposing, isTrusted });
      });
    }
  });
  const cdp = await page.context().newCDPSession(page);
  await input.focus();
  await cdp.send("Input.imeSetComposition", { text: "漢", selectionStart: 1, selectionEnd: 1 });
  state.workspace = { ...userWorkspace, panes: [userWorkspace.panes[1]] };
  await page.evaluate(() => refreshWorkspace(true));
  state.workspace = { ...userWorkspace, panes: [userWorkspace.panes[0]] };
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await page.locator("#pane-id").textContent(), fixture.pane);
  await input.press("b");
  // Blink still routes the composition commit to the original range after ordinary typing.
  await cdp.send("Input.insertText", { text: "漢字" });
  const writes = () => calls.filter(({ request }) => request.action === "terminal.input").map(({ request }) => request);
  await poll(() => writes().some(({ text }) => text.includes("b")));
  const events = await page.evaluate(() => window.terminalInputEvents);
  assert(events.some(({ type, data, inputType, isComposing, isTrusted }) =>
    type === "input" && data === "漢字" && inputType === "insertCompositionText" && isComposing && isTrusted),
    JSON.stringify(events));
  assert(events.some(({ type, data }) => type === "compositionend" && data === "漢字"), JSON.stringify(events));
  assert.deepEqual(writes().map(({ pane_id, text }) => [pane_id, text]), [[fixture.pane, "b"]]);
  await cdp.send("Input.imeSetComposition", { text: "新", selectionStart: 1, selectionEnd: 1 });
  await cdp.send("Input.insertText", { text: "新規" });
  await poll(() => writes().some(({ text }) => text.includes("新規")));
  assert.deepEqual(writes().map(({ pane_id, text }) => [pane_id, text]), [[fixture.pane, "b"], [fixture.pane, "新規"]]);
});

test("a native deletion after a pane change cannot send old composition text", async (t) => {
  const { page, state, calls } = await start(t);
  await page.getByTestId("terminal-output").getByText("Initial text", { exact: false }).waitFor();
  const input = page.getByRole("textbox", { name: "Interactive terminal" });
  await input.evaluate((node) => {
    node.addEventListener("input", (event) => {
      if (event.inputType === "deleteContentBackward") {
        window.terminalDeletion = { data: event.data, trusted: event.isTrusted, composing: event.isComposing, value: node.value };
      }
    }, { capture: true });
  });
  const cdp = await page.context().newCDPSession(page);
  await input.focus();
  await cdp.send("Input.imeSetComposition", { text: "漢字", selectionStart: 2, selectionEnd: 2 });
  state.workspace = { ...userWorkspace, panes: [userWorkspace.panes[1]] };
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await page.locator("#pane-id").textContent(), secondPane);
  await cdp.send("Input.dispatchKeyEvent", { type: "rawKeyDown", key: "Unidentified", commands: ["deleteBackward"] });
  assert.deepEqual(await page.evaluate(() => window.terminalDeletion),
    { data: null, trusted: true, composing: false, value: "漢" });
  await input.press("b");
  const writes = () => calls.filter(({ request }) => request.action === "terminal.input").map(({ request }) => request);
  await poll(() => writes().some(({ text }) => text.includes("b")));
  assert.deepEqual(writes().map(({ pane_id, text }) => [pane_id, text]), [[secondPane, "b"]]);
});

test("short Terminal actions keeps Send with Enter feedback visible", async (t) => {
  for (const newerDraft of [false, true]) {
    const { page } = await start(t, userWorkspace, undefined, { hasTouch: true });
    await page.setViewportSize({ width: 320, height: 262 });
    let release, notify;
    const held = new Promise((resolve) => { release = resolve; });
    const started = new Promise((resolve) => { notify = resolve; });
    t.after(release);
    const failure = "Terminal is no longer available.";
    await page.route("**/api/v2/actions/terminal.input", async (route) => {
      notify();
      await held;
      if (newerDraft) await route.continue();
      else await route.fulfill({ status: 404, json: { error: { code: "pane_not_found", message: failure } } });
    }, { times: 1 });
    await page.getByRole("button", { name: "Terminal actions", exact: true }).tap();
    const menu = page.getByRole("dialog", { name: "Terminal actions", exact: true });
    const input = menu.getByRole("textbox", { name: "Terminal input", exact: true });
    const send = menu.getByRole("button", { name: "Send with Enter", exact: true });
    await input.fill("git status --short");
    await send.tap();
    await started;
    if (newerDraft) await input.fill("newer draft");
    release();
    const feedback = menu.getByText(newerDraft ? "Text sent. Your newer draft is ready to send." : failure, { exact: true });
    await feedback.waitFor();
    assert(await feedback.evaluate((node) => {
      const notice = node.getBoundingClientRect();
      const dialog = node.closest("dialog").getBoundingClientRect();
      return notice.top >= dialog.top && notice.bottom <= dialog.bottom;
    }), "the reply should be fully visible without another scroll");
    assert.equal(await input.inputValue(), newerDraft ? "newer draft" : "git status --short");
    if (newerDraft) assert(await input.evaluate((node) => node === document.activeElement));
  }
});

test("Send with Enter preserves an edit made while the submitted draft is pending", async (t) => {
  const { page, state, calls } = await start(t);
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  state.beforeActionReply = ({ action, text }) => action === "terminal.input" && text === "first draft" ? held : undefined;
  await page.getByRole("button", { name: "Terminal actions" }).click();
  const dialog = page.getByRole("dialog", { name: "Terminal actions" });
  const draft = dialog.getByLabel("Terminal input");
  const send = dialog.getByRole("button", { name: "Send with Enter" });
  const writes = () => calls.filter(({ request }) => request.action === "terminal.input").map(({ request }) => request);
  await draft.fill("first draft");
  await send.click();
  await poll(() => writes().length === 1);
  await draft.fill("new draft");
  release();
  await page.waitForFunction(() => !document.getElementById("terminal-menu").dataset.busy);
  assert.equal(await dialog.count(), 1);
  assert.equal(await draft.inputValue(), "new draft");
  await send.click();
  await dialog.waitFor({ state: "hidden" });
  assert.deepEqual(writes().map(({ text, submit }) => [text, submit]), [["first draft", true], ["new draft", true]]);
});

test("command_palette_context_and_shortcuts prioritizes the current view and confirms closing", async (t) => {
  const { page, state, calls } = await start(t);
  const opener = page.getByRole("button", { name: "Search commands", exact: true });
  const palette = page.getByRole("dialog", { name: "Command palette" });
  const buttons = palette.getByTestId("command-results").getByRole("button");
  const query = palette.getByRole("searchbox", { name: "Search commands" });
  await opener.click();
  await buttons.first().waitFor();
  assert.equal(await buttons.first().getAttribute("data-agent-action"), "terminal.search");
  await palette.getByRole("group", { name: "Terminal" }).waitFor();
  assert.match(await buttons.first().getAttribute("aria-keyshortcuts"), /(?:Control|Meta)\+F/);
  assert.match(await buttons.first().locator("kbd").textContent(), /(?:Ctrl|Cmd)\+F/);
  await query.fill("find terminal text");
  await query.press("Enter");
  await page.getByLabel("Find terminal text", { exact: true }).waitFor();
  await page.keyboard.press("Escape");

  await opener.click();
  const closeRow = palette.getByRole("button", { name: "Close terminal", exact: true });
  assert.match(await closeRow.getAttribute("aria-description"), /stop/i);
  assert.match(await closeRow.getAttribute("aria-keyshortcuts"), /(?:Control|Meta)\+Shift\+X/);
  await closeRow.click();
  const close = page.locator("#confirm-close");
  await close.waitFor();
  await close.getByRole("button", { name: "Cancel", exact: true }).click();
  await opener.click();
  await query.fill("close terminal");
  await query.press("Enter");
  await close.waitFor();
  await close.getByRole("button", { name: "Cancel", exact: true }).click();
  assert.equal(calls.some(({ request }) => request.action === "terminal.close"), false);

  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  await opener.click();
  await palette.getByRole("group", { name: "Workspace" }).waitFor();
  await buttons.first().filter({ hasText: "Terminals" }).waitFor();
  assert.equal(await palette.getByRole("button", { name: "Close terminal", exact: true }).count(), 0);
  await query.press("Enter");
  await page.getByRole("region", { name: "Agent Board", exact: true }).waitFor({ state: "hidden" });

  await opener.click();
  await palette.getByRole("button", { name: "Close terminal", exact: true }).focus();
  state.workspace = { ...userWorkspace, panes: [] };
  await page.evaluate(() => refreshWorkspace(true));
  await palette.getByRole("button", { name: "Close terminal", exact: true }).waitFor({ state: "hidden" });
  assert(await query.evaluate((node) => node === document.activeElement));
});

test("command_palette_context_and_shortcuts keeps workspace creation first when empty", async (t) => {
  const { page } = await start(t, null, (page) => page.emulateMedia({ colorScheme: "light" }));
  await page.getByRole("button", { name: "Search commands", exact: true }).click();
  const palette = page.getByRole("dialog", { name: "Command palette" });
  const groups = palette.getByRole("group");
  assert.deepEqual(await groups.evaluateAll((nodes) => nodes.map((node) => node.getAttribute("aria-label"))),
    ["Workspace", "App"]);
  const first = groups.first().getByRole("button").first();
  assert.equal(await first.textContent(), "New workspace");
  await palette.getByRole("button", { name: "Switch to dark theme", exact: true }).waitFor();
  await page.emulateMedia({ colorScheme: "dark" });
  await palette.getByRole("button", { name: "Switch to light theme", exact: true }).waitFor();
});

test("wide touch devices keep Find and command palette controls comfortable to tap", async (t) => {
  const { page } = await start(t);
  await page.setViewportSize({ width: 1100, height: 720 });
  const commands = page.getByRole("button", { name: "Search commands", exact: true });
  await commands.press("Enter");
  const results = page.locator("#command-results");
  const query = page.locator("#command-query");
  const dismiss = page.locator("#dismiss-commands");
  assert.equal((await query.boundingBox()).height, 34);
  assert.equal((await dismiss.boundingBox()).height, 29);
  for (const control of await results.getByRole("button").all()) {
    assert.equal((await control.boundingBox()).height, 29);
    assert(await control.evaluate((node) => getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/")));
  }
  const screenshot = screenshotPath("browser-command-palette.png");
  if (screenshot) {
    await page.emulateMedia({ colorScheme: "dark" });
    await results.getByRole("button", { name: "Switch to light theme", exact: true }).waitFor();
    await page.setViewportSize({ width: 900, height: 720 });
    await page.screenshot({ path: screenshot });
  }
  await page.keyboard.press("Escape");
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  await page.setViewportSize({ width: 1100, height: 720 });
  assert(await page.evaluate(() => matchMedia("(pointer: coarse)").matches));
  const touchSize = async (control) => {
    const { width, height } = await control.boundingBox();
    assert(width >= 44 && height >= 44, `expected a touch target, got ${width} × ${height}`);
  };
  const tap = async (control) => {
    await control.scrollIntoViewIfNeeded();
    const { x, y, width, height } = await control.boundingBox();
    await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: x + width / 2, y: y + height / 2 }] });
    await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  };
  const find = page.getByRole("button", { name: "Find", exact: true });
  await touchSize(find);
  await tap(find);
  const toolbar = page.locator("#search-form");
  await toolbar.waitFor();
  for (const control of await toolbar.locator("#search, button, .checkbox").all()) await touchSize(control);
  await page.keyboard.press("Escape");
  await toolbar.waitFor({ state: "hidden" });

  await tap(commands);
  await touchSize(query);
  await touchSize(dismiss);
  for (const control of await results.getByRole("button").all()) await touchSize(control);
  await page.setViewportSize({ width: 320, height: 500 });
  await results.evaluate((list) => { list.scrollTop = list.scrollHeight; });
  assert(await results.evaluate((list) => list.scrollTop > 0));
  assert(await dismiss.evaluate((node) => {
    const rect = node.getBoundingClientRect();
    return node.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
  }));
  await tap(dismiss);
  await dismiss.waitFor({ state: "hidden" });
  assert(await commands.evaluate((node) => document.activeElement === node));

  await page.setViewportSize({ width: 1100, height: 720 });
  await tap(page.getByRole("button", { name: "Workspace settings", exact: true }));
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.waitFor();
  await touchSize(settings.getByRole("button", { name: "Close", exact: true }));
  await page.keyboard.press("Escape");
  await settings.waitFor({ state: "hidden" });

  await tap(page.getByRole("button", { name: "Launch and workspace actions" }));
  const launch = page.getByRole("dialog", { name: "Workspace actions" });
  await launch.waitFor();
  for (const control of await launch.getByRole("button").all()) await touchSize(control);
});

test("tapping Passed selects the workspace on a short touch screen", async (t) => {
  const active = { ...userWorkspace, name: "Release workspace" };
  const target = {
    ...userWorkspace, id: "b2b1ad10-4a14-4851-8247-4ab989bbc101", name: "Backend verification", root_dir: "/fixture/backend",
    panes: [{ ...userWorkspace.panes[1], id: replacementPane, last_exit_code: 0, has_failure_trace: true, status: { Exited: { exit_code: 0 } } }],
  };
  const { page, calls } = await start(t, active, (_, state) => {
    state.workspaces = [active, target, {
      ...target, id: "b2b1ad10-4a14-4851-8247-4ab989bbc102", name: "Another project", root_dir: "/fixture/another", panes: [],
    }];
  }, { hasTouch: true, ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.setViewportSize({ width: 320, height: 262 });
  const card = page.getByRole("button", { name: target.name, exact: true });
  const badge = card.locator("..").getByText("Passed", { exact: true });
  await badge.scrollIntoViewIfNeeded();
  const bounds = await badge.boundingBox();
  await page.touchscreen.tap(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2);
  await page.getByRole("heading", { name: target.name, exact: true }).waitFor();
  assert(calls.some(({ request }) => request.action === "workspace.state" && request.workspace_id === target.id));
});

test("a long mobile workspace rail keeps the active terminal on screen", async (t) => {
  const { page } = await start(t, userWorkspace, (_, state) => {
    state.workspaces = [userWorkspace, ...Array.from({ length: 5 }, (_, i) => ({
      ...userWorkspace, id: `11223344-5566-4777-8999-00000000000${i}`, name: `Extra project ${i + 1}`,
      root_dir: `/fixture/extra-${i}`, panes: [],
    }))];
  });
  const rail = page.getByRole("navigation", { name: "Workspaces" });
  const terminal = page.locator("#terminal-viewport");
  const last = rail.getByRole("button", { name: "Extra project 5", exact: true });
  await last.waitFor();
  await terminal.waitFor();
  assert(await terminal.evaluate((node) => node.getBoundingClientRect().top < innerHeight));
  await last.scrollIntoViewIfNeeded();
  assert(await rail.evaluate((node) => node.scrollTop > 0));
  const status = last.getByText("No Agent terminal", { exact: true });
  await status.scrollIntoViewIfNeeded();
  assert(await status.evaluate((node) => {
    const scrollport = node.closest("#workspace-rail");
    const viewport = scrollport.getBoundingClientRect();
    const bounds = node.getBoundingClientRect();
    const heading = scrollport.previousElementSibling.getBoundingClientRect();
    const rail = scrollport.parentElement.getBoundingClientRect();
    return viewport.top >= heading.bottom + 8 && viewport.bottom <= rail.bottom - 8
      && bounds.top >= viewport.top && bounds.bottom <= viewport.bottom
      && getComputedStyle(node).textDecorationLine === "none";
  }));
  const toggle = page.getByRole("button", { name: "Workspaces", exact: true });
  await toggle.press("Enter");
  await rail.waitFor({ state: "hidden" });
  assert(await toggle.evaluate((node) => {
    const header = node.closest(".rail-header");
    const rail = header.parentElement;
    const style = getComputedStyle(rail);
    return rail.offsetHeight <= header.offsetHeight + parseFloat(style.paddingBlockEnd)
      + parseFloat(style.borderBlockEndWidth) + 1;
  }));
});

test("terminal search moves between history and live rows without sending input", async (t) => {
  const { page, calls, state } = await start(t);
  await page.setViewportSize({ width: 1440, height: 900 });
  state.sendDelta = true;
  const find = page.getByRole("button", { name: "Find", exact: true });
  assert.equal((await find.boundingBox()).height, 29);
  const addAgent = page.getByRole("button", { name: "Add agent", exact: true });
  assert.equal((await addAgent.boundingBox()).height, 29);
  assert(await addAgent.locator("span").evaluate((node) =>
    getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/add.svg")));
  await find.click();
  const query = page.getByLabel("Find terminal text");
  assert.equal((await query.boundingBox()).height, 34);
  assert(await query.evaluate((node) => {
    const style = getComputedStyle(node);
    return node === document.activeElement && style.outlineStyle === "none"
      && style.boxShadow === getComputedStyle(node.form.querySelector("#search-result")).color + " 0px -2px 0px 0px inset";
  }));
  for (const [name, icon] of [["Search terminal", "search"], ["Previous match", "chevron-up"], ["Next match", "chevron-down"]]) {
    const control = page.getByRole("button", { name, exact: true });
    assert.equal((await control.boundingBox()).height, 29);
    const mask = await control.evaluate((node) => getComputedStyle(node, "::before").maskImage);
    assert(mask.includes(`/workbench-icons/${icon}.svg`));
    assert((await page.request.get(new URL(`/workbench-icons/${icon}.svg`, page.url()).href)).ok());
  }
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.setViewportSize({ width: 900, height: 720 });
  }
  await query.fill("earlier");
  await query.press("F4");
  assert(await page.getByLabel("Match case").isChecked());
  await query.press("Enter");
  await page.getByTestId("terminal-output").getByText("Earlier row", { exact: false }).waitFor();
  await query.press("Enter");
  assert.equal(await page.getByRole("button", { name: "Next match" }).innerText(), "");
  await page.getByTestId("terminal-output").getByText("Delta arrived", { exact: false }).waitFor();
  const position = page.locator("#search-position");
  await position.getByText("(2/2)", { exact: true }).waitFor();
  await page.emulateMedia({ colorScheme: "dark" });
  const activeMatch = page.getByTestId("terminal-output").locator(".terminal-match-active");
  const matchContrast = await activeMatch.evaluate((node) => {
    const canvas = document.createElement("canvas");
    canvas.width = 2;
    canvas.height = 1;
    const sample = canvas.getContext("2d", { willReadFrequently: true });
    const style = getComputedStyle(node);
    sample.fillStyle = getComputedStyle(node.closest(".terminal-viewport")).backgroundColor;
    sample.fillRect(0, 0, 1, 1);
    sample.fillStyle = style.backgroundImage.match(/color\(srgb [^)]+\)/)[0];
    sample.fillRect(0, 0, 1, 1);
    sample.fillStyle = style.color;
    sample.fillRect(1, 0, 1, 1);
    const luminanceAt = (x) => {
      const channels = [...sample.getImageData(x, 0, 1, 1).data].slice(0, 3).map((channel) => {
        const value = channel / 255;
        return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
      });
      return 0.2126 * channels[0] + 0.7152 * channels[1] + 0.0722 * channels[2];
    };
    return (luminanceAt(1) + 0.05) / (luminanceAt(0) + 0.05);
  });
  assert(matchContrast >= 4.5, `active Find matches have ${matchContrast.toFixed(2)}:1 text contrast`);
  const screenshot = screenshotPath("browser-terminal-find.png");
  if (screenshot) await page.screenshot({ path: screenshot });
  assert(await position.evaluate((node) =>
    node.scrollWidth <= node.clientWidth && node.getAttribute("aria-hidden") === "true"));
  assert.match(await page.getByRole("status").filter({ hasText: "2 of 2" }).textContent(), /row \d+.*2 of 2/);
  await query.press("Shift+Enter");
  await page.getByTestId("terminal-output").getByText("Earlier row", { exact: false }).waitFor();
  await position.getByText("(1/2)", { exact: true }).waitFor();
  assert(await query.evaluate((node) => node === document.activeElement));
  const searches = calls.filter(({ request }) => request.action === "terminal.search");
  assert.equal(searches.length, 1);
  assert.equal(searches[0].request.case_sensitive, true);
  assert(!calls.some(({ request }) => ["terminal.input", "terminal.send_bytes", "terminal.paste"].includes(request.action)));
  const history = calls.find(({ request }) => request.action === "terminal.scrollback");
  assert(history.request.offset_from_bottom > 0 && history.request.count <= 200);
  await page.setViewportSize({ width: 320, height: 720 });
  assert(await position.isHidden());
  assert(await page.locator("#search-result").evaluate((node) => node.clientWidth > 100 && node.scrollWidth <= node.clientWidth));
  await page.route("**/api/v2/actions/terminal.search", async (route) => {
    const response = await route.fetch();
    const body = await response.json();
    body.result.value.SearchMatches.matches = [];
    await route.fulfill({ response, json: body });
  });
  await query.fill("not found");
  await query.press("Enter");
  await page.getByText("No matching terminal text.", { exact: true }).waitFor();
  await page.setViewportSize({ width: 1440, height: 900 });
  await position.getByText("No matches", { exact: true }).waitFor();
});

for (const [heldAction, change] of [["terminal.search", "query"], ["terminal.search", "case"],
  ["terminal.scrollback", "Escape"], ["terminal.scrollback", "query"]]) {
  test(`Find ignores a held ${heldAction} reply after changing ${change}`, async (t) => {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    let awaiting = false;
    const { page, calls } = await start(t, userWorkspace, async (page) => {
      await page.route(`**/api/v2/actions/${heldAction}`, async (route) => {
        const response = await route.fetch();
        awaiting = true;
        await held;
        await route.fulfill({ response });
      });
    });
    const output = page.getByTestId("terminal-output");
    await output.getByText("Initial text").waitFor();
    await page.getByRole("button", { name: "Find", exact: true }).click();
    const query = page.getByLabel("Find terminal text");
    await query.fill("Earlier");
    await page.getByRole("button", { name: "Search terminal" }).click();
    await poll(() => awaiting);
    if (change === "query") await query.fill("Replacement");
    else if (change === "case") await page.getByLabel("Match case").check();
    else await query.press("Escape");
    const pending = page.waitForResponse((response) => response.url().endsWith(`/${heldAction}`));
    release();
    await afterBrowserReply(page, await pending);
    if (heldAction === "terminal.search") assert(!calls.some(({ request }) => request.action === "terminal.scrollback"));
    assert.equal(await output.getByText("Initial text").count(), 1);
    assert.equal(await output.locator(".terminal-match").count(), 0);
    assert.equal(await page.locator("#search-result").textContent(), "");
  });
}

test("a Find result in live output returns keyboard focus when Live output hides", async (t) => {
  let release;
  let received = false;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    state.tallTerminal = { rows: 4, scrollback: 114, match: 116 };
    await page.route("**/api/v2/actions/terminal.search", async (route) => {
      const response = await route.fetch();
      received = true;
      await held;
      await route.fulfill({ response });
    }, { times: 1 });
  });
  const output = page.getByTestId("terminal-output");
  await output.getByText("Needle", { exact: true }).waitFor();
  const older = page.getByRole("button", { name: "Older output", exact: true });
  const live = page.getByRole("button", { name: "Live output", exact: true });
  await older.press("Enter");
  await live.waitFor();
  await output.getByText("Row 113", { exact: true }).waitFor();
  await page.getByRole("button", { name: "Find", exact: true }).press("Enter");
  const query = page.getByRole("searchbox", { name: "Find terminal text" });
  await query.fill("Needle");
  await query.press("Enter");
  await poll(() => received);
  for (let hop = 0; hop < 12 && !await live.evaluate((node) => node === document.activeElement); hop++) {
    await page.keyboard.press("Shift+Tab");
  }
  assert(await live.evaluate((node) => node === document.activeElement && node.matches(":focus-visible")));
  release();
  await output.locator(".terminal-match").getByText("Needle", { exact: true }).waitFor();
  await live.waitFor({ state: "hidden" });
  assert(await older.evaluate((node) => node === document.activeElement));
  assert(!calls.some(({ request }) => request.action === "terminal.send_bytes"));
});

test("editing Find leaves a pending manual history page active", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let awaiting = false;
  const { page } = await start(t, userWorkspace, async (page) => {
    await page.route("**/api/v2/actions/terminal.scrollback", async (route) => {
      const response = await route.fetch();
      awaiting = true;
      await held;
      await route.fulfill({ response });
    });
  });
  await page.getByRole("button", { name: "Find", exact: true }).click();
  await page.getByRole("button", { name: "Older output" }).click();
  await poll(() => awaiting);
  await page.getByLabel("Find terminal text").fill("Replacement");
  release();
  await page.getByTestId("terminal-output").getByText("Earlier row").waitFor();
});

test("a held Find reply cannot replace a newer manual history page", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let awaiting = false;
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    state.tallTerminal = { rows: 400, scrollback: 350, match: 240 };
    await page.route("**/api/v2/actions/terminal.search", async (route) => {
      const response = await route.fetch();
      awaiting = true;
      await held;
      await route.fulfill({ response });
    });
  });
  await page.getByRole("button", { name: "Find", exact: true }).click();
  await page.getByLabel("Find terminal text").fill("Needle");
  await page.getByRole("button", { name: "Search terminal" }).click();
  await poll(() => awaiting);
  await page.getByRole("button", { name: "Older output" }).click();
  const output = page.getByTestId("terminal-output");
  await output.getByText("Row 350", { exact: true }).waitFor({ state: "attached" });
  const reply = page.waitForResponse((response) => response.url().endsWith("/terminal.search"));
  release();
  await afterBrowserReply(page, await reply);
  assert.deepEqual(calls.filter(({ request }) => request.action === "terminal.scrollback")
    .map(({ request }) => request.offset_from_bottom), [200]);
  assert.equal(await output.getByText("Row 350", { exact: true }).count(), 1);
  assert.equal(await page.locator("#search-result").textContent(), "");
});

test("Find highlights every row of a wrapped result and counts it once", async (t) => {
  let includeOther = false;
  const { page } = await start(t, userWorkspace, async (page) => {
    await page.route("**/api/v2/actions/terminal.search", async (route) => {
      const response = await route.fetch();
      const body = await response.json();
      body.result.value.SearchMatches.matches = [{ abs_row: 12, start_col: 8, end_col: 12,
        continuations: [{ abs_row: 13, start_col: 0, end_col: 8 }] }];
      if (includeOther) body.result.value.SearchMatches.matches.push({ abs_row: 12, start_col: 0, end_col: 7 });
      await route.fulfill({ response, json: body });
    });
  });
  await page.getByTestId("terminal-output").getByText("Initial text").waitFor();
  await page.getByRole("button", { name: "Find", exact: true }).click();
  await page.getByLabel("Find terminal text").fill("textRendered");
  await page.getByRole("button", { name: "Search terminal" }).click();
  await page.locator("#search-result").getByText("1 match · row 13").waitFor();
  assert.deepEqual(await page.getByTestId("terminal-output").locator(".terminal-match").allTextContents(), ["text", "Rendered"]);
  assert(await page.getByRole("button", { name: "Next match" }).isDisabled());
  includeOther = true;
  await page.getByRole("button", { name: "Search terminal" }).click();
  await page.locator("#search-result").getByText(/2 matches.*1 of 2/).waitFor();
  const output = page.getByTestId("terminal-output");
  assert.deepEqual(await output.locator(".terminal-match-active").allTextContents(), ["text", "Rendered"]);
  assert.equal((await output.locator(".terminal-match:not(.terminal-match-active)").allTextContents()).join(""), "Initial");
  await page.getByRole("button", { name: "Next match" }).click();
  assert.equal((await output.locator(".terminal-match-active").allTextContents()).join(""), "Initial");
});

test("passive Split keeps focus as its link moves and falls back only when the link disappears", async (t) => {
  let step = 0;
  const href = "https://example.test/document";
  const docs = (index) => ({ ...row("Docs", index, 13), links: [{ start: 0, end: 4, url: href }] });
  const { page } = await start(t, userWorkspace, async (page) => {
    await page.route("**/api/v2/actions/terminal.updates", async (route) => {
      const request = route.request().postDataJSON().request;
      const response = await route.fetch();
      if (request.pane_id !== secondPane) return route.fulfill({ response });
      const body = await response.json();
      if (request.after == null) {
        body.result.value.snapshot.rows_data[1] = docs(1);
      } else if (step > 0 && request.after === snapshot.seq) {
        body.result.value.deltas = [{ ...delta, dirty_rows: [row("Changed passive row", 0, 12)] }];
      } else if (step > 1 && request.after === delta.seq) {
        body.result.value.deltas = [{ ...delta, seq: delta.seq + 1, dirty_rows: [
          docs(0), { ...row("Same URL", 1, 14), links: [{ start: 0, end: 8, url: href }] },
          row("Scrolled row", 2, 15), row("New bottom row", 3, 16),
        ] }];
      } else if (step > 2 && request.after === delta.seq + 1) {
        body.result.value.deltas = [{ ...delta, seq: delta.seq + 2, dirty_rows: [row("Link removed", 0, 13)] }];
      }
      await route.fulfill({ response, json: body });
    });
  });
  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  const passive = page.getByRole("region", { name: "Runner terminal" }).locator("pre");
  const link = passive.getByRole("link", { name: "Docs" });
  await link.focus();
  const focused = await link.elementHandle();
  step = 1;
  await passive.getByText("Changed passive row").waitFor();
  assert(await focused.evaluate((node) => node === document.activeElement && node.isConnected));
  step = 2;
  await passive.getByRole("link", { name: "Same URL" }).waitFor();
  assert(await link.evaluate((node) => node === document.activeElement));
  assert(!(await focused.evaluate((node) => node.isConnected)));
  step = 3;
  await passive.getByText("Link removed").waitFor();
  assert(await passive.evaluate((node) => node === document.activeElement));
});

test("HTTPS PNG links in focused and split terminal output open in the browser", async (t) => {
  const href = "https://example.test/build-duration.png";
  const { page, calls, errors } = await start(t, userWorkspace, async (page) => {
    await page.context().route(href, (route) => route.fulfill({ body: "External image fixture" }));
    await page.route("**/api/v2/actions/terminal.updates", async (route) => {
      const request = route.request().postDataJSON().request;
      const response = await route.fetch();
      if (request.after != null) return route.fulfill({ response });
      const body = await response.json();
      body.result.value.snapshot.rows_data[1] = {
        ...row("Build chart", 1, 13),
        links: [{ start: 0, end: 11, url: href }],
      };
      await route.fulfill({ response, json: body });
    });
  });

  const openLink = async (link, activate) => {
    const [popup] = await Promise.all([page.waitForEvent("popup"), activate(link)]);
    try {
      assert.equal(popup.url(), href);
      assert.equal(await popup.evaluate(() => window.opener), null);
    } finally {
      await popup.close();
    }
  };
  await openLink(page.getByTestId("terminal-output").getByRole("link", { name: "Build chart" }),
    (link) => link.press("Enter"));
  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  await openLink(page.getByRole("region", { name: "Runner terminal" }).getByRole("link", { name: "Build chart" }),
    (link) => link.click());
  assert(!calls.some(({ request }) => request.action === "terminal.preview_image"));
  assert.deepEqual(errors, []);
});

test("plain URLs wrapped across terminal rows are clickable in Focus and Split", async (t) => {
  const href = "https://example.test/a_(b)";
  const { page } = await start(t, userWorkspace, async (page) => {
    await page.route("**/api/v2/actions/terminal.updates", async (route) => {
      const request = route.request().postDataJSON().request;
      const response = await route.fetch();
      if (request.after != null) return route.fulfill({ response });
      const body = await response.json();
      const current = body.result.value.snapshot;
      current.terminal_modes.mouse = "Off";
      current.rows_data.splice(0, 3,
        { ...row("作: (https://", 0, 12), wraps: true, wrap_column: 13 },
        row("example.test/a_(b)), rest", 1, 13),
        { ...row("https://visible.test/path", 2, 14),
          links: [{ start: 0, end: 25, url: "https://actual.test/" }] },
      );
      await route.fulfill({ response, json: body });
    });
  });
  const inspect = async (terminal) => {
    const tail = terminal.getByRole("link", { name: "example.test/a_(b)", exact: true });
    await tail.waitFor({ state: "attached" });
    assert.equal(await tail.getAttribute("href"), href);
    assert.equal(await terminal.getByRole("link", { name: "https://", exact: true }).getAttribute("href"), href);
    assert.equal(await terminal.getByRole("link", { name: "https://visible.test/path", exact: true }).getAttribute("href"),
      "https://actual.test/");
  };
  const output = page.getByTestId("terminal-output");
  await inspect(output);
  const tail = await output.getByRole("link", { name: "example.test/a_(b)", exact: true }).boundingBox();
  await page.mouse.move(tail.x + 3, tail.y + tail.height / 2);
  await page.mouse.down();
  await page.mouse.move(tail.x + tail.width - 3, tail.y + tail.height / 2, { steps: 6 });
  await page.mouse.up();
  assert.match(await output.evaluate(() => getSelection().toString()), /example\.test/);
  await output.evaluate(() => getSelection().removeAllRanges());
  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  await inspect(page.getByRole("region", { name: "Runner terminal" }));
});

for (const role of ["agent", "service", "runner"]) {
  test(`compact Split Find keeps ${role} output visible without overlapping other panes`, async (t) => {
    const service = { ...userWorkspace.panes[1], role: "service", id: spawnedPane };
    const workspace = { ...userWorkspace, panes: [userWorkspace.panes[0], service, userWorkspace.panes[1]] };
    const { page, state } = await start(t, workspace, undefined, { hasTouch: true, ignoreDefaultArgs: ["--hide-scrollbars"] });
    await page.setViewportSize({ width: 320, height: 640 });
    await page.getByRole("button", { name: "Split terminals", exact: true }).click();
    await page.locator(`#terminals button[data-role="${role}"]`).click();
    const split = page.locator("#terminal-layout");
    assert.equal(await split.getAttribute("data-active-role"), role);
    const railHeight = () => page.locator("#workspace-rail").evaluate((rail) => rail.clientHeight);
    const baselineRail = await railHeight();
    const initialHeight = (await split.boundingBox()).height;
    await page.getByRole("button", { name: "Find", exact: true }).click();
    const query = page.getByLabel("Find terminal text");
    await query.fill("earlier");
    await query.press("Enter");
    await page.locator("#search-result").getByText(/matches/).waitFor();
    const check = async () => {
      assert(await split.evaluate(() => {
        const active = document.getElementById("terminal-area");
        const viewport = document.getElementById("terminal-viewport");
        const footer = active.querySelector("footer");
        const style = getComputedStyle(viewport);
        const content = viewport.clientHeight - parseFloat(style.paddingTop) - parseFloat(style.paddingBottom);
        return content + 1 >= parseFloat(style.lineHeight) &&
          footer.getBoundingClientRect().bottom <= active.getBoundingClientRect().bottom + 1;
      }), "one full output row and the footer fit inside the active pane");
      assert.equal(await railHeight(), baselineRail);
    };
    await check();
    if (role === "service") {
      const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
      if (capture) await page.screenshot({ path: join(capture, "browser-phone-split-find.png") });
      for (const [label, field, movement] of [["Agent height", "upper", -44], ["Runner divider", "lower", 44]]) {
        const divider = page.getByRole("separator", { name: label });
        await divider.scrollIntoViewIfNeeded();
        const before = await divider.boundingBox();
        const initialRatio = Number(await divider.getAttribute("aria-valuenow"));
        await page.mouse.move(before.x + before.width / 2, before.y + before.height / 2);
        await page.mouse.down();
        await page.mouse.move(before.x + before.width / 2, before.y + before.height / 2 + movement, { steps: 4 });
        const savedRatio = Number(await divider.getAttribute("aria-valuenow"));
        const after = await divider.boundingBox();
        await page.mouse.up();
        assert.notEqual(savedRatio, initialRatio);
        assert(Math.abs(after.y - before.y) > 4, `${label} visibly moves`);
        await poll(() => state.settings.document.layout.splits?.[field] === Math.round(savedRatio * 10));
        await check();
      }
    }
    await page.evaluate(() => document.documentElement.style.setProperty("--terminal-font-size", "32px"));
    await check();
    await query.press("Escape");
    await query.waitFor({ state: "hidden" });
    assert.equal((await split.boundingBox()).height, initialHeight);
    await check();
  });
}

test("a healthy passive Split card keeps refreshing during another card's held read", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const service = { ...userWorkspace.panes[0], role: "service", id: spawnedPane };
  const { page, state } = await start(t, { ...userWorkspace, panes: [...userWorkspace.panes, service] });
  let pending = false;
  await page.route("**/api/v2/actions/terminal.updates", async (route) => {
    const request = route.request().postDataJSON().request;
    if (pending || request.pane_id !== secondPane) return route.continue();
    pending = true;
    const response = await route.fetch();
    await held;
    await route.fulfill({ response });
  });
  try {
    await page.getByRole("button", { name: "Split terminals", exact: true }).click();
    const healthy = page.getByRole("region", { name: "Service terminal" });
    await healthy.getByText("Started runner output").waitFor();
    await poll(() => pending);
    state.sendDelta = true;
    await healthy.getByText("Delta arrived").waitFor();
    assert.equal(await page.getByRole("region", { name: "Runner terminal" }).getByText("Loading terminal…").count(), 1);
  } finally {
    release();
    await page.unrouteAll({ behavior: "wait" });
  }
});

test("browser history pages and scrolls without gaps in a tall terminal", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.tallTerminal = { rows: 240, scrollback: 600 };
  });
  const output = page.getByTestId("terminal-output");
  await output.getByText("Row 600", { exact: true }).waitFor({ state: "attached" });
  const history = () => calls.filter(({ request }) => request.action === "terminal.scrollback").map(({ request }) => request);

  await page.getByRole("button", { name: "Older output" }).click();
  await poll(() => history().length === 1);
  assert.deepEqual([history()[0].offset_from_bottom, history()[0].count], [200, 200]);
  await output.getByText("Row 440", { exact: true }).waitFor({ state: "attached" });
  await output.getByText("Row 639", { exact: true }).waitFor({ state: "attached" });

  await page.getByRole("textbox", { name: "Interactive terminal" }).press("Shift+PageUp");
  await poll(() => history().length === 2);
  assert.deepEqual([history()[1].offset_from_bottom, history()[1].count], [400, 200]);
  await output.getByText("Row 240", { exact: true }).waitFor({ state: "attached" });
  await output.getByText("Row 439", { exact: true }).waitFor({ state: "attached" });

  const viewport = page.locator("#terminal-viewport");
  await viewport.evaluate((node) => { node.scrollTop = 0; });
  await viewport.dispatchEvent("wheel", { deltaY: -8000, deltaMode: 0, cancelable: true });
  await poll(() => history().length === 3);
  assert.deepEqual([history()[2].offset_from_bottom, history()[2].count], [600, 200]);
  await output.getByText("Row 40", { exact: true }).waitFor({ state: "attached" });
  await output.getByText("Row 239", { exact: true }).waitFor({ state: "attached" });
});

for (const transition of ["Live output", "terminal input", "Shift+End"]) {
  test(`${transition} reveals the cursor when returning from a tall terminal's history`, async (t) => {
    const { page, calls } = await start(t, userWorkspace, (_, state) => {
      state.tallTerminal = { rows: 100, scrollback: 200, cursorRow: 98 };
    });
    await page.setViewportSize({ width: 1200, height: 760 });
    const output = page.getByTestId("terminal-output");
    const cursor = output.locator(".terminal-cursor");
    await cursor.waitFor({ state: "attached" });
    const viewport = page.locator("#terminal-viewport");
    await viewport.evaluate((node) => {
      node.style.flex = "0 0 300px";
      node.style.overflowAnchor = "none";
      node.scrollTop = 0;
    });
    assert(await cursor.evaluate((node) => node.getBoundingClientRect().top >
      document.getElementById("terminal-viewport").getBoundingClientRect().bottom));
    const scrollPosition = page.locator(".terminal-header").getByRole("status");
    await page.getByRole("button", { name: "Older output" }).click();
    await scrollPosition.getByText(/^\[SCROLL -\d+\]$/).waitFor();
    await viewport.evaluate((node) => { node.scrollTop = 0; });
    if (transition === "Live output") await page.getByRole("button", { name: transition }).click();
    else if (transition === "Shift+End") {
      await page.getByRole("textbox", { name: "Interactive terminal" }).press("Shift+End");
      await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
      assert(!calls.some(({ request }) => request.action === "terminal.send_bytes"));
    } else {
      await page.getByRole("textbox", { name: "Interactive terminal" }).press("a");
      await poll(() => calls.some(({ request }) => request.action === "terminal.input"));
    }
    await cursor.waitFor({ state: "attached" });
    await scrollPosition.waitFor({ state: "hidden" });
    await page.waitForFunction(() => {
      const node = document.querySelector("#screen .terminal-cursor");
      if (!node) return false;
      const view = document.getElementById("terminal-viewport");
      const top = view.getBoundingClientRect().top + view.clientTop;
      const cursorBounds = node.getBoundingClientRect();
      return cursorBounds.top >= top - 1 && cursorBounds.bottom <= top + view.clientHeight + 1;
    });
    await viewport.evaluate((node) => { node.scrollTop = 0; });
    await page.evaluate(() => pollTerminal());
    assert.equal(await viewport.evaluate((node) => node.scrollTop), 0);
  });
}

test("browser history reaches the oldest retained output below a taller live grid", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.tallTerminal = { rows: 300, scrollback: 100 };
  });
  const output = page.getByTestId("terminal-output");
  await output.getByText("Row 100", { exact: true }).waitFor({ state: "attached" });
  const older = page.getByRole("button", { name: "Older output" });
  await older.click();
  const history = () => calls.find(({ request }) => request.action === "terminal.scrollback")?.request;
  await poll(() => Boolean(history()));
  assert.deepEqual([history().offset_from_bottom, history().count], [200, 200]);
  await output.getByText("Row 0", { exact: true }).waitFor({ state: "attached" });
  assert.equal(await older.isDisabled(), true);
  await page.getByRole("button", { name: "Live output" }).click();
  await output.getByText("Row 399", { exact: true }).waitFor({ state: "attached" });
  assert.equal(await older.isEnabled(), true);
});

test("browser history centers a search match inside the bounded page of a tall terminal", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.tallTerminal = { rows: 400, scrollback: 350, match: 240 };
  });
  await page.getByRole("button", { name: "Find", exact: true }).click();
  await page.getByLabel("Find terminal text").fill("Needle");
  await page.getByRole("button", { name: "Search terminal" }).click();
  const history = () => calls.find(({ request }) => request.action === "terminal.scrollback")?.request;
  await poll(() => Boolean(history()));
  assert.deepEqual([history().offset_from_bottom, history().count], [409, 200]);
  const match = page.getByTestId("terminal-output").locator(".terminal-match");
  await match.waitFor({ state: "attached" });
  assert.equal(await match.textContent(), "Needle");
});

for (const action of ["Find", "Activity", "missing Activity row"]) {
  test(`${action} resolves reordered physical history through the anchored read`, async (t) => {
    const target = action === "Find" ? 103 : 150;
    const { page, calls, state } = await start(t, userWorkspace, (_, state) => {
      state.tallTerminal = { rows: 4, scrollback: 114, match: target };
      state.anchoredHistory = { target, missing: action === "missing Activity row" };
    });
    const output = page.getByTestId("terminal-output");
    await output.getByText("Row 117", { exact: true }).waitFor();
    if (action === "Find") {
      await page.getByRole("button", { name: "Find", exact: true }).click();
      await page.getByLabel("Find terminal text").fill("Needle");
      await page.getByRole("button", { name: "Search terminal" }).click();
    } else {
      await page.getByRole("button", { name: "Activity", exact: true }).click();
      const activity = page.getByRole("dialog", { name: "Workspace activity" });
      await activity.getByText("This workspace has no recorded activity.").waitFor();
      recordFixtureActivity(state, fixture.workspace, fixtureAgentOutput(fixture.pane, target));
      await activity.getByRole("button", { name: "Check for new activity" }).click();
      await activity.getByRole("button", { name: "View recorded output" }).click();
    }
    const anchored = () => calls.find(({ request }) => request.action === "terminal.scrollback_at")?.request;
    await poll(() => anchored());
    assert.deepEqual(anchored(), { action: "terminal.scrollback_at", pane_id: fixture.pane, abs_row: target, history_generation: 0, count: 4 });
    assert.equal(calls.find(({ request }) => request === anchored()).request_id, null);
    assert(!calls.some(({ request }) => request.action === "terminal.scrollback"));
    if (state.anchoredHistory.missing) {
      await page.getByTestId("workbench-status").getByText("The terminal no longer retains that output.").waitFor();
      assert.equal(await output.getByText("Row 117", { exact: true }).count(), 1);
    } else {
      await output.getByText("Needle", { exact: true }).waitFor();
      if (action === "Find") assert.equal(await output.locator(".terminal-match").textContent(), "Needle");
      assert.equal(await page.evaluate(() => terminal.historyOffset), 3);
    }
  });
}

test("an anchored row reported as live waits for a fresh terminal viewport", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.tallTerminal = { rows: 4, scrollback: 114 };
    state.anchoredHistory = { target: 118, live: true };
  });
  const output = page.getByTestId("terminal-output");
  await output.getByText("Row 117", { exact: true }).waitFor();
  let pending = false;
  await page.route("**/api/v2/actions/terminal.updates", async (route) => {
    const response = await route.fetch();
    pending = true;
    await held;
    await route.fulfill({ response });
  }, { times: 1 });
  const previous = page.evaluate(() => pollTerminal());
  await poll(() => pending);
  const anchored = page.waitForResponse((response) => response.url().endsWith("/terminal.scrollback_at"));
  const showing = page.evaluate(async () => {
    const located = await showTerminalRow(118);
    return { located, row: screen.querySelector('[data-row="118"]')?.textContent, history: terminal.history };
  });
  await poll(() => calls.some(({ request }) => request.action === "terminal.scrollback_at"));
  await afterBrowserReply(page, await anchored);
  release();
  await previous;
  assert.deepEqual(await showing, { located: true, row: "Fresh live row", history: null });
});

test("a transient capability discovery failure does not substitute legacy history arithmetic", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.tallTerminal = { rows: 4, scrollback: 114, match: 103 };
    state.anchoredHistory = { target: 103 };
  });
  await page.route("**/api/v2/actions", (route) => route.fulfill({ status: 503,
    json: { error: { code: "io_error", message: "Action catalog temporarily unavailable." } },
  }), { times: 1 });
  const output = page.getByTestId("terminal-output");
  await output.getByText("Row 117", { exact: true }).waitFor();
  await page.getByRole("button", { name: "Find", exact: true }).click();
  await page.getByLabel("Find terminal text").fill("Needle");
  const search = page.getByRole("button", { name: "Search terminal" });
  await search.click();
  await page.getByTestId("workbench-status").getByText("Action catalog temporarily unavailable.").waitFor();
  assert.equal(await output.getByText("Row 117", { exact: true }).count(), 1);
  assert(!calls.some(({ request }) => request.action.startsWith("terminal.scrollback")));
  await search.click();
  await output.getByText("Needle", { exact: true }).waitFor();
  assert(calls.some(({ request }) => request.action === "terminal.scrollback_at"));
  assert(!calls.some(({ request }) => request.action === "terminal.scrollback"));
});

test("an anchored Find row moving from live into history is re-resolved once", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.tallTerminal = { rows: 4, scrollback: 114, match: 118 };
    state.anchoredHistory = { target: 118, live: true, movesToHistory: true };
  });
  const output = page.getByTestId("terminal-output");
  await output.getByText("Row 117", { exact: true }).waitFor();
  await page.getByRole("button", { name: "Find", exact: true }).click();
  await page.getByLabel("Find terminal text").fill("Needle");
  await page.getByRole("button", { name: "Search terminal" }).click();
  await output.locator(".terminal-match").getByText("Needle", { exact: true }).waitFor();
  const reads = calls.filter(({ request }) => request.action === "terminal.scrollback_at").map(({ request }) => request);
  assert.equal(reads.length, 2);
  assert.deepEqual(reads[0], reads[1]);
  assert.deepEqual(await page.evaluate(() => ({ live: terminal.grid.rows_data.at(-1).abs_row, offset: terminal.historyOffset })),
    { live: 119, offset: 3 });
});

test("an anchored Find reply cannot reveal a row after the query changes", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let pending = false;
  const { page } = await start(t, userWorkspace, async (page, state) => {
    state.tallTerminal = { rows: 4, scrollback: 114, match: 103 };
    state.anchoredHistory = { target: 103 };
    await page.route("**/api/v2/actions/terminal.scrollback_at", async (route) => {
      const response = await route.fetch();
      pending = true;
      await held;
      await route.fulfill({ response, headers: { ...response.headers(), "x-fixture-held": "true" } });
    }, { times: 1 });
  });
  const output = page.getByTestId("terminal-output");
  await output.getByText("Row 117", { exact: true }).waitFor();
  await page.getByRole("button", { name: "Find", exact: true }).click();
  const query = page.getByLabel("Find terminal text");
  await query.fill("Needle");
  await page.getByRole("button", { name: "Search terminal" }).click();
  await poll(() => pending);
  await query.fill("Replacement query");
  const delayed = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
  release();
  await afterBrowserReply(page, await delayed);
  assert.equal(await output.getByText("Row 117", { exact: true }).count(), 1);
  assert.equal(await output.getByText("Needle", { exact: true }).count(), 0);
});

test("Activity opens the retained row inside a bounded page of a tall terminal", async (t) => {
  const { page, calls, state } = await start(t, userWorkspace, (_, state) => {
    state.tallTerminal = { rows: 400, scrollback: 400, recorded: 399 };
  });
  const output = page.getByTestId("terminal-output");
  await output.getByText("Row 799", { exact: true }).waitFor({ state: "attached" });
  await page.setViewportSize({ width: 1200, height: 800 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await page.getByRole("navigation", { name: "Workspaces", exact: true })
    .getByRole("button", { name: "Activity", exact: true }).click();
  const activity = page.getByRole("dialog", { name: "Workspace activity" });
  await activity.getByText("This workspace has no recorded activity.").waitFor();
  recordFixtureActivity(state, fixture.workspace, fixtureAgentOutput(fixture.pane, 399));
  await activity.getByRole("button", { name: "Check for new activity" }).click();
  await activity.getByRole("button", { name: "View recorded output" }).click();
  assert(await board.isHidden());
  assert(await page.locator("#terminal-capture").evaluate((node) => node === document.activeElement));
  const history = () => calls.find(({ request }) => request.action === "terminal.scrollback")?.request;
  await poll(() => Boolean(history()));
  assert.deepEqual([history().offset_from_bottom, history().count], [300, 200]);
  await output.getByText("Row 399", { exact: true }).waitFor({ state: "attached" });
  await page.waitForFunction(() => {
    const viewport = document.querySelector("#terminal-viewport").getBoundingClientRect();
    const row = document.querySelector('#screen [data-row="399"]').getBoundingClientRect();
    return row.top >= viewport.top && row.bottom <= viewport.bottom;
  });
});

test("the rail recaps a workspace visit without consuming the Activity dialog history", async (t) => {
  const second = { ...userWorkspace, id: "77777777-7777-4777-8777-777777777777", name: "Other workspace", panes: [] };
  const { page, state } = await start(t, userWorkspace, (_, state) => {
    state.workspaces = [userWorkspace, second];
    recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 1 } });
  });
  const recap = page.getByRole("region", { name: "Since you left" });
  await recap.getByText("First visit", { exact: true }).waitFor();
  await page.getByTestId("workspace-" + second.id).click();
  await page.getByRole("heading", { name: second.name, exact: true }).waitFor();
  await recap.getByText("First visit", { exact: true }).waitFor();

  recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 4 } });
  recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 4 } });
  recordFixtureActivity(state, fixture.workspace, { Agent: { pane_id: fixture.pane, state: "thinking" } });
  await page.getByTestId("workspace-" + fixture.workspace).click();
  await recap.getByText("Ports changed · 4 bound", { exact: true }).waitFor();
  assert.equal(await recap.getByText("Ports changed · 4 bound", { exact: true }).count(), 1);
  assert.equal(await recap.getByText("Ports changed · 1 bound", { exact: true }).count(), 0);
  await page.getByRole("button", { name: "Activity", exact: true }).click();
  const activity = page.getByRole("dialog", { name: "Workspace activity" });
  await activity.getByText(/Bound ports · 4/).first().waitFor();
  assert.equal(await activity.getByText(/Bound ports · 4/).count(), 2);
  await activity.getByRole("button", { name: "Close", exact: true }).click();
  await page.setViewportSize({ width: 320, height: 720 });
  const agent = recap.getByRole("button", { name: "Agent started thinking", exact: true });
  assert((await agent.boundingBox()).height >= 44);
  await agent.press("Enter");
  await page.waitForFunction(() => document.activeElement?.id === "terminal-capture");
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
});

test("short Workspace activity scrolls history below fixed refresh and close actions", async (t) => {
  const { page, state } = await start(t, userWorkspace, undefined, { hasTouch: true, ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.setViewportSize({ width: 320, height: 420 });
  await page.getByRole("button", { name: "Activity", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Workspace activity" });
  await dialog.getByText("This workspace has no recorded activity.").waitFor();
  for (let bound = 1; bound <= 30; bound++) {
    recordFixtureActivity(state, fixture.workspace, { Ports: { bound } });
  }
  await dialog.getByRole("button", { name: "Check for new activity", exact: true }).click();
  const history = dialog.locator("#journal-list");
  await history.getByRole("listitem").first().waitFor();
  await poll(() => history.evaluate((node) => node.clientHeight > 0 && node.scrollHeight > node.clientHeight));
  const header = dialog.locator("header");
  const initial = await header.boundingBox();
  const bounds = await history.boundingBox();
  await page.mouse.move(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2);
  await page.mouse.wheel(0, 340);
  await poll(() => history.evaluate((node) => node.scrollTop > 0));
  assert.deepEqual(await header.boundingBox(), initial);
  assert.equal(await dialog.evaluate((node) => node.scrollTop), 0);
  await history.focus();
  assert(await history.evaluate((node) => node === document.activeElement));
  await dialog.getByRole("button", { name: "Close", exact: true }).click();
  await dialog.waitFor({ state: "hidden" });
});

test("Activity replays only new entries when each workspace is reopened", async (t) => {
  const second = { ...userWorkspace, id: "77777777-7777-4777-8777-777777777777", name: "Other workspace", panes: [] };
  const { page, calls, state } = await start(t, userWorkspace, (_, state) => {
    state.workspaces = [userWorkspace, second];
    recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 1 } });
  });
  const open = page.getByRole("button", { name: "Activity", exact: true });
  const activity = page.getByRole("dialog", { name: "Workspace activity" });
  const close = activity.getByRole("button", { name: "Close", exact: true });
  const empty = activity.getByText("This workspace has no recorded activity.");
  await poll(() => calls.some(({ request }) => request.action === "workspace.activity" && request.after === null));
  recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 4 } });
  await open.click();
  await activity.getByText(/Bound ports · 4/).waitFor();
  assert.equal(await activity.getByText(/Bound ports · 1/).count(), 0);
  await close.click();
  recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 2 } });

  await page.getByTestId("workspace-" + second.id).click();
  await page.getByRole("heading", { name: second.name, exact: true }).waitFor();
  await open.click();
  await empty.waitFor();
  await close.click();
  recordFixtureActivity(state, second.id, { Ports: { bound: 3 } });

  await page.getByTestId("workspace-" + fixture.workspace).click();
  await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
  await open.click();
  await activity.getByText(/Bound ports · 2/).waitFor();
  assert.equal(await activity.getByText(/Bound ports · [13]/).count(), 0);
  await close.click();
  await open.click();
  await activity.getByText(/Bound ports · 2/).waitFor();
  assert.equal(await activity.getByRole("listitem").count(), 2);
  await close.click();
  await page.getByTestId("workspace-" + second.id).click();
  await page.getByRole("heading", { name: second.name, exact: true }).waitFor();
  await open.click();
  await activity.getByText(/Bound ports · 3/).waitFor();
  const reads = calls.filter(({ request }) => request.action === "workspace.activity").map(({ request }) => request);
  // A return reads once for the rail and once from the dialog's own cursor.
  assert.deepEqual(reads.map(({ workspace_id, after }) => [workspace_id, after?.seq ?? null]),
    [[fixture.workspace, null], [fixture.workspace, 1], [second.id, null], [second.id, 0],
      [fixture.workspace, 1], [fixture.workspace, 2], [fixture.workspace, 3], [second.id, 0], [second.id, 0]]);
});

test("a recap reply cannot replace or acknowledge activity from a subsequent visit", async (t) => {
  const second = { ...userWorkspace, id: "77777777-7777-4777-8777-777777777777", name: "Other workspace", panes: [] };
  const { page, state } = await start(t, userWorkspace, (_, state) => {
    state.workspaces = [userWorkspace, second];
  });
  const recap = page.getByRole("region", { name: "Since you left" });
  await recap.getByText("First visit", { exact: true }).waitFor();
  const select = (id) => page.getByTestId("workspace-" + id).click();
  await select(second.id);
  await recap.getByText("First visit", { exact: true }).waitFor();
  recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 1 } });
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let intercepted = false;
  await page.route("**/api/v2/actions/workspace.activity", async (route) => {
    const request = route.request().postDataJSON().request;
    if (intercepted || request.workspace_id !== fixture.workspace || !request.after) {
      await route.continue();
      return;
    }
    const response = await route.fetch();
    intercepted = true;
    await held;
    await route.fulfill({ response, headers: { "x-fixture-held": "recap" } });
  });
  await select(fixture.workspace);
  await poll(() => intercepted);
  await select(second.id);
  await recap.getByText("No changes observed while away", { exact: true }).waitFor();
  recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 2 } });
  await select(fixture.workspace);
  await recap.getByText("Ports changed · 2 bound", { exact: true }).waitFor();
  const late = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "recap");
  release();
  await afterBrowserReply(page, await late);
  assert.equal(await recap.getByText("Ports changed · 2 bound", { exact: true }).count(), 1);
  await page.reload();
  await recap.getByText("No changes observed while away", { exact: true }).waitFor();
});

test("the rail recaps activity after returning to the same browser workspace", async (t) => {
  const { page, state } = await start(t);
  const recap = page.getByRole("region", { name: "Since you left" });
  await recap.getByText("First visit", { exact: true }).waitFor();
  // Headless Chromium emulates focus on every page, so drive the document focus state directly.
  await page.evaluate(() => {
    Object.defineProperty(document, "hasFocus", { configurable: true, value: () => false });
    window.dispatchEvent(new Event("blur"));
  });
  recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 7 } });
  await recap.getByText("First visit", { exact: true }).waitFor();
  await page.evaluate(() => {
    delete document.hasFocus;
    window.dispatchEvent(new Event("focus"));
  });
  await recap.getByText("Ports changed · 7 bound", { exact: true }).waitFor();
});

test("a delayed Activity page cannot replace the replay from a reopened dialog", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let delayed = false;
  const { page, calls, state } = await start(t);
  const open = page.getByRole("button", { name: "Activity", exact: true });
  const activity = page.getByRole("dialog", { name: "Workspace activity" });
  const close = activity.getByRole("button", { name: "Close", exact: true });
  await open.click();
  await activity.getByText("This workspace has no recorded activity.").waitFor();
  await close.click();
  recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 1 } });
  await page.route("**/api/v2/actions/workspace.activity", async (route) => {
    const hold = !delayed;
    const response = await route.fetch();
    if (hold) {
      delayed = true;
      await held;
      await route.fulfill({ response, headers: { "x-fixture-held": "true" } });
    } else await route.fulfill({ response });
  });
  await open.click();
  await poll(() => delayed);
  await close.click();
  recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 2 } });
  await open.click();
  await activity.getByText(/Bound ports · 2/).waitFor();
  const late = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
  release();
  await afterBrowserReply(page, await late);
  await activity.getByRole("button", { name: "Check for new activity" }).click();
  await poll(() => calls.filter(({ request }) => request.action === "workspace.activity").length === 5);
  assert.equal(calls.findLast(({ request }) => request.action === "workspace.activity").request.after.seq, 2);
  assert.equal(await activity.getByRole("listitem").count(), 2);
});

for (const failure of ["request failure", "wrong workspace"]) {
  test(`Activity retries the observation watermark after a ${failure}`, async (t) => {
    let completed = 0;
    const { page, calls, state } = await start(t, userWorkspace, async (page, state) => {
      recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 1 } });
      await page.route("**/api/v2/actions/workspace.activity", async (route) => {
        const response = await route.fetch();
        if (completed === 0 && failure === "request failure") {
          await route.fulfill({ status: 500, json: { error: { code: "io_error", message: "Activity unavailable." } } });
        } else if (completed === 0) {
          const body = await response.json();
          body.result.value.Activity.workspace_id = "77777777-7777-4777-8777-777777777777";
          await route.fulfill({ response, json: body });
        } else await route.fulfill({ response });
        completed++;
      });
    });
    await poll(() => completed === 1);
    await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    await page.evaluate(() => refreshWorkspace(true));
    await poll(() => completed === 2);
    recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 2 } });
    await page.getByRole("button", { name: "Activity", exact: true }).click();
    const activity = page.getByRole("dialog", { name: "Workspace activity" });
    await activity.getByText(/Bound ports · 2/).waitFor();
    assert.equal(await activity.getByText(/Bound ports · 1/).count(), 0);
    const reads = calls.filter(({ request }) => request.action === "workspace.activity");
    assert.deepEqual(reads.map(({ request }) => request.after?.seq ?? null), [null, null, 1]);
  });
}

test("an Activity baseline is shared with overlapping workspace observations and dialog opens", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let attempted = 0;
  let rejected = false;
  const { page, calls, state } = await start(t, userWorkspace, async (page) => {
    await page.route("**/api/v2/actions/workspace.activity", async (route) => {
      const request = route.request().postDataJSON().request;
      const response = await route.fetch();
      if (request.after === null) {
        if (++attempted === 1) {
          await route.fulfill({ status: 500, json: { error: { code: "io_error", message: "Activity unavailable." } } });
          rejected = true;
          return;
        }
        if (attempted === 2) await held;
      }
      await route.fulfill({ response });
    });
  });
  await poll(() => rejected);
  await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  const open = page.getByRole("button", { name: "Activity", exact: true });
  const activity = page.getByRole("dialog", { name: "Workspace activity" });
  await open.click();
  await poll(() => attempted === 2);
  await page.evaluate(() => refreshWorkspace(true));
  await activity.getByRole("button", { name: "Close", exact: true }).click();
  await open.click();
  recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 2 } });
  release();
  await activity.getByText(/Bound ports · 2/).waitFor();
  assert.deepEqual(calls.filter(({ request }) => request.action === "workspace.activity")
    .map(({ request }) => request.after?.seq ?? null), [null, null, 0]);
});

test("a deferred Activity jump cannot apply on a later terminal visit", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  let claimed = false;
  let pending = false;
  const { page, calls, state } = await start(t);
  await page.getByTestId("terminal-output").getByText("Initial text", { exact: false }).waitFor();
  await page.getByTestId("terminal-" + secondPane).click();
  await page.getByRole("button", { name: "Activity", exact: true }).click();
  const activity = page.getByRole("dialog", { name: "Workspace activity" });
  await activity.getByText("This workspace has no recorded activity.").waitFor();
  recordFixtureActivity(state, fixture.workspace, fixtureAgentOutput(fixture.pane, 3));
  await activity.getByRole("button", { name: "Check for new activity" }).click();
  await page.route("**/api/v2/actions/terminal.updates", async (route) => {
    const request = route.request().postDataJSON().request;
    if (claimed || request.pane_id !== fixture.pane || request.after !== null) return route.continue();
    claimed = true;
    const response = await route.fetch();
    pending = true;
    await held;
    await route.fulfill({ response, headers: { ...response.headers(), "x-fixture-held": "true" } });
  });
  try {
    await activity.getByRole("button", { name: "View recorded output" }).click();
    await poll(() => pending);
    await Promise.all([
      page.waitForResponse((response) => response.url().endsWith("/terminal.updates") &&
        response.request().postDataJSON()?.request.pane_id === secondPane),
      page.getByTestId("terminal-" + secondPane).click(),
    ]);
    await page.getByTestId("terminal-" + fixture.pane).click();
    await page.getByTestId("terminal-output").getByText("Initial text", { exact: false }).waitFor();
    const delayed = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
    release();
    await afterBrowserReply(page, await delayed);
    assert(!calls.some(({ request }) => request.action === "terminal.scrollback"));
  } finally {
    release();
    await page.unrouteAll({ behavior: "wait" });
  }
});

test("a stale setup can adopt the current baseline and retry only failed assignments", async (t) => {
  const { page, calls, errors } = await start(t, null, async (page) => {
    let startupRequest = false;
    page.on("request", (request) => { startupRequest ||= new URL(request.url()).pathname.startsWith("/api/"); });
    await page.route("**/workbench-setup.js", async (route) => {
      const response = await route.fetch();
      assert.equal(startupRequest, false);
      await route.fulfill({ response });
    });
  });
  await page.setViewportSize({ width: 1200, height: 820 });
  await page.getByTestId("open-commands").click();
  await page.getByTestId("command-palette").getByRole("button", { name: "New workspace", exact: true }).click();
  await page.getByRole("dialog", { name: "New workspace" }).getByRole("button", { name: "Fixture project" }).click();
  await page.getByRole("button", { name: "Review setup" }).click();
  const review = page.getByRole("dialog", { name: "Review setup" });
  await review.waitFor();
  const bounds = await review.boundingBox();
  assert.equal(bounds.width, 700);
  assert(bounds.height <= 500);
  assert.equal((await review.getByRole("button", { name: "Open and start 1 terminal", exact: true }).boundingBox()).height, 29);
  await review.getByText("Command details", { exact: true }).click();
  assert(await review.locator("#review-draft").evaluate((node) => node.scrollHeight > node.clientHeight));
  const command = await review.getByLabel("Development server executable", { exact: true }).boundingBox();
  const launch = await review.getByLabel("Start development server", { exact: true }).boundingBox();
  assert(launch.y + launch.height < command.y);
  assert.equal(await review.getByLabel("Development server argument 1", { exact: true }).inputValue(), "--address");
  assert.equal(await review.getByLabel("Development server argument 2", { exact: true }).inputValue(), "one two");
  await review.getByLabel("Start tests").check();
  const executable = review.getByLabel("Development server executable", { exact: true });
  const originalExecutable = await executable.inputValue();
  let release;
  let saving = false;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  await page.route("**/api/v2/actions/setup.save_and_launch", async (route) => {
    saving = true;
    await held;
    await route.fallback();
  }, { times: 1 });
  await review.getByRole("button", { name: "Open and start 2 terminals", exact: true }).press("Enter");
  await poll(() => saving);
  const draft = review.locator("#review-draft");
  assert(await draft.evaluate((node) => node.inert));
  assert(await review.locator("#review-status").evaluate((node) => {
    const status = node.getBoundingClientRect();
    const feedback = node.parentElement.getBoundingClientRect();
    return node === document.activeElement && node.textContent === "Saving terminal setup…" &&
      status.height > 0 && status.bottom <= feedback.bottom;
  }));
  await page.keyboard.type("new command");
  assert.equal(await executable.inputValue(), originalExecutable);
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.emulateMedia({ colorScheme: "dark" });
    await review.screenshot({ path: join(capture, "browser-setup-save-pending.png") });
  }
  release();
  await review.getByText(/changed since you reviewed/).waitFor();
  assert.equal(await draft.evaluate((node) => node.inert), false);
  const loadBaseline = review.getByRole("button", { name: "Load current setup" });
  assert(await loadBaseline.evaluate((node) => node === document.activeElement));
  await loadBaseline.click();
  await review.getByLabel("Start tests").check();
  await review.getByRole("button", { name: "Open and start 2 terminals", exact: true }).click();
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
  assert.deepEqual(errors, []);
});

test("short setup recovery keeps the draft editable and both recovery actions reachable", async (t) => {
  for (const partial of [false, true]) {
    const name = "Release verification and integration";
    const root = "/fixture/projects/engineering/platform/release-verification/customer-integrations/payment-and-identity/packages/workbench-checks";
    const setup = [
      { id: "saved-agent", name: "Review", role: "agent", argv: ["cat"] },
      { id: "saved-runner", name: "Unit tests", role: "runner", argv: ["cargo", "test"] },
    ];
    const { page, calls } = await start(t, { ...userWorkspace, name, root_dir: root, setup }, async (page, state) => {
      state.launches = partial ? 1 : 0;
      await page.route("**/api/v2/actions/workspace.recent", (route) => route.fulfill({ json: {
        cursor: fixture.cursor, result: rpc("RecentProjects", [{ name, root_dir: root, last_used: 1800000000, has_setup: true }]),
      } }));
    }, { hasTouch: true });
    await page.setViewportSize({ width: 320, height: 360 });
    await page.getByRole("button", { name: "New workspace", exact: true }).tap();
    const create = page.getByRole("dialog", { name: "New workspace", exact: true });
    await create.getByRole("button", { name: name + " · Open saved setup", exact: true }).tap();
    const review = page.getByRole("dialog", { name: "Review setup", exact: true });
    await review.getByText("Command details", { exact: true }).tap();
    const executable = review.getByRole("textbox", { name: "Coding agent executable", exact: true });
    await executable.fill("edited-command");
    if (partial) await review.getByRole("checkbox", { name: "Start tests", exact: true }).tap();
    await review.getByRole("button", { name: partial ? "Save and start 2 terminals" : "Save and start 1 terminal", exact: true }).tap();
    const recovery = review.getByRole("button", { name: partial ? "Retry failed launches" : "Load current setup", exact: true });
    await review.getByText(partial ? /Setup saved. Retry failed launches/ : /Setup changed since you reviewed/).waitFor();
    await recovery.waitFor();
    await executable.scrollIntoViewIfNeeded();
    assert(await executable.evaluate((node) => {
      const field = node.getBoundingClientRect();
      const dialog = node.closest("dialog").getBoundingClientRect();
      const draft = node.closest("#review-draft").getBoundingClientRect();
      return field.height >= 44 && field.top >= Math.max(dialog.top, draft.top) - 1 &&
        field.bottom <= Math.min(dialog.bottom, draft.bottom) + 1;
    }), "the full input should be readable after scrolling back to the draft");
    await executable.tap();
    await executable.fill("keep-editing");
    assert.equal(await executable.inputValue(), "keep-editing");
    await recovery.tap();
    if (partial) {
      await review.waitFor({ state: "hidden" });
      assert(calls.some(({ request }) => request.action === "setup.launch_reviewed"));
    } else {
      assert.equal(await executable.inputValue(), "edited-command");
    }
  }
});

for (const viewport of [{ width: 320, height: 262 }, { width: 340, height: 380 }, { width: 816, height: 493 }]) {
  test(`worktree inputs and actions fit a ${viewport.width}x${viewport.height} viewport`, async (t) => {
    const repository = `/fixture/${"very-long-repository-name/".repeat(10)}project`;
    const workspace = { ...userWorkspace, project: { ...userWorkspace.project, repository } };
    const hasTouch = viewport.width === 340;
    const { page } = await start(t, workspace, undefined, { hasTouch, ignoreDefaultArgs: ["--hide-scrollbars"] });
    await page.setViewportSize(viewport);
    await page.route("**/api/v2/actions/worktree.list", (route) => route.fulfill({ json: {
      cursor: fixture.cursor,
      result: rpc("Worktrees", Array.from({ length: 7 }, (_, index) => ({
        path: `${repository}/${index}`, branch: `feature-${index}`, head: "abc",
        is_primary: index === 0, is_detached: false,
      }))),
    } }));
    await page.getByRole("button", { name: "New Git worktree" }).click();
    const dialog = page.getByRole("dialog", { name: "New Git Worktree" });
    await dialog.getByRole("button", { name: /^feature-0/ }).waitFor();
    const screenshot = screenshotPath(`browser-worktree-fit-${viewport.width}.png`);
    if (screenshot) await page.screenshot({ path: screenshot });
    const geometry = await dialog.evaluate((node) => {
      const frame = node.getBoundingClientRect();
      const visible = (selector) => {
        const control = node.querySelector(selector);
        const bounds = control.getBoundingClientRect();
        const top = document.elementFromPoint(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2);
        return bounds.left >= frame.left && bounds.right <= frame.right &&
          bounds.top >= frame.top && bounds.bottom <= frame.bottom && control.contains(top);
      };
      return {
        horizontalOverflow: node.scrollWidth - node.clientWidth,
        dialogOverflow: node.scrollHeight - node.clientHeight,
        branch: visible("#branch"), intent: visible("[value=existing]"),
        cancel: visible("[data-close]"), create: visible("[type=submit]"),
      };
    });
    assert.deepEqual(geometry, {
      horizontalOverflow: 0, dialogOverflow: 0, branch: true, intent: true, cancel: true, create: true,
    });
    const footer = dialog.locator(".dialog-actions");
    if (hasTouch) {
      assert(await footer.getByRole("button").evaluateAll((buttons) =>
        buttons.every((button) => button.getBoundingClientRect().height >= 44)));
    }
    const actions = await footer.boundingBox();
    const last = dialog.getByRole("button", { name: /^feature-6/ });
    await last.focus();
    assert(await last.evaluate((control) => {
      const { x, y, width, height } = control.getBoundingClientRect();
      return control.contains(document.elementFromPoint(x + width / 2, y + height / 2));
    }), "keyboard focus reveals the last checkout");
    assert.deepEqual(await footer.boundingBox(), actions);
  });
}

test("short worktree dialog shows pending and failed creation beside the actions", async (t) => {
  const { page } = await start(t, userWorkspace, undefined, { hasTouch: true });
  await page.setViewportSize({ width: 320, height: 262 });
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  await page.route("**/api/v2/actions/worktree.create", async (route) => {
    await held;
    await route.fulfill({ status: 400, json: { error: { code: "invalid_request", message: "Branch already exists." } } });
  }, { times: 1 });
  await page.getByRole("button", { name: "New Git worktree" }).click();
  const dialog = page.getByRole("dialog", { name: "New Git Worktree" });
  const input = dialog.getByLabel("Branch", { exact: true });
  await input.fill("feature");
  const create = dialog.getByRole("button", { name: "Create worktree" });
  await create.focus();
  await create.press("Enter");
  const status = dialog.locator("#worktree-status");
  const visible = () => status.evaluate((node) => {
    const { x, y, width, height } = node.getBoundingClientRect();
    return node.contains(document.elementFromPoint(x + width / 2, y + height / 2));
  });
  await status.getByText(/Creating/).waitFor();
  assert(await visible(), "the pending message is visible without scrolling");
  release();
  await status.getByText("Branch already exists.").waitFor();
  assert(await visible(), "the error is visible without scrolling");
  assert(await create.evaluate((button) => button === document.activeElement));
  assert.equal(await input.inputValue(), "feature");
});

test("existing checkouts scroll inside the dialog and discovery can be retried", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (page) => page.emulateMedia({ colorScheme: "dark" }),
    { ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.setViewportSize({ width: 816, height: 493 });
  const checkouts = Array.from({ length: 7 }, (_, index) => ({
    path: index === 0 ? userWorkspace.root_dir : `/fixture/feature-${index}`,
    branch: index === 0 ? "main" : `feature-${index}`,
    head: "abc", is_primary: index === 0, is_detached: false,
  }));
  let attempts = 0;
  await page.route("**/api/v2/actions/worktree.list", async (route) => {
    if (++attempts <= 2) {
      await route.fulfill({ status: 500, json: { error: { code: "io_error", message: "Discovery failed." } } });
    } else {
      await route.fulfill({ json: { result: rpc("Worktrees", checkouts), cursor: fixture.cursor } });
    }
  });
  await page.getByRole("button", { name: "New Git worktree" }).click();
  const dialog = page.getByRole("dialog", { name: "New Git Worktree" });
  await dialog.getByText("Discovery failed.", { exact: true }).waitFor();
  const retry = dialog.getByRole("button", { name: "Retry loading checkouts", exact: true });
  await retry.press("Enter");
  await poll(() => attempts === 2);
  await retry.waitFor();
  assert(await retry.evaluate((node) => node === document.activeElement));
  await retry.press("Enter");
  const list = dialog.locator("#worktree-list");
  const first = list.getByRole("button", { name: /main · Primary checkout/ });
  await first.waitFor();
  assert(await first.evaluate((node) => node === document.activeElement));
  assert.equal(await list.getByRole("button").count(), 7);
  const footer = dialog.locator(".dialog-actions");
  const before = await footer.boundingBox();
  assert(await list.evaluate((node) => node.scrollHeight > node.clientHeight));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-worktree-checkouts.png") });
  const last = list.getByRole("button", { name: /^feature-6/ });
  await last.focus();
  assert(await list.evaluate((node) => node.scrollTop > 0));
  assert.deepEqual(await footer.boundingBox(), before);
  if (capture) await page.screenshot({ path: join(capture, "browser-worktree-checkouts-end.png") });
  await page.route("**/api/v2/actions/workspace.create_manual", (route) => route.fulfill({ status: 500, json: {
    error: { code: "io_error", message: "Could not open checkout." },
  } }), { times: 1 });
  await last.press("Enter");
  await dialog.getByText("Could not open checkout.", { exact: true }).waitFor();
  assert(await last.evaluate((node) => node === document.activeElement));
  if (capture) await page.screenshot({ path: join(capture, "browser-worktree-open-failed.png") });
  await last.press("Enter");
  await dialog.waitFor({ state: "hidden" });
  assert.deepEqual(calls.filter(({ request }) => request.action === "workspace.create_manual")
    .map(({ request }) => request.root_dir), ["/fixture/feature-6"]);
});

test("worktree retry uses explicit branch intent and dirty removal requires confirmation", async (t) => {
  const { page, calls } = await start(t);
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.getByRole("button", { name: "Workspace actions" }).click();
  await page.getByRole("button", { name: "Worktrees" }).click();
  const dialog = page.getByRole("dialog", { name: "New Git Worktree", exact: true });
  assert.equal((await dialog.boundingBox()).width, 420);
  const checkout = dialog.getByRole("button", { name: /main · Primary checkout/ });
  await checkout.waitFor();
  const branch = dialog.getByLabel("Branch", { exact: true });
  assert((await branch.boundingBox()).y < (await checkout.boundingBox()).y);
  assert(await branch.evaluate((node) => node === document.activeElement));
  await dialog.getByLabel("Branch", { exact: true }).fill("feature");
  const create = dialog.getByRole("button", { name: "Create worktree" });
  await create.press("Enter");
  await dialog.getByText("Branch already exists.").waitFor();
  assert(await create.evaluate((node) => node === document.activeElement));
  await dialog.getByRole("radio", { name: "Use an existing branch" }).check();
  await dialog.getByRole("button", { name: "Create worktree" }).click();
  await page.getByRole("heading", { name: "feature" }).waitFor();
  assert.deepEqual(calls.filter(({ request }) => request.action === "worktree.create")
    .map(({ request }) => [request.repo_dir, request.branch, request.intent]),
  [[userWorkspace.root_dir, "feature", "create"], [userWorkspace.root_dir, "feature", "existing"]]);

  await page.getByRole("button", { name: "Workspace actions" }).click();
  await page.getByRole("button", { name: "Close workspace" }).click();
  const close = page.getByRole("dialog", { name: "Close workspace?" });
  for (const action of ["Cancel", "Close workspace"]) {
    assert.equal((await close.getByRole("button", { name: action, exact: true }).boundingBox()).height, 29);
  }
  const teardown = close.getByLabel("Stop Compose services");
  assert.equal(await close.locator("#close-workspace-branch").textContent(), "feature");
  const warning = close.getByText("Worktree has uncommitted changes", { exact: true });
  assert(await warning.isVisible());
  assert((await warning.boundingBox()).y < (await teardown.boundingBox()).y);
  await teardown.check();
  await close.getByLabel("Remove Git worktree").check();
  const confirm = close.getByLabel("Confirm removal of a worktree with local changes");
  assert.equal(await confirm.isChecked(), false);
  await close.getByRole("button", { name: "Close workspace" }).click();
  await close.getByText("Confirm removal of the worktree with local changes before closing.").waitFor();
  assert(!calls.some(({ request }) => request.action === "workspace.close"));
  await confirm.check();
  await close.getByRole("button", { name: "Close workspace" }).click();
  await page.getByRole("heading", { name: "No workspaces open", exact: true }).waitFor();
  const data = calls.find(({ request }) => request.action === "workspace.close").request;
  assert.equal(data.workspace_id, fixture.workspace);
  assert(data.compose_down && data.remove_worktree && data.force_remove_worktree);
});

test("Close workspace shortcuts only toggle available cleanup options before confirmation", async (t) => {
  const workspace = { ...userWorkspace, git_branch: "feature",
    git_status: { is_worktree: true, dirty: true, ahead: 0, behind: 0 }, compose_teardown_available: true };
  let release;
  let submitted;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const { page } = await start(t, workspace, async (page) => {
    await page.route("**/api/v2/actions/workspace.close", async (route) => {
      submitted = route.request().postDataJSON().request;
      await held;
      await route.fulfill({ status: 400, json: { error: { code: "invalid_request", message: "Workspace close failed." } } });
    });
  });
  await page.getByRole("button", { name: "Workspace actions" }).click();
  await page.getByRole("button", { name: "Close workspace" }).click();
  const dialog = page.getByRole("dialog", { name: "Close workspace?" });
  const compose = dialog.getByLabel("Stop Compose services");
  const remove = dialog.getByLabel("Remove Git worktree");
  const force = dialog.getByLabel("Confirm removal of a worktree with local changes");
  await page.keyboard.press("f");
  assert(!await force.isChecked());
  await page.keyboard.press("Control+c");
  assert(!await compose.isChecked());
  await page.keyboard.press("c");
  assert(await compose.isChecked());
  await page.keyboard.press("w");
  await page.keyboard.press("f");
  assert(await remove.isChecked() && await force.isChecked());
  await page.keyboard.press("w");
  assert(!await remove.isChecked() && !await force.isChecked());
  await page.keyboard.press("w");
  await page.keyboard.press("f");
  assert.equal(submitted, undefined);
  await dialog.getByRole("button", { name: "Close workspace", exact: true }).press("Enter");
  await poll(() => Boolean(submitted));
  assert(submitted.compose_down && submitted.remove_worktree && submitted.force_remove_worktree);
  await page.keyboard.press("c");
  await page.keyboard.press("w");
  await page.keyboard.press("f");
  assert(await compose.isChecked() && await remove.isChecked() && await force.isChecked());
  release();
  await dialog.getByText("Workspace close failed.", { exact: true }).waitFor();
});

test("short Close workspace keeps its actions visible while dirty cleanup controls scroll", async (t) => {
  const workspace = { ...userWorkspace, git_branch: "feature",
    git_status: { is_worktree: true, dirty: true, ahead: 0, behind: 0 }, compose_teardown_available: true };
  const { page, calls } = await start(t, workspace, undefined, { hasTouch: true });
  await page.setViewportSize({ width: 320, height: 262 });
  await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
  await page.getByRole("button", { name: "Launch and workspace actions", exact: true }).tap();
  await page.getByRole("button", { name: "Close workspace", exact: true }).tap();
  const dialog = page.getByRole("dialog", { name: "Close workspace?", exact: true });
  const close = dialog.getByRole("button", { name: "Close workspace", exact: true });
  const remove = dialog.getByRole("checkbox", { name: "Remove Git worktree", exact: true });
  const force = dialog.getByRole("checkbox", { name: "Confirm removal of a worktree with local changes", exact: true });
  await assertDialogActionsVisible(dialog, 2);
  const position = await close.boundingBox();
  await remove.locator("..").tap();
  await force.waitFor();
  await assertDialogActionsVisible(dialog, 2);
  assert.deepEqual(await close.boundingBox(), position);
  const screenshot = screenshotPath("browser-close-workspace-short.png");
  if (screenshot) await dialog.screenshot({ path: screenshot });
  await close.tap();
  await dialog.getByRole("status").getByText("Confirm removal of the worktree with local changes before closing.").waitFor();
  assert(!calls.some(({ request }) => request.action === "workspace.close"));
  await assertDialogActionsVisible(dialog, 2);
  await force.locator("..").tap();
  assert(await force.isChecked());
  await assertDialogActionsVisible(dialog, 2);
  await dialog.getByRole("button", { name: "Cancel", exact: true }).tap();
  await dialog.waitFor({ state: "hidden" });
  assert(!calls.some(({ request }) => request.action === "workspace.close"));
});

test("workspace close adapts to a newly dirty worktree and keeps coarse controls reachable", async (t) => {
  const gitStatus = { is_worktree: true, dirty: false, ahead: 0, behind: 0 };
  const workspace = { ...userWorkspace, git_status: gitStatus, git_branch: "feature",
    compose_teardown_available: true };
  let release;
  let requests = 0;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const { page, state } = await start(t, workspace, async (page) => {
    await page.route("**/api/v2/actions/workspace.close", async (route) => {
      requests++;
      await held;
      await route.fulfill({ status: 500, json: { error: { code: "io_error", message: "Workspace close failed." } } });
    });
  });
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  await page.setViewportSize({ width: 1024, height: 720 });
  await page.getByRole("button", { name: "Workspace actions" }).press("Enter");
  await page.getByRole("button", { name: "Close workspace", exact: true }).press("Enter");
  const dialog = page.getByRole("dialog", { name: "Close workspace?" });
  const cancel = dialog.getByRole("button", { name: "Cancel" });
  const close = dialog.getByRole("button", { name: "Close workspace", exact: true });
  const remove = dialog.getByLabel("Remove Git worktree");
  const compose = dialog.getByLabel("Stop Compose services");
  for (const control of [cancel, close, remove.locator(".."), compose.locator("..")]) {
    assert((await control.boundingBox()).height >= 44);
  }
  await page.setViewportSize({ width: 320, height: 640 });
  assert(await close.evaluate((node) => {
    const face = getComputedStyle(node, "::after");
    const button = node.getBoundingClientRect();
    const text = document.createRange();
    text.selectNodeContents(node);
    const lines = [...text.getClientRects()].filter((line) => line.width > 0);
    return button.height >= 44 && lines.length > 0 && lines.every((line) =>
      line.top >= button.top + parseFloat(face.top) &&
      line.bottom <= button.bottom - parseFloat(face.bottom));
  }), "the phone-width Close action fits within its button face");
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-close-workspace-touch.png") });
  await remove.check();
  await compose.check();
  await compose.focus();
  state.workspace = { ...workspace, compose_teardown_available: false, git_status: { ...gitStatus, dirty: true } };
  await page.evaluate(() => refreshWorkspace(true));
  await dialog.getByText("Worktree has uncommitted changes", { exact: true }).waitFor();
  await page.waitForFunction((node) => node === document.activeElement, await cancel.elementHandle());
  assert.equal(await compose.isChecked(), false);
  assert.equal(await remove.isChecked(), true);
  assert.equal(await dialog.getByLabel("Confirm removal of a worktree with local changes").isChecked(), false);
  await close.press("Enter");
  await dialog.getByText("Confirm removal of the worktree with local changes before closing.").waitFor();
  assert.equal(requests, 0);
  const force = dialog.getByLabel("Confirm removal of a worktree with local changes");
  await force.check();
  for (const [control, tone] of [[remove, "--warning"], [force, "--danger"]]) {
    assert(await control.evaluate((node, property) => {
      const style = getComputedStyle(node);
      const theme = getComputedStyle(document.documentElement);
      return style.appearance === "none" && node.offsetWidth === 16 && node.offsetHeight === 16 &&
        style.getPropertyValue("--checkbox-ink").trim() === theme.getPropertyValue(property).trim() &&
        getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/check.svg");
    }, tone));
  }
  const request = page.waitForRequest((request) => request.url().endsWith("/workspace.close"));
  await close.press("Enter");
  const submit = (await request).postDataJSON().request;
  assert(submit.remove_worktree && submit.force_remove_worktree);
  assert(await force.isDisabled() && await remove.isDisabled());
  release();
  await dialog.getByText("Workspace close failed.", { exact: true }).waitFor();
  await page.waitForFunction((node) => node === document.activeElement, await close.elementHandle());
  assert.equal(await remove.isDisabled(), false);
});

test("close review follows changes to a background worktree", async (t) => {
  const other = { ...userWorkspace, id: "88888888-2222-4333-8444-555555555555", name: "Background",
    git_branch: "feature", git_status: { is_worktree: true, dirty: true, ahead: 0, behind: 0 } };
  const { page, state, calls } = await start(t, userWorkspace, (_, state) => {
    state.workspaces = [userWorkspace, other];
  });
  const opener = page.getByRole("button", { name: "Close Background", exact: true });
  const dialog = page.getByRole("dialog", { name: "Close workspace?" });
  await opener.press("Enter");
  await dialog.getByLabel("Remove Git worktree").check();
  const force = dialog.getByLabel("Confirm removal of a worktree with local changes");
  await force.check();
  state.workspaces[1] = { ...other, git_branch: "changed-branch" };
  await page.evaluate(() => refreshWorkspace(true));
  await dialog.getByText("changed-branch", { exact: true }).waitFor();
  assert.equal(await force.isChecked(), false);
  state.workspaces.pop();
  await page.evaluate(() => refreshWorkspace(true));
  await dialog.waitFor({ state: "hidden" });
  assert(!calls.some(({ request }) => request.action === "workspace.close"));
});

for (const initiallyAvailable of [false, true]) {
  test(`an unavailable Compose teardown leaves ordinary close available (${initiallyAvailable ? "after refresh" : "at open"})`, async (t) => {
    const workspace = { ...userWorkspace, compose_project_name: "external-demo", compose_teardown_available: initiallyAvailable };
    const { page, calls, state } = await start(t, workspace);
    await page.getByRole("button", { name: "Workspace actions" }).click();
    await page.getByRole("button", { name: "Close workspace" }).click();
    const close = page.getByRole("dialog", { name: "Close workspace?" });
    const teardown = close.getByLabel("Stop Compose services");
    if (initiallyAvailable) {
      await teardown.check();
      state.workspace = { ...workspace, compose_teardown_available: false };
      await page.evaluate(() => refreshWorkspace(true));
    }
    assert.equal(await teardown.isVisible(), false);
    assert.equal(await teardown.isChecked(), false);
    await close.getByText("Compose teardown unavailable", { exact: true }).waitFor();
    await close.getByRole("button", { name: "Close workspace" }).click();
    await page.getByRole("heading", { name: "No workspaces open", exact: true }).waitFor();
    assert.equal(calls.find(({ request }) => request.action === "workspace.close").request.compose_down, false);
  });
}

for (const outcome of ["trace", "empty", "error"]) {
  test(`an older Runner failure ${outcome} cannot update a reopened inspection`, async (t) => {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    let pending = false;
    const { page } = await start(t);
    await page.getByTestId("terminal-" + secondPane).click();
    await page.route("**/api/v2/actions/terminal.failure_trace", async (route) => {
      pending = true;
      await held;
      const headers = { "x-fixture-held": "true" };
      if (outcome === "error") {
        await route.fulfill({ headers, status: 500, json: { error: { code: "io_error", message: "Old failure inspection error." } } });
        return;
      }
      const trace = outcome === "trace" ? { output: "Retired failure trace", command: "old-command", exit_code: 9 } : null;
      await route.fulfill({ headers, json: { result: rpc("FailureTrace", trace), cursor: fixture.cursor } });
    }, { times: 1 });
    const inspect = async () => {
      await page.getByRole("button", { name: "Terminal actions" }).click();
      await page.getByRole("button", { name: "Inspect runner failure" }).click();
    };
    const dialog = page.locator("#failure-dialog");
    const choices = dialog.locator("#failure-agent option:not(:disabled)");
    await inspect();
    await poll(() => pending);
    const close = dialog.getByRole("button", { name: "Close", exact: true });
    assert.equal(await close.innerText(), "");
    assert.equal(await close.getAttribute("title"), "Close");
    const cdp = await page.context().newCDPSession(page);
    await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
    await page.setViewportSize({ width: 320, height: 640 });
    const target = await close.boundingBox();
    assert(target.width >= 44 && target.height >= 44 && target.width < 56);
    await close.press("Enter");
    await inspect();
    await dialog.getByText("Expected marker was absent", { exact: false }).waitFor();
    const late = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
    release();
    await afterBrowserReply(page, await late);
    assert.match(await dialog.locator("#failure-output").textContent(), /Expected marker was absent/);
    assert.deepEqual(await dialog.locator("#failure-metadata > :nth-child(-n+2)").allTextContents(), ["Exit status", "4"]);
    assert.deepEqual(await choices.evaluateAll((nodes) => nodes.map((node) => node.value)), [fixture.pane]);
  });
}

test("a delayed rail failure inspection leaves a newer Agent Board in control", async (t) => {
  const [agent, runner] = userWorkspace.panes;
  const { page, calls } = await start(t, { ...userWorkspace, panes: [
    agent, { ...runner, last_exit_code: 4, has_failure_trace: true },
  ] });
  const rail = page.getByRole("navigation", { name: "Workspaces" });
  const inspect = rail.getByRole("button", { name: "Failed · Inspect runner failure in Fixture project" });
  await inspect.waitFor();
  await page.waitForFunction(() => !stateFlight);
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let pending = false;
  await page.route("**/api/v2/actions/workspace.state", async (route) => {
    pending = true;
    await held;
    await route.fulfill({ response: await route.fetch(), headers: { "x-fixture-held": "true" } });
  }, { times: 1 });
  await inspect.press("Enter");
  await poll(() => pending);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.waitFor();
  const reply = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
  release();
  await afterBrowserReply(page, await reply);
  const review = page.getByRole("dialog", { name: "Runner failure", exact: true });
  assert(!await review.isVisible());
  assert(!calls.some(({ request }) => request.action === "terminal.failure_trace"));

  await page.locator("#workspace-views").getByRole("button", { name: "Terminals", exact: true }).click();
  await inspect.press("Enter");
  await review.getByText("Expected marker was absent", { exact: false }).waitFor();
  const failure = calls.find(({ request }) => request.action === "terminal.failure_trace");
  assert.equal(failure.request.pane_id, secondPane);
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => document.activeElement?.dataset.rowAction === "failure");
});

test("Agent Board follows a rail failure inspection into another workspace's terminal", async (t) => {
  const nextId = "77777777-7777-4777-8777-777777777777";
  const runner = { ...userWorkspace.panes[1], workspace_id: nextId, last_exit_code: 4, has_failure_trace: true };
  const next = { ...userWorkspace, id: nextId, name: "Review checkout", panes: [runner] };
  const { page, calls } = await start(t, userWorkspace, (_, state) => { state.workspaces = [userWorkspace, next]; });
  await page.setViewportSize({ width: 1200, height: 800 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  await page.getByRole("button", { name: "Failed · Inspect runner failure in Review checkout" }).press("Enter");
  const review = page.getByRole("dialog", { name: "Runner failure", exact: true });
  await review.getByText("Expected marker was absent", { exact: false }).waitFor({ timeout: 1500 });
  assert(await page.getByRole("region", { name: "Agent Board", exact: true }).isHidden());
  assert.equal(await page.locator("#workspace-name").textContent(), next.name);
  assert(calls.some(({ request }) => request.action === "terminal.failure_trace" && request.pane_id === runner.id));
});

test("runner traces are forwarded to the chosen agent and diagnostics show authenticated origin", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (page) => page.emulateMedia({ colorScheme: "dark" }));
  await page.setViewportSize({ width: 1100, height: 640 });
  await page.getByRole("button", { name: "Runner" }).click();
  await page.getByRole("button", { name: "Terminal actions" }).click();
  await page.getByRole("button", { name: "Inspect runner failure" }).press("Enter");
  const failure = page.getByRole("dialog", { name: "Runner failure" });
  await failure.getByText("Expected marker was absent", { exact: false }).waitFor();
  const dismiss = failure.locator("form").getByRole("button", { name: "Close", exact: true });
  assert.equal(await dismiss.count(), 1);
  const forward = failure.getByRole("button", { name: "Forward failure" });
  const closeBounds = await dismiss.boundingBox();
  assert.equal(closeBounds.width, 29);
  assert.equal(closeBounds.height, 29);
  assert.equal((await forward.boundingBox()).height, 29);
  const screenshot = screenshotPath("browser-runner-failure-controls.png");
  if (screenshot) await failure.screenshot({ path: screenshot });
  assert.equal(await failure.getByRole("heading", { name: "Runner failure", exact: true }).getAttribute("data-icon"), "warning");
  assert.equal(await dismiss.getAttribute("data-icon"), "close");
  assert.equal(await failure.getByRole("button", { name: "Forward failure" }).getAttribute("data-icon"), "forward");
  assert(await dismiss.evaluate((node) => node === document.activeElement));
  assert(await failure.evaluate((node) => {
    const metadata = node.querySelector("#failure-metadata");
    const value = metadata.querySelector("dd");
    const body = node.querySelector(".tool-output-content");
    const output = node.querySelector("#failure-output");
    return getComputedStyle(value).fontFamily === getComputedStyle(node).fontFamily &&
      [...metadata.children].every((row) => getComputedStyle(row).borderBottomWidth === "0px") &&
      getComputedStyle(output).lineHeight === "22px" &&
      getComputedStyle(output).textAlign === "left" &&
      output.getBoundingClientRect().right === body.getBoundingClientRect().right;
  }));
  await page.setViewportSize({ width: 320, height: 400 });
  assert.equal((await dismiss.boundingBox()).height, 44);
  assert.equal((await forward.boundingBox()).height, 44);
  assert(await failure.evaluate((node) => {
    const body = node.querySelector(".tool-output-content");
    const action = node.querySelector("#forward-failure");
    return node.scrollWidth <= node.clientWidth && getComputedStyle(body).overflowY === "auto" &&
      action.getBoundingClientRect().bottom <= node.getBoundingClientRect().bottom;
  }));
  await page.setViewportSize({ width: 320, height: 190 });
  assert(await failure.evaluate((node) =>
    getComputedStyle(node).overflowY === "auto" &&
    node.querySelector("#failure-output").getBoundingClientRect().height > 22));
  await dismiss.scrollIntoViewIfNeeded();
  const shortClose = await dismiss.boundingBox();
  assert(shortClose.y >= 0 && shortClose.y + shortClose.height <= 190);
  await page.setViewportSize({ width: 320, height: 400 });
  await failure.getByRole("button", { name: "Forward failure" }).click();
  await page.waitForFunction((pane) => document.getElementById("pane-id").textContent === pane, fixture.pane);
  const data = calls.find(({ request }) => request.action === "terminal.forward_failure").request;
  assert.equal(data.runner_pane_id, secondPane);
  assert.equal(data.agent_pane_id, fixture.pane);
  await page.getByRole("button", { name: "Workspace actions" }).click();
  await page.getByRole("button", { name: "Diagnostics" }).click();
  const diagnostics = page.getByRole("region", { name: "Diagnostics and activity" });
  await diagnostics.getByText("Session origin · Human (authenticated)").waitFor();
  await diagnostics.getByText("Workbench revision · 12").waitFor();
});

test("Runner failure opens at the top in a short browser window", async (t) => {
  const { page } = await start(t);
  await page.setViewportSize({ width: 320, height: 190 });
  await page.getByRole("button", { name: "Runner", exact: true }).click();
  await page.getByRole("button", { name: "Terminal actions" }).click();
  await page.getByRole("button", { name: "Inspect runner failure" }).click();
  const dialog = page.getByRole("dialog", { name: "Runner failure" });
  await dialog.getByText("Expected marker was absent").waitFor();
  const heading = dialog.getByRole("heading", { name: "Runner failure", exact: true });
  assert(await heading.evaluate((node) => node === document.activeElement && node.closest("dialog").scrollTop === 0));
  await page.keyboard.press("ArrowDown");
  assert.equal(await dialog.evaluate((node) => node.scrollTop), 22);
  await page.keyboard.press("End");
  assert(await dialog.evaluate((node) => node.scrollHeight - node.clientHeight - node.scrollTop < 1));
  assert(await heading.evaluate((node) => node === document.activeElement));
  await page.keyboard.press("Home");
  assert.equal(await dialog.evaluate((node) => node.scrollTop), 0);
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
});

test("Runner failure keeps the trace open and requires a new choice after an Agent exits", async (t) => {
  const { page, calls, state } = await start(t);
  await page.getByRole("button", { name: "Runner" }).click();
  await page.getByRole("button", { name: "Terminal actions" }).click();
  await page.getByRole("button", { name: "Inspect runner failure" }).click();
  const dialog = page.getByRole("dialog", { name: "Runner failure" });
  const forward = dialog.getByRole("button", { name: "Forward failure" });
  const agents = dialog.getByLabel("Send to agent");
  await dialog.getByText("Expected marker was absent", { exact: false }).waitFor();
  assert.equal(await agents.inputValue(), fixture.pane);
  assert(await forward.isEnabled());
  const [agent, runner] = state.workspace.panes;
  state.workspace = { ...state.workspace, panes: [{ ...agent, status: { Exited: { exit_code: 0 } } }, runner] };
  await page.evaluate(() => refreshWorkspace(true));
  assert(await forward.isDisabled());
  await dialog.locator("form").getByText("Start an Agent to forward this failure.").waitFor();
  assert(!calls.some(({ request }) => request.action === "terminal.forward_failure"));

  state.workspace = { ...state.workspace, panes: [...state.workspace.panes, { ...agent, id: spawnedPane }] };
  await page.evaluate(() => refreshWorkspace(true));
  assert(await forward.isDisabled());
  assert.equal(await agents.inputValue(), "");
  await dialog.getByText(/Agent 1 · unavailable/).waitFor({ state: "attached" });
  await agents.selectOption(spawnedPane);
  assert(await forward.isEnabled());
  assert(!calls.some(({ request }) => request.action === "terminal.forward_failure"));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.setViewportSize({ width: 1100, height: 640 });
    await agents.press("Tab");
    await forward.focus();
    await page.screenshot({ path: join(capture, "browser-runner-recipient.png") });
  }
  await forward.click();
  await dialog.waitFor({ state: "hidden" });
  assert.deepEqual(calls.filter(({ request }) => request.action === "terminal.forward_failure")
    .map(({ request }) => [request.runner_pane_id, request.agent_pane_id]), [[secondPane, spawnedPane]]);
});

test("Runner failure keeps its trace and actions visible when the chosen Agent exits on a short screen", async (t) => {
  const { page, calls, state } = await start(t, userWorkspace, undefined, { hasTouch: true });
  await page.setViewportSize({ width: 320, height: 262 });
  await page.getByRole("button", { name: "Runner" }).click();
  await page.getByRole("button", { name: "Terminal actions" }).click();
  await page.getByRole("button", { name: "Inspect runner failure" }).click();
  const dialog = page.getByRole("dialog", { name: "Runner failure" });
  const forward = dialog.getByRole("button", { name: "Forward failure" });
  await dialog.getByText("Expected marker was absent", { exact: false }).waitFor();
  assert(await forward.isEnabled());
  const [agent, runner] = state.workspace.panes;
  await page.route("**/api/v2/actions/workspace.state", async (route) => {
    if (await dialog.evaluate((node) => node.dataset.busy === "true")) {
      state.workspace = { ...state.workspace, panes: [{ ...agent, status: { Exited: { exit_code: 0 } } }, runner] };
    }
    await route.fallback();
  });
  await forward.tap();
  await dialog.locator("form").getByText("Select an available Agent terminal.").waitFor();
  await dialog.getByText("Start an Agent to forward this failure.").waitFor();
  assert(await forward.isDisabled());
  assert(!calls.some(({ request }) => request.action === "terminal.forward_failure"));
  const visibleTrace = await dialog.locator(".tool-output-content").evaluate((body) => {
    const output = body.querySelector("#failure-output");
    const lineHeight = parseFloat(getComputedStyle(output).lineHeight);
    body.scrollTop += output.getBoundingClientRect().top - body.getBoundingClientRect().top;
    const trace = output.getBoundingClientRect();
    const scrollport = body.getBoundingClientRect();
    return Math.min(trace.bottom, scrollport.bottom) - Math.max(trace.top, scrollport.top) >= lineHeight;
  });
  assert(visibleTrace, "at least one full line of the failure trace should remain visible");
  assert.equal(await dialog.getByLabel("Send to agent").isVisible(), false);
  state.workspace = { ...state.workspace, panes: [agent, runner] };
  await page.evaluate(() => refreshWorkspace(true));
  const recipient = dialog.getByLabel("Send to agent");
  await recipient.waitFor();
  assert(await recipient.isEnabled());
  await dialog.getByRole("button", { name: "Close", exact: true }).tap();
  await dialog.waitFor({ state: "hidden" });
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

test("a background workspace poll updates terminal tabs from a single workspace snapshot", async (t) => {
  const { page, calls, state } = await start(t);
  await page.getByTestId("terminal-output").getByText("Initial text").waitFor();
  const workspaceReads = () => calls.map(({ request }) => request.action)
    .filter((action) => action === "workspace.list" || action === "workspace.state");
  const before = workspaceReads().length;
  state.workspace = { ...userWorkspace, panes: [...userWorkspace.panes, {
    ...userWorkspace.panes[0], id: spawnedPane, role: "service",
  }] };
  await page.getByTestId("terminal-" + spawnedPane).waitFor();
  assert.deepEqual(workspaceReads().slice(before), ["workspace.list"]);

  await page.getByTestId("refresh-workspace").dispatchEvent("click");
  await poll(() => workspaceReads().slice(before + 1).includes("workspace.state"));
});

test("the first workspace poll on a new daemon reads state after a terminal update", async (t) => {
  const { page, calls, state } = await start(t, userWorkspace, (page) => page.addInitScript(() => {
    const setInterval = window.setInterval.bind(window);
    window.setInterval = (callback, delay, ...args) => {
      if (delay === 1250) {
        window.pollWorkspace = callback;
        return 0;
      }
      return setInterval(callback, delay, ...args);
    };
  }));
  await page.getByTestId("terminal-output").getByText("Initial text").waitFor();
  const epoch = "77777777-7777-4777-8777-777777777777";
  state.daemonCursor = { ...fixture.cursor, epoch };
  await page.waitForFunction((epoch) => daemonEpoch === epoch, epoch);
  state.workspace = { ...userWorkspace, panes: [...userWorkspace.panes, {
    ...userWorkspace.panes[0], id: spawnedPane, role: "service",
  }] };
  const before = calls.length;
  await page.evaluate(() => window.pollWorkspace());
  await page.getByTestId("terminal-" + spawnedPane).waitFor();
  assert.deepEqual(calls.slice(before).map(({ request }) => request.action)
    .filter((action) => action === "workspace.list" || action === "workspace.state"),
  ["workspace.list", "workspace.state"]);
});

test("an older workspace poll cannot undo a successful write recovery or its subsequent terminal choice", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const { page, calls, state } = await start(t);
  await page.getByTestId("terminal-output").getByText("Initial text").waitFor();
  let pending = false;
  await page.route("**/api/v2/actions/workspace.state", async (route) => {
    const response = await route.fetch();
    pending = true;
    await held;
    await route.fulfill({ response, headers: { ...response.headers(), "x-fixture-held": "true" } });
  }, { times: 1 });
  const older = page.evaluate(() => refreshWorkspace(true));
  await poll(() => pending);
  state.workspace = { ...userWorkspace, panes: [...userWorkspace.panes, {
    ...userWorkspace.panes[0], id: spawnedPane, role: "service",
  }] };
  state.failResponse = true;
  await page.getByRole("textbox", { name: "Interactive terminal" }).press("a");
  const choices = page.getByTestId("terminal-" + spawnedPane);
  await choices.click();
  await poll(() => calls.filter(({ request }) => request.action === "terminal.input").length === 2);
  const delayed = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
  release();
  await afterBrowserReply(page, await delayed);
  await older;
  assert.equal(await choices.count(), 1);
  assert.equal(await choices.getAttribute("aria-current"), "true");
});

test("an older workspace list cannot undo the recovery sidebar while the newer state read is pending", async (t) => {
  let releaseList;
  let releaseState;
  const holdList = new Promise((resolve) => { releaseList = resolve; });
  const holdState = new Promise((resolve) => { releaseState = resolve; });
  t.after(releaseList);
  t.after(releaseState);
  const { page, calls, state } = await start(t);
  await page.getByTestId("terminal-output").getByText("Initial text").waitFor();
  let oldListPending = false;
  let recoveryStatePending = false;
  state.beforeWorkspaceList = async (response) => {
    state.beforeWorkspaceList = null;
    oldListPending = true;
    await holdList;
    response.setHeader("x-fixture-held", "list");
  };
  const older = page.evaluate(() => refreshWorkspace(true));
  await poll(() => oldListPending);
  const other = { ...userWorkspace, id: "77777777-7777-4777-8777-777777777777", name: "Discovered during recovery", panes: [] };
  state.workspaces = [userWorkspace, other];
  state.beforeWorkspaceState = async (response) => {
    state.beforeWorkspaceState = null;
    recoveryStatePending = true;
    await holdState;
    response.setHeader("x-fixture-held", "state");
  };
  state.failResponse = true;
  await page.getByRole("textbox", { name: "Interactive terminal" }).press("a");
  const discovered = page.getByTestId("workspace-" + other.id);
  await discovered.waitFor();
  await poll(() => recoveryStatePending);
  const delayed = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "list");
  releaseList();
  await afterBrowserReply(page, await delayed);
  await older;
  const visibleDuringRecovery = await discovered.count();
  const stateReply = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "state");
  releaseState();
  await afterBrowserReply(page, await stateReply);
  assert.equal(visibleDuringRecovery, 1);
  await poll(() => calls.filter(({ request }) => request.action === "terminal.input").length === 2);
  assert.equal(await discovered.count(), 1);
});

test("write recovery does not replay when its workspace state read fails", async (t) => {
  const { page, calls } = await start(t);
  await page.getByTestId("terminal-output").getByText("Initial text").waitFor();
  let recovering = false;
  let rejected = false;
  let writes = 0;
  await page.route("**/api/v2/actions/terminal.input", (route) => {
    writes++;
    recovering = true;
    return route.fulfill({ status: 502, json: { error: { code: "io_error", message: "Write confirmation lost." } } });
  });
  await page.route("**/api/v2/actions/workspace.state", (route) => {
    if (!recovering || rejected) return route.continue();
    rejected = true;
    return route.fulfill({ status: 500, json: { error: { code: "io_error", message: "Workspace read failed." } } });
  });
  try {
    await page.getByRole("textbox", { name: "Interactive terminal" }).press("a");
    await page.getByTestId("workbench-status").getByText("Write confirmation lost.").waitFor();
    assert(rejected);
    assert.equal(writes, 1);
    assert.equal(calls.filter(({ request }) => request.action === "terminal.input").length, 0);
  } finally { await page.unrouteAll({ behavior: "wait" }); }
});

test("light-only composed widgets keep their status and Details icon readable in forced colors", async (t) => {
  const { page } = await start(t, userWorkspace, async (page, state) => {
    state.settings.document.widgets = ["explicit", "implicit"].map((id) => ({
      id, name: id + " checks", pinned: true,
      definition: {
        sources: [], rules: [], actions: [],
        display: {
          appearance: { status: "light" },
          elements: [
            { kind: "label", text: id + " checks" },
            ...(id === "explicit" ? [{ kind: "status" }] : []),
          ],
        },
      },
    }));
    await page.route("**/api/v2/actions/widget.results", (route) => route.fulfill({ json: {
      cursor: fixture.cursor,
      result: rpc("WidgetResults", ["explicit", "implicit"].map((id) => ({
        id, result: { label: "Needs review", level: "error", details: [] },
      }))),
    } }));
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  const strip = page.getByRole("region", { name: "Pinned widgets" });
  const cards = strip.locator("article");
  await cards.last().waitFor();
  for (const colorScheme of ["dark", "light"]) {
    await page.emulateMedia({ colorScheme, forcedColors: "active" });
    await page.waitForFunction(() => [...document.querySelectorAll("#pinned-widgets > article")].every((card) =>
      card.querySelector(".widget-result:not([hidden])")?.clientWidth > 100));
    assert.equal(await strip.evaluate((node) => node.offsetHeight), 34);
    for (const card of await cards.all()) {
      const detail = card.locator(".widget-strip-detail-icon");
      assert(await detail.evaluate((node) => {
        const icon = getComputedStyle(node, "::before");
        return icon.forcedColorAdjust === "none" && icon.backgroundColor === getComputedStyle(node).color;
      }));
      const status = card.locator(".widget-result").getByText("Error · Needs review", { exact: true });
      assert(await status.evaluate((node) => node.clientWidth >= node.scrollWidth && node.clientWidth > 0));
    }
    const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
    if (capture) await strip.screenshot({ path: join(capture, "browser-widget-forced-colors-" + colorScheme + ".png") });
  }
  await page.emulateMedia({ forcedColors: "none" });
  await page.waitForFunction(() => [...document.querySelectorAll("#pinned-widgets > article")].every((card) =>
    card.querySelector(".widget-result:not([hidden])")?.clientWidth === 24));
});

test("custom widget strip and preview honor appearance and keep configured actions", async (t) => {
  const definition = (display, label = "Run tests") => ({
    sources: [], rules: [], actions: [{ id: "run", label, kind: "diff" }], display,
  });
  const button = { kind: "button", action: "run" };
  const counter = { kind: "counter", source: "build", field: "passed", label: "Passed" };
  const progress = { kind: "progress", source: "build", field: "verified", label: "Verified", max: 10 };
  const pending = { ...progress, field: "pending", label: "Pending" };
  const status = { kind: "status" };
  const checks = definition({
    icon: "✓", appearance: { accent: "#B6A3F7", surface: "automatic", density: "compact", width: 364, status: "light_and_text" },
    elements: [{ kind: "label", text: "Checks" }, status, counter, button],
  });
  const values = { build: { passed: "3", verified: "7.5", pending: "0x10" } };
  const results = [
    { id: "checks", result: { label: "Tests passing", level: "ok", details: [], element_values: values } },
    { id: "service", result: { label: "Ready", level: "info", details: [] } },
    { id: "release", result: { label: "In progress", level: "warn", details: [], element_values: values } },
    { id: "validate", result: { label: "Needs review", level: "error", details: [["Check", "Config paths"]] } },
    { id: "logs", result: { label: "Open logs", level: "info", details: [] } },
  ];
  const widgets = [
    { id: "checks", name: "Checks", definition: checks },
    { id: "service", name: "Health API", definition: definition({ style: "led", primary_action: "run", appearance: { accent: "#67D0AC", width: 164, status: "light" } }, "Health API") },
    { id: "release", name: "Release checklist", definition: definition({ appearance: { accent: "#F4C27C", surface: "flat", density: "spacious", status: "text" }, elements: [status, progress, pending] }) },
    { id: "validate", name: "Validate config", definition: definition({ icon: "↻", style: "button", primary_action: "run", appearance: { accent: "#70C9E3", status: "text" } }, "Validate config") },
    { id: "logs", name: "Open logs", definition: definition({ style: "button", primary_action: "run", appearance: { width: 174, status: "light_and_text" } }, "Open logs") },
  ].map((widget) => ({ ...widget, pinned: true }));
  const latePreview = Promise.withResolvers();
  const currentPreview = Promise.withResolvers();
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    state.settings.document.widgets = widgets;
    await page.emulateMedia({ colorScheme: "dark" });
    await page.route("**/api/v2/actions/widget.results", (route) => route.fulfill({ json: {
      cursor: fixture.cursor, result: rpc("WidgetResults", results),
    } }));
    await page.route("**/api/v2/actions/widget.preview", async (route) => {
      const name = route.request().postDataJSON().request.name;
      if (name === "Check stale preview") await latePreview.promise;
      if (name === "Health API") await currentPreview.promise;
      const id = { "Release checklist": "release", "Health API": "service" }[name] ?? "checks";
      const { result } = results.find((report) => report.id === id);
      return route.fulfill({ json: {
        cursor: fixture.cursor,
        result: rpc("WidgetResult", id === "service" ? { ...result, level: "ok" } : result),
      } });
    });
  });
  await page.setViewportSize({ width: 1920, height: 800 });
  const strip = page.getByRole("region", { name: "Pinned widgets" });
  const checksCard = strip.locator("article").filter({ hasText: "Tests passing" });
  await checksCard.waitFor();
  const footer = page.locator("#workbench-footer");
  assert(await footer.evaluate((node) =>
    node.previousElementSibling.matches(".layout") && node.offsetWidth === document.body.clientWidth));
  assert.equal(await strip.evaluate((node) => node.offsetHeight), 34);
  assert.equal(await checksCard.evaluate((node) => node.offsetHeight), 24);
  assert.equal(await checksCard.getByRole("button", { name: "Run tests" }).evaluate((node) => node.offsetHeight), 24);
  await checksCard.getByText("Passed: 3").waitFor();
  assert.equal(await checksCard.locator(".widget-strip-counter").evaluate((node) =>
    getComputedStyle(node).backgroundColor), "rgba(0, 0, 0, 0)");
  assert(await checksCard.evaluate((node) => node.offsetWidth >= 364));
  assert(await checksCard.getByRole("button", { name: "Run tests" }).evaluate((node) => node.offsetWidth >= 46));
  assert.deepEqual(await checksCard.evaluate((node) => {
    const style = getComputedStyle(node);
    return [style.backgroundColor, style.outlineStyle];
  }), ["rgba(0, 0, 0, 0)", "none"]);
  assert.equal(await checksCard.getByRole("button", { name: "Run tests" }).evaluate((node) =>
    getComputedStyle(node, "::before").borderTopWidth), "0px");
  assert.equal(await checksCard.evaluate((node) => node.style.getPropertyValue("--widget-accent")), "#B6A3F7");
  const checksDetails = checksCard.getByRole("button", { name: "Details for Checks" });
  assert(await checksDetails.evaluate((node) => getComputedStyle(node, "::before").maskImage.includes("output.svg")));
  assert.deepEqual(await checksCard.locator(":scope > *").evaluateAll((nodes) =>
    nodes.filter((node) => !node.hidden && !node.classList.contains("sr-only")).map((node) => node.textContent.trim())),
  ["✓ Checks", "OK · Tests passing", "Passed: 3", "Run tests", "Details"]);
  const led = strip.locator("article").filter({ hasText: "Status · Ready" });
  assert.equal(await led.getByText("Status · Ready").getAttribute("class"), "sr-only");
  assert.equal(await led.locator(".widget-indicator").getAttribute("aria-hidden"), "true");
  assert.equal(await led.locator(".widget-indicator").evaluate((dot) => dot.getBoundingClientRect().width), 6);
  assert.equal(await led.locator(":scope > .widget-strip-label").count(), 0);
  assert.deepEqual(await led.evaluate((node) => {
    const style = getComputedStyle(node);
    return [style.backgroundColor, style.outlineStyle];
  }), ["rgba(0, 0, 0, 0)", "none"]);
  const health = led.getByRole("button", { name: "Health API", exact: true });
  assert(await health.getByText("Status · Ready").count());
  assert.equal(await health.getAttribute("aria-describedby"), await health.locator(".widget-status-line").getAttribute("id"));
  const logs = strip.locator("article").filter({ has: page.getByRole("button", { name: "Open logs", exact: true }) });
  assert.equal(await logs.count(), 1);
  assert(await logs.getByRole("button").evaluate((node) => node.parentElement.dataset.layout === "standalone" &&
    node.offsetWidth === node.parentElement.clientWidth && node.offsetHeight === 24 &&
    getComputedStyle(node).borderTopWidth === "0px"));
  assert.equal(await logs.evaluate((node) => getComputedStyle(node).outlineStyle), "none");
  assert.equal(await logs.getByRole("button").textContent(), "Open logs");
  assert.equal(await logs.getByText("Status · Open logs").count(), 0);
  assert.equal(await strip.getByText("Error · Needs review").count(), 1);
  await page.emulateMedia({ forcedColors: "active" });
  assert.equal(await led.getByText("Status · Ready").evaluate((node) => getComputedStyle(node).clipPath), "none");
  await page.emulateMedia({ forcedColors: "none" });
  const release = strip.locator("article").filter({ hasText: "Release checklist" });
  assert.equal(await release.evaluate((node) => getComputedStyle(node).backgroundColor), "rgba(0, 0, 0, 0)");
  assert.equal(await release.evaluate((node) => getComputedStyle(node).borderTopWidth), "0px");
  await release.getByText("Verified: 7.5/10").waitFor();
  assert.equal(await release.getByRole("progressbar", { name: "Verified" }).evaluate((node) => node.value / node.max), .75);
  const pendingMetric = release.locator(".widget-strip-progress").filter({ hasText: "Pending:" });
  assert(await pendingMetric.getByText("—", { exact: true }).isVisible());
  assert.equal(await pendingMetric.getByText("—", { exact: true }).getAttribute("aria-hidden"), "true");
  assert.equal(await pendingMetric.getByText("Unavailable", { exact: true }).getAttribute("class"), "sr-only");
  const pendingTrack = pendingMetric.locator("progress");
  assert.equal(await pendingTrack.getAttribute("aria-hidden"), "true");
  assert.equal(await pendingTrack.evaluate((track) => track.offsetHeight), 2);
  assert.equal(await checksCard.locator(".widget-status-line:visible").evaluate((node) => getComputedStyle(node).color), "rgb(165, 179, 188)");
  assert.equal(await release.locator(".widget-status-line:visible").evaluate((node) => getComputedStyle(node).color), "rgb(234, 189, 118)");
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await strip.screenshot({ path: join(capture, "browser-footer-widgets.png") });
  const widgetSettings = page.getByRole("dialog", { name: "Workspace settings" });
  await release.getByRole("button", { name: "Details for Release checklist" }).click();
  const checklistReport = widgetSettings.getByRole("article").filter({
    has: page.getByRole("heading", { name: "Release checklist", exact: true }),
  });
  const readings = checklistReport.locator("dl");
  await readings.getByText("7.5/10", { exact: true }).waitFor({ timeout: 5000 });
  assert.equal(await readings.locator("dd").filter({ hasText: "Unavailable" }).count(), 1);
  if (capture) await checklistReport.screenshot({ path: join(capture, "browser-footer-widget-readings.png") });
  await page.keyboard.press("Escape");
  await widgetSettings.waitFor({ state: "hidden" });
  await checksDetails.click();
  const checksReport = widgetSettings.getByRole("article").filter({
    has: page.getByRole("heading", { name: "Checks", exact: true }),
  });
  await checksReport.locator("dl").getByText("3", { exact: true }).waitFor();
  await page.keyboard.press("Escape");
  await widgetSettings.waitFor({ state: "hidden" });
  const primary = strip.getByRole("button", { name: "Validate config", exact: true });
  assert.equal(await primary.evaluate((node) => node.parentElement.dataset.layout), "standalone");
  const statusId = await primary.getAttribute("aria-describedby");
  assert(statusId);
  assert.equal(await primary.locator("[id=" + JSON.stringify(statusId) + "]").textContent(), "Error · Needs review");
  assert.equal(await primary.locator(".widget-strip-icon").getAttribute("aria-hidden"), "true");
  const details = primary.locator("..").getByRole("button", { name: "Details for Validate config" });
  await details.click();
  const detailSettings = page.getByRole("dialog", { name: "Workspace settings" });
  const report = detailSettings.getByRole("article").filter({
    has: page.getByRole("heading", { name: "Validate config", exact: true }),
  });
  await report.getByText("Config paths").waitFor({ timeout: 5000 });
  if (capture) await report.screenshot({ path: join(capture, "browser-footer-widget-details.png") });
  assert(!calls.some(({ request }) => request.action === "widget.activate"));
  await page.keyboard.press("Escape");
  await detailSettings.waitFor({ state: "hidden" });
  assert(await details.evaluate((node) => node === document.activeElement));
  await primary.focus();
  await page.keyboard.press("Enter");
  await page.getByTestId("workbench-status").getByText("OK · Action performed", { exact: true }).waitFor();
  assert(await primary.evaluate((node) => node === document.activeElement));
  assert(!await page.getByRole("dialog", { name: "Widget output" }).isVisible());
  assert(calls.some(({ request }) => request.action === "widget.activate" && request.widget === "validate" && request.action_id === null));
  await checksCard.getByRole("button", { name: "Run tests" }).click();
  await poll(() => calls.some(({ request }) => request.action === "widget.activate" && request.widget === "checks"));
  assert(calls.some(({ request }) => request.action === "widget.activate" && request.widget === "checks" && request.action_id === "run"));
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  await strip.waitFor({ state: "hidden" });
  await page.locator("#workspace-views").getByRole("button", { name: "Terminals", exact: true }).click();
  await strip.waitFor();
  await page.locator("#theme").click();
  await page.waitForFunction(() => document.documentElement.dataset.theme === "light");
  await page.setViewportSize({ width: 350, height: 800 });
  const narrowChecks = checksCard.getByRole("button", { name: "Details for Checks", exact: true });
  await narrowChecks.waitFor();
  assert(await strip.evaluate((node) => node.scrollWidth <= node.clientWidth));
  assert(await narrowChecks.evaluate((node) => node.matches(".widget-strip-compact") && node.offsetHeight >= 44));
  assert(!(await primary.isVisible()));
  await page.setViewportSize({ width: 1600, height: 800 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("group", { name: "Choose widget" }).getByRole("button", { name: "Checks", exact: true }).click();
  await settings.getByRole("article").filter({ has: page.getByRole("heading", { name: "Checks", exact: true }) })
    .getByRole("button", { name: "Edit widget" }).click();
  const editor = page.getByRole("dialog", { name: "Edit widget" });
  await editor.getByRole("button", { name: "Preview widget" }).click();
  const preview = editor.locator("#widget-preview-result article");
  await preview.getByText("Passed: 3").waitFor();
  assert.equal(await preview.getAttribute("data-surface"), "automatic");
  assert.equal(await preview.evaluate((node) => getComputedStyle(node).backgroundColor), "rgba(0, 0, 0, 0)");
  assert.equal(await preview.getByRole("button", { name: "Run tests" }).isDisabled(), true);
  await editor.getByRole("button", { name: "Back to Settings" }).click();
  await settings.getByRole("group", { name: "Choose widget" })
    .getByRole("button", { name: "Release checklist", exact: true }).click();
  await settings.getByRole("article").filter({ has: page.getByRole("heading", { name: "Release checklist", exact: true }) })
    .getByRole("button", { name: "Edit widget" }).click();
  await editor.getByRole("button", { name: "Preview widget" }).click();
  await preview.getByText("Warning · In progress").waitFor();
  await preview.getByText("Verified: 7.5/10").waitFor();
  const pendingPreview = preview.locator(".widget-strip-progress").filter({ hasText: "Pending:" });
  assert(await pendingPreview.getByText("—", { exact: true }).isVisible());
  assert.equal(await pendingPreview.locator("progress").getAttribute("aria-hidden"), "true");
  if (capture) await preview.screenshot({ path: join(capture, "browser-widget-live-preview.png") });
  await editor.getByRole("button", { name: "Back to Settings" }).click();
  await settings.getByRole("group", { name: "Choose widget" })
    .getByRole("button", { name: "Health API", exact: true }).click();
  await settings.getByRole("article").filter({ has: page.getByRole("heading", { name: "Health API", exact: true }) })
    .getByRole("button", { name: "Edit widget" }).click();
  const previewButton = editor.getByRole("button", { name: "Preview widget" });
  const previewStatus = editor.locator("#widget-editor-status");
  try {
    await previewButton.press("Enter");
    await previewStatus.getByText("Previewing widget…", { exact: true }).waitFor({ timeout: 3000 });
    assert(await previewStatus.evaluate((node) => node === document.activeElement));
  } finally {
    currentPreview.resolve();
  }
  await preview.getByRole("button", { name: "Health API" }).waitFor();
  await previewStatus.getByText("Preview ready.", { exact: true }).waitFor();
  assert(await previewButton.evaluate((node) => node === document.activeElement));
  assert(await preview.getByRole("button", { name: "Health API" }).isDisabled());
  assert(await preview.locator(".widget-indicator").isVisible());
  if (capture) await preview.screenshot({ path: join(capture, "browser-standalone-widget-preview.png") });
  const name = editor.getByRole("textbox", { name: "Widget name" });
  await name.fill("Check stale preview");
  assert.equal(await preview.count(), 0);
  assert.equal(await previewStatus.textContent(), "");
  try {
    const request = page.waitForRequest((request) => request.url().endsWith("/api/v2/actions/widget.preview"));
    await previewButton.press("Enter");
    await request;
    await previewStatus.getByText("Previewing widget…", { exact: true }).waitFor({ timeout: 3000 });
    await name.fill("Current draft");
  } finally {
    latePreview.resolve();
  }
  await page.waitForFunction(() => !document.getElementById("preview-widget-editor").disabled);
  assert.equal(await preview.count(), 0);
  assert.equal(await previewStatus.textContent(), "");
  assert(await name.evaluate((node) => node === document.activeElement));
});

test("pinned widget chips give their action labels room before status text", async (t) => {
  const widget = {
    id: "worktree", name: "Worktree", pinned: true,
    definition: {
      actions: [{ id: "diff", label: "View diff", kind: "diff" }],
      display: { primary_action: "diff", appearance: { width: 130 } },
    },
  };
  let result = { label: widget.name, level: "info", details: [] };
  const { page } = await start(t, userWorkspace, async (page, state) => {
    state.settings.document.widgets = [widget];
    await page.route("**/api/v2/actions/widget.results", (route) => route.fulfill({ json: {
      cursor: fixture.cursor, result: rpc("WidgetResults", [{ id: widget.id, result }]),
    } }));
  });
  await page.setViewportSize({ width: 1440, height: 800 });
  const pinned = page.getByRole("region", { name: "Pinned widgets" });
  const control = pinned.getByRole("button", { name: "Worktree · View diff" });
  const label = control.locator(".widget-strip-label");
  await label.waitFor();
  assert.equal(await label.textContent(), "View diff");
  await control.focus();
  result = { label: "A long reported warning ".repeat(30), level: "warn", details: [] };
  await page.evaluate(() => refreshWorkspaceSurface(workspaceId, true));
  const widths = await label.evaluate((node) => ({
    rendered: node.clientWidth,
    required: node.scrollWidth,
    button: node.parentElement.clientWidth,
    status: node.nextElementSibling?.clientWidth,
    icon: getComputedStyle(node.parentElement, "::before").width,
  }));
  assert(widths.rendered >= widths.required, JSON.stringify(widths));
  const severity = control.locator(".widget-status-severity");
  assert.equal(await severity.textContent(), "Warning");
  assert(await severity.evaluate((node) =>
    node.getBoundingClientRect().right <= node.parentElement.getBoundingClientRect().right));
  assert(await control.evaluate((node) => node === document.activeElement));
  assert.equal(await pinned.evaluate((node) => node.offsetHeight), 34);
  const descriptionId = await control.getAttribute("aria-describedby");
  assert.equal(await page.locator('[id=' + JSON.stringify(descriptionId) + ']').textContent(),
    "Warning · " + result.label);
  await page.setViewportSize({ width: 320, height: 720 });
  assert(await control.evaluate((node) => node.offsetHeight >= 44 && node.offsetHeight <= 64));
  assert(await pinned.evaluate((node) => node.scrollWidth <= node.clientWidth));
});

for (const explicit of [true, false]) {
  test(`composed widgets keep ${explicit ? "explicit" : "implicit"} status and Details focus when the footer resizes`, async (t) => {
    const name = "Pipeline";
    let status = "Needs review";
    const { page, calls } = await start(t, userWorkspace, async (page, state) => {
      await page.emulateMedia({ colorScheme: "dark" });
      state.settings.document.widgets = [{
        id: "pipeline", name, pinned: true,
        definition: {
          actions: [{ id: "run", label: "Run checks", kind: "diff" }],
          display: {
            icon: "✓", appearance: { width: 140 },
            elements: [
              { kind: "label", text: "Build and test ".repeat(8) },
              ...(explicit ? [{ kind: "status" }] : []), { kind: "button", action: "run" },
            ],
          },
        },
      }];
      await page.route("**/api/v2/actions/widget.results", (route) => route.fulfill({ json: {
        cursor: fixture.cursor, result: rpc("WidgetResults", [{ id: "pipeline", result: {
          label: status, level: "error", details: [],
        } }]),
      } }));
    });
    const pinned = page.getByRole("region", { name: "Pinned widgets" });
    const details = pinned.getByRole("button", { name: "Details for " + name });
    await page.setViewportSize({ width: 2000, height: 800 });
    await details.waitFor();
    await details.focus();
    await page.setViewportSize({ width: 900, height: 800 });
    await page.waitForFunction(() => document.activeElement?.matches(".widget-strip-compact"));
    await details.getByText("Error", { exact: true }).waitFor();
    assert.equal(await details.locator(".widget-indicator[aria-hidden=true]").count(), 1);
    assert(await details.getByText("✓ Pipeline", { exact: true }).isVisible());
    assert(await details.evaluate((node) => getComputedStyle(node, "::before").content === "none"));
    assert.equal(await details.evaluate((node) =>
      document.getElementById(node.getAttribute("aria-describedby"))?.textContent), "Error · Needs review");
    status = "Review failed";
    await page.evaluate(() => refreshWorkspaceSurface(workspaceId, true));
    assert.equal(await details.evaluate((node) =>
      document.getElementById(node.getAttribute("aria-describedby"))?.textContent), "Error · Review failed");
    assert(await details.evaluate((node) => node === document.activeElement));
    const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
    if (capture && explicit) await pinned.screenshot({ path: join(capture, "browser-compact-footer-widgets.png") });
    await page.setViewportSize({ width: 2000, height: 800 });
    await page.waitForFunction(() => document.activeElement?.matches(".widget-strip-detail:not(.widget-strip-compact)"));
    assert.equal(await details.evaluate((node) => node === document.activeElement), true);
    assert(!calls.some(({ request }) => request.action === "widget.activate"));
  });
}

test("pinned widgets keep one touch row and open overflow actions in Settings", async (t) => {
  const release = {
    id: "release", name: "Release checklist", pinned: true,
    definition: {
      actions: [{ id: "review", label: "Review release notes", kind: "diff" }],
      display: { elements: [
        { kind: "label", text: "Release checklist" },
        { kind: "label", text: "Review build, integration tests, and deployment results" },
        { kind: "button", action: "review" },
      ] },
    },
  };
  const overflow = ["Check tests", "Check service"].map((name, index) => ({
    id: "check-" + index, name, pinned: true,
    definition: {
      actions: [{ id: "run", label: name, kind: "diff" }],
      display: { style: "button", primary_action: "run" },
    },
  }));
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    state.settings.document.widgets = [release, ...overflow];
    await page.emulateMedia({ colorScheme: "dark" });
    await page.route("**/api/v2/actions/widget.activate", async (route) => {
      const response = await route.fetch();
      const payload = await response.json();
      payload.result = rpc("WidgetAction", {
        Output: { label: "Detailed check", level: "ok", details: [["Status", "Ready"]] },
      });
      await route.fulfill({ response, json: payload });
    });
  });
  await page.setViewportSize({ width: 1440, height: 800 });
  const strip = page.getByRole("region", { name: "Pinned widgets" });
  const details = strip.getByRole("button", { name: "Details for Release checklist", exact: true });
  const more = strip.getByRole("button", { name: "More widgets", exact: true });
  await details.focus();
  await page.setViewportSize({ width: 320, height: 720 });
  await more.waitFor({ timeout: 5000 });
  await page.waitForFunction(() => document.activeElement?.matches(".widget-strip-compact"));
  const [detailBox, moreBox] = await Promise.all([details.boundingBox(), more.boundingBox()]);
  assert.equal(detailBox.y, moreBox.y);
  assert(detailBox.height >= 44 && moreBox.height >= 44);
  assert(await more.evaluate((button) =>
    getComputedStyle(button, "::before").maskImage.includes("/workbench-icons/board.svg")));
  assert(await strip.evaluate((node) => node.scrollWidth <= node.clientWidth && node.scrollHeight <= node.clientHeight));
  assert(!(await strip.getByRole("button", { name: "Review release notes", exact: true }).isVisible()));
  const screenshot = screenshotPath("browser-phone-widget-footer.png");
  if (screenshot) await strip.screenshot({ path: screenshot });

  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await details.press("Enter");
  const releaseReport = settings.getByRole("article").filter({
    has: page.getByRole("heading", { name: "Release checklist", exact: true }),
  });
  await releaseReport.getByRole("button", { name: "Review release notes", exact: true }).waitFor();
  await page.keyboard.press("Escape");
  await settings.waitFor({ state: "hidden" });
  assert(await details.evaluate((node) => node === document.activeElement));

  await more.press("Enter");
  await settings.getByRole("group", { name: "Choose widget" }).getByRole("button", { name: "Check service", exact: true }).press("Enter");
  await settings.getByRole("article").getByRole("button", { name: "Check service", exact: true }).press("Enter");
  await settings.getByRole("region", { name: "Action output" }).getByText("Ready", { exact: true }).waitFor();
  const request = calls.find(({ request }) => request.action === "widget.activate").request;
  assert.deepEqual([request.workspace_id, request.widget, request.action_id], [userWorkspace.id, "check-1", null]);
  await page.keyboard.press("Escape");
  await settings.waitFor({ state: "hidden" });
  assert(await more.evaluate((node) => node === document.activeElement));
});

test("fitting composed widget actions stay tappable on a coarse pointer", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.widgets = [{
      id: "ci", name: "CI", pinned: true,
      definition: {
        actions: [{ id: "run", label: "Run", kind: "diff" }],
        display: {
          appearance: { status: "light" },
          elements: [{ kind: "label", text: "CI" }, { kind: "button", action: "run" }],
        },
      },
    }];
  }, { hasTouch: true });
  const strip = page.getByRole("region", { name: "Pinned widgets" });
  const action = strip.getByRole("button", { name: "Run", exact: true });
  const details = strip.getByRole("button", { name: "Details for CI", exact: true });
  for (const width of [320, 1000]) {
    await page.setViewportSize({ width, height: 720 });
    await action.waitFor();
    await details.waitFor();
    const [actionBox, detailBox] = await Promise.all([action.boundingBox(), details.boundingBox()]);
    assert(actionBox && detailBox, `composed actions disappeared at ${width}px`);
    assert.equal(actionBox.y, detailBox.y);
    assert(actionBox.width >= 44 && actionBox.height >= 44);
    assert(detailBox.width >= 44 && detailBox.height >= 44);
    assert(await strip.evaluate((node) => node.scrollWidth <= node.clientWidth));
  }
  await action.tap();
  await page.getByTestId("workbench-status").getByText("OK · Action performed", { exact: true }).waitFor();
  const request = calls.find(({ request }) => request.action === "widget.activate").request;
  assert.deepEqual([request.workspace_id, request.widget, request.action_id], [userWorkspace.id, "ci", "run"]);
});

test("pinned widget overflow keeps a compact desktop row and returns keyboard focus", async (t) => {
  const widgets = Array.from({ length: 7 }, (_, index) => {
    const name = "Check " + (index + 1);
    return {
      id: "check-" + (index + 1), name, pinned: true,
      definition: {
        sources: [], rules: [], actions: [{ id: "run", label: name, kind: "diff" }],
        display: { style: "button", primary_action: "run", appearance: { width: 164 } },
      },
    };
  });
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.widgets = widgets;
  });
  await page.setViewportSize({ width: 1440, height: 800 });
  const strip = page.getByRole("region", { name: "Pinned widgets" });
  const last = strip.getByRole("button", { name: "Check 7", exact: true });
  await last.focus();
  await page.setViewportSize({ width: 790, height: 800 });
  const more = strip.getByRole("button", { name: "More widgets", exact: true });
  await more.waitFor();
  assert(await more.evaluate((node) => node === document.activeElement));
  assert.equal(await strip.evaluate((node) => node.offsetHeight), 34);
  assert(!(await last.isVisible()));
  await more.press("Enter");
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.waitFor();
  assert.equal(await settings.getByRole("button", { name: "Custom widgets", exact: true }).getAttribute("aria-current"), "true");
  await settings.getByRole("group", { name: "Choose widget" }).getByRole("button", { name: "Check 7", exact: true }).press("Enter");
  await settings.getByRole("article").getByRole("heading", { name: "Check 7", exact: true }).waitFor();
  assert(await settings.getByRole("article").getByRole("button", { name: "Check 7", exact: true }).isEnabled());
  assert(!calls.some(({ request }) => request.action === "widget.activate"));
  await page.keyboard.press("Escape");
  await settings.waitFor({ state: "hidden" });
  assert(await more.evaluate((node) => node === document.activeElement));
  await page.setViewportSize({ width: 1440, height: 800 });
  await last.waitFor();
  assert(!await more.isVisible());
  assert(await strip.evaluate((node) => node.contains(document.activeElement)));
  await page.setViewportSize({ width: 350, height: 800 });
  await more.waitFor();
  assert(await strip.evaluate((node) => node.scrollWidth <= node.clientWidth));
  assert(!(await last.isVisible()));
  const first = strip.getByRole("button", { name: "Check 1", exact: true });
  assert(await first.evaluate((node) => node.offsetHeight >= 44));
  await first.click();
  await page.getByTestId("workbench-status").getByText("OK · Action performed", { exact: true }).waitFor();
  assert(!await page.getByRole("dialog", { name: "Widget output" }).isVisible());
  const invocation = calls.find(({ request }) => request.action === "widget.activate").request;
  assert.deepEqual([invocation.workspace_id, invocation.revision, invocation.widget, invocation.action_id],
    [userWorkspace.id, 3, "check-1", null]);
});

test("widget dismissal restores More widgets after reordering and falls back when the footer is removed", async (t) => {
  const widgets = Array.from({ length: 7 }, (_, index) => {
    const name = "Check " + (index + 1);
    return {
      id: "check-" + (index + 1), name, pinned: true,
      definition: {
        sources: [], rules: [], actions: [{ id: "run", label: name, kind: "diff" }],
        display: { style: "button", primary_action: "run", appearance: { width: 164 } },
      },
    };
  });
  const { page, state } = await start(t, userWorkspace, async (page, state) => {
    state.settings.document.widgets = widgets;
    await page.route("**/api/v2/actions/widget.activate", async (route) => {
      const response = await route.fetch();
      const payload = await response.json();
      payload.result = rpc("WidgetAction", {
        Output: { label: "Detailed check", level: "ok", details: [["Status", "Ready"]] },
      });
      await route.fulfill({ response, json: payload });
    });
  });
  await page.setViewportSize({ width: 320, height: 400 });
  const strip = page.getByRole("region", { name: "Pinned widgets" });
  const opener = strip.getByRole("button", { name: "Check 1", exact: true });
  const more = strip.getByRole("button", { name: "More widgets", exact: true });
  const output = page.getByRole("dialog", { name: "Widget output" });
  const updateWidgets = async (widgets) => {
    state.settings = { ...state.settings, revision: state.settings.revision + 1,
      document: { ...state.settings.document, widgets } };
    await page.evaluate(() => refreshWorkspaceSurface(workspaceId, true));
  };
  await opener.press("Enter");
  await output.getByText("Ready", { exact: true }).waitFor();
  await updateWidgets([...widgets].reverse());
  assert(!(await opener.isVisible()));
  await page.keyboard.press("Escape");
  await output.waitFor({ state: "hidden" });
  assert(await more.evaluate((node) => node === document.activeElement));
  await updateWidgets(widgets);
  await opener.press("Enter");
  await output.waitFor();
  await updateWidgets([]);
  await strip.waitFor({ state: "hidden" });
  await page.keyboard.press("Escape");
  await output.waitFor({ state: "hidden" });
  await page.waitForFunction(() => document.activeElement?.id === "terminal-capture");
});

test("pinned widget readout opens its result and restores a refreshed shortcut", async (t) => {
  const widget = { id: "health", name: "Service health", pinned: true, definition: { sources: [] } };
  let label = "Healthy";
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    state.settings.document.widgets = [widget];
    await page.route("**/api/v2/actions/widget.results", (route) => route.fulfill({ json: {
      cursor: fixture.cursor, result: rpc("WidgetResults", [{ id: widget.id, result: {
        label, level: "ok", details: [["Local server", "Listening"]],
      } }]),
    } }));
  });
  await page.setViewportSize({ width: 900, height: 800 });
  const pinned = page.getByRole("region", { name: "Pinned widgets" });
  const shortcut = pinned.getByRole("button", { name: widget.name, exact: true });
  await pinned.getByText("OK · Healthy", { exact: true }).waitFor();
  assert.equal(await shortcut.locator(":scope > .widget-indicator:first-child").count(), 1);
  assert.equal(await pinned.locator('article[data-layout="standalone"]').count(), 1);
  const original = await shortcut.elementHandle();
  await shortcut.press("Enter");
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const selected = settings.getByRole("group", { name: "Choose widget" }).getByRole("button", { name: widget.name, exact: true });
  await settings.getByRole("article").getByRole("heading", { name: widget.name, exact: true }).waitFor();
  assert.equal(await selected.getAttribute("aria-current"), "true");
  await settings.getByText("Listening", { exact: true }).waitFor();
  label = "Healthy after refresh " + "long reported status ".repeat(20);
  await page.evaluate(() => refreshWorkspaceSurface(workspaceId, true));
  assert(!(await original.evaluate((node) => node.isConnected)));
  await page.keyboard.press("Escape");
  await settings.waitFor({ state: "hidden" });
  await page.waitForFunction((name) =>
    document.activeElement?.matches("#pinned-widgets .widget-strip-detail") && document.activeElement.querySelector(".widget-strip-label")?.textContent === name, widget.name);
  assert.equal(await pinned.evaluate((node) => node.offsetHeight), 34);
  assert(!calls.some(({ request }) => request.action === "widget.activate"));
});

test("widget reports scroll from the settings header in compact viewports", async (t) => {
  const name = "Service readings";
  const { page } = await start(t, userWorkspace, async (page, state) => {
    state.settings.document.widgets = [{ id: "service", name, pinned: true, definition: { sources: [] } }];
    await page.emulateMedia({ colorScheme: "dark" });
    await page.route("**/api/v2/actions/widget.results", (route) => route.fulfill({ json: {
      cursor: fixture.cursor, result: rpc("WidgetResults", [{ id: "service", result: {
        label: "Ready", level: "ok",
        details: Array.from({ length: 18 }, (_, i) => ["Reading " + (i + 1), i === 17
          ? "Check the configured workspace. ".repeat(18) + "End of the report." : "Value " + (i + 1)]),
      } }]),
    } }));
  }, { ignoreDefaultArgs: ["--hide-scrollbars"] });
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const scrollerId = "settings-content";
  const scroller = settings.locator("#" + scrollerId);
  for (const width of [768, 390]) {
    await page.setViewportSize({ width, height: 480 });
    await page.getByRole("region", { name: "Pinned widgets" }).getByRole("button", { name, exact: true }).click();
    await settings.getByText("Reading 1", { exact: true }).waitFor();
    const close = settings.getByRole("button", { name: "Close", exact: true });
    await close.focus();
    await page.keyboard.press("Home");
    const heading = settings.getByRole("heading", { name: "Custom widgets", exact: true });
    const headingBefore = await heading.boundingBox();
    assert(await close.evaluate((node) => node.matches(":focus-visible")));
    await page.keyboard.press("PageDown");
    await page.waitForFunction((id) => document.getElementById(id).scrollTop > 0, scrollerId, { timeout: 5000 });
    assert.deepEqual(await heading.boundingBox(), headingBefore);
    await page.keyboard.press("End");
    await page.waitForFunction((id) => {
      const area = document.getElementById(id);
      return Math.abs(area.scrollTop + area.clientHeight - area.scrollHeight) < 2;
    }, scrollerId, { timeout: 5000 });
    const reportTail = await settings.locator("dd").filter({ hasText: "End of the report." }).evaluate((node, id) => {
      const area = document.getElementById(id).getBoundingClientRect();
      const lastLine = document.createRange();
      const text = node.lastChild;
      lastLine.setStart(text, text.length - "End of the report.".length);
      lastLine.setEnd(text, text.length);
      const tail = lastLine.getBoundingClientRect();
      const dialog = node.closest("dialog");
      const header = dialog.querySelector(":scope > header").getBoundingClientRect();
      return {
        top: Math.max(area.top, header.bottom),
        bottom: Math.min(area.bottom, dialog.getBoundingClientRect().bottom),
        tailTop: tail.top,
        tailBottom: tail.bottom,
      };
    }, scrollerId);
    assert(reportTail.tailTop >= reportTail.top && reportTail.tailBottom <= reportTail.bottom,
      `report tail at ${width}px: ${JSON.stringify(reportTail)}`);
    const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
    if (capture && width === 768) {
      await settings.screenshot({ path: join(capture, "browser-widget-report-keyboard-end.png") });
    }
    await page.keyboard.press("Home");
    assert.equal(await scroller.evaluate((node) => node.scrollTop), 0);
    assert(await close.evaluate((node) => node === document.activeElement));
    await page.keyboard.press("Escape");
    await settings.waitFor({ state: "hidden" });
  }
});

test("widget refresh keeps Settings dismissible and adopts the result after reopening", async (t) => {
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    await page.emulateMedia({ colorScheme: "dark" });
    state.settings.document.widgets = [{
      id: "checks", name: "Checks", pinned: true,
      definition: { sources: [], rules: [], actions: [], display: {} },
    }];
  }, { deviceScaleFactor: 1.5 });
  await page.setViewportSize({ width: 940, height: 720 });
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  const opener = page.getByRole("button", { name: "Workspace settings", exact: true });
  const settings = page.getByRole("dialog", { name: "Workspace settings", exact: true });
  const openWidget = async () => {
    await opener.press("Enter");
    await settings.getByRole("button", { name: "Custom widgets", exact: true }).press("Enter");
  };
  await openWidget();
  const report = settings.locator("#widget-settings-list");
  await report.getByText("OK · Healthy", { exact: true }).waitFor();
  const refresh = report.getByRole("button", { name: "Refresh result", exact: true });
  const pending = report.getByText("Refreshing widget result…", { exact: true });
  let release;
  let entered = false;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const completed = page.waitForResponse((response) =>
    response.headers()["x-fixture-widget-refresh"] === "complete");
  await page.route("**/api/v2/actions/widget.refresh", async (route) => {
    entered = true;
    await held;
    const response = await route.fetch();
    const snapshot = await response.json();
    snapshot.result = rpc("WidgetResults", [{ id: "checks", result: {
      label: "Refreshed without blocking Settings", level: "ok", details: [],
    } }]);
    await route.fulfill({ response, json: snapshot, headers: { "x-fixture-widget-refresh": "complete" } });
  }, { times: 1 });
  await refresh.press("Enter");
  await poll(() => entered);
  await pending.waitFor();
  if (capture) await page.screenshot({ path: join(capture, "browser-widget-refresh-dismissible.png") });
  assert(await refresh.evaluate((node) => node === document.activeElement));
  await page.keyboard.press("Escape");
  await settings.waitFor({ state: "hidden" });
  assert(await opener.evaluate((node) => node === document.activeElement));

  await openWidget();
  await pending.waitFor();
  assert(await refresh.isDisabled());
  await refresh.press("Enter");
  assert(!calls.some(({ request }) => request.action === "widget.refresh"));
  await settings.getByRole("button", { name: "Close", exact: true }).click();
  await settings.waitFor({ state: "hidden" });

  await openWidget();
  await pending.waitFor();
  release();
  await afterBrowserReply(page, await completed);
  await report.getByText("OK · Refreshed without blocking Settings", { exact: true }).waitFor();
  await pending.waitFor({ state: "hidden" });
  assert(await refresh.isEnabled());
  assert.equal(await settings.locator("#settings-status").textContent(), "");
  assert(await settings.getByRole("button", { name: "Custom widgets", exact: true })
    .evaluate((node) => node === document.activeElement));
  assert.equal(calls.filter(({ request }) => request.action === "widget.refresh").length, 1);
  if (capture) await page.screenshot({ path: join(capture, "browser-widget-refresh-restored.png") });
});

test("widget refresh keeps focus on the same action when other widgets share its label", async (t) => {
  const widgets = ["Unit checks", "Service checks"].map((name, index) => ({
    id: `checks-${index}`, name, pinned: true,
    definition: {
      sources: [], rules: [], actions: [{ id: "run", label: "Run tests", kind: "diff" }],
      display: { style: "button", primary_action: "run" },
    },
  }));
  let status = "Ready";
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    state.settings.document.widgets = widgets;
    await page.route("**/api/v2/actions/widget.results", (route) => route.fulfill({ json: {
      cursor: fixture.cursor,
      result: rpc("WidgetResults", widgets.map(({ id }) => ({ id, result: { label: status, level: "ok", details: [] } }))),
    } }));
  });
  const pinned = page.getByRole("region", { name: "Pinned widgets" });
  const control = pinned.getByRole("button", { name: "Service checks · Run tests", exact: true });
  await control.focus();
  status = "Rechecked";
  await page.evaluate(() => refreshWorkspaceSurface(workspaceId, true));
  await control.getByText("OK · Rechecked", { exact: true }).waitFor();
  assert(await control.evaluate((node) => node === document.activeElement));
  await page.keyboard.press("Enter");
  await poll(() => calls.some(({ request }) => request.action === "widget.activate" && request.widget === "checks-1"));
});

test("settings and widget editor navigation and headings keep shared icons and visible names", async (t) => {
  const { page } = await start(t);
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const editor = page.getByRole("dialog", { name: "New widget" });
  const settingsRail = settings.getByRole("navigation", { name: "Settings sections" });
  const widgetRail = editor.getByRole("navigation", { name: "Widget editor sections" });
  const settingsIcons = {
    Workspace: "folder", "Launch presets": "launch", "Pane widgets": "split", "Custom widgets": "board",
    Diagnostics: "activity", Preferences: "settings", Templates: "copy",
  };
  const widgetIcons = { Definition: "output", Appearance: "sun", Elements: "board", Advanced: "settings" };
  const settingsHeadings = {
    Diagnostics: "Diagnostics and activity", Templates: "Widget templates",
  };
  const checkIcon = async (control, label, icon) => {
    assert.equal(await control.innerText(), label);
    assert(await control.evaluate((node, icon) => {
      const glyph = getComputedStyle(node, "::before");
      return glyph.maskImage.includes("/workbench-icons/" + icon + ".svg")
        && glyph.height === "14px" && node.scrollWidth <= node.clientWidth + 1;
    }, icon), `Missing or clipped icon for ${label}`);
  };
  const checkWideRail = async (rail, boardShortcut = false) => {
    const sizes = await rail.evaluate((node) => {
      const rail = node.getBoundingClientRect();
      const dialog = node.closest("dialog");
      const modal = dialog.getBoundingClientRect();
      const header = dialog.firstElementChild.getBoundingClientRect();
      return {
        inset: rail.left - modal.left,
        gap: rail.top - header.bottom,
        buttons: [...node.querySelectorAll("button")].map((button) => {
          const rect = button.getBoundingClientRect();
          return { x: rect.x - rail.x, y: rect.y - rail.y, height: rect.height };
        }),
      };
    });
    assert.equal(sizes.inset, 13);
    assert.equal(sizes.gap, 12);
    for (const [index, button] of sizes.buttons.entries()) {
      const extra = boardShortcut && index === sizes.buttons.length - 1 ? 8 : 0;
      assert.deepEqual(button, { x: 9, y: 9 + index * 35 + extra, height: 29 });
    }
  };
  const check = async (dialog, rail, icons, headings = {}) => {
    for (const [label, icon] of Object.entries(icons)) {
      const button = rail.getByRole("button", { name: label, exact: true });
      await checkIcon(button, label, icon);
      await button.press("Enter");
      const name = headings[label] ?? label;
      const heading = dialog.getByRole("heading", { name, exact: true });
      await checkIcon(heading, name, icon);
      assert.equal(await heading.evaluate((node) => getComputedStyle(node).fontSize), "14px", name);
    }
  };
  await page.setViewportSize({ width: 1100, height: 800 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  assert.deepEqual(await page.locator("dialog[aria-labelledby]").evaluateAll((dialogs) =>
    dialogs.flatMap((dialog) => {
      const heading = document.getElementById(dialog.getAttribute("aria-labelledby"));
      return heading?.classList.contains("dialog-icon") && heading.dataset.icon ? [] : [dialog.id];
    })), []);
  await checkWideRail(settingsRail, true);
  await check(settings, settingsRail, settingsIcons, settingsHeadings);
  for (const [id, icon] of [
    ["new-widget", "add"], ["open-settings-sharing", "sharing"],
    ["sharing-heading", "sharing"], ["status-editor-heading", "activity"],
    ["apply-sharing", "check"], ["add-widget-element", "add"],
  ]) {
    assert.equal(await page.locator("#" + id).getAttribute("data-icon"), icon);
  }
  await page.setViewportSize({ width: 320, height: 720 });
  await check(settings, settingsRail, settingsIcons, settingsHeadings);
  for (const [width, columns] of [[320, 2], [470, 3], [584, 4], [640, 4], [743, 5]]) {
    await page.setViewportSize({ width, height: 720 });
    const buttons = settingsRail.getByRole("button");
    const mismatched = await buttons.evaluateAll((items) => items.flatMap((button) => {
      const height = button.getBoundingClientRect().height;
      const overflow = button.scrollWidth - button.clientWidth;
      return overflow > 1 || height !== 29 ? [{ label: button.textContent, height, overflow }] : [];
    }));
    assert.deepEqual(mismatched, [], `Settings navigation at ${width}px`);
    const tops = await buttons.evaluateAll((items) => items.map((button) => button.getBoundingClientRect().top));
    assert.deepEqual(tops.map((top) => Math.round(top - tops[0])),
      tops.map((_, index) => Math.floor(index / columns) * 37), `Settings navigation rows at ${width}px`);
    const current = settingsRail.getByRole("button", { name: "Templates", exact: true });
    assert(await current.evaluate((button) => {
      const style = getComputedStyle(button);
      return button.getAttribute("aria-current") === "true" && style.boxShadow.startsWith("rgb") &&
        style.boxShadow.endsWith("2px 0px 0px 0px inset") && style.outlineStyle === "none";
    }));
  }
  await page.setViewportSize({ width: 320, height: 720 });
  await settingsRail.getByRole("button", { name: "Custom widgets", exact: true }).press("Enter");
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  assert.equal((await editor.boundingBox()).height, 696, "compact Widget Editor shell");
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.setViewportSize({ width: 320, height: 640 });
    await page.screenshot({ path: join(capture, "browser-widget-frame-compact.png") });
    await page.setViewportSize({ width: 320, height: 720 });
  }
  await check(editor, widgetRail, widgetIcons);
  for (const [label, icon] of [["Back to Settings", "chevron-left"], ["Preview widget", "search"], ["Save widget", "save"]]) {
    const button = editor.getByRole("button", { name: label, exact: true });
    assert.equal(await button.getAttribute("data-icon"), icon);
    assert((await page.request.get(new URL("/workbench-icons/" + icon + ".svg", page.url()).href)).ok());
  }
  await page.setViewportSize({ width: 1100, height: 800 });
  await checkWideRail(widgetRail);
  await check(editor, widgetRail, widgetIcons);
});

test("Preferences keeps labels and controls aligned at phone and desktop widths", async (t) => {
  const { page } = await start(t);
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Preferences", exact: true }).click();
  const theme = settings.getByRole("combobox", { name: "Theme", exact: true });
  const agent = settings.getByRole("combobox", { name: "Default agent for new workspaces" });
  const font = settings.getByRole("slider", { name: "Terminal font size" });
  for (const [width, compact] of [[320, true], [1100, false]]) {
    await page.setViewportSize({ width, height: 720 });
    const measurements = await Promise.all([theme, agent, font].map((control) =>
      control.evaluate((input) => {
        const label = input.labels[0].getBoundingClientRect();
        const field = input.getBoundingClientRect();
        return { x: field.x, stacked: label.bottom <= field.top, inline: label.right <= field.left };
      })));
    assert(measurements.every(({stacked, inline}) => compact ? stacked : inline), `${width}px`);
    if (!compact) assert(measurements.every(({x}) => Math.abs(x - measurements[0].x) <= 1));
    assert(await font.evaluate((input) => {
      const exact = input.parentElement.querySelector("#preference-font-value");
      const bounds = exact.getBoundingClientRect();
      return bounds.left >= input.getBoundingClientRect().right &&
        bounds.right <= input.parentElement.getBoundingClientRect().right &&
        getComputedStyle(input).accentColor !== "auto";
    }));
  }
  await theme.selectOption("light");
  await agent.selectOption("claude");
  assert.equal(await font.inputValue(), "14");
  await font.press("Home");
  assert.equal(await font.inputValue(), "8");
  await font.press("End");
  assert.equal(await settings.locator("#preference-font-value").inputValue(), "32");
  await font.press("ArrowLeft");
  assert.equal(await settings.locator("#preference-font-value").inputValue(), "31.5");
  await page.reload();
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  await settings.getByRole("button", { name: "Preferences", exact: true }).click();
  assert.equal(await theme.inputValue(), "light");
  assert.equal(await agent.inputValue(), "claude");
  assert.equal(await font.inputValue(), "31.5");
});

test("Workspace settings stack labels on phones and align fields at wider widths", async (t) => {
  const { page } = await start(t);
  await page.emulateMedia({ colorScheme: "dark" });
  await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
  await page.getByRole("button", { name: "Workspace settings", exact: true }).press("Enter");
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const close = settings.getByRole("button", { name: "Close", exact: true });
  const name = settings.getByRole("textbox", { name: "Workspace name" });
  const percent = settings.getByRole("spinbutton", { name: "Agent column width (%)" });
  await percent.waitFor();
  for (const [width, compact] of [[320, true], [1100, false]]) {
    await page.setViewportSize({ width, height: 640 });
    const shell = await settings.boundingBox();
    assert.equal(shell.height, 616, `Settings height at ${width}px`);
    assert.equal(shell.y, 12, `Settings top at ${width}px`);
    if (compact) {
      const cancel = await settings.getByRole("button", { name: "Cancel", exact: true }).boundingBox();
      const save = await settings.getByRole("button", { name: "Save shared settings", exact: true }).boundingBox();
      assert.equal(save.width, cancel.width);
      assert(Math.abs(shell.y + shell.height - (save.y + save.height) - 13) <= 1);
    }
    const position = (field) => field.evaluate((input) => {
      const label = input.labels[0].getBoundingClientRect();
      const rect = input.getBoundingClientRect();
      return { x: rect.x, height: rect.height, above: label.bottom <= rect.top, beside: label.right <= rect.left };
    });
    const fields = await Promise.all([position(name), position(percent)]);
    assert.equal(fields[0].x, fields[1].x);
    assert(fields.every((field) => compact ? field.above : field.beside), `${width}px`);
    assert(fields.every((field) => field.height === 34), `${width}px`);
    await close.focus();
    const button = await close.evaluate((node) => {
      const rect = node.getBoundingClientRect();
      const header = node.parentElement.getBoundingClientRect();
      const dialog = node.closest("dialog").getBoundingClientRect();
      const style = getComputedStyle(node);
      const icon = getComputedStyle(node, "::before");
      const underline = getComputedStyle(node, "::after");
      return {
        target: Math.min(rect.width, rect.height),
        inset: dialog.right - rect.x - rect.width / 2,
        verticalOffset: rect.y + rect.height / 2 - header.y - header.height / 2,
        usesCloseIcon: icon.maskImage.includes("/workbench-icons/close.svg") && icon.height === "14px",
        focusUnderlined: node.matches(":focus-visible") && underline.width === "10px" &&
          style.outlineStyle === "none" && style.borderTopWidth === "0px" &&
          style.backgroundColor === "rgba(0, 0, 0, 0)",
      };
    });
    assert.equal(button.target, compact ? 44 : 29);
    assert(Math.abs(button.inset - (compact ? 35 : 27.5)) <= 1, JSON.stringify(button));
    assert(Math.abs(button.verticalOffset) <= 1, JSON.stringify(button));
    assert(button.usesCloseIcon && button.focusUnderlined, JSON.stringify(button));
    const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
    if (capture) {
      const screenshot = compact ? "browser-settings-navigation-compact.png" : "browser-workspace-settings-close.png";
      await page.screenshot({ path: join(capture, screenshot) });
    }
  }
  await page.setViewportSize({ width: 320, height: 420 });
  const title = settings.getByRole("heading", { name: "Workspace settings", exact: true });
  // The resize handler can recenter the dialog when it changes the scrollbar gutter.
  const shortHeader = await title.evaluate((heading) => {
    const dialog = heading.closest("dialog").getBoundingClientRect();
    const title = heading.getBoundingClientRect();
    const close = heading.parentElement.querySelector("[data-close]").getBoundingClientRect();
    const titleCenter = title.y + title.height / 2;
    return {
      inset: title.x - dialog.x,
      verticalInset: titleCenter - dialog.y,
      closeCenterOffset: titleCenter - close.y - close.height / 2,
    };
  });
  assert.equal(shortHeader.inset, 13);
  assert(Math.abs(shortHeader.verticalInset - 27.5) <= 1);
  assert(Math.abs(shortHeader.closeCenterOffset) <= 1);
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-short-settings-header.png") });
  await close.press("Enter");
  await settings.waitFor({ state: "hidden" });
});

test("settings opens the current workspace Agent Board with keyboard focus", async (t) => {
  const { page, calls } = await start(t);
  const terminal = page.getByRole("textbox", { name: "Interactive terminal" });
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const rail = settings.getByRole("navigation", { name: "Settings sections" });
  const shortcut = rail.getByRole("button", { name: "Agent Board", exact: true });
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const heading = board.getByRole("heading", { name: "Agent Board", exact: true });
  for (const width of [1100, 320]) {
    await page.setViewportSize({ width, height: 720 });
    await page.getByRole("button", { name: "Workspace settings", exact: true }).press("Enter");
    await shortcut.waitFor({ timeout: 1500 });
    assert(await shortcut.evaluate((node) =>
      getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/board.svg") &&
      !node.hasAttribute("aria-current") && node.scrollWidth <= node.clientWidth + 1));
    assert.equal((await shortcut.boundingBox()).height, 29);
    await shortcut.press("Enter");
    await settings.waitFor({ state: "hidden" });
    await heading.waitFor();
    assert(await heading.evaluate((node) => node === document.activeElement));
    assert.equal(await page.locator("#workspace-name").textContent(), userWorkspace.name);
    await poll(() => calls.some(({ request }) =>
      request.action === "agent.board" && request.workspace_id === userWorkspace.id));
    await page.locator("#workspace-views").getByRole("button", { name: "Terminals", exact: true }).press("Enter");
    assert(await terminal.evaluate((node) => node === document.activeElement));
  }
  assert(!calls.some(({ request }) => request.action === "agent.dispatch"));
});

test("settings disables the Agent Board shortcut until a pending save finishes", async (t) => {
  const { page } = await start(t);
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  await page.route("**/api/v2/actions/settings.update", async (route) => {
    await held;
    await route.continue();
  });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const shortcut = settings.getByRole("button", { name: "Agent Board", exact: true });
  await page.waitForFunction(() => !document.getElementById("settings-open-board").disabled);
  await settings.getByRole("button", { name: "Save shared settings" }).click();
  await page.waitForFunction(() => document.getElementById("settings").dataset.busy === "true");
  assert(await shortcut.isDisabled());
  release();
  await settings.getByText("Shared settings saved.", { exact: true }).waitFor();
  await page.waitForFunction(() => !document.getElementById("settings").dataset.busy);
  assert(await shortcut.isEnabled());
});

test("widget editor keeps full touch targets at tablet and phone widths", async (t) => {
  const { page } = await start(t);
  await page.setViewportSize({ width: 900, height: 720 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const footer = page.locator("#widget-editor-footer");
  const actions = ["Back to Settings", "Preview widget", "Save widget"]
    .map((name) => footer.getByRole("button", { name, exact: true }));
  const buttons = [...actions];
  for (const id of ["#load-widget-template", "#save-template-from-widget"]) buttons.push(page.locator(id));
  for (const button of buttons) {
    assert.equal((await button.boundingBox()).height, 29);
    assert(await button.evaluate((node) => getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/")));
  }
  const definition = page.getByRole("navigation", { name: "Widget editor sections" })
    .getByRole("button", { name: "Definition", exact: true });
  assert.equal((await definition.boundingBox()).height, 29);
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.screenshot({ path: join(capture, "browser-widget-shared-buttons.png") });
  }

  await page.setViewportSize({ width: 320, height: 640 });
  const compact = await Promise.all(actions.map((button) => button.boundingBox()));
  assert(compact.every((row) => row.y === compact[0].y && row.height === 29));
  assert(compact[0].x + compact[0].width < compact[1].x && compact[1].x + compact[1].width < compact[2].x);
  assert.deepEqual(await Promise.all(actions.map((button) => button.innerText())), ["Back", "Preview", "Save"]);
  const barFields = page.getByRole("textbox", { name: "Bar fields", exact: true });
  const fieldBounds = await barFields.locator("xpath=..").boundingBox();
  const footerBounds = await footer.boundingBox();
  assert(fieldBounds.y + fieldBounds.height <= footerBounds.y + 0.5,
    `Bar fields ends at ${fieldBounds.y + fieldBounds.height}, footer starts at ${footerBounds.y}`);
  assert.equal(await barFields.getAttribute("placeholder"), "source:field");
  if (capture) {
    await page.mouse.move(0, 0);
    await page.screenshot({ path: join(capture, "browser-widget-footer-compact.png") });
  }
  await page.setViewportSize({ width: 900, height: 720 });

  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  assert(await page.evaluate(() => matchMedia("(pointer: coarse)").matches));
  for (const button of [...buttons, definition]) {
    const { face, target } = await button.evaluate((node) => {
      const after = getComputedStyle(node, "::after");
      return {
        face: parseFloat(after.height) + parseFloat(after.borderTopWidth) + parseFloat(after.borderBottomWidth),
        target: node.getBoundingClientRect().height,
      };
    });
    assert.equal(face, 29);
    assert(target >= 44);
  }
  const pin = page.locator("#widget-pinned-label");
  const fields = ["#widget-name", "#widget-executable", "#widget-command-output"].map((id) => page.locator(id));
  for (const width of [900, 744, 320]) {
    await page.setViewportSize({ width, height: 720 });
    for (const control of [...buttons, pin, ...fields]) {
      await control.scrollIntoViewIfNeeded();
      const bounds = await control.boundingBox();
      assert(bounds.height >= 44 && bounds.width >= 44, `Touch target measured ${bounds.width} × ${bounds.height} at ${width}px`);
      assert(await control.evaluate((node) => {
        const { x, y, width, height } = node.getBoundingClientRect();
        return node.contains(document.elementFromPoint(x + width / 2, y + height / 2));
      }));
    }
  }
});

test("short widget and template editors keep Save visible while the form scrolls", async (t) => {
  const { page } = await start(t, userWorkspace, undefined, { deviceScaleFactor: 1.5 });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 320, height: 640 });
  await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  for (const [section, kind] of [["Custom widgets", "widget"], ["Templates", "template"]]) {
    await settings.getByRole("button", { name: section, exact: true }).click();
    await settings.getByRole("button", { name: "New " + kind, exact: true }).click();
    const editor = page.getByRole("dialog", { name: "New " + kind, exact: true });
    const body = editor.locator("#widget-editor-content");
    const save = editor.getByRole("button", { name: "Save " + kind, exact: true });
    const hit = (target) => target.evaluate((button) => {
      const { x, y, width, height } = button.getBoundingClientRect();
      return button.contains(document.elementFromPoint(x + width / 2, y + height / 2));
    });
    for (const height of [420, 480, 519]) {
      await page.setViewportSize({ width: 320, height });
      // Measure after the viewport resize handler has updated the page scrollbar gutter.
      await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
      await editor.getByLabel("Widget name", { exact: true }).focus();
      const bounds = await save.boundingBox();
      assert(await hit(save), `Save ${kind} must be visible from the top of the editor at ${height}px`);
      assert.equal(bounds.height, 29);
      await editor.getByLabel("Open URL", { exact: true }).focus();
      assert(await body.evaluate((node) => node.scrollTop > 0));
      assert.deepEqual(await save.boundingBox(), bounds);
      assert(await hit(save));
      if (capture && height === 420) await page.screenshot({ path: join(capture, `browser-${kind}-short-editor.png`) });
    }
    await editor.getByRole("button", { name: "Back to Settings", exact: true }).click();
    await page.setViewportSize({ width: 320, height: 640 });
  }
});

test("long live widget previews preserve the editor form and Save action", async (t) => {
  const { page } = await start(t, userWorkspace, undefined, { ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.route("**/api/v2/actions/widget.preview", (route) => route.fulfill({ json: {
    cursor: fixture.cursor, result: rpc("WidgetResult", {
      label: "Preview ready", level: "ok",
      details: Array.from({ length: 40 }, (_, i) => ["Reading " + (i + 1), "Value " + (i + 1)]),
    }),
  } }));
  await page.setViewportSize({ width: 1100, height: 720 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "New widget" });
  await editor.getByLabel("Widget name", { exact: true }).fill("Release checks");
  await editor.getByLabel("Executable", { exact: true }).fill("cargo");
  await editor.getByRole("button", { name: "Preview widget", exact: true }).click();
  const result = editor.locator("#widget-preview-result");
  await result.locator("summary").click();
  const finalReading = result.getByText("Value 40", { exact: true });
  const save = editor.getByRole("button", { name: "Save widget", exact: true });
  for (const [width, height] of [[1100, 720], [744, 480], [568, 320]]) {
    await page.setViewportSize({ width, height });
    await finalReading.scrollIntoViewIfNeeded();
    assert(await result.evaluate((node) => node.scrollTop > 0),
      `Preview details should scroll inside the result at ${width} × ${height}`);
    assert((await editor.locator("#widget-editor-content").boundingBox()).height > 0);
    assert(await save.evaluate((node) => {
      const area = node.getBoundingClientRect();
      return node.contains(document.elementFromPoint(area.x + area.width / 2, area.y + area.height / 2));
    }), `Save should remain usable at ${width} × ${height}`);
    const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
    if (capture && width === 1100) {
      await editor.screenshot({ path: join(capture, "browser-widget-long-preview.png") });
    }
  }
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  await page.setViewportSize({ width: 320, height: 420 });
  await finalReading.scrollIntoViewIfNeeded();
  assert(await finalReading.evaluate((node) => {
    const reading = node.getBoundingClientRect();
    const preview = node.closest("#widget-preview-result").getBoundingClientRect();
    return reading.top >= preview.top && reading.bottom <= preview.bottom;
  }));
  const linkField = editor.getByRole("textbox", { name: "Open URL", exact: true });
  await linkField.focus();
  assert(await linkField.evaluate((node) => {
    const field = node.getBoundingClientRect();
    const form = node.closest("#widget-editor-content").getBoundingClientRect();
    return field.height >= 44 && field.top >= form.top && field.bottom <= form.bottom + 1;
  }), "the focused touch field fits above an expanded preview");
  assert(await save.evaluate((node) => {
    const bounds = node.getBoundingClientRect();
    return node.contains(document.elementFromPoint(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2));
  }));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-widget-touch-preview.png") });
});

test("Settings and Sharing keep full-size fields and actions on wide touch screens", async (t) => {
  const { page } = await start(t);
  await page.setViewportSize({ width: 900, height: 720 });
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  assert(await page.evaluate(() => matchMedia("(pointer: coarse)").matches));
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const targets = async (selectors) => {
    for (const selector of selectors) {
      const area = await settings.locator(selector).boundingBox();
      assert(area && area.height >= 44 && area.width >= 44, `Small touch target ${selector}`);
    }
  };
  await targets(["#settings-workspace-name", "#settings-split-width"]);
  await settings.getByRole("button", { name: "Preferences", exact: true }).click();
  await targets(["#preference-theme", "#preference-agent"]);
  await settings.getByRole("button", { name: "Templates", exact: true }).click();
  await targets(['[data-file-picker="template-file"]']);
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await targets(["#open-settings-sharing"]);
  await settings.getByRole("button", { name: "Import / export", exact: true }).click();
  await targets(["#sharing-target", "#sharing-file-picker", "#sharing-preview", "#export-workspace", "#sharing-back"]);
  assert.equal(await settings.locator("#sharing-file-picker").evaluate((node) =>
    getComputedStyle(node, "::after").content), "none");
});

test("the widget Definition form aligns captions on wide screens and groups template controls", async (t) => {
  const { page } = await start(t, userWorkspace, (_, state) => {
    state.library.templates = [{ id: "git-worktree", name: "Git Worktree", definition: { display: {} } }];
  }, { deviceScaleFactor: 1.5, ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 1100, height: 800 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "New widget" });
  const definition = editor.locator("#widget-editor-definition");
  const values = definition.locator(".workspace-composer-field :is(input, select):not(#widget-template)");
  const offsets = await values.evaluateAll((fields) => fields.map((field) =>
    field.getBoundingClientRect().x - field.closest("label").getBoundingClientRect().x));
  assert.equal(offsets.length, 10);
  assert(Math.max(...offsets) - Math.min(...offsets) <= 1, "Definition fields should share a caption width");
  const picker = editor.getByRole("combobox", { name: "Template", exact: true });
  const load = editor.getByRole("button", { name: "Load template", exact: true });
  const pin = editor.getByRole("checkbox", { name: "Pin to workspace", exact: true }).locator("..");
  await picker.selectOption("git-worktree");
  const [widePin, wideLoad] = await Promise.all([pin.boundingBox(), load.boundingBox()]);
  assert(Math.abs(widePin.y + widePin.height / 2 - wideLoad.y - wideLoad.height / 2) <= 1);
  assert(widePin.x > wideLoad.x);

  const executable = editor.getByRole("textbox", { name: "Executable", exact: true });
  const published = editor.getByRole("textbox", { name: "Published status key", exact: true });
  assert.equal((await executable.boundingBox()).y, (await published.boundingBox()).y);
  await page.setViewportSize({ width: 816, height: 720 });
  assert.equal((await executable.boundingBox()).y, (await published.boundingBox()).y);
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.setViewportSize({ width: 920, height: 568 });
    await picker.focus();
    await editor.screenshot({ path: join(capture, "browser-widget-template-choice.png") });
  }
  await pin.getByRole("checkbox").uncheck();
  await page.setViewportSize({ width: 744, height: 720 });
  assert((await published.boundingBox()).y >= (await executable.boundingBox()).y + (await executable.boundingBox()).height);
  assert(await definition.evaluate((node) => node.scrollWidth <= node.clientWidth + 1));

  await page.setViewportSize({ width: 600, height: 720 });
  const tabletTemplate = await picker.boundingBox();
  const tabletLoad = await load.boundingBox();
  const tabletPin = await pin.boundingBox();
  assert(tabletTemplate.y + tabletTemplate.height <= tabletLoad.y && tabletLoad.y + tabletLoad.height <= tabletPin.y);
  await page.setViewportSize({ width: 320, height: 720 });
  const pickerBounds = await picker.boundingBox();
  const loadBounds = await load.boundingBox();
  const pinBounds = await pin.boundingBox();
  assert(pickerBounds.y + pickerBounds.height <= loadBounds.y);
  assert(loadBounds.y + loadBounds.height <= pinBounds.y);
  assert.equal(pickerBounds.height, 34);
  assert.equal(pinBounds.height, 36);
  const pinControl = await pin.getByRole("checkbox").boundingBox();
  assert(Math.abs(pinControl.x - pinBounds.x - 9) <= 1);
  const detailOffsets = await values.evaluateAll((fields) => fields.map((field) =>
    field.getBoundingClientRect().x - field.closest("label").getBoundingClientRect().x));
  assert(Math.max(...detailOffsets) - Math.min(...detailOffsets) <= 1, "Compact fields should share a caption width");
  assert.equal((await published.boundingBox()).y - (await executable.boundingBox()).y, 42);
  assert(await editor.getByRole("combobox", { name: "Output", exact: true }).evaluate((select) => {
    const style = getComputedStyle(select);
    const context = document.createElement("canvas").getContext("2d");
    context.font = style.font;
    const available = select.clientWidth - parseFloat(style.paddingInlineEnd) - parseFloat(style.paddingInlineStart);
    return context.measureText(select.selectedOptions[0].textContent).width <= available;
  }), "The selected Output value should fit beside its caption.");
  assert.equal(loadBounds.height, 29);
  assert(await definition.evaluate((node) => node.scrollWidth <= node.clientWidth + 1));
  await load.press("Enter");
  assert(await pin.getByRole("checkbox").evaluate((node) => !node.checked));
  await pin.getByRole("checkbox").press("Space");
  assert(await pin.getByRole("checkbox").isChecked());
});

test("widget Elements focuses one card, keeps every draft, and reveals an invalid hidden element", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (page) => page.emulateMedia({ colorScheme: "dark" }),
    { ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.setViewportSize({ width: 320, height: 640 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "New widget" });
  await editor.getByLabel("Widget name").fill("Element navigation");
  await editor.getByRole("button", { name: "Elements", exact: true }).click();
  const add = editor.getByRole("button", { name: "Add label", exact: true });
  const first = editor.locator("#widget-elements fieldset").nth(0);
  const second = editor.locator("#widget-elements fieldset").nth(1);
  await add.press("Enter");
  await add.press("Enter");
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.mouse.move(0, 0);
    await editor.locator("#widget-editor-content").evaluate((area) => { area.scrollTop = 0; });
    await page.screenshot({ path: join(capture, "browser-elements-compact.png") });
    await page.setViewportSize({ width: 900, height: 720 });
    await page.screenshot({ path: join(capture, "browser-elements-wide.png") });
    await page.setViewportSize({ width: 320, height: 640 });
  }
  await second.getByLabel("Label text").fill("Second");
  assert.equal(await first.isVisible(), false);
  assert.equal(await second.isVisible(), true);
  const previous = editor.getByRole("button", { name: "Previous element", exact: true });
  const next = editor.getByRole("button", { name: "Next element", exact: true });
  const addButton = editor.getByRole("button", { name: "Add button", exact: true });
  const toggle = editor.getByRole("button", { name: "Show all elements", exact: true });
  const remove = second.getByRole("button", { name: "Remove element", exact: true });
  await editor.locator("#widget-editor-content").evaluate((area) => { area.scrollTop = 0; });
  for (const control of [add, addButton, previous, next, toggle, remove]) {
    assert.equal((await control.boundingBox()).height, 29);
  }
  assert((await addButton.boundingBox()).width >= 2 * (await add.boundingBox()).width);
  assert.equal(await previous.innerText(), "Previous");
  assert.equal(await next.innerText(), "Next");
  assert.equal(await remove.innerText(), "Remove");
  const body = await editor.locator("#widget-editor-content").boundingBox();
  const removeBounds = await remove.boundingBox();
  assert(removeBounds.y + removeBounds.height <= body.y + body.height);
  await previous.press("Enter");
  assert.equal(await first.isVisible(), true);
  assert(await next.evaluate((node) => node === document.activeElement));
  await next.press("Enter");
  assert.equal(await first.isVisible(), false);
  assert.equal(await second.getByLabel("Label text").inputValue(), "Second");

  await editor.getByRole("button", { name: "Appearance", exact: true }).click();
  await editor.getByRole("button", { name: "Save widget", exact: true }).press("Enter");
  await first.getByLabel("Label text").waitFor();
  assert(await first.getByLabel("Label text").evaluate((node) => node === document.activeElement));
  assert(!calls.some(({ request }) => request.action === "widget.create"));
  await first.getByLabel("Label text").fill("First");
  const showAll = editor.getByRole("button", { name: "Show all elements", exact: true });
  await showAll.press("Enter");
  assert.equal(await first.isVisible(), true);
  assert.equal(await second.isVisible(), true);
  await editor.getByRole("button", { name: "Show selected element", exact: true }).press("Enter");
  assert.equal(await first.isVisible(), true);
  assert.equal(await second.isVisible(), false);

  await editor.getByRole("button", { name: "Save widget", exact: true }).press("Enter");
  await settings.getByText("Widget saved.", { exact: true }).waitFor();
  const { definition } = calls.find(({ request }) => request.action === "widget.create").request.widget;
  assert.deepEqual(definition.display.elements.map(({ text }) => text), ["First", "Second"]);
});

test("widget Elements keeps compact button faces inside touch targets", async (t) => {
  const { page } = await start(t, userWorkspace, null, { hasTouch: true });
  await page.setViewportSize({ width: 320, height: 640 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "New widget" });
  await editor.getByRole("button", { name: "Elements", exact: true }).click();
  const add = editor.getByRole("button", { name: "Add label", exact: true });
  await add.tap();
  await add.tap();
  const previous = editor.getByRole("button", { name: "Previous element", exact: true });
  for (const control of [add, previous, editor.getByRole("button", { name: "Move up", exact: true })]) {
    assert((await control.boundingBox()).height >= 44);
    assert.equal(await control.evaluate((node) => {
      const after = getComputedStyle(node, "::after");
      return parseFloat(after.height) + parseFloat(after.borderTopWidth) + parseFloat(after.borderBottomWidth);
    }), 29);
  }
  await previous.tap();
  await editor.getByText("Label · 1 of 2").waitFor();
});

test("widget Elements can add by type and jump to the same draft after reordering", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.widgets = [{
      id: "worktree", name: "Worktree", pinned: true,
      definition: {
        sources: [{ id: "git", kind: "git" }],
        actions: [{ id: "diff", kind: "diff", label: "View diff" }],
        display: { elements: [
          { kind: "label", text: "Worktree" },
          { kind: "status" },
          { kind: "counter", source: "git", field: "changed_files", label: "Changed" },
          { kind: "button", action: "diff" },
        ] },
      },
    }];
  }, { deviceScaleFactor: 1.5, ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 320, height: 720 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  await page.setViewportSize({ width: 920, height: 568 });
  await settings.getByRole("button", { name: "Worktree", exact: true }).click();
  await settings.getByRole("button", { name: "Edit widget", exact: true }).click();
  const savedEditor = page.getByRole("dialog", { name: "Edit widget" });
  await savedEditor.getByRole("button", { name: "Elements", exact: true }).click();
  await savedEditor.getByRole("group", { name: "Element 1", exact: true }).getByLabel("Label text").waitFor();
  await savedEditor.getByRole("button", { name: "Show selected element", exact: true }).click();
  await savedEditor.getByRole("combobox", { name: "Go to element", exact: true })
    .selectOption({ label: "Element 4 · Button" });
  const jump = savedEditor.getByRole("button", { name: "Go to selected element", exact: true });
  await jump.click();
  if (capture) {
    await savedEditor.getByRole("combobox", { name: "Action", exact: true }).focus();
    await page.mouse.move(0, 0);
    await savedEditor.screenshot({ path: join(capture, "browser-widget-elements.png") });
  }
  await savedEditor.getByRole("button", { name: "Show all elements", exact: true }).click();
  if (capture) {
    await page.mouse.move(0, 0);
    await savedEditor.screenshot({ path: join(capture, "browser-widget-elements-all.png") });
  }
  const heading = savedEditor.getByRole("heading", { name: "Elements", exact: true });
  const actions = savedEditor.locator("#widget-editor-footer .dialog-actions");
  const body = savedEditor.locator("#widget-editor-content");
  const savedActionId = savedEditor.getByRole("group", { name: "Element 4", exact: true }).getByLabel("Action ID");
  const verifyJump = async () => {
    await body.evaluate((area) => { area.scrollTop = 0; });
    const headingBefore = await heading.boundingBox();
    const actionsBefore = await actions.boundingBox();
    await jump.click();
    assert(await body.evaluate((area) => area.scrollTop > 0));
    const focused = await savedActionId.boundingBox();
    assert.deepEqual(await heading.boundingBox(), headingBefore);
    assert.deepEqual(await actions.boundingBox(), actionsBefore);
    assert(focused.y >= headingBefore.y + headingBefore.height);
    assert(focused.y + focused.height <= actionsBefore.y);
    assert(await savedActionId.evaluate((input) => input === document.activeElement));
  };
  await verifyJump();
  if (capture) {
    await page.mouse.move(0, 0);
    await savedEditor.screenshot({ path: join(capture, "browser-widget-elements-scroll.png") });
  }
  await page.setViewportSize({ width: 320, height: 720 });
  await verifyJump();
  await savedEditor.getByRole("button", { name: "Appearance", exact: true }).click();
  const appearanceHeading = savedEditor.getByRole("heading", { name: "Appearance", exact: true });
  assert.equal(await appearanceHeading.getAttribute("data-icon"), "sun");
  await savedEditor.getByRole("button", { name: "Elements", exact: true }).click();
  assert.equal(await heading.getAttribute("data-icon"), "board");
  assert.equal(await body.evaluate((area) => area.scrollTop), 0);
  await savedEditor.getByRole("button", { name: "Back to Settings", exact: true }).click();
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "New widget" });
  await editor.getByLabel("Widget name").fill("Element example");
  await editor.getByLabel("Published status key").fill("ci.health");
  await editor.getByLabel("Open URL").fill("https://example.test/health");
  await editor.getByRole("button", { name: "Elements", exact: true }).click();
  const element = (number) => editor.getByRole("group", { name: "Element " + number, exact: true });
  const goTo = editor.getByRole("combobox", { name: "Go to element", exact: true });
  assert.equal(await goTo.count(), 0);

  const kinds = ["label", "status", "counter", "progress", "button"];
  for (const [index, kind] of kinds.entries()) {
    const add = editor.getByRole("button", { name: "Add " + kind, exact: true });
    assert.equal((await add.boundingBox()).height, 29);
    await add.press("Enter");
    assert.equal(await element(index + 1).getByLabel("Element type").inputValue(), kind);
  }
  await editor.getByRole("button", { name: "Show all elements", exact: true }).press("Enter");
  await element(1).getByLabel("Label text").fill("Service health");
  assert.equal(await element(3).getByLabel("Source ID").inputValue(), "main");
  assert.equal(await element(3).getByLabel("Field", { exact: true }).inputValue(), "count");
  assert.equal(await element(4).getByLabel("Maximum").inputValue(), "100");
  assert(await element(5).getByLabel("Action ID").inputValue());

  await goTo.selectOption({ label: "Element 4 · Progress" });
  assert((await goTo.boundingBox()).width >= 160);
  const target = await goTo.inputValue();
  const go = editor.getByRole("button", { name: "Go to selected element", exact: true });
  await go.press("Enter");
  const field = element(4).getByLabel("Field", { exact: true });
  assert(await field.evaluate((node) => node === document.activeElement));
  await field.fill("passed");
  await element(4).getByLabel("Field label").fill("Passing checks");
  const type = element(4).getByLabel("Element type");
  await type.selectOption("counter");
  assert.equal(await field.inputValue(), "passed");
  await type.selectOption("progress");
  assert.equal(await field.inputValue(), "passed");
  assert.equal(await element(4).getByLabel("Field label").inputValue(), "Passing checks");
  const actionId = element(5).getByLabel("Action ID", { exact: true });
  const originalAction = await actionId.inputValue();
  await actionId.clear();
  await element(5).getByLabel("Action", { exact: true }).selectOption({ label: "Open link" });
  assert.equal(await actionId.inputValue(), originalAction);
  await element(4).getByRole("button", { name: "Move up" }).press("Enter");
  assert.equal(await goTo.inputValue(), target);
  assert.equal(await goTo.locator("option:checked").textContent(), "Element 3 · Progress");
  await go.press("Enter");
  assert.equal(await element(3).getByLabel("Field", { exact: true }).inputValue(), "passed");
  await element(2).getByRole("button", { name: "Remove element" }).press("Enter");
  assert.equal(await goTo.inputValue(), target);
  assert.equal(await goTo.locator("option:checked").textContent(), "Element 2 · Progress");
  assert(await element(2).getByLabel("Field", { exact: true }).evaluate((node) => node === document.activeElement));

  await editor.getByRole("button", { name: "Save widget", exact: true }).press("Enter");
  await settings.getByText("Widget saved.", { exact: true }).waitFor();
  const { definition } = calls.find(({ request }) => request.action === "widget.create").request.widget;
  assert.deepEqual(definition.display.elements.map(({ kind }) => kind), ["label", "progress", "counter", "button"]);
  assert.equal(definition.display.elements[1].field, "passed");
  assert.equal(definition.display.elements[3].action, definition.actions[0].id);
});

test("widget Appearance keeps the common control face and stacks compact fields", async (t) => {
  const { page } = await start(t, userWorkspace, (page) => page.emulateMedia({ colorScheme: "dark" }),
    { ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.setViewportSize({ width: 900, height: 720 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "New widget" });
  await editor.getByRole("button", { name: "Appearance", exact: true }).click();
  const footer = editor.locator("#widget-editor-footer");
  const icon = editor.getByRole("textbox", { name: "Icon", exact: true });
  const widthField = editor.getByRole("spinbutton", { name: "Width (px)" });
  const choices = editor.getByRole("radio");
  const faceHeights = () => choices.evaluateAll((inputs) =>
    inputs.map((input) => input.nextElementSibling.getBoundingClientRect().height));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  for (const [width, height, size] of [[320, 640, "compact"], [900, 720, "wide"]]) {
    await page.setViewportSize({ width, height });
    if (capture) {
      await page.mouse.move(0, 0);
      await page.screenshot({ path: join(capture, `browser-appearance-${size}.png`) });
    }
    assert.deepEqual(await faceHeights(), Array(12).fill(29));
    const [iconBounds, widthBounds] = await Promise.all([icon.boundingBox(), widthField.boundingBox()]);
    if (size === "compact") assert(iconBounds.y + iconBounds.height < widthBounds.y);
    else assert.equal(iconBounds.y, widthBounds.y);
    assert(widthBounds.y + widthBounds.height <= (await footer.boundingBox()).y);
  }
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  await page.setViewportSize({ width: 320, height: 640 });
  assert.deepEqual(await faceHeights(), Array(12).fill(29));
  assert(await choices.evaluateAll((inputs) =>
    inputs.every((input) => input.getBoundingClientRect().height >= 44)));
});

test("widget Definition edits common sources and Appearance previews locally", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.widgets = [{
      id: "worktree", name: "Worktree", pinned: true,
      definition: { display: { style: "badge", appearance: { accent: "#88B8FF", status: "light" } } },
    }];
  }, { deviceScaleFactor: 1.5, ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 350, height: 780 });
  await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.setViewportSize({ width: 816, height: 568 });
    await settings.getByRole("button", { name: "Worktree", exact: true }).click();
    await settings.getByRole("button", { name: "Edit widget", exact: true }).click();
    const savedEditor = page.getByRole("dialog", { name: "Edit widget" });
    await savedEditor.getByRole("button", { name: "Appearance", exact: true }).click();
    await savedEditor.getByRole("region", { name: "Appearance preview" })
      .getByText("Worktree", { exact: true }).waitFor();
    await savedEditor.screenshot({ path: join(capture, "browser-widget-appearance.png") });
    await savedEditor.getByRole("button", { name: "Back to Settings", exact: true }).click();
    await page.setViewportSize({ width: 350, height: 780 });
  }
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "New widget" });
  const save = editor.getByRole("button", { name: "Save widget" });
  assert(await save.evaluate((node) => {
    const rect = node.getBoundingClientRect();
    return document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2) === node;
  }));
  assert(await editor.evaluate((dialog) => dialog.scrollWidth <= dialog.clientWidth + 1));
  await editor.getByLabel("Widget name").fill("Project checks");
  await editor.getByLabel("Executable", { exact: true }).fill("cargo");
  await editor.getByLabel("Arguments (JSON)", { exact: true }).fill('["test","two words",""]');
  await editor.getByLabel("Refresh seconds").fill("120");
  await editor.getByLabel("Output", { exact: true }).selectOption("json");
  await editor.getByLabel("Bar fields").fill("main:json.result");
  await editor.getByLabel("Open URL").fill("https://example.test/checks");
  await editor.getByLabel("On click").selectOption({ label: "Open link" });
  await editor.getByRole("button", { name: "Appearance", exact: true }).click();
  const style = editor.getByRole("group", { name: "Style", exact: true });
  const density = editor.getByRole("group", { name: "Density", exact: true });
  const surface = editor.getByRole("group", { name: "Surface", exact: true });
  const status = editor.getByRole("group", { name: "Status display", exact: true });
  for (const group of [style, density, surface, status]) {
    assert.equal(await group.getByRole("radio").count(), 3);
  }
  await style.getByRole("radio", { name: "Badge", exact: true }).focus();
  await page.keyboard.press("ArrowRight");
  const buttonStyle = style.getByRole("radio", { name: "Button", exact: true });
  assert(await buttonStyle.isChecked());
  assert(await buttonStyle.evaluate((input) => {
    const style = getComputedStyle(input.nextElementSibling);
    return input === document.activeElement && style.outlineStyle === "none" && style.boxShadow.includes("0px -2px");
  }));
  await page.keyboard.press("Tab");
  assert(await density.getByRole("radio", { name: "Standard", exact: true })
    .evaluate((radio) => document.activeElement === radio));
  await surface.getByRole("radio", { name: "Outline", exact: true }).check();
  const sample = editor.getByRole("region", { name: "Appearance preview" });
  await sample.getByText("Project checks", { exact: true }).waitFor();
  assert.equal(await sample.locator("article").getAttribute("data-surface"), "outline");
  assert.equal(await sample.locator("article").evaluate((node) => getComputedStyle(node).outlineWidth), "1px");
  assert(!calls.some(({ request }) => request.action === "widget.preview"));
  await editor.getByRole("button", { name: "Elements", exact: true }).click();
  const add = editor.getByRole("button", { name: "Add label" });
  await add.click();
  await editor.getByLabel("Label text").fill("First");
  await add.click();
  const second = editor.getByRole("group", { name: "Element 2" });
  await second.getByLabel("Label text").fill("Second");
  await second.getByRole("button", { name: "Move up" }).press("Enter");
  const first = editor.getByRole("group", { name: "Element 1" });
  assert.equal(await first.getByLabel("Label text").inputValue(), "Second");
  assert(await first.getByRole("button", { name: "Move down" }).evaluate((node) => node === document.activeElement));
  await editor.getByRole("button", { name: "Save widget" }).click();
  await settings.getByRole("heading", { name: "Project checks", exact: true }).waitFor();
  const { definition } = calls.find(({ request }) => request.action === "widget.create").request.widget;
  assert.deepEqual(definition.sources, [{
    id: "main", kind: "command", command: { argv: ["cargo", "test", "two words", ""] },
    refresh: { interval_seconds: 120 }, output: { kind: "json" },
  }]);
  assert.deepEqual(definition.display.summary, [{ source: "main", field: "json.result" }]);
  assert.equal(definition.display.primary_action, definition.actions[0].id);
  assert.equal(definition.actions[0].url, "https://example.test/checks");
  assert.equal(definition.display.appearance.surface, "outline");
});

test("the widget Definition editor can review a library template before saving", async (t) => {
  const definition = {
    sources: [{ id: "health", kind: "published", key: "ci.health" }],
    rules: [], actions: [],
    display: { style: "led", elements: [{ kind: "label", text: "Build status" }] },
  };
  const reviewed = { id: "health-template", name: "Team health", definition };
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const { page, calls, state } = await start(t, userWorkspace, (_, state) => {
    state.library.templates = [reviewed];
  });
  await page.setViewportSize({ width: 320, height: 720 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "New widget" });
  const template = editor.getByRole("combobox", { name: "Template", exact: true });
  const load = editor.getByRole("button", { name: "Load template", exact: true });
  const id = await editor.getByLabel("Widget ID").inputValue();
  const name = editor.getByLabel("Widget name");
  await name.fill("My draft");
  await editor.getByLabel("Pin to workspace").check();
  await template.selectOption("health-template");
  assert.equal(await name.inputValue(), "My draft");
  assert.equal((await load.boundingBox()).height, 29);
  let previewPending = false;
  await page.route("**/api/v2/actions/widget.preview", async (route) => {
    previewPending = true;
    await held;
    await route.abort();
  }, { times: 1 });
  await editor.getByRole("button", { name: "Preview widget", exact: true }).press("Enter");
  await poll(() => previewPending);
  await load.press("Enter");
  release();
  await page.waitForFunction(() => !document.getElementById("widget-editor").dataset.busy);
  assert.equal(await editor.getByRole("status").innerText(), "Template loaded. Review the draft before saving.");
  assert.equal(await name.inputValue(), "Team health");
  assert.equal(await editor.getByLabel("Published status key").inputValue(), "ci.health");
  assert.equal(await editor.getByLabel("Widget ID").inputValue(), id);
  assert(await editor.getByLabel("Pin to workspace").isChecked());
  assert.equal(calls.filter(({ request }) => ["settings.update", "widget.create", "widget.template.update"].includes(request.action)).length, 0);
  await editor.getByRole("button", { name: "Appearance", exact: true }).click();
  assert(await editor.getByRole("radio", { name: "LED", exact: true }).isChecked());
  await editor.getByRole("button", { name: "Definition", exact: true }).click();
  await name.fill("Pinned team status");
  state.library = { revision: state.library.revision + 1, templates: [
    { ...reviewed, definition: { ...definition, sources: [{ id: "new", kind: "published", key: "unreviewed" }] } },
  ] };
  await editor.getByRole("button", { name: "Save widget", exact: true }).press("Enter");
  await settings.getByText("Widget saved.", { exact: true }).waitFor();
  const request = calls.find(({ request }) => request.action === "settings.update").request;
  assert.equal(request.scope, "widgets");
  assert.deepEqual(request.document.templates, [reviewed]);
  assert.deepEqual(request.document.widgets, [
    { id, name: "Pinned team status", pinned: true, template: "health-template" },
  ]);
});

test("loading another widget template during Save preserves the newer draft", async (t) => {
  const sources = (key) => [{ id: "status", kind: "published", key }];
  const first = { id: "first-template", name: "First template", definition: { sources: sources("ci.first") } };
  const second = { id: "second-template", name: "Second template", definition: { sources: sources("ci.second") } };
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const { page, state, calls } = await start(t, userWorkspace, (_, state) => {
    state.library.templates = [first, second];
    state.beforeActionReply = (data) => data.action === "settings.update" &&
      data.document.widgets[0]?.template === first.id ? held : undefined;
  });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const editor = page.locator("#widget-editor");
  const template = editor.getByRole("combobox", { name: "Template", exact: true });
  const load = editor.getByRole("button", { name: "Load template", exact: true });
  const save = editor.getByRole("button", { name: "Save widget", exact: true });
  const writes = () => calls.filter(({ request }) => request.action === "settings.update").map(({ request }) => request);
  await template.selectOption(first.id);
  await load.press("Enter");
  await save.press("Enter");
  await poll(() => writes().length === 1);
  await template.selectOption(second.id);
  await load.press("Enter");
  await editor.getByLabel("Published status key").fill("ci.custom");
  release();
  await editor.getByText("Widget saved. Your newer edits are still in this draft.", { exact: true }).waitFor();
  assert.equal(await editor.getByLabel("Widget name").inputValue(), second.name);
  await save.press("Enter");
  await settings.getByText("Widget saved.", { exact: true }).waitFor();
  assert.deepEqual(writes().map(({ scope, revision }) => [scope, revision]), [["widgets", 3], ["widgets", 4]]);
  assert.deepEqual(state.settings.document.templates, [first, second]);
  assert.equal(state.settings.document.widgets.length, 1);
  const [widget] = state.settings.document.widgets;
  assert.equal(widget.template, second.id);
  assert.deepEqual(widget.definition.sources, sources("ci.custom"));
});

test("Save as template copies the widget draft and retains it through a library conflict", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const existing = { id: "shared", name: "Shared template", definition: { display: {} } };
  const { page, state, calls } = await start(t, userWorkspace, (_, state) => {
    state.library.templates = [existing];
    state.beforeActionReply = (data) => data.action === "widget.template.update" ? held : undefined;
  });
  await page.setViewportSize({ width: 320, height: 720 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "New widget" });
  const button = editor.getByRole("button", { name: "Save as template", exact: true });
  const status = editor.getByRole("status");
  const template = editor.getByRole("combobox", { name: "Template", exact: true });
  await template.locator('option[value="shared"]').waitFor({ state: "attached" });
  assert.equal((await button.boundingBox()).height, 29);
  await button.press("Enter");
  assert(!calls.some(({ request }) => request.action === "widget.template.update"));

  const name = editor.getByLabel("Widget name");
  await name.fill("Reviewed draft");
  await editor.getByLabel("Published status key").fill("ci.health");
  await editor.getByLabel("Pin to workspace").check();
  await editor.getByRole("button", { name: "Advanced", exact: true }).click();
  const id = editor.getByLabel("Widget ID");
  await id.fill("");
  await editor.getByRole("button", { name: "Definition", exact: true }).click();

  const concurrent = { id: "concurrent", name: "New from another window", definition: { display: {} } };
  state.library = { revision: 3, templates: [existing, concurrent] };
  await page.route("**/api/v2/actions/widget.template.update", async (route) => {
    assert.equal(route.request().postDataJSON().request.revision, 2);
    await route.fulfill({ json: { cursor: fixture.cursor, result: rpc("WidgetLibraryConflict", state.library) } });
  }, { times: 1 });
  await button.press("Enter");
  await status.getByText("Template library changed", { exact: false }).waitFor();
  assert.equal(await name.inputValue(), "Reviewed draft");
  assert(await button.evaluate((node) => node === document.activeElement));
  assert.equal(await template.inputValue(), "");

  await button.press("Enter");
  await poll(() => calls.some(({ request }) => request.action === "widget.template.update"));
  await name.fill("Later edit");
  release();
  await status.getByText("Template saved.", { exact: true }).waitFor();
  assert(await editor.isVisible());
  assert.equal(await name.inputValue(), "Later edit");
  assert(await name.evaluate((node) => node === document.activeElement));
  assert.equal(await id.inputValue(), "");
  assert.equal(await template.inputValue(), "");
  assert(await editor.getByLabel("Pin to workspace").isChecked());
  const writes = calls.filter(({ request }) => /^(settings.update|widget.create|widget.update|widget.template.update)$/.test(request.action));
  assert.equal(writes.length, 1);
  const { revision, templates } = writes[0].request;
  assert.equal(revision, 3);
  assert.deepEqual(templates.slice(0, 2), [existing, concurrent]);
  const saved = templates[2];
  assert(/^template-[a-f0-9-]+$/.test(saved.id));
  assert.equal(saved.name, "Reviewed draft");
  assert.deepEqual(saved.definition.sources, [{ id: "main", kind: "published", key: "ci.health" }]);
  assert.deepEqual(Object.keys(saved).sort(), ["definition", "id", "name"]);
  assert.deepEqual(state.settings.document.widgets, []);
});

test("Save as template retries against the current library after reconnect", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const { page, state, calls } = await start(t);
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "New widget" });
  const button = editor.getByRole("button", { name: "Save as template", exact: true });
  const name = editor.getByLabel("Widget name");
  await name.fill("Keep my draft");
  let pending = false;
  await page.route("**/api/v2/actions/widget.template.update", async (route) => {
    const { request } = route.request().postDataJSON();
    assert.equal(request.revision, 2);
    pending = true;
    await held;
    await route.fulfill({ json: {
      cursor: fixture.cursor, result: rpc("WidgetLibrary", { revision: 3, templates: request.templates }),
    } });
  }, { times: 1 });
  await button.press("Enter");
  await poll(() => pending);
  const current = { id: "current", name: "Current library template", definition: { display: {} } };
  state.daemonCursor = { ...fixture.cursor, epoch: "77777777-7777-4777-8777-777777777777" };
  state.library = { revision: 1, templates: [current] };
  await page.evaluate(() => refreshAll());
  release();
  await editor.getByRole("status").getByText("The daemon reconnected.", { exact: false }).waitFor();
  assert.equal(await name.inputValue(), "Keep my draft");
  await button.press("Enter");
  await editor.getByRole("status").getByText("Template saved.", { exact: true }).waitFor();
  const { request } = calls.find(({ request }) => request.action === "widget.template.update");
  assert.equal(request.revision, 1);
  assert.deepEqual(request.templates.map(({ name }) => name), [current.name, "Keep my draft"]);
});

test("widget Advanced applies or discards complete JSON without losing the existing fields", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (page, state) => {
    state.settings.document.widgets = [{ id: "saved-health", name: "Saved health", pinned: false }];
    return page.emulateMedia({ colorScheme: "dark" });
  },
    { ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.setViewportSize({ width: 320, height: 640 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "New widget" });
  await editor.getByLabel("Widget name").fill("Advanced health");
  await editor.getByLabel("Published status key").fill("ci.health");
  await editor.getByLabel("Pin to workspace").check();
  await editor.getByRole("button", { name: "Advanced", exact: true }).press("Enter");
  await editor.getByLabel("Widget ID").fill("advanced-health");
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  const sourceEditor = editor.getByLabel("Sources (JSON)", { exact: true });
  assert.equal((await sourceEditor.boundingBox()).height, 82);
  if (capture) {
    await page.mouse.move(0, 0);
    await page.screenshot({ path: join(capture, "browser-advanced-compact.png") });
    await page.setViewportSize({ width: 900, height: 720 });
    await page.screenshot({ path: join(capture, "browser-advanced-wide.png") });
    await page.setViewportSize({ width: 320, height: 640 });
  }
  const openJson = editor.getByRole("button", { name: "Edit full definition", exact: true });
  await openJson.press("Enter");
  const json = editor.getByRole("textbox", { name: "Widget definition (JSON)", exact: true });
  const apply = editor.getByRole("button", { name: "Apply draft", exact: true });
  const discard = editor.getByRole("button", { name: "Discard JSON edits", exact: true });
  const save = editor.getByRole("button", { name: "Save widget", exact: true });
  assert(await json.evaluate((node) => node === document.activeElement));
  assert.deepEqual(await json.evaluate((node) => [node.selectionStart, node.scrollTop, node.scrollLeft]), [0, 0, 0]);
  assert.equal((await apply.boundingBox()).height, 29);
  const [applyBounds, discardBounds] = await Promise.all([apply.boundingBox(), discard.boundingBox()]);
  assert(Math.abs(applyBounds.y - discardBounds.y) <= 1);
  if (capture) {
    await page.mouse.move(0, 0);
    await page.screenshot({ path: join(capture, "browser-json-compact.png") });
    await page.setViewportSize({ width: 900, height: 720 });
    await page.screenshot({ path: join(capture, "browser-json-wide.png") });
    await page.setViewportSize({ width: 320, height: 640 });
  }
  const footer = editor.locator("#widget-editor-footer");
  assert.equal(await footer.getByRole("button", { name: "Apply draft", exact: true }).count(), 1);
  const saveBounds = await save.boundingBox();
  assert(saveBounds.y - applyBounds.y >= 29 && saveBounds.y - applyBounds.y <= 40);
  await json.evaluate((node) => { node.scrollTop = node.scrollHeight; });
  assert.deepEqual(await apply.boundingBox(), applyBounds);
  const original = JSON.parse(await json.inputValue());
  assert.equal(original.sources[0].key, "ci.health");
  await page.setViewportSize({ width: 320, height: 360 });
  await json.fill("{ invalid");
  await apply.press("Enter");
  assert.equal(await json.inputValue(), "{ invalid");
  assert(await json.evaluate((node) => node === document.activeElement));
  assert(await json.evaluate((node) => {
    const rect = node.getBoundingClientRect();
    return rect.top < innerHeight && rect.bottom > 0 && node.closest("dialog").scrollWidth <= node.closest("dialog").clientWidth + 1;
  }));
  await page.setViewportSize({ width: 320, height: 720 });
  await editor.getByRole("button", { name: "Appearance", exact: true }).press("Enter");
  assert(await json.isVisible());
  await save.press("Enter");
  await editor.getByRole("button", { name: "Preview widget", exact: true }).press("Enter");
  assert(!calls.some(({ request }) => ["widget.create", "widget.preview"].includes(request.action)));
  await json.press("Escape");
  assert(await json.isVisible());
  assert.equal(await json.inputValue(), "{ invalid");
  await json.fill('{"display":{"elements":[null]}}');
  await apply.press("Enter");
  await editor.getByRole("status").getByText("Elements must be a JSON array of objects.").waitFor();
  assert.equal(await json.getAttribute("aria-invalid"), "true");
  await discard.press("Enter");
  assert(await openJson.isVisible());
  await openJson.press("Enter");
  assert.deepEqual(JSON.parse(await json.inputValue()), original);

  const changed = {
    ...original,
    display: { ...original.display, elements: [{ kind: "progress", source: "main", field: "count", max: "REPLACE_MAX" }] },
  };
  await json.fill(JSON.stringify(changed).replace('"REPLACE_MAX"', "9007199254740993"));
  await apply.press("Enter");
  assert.equal(await editor.getByLabel("Widget ID").inputValue(), "advanced-health");
  await editor.getByLabel("Widget ID").fill("saved-health");
  await save.press("Enter");
  await editor.getByRole("status").getByText("A widget with that ID already exists.").waitFor();
  assert(!calls.some(({ request }) => ["widget.create", "widget.update"].includes(request.action)));
  await editor.getByLabel("Widget ID").fill("advanced-health");
  await editor.getByRole("button", { name: "Elements", exact: true }).press("Enter");
  assert.equal(await editor.getByLabel("Maximum").inputValue(), "9007199254740993");
  await editor.getByLabel("Maximum").fill("75");
  await editor.getByRole("button", { name: "Save widget", exact: true }).press("Enter");
  await settings.getByText("Widget saved.", { exact: true }).waitFor();
  const { widget, revision } = calls.find(({ request }) => request.action === "widget.create").request;
  assert.equal(revision, 3);
  assert.equal(widget.id, "advanced-health");
  assert.equal(widget.name, "Advanced health");
  assert.equal(widget.pinned, true);
  assert.equal(widget.definition.display.elements[0].max, 75);
});

test("widget Advanced validation reveals the invalid field and keeps its text", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (page) => page.emulateMedia({ colorScheme: "dark" }),
    { ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.setViewportSize({ width: 320, height: 640 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "New widget" });
  await editor.getByLabel("Widget name").fill("Health");
  await editor.getByRole("button", { name: "Advanced", exact: true }).press("Enter");
  const actions = editor.getByLabel("Actions (JSON)", { exact: true });
  const openJson = editor.getByRole("button", { name: "Edit full definition", exact: true });
  const preview = editor.getByRole("button", { name: "Preview widget", exact: true });
  const save = editor.getByRole("button", { name: "Save widget", exact: true });
  const status = editor.getByRole("status");
  const error = "Actions must be a JSON array of objects.";
  await actions.fill("[null]");
  await openJson.press("Enter");
  await status.getByText(error, { exact: true }).waitFor();
  assert.equal(await actions.inputValue(), "[null]");
  assert.equal(await actions.getAttribute("aria-invalid"), "true");
  assert(await actions.evaluate((node) => node === document.activeElement));

  await actions.fill("[{");
  assert.equal(await actions.getAttribute("aria-invalid"), null);
  await editor.getByRole("button", { name: "Appearance", exact: true }).press("Enter");
  assert(await editor.getByRole("heading", { name: "Appearance", exact: true }).isVisible());
  await preview.press("Enter");
  await status.getByText(error, { exact: true }).waitFor();
  assert(await editor.getByRole("heading", { name: "Advanced", exact: true }).isVisible());
  assert(await actions.evaluate((node) => node === document.activeElement));
  assert.equal(await actions.inputValue(), "[{");
  assert(await actions.evaluate((node) => {
    const field = node.closest(".widget-json-field").getBoundingClientRect();
    const content = node.closest("#widget-editor-content").getBoundingClientRect();
    return field.top >= content.top - 1 && field.bottom <= content.bottom + 1;
  }));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.mouse.move(0, 0);
    await page.screenshot({ path: join(capture, "browser-advanced-invalid.png") });
  }
  await page.setViewportSize({ width: 320, height: 360 });
  await save.press("Enter");
  await status.getByText(error, { exact: true }).waitFor();
  assert(await actions.evaluate((node) => {
    const rect = node.getBoundingClientRect();
    return node === document.activeElement && rect.bottom > 0 && rect.top < innerHeight;
  }));
  assert(!calls.some(({ request }) => ["widget.preview", "widget.create"].includes(request.action)));
  await actions.fill("[]");
  assert.equal(await actions.getAttribute("aria-invalid"), null);
  await save.press("Enter");
  await settings.getByText("Widget saved.", { exact: true }).waitFor();
  assert.deepEqual(calls.find(({ request }) => request.action === "widget.create").request.widget.definition.actions, []);
});

test("widget selector validation reveals the invalid Definition input from Appearance", async (t) => {
  const { page, calls } = await start(t);
  await page.setViewportSize({ width: 320, height: 560 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).press("Enter");
  const settings = page.getByRole("dialog", { name: "Workspace settings", exact: true });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).press("Enter");
  await settings.getByRole("button", { name: "New widget", exact: true }).press("Enter");
  const editor = page.getByRole("dialog", { name: "New widget", exact: true });
  await editor.getByLabel("Widget name", { exact: true }).fill("Build health");
  const definition = editor.getByRole("button", { name: "Definition", exact: true });
  const appearance = editor.getByRole("button", { name: "Appearance", exact: true });
  const advanced = editor.getByRole("button", { name: "Advanced", exact: true });
  for (const [label, value] of [["Bar fields", "main:count"], ["Detail fields", "main:summary"]]) {
    await definition.press("Enter");
    const field = editor.getByLabel(label, { exact: true });
    await field.fill("missing-field");
    await appearance.press("Enter");
    assert.equal(await field.isVisible(), false);
    await advanced.press("Enter");
    await editor.getByRole("status").getByText(/comma-separated source:field selectors/i).waitFor();
    assert.equal(await definition.getAttribute("aria-current"), "true");
    assert.equal(await field.getAttribute("aria-invalid"), "true");
    assert.equal(await field.getAttribute("aria-errormessage"), "widget-editor-status");
    assert.equal(await field.inputValue(), "missing-field");
    assert(await field.evaluate((node) => node === document.activeElement));
    await field.fill(value);
    assert.equal(await field.getAttribute("aria-invalid"), null);
    await advanced.press("Enter");
    assert.equal(await advanced.getAttribute("aria-current"), "true");
  }
  assert(!calls.some(({ request }) => request.action === "widget.create"));
});

test("widget Definition retains advanced source metadata and compound definitions", async (t) => {
  const command = {
    id: "cargo", kind: "command", command: { argv: ["cargo", "check", "one two", ""], env: ["RUST_LOG"], timeout_seconds: 30 },
    refresh: { interval_seconds: 60, on_runner_completion: true }, output: { kind: "text", contains: "Finished" },
  };
  const display = { summary: [{ source: "cargo", field: "stdout", label: "Compiler output" }] };
  const compound = {
    sources: [command, { id: "result", kind: "published", key: "external.result" }],
    actions: [{ id: "open", kind: "open_url", label: "Open report", url: "https://example.test/" }],
    rules: [], display: { ...display, primary_action: "open" },
  };
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.widgets = [
      { id: "simple", name: "Single command", pinned: false, definition: { ...compound, sources: [command] } },
      { id: "compound", name: "Compound sources", pinned: false, definition: compound },
    ];
  });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  const edit = async (name) => {
    await settings.getByRole("group", { name: "Choose widget" }).getByRole("button", { name, exact: true }).click();
    await settings.locator("article").filter({ has: page.getByRole("heading", { name, exact: true }) })
      .getByRole("button", { name: "Edit widget" }).click();
  };
  const editor = page.getByRole("dialog", { name: "Edit widget" });
  await edit("Single command");
  await editor.getByLabel("Refresh seconds").fill("90");
  await editor.getByLabel("Bar fields").fill("cargo:stdout, cargo:exit_code");
  await editor.getByRole("button", { name: "Save widget" }).click();
  await editor.waitFor({ state: "hidden" });
  assert.deepEqual(calls.find(({ request }) => request.action === "widget.update").request.widget.definition.sources,
    [{ ...command, refresh: { ...command.refresh, interval_seconds: 90 } }]);
  assert.deepEqual(calls.find(({ request }) => request.action === "widget.update").request.widget.definition.display.summary,
    [...display.summary, { source: "cargo", field: "exit_code" }]);
  await edit("Compound sources");
  assert(!await editor.getByLabel("Executable", { exact: true }).isVisible());
  await editor.getByRole("button", { name: "Advanced", exact: true }).click();
  assert.deepEqual(JSON.parse(await editor.getByLabel("Sources (JSON)").inputValue()), compound.sources);
  await editor.getByRole("button", { name: "Definition", exact: true }).click();
  await editor.getByLabel("Widget name").fill("Compound tools");
  await editor.getByRole("button", { name: "Save widget" }).click();
  await settings.getByRole("heading", { name: "Compound tools", exact: true }).waitFor();
  const { definition } = calls.find(({ request }) => request.action === "widget.update" && request.widget.id === "compound").request.widget;
  assert.deepEqual(definition.sources, compound.sources);
  assert.deepEqual(definition.actions, compound.actions);
  assert.deepEqual(definition.display.summary, display.summary);
  assert.equal(definition.display.primary_action, "open");
});

test("settings preserve a stale draft and widget preview and create use the reviewed revision", async (t) => {
  const { page, calls, state } = await start(t);
  state.settingsConflict = true;
  await page.getByRole("heading", { name: userWorkspace.name }).waitFor();
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByLabel("Workspace name").fill("My draft");
  await settings.getByRole("button", { name: "Save shared settings" }).click();
  await settings.getByText(/changed since you opened settings/i).waitFor();
  assert.equal(await settings.getByLabel("Workspace name").inputValue(), "My draft");
  await settings.getByRole("button", { name: "Load current settings" }).click();
  assert.equal(await settings.getByLabel("Workspace name").inputValue(), "Changed in another client");
  await settings.getByLabel("Workspace name").fill("Reviewed name");
  await settings.getByRole("button", { name: "Save shared settings" }).click();
  await settings.getByText("Shared settings saved.").waitFor();
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "New widget" }).click();
  const editor = page.getByRole("dialog", { name: "New widget" });
  assert(await editor.getByLabel("Widget name").evaluate((node) => node === document.activeElement));
  await editor.getByLabel("Widget name").fill("Build health");
  await editor.getByRole("button", { name: "Appearance", exact: true }).click();
  await editor.getByLabel("Accent (#RRGGBB)").fill("invalid");
  await editor.getByRole("button", { name: "Elements", exact: true }).click();
  await editor.getByRole("button", { name: "Save widget" }).click();
  assert(await editor.getByLabel("Accent (#RRGGBB)").evaluate((node) => node === document.activeElement));
  await editor.getByLabel("Accent (#RRGGBB)").clear();
  await editor.getByRole("button", { name: "Elements", exact: true }).click();
  await editor.getByRole("button", { name: "Add label" }).click();
  await editor.getByLabel("Label text").fill("Checks");
  await editor.getByRole("button", { name: "Preview widget" }).click();
  await editor.getByText(/Checks passing/).waitFor();
  await editor.getByRole("button", { name: "Save widget" }).click();
  await settings.getByRole("heading", { name: "Build health" }).waitFor();
  const mutation = calls.find(({ request }) => request.action === "widget.create");
  assert.equal(mutation.request.revision, 5);
  assert.deepEqual(mutation.request.widget.definition.display.elements, [{ kind: "label", text: "Checks" }]);
  assert.match(mutation.request_id, uuid);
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
  assert.equal(await rail.getByRole("button", { name: "Custom widgets" }).getAttribute("aria-current"), "true");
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
  assert.equal(previewButton.y, exportButton.y);
  assert.equal(previewButton.width, exportButton.width);
  assert.deepEqual(calls.find(({ request }) => request.action === "sharing.repo_status").request,
    { action: "sharing.repo_status", workspace_id: fixture.workspace });
  const contents = 'version = 1\nname = "Imported project"\n';
  await sharing.locator("#sharing-file").setInputFiles({
    name: "shared.toml", mimeType: "application/toml", buffer: Buffer.from("\ufeff" + contents),
  });
  await sharing.getByText("shared.toml", { exact: true }).waitFor();
  const screenshot = screenshotPath("browser-sharing-file.png");
  if (screenshot) await sharing.screenshot({ path: screenshot });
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

async function assertResponsiveBoardFields(page, form, names, fullRows = []) {
  const readFields = () => Promise.all(names.map((name) =>
    form.getByLabel(name, { exact: true }).evaluate((field) => ({
      label: field.labels[0].getBoundingClientRect().toJSON(),
      value: field.getBoundingClientRect().toJSON(),
    }))));
  for (const { label, value } of await readFields()) {
    assert.equal(label.x, value.x);
    assert(label.bottom <= value.top, "compact forms stack labels above their fields");
  }

  const original = page.viewportSize();
  await page.setViewportSize({ width: 1100, height: 800 });
  try {
    const rows = await readFields();
    for (const { label, value } of rows) {
      assert.equal(label.x, rows[0].label.x);
      assert.equal(value.x, rows[0].value.x);
      assert(label.right < value.x, "wide forms put the caption to the left of the field");
    }
    const fields = await form.locator("#board-operation-fields").boundingBox();
    for (const row of fullRows) {
      const area = await row.boundingBox();
      assert.equal(area.x, fields.x);
      assert.equal(area.width, fields.width);
    }
  } finally {
    await page.setViewportSize(original);
  }
}

test("Agent Board makes approval explicit and lets the selected participant claim and finish", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, calls, state } = await start(t, workspace);
  await page.emulateMedia({ colorScheme: "dark" });
  state.board.participants = [
    { name: "lead", pane: fixture.pane, online: true },
    { name: "worker", pane: secondPane, online: true },
  ];
  state.board.orchestrator = "lead";
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  for (const [label, icon] of [["Tasks", "tasks"], ["Participants", "participants"], ["Inbox", "inbox"], ["Activity", "activity"]]) {
    const tab = board.getByRole("button", { name: label, exact: true });
    const mask = await tab.evaluate((node) => getComputedStyle(node, "::before").maskImage);
    assert(mask.includes(`/workbench-icons/${icon}.svg`));
  }
  const details = board.getByRole("region", { name: "Task details", exact: true });
  for (const goal of ["First proposed", "Run the fixture"]) {
    await board.getByRole("button", { name: "Propose task", exact: true }).click();
    const dispatch = board.getByRole("region", { name: "Propose task", exact: true });
    const recipient = dispatch.getByLabel("Recipient", { exact: true });
    await page.keyboard.press("Tab");
    assert(await recipient.evaluate((node) => {
      const probe = document.createElement("span");
      probe.style.color = "var(--focus)";
      node.after(probe);
      const focusInk = getComputedStyle(probe).color;
      probe.remove();
      const style = getComputedStyle(node);
      return document.activeElement === node && node.matches(":focus-visible") &&
        style.outlineStyle === "none" && style.boxShadow === focusInk + " 0px -2px 0px 0px inset" &&
        node.getBoundingClientRect().height === 34;
    }), "the Recipient select uses the shared field height and visible keyboard focus");
    if (goal === "First proposed") {
      const touch = await page.context().newCDPSession(page);
      await touch.send("Emulation.setTouchEmulationEnabled", { enabled: true });
      assert.equal((await recipient.boundingBox()).height, 44);
      await touch.send("Emulation.setTouchEmulationEnabled", { enabled: false });
    }
    await recipient.selectOption("worker");
    for (const label of ["Goal", "Done when"]) {
      const field = dispatch.getByLabel(label, { exact: true });
      assert(await field.evaluate((node) =>
        node instanceof HTMLTextAreaElement && node.rows === 2 &&
        node.required && getComputedStyle(node).resize === "vertical"));
      await field.fill("First line");
      await field.press("End");
      await field.press("Enter");
      await field.press("X");
      assert.equal(await field.inputValue(), "First line\nX");
    }
    await dispatch.getByLabel("Goal").fill(goal);
    await dispatch.getByLabel("Done when").fill("Output is green");
    await dispatch.getByLabel(/Artifact references/).fill("test-report.txt");
    await dispatch.getByRole("button", { name: "Propose task", exact: true }).click();
    await dispatch.waitFor({ state: "hidden" });
  }
  for (const goal of ["Run the fixture", "First proposed"]) {
    await reviewTask(page, board, goal).click();
    await details.getByText("Output is green", { exact: true }).waitFor();
    await details.getByText("test-report.txt", { exact: true }).waitFor();
    const approve = details.getByRole("button", { name: "Approve task", exact: true });
    const approvalChrome = await approve.evaluate((node) => {
      const style = getComputedStyle(node);
      return {
        height: node.getBoundingClientRect().height,
        border: style.borderTopColor,
        fill: style.backgroundColor,
      };
    });
    assert.equal(approvalChrome.height, 29);
    for (const [label, icon] of [["Approve task", "check"], ["Reject task", "close"], ["Cancel task", "close"]]) {
      const action = details.getByRole("button", { name: label, exact: true });
      assert.equal(await action.getAttribute("data-icon"), icon);
    }
    assert.equal(approvalChrome.border, "rgba(0, 0, 0, 0)");
    assert.equal(approvalChrome.fill, "rgba(0, 0, 0, 0)");
    await details.getByRole("heading", { name: goal, exact: true }).focus();
    await page.keyboard.press("Tab");
    assert(await approve.evaluate((node) => node.matches(":focus-visible")
      && getComputedStyle(node).textDecorationLine === "underline"));
    await approve.press("Enter");
    await details.waitFor({ state: "hidden" });
  }
  await board.getByText("Task approved.", { exact: true }).waitFor();
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    const viewport = page.viewportSize();
    await page.setViewportSize({ width: 1440, height: 800 });
    await board.screenshot({ path: join(capture, "browser-agent-board-task-approved.png") });
    if (viewport) await page.setViewportSize(viewport);
  }
  assert(!calls.some(({ request }) => request.action === "agent.claim"));
  await board.getByRole("button", { name: "Claim next · worker", exact: true }).click();
  await board.getByText("Claimed Run the fixture.", { exact: true }).waitFor();
  const reportResult = details.getByRole("button", { name: "Report result", exact: true });
  assert.equal(await reportResult.getAttribute("data-icon"), "output");
  const cancel = details.getByRole("button", { name: "Cancel task", exact: true });
  assert.equal((await reportResult.boundingBox()).width, (await cancel.boundingBox()).width);
  assert((await reportResult.boundingBox()).y < (await cancel.boundingBox()).y);
  await reportResult.click();
  const finish = board.getByRole("region", { name: "Report result", exact: true });
  await finish.getByText("Output is green", { exact: true }).waitFor();
  const brief = finish.locator(".board-brief");
  assert.deepEqual(await brief.locator("dt").allTextContents(),
    ["Goal", "Done when", "Artifacts", "Sender", "Recipient"]);
  assert(await brief.evaluate((node) => {
    const terms = [...node.querySelectorAll("dt")];
    const valueColumn = terms[0].nextElementSibling.getBoundingClientRect().x;
    return terms.every((term) => {
      const caption = term.getBoundingClientRect();
      const value = term.nextElementSibling.getBoundingClientRect();
      return caption.top === value.top && caption.right < value.x && value.x === valueColumn;
    });
  }), "phone reports put each caption beside its value");
  assert.deepEqual(await brief.getByRole("listitem").allTextContents(), ["test-report.txt"]);
  const choices = finish.getByRole("group", { name: "Outcome", exact: true });
  await assertResponsiveBoardFields(page, finish, ["Result"], [brief, choices]);
  const completed = choices.getByRole("radio", { name: "Completed", exact: true });
  const blocked = choices.getByRole("radio", { name: "Blocked", exact: true });
  assert(await choices.isVisible());
  assert(await completed.isChecked());
  const result = finish.getByLabel("Result", { exact: true });
  await result.focus();
  await page.keyboard.press("Tab");
  assert(await completed.evaluate((input) => document.activeElement === input));
  await page.keyboard.press("ArrowRight");
  assert(await blocked.isChecked());
  assert(!(await completed.isChecked()));
  assert(await blocked.evaluate((input) => {
    const rect = input.parentElement.getBoundingClientRect();
    const earlier = input.parentElement.previousElementSibling.getBoundingClientRect();
    const style = getComputedStyle(input.nextElementSibling);
    return document.activeElement === input && style.outlineStyle === "none" && style.boxShadow.includes("0px -2px") &&
      rect.y === earlier.y && rect.height >= 44 && earlier.height >= 44;
  }));
  await page.keyboard.press("ArrowLeft");
  assert(await completed.isChecked());
  await result.fill("All green");
  await blocked.focus();
  await page.keyboard.press("Enter");
  assert(await blocked.isChecked());
  assert(!calls.some(({ request }) => request.action === "agent.finish"));
  await page.keyboard.press("ArrowLeft");
  assert(await completed.isChecked());
  for (const [control, icon] of [
    [finish.getByRole("heading", { name: "Report result" }), "output"],
    [finish.getByRole("button", { name: "Back", exact: true }), "chevron-left"],
    [finish.getByRole("button", { name: "Save task outcome" }), "save"],
  ]) {
    assert(await control.evaluate((node, target) =>
      getComputedStyle(node, "::before").maskImage.includes(`/workbench-icons/${target}.svg`), icon));
  }
  await finish.getByRole("button", { name: "Save task outcome" }).click();
  await board.getByText("Task finished.").waitFor();
  assert(calls.some(({ request }) => request.action === "agent.finish" && request.outcome === "completed"));
  await board.getByRole("button", { name: "Activity", exact: true }).click();
  const outcome = board.getByRole("button", { name: "Completed · worker · Run the fixture", exact: true });
  await outcome.click();
  const retained = board.getByRole("region", { name: "Result details", exact: true });
  assert(await retained.getByText("test-report.txt", { exact: true }).isVisible());
  const followupAction = retained.getByRole("button", { name: "Create follow-up", exact: true });
  await followupAction.focus();
  await page.setViewportSize({ width: 1440, height: 900 });
  state.board.recent.push({
    sequence: state.board.recent.at(-1).sequence + 1,
    kind: "message", from: "lead", to: "worker", text: "New activity",
  });
  await page.evaluate(() => document.dispatchEvent(new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
  await board.getByText(/New activity/).waitFor();
  assert(await followupAction.evaluate((node) => node === document.activeElement));
  assert(await retained.getByText("test-report.txt", { exact: true }).isVisible());
  await followupAction.click();
  const followup = board.getByRole("region", { name: "Propose task", exact: true });
  assert.equal(await followup.getByLabel("Goal").inputValue(), "Run the fixture");
  assert.equal(await followup.getByLabel("Done when").inputValue(), "Output is green");
  assert.equal(await followup.getByLabel(/Artifact references/).inputValue(), "test-report.txt");
  await followup.getByText("All green", { exact: true }).waitFor();
  assert.equal(calls.find(({ request }) => request.action === "agent.finish").request.name, "worker");
});

function reviewTask(page, view, goal) {
  return view.locator('#board-attention-list [data-attention-kind="task"]')
    .filter({ has: page.getByRole("heading", { name: goal, exact: true }) })
    .getByRole("button", { name: "Review task", exact: true });
}

function setupAttentionFixture(state) {
  const proposal = {
    id: "10300000-0000-4000-8000-000000000001", from: "lead", to: "worker",
    goal: "Inspect standalone patch", done_when: "Find the original patch", artifacts: [], claimed: false,
  };
  const plan = {
    id: "10300000-0000-4000-8000-000000000002", lead: "lead", team: ["worker"],
    goal: "Prepare release", status: "awaiting_approval", revision: 4,
    approval: null, feedback: null, cancellation_reason: null,
    tasks: [{
      spec: { id: "build", assignee: "worker", goal: "Build release", access: "write",
        done_when: "Release checks pass", dependencies: [], expected_outputs: [] },
      status: "waiting_on_prerequisites", attempts: [], recoveries: [],
    }, {
      spec: { id: "publish", assignee: "lead", goal: "Publish release", access: "read",
        done_when: "Published", dependencies: ["build"], expected_outputs: [] },
      status: "waiting_on_prerequisites", attempts: [], recoveries: [],
    }],
  };
  state.board.orchestrator = "lead";
  state.board.participants = [
    { name: "lead", pane: fixture.pane, online: true },
    { name: "worker", pane: secondPane, online: false },
  ];
  state.board.proposals = [proposal];
  state.board.tasks = [
    { ...proposal, id: "10300000-0000-4000-8000-000000000003", goal: "Queue a patch" },
    { ...proposal, id: "10300000-0000-4000-8000-000000000004", goal: "Apply a patch", claimed: true },
  ];
  state.plans.active = plan;
  return { proposal, plan };
}

async function refreshAttentionFixture(page) {
  await page.evaluate(() => document.dispatchEvent(new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
}

const decisionQueue = require("./fixtures/workbench-ux-scenarios.json").board_decision_queue;
test(decisionQueue.id + " keeps approvals above the standalone recipient filter", async (t) => {
  const { page, state } = await start(t);
  const { seed, expected } = decisionQueue;
  const [lead, worker, reviewer] = seed.participants;
  const { proposal, plan } = setupAttentionFixture(state);
  proposal.goal = seed.proposal;
  proposal.from = lead;
  proposal.to = worker;
  plan.goal = seed.goal;
  state.board.tasks = [{ ...state.board.tasks[0], goal: seed.queued, to: reviewer }];
  state.board.participants = [
    { ...state.board.participants[0], name: lead },
    { ...state.board.participants[1], name: worker, online: true },
    { name: reviewer, pane: spawnedPane, online: true },
  ];
  await page.setViewportSize({ width: 390, height: 900 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const needs = board.getByRole("region", { name: expected.decisionSection, exact: true });
  await needs.getByText(proposal.goal, { exact: true }).waitFor();
  assert.equal(await board.getByText(proposal.goal, { exact: true }).count(), 1);
  const standalone = board.getByRole("region", { name: expected.standaloneSection, exact: true });
  await board.getByLabel(expected.recipientLabel).selectOption(seed.recipientFilter);
  assert(await needs.getByText(proposal.goal, { exact: true }).isVisible());
  assert(await needs.getByRole("button", { name: "Review revision", exact: true }).isVisible());
  assert(await standalone.getByRole("button", { name: seed.queued, exact: true }).isVisible());
  assert(await board.getByRole("button", { name: expected.goalsEntry, exact: true }).isVisible());
  assert(await board.getByText("Next · Operator reviews revision 4", { exact: true }).isVisible());
  const review = needs.getByRole("button", { name: "Review task", exact: true });
  await board.getByRole("button", { name: "Needs approval · 1", exact: true }).click();
  assert(await review.evaluate((node) => node === document.activeElement));
  await review.press("Enter");
  const details = board.getByRole("region", { name: "Task details", exact: true });
  await details.getByRole("heading", { name: proposal.goal, exact: true }).waitFor();
  await details.getByRole("button", { name: "Back to Tasks", exact: true }).press("Enter");
  assert(await review.evaluate((node) => node === document.activeElement));
  state.board.mode = "auto_start";
  await refreshAttentionFixture(page);
  await board.getByRole("button", { name: "Dispatch task", exact: true }).waitFor();
  assert.equal(await board.getByLabel(expected.recipientLabel).inputValue(), seed.recipientFilter);
  assert(await review.isVisible());
  assert(await needs.getByRole("button", { name: "Review revision", exact: true }).isVisible());
});

test("Agent Board Escape returns a revision review to the control that opened it", async (t) => {
  const { page, state } = await start(t);
  setupAttentionFixture(state);
  await page.getByRole("button", { name: "Agent Board", exact: true }).press("Enter");
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const plan = board.getByRole("region", { name: "Goal plan", exact: true });
  const detail = plan.getByRole("region", { name: "Goal details", exact: true });
  const attentionReview = board.getByRole("button", { name: "Review revision", exact: true });
  const directReview = plan.getByRole("button", { name: "Review revision 4", exact: true });
  for (const opener of [attentionReview, directReview]) {
    if (opener === directReview) await board.getByRole("button", { name: "Goals", exact: true }).press("Enter");
    await opener.press("Enter");
    await detail.getByRole("button", { name: "Approve revision 4", exact: true }).focus();
    await page.keyboard.press("Escape");
    await detail.waitFor({ state: "hidden" });
    assert(await board.isVisible());
    assert(await opener.evaluate((node) => node === document.activeElement));
  }
  await directReview.press("Enter");
  const task = detail.getByRole("button", { name: "Write · worker · Build release", exact: true });
  await task.press("Enter");
  const taskDetail = detail.getByRole("region", { name: "Task details · Build release", exact: true });
  await taskDetail.waitFor();
  await page.keyboard.press("Escape");
  await taskDetail.waitFor({ state: "hidden" });
  assert(await detail.isVisible());
  assert(await task.evaluate((node) => node === document.activeElement));
  await page.keyboard.press("Escape");
  assert(await directReview.evaluate((node) => node === document.activeElement));
});

test("Agent Board restores approval focus only when the inspector still owns it", async (t) => {
  for (const moveFocus of [false, true]) {
    const { page, state, calls } = await start(t);
    setupAttentionFixture(state);
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    state.agentAfterRequest = ({ action }) => action === "agent.approve" ? held : undefined;
    await page.getByRole("button", { name: "Agent Board", exact: true }).press("Enter");
    const board = page.getByRole("region", { name: "Agent Board", exact: true });
    await board.getByRole("button", { name: "Review task", exact: true }).press("Enter");
    await page.keyboard.press("Tab");
    const approve = board.getByRole("button", { name: "Approve task", exact: true });
    const focused = (control) => control.evaluate((node) => node === document.activeElement);
    assert(await focused(approve));
    await page.keyboard.press("Enter");
    await poll(() => calls.some(({ request }) => request.action === "agent.approve"));
    const activity = board.getByRole("button", { name: "Activity", exact: true });
    if (moveFocus) {
      await page.keyboard.press("Shift+Tab");
      await page.keyboard.press("Shift+Tab");
      assert(await focused(activity));
    } else {
      assert(await focused(approve));
    }
    release();
    await board.getByText("Task approved.", { exact: true }).waitFor();
    await page.waitForFunction(() => !document.getElementById("agent-board").hasAttribute("aria-busy"));
    await board.getByRole("region", { name: "Task details", exact: true }).waitFor({ state: "hidden" });
    const revision = board.getByRole("button", { name: "Review revision", exact: true });
    assert(await focused(moveFocus ? activity : revision));
    if (moveFocus) {
      await page.keyboard.press("Enter");
      await board.getByRole("region", { name: "Activity", exact: true }).waitFor();
    }
  }
});

test("Agent Board Inbox keeps keyboard focus when the last sender disconnects", async (t) => {
  const { page, state } = await start(t);
  const lead = { name: "lead", pane: fixture.pane, online: true };
  state.board.orchestrator = lead.name;
  state.board.participants = [lead, { name: "worker", pane: secondPane, online: false }];
  await page.getByRole("button", { name: "Agent Board", exact: true }).press("Enter");
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Inbox", exact: true }).press("Enter");
  const compose = board.getByRole("button", { name: "Send a message", exact: true });
  await compose.waitFor();
  await compose.focus();
  const currentInbox = board.getByRole("button", { name: "Open inbox · lead", exact: true });
  assert.equal(await currentInbox.getAttribute("aria-current"), "true");
  lead.online = false;
  await refreshAttentionFixture(page);
  await compose.waitFor({ state: "hidden" });
  assert(await currentInbox.evaluate((node) => node === document.activeElement));
  assert(await board.getByRole("button", { name: "Refresh inbox", exact: true }).isEnabled());
});

test("Agent Board explains managed claim blockers and keeps standalone work queued", async (t) => {
  const { page, state, calls } = await start(t);
  state.board.participants = [{ name: "worker", pane: fixture.pane, online: true }];
  state.board.tasks = [{
    id: "88888888-8888-4888-8888-888888888888", from: "lead", to: "worker",
    goal: "Check the output", done_when: "Record checks", artifacts: [], claimed: false,
  }];
  state.board.managed_busy = ["worker"];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const controls = board.locator("#board-claim-controls");
  const blocked = controls.getByText("worker has a managed task to finish or recover.", { exact: true });
  const claim = controls.getByRole("button", { name: "Claim next · worker", exact: true });
  const claimCalls = () => calls.filter(({ request }) => request.action === "agent.claim");
  await blocked.waitFor({ timeout: 3000 });
  assert.equal(await claim.count(), 0);

  delete state.board.managed_busy;
  await refreshAttentionFixture(page);
  await claim.waitFor();
  state.board.managed_busy = ["worker"];
  await claim.click();
  await blocked.waitFor();
  assert.equal(claimCalls().length, 0);

  delete state.board.managed_busy;
  await refreshAttentionFixture(page);
  await claim.waitFor();
  state.agentBeforeRequest = ({ action }) => {
    if (action === "agent.claim") state.board.managed_busy = ["worker"];
  };
  await claim.click();
  await board.getByText("No standalone task is ready to claim for worker.", { exact: true }).waitFor();
  await blocked.waitFor();
  assert.equal(claimCalls().length, 1);
  assert.equal(state.board.tasks[0].claimed, false);

  delete state.board.managed_busy;
  state.agentBeforeRequest = null;
  await refreshAttentionFixture(page);
  await claim.click();
  await board.getByText("Claimed Check the output.", { exact: true }).waitFor();
  assert.equal(claimCalls().length, 2);
});

test("Agent Board routes Needs you items to existing reviews", async (t) => {
  const { page, calls, state } = await start(t);
  const { plan } = setupAttentionFixture(state);
  await page.setViewportSize({ width: 320, height: 780 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const attention = board.getByRole("region", { name: "Needs you", exact: true });
  const taskReview = attention.getByRole("button", { name: "Review task" });
  const revisionReview = attention.getByRole("button", { name: "Review revision" });
  const reconnect = attention.getByRole("button", { name: "Reconnect · worker", exact: true });
  const taskTitle = attention.getByRole("heading", { name: "Inspect standalone patch" });
  const taskReason = attention.getByText("To worker · Awaiting approval", { exact: true });
  await taskReason.waitFor();
  const [title, reason, action] = await Promise.all([taskTitle.boundingBox(), taskReason.boundingBox(), taskReview.boundingBox()]);
  assert(title.y + title.height <= reason.y + 1);
  assert(title.x + title.width <= action.x && reason.x + reason.width <= action.x);
  assert(action.x + action.width <= 320);
  assert.equal(await taskReview.evaluate((node) =>
    node.getAttribute("aria-describedby").split(" ").map((id) => document.getElementById(id)?.textContent).join(" ")),
  "Inspect standalone patch To worker · Awaiting approval");
  const reconnectReason = attention.getByText("Offline · 2 active assignments", { exact: true });
  assert.equal(await reconnectReason.evaluate((node) => {
    const word = document.createRange();
    word.selectNodeContents(node);
    word.setStart(node.firstChild, node.textContent.lastIndexOf("assignments"));
    return word.getClientRects().length;
  }), 1, "the offline status keeps the word assignments together at 320px");
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.emulateMedia({ colorScheme: "dark" });
    await board.screenshot({ path: join(capture, "browser-agent-board-attention.png") });
    await page.emulateMedia({ colorScheme: null });
  }
  await taskReview.click({ timeout: 3000 });
  const details = board.getByRole("region", { name: "Task details", exact: true });
  await details.getByText("Find the original patch", { exact: true }).waitFor();
  await details.getByRole("button", { name: "Back to Tasks" }).click();
  assert(await taskReview.evaluate((button) => button === document.activeElement));

  await revisionReview.click();
  const goalPlan = board.getByRole("region", { name: "Goal plan" });
  await goalPlan.getByRole("button", { name: "Approve revision 4" }).waitFor();
  // The disclosure announces the visible access, assignee, and goal.
  await goalPlan.getByRole("button", { name: "Write · worker · Build release", exact: true }).click();
  await goalPlan.getByText("Release checks pass", { exact: true }).waitFor();
  await goalPlan.getByRole("button", { name: "Hide plan details" }).click();
  assert(await revisionReview.evaluate((button) => button === document.activeElement));

  assert.equal(await reconnect.count(), 1);
  await attention.getByText("2 active assignments", { exact: false }).waitFor();
  await reconnect.click();
  const reconnectForm = board.getByRole("region", { name: "Reconnect participant" });
  await reconnectForm.getByText(/Connect worker/).waitFor();
  state.board.tasks.pop();
  await refreshAttentionFixture(page);
  await page.locator("#board-attention-list").getByText("Offline · 1 active assignment", { exact: true }).waitFor({ state: "attached" });
  await reconnectForm.getByRole("button", { name: "Back", exact: true }).click();
  assert(await reconnect.evaluate((button) => button === document.activeElement));

  plan.status = "running";
  plan.tasks[0].status = "interrupted";
  plan.tasks[0].attempts = [{ id: "10300000-0000-4000-8000-000000000005", assignee: "worker",
    pane: secondPane, outcome: null, result: null }];
  state.plans.write_holds = [{ pane: secondPane, can_confirm: true }, { pane: spawnedPane, can_confirm: true }];
  await refreshAttentionFixture(page);
  const recovery = attention.getByRole("button", { name: "Review recovery" });
  await recovery.waitFor();
  assert.equal(await recovery.count(), 1);
  assert.equal(await attention.getByRole("button", { name: "Confirm terminal stopped" }).count(), 1);
  assert.equal(await attention.getByText("Publish release", { exact: true }).count(), 0);
  await recovery.click();
  await goalPlan.getByText(/Confirm that it stopped before recovering this task/).waitFor();
  const recoveryDetails = goalPlan.getByRole("button", { name: "Write · worker · Build release" });
  assert(await recoveryDetails.evaluate((button) => button === document.activeElement));
  await recoveryDetails.click();
  assert(await recovery.evaluate((button) => button === document.activeElement));

  await recovery.click();
  const publishDetails = goalPlan.getByRole("button", { name: "Read-only · lead · Publish release" });
  await publishDetails.click();
  await goalPlan.getByText("Published", { exact: true }).waitFor();
  plan.tasks[0].status = "done";
  state.plans.write_holds.shift();
  await refreshAttentionFixture(page);
  await recovery.waitFor({ state: "hidden" });
  assert.equal(await publishDetails.getAttribute("aria-expanded"), "true");
  assert(await publishDetails.evaluate((button) => button === document.activeElement));

  await attention.getByRole("button", { name: "Confirm terminal stopped" }).click();
  const confirm = board.getByRole("region", { name: "Confirm terminal stopped" });
  await confirm.getByText("Confirm that the write process in terminal " + spawnedPane + " has stopped.").waitFor();
  await confirm.getByRole("button", { name: "Back", exact: true }).click();
  assert(await attention.getByRole("button", { name: "Confirm terminal stopped" })
    .evaluate((button) => button === document.activeElement));
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  assert(!calls.some(({ request }) => request.action === "agent.plan.apply" || request.action === "agent.join"));

  state.plans.write_holds[0] = { pane: spawnedPane, can_confirm: false };
  await refreshAttentionFixture(page);
  await attention.getByText(/Terminal unavailable/).waitFor();
  assert(await attention.getByRole("button", { name: "Open terminal" }).isDisabled());
  state.plans.write_holds[0] = { pane: fixture.pane, can_confirm: false };
  await refreshAttentionFixture(page);
  await attention.getByRole("button", { name: "Open terminal" }).click();
  await board.waitFor({ state: "hidden" });
  assert(await page.locator("#terminals-view").isVisible());
});

test("Agent Board keeps attention focus during live changes", async (t) => {
  const { page, state } = await start(t);
  const { proposal, plan } = setupAttentionFixture(state);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const attention = board.getByRole("region", { name: "Needs you", exact: true });
  const revision = attention.getByRole("button", { name: "Review revision" });
  const taskReview = attention.getByRole("button", { name: "Review task" });
  await revision.waitFor({ timeout: 3000 });
  await board.getByLabel("Standalone tasks for").selectOption("lead");
  await taskReview.waitFor();

  await revision.focus();
  state.board.proposals = [{ ...proposal, goal: "Inspect updated standalone patch" }];
  await refreshAttentionFixture(page);
  await attention.getByText("Inspect updated standalone patch", { exact: true }).waitFor();
  assert(await revision.evaluate((button) => button === document.activeElement));

  plan.revision = 5;
  await refreshAttentionFixture(page);
  await attention.getByText(/Revision 5/).waitFor();
  assert.equal(await revision.evaluate((button) => button === document.activeElement), false);
  assert(await attention.getByRole("button", { name: "Reconnect · worker", exact: true })
    .evaluate((button) => button === document.activeElement));
  await revision.click();
  await board.getByRole("button", { name: "Approve revision 5" }).waitFor();
  await board.getByRole("button", { name: "Hide plan details" }).click();
  assert(await revision.evaluate((button) => button === document.activeElement));

  await taskReview.click();
  await board.getByRole("region", { name: "Task details" }).getByText("Find the original patch").waitFor();
  state.board.proposals = [];
  state.board.tasks = [];
  state.plans.active = null;
  await refreshAttentionFixture(page);
  await attention.waitFor({ state: "hidden" });
  await board.getByRole("button", { name: "Back to Tasks" }).click();
  assert(await board.getByRole("button", { name: "Tasks", exact: true })
    .evaluate((button) => button === document.activeElement));
});

test("Agent Board retains managed attention and focus during a failed plan refresh", async (t) => {
  const { page, state, calls } = await start(t);
  const { plan } = setupAttentionFixture(state);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const attention = board.getByRole("region", { name: "Needs you", exact: true });
  const revision = attention.getByRole("button", { name: "Review revision", exact: true });
  const collapse = board.getByRole("button", { name: "Hide plan details", exact: true });
  await revision.click();
  assert(await collapse.evaluate((button) => button === document.activeElement));

  state.planReadError = "Plan read failed";
  plan.revision = 5;
  await refreshAttentionFixture(page);
  const warning = board.getByText("Could not refresh goal plans · Plan read failed", { exact: true });
  await warning.waitFor();
  assert(await revision.isVisible());
  assert(await attention.getByText(/Revision 4 awaits approval/).isVisible());
  assert(await attention.getByRole("button", { name: "Review task", exact: true }).isVisible());
  assert(await collapse.evaluate((button) => button === document.activeElement));
  const approve = board.getByRole("button", { name: "Approve revision 4", exact: true });
  const approvalSize = await approve.boundingBox();
  assert(approvalSize && approvalSize.width >= 44 && approvalSize.height >= 44);
  await approve.click();
  await board.locator("#board-status").getByText("Plan read failed", { exact: true }).waitFor();
  assert(!calls.some(({ request }) => request.action === "agent.plan.apply"));
  await collapse.click();
  assert(await revision.evaluate((button) => button === document.activeElement));

  state.planReadError = "";
  await refreshAttentionFixture(page);
  await attention.getByText(/Revision 5 awaits approval/).waitFor();
  await warning.waitFor({ state: "hidden" });
  await revision.click();
  await board.getByRole("button", { name: "Approve revision 5", exact: true }).waitFor();
});

test("Agent Board refreshes goal draft options once per workspace event", async (t) => {
  const { page, state } = await start(t);
  state.board.participants = [{ name: "lead", pane: fixture.pane, online: true }];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "New goal", exact: true }).click();
  const draft = board.getByRole("region", { name: "New goal", exact: true });
  await draft.getByLabel("Goal", { exact: true }).fill("Prepare the release");
  const calls = await page.evaluate(() => {
    const operation = boardView.operation;
    const refreshOptions = operation.refreshOptions;
    let calls = 0;
    operation.refreshOptions = () => {
      calls++;
      refreshOptions();
    };
    try {
      document.dispatchEvent(new CustomEvent("workbench:workspace", { detail: activeWorkspace }));
      return calls;
    } finally {
      operation.refreshOptions = refreshOptions;
    }
  });
  assert.equal(calls, 1);
  assert.equal(await draft.getByLabel("Goal", { exact: true }).inputValue(), "Prepare the release");
});

test("Agent Board registers an existing terminal from a goal draft", async (t) => {
  const workspace = { ...userWorkspace, panes: [
    ...userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })),
    { ...userWorkspace.panes[0], id: spawnedPane, launch_preset: "Spare" },
  ] };
  const { page, calls, state } = await start(t, workspace);
  await page.setViewportSize({ width: 320, height: 780 });
  state.board.participants = [
    { name: "planner", pane: fixture.pane, online: true },
    { name: "reviewer", pane: secondPane, online: true },
  ];
  state.plans.lead = "planner";
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const tasks = board.getByRole("region", { name: "Tasks", exact: true });
  const draft = board.getByRole("region", { name: "New goal", exact: true });
  const registration = board.getByRole("region", { name: "Add existing terminal", exact: true });
  await board.getByRole("button", { name: "New goal", exact: true }).click({ timeout: 3000 });
  await draft.getByLabel("Goal", { exact: true }).fill("Prepare release notes");
  await draft.getByRole("checkbox", { name: "reviewer" }).check();
  await draft.getByRole("button", { name: "Add existing terminal" }).click({ timeout: 3000 });
  await registration.getByLabel("Agent terminal").selectOption(spawnedPane);
  await registration.getByLabel("Participant name").fill("writer");
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  state.agentBeforeRequest = ({ action }) => action === "agent.join" ? "Registration failed temporarily" : null;
  await registration.getByRole("button", { name: "Register participant" }).click();
  await registration.getByText("Registration failed temporarily", { exact: true }).waitFor();
  assert.equal(await registration.getByLabel("Participant name").inputValue(), "writer");
  assert.equal(await registration.getByLabel("Agent terminal").inputValue(), spawnedPane);
  await registration.getByRole("button", { name: "Back", exact: true }).click();
  assert.equal(await draft.getByLabel("Goal", { exact: true }).inputValue(), "Prepare release notes");
  assert.equal(await draft.getByLabel("Lead", { exact: true }).inputValue(), "planner");
  assert(await draft.getByRole("checkbox", { name: "reviewer" }).isChecked());

  let rejectBoardRead = false;
  state.agentBeforeRequest = ({ action }) => action === "agent.board" && rejectBoardRead ? "Board refresh failed" : null;
  state.agentAfterRequest = ({ action }) => { if (action === "agent.join") rejectBoardRead = true; };
  await draft.getByRole("button", { name: "Add existing terminal" }).click();
  await registration.getByLabel("Agent terminal").selectOption(spawnedPane);
  await registration.getByLabel("Participant name").fill("writer");
  let releasePlanRead;
  const oldPlanRead = new Promise((resolve) => { releasePlanRead = resolve; });
  t.after(releasePlanRead);
  let oldPlanRequested = false;
  state.afterPlanRead = async () => {
    if (oldPlanRequested) return;
    oldPlanRequested = true;
    await oldPlanRead;
  };
  await refreshAttentionFixture(page);
  await poll(() => oldPlanRequested);
  await registration.getByRole("button", { name: "Register participant" }).click();
  await board.getByText(/Participant registered.*could not refresh/).waitFor();
  assert.equal(await draft.getByLabel("Goal", { exact: true }).inputValue(), "Prepare release notes");
  assert.equal(await draft.getByLabel("Lead", { exact: true }).inputValue(), "planner");
  assert(await draft.getByRole("checkbox", { name: "reviewer" }).isChecked());
  assert.equal(await draft.getByRole("checkbox", { name: "writer" }).count(), 0);
  releasePlanRead();
  const writerChoice = draft.getByRole("checkbox", { name: "writer" });
  await writerChoice.waitFor({ timeout: 3000 });
  assert.equal(await writerChoice.isChecked(), false);
  assert.equal(calls.filter(({ request }) => request.command?.kind === "create").length, 0);
  assert.equal(calls.filter(({ request }) => request.action === "agent.join").length, 2);
  assert.equal(state.board.participants.filter(({ name }) => name === "writer").length, 1);
  rejectBoardRead = false;
  await board.getByRole("button", { name: "Refresh board" }).click();
  await board.getByText("Board refreshed. Check the current assignments before taking another action.").waitFor();
  await draft.getByRole("button", { name: "Back", exact: true }).click();
  await board.getByRole("button", { name: "Participants", exact: true }).click();
  await board.getByRole("heading", { name: "writer", exact: true }).waitFor();
  await board.getByRole("button", { name: "Tasks", exact: true }).click();
  await board.getByRole("button", { name: "New goal", exact: true }).click();
  await draft.getByLabel("Goal", { exact: true }).fill("Prepare release notes");
  await draft.getByLabel("Lead", { exact: true }).selectOption("writer");
  await draft.getByRole("checkbox", { name: "reviewer" }).check();
  await draft.getByRole("button", { name: "Create goal" }).click();

  const leadBrief = tasks.getByRole("button", { name: "Copy lead brief" });
  await leadBrief.waitFor();
  const created = calls.find(({ request }) => request.command?.kind === "create").request;
  assert.match(created.command.plan_id, uuid);
  assert.deepEqual(created.command.team, ["reviewer"]);
  assert.equal(created.command.lead, "writer");
  assert.equal(await page.evaluate(() => document.activeElement.textContent), "Prepare release notes");
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
  await leadBrief.click();
  await board.getByText("Lead brief copied.", { exact: true }).waitFor();
  const copied = await page.evaluate(() => navigator.clipboard.readText());
  assert(copied.includes("Prepare release notes"));
  assert(copied.includes(created.command.plan_id));
  assert(copied.includes("daedalus-ctl agent plan status --workspace " + fixture.workspace));
  await tasks.getByRole("button", { name: "Open lead terminal" }).click();
  await board.waitFor({ state: "hidden" });
  await poll(() => calls.some(({ request }) => request.pane_id === spawnedPane && request.action === "terminal.updates"));
});

test("Agent Board retains a goal draft when its roster or active goal changes", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, state, calls } = await start(t, workspace);
  await page.setViewportSize({ width: 1440, height: 900 });
  const nextWorkspace = { ...workspace, id: "10300000-0000-4000-8000-000000000006", name: "Other workspace",
    panes: [{ ...workspace.panes[0], id: spawnedPane, workspace_id: "10300000-0000-4000-8000-000000000006" }] };
  state.workspaces = [workspace, nextWorkspace];
  let releaseJoin;
  const joinPending = new Promise((resolve) => { releaseJoin = resolve; });
  t.after(releaseJoin);
  state.agentAfterRequest = async ({ action, workspace_id }) => {
    if (action === "agent.join" && workspace_id === fixture.workspace) await joinPending;
  };
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const newGoal = board.getByRole("button", { name: "New goal", exact: true });
  const draft = board.getByRole("region", { name: "New goal", exact: true });
  const registration = board.getByRole("region", { name: "Add existing terminal", exact: true });
  await newGoal.click({ timeout: 3000 });
  await draft.getByLabel("Goal", { exact: true }).fill("Original draft");
  assert(await newGoal.isVisible());
  await newGoal.evaluate((button) => button.click());
  assert.equal(await draft.getByLabel("Goal", { exact: true }).inputValue(), "Original draft");
  await draft.getByRole("button", { name: "Add existing terminal" }).click({ timeout: 3000 });
  await registration.getByLabel("Agent terminal").selectOption(fixture.pane);
  await registration.getByLabel("Participant name").fill("original-lead");
  await registration.getByRole("button", { name: "Register participant" }).click();
  await poll(() => state.board.participants.some(({ name }) => name === "original-lead"));
  assert(await newGoal.isVisible());
  await newGoal.evaluate((button) => button.click());
  assert.equal(await registration.getByLabel("Participant name").inputValue(), "original-lead");
  const reply = page.waitForResponse((response) => response.url().endsWith("/agent.join"));
  await page.getByTestId("workspace-" + nextWorkspace.id).click();
  await page.waitForFunction((name) => document.getElementById("workspace-name").textContent === name, "Other workspace");
  await newGoal.click();
  const goal = draft.getByLabel("Goal", { exact: true });
  const lead = draft.getByLabel("Lead", { exact: true });
  await goal.fill("Different workspace draft");
  releaseJoin();
  await reply;
  assert.equal(await goal.inputValue(), "Different workspace draft");
  assert.equal(await lead.inputValue(), "");
  assert.equal(await draft.getByRole("option", { name: "original-lead" }).count(), 0);
  await draft.getByRole("button", { name: "Add existing terminal" }).click();
  await registration.getByLabel("Agent terminal").selectOption(spawnedPane);
  await registration.getByLabel("Participant name").fill("other-lead");
  await registration.getByRole("button", { name: "Register participant" }).click();
  await draft.getByRole("option", { name: "other-lead", exact: true }).waitFor({ state: "attached" });
  assert.equal(await goal.inputValue(), "Different workspace draft");
  assert.equal(await lead.inputValue(), "");
  assert(await draft.getByRole("button", { name: "Create goal" }).isDisabled());
  await lead.selectOption("other-lead");
  assert(await draft.getByRole("button", { name: "Create goal" }).isEnabled());

  await page.getByTestId("workspace-" + workspace.id).click();
  await page.waitForFunction((name) => document.getElementById("workspace-name").textContent === name, workspace.name);
  await newGoal.click();
  await goal.fill("Draft through concurrent changes");
  await draft.getByRole("button", { name: "Add existing terminal" }).click();
  await registration.getByLabel("Agent terminal").selectOption(secondPane);
  await registration.getByLabel("Participant name").fill("new-lead");
  await registration.getByRole("button", { name: "Register participant" }).click();
  await draft.getByRole("option", { name: "new-lead", exact: true }).waitFor({ state: "attached" });
  assert.equal(await lead.inputValue(), "original-lead");
  await lead.selectOption("new-lead");
  await draft.getByRole("checkbox", { name: "original-lead" }).check();
  state.board.participants.find(({ name }) => name === "new-lead").online = false;
  await refreshAttentionFixture(page);
  await draft.getByText("new-lead is offline. Update your goal roles to continue.", { exact: true }).waitFor();
  assert.equal(await lead.inputValue(), "new-lead");
  assert(await draft.getByRole("checkbox", { name: "original-lead" }).isChecked());
  const submit = draft.getByRole("button", { name: "Create goal" });
  assert.equal(await submit.isDisabled(), true);

  state.board.participants.find(({ name }) => name === "new-lead").online = true;
  state.plans.active = {
    id: "10300000-0000-4000-8000-000000000007", goal: "Competing goal", status: "waiting_for_plan",
    lead: "original-lead", team: [], revision: 0, tasks: [],
  };
  await refreshAttentionFixture(page);
  await draft.getByText(/another goal is active/i).waitFor();
  assert.equal(await goal.inputValue(), "Draft through concurrent changes");
  assert.equal(await submit.isDisabled(), true);
  assert.equal(calls.filter(({ request }) => request.command?.kind === "create").length, 0);

  const competingPlan = state.plans.active;
  state.plans.active = null;
  state.nextCreatePlan = competingPlan;
  await refreshAttentionFixture(page);
  await draft.getByText(/another goal is active/i).waitFor({ state: "hidden" });
  await submit.click();
  await draft.getByText(/another goal is active/i).waitFor();
  assert.equal(await goal.inputValue(), "Draft through concurrent changes");
  assert.equal(await lead.inputValue(), "new-lead");
  assert(await draft.getByRole("checkbox", { name: "original-lead" }).isChecked());
  assert.equal(await board.getByRole("button", { name: "Copy lead brief" }).count(), 0);

  state.plans.active = null;
  await refreshAttentionFixture(page);
  await draft.getByText(/another goal is active/i).waitFor({ state: "hidden" });
  await submit.click();
  await board.getByRole("button", { name: "Copy lead brief" }).waitFor();
  const planIds = calls.filter(({ request }) => request.command?.kind === "create").map(({ request }) => request.command.plan_id);
  assert.equal(planIds.length, 2);
  assert.equal(planIds[0], planIds[1]);
});

for (const scenario of ["matching goal", "competing goal", "replaced draft", "registration before loss", "registration after loss"]) {
  test(`Agent Board refreshes a goal after a lost Create reply with a ${scenario}`, async (t) => {
    const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
    const { page, state, calls } = await start(t, workspace);
    state.board.participants = [{ name: "lead", pane: fixture.pane, online: true }];
    const nested = scenario.startsWith("registration");
    let allowReplyLoss;
    const delivery = new Promise((resolve) => { allowReplyLoss = resolve; });
    t.after(allowReplyLoss);
    let committedGoal;
    await page.route("**/api/v2/actions/agent.plan.apply", async (route) => {
      const response = await route.fetch();
      assert(response.ok());
      committedGoal = state.plans.active;
      // Keep the committed goal out of reads until the test publishes its chosen snapshot.
      state.plans.active = null;
      if (scenario === "registration before loss") await delivery;
      await route.abort("failed");
    });
    await page.getByRole("button", { name: "Agent Board", exact: true }).click();
    const board = page.getByRole("region", { name: "Agent Board", exact: true });
    const newGoal = board.getByRole("button", { name: "New goal", exact: true });
    const draft = board.getByRole("region", { name: "New goal", exact: true });
    const goal = draft.getByLabel("Goal", { exact: true });
    const submit = draft.getByRole("button", { name: "Create goal", exact: true });
    const brief = board.getByRole("button", { name: "Copy lead brief", exact: true });
    const registration = board.getByRole("region", { name: "Add existing terminal", exact: true });
    const registrationName = registration.getByLabel("Participant name", { exact: true });
    const register = draft.getByRole("button", { name: "Add existing terminal", exact: true });
    await newGoal.click();
    await goal.fill("Prepare handoff after a lost reply");
    await submit.click();
    if (scenario === "registration before loss") {
      await poll(() => Boolean(committedGoal));
      await register.click();
      allowReplyLoss();
    }
    await board.getByText(/daemon did not confirm the action/i).waitFor();
    if (scenario === "registration after loss") await register.click();
    if (nested) await registrationName.fill("Keep this registration open");
    const creates = () => calls.filter(({ request }) => request.command?.kind === "create");
    assert.equal(creates().length, 1);
    assert.equal(creates()[0].request.command.plan_id, committedGoal.id);

    if (scenario === "replaced draft") {
      await draft.getByRole("button", { name: "Back", exact: true }).click();
      await newGoal.click();
      await goal.fill("Keep this replacement draft");
    }
    state.plans.active = scenario === "competing goal"
      ? { ...committedGoal, id: "10300000-0000-4000-8000-000000000020", goal: "A different goal" }
      : committedGoal;
    if (scenario === "registration before loss") await refreshAttentionFixture(page);
    else await board.getByRole("button", { name: "Refresh board", exact: true }).click();

    if (nested) {
      await board.getByRole("heading", { name: committedGoal.goal, exact: true, includeHidden: true }).waitFor({ state: "attached" });
      assert.equal(await registrationName.inputValue(), "Keep this registration open");
      assert.equal(await brief.count(), 0);
      await registration.getByRole("button", { name: "Back", exact: true }).click();
    }
    if (scenario === "matching goal" || nested) {
      await draft.waitFor({ state: "hidden", timeout: 3000 });
      await brief.waitFor();
      assert(await board.getByRole("button", { name: "Open lead terminal", exact: true }).isVisible());
      assert.equal(await page.evaluate(() => document.activeElement.textContent), committedGoal.goal);
      if (scenario === "registration before loss") await board.getByText("Goal submitted.", { exact: true }).waitFor({ timeout: 3000 });
      await refreshAttentionFixture(page);
      assert.equal(await brief.count(), 1);
    } else {
      await draft.getByText(/another goal is active/i).waitFor();
      assert.equal(await goal.inputValue(), scenario === "replaced draft" ? "Keep this replacement draft" : committedGoal.goal);
      assert(await submit.isDisabled());
      assert.equal(await brief.count(), 0);
    }
    assert.equal(creates().length, 1);
  });
}

test("Agent Board keeps standalone coordination available when the daemon lacks goal plans", async (t) => {
  const { page, calls, state } = await start(t);
  state.planUnsupported = true;
  state.board.participants = [{ name: "lead", pane: fixture.pane, online: true }];
  state.board.orchestrator = "lead";
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByText(/Goal plans unavailable/).waitFor();
  assert.equal(await board.getByRole("button", { name: "New goal", exact: true }).isVisible(), false);
  await board.getByRole("button", { name: "Propose task", exact: true }).click();
  const dispatch = board.getByRole("region", { name: "Propose task", exact: true });
  await dispatch.getByLabel("Recipient").selectOption("lead");
  await dispatch.getByLabel("Goal").fill("Standalone task");
  await dispatch.getByLabel("Done when").fill("Result available");
  await dispatch.getByRole("button", { name: "Propose task", exact: true }).click();
  await reviewTask(page, board, "Standalone task").waitFor();
  assert.equal(calls.find(({ request }) => request.action === "agent.plan.get").request_id, null);
});

test("Agent Board creates goals and refreshes a stale proposal before approval", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, calls, state } = await start(t, workspace);
  state.board.participants = [
    { name: "planner", pane: fixture.pane, online: true },
    { name: "builder", pane: secondPane, online: true },
    { name: "reviewer", pane: replacementPane, online: true },
    { name: "offline", pane: spawnedPane, online: false },
  ];
  state.board.orchestrator = "builder";
  state.plans.lead = "planner";
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "New goal", exact: true }).click({ timeout: 3000 });
  const create = board.getByRole("region", { name: "New goal", exact: true });
  await create.getByLabel("Goal", { exact: true }).fill("Prepare a verified patch");
  assert.equal(await create.getByLabel("Lead", { exact: true }).inputValue(), "planner");
  const builder = create.getByRole("checkbox", { name: "builder", exact: true });
  const reviewer = create.getByRole("checkbox", { name: "reviewer", exact: true });
  const row = (checkbox) => checkbox.locator("..").boundingBox();
  const [builderRow, reviewerRow] = await Promise.all([row(builder), row(reviewer)]);
  assert.deepEqual([builderRow.height, reviewerRow.height, reviewerRow.y - builderRow.y - builderRow.height], [29, 29, 4]);
  const touch = await page.context().newCDPSession(page);
  await touch.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  assert.deepEqual([(await row(builder)).height, (await row(reviewer)).height], [44, 44]);
  await touch.send("Emulation.setTouchEmulationEnabled", { enabled: false });
  await touch.detach();
  assert(await builder.isChecked());
  assert(await reviewer.isChecked());
  assert.equal(await create.getByRole("checkbox", { name: "planner", exact: true }).count(), 0);
  assert.equal(await create.getByRole("checkbox", { name: "offline", exact: true }).count(), 0);
  await reviewer.uncheck();
  state.board.participants.find(({ name }) => name === "offline").online = true;
  await refreshAttentionFixture(page);
  const newlyOnline = create.getByRole("checkbox", { name: "offline", exact: true });
  await newlyOnline.waitFor();
  assert(await builder.isChecked());
  assert(!(await reviewer.isChecked()));
  assert(!(await newlyOnline.isChecked()));
  await create.getByRole("button", { name: "Create goal" }).click();
  await board.getByText("Waiting for plan", { exact: true }).waitFor();
  const created = calls.find(({ request }) => request.command?.kind === "create").request;
  assert.equal(created.workspace_id, fixture.workspace);
  assert.match(created.command.plan_id, uuid);
  assert.deepEqual(created.command.team, ["builder"]);
  await board.getByText(/daedalus-ctl agent plan status/).waitFor();

  const build = {
    spec: { id: "build", assignee: "builder", goal: "Build patch", done_when: "Checks pass",
      dependencies: [], access: "write", expected_outputs: ["Patch commit"] },
    status: "waiting_on_prerequisites", attempts: [], recoveries: [],
  };
  const review = {
    spec: { id: "review", assignee: "planner", goal: "Review patch", done_when: "Record verdict",
      dependencies: ["build"], access: "read", expected_outputs: ["Verdict"] },
    status: "waiting_on_prerequisites", attempts: [], recoveries: [],
  };
  Object.assign(state.plans.active, { revision: 1, status: "awaiting_approval", tasks: [build, review] });
  state.eventGap = true;
  const attention = board.getByRole("region", { name: "Needs you", exact: true });
  await attention.getByRole("button", { name: "Review revision", exact: true }).click();
  assert(await board.getByRole("button", { name: "Open lead terminal", exact: true }).isVisible());
  const planDetails = board.getByRole("button", { name: "Hide plan details", exact: true });
  assert(await planDetails.evaluate((button) => button === document.activeElement));
  await planDetails.click();
  await board.getByRole("button", { name: "Goals", exact: true }).click();
  await board.getByRole("button", { name: "Review revision 1", exact: true }).click();
  const buildDetails = board.getByRole("button", { name: "Write · builder · Build patch", exact: true });
  const reviewDetails = board.getByRole("button", { name: "Read-only · planner · Review patch", exact: true });
  await buildDetails.click();
  await board.getByText("Patch commit", { exact: true }).waitFor();
  await reviewDetails.click();
  await board.getByText("Record verdict", { exact: true }).waitFor();
  assert.match(await reviewDetails.textContent(), /^Read-only/);
  assert.match(await buildDetails.textContent(), /^Write/);
  assert.equal(await board.getByText("Patch commit", { exact: true }).count(), 0);
  await board.getByRole("button", { name: "Send back" }).click();
  const feedback = board.getByRole("region", { name: "Send back revision 1", exact: true });
  await feedback.getByLabel("Feedback").fill("Include a second check");
  await feedback.getByRole("button", { name: "Send back" }).click();
  await board.getByText("Include a second check", { exact: false }).waitFor();
  Object.assign(state.plans.active, { revision: 2, status: "awaiting_approval", feedback: null });
  state.eventGap = true;
  await board.getByRole("button", { name: "Approve revision 2" }).waitFor();
  state.nextApprovalRevision = { revision: 3, tasks: [
    { ...build, spec: { ...build.spec, done_when: "Both checks pass" } }, review,
  ] };
  await board.getByRole("button", { name: "Approve revision 2" }).click();
  await board.getByRole("button", { name: "Approve revision 3" }).waitFor();
  await buildDetails.click();
  await board.getByText("Both checks pass", { exact: true }).waitFor();
  assert.equal(state.plans.active.approval, null);
  await board.getByRole("button", { name: "Approve revision 3" }).click();
  await board.getByRole("heading", { name: "Ready", exact: false }).waitFor();
  assert.deepEqual(calls.filter(({ request }) => request.command?.kind === "approve")
    .map(({ request }) => request.command.revision), [2, 3]);
});

test("Agent Board retains task details and requires confirmation to recover an uncertain write", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, calls, state } = await start(t, workspace);
  await page.setViewportSize({ width: 390, height: 780 });
  state.board.participants = [
    { name: "planner", pane: fixture.pane, online: true },
    { name: "builder", pane: secondPane, online: true },
  ];
  const planId = "88888888-8888-4888-8888-888888888888";
  const attemptId = "99999999-9999-4999-8999-999999999999";
  state.plans.active = {
    id: planId, lead: "planner", team: ["builder"], goal: "Ship verified patch", status: "running", revision: 2,
    approval: { revision: 2, origin: "http" }, feedback: null, cancellation_reason: null,
    tasks: [{
      spec: { id: "prepare", goal: "Prepare patch", assignee: "planner", access: "read",
        done_when: "Collect evidence", dependencies: [], expected_outputs: [] },
      status: "done", recoveries: [], attempts: [{
        id: "77777777-7777-4777-8777-777777777777", assignee: "planner", pane: fixture.pane, outcome: "completed",
        result: { summary: "Evidence attached", artifacts: [{ kind: "git_commit", value: "abcdef1" }] },
      }],
    }, {
      spec: { id: "build", goal: "Build patch", assignee: "builder", access: "write",
        done_when: "Checks pass", dependencies: ["prepare"], expected_outputs: ["Patch commit"] },
      status: "interrupted", recoveries: [], attempts: [{
        id: attemptId, assignee: "builder", pane: secondPane, outcome: null, result: null,
      }],
    }, {
      spec: { id: "review", goal: "Review patch", assignee: "planner", access: "read",
        done_when: "Record verdict", dependencies: ["build"], expected_outputs: [] },
      status: "waiting_on_prerequisites", attempts: [], recoveries: [],
    }],
  };
  state.plans.write_holds = [{ pane: secondPane, can_confirm: false }];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "View plan details" }).click();
  await board.getByRole("region", { name: "Goal details", exact: true }).waitFor({ timeout: 1000 });
  assert.equal(await board.getByLabel("Standalone tasks for").isVisible(), false);
  assert.equal(await board.evaluate((dialog) => dialog.scrollWidth <= dialog.clientWidth), true);
  const details = board.getByRole("button", { name: "Write · builder · Build patch" });
  await details.focus();
  await page.keyboard.press("Enter");
  assert.equal(await details.getAttribute("aria-expanded"), "true");
  assert.equal(await board.getByRole("region", { name: "Task details · Build patch", exact: true }).count(), 1);
  assert.equal(await details.evaluate((control) => document.activeElement === control), true);
  await board.getByRole("heading", { name: "Prerequisite results" }).waitFor();
  await board.getByText("abcdef1", { exact: true }).waitFor();
  await board.getByText("Stop the previous write terminal", { exact: false }).waitFor();
  assert.equal(await board.getByRole("button", { name: "Reassign" }).isDisabled(), true);

  state.plans.write_holds[0].can_confirm = true;
  state.eventGap = true;
  await board.getByText("The previous write terminal’s status is uncertain", { exact: false }).waitFor();
  assert.equal(await details.evaluate((control) => document.activeElement === control), true);
  await board.getByRole("button", { name: "Reassign" }).click();
  const recover = board.getByRole("region", { name: "Reassign task", exact: true });
  await recover.getByRole("button", { name: "Reassign" }).click();
  assert(!calls.some(({ request }) => request.command?.kind === "recover"));
  const touch = await page.context().newCDPSession(page);
  await touch.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  const confirmStopped = recover.getByRole("checkbox", { name: /confirm the previous write terminal/ });
  assert((await confirmStopped.locator("..").boundingBox()).height >= 44);
  await touch.send("Emulation.setTouchEmulationEnabled", { enabled: false });
  await confirmStopped.check();
  await recover.getByRole("button", { name: "Reassign" }).click();
  await board.getByText("Task reassigned.").waitFor();
  assert.deepEqual(calls.find(({ request }) => request.command?.kind === "recover").request.command, {
    kind: "recover", plan_id: planId, task_id: "build", attempt_id: attemptId, assignee: "planner", confirm_stopped: true,
  });

  await board.getByRole("button", { name: "Teammate · builder · Open pane" }).click();
  await board.waitFor({ state: "hidden" });
  await poll(() => calls.some(({ request }) => request.action === "terminal.updates" && request.pane_id === secondPane));
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  await board.getByRole("button", { name: "Cancel plan" }).click();
  const cancel = board.getByRole("region", { name: "Cancel plan", exact: true });
  await cancel.getByLabel("Reason").fill("Review follows in a successor goal");
  await cancel.getByRole("button", { name: "Cancel plan" }).click();
  await board.getByRole("button", { name: "Plan history" }).click();
  await board.getByText("Review follows in a successor goal", { exact: false }).waitFor();
  await board.getByRole("button", { name: "Hide plan details · Ship verified patch", exact: true }).waitFor();
  await board.getByRole("button", { name: "Read-only · planner · Prepare patch" }).click();
  await board.getByText("abcdef1", { exact: true }).waitFor();
  assert.equal(await board.getByRole("button", { name: "Cancel plan" }).count(), 0);
});

test("repository creation uses its reviewed payload and status actions keep journal cursors", async (t) => {
  const { page, calls, state } = await start(t, null);
  await page.getByRole("heading", { name: "No workspaces open", exact: true }).waitFor();
  await page.getByRole("button", { name: "Sharing", exact: true }).click();
  const sharing = page.getByRole("dialog", { name: "Workspace settings" });
  await sharing.getByLabel("Directory on daemon host").fill("/fixture/new");
  await sharing.getByRole("radio", { name: "Repository configuration" }).check();
  await sharing.getByLabel("Link to repository for updates").check();
  await sharing.getByRole("button", { name: "Preview import" }).click();
  await sharing.getByRole("region", { name: "Proposed setup" }).getByText("Focused agent", { exact: true }).waitFor();
  await sharing.getByRole("button", { name: "Create reviewed workspace" }).click();
  await sharing.getByText("Workspace created from the reviewed settings.").waitFor();
  assert.deepEqual(state.appliedCreation, { root_dir: "/fixture/new", linked: true, incoming: { ...state.settings.document, name: "Shared checkout" } });
  await sharing.getByRole("button", { name: "Back", exact: true }).click();
  await sharing.getByRole("button", { name: "Import / export", exact: true }).waitFor();
  await sharing.getByRole("button", { name: "Close", exact: true }).click();
  state.workspace = { ...state.workspace, panes: userWorkspace.panes };
  await page.getByRole("button", { name: "Refresh", exact: true }).click();
  await page.getByRole("button", { name: "Workspace actions" }).click();
  await page.getByRole("button", { name: "Manage status" }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const status = settings.getByRole("region", { name: "Publish workspace status", exact: true });
  await status.getByLabel("Source", { exact: true }).fill("ci");
  await status.getByLabel("Level").selectOption("ok");
  await status.getByLabel("Label", { exact: true }).fill("Verified");
  await status.getByLabel("Detail").fill("Checks passed");
  await status.getByLabel("Agent terminal").selectOption(fixture.pane);
  await status.getByRole("button", { name: "Publish status" }).click();
  await settings.getByText("Status published.", { exact: true }).waitFor();
  await status.getByRole("combobox", { name: "Agent state", exact: true }).selectOption("thinking");
  await status.getByRole("button", { name: "Set agent state" }).click();
  await settings.getByText("Agent state updated.", { exact: true }).waitFor();
  await status.getByRole("button", { name: "Clear Verified · ci" }).press("Enter");
  await settings.getByText("Status cleared.", { exact: true }).waitFor();
  assert(await status.getByLabel("Source", { exact: true })
    .evaluate((node) => node === document.activeElement));
  await settings.getByRole("button", { name: "Close", exact: true }).click();
  await page.getByRole("button", { name: "Activity", exact: true }).click();
  const activity = page.getByRole("dialog", { name: "Workspace activity" });
  await activity.getByText(/External status cleared/).waitFor();
  recordFixtureActivity(state, fixture.workspace, fixtureAgentOutput());
  await activity.getByRole("button", { name: "Check for new activity" }).click();
  await activity.getByRole("button", { name: "View recorded output", exact: true }).waitFor();
  await poll(() => calls.filter(({ request }) => request.action === "workspace.activity").length === 3);
  const history = calls.filter(({ request }) => request.action === "workspace.activity");
  assert.deepEqual(history[2].request.after, { epoch: fixture.workspace, seq: 3 });
  const writes = calls.filter(({ request }) => request.action.startsWith("status.")).map(({ request }) => request);
  assert.deepEqual(writes.map(({ action }) => action), ["status.publish", "status.set_agent", "status.clear"]);
  assert.equal(writes[0].detail, "Checks passed");
  assert.equal(writes[1].pane_id, fixture.pane);
  assert.equal(writes[2].source, "ci");
});

test("a delayed Agent preflight cannot publish into a reopened status form", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let delayed = false;
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, calls } = await start(t, workspace, suppressBackgroundWorkspacePoll);
  const open = async () => {
    await page.getByRole("button", { name: "Workspace actions" }).click();
    await page.getByRole("button", { name: "Manage status" }).click();
  };
  await open();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const feedback = settings.locator("#diagnostics-footer").getByRole("status");
  assert.equal(await feedback.count(), 1);
  await page.setViewportSize({ width: 320, height: 360 });
  const status = settings.getByRole("region", { name: "Publish workspace status", exact: true });
  const picker = status.getByLabel("Agent terminal");
  const submit = status.getByRole("button", { name: "Set agent state" });
  await picker.selectOption(secondPane);
  await page.waitForFunction(() => !stateFlight);
  await page.route("**/api/v2/actions/workspace.state", async (route) => {
    const response = await route.fetch();
    if (!delayed) {
      delayed = true;
      await held;
      await route.fulfill({ response, headers: { "x-fixture-held": "true" } });
    } else await route.fulfill({ response });
  });
  await submit.click();
  await poll(() => delayed);
  await settings.getByText("Updating workspace status…", { exact: true }).waitFor();
  await settings.evaluate((dialog) => {
    dialog.scrollTop = 0;
    dialog.querySelector("#settings-content").scrollTop = 0;
  });
  assert(await feedback.evaluate((node) => {
    const bounds = node.getBoundingClientRect();
    return bounds.top >= 0 && bounds.bottom <= innerHeight;
  }));
  assert(await settings.evaluate((dialog) =>
    dialog.getBoundingClientRect().bottom -
    dialog.querySelector("#diagnostics-footer").getBoundingClientRect().bottom <= 2));
  assert(await picker.evaluate((node) => node === document.activeElement));
  await settings.getByRole("button", { name: "Back", exact: true }).click();
  await settings.getByRole("button", { name: "Workspace status", exact: true }).click();
  await picker.selectOption(fixture.pane);
  assert(await submit.isDisabled());
  assert.equal(await feedback.textContent(), "Waiting for the previous status update…");
  const late = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
  release();
  await afterBrowserReply(page, await late);
  await page.waitForFunction(() => !document.querySelector("#submit-agent-state").disabled);
  assert.equal(await feedback.textContent(), "");
  assert.equal(await picker.inputValue(), fixture.pane);
  assert(!calls.some(({ request }) => request.action === "status.set_agent"));
  await submit.click();
  await settings.getByText("Agent state updated.", { exact: true }).waitFor();
  assert.deepEqual(calls.filter(({ request }) => request.action === "status.set_agent")
    .map(({ request }) => request.pane_id), [fixture.pane]);
});

for (const heldAction of ["workspace.state", "status.publish"]) {
  test(`status feedback rejects a delayed ${heldAction} from the previous daemon`, async (t) => {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    const { page, state, calls } = await start(t, userWorkspace, suppressBackgroundWorkspacePoll);
    await page.getByRole("button", { name: "Workspace actions" }).click();
    await page.getByRole("button", { name: "Manage status" }).click();
    const settings = page.getByRole("dialog", { name: "Workspace settings" });
    const status = settings.getByRole("region", { name: "Publish workspace status", exact: true });
    await status.getByLabel("Agent terminal").selectOption(fixture.pane);
    await status.getByLabel("Source", { exact: true }).fill("ci");
    await status.getByLabel("Label", { exact: true }).fill("Verified");
    await page.waitForFunction(() => !stateFlight);
    let awaiting = false;
    await page.route(`**/api/v2/actions/${heldAction}`, async (route) => {
      const response = await route.fetch();
      awaiting = true;
      await held;
      await route.fulfill({ response, headers: { ...response.headers(), "x-fixture-held": "true" } });
    }, { times: 1 });
    await settings.getByRole("button", {
      name: heldAction === "workspace.state" ? "Set agent state" : "Publish status",
    }).click();
    await poll(() => awaiting);
    const nextEpoch = "77777777-7777-4777-8777-777777777777";
    state.daemonCursor = { ...fixture.cursor, epoch: nextEpoch };
    await page.evaluate(() => Promise.all([refreshWorkspace(true), refreshEvents()]));
    await page.waitForFunction((epoch) => daemonEpoch === epoch && eventCursor?.epoch === epoch, nextEpoch);
    const late = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
    release();
    await afterBrowserReply(page, await late);
    const feedback = settings.locator("#status-editor-feedback");
    await page.waitForFunction(() => !document.querySelector("#submit-external-status").disabled);
    assert.match(await feedback.textContent(), /Check the current status before retrying/);
    assert.equal(await feedback.getAttribute("data-error"), "true");
    assert(!calls.some(({ request }) => request.action === "status.set_agent"));
    assert(await page.evaluate((epoch) => daemonEpoch === epoch, nextEpoch));
  });
}

test("Workspace status keeps the external status draft on Back and resets in a fresh dialog", async (t) => {
  const { page, calls } = await start(t);
  const open = async () => {
    await page.getByRole("button", { name: "Workspace actions" }).click();
    await page.getByRole("button", { name: "Manage status" }).click();
  };
  await open();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const form = settings.getByRole("form", { name: "External status", exact: true });
  const source = form.getByLabel("Source", { exact: true });
  const label = form.getByLabel("Label", { exact: true });
  const detail = form.getByLabel("Detail", { exact: true });
  const level = form.getByLabel("Level", { exact: true });
  const publish = form.getByRole("button", { name: "Publish status", exact: true });
  assert.equal(await source.inputValue(), "desktop.manual");

  await source.fill("   ");
  await label.fill("Valid label");
  await publish.click();
  assert(await source.evaluate((control) => !control.validity.valid && document.activeElement === control));
  await source.fill("ci.manual");
  await label.fill("   ");
  await publish.click();
  assert(await label.evaluate((control) => !control.validity.valid && document.activeElement === control));
  assert(!calls.some(({ request }) => request.action === "status.publish"));

  await label.fill("Release candidate");
  await detail.fill("Review the package");
  await level.selectOption("warn");
  await settings.getByRole("button", { name: "Back", exact: true }).click();
  await settings.getByRole("button", { name: "Workspace status", exact: true }).click();
  assert.equal(await source.inputValue(), "ci.manual");
  assert.equal(await label.inputValue(), "Release candidate");
  assert.equal(await detail.inputValue(), "Review the package");
  assert.equal(await level.inputValue(), "warn");
  assert(!calls.some(({ request }) => request.action === "status.publish"));

  await publish.click();
  await settings.getByText("Status published.", { exact: true }).waitFor();
  const writes = calls.filter(({ request }) => request.action === "status.publish");
  assert.deepEqual(writes.map(({ request }) => [request.source, request.label, request.detail, request.level]),
    [["ci.manual", "Release candidate", "Review the package", "warn"]]);

  await settings.getByRole("button", { name: "Close", exact: true }).click();
  await open();
  assert.equal(await source.inputValue(), "desktop.manual");
  assert.equal(await label.inputValue(), "");
  assert.equal(await detail.inputValue(), "");
  assert.equal(await level.inputValue(), "info");
});

test("Workspace status starts with the current Agent and keeps a state draft across refreshes", async (t) => {
  const [agent, runner] = userWorkspace.panes;
  const primary = { ...agent, session_name: "Primary Agent", agent_state: "thinking" };
  const review = { ...agent, id: spawnedPane, session_name: "Review Agent", agent_state: "waiting_for_approval" };
  const workspace = { ...userWorkspace, panes: [primary, review, runner] };
  const { page, state, calls } = await start(t, workspace);
  await page.setViewportSize({ width: 1100, height: 800 });
  const tabs = page.getByRole("navigation", { name: "Terminals" });
  await tabs.getByRole("button", { name: "Primary Agent", exact: true }).click();
  await tabs.getByRole("button", { name: "Runner", exact: true }).click();
  await page.getByRole("button", { name: "Workspace actions" }).click();
  await page.getByRole("button", { name: "Manage status" }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const status = settings.getByRole("region", { name: "Publish workspace status", exact: true });
  const picker = status.getByRole("combobox", { name: "Agent terminal", exact: true });
  const draft = status.getByRole("combobox", { name: "Agent state", exact: true });
  const valueLeft = async (control) => (await control.boundingBox()).x;
  const sourceColumn = await valueLeft(status.getByLabel("Source", { exact: true }));
  for (const control of [
    status.getByLabel("Label", { exact: true }),
    status.getByLabel("Detail", { exact: true }),
    status.getByLabel("Level", { exact: true }),
    status.locator("#status-agent-display"),
    draft,
  ]) {
    assert.equal(await valueLeft(control), sourceColumn);
  }
  assert.equal(await picker.inputValue(), primary.id);
  assert.equal(await draft.inputValue(), "thinking");
  await picker.selectOption(review.id);
  assert.equal(await draft.inputValue(), "waiting_for_approval");
  const submit = status.getByRole("button", { name: "Set agent state", exact: true });
  for (const width of [744, 390, 320]) {
    await page.setViewportSize({ width, height: 720 });
    assert((await draft.boundingBox()).y < (await submit.boundingBox()).y);
    assert(await draft.evaluate((node) => {
      const style = getComputedStyle(node);
      const canvas = document.createElement("canvas").getContext("2d");
      canvas.font = style.fontSize + " " + style.fontFamily;
      const available = node.clientWidth - parseFloat(style.paddingInlineStart) - parseFloat(style.paddingInlineEnd);
      return canvas.measureText(node.selectedOptions[0].textContent).width <= available;
    }), `Agent state fits at ${width}px`);
  }
  await page.setViewportSize({ width: 1100, height: 800 });
  await draft.selectOption("error");

  state.workspace = { ...workspace, panes: [primary, { ...review, agent_state: "idle" }, runner] };
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await picker.inputValue(), review.id);
  assert.equal(await draft.inputValue(), "error");
  await settings.getByRole("button", { name: "Back", exact: true }).click();
  await settings.getByRole("button", { name: "Workspace status", exact: true }).click();
  assert.equal(await picker.inputValue(), review.id);
  assert.equal(await draft.inputValue(), "error");
  assert(!calls.some(({ request }) => request.action === "status.set_agent"));
  await status.getByRole("button", { name: "Set agent state", exact: true }).click();
  await settings.getByText("Agent state updated.", { exact: true }).waitFor();
  const writes = calls.filter(({ request }) => request.action === "status.set_agent");
  assert.deepEqual(writes.map(({ request }) => [request.pane_id, request.state]), [[review.id, "error"]]);
});

test("Workspace status cannot retarget an open Settings dialog to a replacement workspace", async (t) => {
  const { page, state, calls } = await start(t);
  await page.getByRole("button", { name: "Workspace actions" }).click();
  await page.getByRole("button", { name: "Manage status" }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const replacement = "88888888-8888-4888-8888-888888888888";
  state.workspace = { ...userWorkspace, id: replacement,
    panes: userWorkspace.panes.map((pane) => ({ ...pane, workspace_id: replacement })) };
  await page.evaluate(() => refreshWorkspace(true));
  await page.waitForFunction((id) => activeWorkspace?.id === id, replacement);
  await settings.getByRole("button", { name: "Back", exact: true }).click();
  await settings.getByRole("button", { name: "Workspace status", exact: true }).click();
  for (const name of ["Publish status", "Clear source", "Set agent state"]) {
    assert(await settings.getByRole("button", { name, exact: true }).isDisabled());
  }
  await settings.getByText("Workspace changed. Reopen Settings to edit status.", { exact: true }).waitFor();
  assert(!calls.some(({ request }) => request.action.startsWith("status.")));
  await settings.getByRole("button", { name: "Close", exact: true }).click();
  await page.getByRole("button", { name: "Workspace actions" }).click();
  await page.getByRole("button", { name: "Manage status" }).click();
  assert(await settings.getByRole("button", { name: "Publish status", exact: true }).isEnabled());
  assert(await settings.getByRole("button", { name: "Set agent state", exact: true }).isEnabled());
});

test("Workspace status keeps the Agent picker usable when the roster changes on a phone", async (t) => {
  const [agent, runner] = userWorkspace.panes;
  const name = "ReleaseVerificationAgentWithAnUnbrokenNameThatMustRemainReadableOnPhones";
  const { page, state } = await start(t, { ...userWorkspace, panes: [runner] });
  await page.setViewportSize({ width: 320, height: 480 });
  await page.getByRole("button", { name: "Workspace actions" }).click();
  await page.getByRole("button", { name: "Manage status" }).click();
  const status = page.getByRole("region", { name: "Publish workspace status", exact: true });
  const empty = status.getByText("No agent terminal available.", { exact: true });
  const picker = status.getByRole("combobox", { name: "Agent terminal", exact: true });
  const source = status.getByRole("textbox", { name: "Source", exact: true });
  assert.equal(await empty.count(), 1);
  assert(await empty.isVisible());
  assert.equal(await picker.count(), 0);
  assert(await status.getByRole("button", { name: "Publish status" }).isEnabled());
  await source.fill("ci.fixture");

  state.workspace = { ...userWorkspace, panes: [{ ...agent, session_name: name }, runner] };
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await picker.inputValue(), agent.id);
  await picker.scrollIntoViewIfNeeded();
  assert(await picker.evaluate((node) => {
    const bounds = node.getBoundingClientRect();
    return bounds.height >= 44 &&
      document.elementFromPoint(bounds.right - 18, bounds.top + bounds.height / 2) === node;
  }));
  const selection = status.locator("#status-agent-selection");
  const label = name + " · " + agent.id.slice(0, 8);
  assert.equal(await selection.textContent(), label);
  assert(await selection.evaluate((node) => {
    const text = document.createRange();
    text.selectNodeContents(node);
    return text.getClientRects().length > 1 && node.scrollWidth <= node.clientWidth;
  }));
  await status.getByRole("combobox", { name: "Agent state", exact: true }).focus();
  state.workspace = { ...userWorkspace, panes: [runner] };
  await page.evaluate(() => refreshWorkspace(true));
  assert(await empty.isVisible());
  assert(await source.evaluate((node) => node === document.activeElement));
  assert.equal(await source.inputValue(), "ci.fixture");

  state.workspace = { ...userWorkspace, panes: [{ ...agent, session_name: name }, runner] };
  await page.evaluate(() => refreshWorkspace(true));
  assert(await status.getByRole("button", { name: "Set agent state" }).isDisabled());
  assert.equal(await selection.textContent(), label + " · unavailable");

  const duplicate = { ...agent, id: agent.id.slice(0, 8) + "-ffff-4fff-8fff-ffffffffffff", session_name: name };
  state.workspace = { ...userWorkspace, panes: [{ ...agent, session_name: name }, duplicate, runner] };
  await page.evaluate(() => refreshWorkspace(true));
  const labels = await picker.locator("option").allTextContents();
  assert.equal(new Set(labels.slice(1)).size, 2);
  assert(labels.slice(1).every((choice) => choice.length > label.length));
  await page.emulateMedia({ forcedColors: "active" });
  assert.equal(await picker.evaluate((node) => getComputedStyle(node).opacity), "1");
  await picker.press("ArrowDown");
  assert([agent.id, duplicate.id].includes(await picker.inputValue()));
});

for (const refreshBeforeSubmit of [false, true]) {
  test(`Manage status requires a new Agent choice after the selected terminal exits (${refreshBeforeSubmit ? "refresh" : "submit"})`, async (t) => {
    const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
    const { page, calls, state } = await start(t, workspace);
    await page.getByRole("button", { name: "Workspace actions" }).click();
    await page.getByRole("button", { name: "Manage status" }).click();
    const status = page.getByRole("region", { name: "Publish workspace status", exact: true });
    const picker = status.getByLabel("Agent terminal");
    const submit = status.getByRole("button", { name: "Set agent state" });
    await picker.selectOption(secondPane);
    await status.getByRole("combobox", { name: "Agent state", exact: true }).selectOption("thinking");
    state.workspace = { ...workspace, panes: workspace.panes.map((pane) =>
      pane.id === secondPane ? { ...pane, status: { Exited: { exit_code: 0 } } } : pane) };
    if (refreshBeforeSubmit) await page.evaluate(() => refreshWorkspace(true));
    else {
      await submit.click();
      await page.getByText("Select an available agent terminal.", { exact: true }).waitFor();
      assert.equal(await page.locator("#status-editor-feedback").getAttribute("data-error"), "true");
    }
    assert(await submit.isDisabled());
    const unavailable = "Agent · " + secondPane.slice(0, 8) + " · unavailable";
    assert.equal(await picker.locator("option:checked").textContent(), unavailable);
    assert(!calls.some(({ request }) => request.action === "status.set_agent"));
    state.workspace = workspace;
    await page.evaluate(() => refreshWorkspace(true));
    const settings = page.getByRole("dialog", { name: "Workspace settings" });
    await settings.getByRole("button", { name: "Back", exact: true }).click();
    await settings.getByRole("button", { name: "Workspace status", exact: true }).click();
    assert(await submit.isDisabled());
    assert.equal(await picker.locator("option:checked").textContent(), unavailable);
    await picker.selectOption(fixture.pane);
    await submit.click();
    await page.getByText("Agent state updated.", { exact: true }).waitFor();
    assert.deepEqual(calls.filter(({ request }) => request.action === "status.set_agent")
      .map(({ request }) => request.pane_id), [fixture.pane]);
  });
}

test("Agent Board registration is above the roster and opens a compact editor on phones", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, state, calls } = await start(t, workspace);
  state.board.participants = Array.from({ length: 14 }, (_, index) => ({
    name: `reviewer-${String(index + 1).padStart(2, "0")}`, pane: `offline-${index}`, online: false,
  }));
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 320, height: 640 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const participants = board.getByRole("region", { name: "Participants", exact: true });
  await board.getByRole("button", { name: "Participants", exact: true }).click();
  const entry = participants.getByRole("button", { name: "Register participant · Agent 2", exact: true });
  const reviewer = participants.getByRole("heading", { name: "reviewer-01", exact: true });
  await reviewer.waitFor();
  assert.equal(await board.getByLabel("Participant name").count(), 0);
  assert((await entry.boundingBox()).y < (await reviewer.boundingBox()).y);
  assert.equal((await entry.boundingBox()).height, 29);
  assert(await participants.evaluate((node) => node.scrollWidth <= node.clientWidth));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.setViewportSize({ width: 480, height: 640 });
    await page.screenshot({ path: join(capture, "browser-agent-board-registration-entries.png") });
  }
  await page.setViewportSize({ width: 320, height: 640 });
  await entry.press("Enter");
  const editor = board.getByRole("region", { name: "Register participant", exact: true });
  assert.equal(await editor.getByLabel("Agent terminal").inputValue(), secondPane);
  const confirm = await editor.getByRole("button", { name: "Register participant", exact: true }).boundingBox();
  assert(confirm.y + confirm.height >= 608 && confirm.y + confirm.height <= 640);
  await editor.getByLabel("Participant name").fill("review-worker");
  if (capture) {
    await page.setViewportSize({ width: 480, height: 640 });
    await page.screenshot({ path: join(capture, "browser-agent-board-registration-editor.png") });
  }
  await editor.getByRole("button", { name: "Cancel", exact: true }).press("Enter");
  assert(await entry.evaluate((node) => document.activeElement === node));
  assert.equal(calls.filter(({ request }) => request.action === "agent.join").length, 0);
});

test("participant registration keeps an Agent unavailable after another participant binds it", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, calls, state } = await start(t, workspace);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Participants", exact: true }).click();
  await board.getByRole("button", { name: "Register participant · Agent 2", exact: true }).click();
  const editor = board.getByRole("region", { name: "Register participant", exact: true });
  const picker = editor.getByLabel("Agent terminal");
  const submit = editor.getByRole("button", { name: "Register participant", exact: true });
  await editor.getByLabel("Participant name").fill("reviewed-worker");
  assert.equal(await picker.inputValue(), secondPane);
  state.board.participants = [{ name: "other", pane: secondPane, online: true }];
  await page.evaluate(() => document.dispatchEvent(new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
  await page.waitForFunction(() => document.getElementById("board-operation-submit").disabled);
  assert.match(await picker.locator("option:checked").textContent(), /Agent 2 · unavailable/);
  // Exercise preflight even if a synthetic submission bypasses the required select.
  await submit.evaluate((control) => control.form.dispatchEvent(new Event("submit", { cancelable: true, bubbles: true })));
  await board.getByText("Choose an open, unbound Agent terminal.").waitFor();
  assert(!calls.some(({ request }) => request.action === "agent.join"));
  await picker.selectOption(fixture.pane);
  await submit.click();
  await board.getByRole("heading", { name: "reviewed-worker", exact: true }).waitFor();
  assert.deepEqual(calls.filter(({ request }) => request.action === "agent.join")
    .map(({ request }) => request.pane), [fixture.pane]);
});

test("Agent Board registration ignores a preflight error after Cancel opens a new editor", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, calls } = await start(t, workspace);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Participants", exact: true }).click();
  const entry = (pane) => board.locator(`#board-registration button[data-focus-key="${pane}"]`);
  await entry(fixture.pane).click();
  const editor = board.getByRole("region", { name: "Register participant", exact: true });
  await editor.getByLabel("Participant name").fill("first-draft");
  let release;
  let verifying = false;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const route = "**/api/v2/actions/workspace.state";
  await page.route(route, async (request) => {
    verifying = true;
    await held;
    await request.fulfill({ status: 500, headers: { "x-fixture-held": "true" },
      json: { error: { code: "io_error", message: "Old registration preflight failed." } } });
  }, { times: 1 });
  await editor.getByRole("button", { name: "Register participant", exact: true }).click();
  await poll(() => verifying);
  const pending = editor.getByRole("status");
  assert.equal(await pending.textContent(), "Submitting…");
  assert(await pending.evaluate((node) => !node.closest('[aria-busy="true"]')));
  const submit = editor.getByRole("button", { name: "Register participant", exact: true });
  assert(await submit.isDisabled());
  assert(await submit.evaluate((node) => node === document.activeElement));
  await editor.getByRole("button", { name: "Cancel", exact: true }).click();
  await entry(secondPane).click();
  await editor.getByLabel("Participant name").fill("second-draft");
  const response = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
  release();
  await afterBrowserReply(page, await response);
  await page.waitForFunction(() => !document.getElementById("board-operation-submit").hasAttribute("aria-disabled"));
  assert(await submit.isEnabled());
  assert.equal(await pending.textContent(), "");
  assert.equal(await board.getByText("Old registration preflight failed.", { exact: true }).count(), 0);
  assert.equal(await editor.getByLabel("Participant name").inputValue(), "second-draft");
  assert.equal(await editor.getByLabel("Agent terminal").inputValue(), secondPane);
  assert(!calls.some(({ request }) => request.action === "agent.join"));
});

test("saved terminal argument vectors survive browser settings and setup review", async (t) => {
  const assignments = [
    { id: "empty", name: "Empty argument", role: "runner", argv: ["cargo", ""] },
    { id: "multiline", name: "Multiline argument", role: "service", argv: ["node", "one\ntwo", "raw\r\nline"] },
  ];
  const { page, calls, state } = await start(t, { ...userWorkspace, setup: assignments });
  state.settings.document.assignments = assignments;
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByLabel("Workspace name").fill("New workspace name");
  await settings.getByRole("button", { name: "Save shared settings" }).click();
  await settings.getByText("Shared settings saved.").waitFor();
  assert.deepEqual(state.settings.document.assignments, assignments);
  assert(!calls.some(({ request }) => request.action === "setup.save_and_launch"));
  await settings.getByRole("button", { name: "Close", exact: true }).click();
  await page.getByRole("button", { name: "Workspace actions" }).click();
  await page.getByRole("button", { name: "Review saved setup" }).click();
  const review = page.getByRole("dialog", { name: "Review setup" });
  await review.getByRole("button", { name: "Save without starting terminals", exact: true }).click();
  await poll(() => state.launches === 1);
  assert.deepEqual(calls.find(({ request }) => request.action === "setup.save_and_launch").request.assignments, assignments);
  await review.getByRole("button", { name: "Load current setup" }).click();
  await review.getByText("Command details", { exact: true }).click();
  await review.getByLabel("Development server argument 1", { exact: true }).fill("new\nvalue");
  await review.getByRole("group", { name: "Development server" }).getByRole("button", { name: "Add argument" }).click();
  await review.getByRole("button", { name: "Save without starting terminals", exact: true }).click();
  await poll(() => state.launches === 2);
  assert.deepEqual(calls.filter(({ request }) => request.action === "setup.save_and_launch").at(-1).request.assignments[1].argv,
    ["node", "new\nvalue", "raw\r\nline", ""]);
});

for (const mode of ["open preset", "marked presets", "save only"]) {
  test(`Launch presets respect the ${mode} choice`, async (t) => {
    const assignments = [
      { id: "agent", name: "Review Agent", role: "agent", argv: ["cat"] },
      { id: "runner", name: "Checks", role: "runner", argv: ["cargo", "test"] },
    ];
    const { page, calls, state } = await start(t, { ...userWorkspace, setup: assignments });
    state.settings.document.assignments = assignments;
    await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
    const settings = page.getByRole("dialog", { name: "Workspace settings" });
    await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
    const agent = settings.getByRole("button", { name: "Review Agent · Agent", exact: true });
    const runner = settings.getByRole("button", { name: "Checks · Runner", exact: true });
    if (mode !== "open preset") {
      await agent.click();
      await settings.getByRole("checkbox", { name: "Launch after saving" }).check();
    }
    await runner.click();
    if (mode === "marked presets") {
      await settings.getByRole("checkbox", { name: "Launch after saving" }).check();
    } else if (mode === "save only") {
      await settings.getByRole("textbox", { name: "Assignment name" }).fill("Updated checks");
    }
    await settings.getByRole("button", {
      name: mode === "save only" ? "Save shared settings" : "Save & launch", exact: true,
    }).click();
    await poll(() => calls.some(({ request }) => request.action === "setup.save_and_launch"));
    const writes = calls.filter(({ request }) => request.action === "setup.save_and_launch");
    assert.deepEqual(writes.map(({ request }) => request.launch),
      [mode === "open preset" ? ["runner"] : mode === "marked presets" ? ["agent", "runner"] : []]);
  });
}

test("Launch presets keep plain Save open with safe focus and no launch", async (t) => {
  const assignments = [
    { id: "agent", name: "Review", role: "agent", argv: ["cat"] },
    { id: "runner", name: "Checks", role: "runner", argv: ["cargo", "test"] },
  ];
  const { page, calls, state } = await start(t, { ...userWorkspace, setup: assignments });
  // The daemon serializes saved assignment keys in this order.
  state.settings.document.assignments = assignments.map(({ argv, id, name, role }) => ({ argv, id, name, role }));
  state.launches = 1;
  await page.setViewportSize({ width: 320, height: 640 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  const position = settings.locator("#settings-launch-position");
  await position.waitFor();
  assert.equal(await position.textContent(), "1 of 2");
  const name = settings.getByRole("textbox", { name: "Assignment name" });
  const marked = settings.getByRole("checkbox", { name: "Launch after saving" });
  const save = settings.getByRole("button", { name: "Save shared settings" });
  const status = settings.locator("#settings-actions").getByRole("status").filter({ hasText: "Shared settings saved." });
  const originalPaneCount = state.workspace.panes.length;

  await settings.getByRole("button", { name: "Checks · Runner", exact: true }).click();
  assert.equal(await position.textContent(), "2 of 2");
  await marked.check();
  await save.click();
  await status.waitFor({ timeout: 3500 });
  assert.equal(await position.textContent(), "2 of 2");
  assert(await settings.getByRole("button", { name: "Checks · Runner", exact: true })
    .evaluate((button) => button === document.activeElement));
  assert(await marked.isChecked());
  assert(!calls.some(({ request }) => request.action === "setup.save_and_launch"));

  await name.fill("Updated checks");
  await name.press("Enter");
  await status.waitFor({ timeout: 3500 });
  const selected = settings.getByRole("button", { name: "Updated checks · Runner", exact: true });
  assert(await selected.evaluate((button) => button === document.activeElement));
  await page.keyboard.press("Enter");
  await status.waitFor();
  assert.equal(await name.inputValue(), "Updated checks");
  assert(!await marked.isChecked());
  const writes = calls.filter(({ request }) => request.action.startsWith("setup.") && request.action !== "setup.inspect");
  assert.deepEqual(writes.map(({ request }) => [request.action, request.launch]),
    [["setup.save_and_launch", []]]);
  assert.equal(state.workspace.panes.length, originalPaneCount);
});

test("Launch presets use the latest saved baseline across consecutive saves", async (t) => {
  const { page, calls, state } = await start(t, { ...userWorkspace, setup: null });
  state.settings = { revision: 0, document: { ...state.settings.document, assignments: [] } };
  state.launches = 1;
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  const save = settings.getByRole("button", { name: "Save shared settings" });
  const status = settings.locator("#settings-actions").getByRole("status").filter({ hasText: "Shared settings saved." });
  await save.click();
  await status.waitFor({ timeout: 3500 });
  assert.equal(state.settings.revision, 1);
  const launchSection = settings.getByRole("navigation", { name: "Settings sections" })
    .getByRole("button", { name: "Launch presets", exact: true });
  assert(await launchSection.evaluate((button) => button === document.activeElement));
  await page.keyboard.press("Enter");
  await status.waitFor();

  await settings.getByRole("button", { name: "Add Codex", exact: true }).click();
  await save.click();
  await status.waitFor({ timeout: 3500 });
  const setupWrites = () => calls.filter(({ request }) => request.action === "setup.save_and_launch").map(({ request }) => request);
  const [first] = setupWrites();
  assert.deepEqual(first.expected.assignments, []);
  assert.deepEqual(first.launch, []);
  await settings.getByRole("textbox", { name: "Assignment name" }).fill("Review");
  await save.click();
  await status.waitFor({ timeout: 3500 });
  const [, second] = setupWrites();
  assert.deepEqual(second.expected.assignments, first.assignments);
  assert.deepEqual(second.launch, []);
  assert.equal(second.assignments[0].name, "Review");
});

test("Launch presets retry only the failed preset on a phone", async (t) => {
  const assignments = [
    { id: "agent", name: "Review", role: "agent", argv: ["cat"] },
    { id: "runner", name: "Checks", role: "runner", argv: ["missing-check"] },
  ];
  const { page, calls, state } = await start(t, { ...userWorkspace, setup: assignments });
  // This fixture emits a single Runner failure on the second setup request.
  state.launches = 1;
  state.settings.document.assignments = assignments;
  await page.setViewportSize({ width: 320, height: 640 });
  await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  for (const name of ["Review · Agent", "Checks · Runner"]) {
    await settings.getByRole("button", { name, exact: true }).click();
    await settings.getByRole("checkbox", { name: "Launch after saving" }).check();
  }
  await settings.getByRole("button", { name: "Save & launch", exact: true }).click();
  await settings.getByText("Shared settings saved. Some terminals failed to start.").waitFor();
  await settings.getByText(/Runner · Spawn failed/i).waitFor();
  const retry = settings.getByRole("button", { name: "Retry failed launches", exact: true });
  assert.equal((await retry.boundingBox()).height, 29);
  assert(await retry.evaluate((button) => button === document.activeElement));
  assert(await retry.evaluate((node) =>
    getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/refresh.svg")));
  await retry.click();
  const feedback = settings.locator("#settings-actions").getByRole("status")
    .filter({ hasText: "Shared settings saved and selected terminals started." });
  await feedback.waitFor({ timeout: 3500 });
  const selected = settings.getByRole("button", { name: "Checks · Runner", exact: true });
  assert(await selected.evaluate((button) => button === document.activeElement));
  await selected.press("Enter");
  await feedback.waitFor();
  assert(await feedback.evaluate((node) => {
    const { top, bottom } = node.getBoundingClientRect();
    const dialog = node.closest("dialog").getBoundingClientRect();
    return top >= dialog.top && bottom <= Math.min(dialog.bottom, innerHeight);
  }));
  assert.equal(await settings.getByRole("textbox", { name: "Assignment name" }).inputValue(), "Checks");
  const writes = calls.filter(({ request }) =>
    ["setup.save_and_launch", "setup.launch_reviewed"].includes(request.action)).map(({ request }) => request);
  assert.deepEqual(writes.map(({ action, launch }) => [action, launch]), [
    ["setup.save_and_launch", ["agent", "runner"]],
    ["setup.launch_reviewed", ["runner"]],
  ]);
  assert.deepEqual(writes[1].expected.assignments, assignments);
});

test("a successful Launch presets save preserves edits typed while saving", async (t) => {
  const assignments = [{ id: "agent", name: "Review", role: "agent", argv: ["cat"] }];
  const { page, state, calls } = await start(t, { ...userWorkspace, setup: assignments }, (_, state) => {
    state.settings.document.assignments = assignments;
    state.launches = 1;
  }, { hasTouch: true });
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  await page.route("**/api/v2/actions/setup.save_and_launch", async (route) => {
    const response = await route.fetch();
    await held;
    await route.fulfill({ response });
  }, { times: 1 });
  await page.setViewportSize({ width: 320, height: 262 });
  await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  const name = settings.getByRole("textbox", { name: "Assignment name", exact: true });
  const save = settings.getByRole("button", { name: "Save shared settings", exact: true });
  await name.fill("First edit");
  await save.press("Enter");
  await poll(() => state.launches === 2);
  await name.fill("Newer edit");
  assert(await name.evaluate((node) => node === document.activeElement));
  release();
  await settings.getByRole("status").getByText(/Shared settings saved/).waitFor();
  assert.equal(await name.inputValue(), "Newer edit");
  assert(await name.evaluate((node) => node === document.activeElement));
  assert.equal(state.settings.document.assignments[0].name, "First edit");
  assert(await settings.getByText("Your newer edits are still in this draft.", { exact: false }).isVisible());
  await name.tap();

  await save.press("Enter");
  await poll(() => state.launches === 3);
  const writes = calls.filter(({ request }) => request.action === "setup.save_and_launch").map(({ request }) => request);
  assert.equal(writes.length, 2);
  assert.equal(writes[1].expected.assignments[0].name, "First edit");
  assert.equal(writes[1].assignments[0].name, "Newer edit");
  assert.equal(state.settings.document.assignments[0].name, "Newer edit");
});

test("short Launch presets keep the draft and conflict recovery tappable", async (t) => {
  const assignments = [{ id: "agent", name: "Review", role: "agent", argv: ["cat"] }];
  const { page, state } = await start(t, { ...userWorkspace, setup: assignments }, (_, state) => {
    state.settings.document.assignments = assignments;
  }, { hasTouch: true });
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  await page.route("**/api/v2/actions/setup.save_and_launch", async (route) => {
    const response = await route.fetch();
    await held;
    await route.fulfill({ response });
  }, { times: 1 });
  await page.setViewportSize({ width: 320, height: 262 });
  await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
  await page.getByRole("button", { name: "Workspace settings", exact: true }).tap();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Launch presets", exact: true }).tap();
  const name = settings.getByRole("textbox", { name: "Assignment name", exact: true });
  const save = settings.getByRole("button", { name: "Save shared settings", exact: true });
  const recovery = settings.getByRole("button", { name: "Load current settings", exact: true });
  await name.fill("Updated Review");
  await save.tap();
  await poll(() => state.launches === 1);
  assert.equal(await save.evaluate((node) => getComputedStyle(node.closest("footer")).position), "sticky");
  release();
  await recovery.waitFor();
  await page.waitForFunction(() => document.activeElement === document.getElementById("load-settings-current"));
  assert.equal(await name.inputValue(), "Updated Review");
  await name.tap();
  assert(await name.evaluate((node) => node === document.activeElement));
  await recovery.tap();
  assert.equal(await name.inputValue(), "Review");
  assert(await save.isEnabled());
});

test("Launch presets keep a newer selection when a partial launch finishes", async (t) => {
  const assignments = [
    { id: "agent", name: "Review", role: "agent", argv: ["cat"] },
    { id: "runner", name: "Checks", role: "runner", argv: ["missing-check"] },
  ];
  const { page, state } = await start(t, { ...userWorkspace, setup: assignments });
  state.launches = 1;
  state.settings.document.assignments = assignments;
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  await page.route("**/api/v2/actions/setup.save_and_launch", async (route) => {
    const response = await route.fetch();
    await held;
    await route.fulfill({ response });
  });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  const runner = settings.getByRole("button", { name: "Checks · Runner", exact: true });
  const review = settings.getByRole("button", { name: "Review · Agent", exact: true });
  await runner.click();
  const launch = settings.getByRole("button", { name: "Save & launch", exact: true });
  await launch.click();
  await poll(() => state.launches === 2);
  await review.press("Enter");
  assert(await review.evaluate((button) => button === document.activeElement));
  release();
  await settings.getByText("Shared settings saved. Some terminals failed to start.").waitFor();
  await page.waitForFunction(() => !document.getElementById("settings").dataset.busy);
  assert.equal(await review.getAttribute("aria-current"), "true");
  assert(await review.evaluate((button) => button === document.activeElement));
});

test("Launch presets create editable Agent and command drafts with the same phone shortcuts", async (t) => {
  const { page, calls } = await start(t);
  await page.setViewportSize({ width: 320, height: 480 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  const heading = settings.getByRole("heading", { name: "Launch presets", exact: true });
  assert(await heading.evaluate((node) =>
    getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/launch.svg")));
  const shortcuts = settings.getByRole("group", { name: "Add launch preset" });
  assert.equal(await shortcuts.count(), 1);
  for (const [width, rows] of [[320, 2], [400, 2], [500, 1], [1100, 1]]) {
    await page.setViewportSize({ width, height: 640 });
    const buttons = await shortcuts.getByRole("button").evaluateAll((buttons) => buttons.map((button) => {
      const range = document.createRange();
      range.selectNodeContents(button);
      return { top: button.getBoundingClientRect().top, lines: range.getClientRects().length,
        fits: button.scrollWidth <= button.clientWidth + 1 };
    }));
    assert.equal(new Set(buttons.map(({ top }) => top)).size, rows, `${width}px`);
    assert(buttons.every(({ lines, fits }) => lines === 1 && fits), `${width}px`);
  }
  await page.setViewportSize({ width: 320, height: 480 });
  const name = settings.getByRole("textbox", { name: "Assignment name", exact: true });
  const role = settings.getByRole("combobox", { name: "Role", exact: true });
  const executable = settings.getByRole("textbox", { name: "Executable", exact: true });
  const executablePreset = settings.getByRole("combobox", { name: "Executable preset", exact: true });
  for (const [label, command] of [["Add command", ""], ["Add Agy", "agy"], ["Add Claude", "claude"], ["Add Codex", "codex"]]) {
    const shortcut = shortcuts.getByRole("button", { name: label, exact: true });
    assert.equal((await shortcut.boundingBox()).height, 29);
    assert(await shortcut.evaluate((node) =>
      getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/add.svg")));
    await shortcut.press("Enter");
    assert.equal(await name.inputValue(), command);
    assert.equal(await role.inputValue(), command ? "agent" : "runner");
    assert.equal(await executable.inputValue(), command);
    assert.equal(await executablePreset.inputValue(), command);
    assert(await name.evaluate((input) =>
      document.activeElement === input && input.selectionStart === 0 && input.selectionEnd === input.value.length));
    const launch = settings.getByRole("checkbox", { name: "Launch after saving" });
    assert(!await launch.isChecked());
    assert((await launch.locator("..").boundingBox()).height >= 44);
    if (!command) {
      await name.fill("Run checks");
      await executable.fill("cargo");
    }
  }
  assert(!calls.some(({ request }) => request.action === "setup.save_and_launch"));
  await settings.getByRole("button", { name: "Save shared settings", exact: true }).click();
  await poll(() => calls.some(({ request }) => request.action === "setup.save_and_launch"));
  const { request } = calls.find(({ request }) => request.action === "setup.save_and_launch");
  assert.deepEqual(request.launch, []);
  assert.equal(new Set(request.assignments.map(({ id }) => id)).size, 4);
  assert.deepEqual(request.assignments.map(({ name, role, argv }) => [name, role, argv]), [
    ["Run checks", "runner", ["cargo"]],
    ["agy", "agent", ["agy"]],
    ["claude", "agent", ["claude"]],
    ["codex", "agent", ["codex"]],
  ]);
});

test("Launch presets align their wide field values and actions", async (t) => {
  const { page } = await start(t);
  await page.setViewportSize({ width: 1100, height: 800 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  await settings.getByRole("button", { name: "Add Claude", exact: true }).click();
  const add = settings.getByRole("button", { name: "Add argument", exact: true });
  await add.click();
  const fields = [
    settings.getByRole("textbox", { name: "Assignment name", exact: true }),
    settings.getByRole("combobox", { name: "Role", exact: true }),
    settings.getByRole("textbox", { name: "Executable", exact: true }),
    settings.getByRole("combobox", { name: "Executable preset", exact: true }),
    settings.getByRole("textbox", { name: "Argument 1", exact: true }),
  ];
  const values = await Promise.all(fields.map((field) => field.boundingBox()));
  assert(values.every(({ x }) => Math.abs(x - values[0].x) <= 1));
  assert.equal(await add.evaluate((node) => getComputedStyle(node).justifyContent), "center");
  const mark = await settings.getByRole("checkbox", { name: "Launch after saving", exact: true }).boundingBox();
  const remove = await settings.getByRole("button", { name: "Remove assignment", exact: true }).boundingBox();
  const addBounds = await add.boundingBox();
  assert(Math.abs(mark.y + mark.height / 2 - remove.y - remove.height / 2) <= 2);
  assert(Math.abs(remove.x + remove.width - addBounds.x - addBounds.width) <= 1);
  const footer = settings.locator("#settings-actions");
  assert.equal(await footer.evaluate((node) => getComputedStyle(node).columnGap), "7px");
  const actions = await footer.getByRole("button").evaluateAll((buttons) =>
    buttons.map((button) => button.getBoundingClientRect()));
  assert.equal(actions.length, 3);
  assert(actions.every(({ height, width }) => height === 29 && Math.abs(width - actions[0].width) <= 1));

  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  assert((await add.boundingBox()).height >= 44);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: false });
  await cdp.detach();

  await page.setViewportSize({ width: 500, height: 640 });
  const medium = await Promise.all(fields.map((field) => field.boundingBox()));
  assert(medium.every(({ x }) => Math.abs(x - medium[0].x) <= 1));
  assert(await fields[0].evaluate((input) =>
    input.labels[0].getBoundingClientRect().right <= input.getBoundingClientRect().left));
  await page.setViewportSize({ width: 320, height: 640 });
  assert(await fields[0].evaluate((input) => {
    const label = input.labels[0];
    const style = getComputedStyle(label);
    return style.display === "block" && parseFloat(style.marginBlockStart) > 0 &&
      label.getBoundingClientRect().bottom <= input.getBoundingClientRect().top;
  }));
});

test("Launch presets scroll to later arguments and retain argv order", async (t) => {
  const argv = ["python3", "-B", "-m", "unittest", "-v", "-b", "-f", "--locals", "test_service.HealthTests.test_address"];
  const assignment = { id: "unit-tests", name: "Unit tests", role: "runner", argv };
  const { page, calls, state } = await start(t, { ...userWorkspace, setup: [assignment] }, undefined,
    { deviceScaleFactor: 1.5, ignoreDefaultArgs: ["--hide-scrollbars"] });
  state.settings.document.assignments = [assignment];
  await page.setViewportSize({ width: 960, height: 600 });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  const content = settings.locator("#settings-content");
  const scroll = () => content.evaluate((node) => node.scrollTop);
  const close = settings.getByRole("button", { name: "Close", exact: true });
  const first = await scroll();
  await close.press("PageDown");
  assert(await scroll() > first, "Page Down scrolls the preset fields from the header");
  const last = settings.getByLabel("Argument 8", { exact: true });
  await last.focus();
  assert.equal(await last.inputValue(), argv.at(-1));
  assert(await last.evaluate((node) => {
    const field = node.getBoundingClientRect();
    const area = node.closest("#settings-content").getBoundingClientRect();
    return node === document.activeElement && field.top >= area.top && field.bottom <= area.bottom;
  }));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-launch-arguments-scroll.png") });
  const edited = "test one\ntest two";
  await last.fill(edited);
  await settings.getByRole("button", { name: "Save shared settings", exact: true }).click();
  await poll(() => calls.some(({ request }) => request.action === "setup.save_and_launch"));
  const { request } = calls.find(({ request }) => request.action === "setup.save_and_launch");
  assert.deepEqual(request.launch, []);
  assert.deepEqual(request.assignments[0].argv, [...argv.slice(0, -1), edited]);
});

test("Launch presets change the executable without changing its arguments", async (t) => {
  const { page, calls } = await start(t);
  await page.setViewportSize({ width: 320, height: 640 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  await settings.getByRole("button", { name: "Add Claude", exact: true }).click();
  await settings.getByRole("button", { name: "Add argument", exact: true }).click();
  const argument = settings.getByRole("textbox", { name: "Argument 1", exact: true });
  await argument.fill("two words");
  const preset = settings.getByRole("combobox", { name: "Executable preset", exact: true });
  const executable = settings.getByRole("textbox", { name: "Executable", exact: true });
  await preset.selectOption("cargo");
  assert.equal(await executable.inputValue(), "cargo");
  await preset.selectOption("");
  assert.equal(await executable.inputValue(), "cargo");
  assert(await executable.evaluate((input) =>
    document.activeElement === input && input.selectionStart === 0 && input.selectionEnd === input.value.length));
  await executable.fill("./my tool");
  assert.equal(await preset.inputValue(), "");
  assert.equal(await argument.inputValue(), "two words");
  const remove = settings.getByRole("button", { name: "Remove argument 1", exact: true });
  const button = await remove.boundingBox();
  const field = await argument.boundingBox();
  assert(button.x >= field.x + field.width && Math.abs(button.y - field.y) <= 2);
  assert(button.width === 44 && button.height >= 44);
  assert(await remove.evaluate((node) =>
    getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/close.svg")));
  assert.equal(await settings.getByRole("textbox", { name: "Assignment name" }).inputValue(), "claude");
  assert.equal(await settings.getByRole("combobox", { name: "Role", exact: true }).inputValue(), "agent");
  await settings.getByRole("button", { name: "Add argument", exact: true }).click();
  const multiline = settings.getByRole("textbox", { name: "Argument 2", exact: true });
  await multiline.fill("line one");
  await multiline.press("Enter");
  await multiline.pressSequentially("line two");
  await remove.click();
  assert.equal(await argument.inputValue(), "line one\nline two");
  assert(await argument.evaluate((input) => input === document.activeElement));
  assert.equal(await remove.getAttribute("title"), "Remove argument 1");
  assert(!calls.some(({ request }) => request.action === "setup.save_and_launch"));
});

test("Launch presets update the heading position and preserve focus as presets are added and removed", async (t) => {
  const { page, calls } = await start(t);
  await page.setViewportSize({ width: 320, height: 640 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  const heading = settings.getByRole("heading", { name: "Launch presets", exact: true });
  const position = heading.locator("..").getByRole("status");
  await position.waitFor({ timeout: 1500 });
  const assertPosition = async (label) => assert.equal(await position.textContent(), label);
  await assertPosition("No assignments");
  const emptyHint = settings.getByText("Add a command or agent preset.", { exact: true });
  assert(await emptyHint.isVisible());
  const launch = settings.getByRole("button", { name: "Save & launch", exact: true });
  const addCommand = settings.getByRole("button", { name: "Add command", exact: true });
  const remove = settings.getByRole("button", { name: "Remove assignment", exact: true });
  assert(await launch.isDisabled());
  assert(await settings.getByRole("button", { name: "Save shared settings", exact: true }).isEnabled());
  await addCommand.click();
  await assertPosition("1 of 1");
  assert(await launch.isEnabled());
  assert(!await emptyHint.isVisible());
  assert.equal(await launch.getAttribute("aria-describedby"), "settings-launch-hint");
  assert.equal((await settings.locator("#settings-launch-hint").innerText()).replace(/\s+/g, " "),
    "Save & launch starts marked presets, or the open preset if none are marked.");
  await settings.getByRole("button", { name: "Add Claude", exact: true }).click();
  await assertPosition("2 of 2");
  const claude = settings.getByRole("button", { name: "claude · Agent", exact: true });
  await settings.getByRole("button", { name: "Untitled preset · Runner", exact: true }).click();
  await assertPosition("1 of 2");
  const [titleBounds, positionBounds] = await Promise.all([heading.boundingBox(), position.boundingBox()]);
  assert(titleBounds.x + titleBounds.width < positionBounds.x);
  assert(Math.abs(titleBounds.y + titleBounds.height / 2 - positionBounds.y - positionBounds.height / 2) <= 2);
  assert((await remove.boundingBox()).height >= 44);
  assert(await remove.evaluate((node) =>
    getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/close.svg")));
  await remove.click();
  await assertPosition("1 of 1");
  assert(await claude.evaluate((node) => document.activeElement === node));
  await remove.click();
  await assertPosition("No assignments");
  assert(await addCommand.evaluate((node) => document.activeElement === node));
  assert(await launch.isDisabled());
  assert(!calls.some(({ request }) => request.action === "setup.save_and_launch"));
});

test("Settings Save shortcuts preserve validation and never launch a marked preset", async (t) => {
  const { page, calls } = await start(t);
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const name = settings.getByRole("textbox", { name: "Workspace name" });
  await name.fill("Saved by keyboard");
  await name.press("Control+s");
  await poll(() => calls.some(({ request }) => request.action === "settings.update"));
  const writes = (action) => calls.filter(({ request }) => request.action === action).map(({ request }) => request);
  assert.equal(writes("settings.update").length, 1);
  assert.equal(writes("settings.update")[0].document.name, "Saved by keyboard");
  await settings.getByRole("button", { name: "Save shared settings", exact: true }).waitFor();
  await page.waitForFunction(() => !document.getElementById("settings").dataset.busy);

  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  await settings.getByRole("button", { name: "Add command", exact: true }).click();
  await settings.getByRole("textbox", { name: "Assignment name", exact: true }).fill("Check project");
  const command = settings.getByRole("textbox", { name: "Executable", exact: true });
  await command.clear();
  await settings.getByRole("button", { name: "Launch presets", exact: true }).press("Meta+s");
  assert(await command.evaluate((node) => !node.validity.valid && document.activeElement === node));
  assert.equal(writes("setup.save_and_launch").length, 0);
  await command.fill("cargo");
  await settings.getByRole("checkbox", { name: "Launch after saving", exact: true }).check();
  await command.press("Meta+s");
  await poll(() => writes("setup.save_and_launch").length === 1);
  assert.deepEqual(writes("setup.save_and_launch")[0].launch, []);
  assert.equal(writes("setup.save_and_launch")[0].assignments[0].argv[0], "cargo");

  await page.waitForFunction(() => !document.getElementById("settings").dataset.busy);
  await settings.getByRole("button", { name: "Preferences", exact: true }).click();
  assert(await settings.evaluate((dialog) => dialog.dispatchEvent(new KeyboardEvent(
    "keydown", { key: "s", ctrlKey: true, cancelable: true, bubbles: true },
  ))));
  assert.equal(writes("settings.update").length, 1);
  assert.equal(writes("setup.save_and_launch").length, 1);
});

test("long Launch presets scroll within Settings without moving navigation or Save", async (t) => {
  const { page } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.assignments = Array.from({ length: 10 }, (_, index) => ({
      id: String(index), name: "Checks " + index, role: "runner", argv: ["cargo", "test"],
    }));
  }, { hasTouch: true, ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.setViewportSize({ width: 320, height: 640 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  const first = settings.getByRole("button", { name: "Checks 0 · Runner", exact: true });
  await first.waitFor();
  const content = settings.locator("#settings-content");
  const nav = settings.locator("nav");
  const save = settings.getByRole("button", { name: "Save shared settings" });
  const baseline = [await nav.boundingBox(), await save.boundingBox()];
  assert.equal(await settings.evaluate((node) => node.scrollHeight - node.clientHeight), 0);
  assert(await content.evaluate((node) => node.scrollHeight > node.clientHeight));
  await settings.getByRole("button", { name: "Checks 9 · Runner", exact: true }).focus();
  assert(await content.evaluate((node) => node.scrollTop > 0));
  assert.deepEqual([await nav.boundingBox(), await save.boundingBox()], baseline);
});

test("Launch presets scroll by default and can use a compact list on a phone", async (t) => {
  const { page } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.assignments = Array.from({ length: 10 }, (_, index) => ({
      id: String(index), name: "Checks " + index, role: "runner", argv: ["cargo", "test"],
    }));
  });
  await page.setViewportSize({ width: 320, height: 420 });
  await page.getByRole("textbox", { name: "Interactive terminal" }).waitFor();
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  const picker = settings.getByRole("group", { name: "Saved launch presets" });
  const choices = picker.getByRole("button");
  const position = settings.locator("#settings-launch-position");
  await position.waitFor();
  assert.equal(await choices.count(), 10);
  assert.equal(await position.textContent(), "1 of 10");
  const previous = settings.getByRole("button", { name: "Previous assignment" });
  const next = settings.getByRole("button", { name: "Next assignment" });
  await previous.press("Enter");
  assert.equal(await position.textContent(), "10 of 10");
  assert.equal(await choices.count(), 10);
  await next.press("Enter");
  assert.equal(await position.textContent(), "1 of 10");
  await picker.getByRole("button", { name: "Checks 3 · Runner", exact: true }).click();
  const launch = settings.getByRole("checkbox", { name: "Launch after saving" });
  await launch.check();
  await next.press("Enter");
  assert.equal(await position.textContent(), "5 of 10");
  assert(await next.evaluate((button) => {
    const style = getComputedStyle(button);
    return button === document.activeElement && style.outlineStyle === "none" && style.boxShadow.includes("0px -2px");
  }));
  assert.equal(await choices.count(), 10);
  const last = picker.getByRole("button", { name: "Checks 9 · Runner", exact: true });
  assert(await last.evaluate((button) => {
    return button.getBoundingClientRect().bottom > innerHeight;
  }));
  await last.scrollIntoViewIfNeeded();
  await last.press("Enter");
  assert.equal(await position.textContent(), "10 of 10");
  assert(await last.evaluate((button) => button.getAttribute("aria-current") === "true"));
  const showFewer = settings.getByRole("button", { name: "Show fewer presets" });
  await showFewer.press("Enter");
  assert.deepEqual(await choices.allTextContents(), ["Checks 8 · Runner", "Checks 9 · Runner"]);
  const showAll = settings.getByRole("button", { name: "Show all presets" });
  assert.equal((await showAll.boundingBox()).height, 29);
  await showAll.press("Enter");
  assert.equal(await choices.count(), 10);
  const firstRevealed = picker.getByRole("button", { name: "Checks 0 · Runner", exact: true });
  assert(await firstRevealed.evaluate((button) => button === document.activeElement));
  await page.keyboard.press("Tab");
  assert(await picker.getByRole("button", { name: "Checks 1 · Runner", exact: true })
    .evaluate((button) => button === document.activeElement));
  await picker.getByRole("button", { name: "Checks 3 · Runner", exact: true }).press("Enter");
  assert(await launch.isChecked());
  await picker.getByRole("button", { name: "Checks 9 · Runner", exact: true }).press("Enter");
  assert.equal(await showFewer.getAttribute("aria-expanded"), "true");
  await showFewer.press("Enter");
  assert.equal(await choices.count(), 2);
  assert.equal(await position.textContent(), "10 of 10");
  assert(await showAll.evaluate((button) => button === document.activeElement));
  assert(await settings.evaluate((dialog) => dialog.scrollWidth === dialog.clientWidth));
  const footer = settings.locator("#settings-actions");
  await footer.getByRole("button", { name: "Save & launch", exact: true }).waitFor();
  await settings.evaluate((dialog) => { dialog.scrollTop = 0; });
  assert(await footer.evaluate((node) => {
    const bounds = node.getBoundingClientRect();
    return bounds.top >= 0 && bounds.bottom <= innerHeight;
  }));
  const actionRows = await footer.getByRole("button").evaluateAll((buttons) => buttons.map((button) => {
    const text = document.createRange();
    text.selectNodeContents(button);
    const { top, height } = button.getBoundingClientRect();
    return { top, height, lines: text.getClientRects().length, fits: button.scrollWidth <= button.clientWidth + 1 };
  }));
  assert.equal(new Set(actionRows.map(({ top }) => top)).size, 1);
  assert(actionRows.every(({ height, lines, fits }) => height === 29 && lines === 1 && fits));
  const argument = settings.getByRole("textbox", { name: "Argument 1", exact: true });
  await argument.scrollIntoViewIfNeeded();
  await argument.focus();
  assert(await settings.evaluate((dialog) =>
    document.activeElement.getBoundingClientRect().bottom <=
      dialog.querySelector("#settings-actions").getBoundingClientRect().top));
});

test("launch presets keep one visible editor and reveal an invalid preset before saving", async (t) => {
  const assignments = [
    { id: "agent", name: "Saved agent", role: "agent", argv: ["co\ndex", "--check"] },
    ...Array.from({ length: 4 }, (_, index) => ({
      id: "extra-" + index, name: "Extra " + index, role: "runner", argv: ["cargo", "check"],
    })),
    { id: "runner", name: "Saved runner", role: "runner", argv: ["cargo", "test"] },
  ];
  const { page, calls, state } = await start(t, { ...userWorkspace, setup: assignments });
  state.settings.document.assignments = assignments;
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const name = settings.getByLabel("Workspace name");
  await name.fill("Draft workspace");
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  assert.equal(await name.isVisible(), false);
  await settings.getByRole("button", { name: "Pane widgets", exact: true }).click();
  assert(await settings.getByLabel("Show Cargo Test", { exact: true }).isVisible());
  await settings.getByRole("button", { name: "Workspace", exact: true }).click();
  assert.equal(await name.inputValue(), "Draft workspace");
  await settings.getByRole("button", { name: "Launch presets", exact: true }).click();
  const editors = settings.locator("#assignment-settings > fieldset:visible");
  assert.equal(await editors.count(), 1);
  assert.equal(await editors.getByLabel("Executable", { exact: true }).inputValue(), "codex");
  await editors.getByLabel("Executable", { exact: true }).clear();
  const runner = settings.getByRole("button", { name: "Saved runner · Runner", exact: true });
  await settings.getByRole("button", { name: "Previous assignment" }).click();
  assert.equal(await runner.getAttribute("aria-current"), "true");
  assert.equal(await editors.getByLabel("Executable", { exact: true }).inputValue(), "cargo");
  await settings.getByRole("button", { name: "Workspace", exact: true }).click();
  await settings.getByRole("button", { name: "Save shared settings" }).click();
  assert(await editors.getByLabel("Executable", { exact: true }).evaluate((node) => node === document.activeElement));
  assert.equal(await settings.locator("#settings-launch-position").textContent(), "1 of 6");
  assert.equal(state.launches, 0);
  await editors.getByLabel("Executable preset").selectOption("codex");
  await settings.getByRole("button", { name: "Save shared settings" }).click();
  await poll(() => state.launches === 1);
  assert.deepEqual(calls.find(({ request }) => request.action === "setup.save_and_launch").request.assignments[0].argv,
    ["codex", "--check"]);
});

test("duplicate rail cards show their distinct locations and keep restored focus in view", async (t) => {
  const branch = "feature-" + "long".repeat(26);
  const primary = { ...userWorkspace, name: "API", root_dir: "/fixture/frontend/api", git_branch: branch,
    panes: [userWorkspace.panes[0], { ...userWorkspace.panes[1], last_exit_code: 3, has_failure_trace: true }] };
  const sibling = { ...primary, id: "ab123456-0000-4000-8000-100000000001", root_dir: "/fixture/backend/api", panes: [] };
  const same = { ...sibling, id: "ac123456-0000-4000-8000-100000000002" };
  const { page, state } = await start(t, primary, (_, state) => {
    state.workspaces = [primary, sibling, same];
  });
  const rail = page.getByRole("navigation", { name: "Workspaces" });
  const active = page.getByTestId("workspace-" + primary.id);
  const siblingRow = page.getByTestId("workspace-" + sibling.id);
  const sameRow = page.getByTestId("workspace-" + same.id);
  await active.waitFor();
  assert.equal(await active.locator(".workspace-row-location").textContent(), "frontend/api");
  assert.equal(await siblingRow.locator(".workspace-row-location").textContent(), "#ab123456");
  assert.equal(await sameRow.locator(".workspace-row-location").textContent(), "#ac123456");
  assert.equal(await sameRow.getAttribute("aria-label"), "API · /fixture/backend/api · " + same.id);
  assert(await active.evaluate((node) => {
    const branch = node.querySelector(".workspace-row-branch > span");
    const action = node.parentElement.querySelector(".workspace-row-result");
    return branch.getBoundingClientRect().right <= action.getBoundingClientRect().left;
  }));
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));

  await active.focus();
  state.workspaces.unshift(...Array.from({ length: 8 }, (_, index) => ({
    ...primary, id: "ee000000-0000-4000-8000-" + (index + 1).toString().padStart(12, "0"),
    name: "Checkout " + index, panes: [],
  })));
  await page.evaluate(() => refreshWorkspace(true));
  await page.waitForFunction((node) => {
    const rail = document.getElementById("workspace-rail");
    const visible = rail.getBoundingClientRect();
    const row = node.getBoundingClientRect();
    return node === document.activeElement && row.top >= visible.top && row.bottom <= visible.bottom;
  }, await active.elementHandle());
  assert(await rail.evaluate((node) => node.scrollTop > 0));
});

test("desktop browser workspace rail scrolls independently of the active terminal", async (t) => {
  const active = { ...userWorkspace, name: "Release workspace" };
  const { page } = await start(t, active, (_, state) => {
    state.workspaces = [active, ...Array.from({ length: 14 }, (_, index) => {
      const suffix = String(index + 1).padStart(2, "0");
      return { ...active, id: "14760000-0000-4000-8000-0000000000" + suffix,
        name: "Rail workspace " + suffix, root_dir: "/fixture/rail-" + suffix,
        project: { repository: null, tools: [] }, slot_index: index + 3, git_branch: null, panes: [] };
    })];
  }, { deviceScaleFactor: 1.5, ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.setViewportSize({ width: 960, height: 600 });
  await page.emulateMedia({ colorScheme: "dark" });
  const rail = page.getByRole("navigation", { name: "Workspaces", exact: true });
  const terminal = page.locator("#terminal-viewport");
  await terminal.waitFor();
  const pane = await page.locator("#pane-id").textContent();
  const bounds = await rail.boundingBox();
  await page.mouse.move(bounds.x + bounds.width / 2, bounds.y + 24);
  await page.mouse.wheel(0, 29);
  await page.waitForFunction(() => document.getElementById("workspace-rail").scrollTop > 0);
  const captures = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (captures) await page.screenshot({ path: join(captures, "browser-workspace-rail-scrollbar-partial.png") });
  await page.mouse.wheel(0, 5000);
  await page.waitForFunction(() => {
    const rail = document.getElementById("workspace-rail");
    return rail.scrollTop > 0 && Math.abs(rail.scrollHeight - rail.clientHeight - rail.scrollTop) <= 1;
  });
  assert.equal(await page.locator("#pane-id").textContent(), pane);
  assert(await page.getByRole("heading", { name: active.name, exact: true }).isVisible());
  if (captures) await page.screenshot({ path: join(captures, "browser-workspace-rail-scrollbar.png") });
});

test("workspace rail exposes Docker health without overlapping phone actions", async (t) => {
  const healthy = { name: "api", service: "api", state: "Running", health: "healthy", ports: [8080] };
  const degraded = { name: "worker", service: "worker", state: "running", health: "unhealthy", ports: [] };
  const first = {
    ...userWorkspace, containers: [healthy, degraded],
    panes: [userWorkspace.panes[0], { ...userWorkspace.panes[1], last_exit_code: 3, has_failure_trace: true }],
  };
  const second = { ...userWorkspace, id: spawnedPane, name: "Without containers" };
  const { page, state } = await start(t, first, (_page, state) => {
    state.workspaces = [first, second];
  });
  const rail = page.getByRole("navigation", { name: "Workspaces" });
  const workspace = rail.getByRole("button", { name: first.name, exact: true });
  const row = workspace.locator("..");
  const badge = row.getByText("1/2 up !", { exact: true });
  await badge.waitFor();
  assert.equal(await badge.getAttribute("data-tone"), "danger");
  assert.equal(await rail.getByRole("button", { name: second.name, exact: true })
    .locator("..").locator(".workspace-docker-badge:visible").count(), 0);
  assert(await workspace.evaluate((node) => node.getAttribute("aria-describedby").split(" ")
    .some((id) => document.getElementById(id)?.textContent === "Docker: 1 of 2 containers up")));
  const fail = row.getByRole("button", { name: "Failed · Inspect runner failure in " + first.name });
  const [badgeBounds, failBounds] = await Promise.all([badge.boundingBox(), fail.boundingBox()]);
  assert(badgeBounds.x + badgeBounds.width <= failBounds.x || badgeBounds.y >= failBounds.y + failBounds.height);
  await fail.focus();
  const anchor = await fail.elementHandle();
  state.workspaces[0] = { ...first, containers: [healthy, { ...degraded, health: null }] };
  await page.evaluate(() => refreshWorkspace(true));
  const good = row.getByText("2/2 up", { exact: true });
  await good.waitFor();
  assert.equal(await good.getAttribute("data-tone"), "success");
  assert(await anchor.evaluate((node) => node.isConnected && node === document.activeElement));
  state.workspaces[0] = { ...first, containers: [] };
  await page.evaluate(() => refreshWorkspace(true));
  await good.waitFor({ state: "hidden" });
  assert(await anchor.evaluate((node) => node.isConnected && node === document.activeElement));
});

test("workspace explorer groups repositories and keeps row status, actions, and keyboard focus", async (t) => {
  const first = {
    ...userWorkspace, name: "Primary checkout", project: { repository: "/fixture/one/api" },
    git_status: { dirty: true, ahead: 1, behind: 0 },
    bound_ports: [{ host_port: 48001, service: "Health API" }, { host_port: 48001 }],
    panes: [
      userWorkspace.panes[0],
      { ...userWorkspace.panes[1], last_exit_code: 3, has_failure_trace: true },
      { ...userWorkspace.panes[1], id: spawnedPane, last_exit_code: 0, has_failure_trace: true },
    ],
  };
  const second = {
    ...first, id: "c3891420-c291-4086-a966-135f209cfac1", name: "Second checkout",
    root_dir: "/fixture/two/api", project: { repository: "/fixture/two/api" }, panes: [], bound_ports: [],
  };
  const loose = {
    ...second, id: "a1ee7776-ccde-4e3e-ae3d-c6138f071bd7", name: "Loose folder",
    root_dir: "/fixture/loose", project: {}, git_branch: null, git_status: null,
  };
  const { page, state } = await start(t, first, (_page, state) => {
    state.workspaces = [first, second, loose];
  });
  const rail = page.getByRole("navigation", { name: "Workspaces" });
  const primary = rail.getByRole("button", { name: "Primary checkout", exact: true });
  await primary.waitFor();
  assert.deepEqual(await rail.locator(".workspace-repository").allTextContents(), ["one/api", "two/api", "Other workspaces"]);
  assert(await primary.getByText("main * ↑1", { exact: true }).isVisible());
  assert(await primary.getByText("Idle · 1 port", { exact: true }).isVisible());
  await rail.getByText("Health API · bound :48001", { exact: true }).waitFor();
  const mask = await primary.locator(".workspace-row-name").evaluate((node) => getComputedStyle(node, "::before").maskImage);
  assert(mask.includes("/workbench-icons/folder.svg"));
  const close = rail.getByRole("button", { name: "Close Second checkout", exact: true });
  const closeBounds = await close.boundingBox();
  assert(closeBounds.width >= 44 && closeBounds.height >= 44);
  await close.press("Enter");
  const confirm = page.getByRole("dialog", { name: "Close workspace" });
  assert(await confirm.getByText("Second checkout", { exact: true }).isVisible());
  state.workspaces[1] = { ...second, git_branch: "updated" };
  await page.evaluate(() => refreshWorkspace(true));
  assert(await page.locator("#workspaces").getByText("updated * ↑1", { exact: true }).isVisible());
  await page.keyboard.press("Escape");
  await confirm.waitFor({ state: "hidden" });
  await page.waitForFunction((id) => document.activeElement?.dataset.rowAction === "close" &&
    document.activeElement.closest(".workspace-row")?.dataset.workspaceRow === id, second.id);
  assert.equal(await primary.getAttribute("aria-current"), "true");
  assert(await primary.locator("..").getByText("Passed", { exact: true }).isVisible());
  assert(await primary.evaluate((node) =>
    node.getAttribute("aria-describedby").split(" ").some((id) => document.getElementById(id)?.textContent === "Passed")));
  assert.equal(await rail.getByRole("button", { name: "Failed · Inspect runner failure in Primary checkout" }).count(), 0);

  state.workspaces[0] = { ...first, panes: first.panes.slice(0, 2) };
  await page.evaluate(() => refreshWorkspace(true));
  const failed = rail.getByRole("button", { name: "Failed · Inspect runner failure in Primary checkout" });
  const failureStyle = (node) => {
    const style = getComputedStyle(node);
    return [style.color, style.backgroundColor, style.fontWeight, style.borderTopWidth];
  };
  const atRest = await failed.evaluate(failureStyle);
  assert.deepEqual(atRest.slice(1), ["rgba(0, 0, 0, 0)", "400", "0px"]);
  await failed.hover();
  assert.equal((await failed.evaluate(failureStyle))[0], atRest[0]);
  const longName = "Long checkout name that needs space for a runner failure action";
  state.workspaces[0] = { ...first, name: longName, panes: first.panes.slice(0, 2) };
  await page.evaluate(() => refreshWorkspace(true));
  const longRow = rail.getByRole("button", { name: longName, exact: true }).locator("..");
  assert(await longRow.evaluate((row) => {
    const text = row.querySelector(".workspace-row-name > span");
    const action = row.querySelector(".workspace-row-result");
    return text.scrollWidth > text.clientWidth &&
      getComputedStyle(text).textOverflow === "ellipsis" &&
      text.getBoundingClientRect().right < action.getBoundingClientRect().left;
  }));
  state.workspaces[0] = first;
  await page.evaluate(() => refreshWorkspace(true));
  await primary.locator("..").getByText("Passed", { exact: true }).waitFor();

  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const toggle = page.getByRole("button", { name: "Workspaces", exact: true });
  if (await toggle.getAttribute("aria-expanded") === "false") await toggle.click();
  const choices = rail.locator(".workspace-row-name > span");
  assert.deepEqual(await choices.allTextContents(), ["Primary checkout", "Second checkout", "Loose folder"]);
  await page.locator("#workspace-views").getByRole("button", { name: "Terminals", exact: true }).click();

  await primary.focus();
  state.workspaces[0] = { ...first, git_status: { ...first.git_status, ahead: 2 } };
  await page.evaluate(() => refreshWorkspace(true));
  assert(await primary.evaluate((node) => node === document.activeElement));
  assert(await rail.getByText("main * ↑2", { exact: true }).isVisible());
  await primary.press("ArrowDown");
  const next = rail.getByRole("button", { name: "Second checkout", exact: true });
  await page.getByRole("heading", { name: "Second checkout", exact: true }).waitFor();
  assert(await next.evaluate((node) => node === document.activeElement));
  assert.equal(await next.getAttribute("aria-current"), "true");
  assert(await rail.getByText("No service observations", { exact: true }).isVisible());
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));

  state.workspaces[1] = { ...second, name: first.name };
  await page.evaluate(() => refreshWorkspace(true));
  await rail.getByRole("button", { name: "Close Primary checkout · /fixture/two/api", exact: true }).press("Enter");
  assert(await confirm.getByText("Primary checkout · /fixture/two/api", { exact: true }).isVisible());
  state.workspaces.splice(1, 1);
  await page.evaluate(() => refreshWorkspace(true));
  await page.keyboard.press("Escape");
  await confirm.waitFor({ state: "hidden" });
  await page.waitForFunction((id) => document.activeElement?.dataset.id === id, first.id);
});

test("the rail shows inactive workspace checks and updates them without replacing focused controls", async (t) => {
  const manifest = { sidebar_widgets: [{ title: "Checks", provider: "ci", statuses: ["build", "lint"] }] };
  const second = {
    ...userWorkspace, id: "77777777-7777-4777-8777-777777777777", name: "API checkout",
    root_dir: "/fixture/api", panes: [], manifest,
    project: { ...userWorkspace.project, tools: ["Cargo", "Node.js"] },
    external_statuses: [{ source: "ci.build", label: "Passed", level: "ok", detail: "12 tests" }],
  };
  const { page, state } = await start(t, userWorkspace, (_, state) => {
    state.workspaces = [userWorkspace, second];
  });
  const rail = page.getByRole("navigation", { name: "Workspaces" });
  const reports = rail.getByRole("list", { name: "Status details for API checkout" });
  await reports.getByText("Cargo · Node.js", { exact: true }).waitFor();
  assert(await reports.getByText("OK · build · Passed", { exact: true }).isVisible());
  assert(await reports.getByText("lint · No report", { exact: true }).isVisible());
  assert.equal(await reports.getByRole("button").count(), 0);
  assert(await reports.evaluate((list, id) => list.previousElementSibling?.dataset.workspaceRow === id, second.id));
  const close = rail.getByRole("button", { name: "Close API checkout", exact: true });
  const secondCard = rail.getByTestId("workspace-" + second.id);
  const publisher = secondCard.locator(".workspace-publisher-badge");
  await publisher.filter({ hasText: "Passed" }).waitFor();
  assert.equal(await publisher.evaluate((node) => getComputedStyle(node).borderTopWidth), "0px");
  assert.equal(await publisher.evaluate((node) => getComputedStyle(node).fontWeight), "400");
  assert.equal(await publisher.evaluate((node) => getComputedStyle(node).textAlign), "center");
  await close.focus();
  const control = await close.elementHandle();
  state.workspaces[1] = {
    ...second, external_statuses: [{ source: "ci.build", label: "Needs review", level: "warn", detail: "Two warnings" }],
  };
  await page.evaluate(() => refreshWorkspace(true));
  await reports.getByText("Warning · build · Needs review", { exact: true }).waitFor();
  await publisher.filter({ hasText: "Needs review" }).waitFor();
  assert(await control.evaluate((node) => node.isConnected && document.activeElement === node));
  assert.equal(await reports.getByText("OK · build · Passed", { exact: true }).count(), 0);
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  assert.equal(await secondCard.locator(".workspace-publisher-detail").textContent(), "");
  await secondCard.press("Enter");
  await secondCard.getByText("[CI.] Two warnings", { exact: true }).waitFor();
  const description = await secondCard.evaluate((button) => button.getAttribute("aria-describedby")
    .split(" ").map((id) => document.getElementById(id)?.textContent).join(" "));
  assert.match(description, /ci\.build · Warning · Needs review · ci\.build · Two warnings/);
});

test("the rail exposes Sharing and reports detected tools and manifest statuses", async (t) => {
  const { page } = await start(t, {
    ...userWorkspace,
    project: { ...userWorkspace.project, tools: ["Cargo", "Node.js"] },
    manifest: { sidebar_widgets: [{ title: "Checks", provider: "ci", statuses: ["build", "lint"] }] },
    external_statuses: [{ source: "ci.build", label: "Passed", level: "ok", detail: "12 tests" }],
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  const rail = page.getByRole("navigation", { name: "Workspaces" });
  const sharing = rail.getByRole("button", { name: "Sharing", exact: true });
  assert.equal(await sharing.getAttribute("data-icon"), "sharing");
  assert.equal((await rail.getByRole("button", { name: "New workspace" }).boundingBox()).height, 29);
  assert.equal((await sharing.boundingBox()).height, 29);
  assert.equal((await sharing.boundingBox()).y, (await rail.getByRole("button", { name: "New Git worktree" }).boundingBox()).y);
  assert((await sharing.boundingBox()).y < (await rail.getByRole("heading", { name: "Workspace services" }).boundingBox()).y);
  const details = rail.getByText("Workspace details", { exact: true });
  await details.click();
  const workspaceInfo = rail.locator("#workspace-info");
  await workspaceInfo.getByText("Cargo · Node.js", { exact: true }).waitFor();
  assert(await workspaceInfo.getByText("Checks", { exact: true }).isVisible());
  assert(await workspaceInfo.getByText("OK · build · Passed · 12 tests", { exact: true }).isVisible());
  assert(await workspaceInfo.getByText("lint · No report", { exact: true }).isVisible());
  await page.setViewportSize({ width: 320, height: 720 });
  const shareTarget = await sharing.boundingBox();
  assert(shareTarget.width >= 44 && shareTarget.height >= 44);
  assert((await details.boundingBox()).height >= 44);
  await sharing.press("Enter");
  await page.getByRole("heading", { name: "Workspace sharing", exact: true }).waitFor();
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await page.getByRole("dialog", { name: "Workspace settings" }).getByRole("button", { name: "Close", exact: true }).press("Enter");
  await page.getByRole("button", { name: "Launch and workspace actions" }).press("Enter");
  const menu = page.getByRole("dialog", { name: "Workspace actions" });
  await menu.getByRole("button", { name: "Sharing", exact: true }).press("Enter");
  await page.getByRole("heading", { name: "Workspace sharing", exact: true }).waitFor();
  assert.equal(await page.locator("#workspace-menu").evaluate((dialog) => dialog.open), false);
});

test("the top toolbar keeps workspace views and touch controls reachable with long names", async (t) => {
  const { page, state } = await start(t, userWorkspace, undefined, { hasTouch: true, ignoreDefaultArgs: ["--hide-scrollbars"] });
  const toolbar = page.locator(".topbar");
  const title = toolbar.locator("#workspace-name");
  const board = toolbar.getByRole("button", { name: "Agent Board", exact: true });
  await board.waitFor();
  const workspaceLabel = "Team services and release verification for a shared workspace";
  const branchLabel = "feature/desktop-and-browser-workspace-parity-validation";
  for (const viewport of [{ width: 320, height: 262 }, { width: 640, height: 300 }, { width: 1440, height: 900 }]) {
    await page.setViewportSize(viewport);
    for (const workspace of [userWorkspace, { ...userWorkspace, name: workspaceLabel, git_branch: branchLabel }]) {
      state.workspace = workspace;
      await page.evaluate(() => refreshWorkspace(true));
      await title.getByText(workspace.name, { exact: true }).waitFor();
      assert(await toolbar.evaluate((node) => {
        const bar = node.getBoundingClientRect();
        const controls = [...node.querySelectorAll(".workbench-utilities button")]
          .filter((button) => button.getClientRects().length > 0);
        const views = node.querySelector("#workspace-views");
        const tabBounds = views.getBoundingClientRect();
        const actionBounds = node.querySelector(".workbench-utilities").getBoundingClientRect();
        const workspace = node.querySelector("#workspace-name").getBoundingClientRect();
        const compact = innerWidth <= 520;
        return bar.height <= (compact ? 100 : 50) && node.scrollWidth <= node.clientWidth &&
          workspace.width >= 32 && controls.length === 4 && views.querySelectorAll("button").length === 2 &&
          (compact ? tabBounds.top >= actionBounds.bottom : Math.abs(tabBounds.top - actionBounds.top) < 2) &&
          [...controls, ...views.querySelectorAll("button")].every((button) => {
            const rect = button.getBoundingClientRect();
            return rect.width >= 44 && rect.height >= 44 && rect.top >= bar.top && rect.bottom <= bar.bottom;
          });
      }), `reachable toolbar controls at ${viewport.width}px for ${workspace.name}`);
    }
  }
  await page.setViewportSize({ width: 320, height: 262 });
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await toolbar.screenshot({ path: join(capture, "browser-compact-toolbar.png") });
  await board.click();
  await page.getByRole("heading", { name: "Agent Board", exact: true }).waitFor();
});

test("workspace chrome offers branch context, a collapsible rail and local Focus/Split", async (t) => {
  const { page, calls } = await start(t);
  await page.setViewportSize({ width: 1440, height: 900 });
  const rail = page.getByRole("navigation", { name: "Workspaces" });
  const toggle = page.getByRole("button", { name: "Workspaces", exact: true });
  await rail.getByText("main", { exact: true }).waitFor();
  await page.getByRole("button", { name: "Split terminals", exact: true }).waitFor();
  const chrome = await page.locator(".topbar").evaluate((node) => {
    const header = node.getBoundingClientRect();
    const layout = document.querySelector(".layout").getBoundingClientRect();
    const name = document.getElementById("workspace-name").getBoundingClientRect();
    const branch = document.getElementById("workspace-branch").getBoundingClientRect();
    const buttonSizes = [...node.querySelectorAll(".workbench-utilities button")].map((button) => {
      const { width, height } = button.getBoundingClientRect();
      return [width, height];
    });
    return [header.height, layout.top, branch.top === name.top, buttonSizes];
  });
  assert.deepEqual(chrome, [40, 40, true, [[32, 29], [32, 29], [32, 29], [32, 29]]]);
  const railFrame = rail.locator("..");
  assert.equal((await railFrame.boundingBox()).width, 240);
  const focusRail = await railFrame.boundingBox();
  assert.equal((await page.locator(".rail-header").boundingBox()).height, 32);
  assert.equal((await toggle.locator("span").boundingBox()).x - focusRail.x, 26);
  assert.equal(await toggle.getAttribute("title"), "Workspaces");
  for (const [name, icon] of [["Add terminal", "add"], ["Sharing", "sharing"], ["Activity", "activity"], ["Refresh", "refresh"]]) {
    const control = rail.getByRole("button", { name, exact: true });
    assert.equal((await control.boundingBox()).height, 29);
    assert(await control.evaluate((node, icon) =>
      getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/" + icon + ".svg"), icon));
  }
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.setViewportSize({ width: 900, height: 720 });
    await page.screenshot({ path: join(capture, "browser-workspace-chrome.png") });
    await page.setViewportSize({ width: 1440, height: 900 });
  }
  await rail.getByText("Workspace details", { exact: true }).click();
  assert(await rail.getByText("Folder · /fixture/project", { exact: true }).isVisible());
  assert.equal(await toggle.getAttribute("aria-expanded"), "true");
  await toggle.press("Enter");
  await rail.waitFor({ state: "hidden" });
  assert.equal(await toggle.getAttribute("aria-expanded"), "false");
  assert(await toggle.evaluate((node) => node === document.activeElement));
  await page.setViewportSize({ width: 320, height: 720 });
  assert.equal(await toggle.innerText(), "Workspaces");
  await toggle.press("Space");
  await rail.waitFor();
  await page.setViewportSize({ width: 1440, height: 900 });

  const divider = page.getByRole("separator", { name: "Terminal column width" });
  const tabs = page.getByRole("navigation", { name: "Terminals" });
  await tabs.getByRole("button", { name: "Runner", exact: true }).click();
  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  await divider.waitFor();
  await page.getByRole("complementary", { name: "Other terminals" }).waitFor();
  const splitRail = await railFrame.boundingBox();
  assert.deepEqual([splitRail.x, splitRail.width], [0, focusRail.width]);
  await page.getByRole("button", { name: "Focus terminal", exact: true }).click();
  await divider.waitFor({ state: "hidden" });
  assert.equal((await railFrame.boundingBox()).x, 0);
  assert.equal(await tabs.getByRole("button", { name: "Runner", exact: true }).getAttribute("aria-current"), "true");
  assert(!calls.some(({ request }) => request.action === "settings.update"));

  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByLabel("Split terminal view").check();
  await settings.getByRole("button", { name: "Save shared settings" }).click();
  await settings.getByText("Shared settings saved.").waitFor();
  await settings.getByRole("button", { name: "Close", exact: true }).click();
  await divider.waitFor();

  await rail.getByRole("button", { name: "Worktree", exact: false }).click();
  await page.getByRole("dialog", { name: "New Git Worktree", exact: true }).waitFor();
  await page.keyboard.press("Escape");
  await rail.getByRole("button", { name: "Worktree", exact: false }).waitFor();
  await page.setViewportSize({ width: 781, height: 440 });
  await divider.waitFor({ state: "hidden" });
  await page.getByRole("button", { name: "Find", exact: true }).click();
  await page.getByLabel("Find terminal text").waitFor();
  assert(await page.evaluate(() => document.documentElement.scrollHeight === innerHeight));
  await page.setViewportSize({ width: 320, height: 720 });
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
});

test("terminal chrome matches focused and split indicators and uses saved passive pane labels", async (t) => {
  const workspace = {
    ...userWorkspace,
    panes: [userWorkspace.panes[0], { ...userWorkspace.panes[1], status: "busy" }],
  };
  const { page, state } = await start(t, workspace, async (page) => {
    await page.route("**/api/v2/actions/settings.get", async (route) => {
      const response = await route.fetch();
      const body = await response.json();
      body.result.value.Workbench.document.pane_widgets = { runner: { label: "Workspace checks" } };
      await route.fulfill({ response, json: body });
    });
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  const capture = page.locator("#terminal-capture");
  const tab = page.locator('#terminals button[aria-current="true"]');
  const header = page.locator(".terminal-header");
  await capture.focus();
  assert.equal(await tab.evaluate((node) => getComputedStyle(node.parentElement, "::after").height), "2px");
  assert.equal(await header.evaluate((node) => getComputedStyle(node, "::before").opacity), "0");
  assert.deepEqual(await tab.evaluate((node) => {
    const style = getComputedStyle(node);
    return [node.parentElement.offsetWidth, node.offsetHeight, style.fontSize, style.color];
  }), [146, 29, "14px", "rgb(0, 116, 74)"]);
  assert.equal(await capture.evaluate((node) => getComputedStyle(node.parentElement).paddingLeft), "5px");
  assert(await page.getByTestId("terminal-" + secondPane).evaluate((node) =>
    node.parentElement.getBoundingClientRect().right <= node.closest("#terminals").getBoundingClientRect().right));

  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  const passive = page.getByRole("region", { name: "Workspace checks terminal" });
  await passive.getByRole("button", { name: "Focus Workspace checks terminal" }).waitFor();
  assert.equal(await passive.locator("header").innerText(), "Workspace checks\n· Running");
  await capture.focus();
  assert.equal(await header.evaluate((node) => getComputedStyle(node, "::before").opacity), "1");
  assert.equal(await tab.evaluate((node) => getComputedStyle(node.parentElement, "::after").content), "none");
  assert.equal(await tab.evaluate((node) => getComputedStyle(node.parentElement).boxShadow), "none");
  await page.getByRole("button", { name: "Find", exact: true }).focus();
  assert.equal(await header.evaluate((node) => getComputedStyle(node, "::before").opacity), "1");
  await page.emulateMedia({ forcedColors: "active" });
  assert.equal(await tab.evaluate((node) => getComputedStyle(node.parentElement).outlineStyle), "solid");
  await page.emulateMedia({ forcedColors: "none" });
  const viewportBorder = await capture.evaluate((node) => getComputedStyle(node.parentElement).borderInlineStartWidth);
  assert.equal(viewportBorder, "0px");

  await page.getByRole("button", { name: "Focus terminal", exact: true }).click();
  await page.evaluate((id) => setPane(id), secondPane);
  await page.setViewportSize({ width: 320, height: 720 });
  const runnerTab = page.getByTestId("terminal-" + secondPane);
  await page.waitForFunction((node) => {
    const target = node.parentElement.getBoundingClientRect();
    const strip = node.closest("#terminals").getBoundingClientRect();
    return target.height >= 44 && target.left >= strip.left && target.right <= strip.right + 1;
  }, await runnerTab.elementHandle());
  const narrowHeader = await header.boundingBox();
  const narrowTab = await runnerTab.boundingBox();
  const narrowToolbar = await page.locator("#terminal-actions").boundingBox();
  assert(narrowToolbar.y >= narrowTab.y + narrowTab.height);
  assert(narrowHeader.height <= 112, JSON.stringify(narrowHeader));
  assert(await runnerTab.locator(".terminal-tab-name").evaluate((name) => name.scrollWidth <= name.clientWidth));
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  const tabStrip = page.locator("#terminals");
  await tabStrip.evaluate((node) => { node.scrollLeft = 0; });
  state.workspace.panes[1] = { ...state.workspace.panes[1], status: "idle" };
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await tabStrip.evaluate((node) => node.scrollLeft), 0);
  await page.evaluate(() => {
    const history = document.getElementById("terminal-history");
    history.textContent = "[SCROLL -4]";
    history.hidden = false;
  });
  assert((await tabStrip.boundingBox()).width >= 44);
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
});

test("split Agent headers show the status of their own session without moving focus", async (t) => {
  const [mainAgent, runner] = userWorkspace.panes;
  const agent = { ...mainAgent, session_name: "Primary agent", agent_state: "waiting_for_approval" };
  const other = { ...agent, id: "ab123457-0000-4000-8000-000000000001", session_name: "Review agent", agent_state: "thinking" };
  const workspace = { ...userWorkspace, panes: [agent, runner, other] };
  const { page, state } = await start(t, workspace);
  await page.setViewportSize({ width: 1440, height: 900 });
  const capture = page.getByRole("textbox", { name: "Interactive terminal" });
  const activeStatus = page.locator("#terminal-agent-status");
  await capture.waitFor();
  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  await activeStatus.waitFor({ timeout: 5000 });
  assert.equal(await activeStatus.textContent(), "Approval");
  await page.setViewportSize({ width: 320, height: 720 });
  const tabs = page.locator("#terminals");
  const [strip, approval] = await Promise.all([tabs.boundingBox(), activeStatus.boundingBox()]);
  assert(approval.x >= strip.x + strip.width + 8, "Approval needs space beside the scrolling tabs");
  assert.equal(await activeStatus.evaluate((node) => getComputedStyle(node).backgroundColor), "rgba(0, 0, 0, 0)");
  const runnerTab = page.getByTestId("terminal-" + runner.id);
  await runnerTab.scrollIntoViewIfNeeded();
  assert(await runnerTab.evaluate((node) => {
    const strip = node.closest("#terminals").getBoundingClientRect();
    const tab = node.getBoundingClientRect();
    return tab.left >= strip.left && tab.right <= strip.right;
  }));
  await page.setViewportSize({ width: 1440, height: 900 });
  await capture.focus();
  assert.match(await capture.getAttribute("aria-describedby"), /terminal-agent-status/);
  state.workspace.panes = [{ ...agent, agent_state: "idle" }, runner, other];
  await page.evaluate(() => refreshWorkspace(true));
  await activeStatus.getByText("Idle", { exact: true }).waitFor();
  assert(await capture.evaluate((node) => node === document.activeElement));
  await page.getByTestId("terminal-" + runner.id).press("Enter");
  assert.equal(await activeStatus.isVisible(), false);
  const passiveStatus = (name) => page.getByRole("region", { name: name + " terminal", exact: true }).locator(".terminal-agent-status");
  await passiveStatus("Primary agent").getByText("Idle", { exact: true }).waitFor();
  await passiveStatus("Review agent").getByText("Thinking", { exact: true }).waitFor();
  await page.getByTestId("terminal-" + other.id).press("Enter");
  await page.setViewportSize({ width: 320, height: 720 });
  await activeStatus.getByText("Thinking", { exact: true }).waitFor();
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  const add = page.getByRole("button", { name: "Add agent", exact: true });
  assert((await add.boundingBox()).height >= 44);
  state.workspace.panes[2] = { ...other, status: { exited: { code: 1 } }, agent_state: "error" };
  await page.evaluate(() => refreshWorkspace(true));
  await activeStatus.getByText("Error", { exact: true }).waitFor();
  await page.getByRole("button", { name: "Focus terminal", exact: true }).press("Enter");
  assert.equal(await activeStatus.isVisible(), false);
});

test("narrow passive Agent panes keep Approval and Add agent visible together", async (t) => {
  const [agent, runner] = userWorkspace.panes;
  const agentPane = { ...agent, session_name: "Primary agent", agent_state: "waiting_for_approval" };
  const { page } = await start(t, { ...userWorkspace, panes: [agentPane, runner] }, (_, state) => {
    state.settings.document.layout = { split_view: true, splits: { column: 215 } };
  });
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  await page.setViewportSize({ width: 930, height: 900 });
  const tabs = page.locator("#terminals");
  await tabs.getByRole("button", { name: "Runner", exact: true }).press("Enter");
  const agentCard = page.getByRole("region", { name: "Primary agent terminal", exact: true });
  const approval = agentCard.getByText("Approval", { exact: true });
  const add = agentCard.getByRole("button", { name: "Add agent", exact: true });
  await approval.waitFor();
  await agentCard.scrollIntoViewIfNeeded();
  const geometry = await add.evaluate((node) => {
    const button = node.getBoundingClientRect();
    const card = node.closest(".split-pane");
    const box = card.getBoundingClientRect();
    const hit = document.elementFromPoint(button.x + button.width / 2, button.y + button.height / 2);
    return {
      card: Math.round(box.width), buttonWidth: Math.round(button.width), buttonHeight: Math.round(button.height),
      overflow: Math.max(card.scrollWidth - card.clientWidth, Math.ceil(button.right - box.right)),
      hit: node.contains(hit),
    };
  });
  assert(geometry.card < 220 && geometry.overflow === 0 && geometry.hit
    && geometry.buttonWidth >= 44 && geometry.buttonHeight >= 44, JSON.stringify(geometry));
  await add.click();
  await page.getByRole("dialog", { name: "Add agent" }).waitFor();
});

test("narrow split panes wrap the toolbar and preserve the selected terminal tab", async (t) => {
  const { page } = await start(t);
  await page.setViewportSize({ width: 900, height: 900 });
  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  const passive = page.getByRole("complementary", { name: "Other terminals" });
  await passive.getByRole("button", { name: "Focus Runner terminal" }).click();
  const tabs = page.locator("#terminals");
  const selected = tabs.locator('button[aria-current="true"]');
  const tools = page.locator("#terminal-actions");
  await selected.waitFor();
  assert((await tabs.boundingBox()).width >= 100);
  assert((await tools.boundingBox()).y >= (await tabs.boundingBox()).y + (await tabs.boundingBox()).height);
  await page.setViewportSize({ width: 320, height: 720 });
  const find = page.getByRole("button", { name: "Find", exact: true });
  const findBounds = await find.boundingBox();
  assert(findBounds.width >= 44 && findBounds.height >= 44);
  assert(await selected.isVisible());
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
});

test("split layout and font preference survive a reload and passive panes stay passive", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.copyRows = [row("reports/plot.png", 0, 12)];
  });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.getByRole("heading", { name: userWorkspace.name }).waitFor();
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByLabel("Split terminal view").check();
  await settings.getByRole("button", { name: "Save shared settings" }).click();
  await settings.getByText("Shared settings saved.").waitFor();
  await settings.getByRole("button", { name: "Preferences", exact: true }).click();
  await settings.getByRole("slider", { name: "Terminal font size" }).press("End");
  assert.equal(await settings.getByRole("slider", { name: "Terminal font size" }).inputValue(), "32");
  await settings.getByRole("button", { name: "Close", exact: true }).click();
  const divider = page.getByRole("separator", { name: "Terminal column width" });
  await divider.press("ArrowRight");
  await poll(() => calls.some(({ request }) => request.action === "settings.update" && request.scope === "layout"));
  const layout = calls.find(({ request }) => request.scope === "layout").request;
  assert.equal(layout.document.layout.splits.column, 575);
  const secondary = page.getByRole("complementary", { name: "Other terminals" });
  await secondary.getByText("reports/plot.png", { exact: false }).waitFor();
  const panelSizes = () => page.evaluate(() => {
    const cell = document.getElementById("terminal-measure").getBoundingClientRect();
    const capacity = (panel) => {
      const css = getComputedStyle(panel);
      const cols = Math.floor((panel.clientWidth - parseFloat(css.paddingLeft) - parseFloat(css.paddingRight)) / cell.width);
      const rows = Math.floor((panel.clientHeight - parseFloat(css.paddingTop) - parseFloat(css.paddingBottom)) / cell.height);
      return cols + " × " + rows;
    };
    return [capacity(document.getElementById("terminal-viewport")),
      capacity(document.querySelector("#split-terminals .split-pane pre"))];
  });
  const expectPanelSizes = async () => {
    const [active, passive] = await panelSizes();
    assert.notEqual(active, "24 × 4");
    assert.notEqual(passive, "24 × 4");
    await page.waitForFunction(([active, passive]) => document.getElementById("terminal-meta").textContent.split(" · ")[0] === active &&
      document.querySelector("#split-terminals .split-pane footer").textContent === passive, [active, passive]);
    return [active, passive];
  };
  const initialSizes = await expectPanelSizes();
  const captures = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (captures) await page.screenshot({ path: join(captures, "browser-terminal-capacity-wide.png") });
  await page.setViewportSize({ width: 1200, height: 760 });
  assert.notDeepEqual(await expectPanelSizes(), initialSizes);
  if (captures) await page.screenshot({ path: join(captures, "browser-terminal-capacity-resized.png") });
  await page.locator('#screen a[data-preview-image="reports/plot.png"]').first().press("Enter");
  await page.locator("#image-peek").waitFor();
  await page.setViewportSize({ width: 1100, height: 700 });
  const [, passiveWhilePreviewing] = await panelSizes();
  assert.match(passiveWhilePreviewing, /^\d+ × \d+$/);
  await page.waitForFunction((size) =>
    document.querySelector("#split-terminals .split-pane footer").textContent === size, passiveWhilePreviewing);
  assert(!calls.some(({ request }) => request.action === "terminal.resize"));
  await page.reload();
  await divider.waitFor();
  assert.equal(await divider.getAttribute("aria-valuenow"), "57.5");
  assert.equal(await page.locator("#terminal-viewport").evaluate((node) => getComputedStyle(node).fontSize), "32px");
  await page.setViewportSize({ width: 320, height: 720 });
  await divider.waitFor({ state: "hidden" });
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
});

test("split dividers share desktop precision and preserve focus when panes stack", async (t) => {
  const { page, state, calls } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.layout = { split_view: true, splits: { column: 172, right_row: 532, upper: 400, lower: 700 } };
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  const column = page.getByRole("separator", { name: "Terminal column width" });
  const right = page.getByRole("separator", { name: "Service and Runner heights" });
  await column.waitFor();
  assert.equal(await column.getAttribute("aria-valuenow"), "17.2");
  assert.equal(await column.getAttribute("aria-valuemin"), "15");
  await right.press("ArrowDown");
  await poll(() => state.settings.document.layout.splits.right_row === 557);
  assert.equal(state.settings.document.layout.splits.column, 172);
  const writes = calls.filter(({ request }) => request.action === "settings.update" && request.scope === "layout");
  assert.equal(writes.at(-1).request.document.layout.splits.upper, 400);
  await page.setViewportSize({ width: 320, height: 720 });
  const lower = page.getByRole("separator", { name: "Runner divider" });
  const upper = page.getByRole("separator", { name: "Agent height" });
  await lower.waitFor();
  assert(await lower.evaluate((node) => node === document.activeElement));
  assert.equal(await upper.getAttribute("aria-valuemax"), "60");
  await upper.press("End");
  await poll(() => state.settings.document.layout.splits.upper === 600);
  assert.equal(await lower.getAttribute("aria-valuemin"), "70");
  await lower.scrollIntoViewIfNeeded();
  const grip = await lower.boundingBox();
  await page.mouse.move(grip.x + grip.width / 2, grip.y + grip.height / 2);
  await page.mouse.down();
  await page.mouse.move(grip.x + grip.width / 2, grip.y + grip.height / 2 + 28);
  await page.mouse.up();
  await poll(() => state.settings.document.layout.splits.lower > 700);
  const saved = state.settings.document.layout.splits.lower;
  await page.reload();
  await lower.waitFor();
  assert.equal(await lower.getAttribute("aria-valuenow"), String(saved / 10));
  await page.setViewportSize({ width: 790, height: 900 });
  await lower.focus();
  await page.evaluate(() => setWorkspaceRail(false));
  await right.waitFor();
  assert(await right.evaluate((node) => node === document.activeElement));
});

test("coarse split divider grabs outside its gutter without a jump", async (t) => {
  const { page, state } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.layout = { split_view: true, splits: { upper: 350, lower: 700 } };
  });
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  await page.setViewportSize({ width: 320, height: 720 });
  const divider = page.getByRole("separator", { name: "Agent height" });
  await divider.waitFor();
  await divider.scrollIntoViewIfNeeded();
  const box = await divider.boundingBox();
  assert.equal(box.height, 8);
  const x = Math.round(box.x + box.width / 2);
  const y = Math.round(box.y + box.height / 2 + 15);
  assert.equal(await page.evaluate(({ x, y }) => document.elementFromPoint(x, y)?.id, { x, y }), "terminal-divider");
  await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y }] });
  assert.equal(await divider.getAttribute("aria-valuenow"), "35");
  await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x, y: y + 24 }] });
  await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  await poll(() => state.settings.document.layout.splits.upper > 350);
  assert.equal(state.settings.document.layout.splits.lower, 700);
});

test("queued split divider edits use the newest shared layout", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let waiting = false;
  const { page, state, calls } = await start(t, userWorkspace, async (page, state) => {
    state.settings.document.layout = { split_view: true, splits: { column: 540, right_row: 500, future_split: 330 } };
    await page.route("**/api/v2/actions/settings.update", async (route) => {
      if (waiting) return route.continue();
      const response = await route.fetch();
      waiting = true;
      await held;
      await route.fulfill({ response });
    });
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  const column = page.getByRole("separator", { name: "Terminal column width" });
  const row = page.getByRole("separator", { name: "Service and Runner heights" });
  await row.press("ArrowDown");
  await poll(() => waiting);
  await column.press("ArrowRight");
  assert.equal(await column.getAttribute("aria-valuenow"), "56.5");
  await page.setViewportSize({ width: 320, height: 720 });
  const upper = page.getByRole("separator", { name: "Agent height" });
  const lower = page.getByRole("separator", { name: "Runner divider" });
  await upper.press("End");
  await lower.press("End");
  await upper.press("End");
  assert.equal(await upper.getAttribute("aria-valuenow"), "80");
  assert.equal(calls.filter(({ request }) => request.scope === "layout").length, 1);
  const current = structuredClone(state.settings);
  current.revision++;
  Object.assign(current.document.layout.splits, { right_row: 630, future_split: 701 });
  state.settings = current;
  await page.evaluate(({ workspace, current }) => recordSettings(workspace, current), { workspace: fixture.workspace, current });
  release();
  await poll(() => state.settings.document.layout.splits.column === 565);
  assert.deepEqual(state.settings.document.layout.splits,
    { column: 565, right_row: 630, future_split: 701, upper: 800, lower: 900 });
  await upper.press("End");
  assert.equal(calls.filter(({ request }) => request.scope === "layout").length, 2);
});

test("opening Agent Board cancels an active split divider drag", async (t) => {
  const { page, state, calls } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.layout = { split_view: true, splits: { column: 550 } };
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  const divider = page.getByRole("separator", { name: "Terminal column width" });
  await divider.waitFor();
  const grip = await divider.boundingBox();
  const x = grip.x + grip.width / 2;
  const y = grip.y + grip.height / 2;
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x + 40, y);
  assert.notEqual(await divider.getAttribute("aria-valuenow"), "55");
  await page.getByRole("button", { name: "Agent Board", exact: true }).press("Enter");
  await page.mouse.move(x + 80, y);
  await page.mouse.up();
  await page.locator("#workspace-views").getByRole("button", { name: "Terminals", exact: true }).click();
  await page.waitForFunction(() => document.getElementById("terminal-divider").getAttribute("aria-valuenow") === "55");
  assert.equal(state.settings.document.layout.splits.column, 550);
  assert(!calls.some(({ request }) => request.scope === "layout"));
});

test("split divider geometry and writes stay with their workspace during a conflict", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const secondId = "77777777-7777-4777-8777-777777777777";
  const second = {
    ...userWorkspace, id: secondId, name: "Other workspace",
    panes: [spawnedPane, replacementPane].map((id, i) => ({ ...userWorkspace.panes[i], id, workspace_id: secondId })),
  };
  const columns = new Map([[fixture.workspace, 600], [secondId, 700]]);
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    state.workspaces = [userWorkspace, second];
    await page.route("**/api/v2/actions/settings.get", async (route) => {
      const request = route.request().postDataJSON().request;
      const response = await route.fetch();
      const body = await response.json();
      const layout = body.result.value.Workbench.document.layout;
      Object.assign(layout, { split_view: true, splits: { column: columns.get(request.workspace_id) } });
      await route.fulfill({ response, json: body });
    });
    await page.route("**/api/v2/actions/settings.update", async (route) => {
      const request = route.request().postDataJSON().request;
      if (request.workspace_id === secondId) {
        columns.set(secondId, request.document.layout.splits.column);
        await route.fulfill({ json: { result: rpc("Workbench", {
          revision: request.revision + 1, document: request.document,
        }), cursor: fixture.cursor } });
        return;
      }
      const response = await route.fetch();
      const body = await response.json();
      const document = { ...request.document, layout: { split_view: true, splits: { column: 650 } } };
      body.result = rpc("WorkbenchConflict", { revision: 4, document });
      await held;
      columns.set(fixture.workspace, 650);
      await route.fulfill({ response, json: body });
    });
  });
  const divider = page.getByRole("separator", { name: "Terminal column width" });
  const width = (percent) => page.waitForFunction((value) =>
    document.querySelector("#terminal-divider").getAttribute("aria-valuenow") === value, String(percent));
  await page.setViewportSize({ width: 1440, height: 900 });
  await divider.waitFor();
  await width(60);
  await divider.press("ArrowRight");
  await width(62.5);
  await poll(() => calls.some(({ request }) => request.action === "settings.update" && request.workspace_id === fixture.workspace));

  await page.getByTestId("workspace-" + secondId).click();
  await page.getByRole("heading", { name: second.name, exact: true }).waitFor();
  await divider.waitFor();
  assert.equal(await divider.getAttribute("aria-valuenow"), "70");
  const saved = page.waitForResponse((response) => response.url().endsWith("/settings.update") &&
    response.request().postDataJSON().request.workspace_id === secondId);
  await divider.press("ArrowRight");
  const result = await saved;
  assert.equal(result.request().postDataJSON().request.document.layout.splits.column, 725);
  assert.equal(await divider.getAttribute("aria-valuenow"), "72.5");

  const conflict = page.waitForResponse((response) => response.url().endsWith("/settings.update") &&
    response.request().postDataJSON().request.workspace_id === fixture.workspace);
  release();
  await afterBrowserReply(page, await conflict);
  assert.equal(await divider.getAttribute("aria-valuenow"), "72.5");
  assert(!await page.locator("#status").textContent());
  await page.getByTestId("workspace-" + fixture.workspace).click();
  await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
  await width(65);
});

test("Workbench buttons inherit a shared size, icon, and keyboard focus", async (t) => {
  const { page } = await start(t);
  const metrics = await page.evaluate(() => {
    const button = document.createElement("button");
    button.append("Default button");
    document.body.append(button);
    button.focus();
    const style = getComputedStyle(button);
    const result = {
      height: button.offsetHeight, icon: getComputedStyle(button, "::before").maskImage,
      focus: style.boxShadow, outline: style.outlineStyle,
    };
    button.remove();
    return result;
  });
  assert.equal(metrics.height, 29);
  assert(metrics.icon.includes("/workbench-icons/chevron-right.svg"));
  assert.equal(metrics.outline, "none");
  assert.notEqual(metrics.focus, "none");
});

test("Agent Board control boundaries meet contrast in both themes", async (t) => {
  const { page, state } = await start(t);
  state.board.participants = [{ name: "lead", pane: fixture.pane, online: true }];
  state.board.orchestrator = "lead";
  state.board.tasks = [{
    id: "88888888-8888-4888-8888-888888888888", from: "lead", to: "lead",
    goal: "Review output", done_when: "Record the verdict", artifacts: [], claimed: true,
  }];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const filter = board.getByLabel("Standalone tasks for");
  const task = board.getByRole("button", { name: "Review output", exact: true });
  const participants = board.getByRole("button", { name: "Participants", exact: true });
  const assertContrast = async (control) => {
    const ratio = await control.evaluate((node) => {
      const luminance = (color) => {
        const channels = color.match(/\d+/g).slice(0, 3).map((value) => {
          const channel = Number(value) / 255;
          return channel <= .04045 ? channel / 12.92 : ((channel + .055) / 1.055) ** 2.4;
        });
        return .2126 * channels[0] + .7152 * channels[1] + .0722 * channels[2];
      };
      const { borderTopColor, backgroundColor } = getComputedStyle(node);
      const levels = [borderTopColor, backgroundColor].map(luminance).sort((a, b) => a - b);
      return (levels[1] + .05) / (levels[0] + .05);
    });
    assert(ratio >= 3, `control boundary contrast is ${ratio.toFixed(2)}:1`);
  };
  await filter.waitFor();
  for (const colorScheme of ["dark", "light"]) {
    await page.emulateMedia({ colorScheme });
    await page.waitForFunction((theme) => document.documentElement.dataset.theme === theme, colorScheme);
    for (const control of [filter, task, participants]) await assertContrast(control);
  }
  await task.click();
  await board.getByRole("button", { name: "Report result", exact: true }).click();
  const outcome = board.locator(".board-outcome input:not(:checked) + span");
  await outcome.waitFor();
  for (const colorScheme of ["dark", "light"]) {
    await page.emulateMedia({ colorScheme });
    await page.waitForFunction((theme) => document.documentElement.dataset.theme === theme, colorScheme);
    await assertContrast(outcome);
  }
});

test("Agent Board keeps current and draft selections distinct in forced colors", async (t) => {
  const { page, state } = await start(t);
  state.board.participants = [{ name: "lead", pane: fixture.pane, online: true }];
  state.board.orchestrator = "lead";
  await page.emulateMedia({ forcedColors: "active" });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const participants = board.getByRole("button", { name: "Participants", exact: true });
  const tasks = board.getByRole("button", { name: "Tasks", exact: true });
  await participants.click();
  const policy = board.getByRole("group", { name: "Approval policy", exact: true });
  const current = policy.getByRole("button", { name: "Require approval", exact: true });
  const draft = policy.getByRole("button", { name: "Direct dispatch", exact: true });
  await draft.click();
  await page.mouse.move(0, 0);
  await page.evaluate(() => document.activeElement.blur());
  const cdp = await page.context().newCDPSession(page);
  for (const coarse of [false, true]) {
    await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: coarse });
    const border = (control) => control.evaluate((node, face) => {
      const { borderInlineStartColor, borderInlineStartStyle, borderInlineStartWidth } =
        getComputedStyle(node, face);
      return { borderInlineStartColor, borderInlineStartStyle, width: parseFloat(borderInlineStartWidth) };
    }, coarse ? "::after" : null);
    const [active, inactive, saved, unsaved] = await Promise.all(
      [participants, tasks, current, draft].map(border),
    );
    assert.notEqual(active.borderInlineStartColor, inactive.borderInlineStartColor);
    assert(active.width > inactive.width);
    assert.equal(saved.borderInlineStartColor, active.borderInlineStartColor);
    assert.equal(saved.borderInlineStartStyle, "solid");
    assert.equal(unsaved.borderInlineStartColor, active.borderInlineStartColor);
    assert.equal(unsaved.borderInlineStartStyle, "dashed");
  }
  await cdp.detach();
});

test("Agent Board buttons look compact with mouse and touch", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, state } = await start(t, workspace);
  state.board.participants = [
    { name: "away", pane: "offline-pane", online: false },
    { name: "lead", pane: fixture.pane, online: true },
  ];
  await page.setViewportSize({ width: 480, height: 640 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Participants", exact: true }).click();
  const policy = board.getByRole("group", { name: "Approval policy", exact: true });
  const required = policy.getByRole("button", { name: "Require approval", exact: true });
  const direct = policy.getByRole("button", { name: "Direct dispatch", exact: true });
  await required.waitFor();
  // The accessible name keeps the visible action and identifies its participant.
  const orchestrator = board.getByRole("button", { name: "Set orchestrator · lead", exact: true });
  await page.setViewportSize({ width: 320, height: 640 });
  const control = await orchestrator.evaluate((button) => {
    const style = getComputedStyle(button);
    const icon = getComputedStyle(button, "::before");
    const physical = button.getBoundingClientRect();
    const text = document.createRange();
    text.selectNodeContents(button);
    const label = text.getBoundingClientRect();
    return {
      icon: icon.maskImage,
      inset: style.paddingInlineStart,
      height: physical.height,
      textFits: label.right + parseFloat(style.paddingInlineEnd) <= physical.right,
      iconFits: label.left - parseFloat(icon.width) - parseFloat(style.columnGap) >= physical.left,
      singleLine: text.getClientRects().length === 1,
    };
  });
  assert(control.icon.includes("/workbench-icons/check.svg"));
  assert.equal(control.inset, "4px");
  assert.equal(control.height, 29);
  assert(control.textFits && control.iconFits && control.singleLine, JSON.stringify(control));
  await page.setViewportSize({ width: 480, height: 640 });

  await direct.press("Enter");
  const controls = [required, direct, policy.getByRole("button", { name: "Save approval mode" }),
    board.getByRole("button", { name: "Register participant · Agent 2", exact: true }),
    board.getByRole("button", { name: "Open inbox · lead", exact: true }),
    board.getByRole("button", { name: "Tasks · 0 for lead", exact: true }),
    board.getByRole("button", { name: "Reconnect participant · away", exact: true }),
    board.getByRole("button", { name: "Remove participant lead", exact: true }),
    orchestrator, board.getByRole("button", { name: "Open terminal · lead", exact: true })];
  const [requiredBox, directBox] = await Promise.all([required.boundingBox(), direct.boundingBox()]);
  assert(requiredBox.width <= 136 && directBox.width <= 136);
  assert.deepEqual(await Promise.all(controls.map(async (button) => (await button.boundingBox()).height)),
    controls.map(() => 29));
  const expectedIcons = [[required, "check"], [direct, "forward"], [controls[3], "add"],
    [controls[4], "chevron-right"], [controls[5], "tasks"], [controls[6], "refresh"]];
  for (const [control, icon] of expectedIcons) {
    assert(await control.evaluate((button, glyph) =>
      getComputedStyle(button, "::before").maskImage.includes(`/workbench-icons/${glyph}.svg`), icon));
  }
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.screenshot({ path: join(capture, "browser-agent-board-compact-actions.png") });
  }
  await controls[3].press("Enter");
  const editor = board.getByRole("region", { name: "Register participant", exact: true });
  const register = editor.getByRole("button", { name: "Register participant", exact: true });
  const cancel = editor.getByRole("button", { name: "Cancel", exact: true });
  const boardControls = board.getByRole("button", { name: "Board controls", exact: true });
  for (const control of [register, cancel, boardControls]) assert.equal((await control.boundingBox()).height, 29);
  assert.equal((await boardControls.boundingBox()).width, 36);
  if (capture) {
    await editor.getByLabel("Participant name").fill("review-worker");
    await page.screenshot({ path: join(capture, "browser-agent-board-compact-editor-actions.png") });
  }
  await cancel.press("Enter");
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  await page.waitForFunction(() => matchMedia("(pointer: coarse)").matches);
  const assertCompactOnTouch = async (control) => {
    const { target, surface, outline, background } = await control.evaluate((button) => {
      const style = getComputedStyle(button);
      return { target: button.getBoundingClientRect().height, surface: getComputedStyle(button, "::after").height,
        outline: style.outlineStyle, background: style.backgroundColor };
    });
    assert(target >= 44 && parseFloat(surface) >= 26 && parseFloat(surface) <= 29);
    assert.deepEqual([outline, background], ["none", "rgba(0, 0, 0, 0)"]);
  };
  for (const control of controls) await assertCompactOnTouch(control);
  assert.equal(await required.getAttribute("aria-current"), "true");
  assert.equal(await direct.getAttribute("aria-pressed"), "true");
  const requiredStroke = await required.evaluate((button) => getComputedStyle(button, "::after").borderTopColor);
  const draftStroke = await direct.evaluate((button) => getComputedStyle(button, "::after").borderTopColor);
  assert.notEqual(requiredStroke, draftStroke);
  await controls[3].press("Enter");
  for (const control of [register, cancel, boardControls]) await assertCompactOnTouch(control);
  assert.equal((await boardControls.boundingBox()).width, 44);
  await boardControls.press("ArrowDown");
  assert(await boardControls.evaluate((button) => {
    const face = getComputedStyle(button, "::after");
    return parseFloat(face.width) + parseFloat(face.borderLeftWidth) + parseFloat(face.borderRightWidth) === 36 &&
      face.boxShadow !== "none";
  }));
});

test("Agent Board keeps a long participant name and presence readable at phone width", async (t) => {
  const { page, state } = await start(t, userWorkspace, undefined, { deviceScaleFactor: 1.5 });
  const name = "reviewer-with-a-long-name-for-the-release-coordination-team";
  state.board.orchestrator = "lead";
  state.board.participants = [
    { name: "lead", pane: fixture.pane, online: true },
    { name, pane: "offline-pane", online: false },
  ];
  await page.setViewportSize({ width: 320, height: 640 });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Participants", exact: true }).click();
  const lead = await board.getByRole("heading", { name: "lead", exact: true }).boundingBox();
  const heading = board.getByRole("heading", { name, exact: true });
  assert(await heading.evaluate((node, leadHeight) => {
    const header = node.parentElement;
    const card = header.closest(".board-participant");
    const box = card.getBoundingClientRect();
    const status = header.querySelector("p");
    const range = document.createRange();
    range.selectNodeContents(node);
    const lines = [...range.getClientRects()];
    return node.getBoundingClientRect().height > leadHeight &&
      lines.every(({ left, right }) => left >= box.left && right <= box.right) &&
      status.textContent === "Offline" &&
      status.getBoundingClientRect().top < lines.at(-1).bottom &&
      status.getBoundingClientRect().bottom <= card.querySelector(".controls").getBoundingClientRect().top &&
      getComputedStyle(card).borderTopWidth === "1px" &&
      getComputedStyle(node).color !== getComputedStyle(status).color;
  }, lead.height));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-agent-board-roster-headings.png") });
});

test("Agent Board recognizes an approval policy already saved by another client", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, calls, state } = await start(t, workspace, undefined, { deviceScaleFactor: 1.5 });
  state.board.orchestrator = "lead";
  state.board.participants = [
    { name: "lead", pane: fixture.pane, online: true },
    { name: "reviewer", pane: secondPane, online: true },
  ];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Participants", exact: true }).click();
  const policy = board.getByRole("group", { name: "Approval policy" });
  const direct = policy.getByRole("button", { name: "Direct dispatch", exact: true });
  const required = policy.getByRole("button", { name: "Require approval", exact: true });
  const draft = policy.getByText("Unsaved: Direct dispatch", { exact: true });
  await direct.press("Enter");
  await draft.waitFor({ timeout: 3000 });
  assert.equal(await required.getAttribute("aria-current"), "true");
  assert.equal(await required.getAttribute("aria-pressed"), "false");
  assert.equal(await direct.getAttribute("aria-pressed"), "true");
  assert.equal(await direct.getAttribute("aria-describedby"), "board-policy-draft");
  const save = policy.getByRole("button", { name: "Save approval mode", exact: true });
  assert(await save.evaluate((node) => getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/save.svg")));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    const viewport = page.viewportSize();
    await page.emulateMedia({ colorScheme: "dark" });
    await page.setViewportSize({ width: 816, height: 493 });
    await board.getByRole("heading", { name: "reviewer", exact: true }).waitFor();
    await page.screenshot({ path: join(capture, "browser-agent-board-approval-mode.png") });
    await page.setViewportSize({ width: 320, height: 640 });
    await draft.scrollIntoViewIfNeeded();
    await page.screenshot({ path: join(capture, "browser-agent-board-policy-draft.png") });
    await page.setViewportSize(viewport);
  }
  state.agentBeforeRequest = (request) => {
    if (request.action === "agent.board") state.board.mode = "auto_start";
  };
  await save.press("Enter");
  await board.getByText("Approval mode is already current.", { exact: true }).waitFor({ timeout: 3000 });
  assert(!calls.some(({ request }) => request.action === "agent.set_approval_mode"));
  assert.equal(await direct.getAttribute("aria-current"), "true");
  assert.equal(await direct.getAttribute("aria-describedby"), null);
  assert(!await draft.isVisible() && !await save.isVisible());
  assert(await direct.evaluate((node) => node === document.activeElement));
});

test("Agent Board starts messages with an online sender and preserves stale choices", async (t) => {
  const panes = [...userWorkspace.panes, { ...userWorkspace.panes[0], id: replacementPane }]
    .map((pane) => ({ ...pane, role: "agent" }));
  const { page, state, calls } = await start(t, { ...userWorkspace, panes });
  state.board.orchestrator = "away";
  state.board.participants = [
    { name: "away", pane: fixture.pane, online: false },
    { name: "lead", pane: secondPane, online: true },
    { name: "builder", pane: replacementPane, online: true },
  ];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Inbox", exact: true }).click();
  await board.getByRole("button", { name: "Send a message", exact: true }).click();
  const draft = board.getByRole("region", { name: "Send a message", exact: true });
  const sender = draft.getByLabel("From", { exact: true });
  const message = draft.getByLabel("Message", { exact: true });
  assert.equal(await sender.inputValue(), "lead");
  await draft.getByLabel("Recipient", { exact: true }).selectOption("away");
  await message.fill("Please check the logs");
  state.board.participants[1].online = false;
  await refreshAttentionFixture(page);
  await sender.getByRole("option", { name: "lead · unavailable" }).waitFor({ state: "attached" });
  assert.equal(await sender.inputValue(), "lead");
  assert.equal(await message.inputValue(), "Please check the logs");
  const submit = draft.getByRole("button", { name: "Send message", exact: true });
  await submit.click();
  await draft.getByText("Choose an online sender and a registered recipient.").waitFor();
  assert(!calls.some(({ request }) => request.action === "agent.send"));
  await sender.selectOption("builder");
  await submit.click();
  await poll(() => calls.some(({ request }) => request.action === "agent.send"));
  assert.deepEqual(calls.find(({ request }) => request.action === "agent.send").request, {
    action: "agent.send", workspace_id: fixture.workspace, from: "builder", to: "away", text: "Please check the logs",
  });
});

test("Agent Board permits custom registration and reads persisted inbox and timeline events", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, calls, state } = await start(t, workspace);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Participants", exact: true }).click();
  const register = board.getByRole("region", { name: "Register participant", exact: true });
  for (const [pane, name] of [[fixture.pane, "custom-lead"], [secondPane, "reviewer"]]) {
    await board.locator(`#board-registration button[data-focus-key="${pane}"]`).click();
    assert.equal(await register.getByLabel("Agent terminal").inputValue(), pane);
    await register.getByLabel("Participant name").fill(name);
    await register.getByRole("button", { name: "Register participant", exact: true }).click();
    await board.getByRole("heading", { name, exact: true }).waitFor();
  }
  await board.getByRole("button", { name: "Set orchestrator · custom-lead" }).click();
  await board.getByText("Orchestrator selected.").waitFor();
  const approval = board.getByRole("group", { name: "Approval policy" });
  const direct = approval.getByRole("button", { name: "Direct dispatch", exact: true });
  await direct.press("Enter");
  assert.equal(await direct.getAttribute("aria-pressed"), "true");
  assert(!calls.some(({ request }) => request.action === "agent.set_approval_mode"));
  await board.getByRole("button", { name: "Save approval mode" }).click();
  await board.getByText("Approval mode updated.").waitFor();
  await direct.and(approval.locator('[aria-current="true"]')).waitFor();
  const goal = "Review the build\n  Verify the logs\n" + "W".repeat(96);
  state.board.tasks.push({
    id: "c2fd7049-a70d-4509-b7e7-cecc82d301a2", from: "custom-lead", to: "reviewer",
    goal, done_when: "Build reviewed", artifacts: [], claimed: true,
  });
  await board.getByRole("button", { name: "Open inbox · reviewer", exact: true }).press("Enter");
  const thread = board.getByRole("heading", { name: "Inbox for reviewer", exact: true });
  await thread.waitFor();
  assert(await thread.evaluate((node) => node === document.activeElement));
  assert.equal(await board.getByRole("region", { name: "Inbox", exact: true })
    .getByRole("button", { name: "Open inbox · reviewer", exact: true }).getAttribute("aria-current"), "true");
  const inbox = board.getByRole("region", { name: "Inbox", exact: true });
  const task = inbox.getByRole("list", { name: "Inbox tasks" }).getByRole("listitem");
  assert.equal(await task.innerText(), "In progress · " + goal);
  assert(await task.evaluate((node) => {
    const text = node.firstChild;
    const lineTop = (offset) => {
      const character = document.createRange();
      character.setStart(text, offset);
      character.setEnd(text, offset + 1);
      return character.getBoundingClientRect().top;
    };
    return lineTop(text.data.indexOf("Verify")) - lineTop(0) === 16 &&
      node.scrollWidth <= node.clientWidth;
  }));
  const refresh = inbox.getByRole("button", { name: "Refresh inbox", exact: true });
  assert(await refresh.evaluate((node) =>
    getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/refresh.svg")));
  const refreshBox = await refresh.boundingBox();
  assert.equal(refreshBox.width, 128);
  assert.equal(refreshBox.height, 29);
  await board.getByRole("button", { name: "Send a message" }).click();
  const message = board.getByRole("region", { name: "Send a message" });
  await assertResponsiveBoardFields(page, message, ["From", "Recipient", "Message"]);
  const text = "Review findings\n\n  Build log follows\n" + "proof".repeat(30);
  await message.getByLabel("Message", { exact: true }).fill(text);
  await message.getByRole("button", { name: "Send message", exact: true }).click();
  const entry = inbox.getByRole("list", { name: "Inbox messages" }).getByRole("listitem").first();
  await entry.getByText("custom-lead → reviewer", { exact: true }).waitFor();
  const body = entry.getByText(/Review findings/);
  assert.equal(await body.innerText(), text);
  const [lineHeight, lineDistance] = await body.evaluate((node) => {
    const text = node.firstChild;
    const lineTop = (offset) => {
      const character = document.createRange();
      character.setStart(text, offset);
      character.setEnd(text, offset + 1);
      return character.getBoundingClientRect().top;
    };
    return [getComputedStyle(node).lineHeight, lineTop(text.data.indexOf("Build log follows")) - lineTop(0)];
  });
  assert.equal(lineHeight, "18px");
  assert(Math.abs(lineDistance - 36) < 0.3);
  assert(await entry.evaluate((node) => node.scrollWidth <= node.clientWidth));
  await board.getByRole("button", { name: "Activity", exact: true }).click();
  await board.getByText("Orchestrator selected · custom-lead").waitFor();
  await board.getByRole("button", { name: "Check for new events", exact: true }).click();
  await poll(() => calls.filter(({ request }) => request.action === "agent.timeline").length >= 2);
  assert(calls.filter(({ request }) => request.action === "agent.timeline").at(-1).request.after > 0);
  await page.locator("#workspace-views").getByRole("button", { name: "Terminals", exact: true }).click();
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  await board.getByText("Orchestrator selected · custom-lead").waitFor();
  await board.getByRole("button", { name: "Participants", exact: true }).click();
  await board.getByRole("heading", { name: "reviewer" }).waitFor();
  await page.locator("#workspace-views").getByRole("button", { name: "Terminals", exact: true }).click();
  assert.equal(await page.evaluate(() => document.activeElement.id), "terminal-capture");
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  await board.getByRole("heading", { name: "reviewer" }).waitFor();
});

async function afterBrowserReply(page, response) {
  await response.finished();
  await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
}

for (const outcome of ["success", "failure"]) {
  test(`a delayed Settings read ${outcome} cannot replace a reopened draft`, async (t) => {
    const { page, calls, state } = await start(t);
    await poll(() => calls.some(({ request }) => request.action === "settings.get"));
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    let requests = 0;
    await page.route("**/api/v2/actions/settings.get", async (route) => {
      const sequence = ++requests;
      const response = await route.fetch();
      if (sequence !== 1) return route.fulfill({ response });
      await held;
      const headers = { "x-fixture-delayed": "true" };
      if (outcome === "failure") {
        await route.fulfill({ status: 400, headers, json: { error: { code: "invalid_request", message: "Old read failed." } } });
      } else {
        await route.fulfill({ response, headers });
      }
    });
    const open = page.getByRole("button", { name: "Workspace settings", exact: true });
    await open.click();
    const settings = page.getByRole("dialog", { name: "Workspace settings" });
    await settings.getByText("Loading workspace settings…").waitFor();
    await poll(() => requests === 1 && calls.filter(({ request }) => request.action === "settings.get").length >= 2);
    await settings.getByRole("button", { name: "Close", exact: true }).click();
    state.settings = { revision: 4, document: { ...state.settings.document, name: "Newer baseline" } };
    await open.click();
    await page.waitForFunction(() => document.querySelector("#settings-workspace-name").value === "Newer baseline");
    const name = settings.getByLabel("Workspace name");
    await name.fill("Unsaved new draft");
    const delayed = page.waitForResponse((response) => response.headers()["x-fixture-delayed"] === "true");
    release();
    await afterBrowserReply(page, await delayed);
    assert.equal(await name.inputValue(), "Unsaved new draft");
    assert.equal(await settings.locator("#settings-status").textContent(), "");
    await settings.getByRole("button", { name: "Save shared settings" }).click();
    await settings.getByText("Shared settings saved.").waitFor();
    const { request } = calls.find(({ request }) => request.action === "settings.update");
    assert.equal(request.revision, 4);
    assert.equal(request.document.name, "Unsaved new draft");
  });
}

test("workspace success notices keep their remaining time across nested modals", async (t) => {
  const { page } = await start(t);
  await page.clock.install();
  const status = page.getByTestId("workbench-status");
  await page.evaluate(() => announce("Workspace notice"));
  await page.clock.runFor(2000);
  await page.evaluate(() => {
    showDialog("settings");
    showDialog("widget-editor");
  });
  await page.clock.runFor(6000);
  assert.equal(await status.textContent(), "Workspace notice");
  assert(!await status.isVisible());
  await page.evaluate(() => byId("widget-editor").close());
  await page.clock.runFor(6000);
  assert.equal(await status.textContent(), "Workspace notice");
  assert(!await status.isVisible());
  await page.evaluate(() => swapDialog("settings", "workspace-menu"));
  await page.clock.runFor(600);
  assert(!await status.isVisible());
  await page.evaluate(() => byId("workspace-menu").close());
  await status.waitFor({ state: "visible" });
  await page.clock.runFor(2400);
  assert.equal(await status.textContent(), "Workspace notice");
  await page.clock.runFor(900);
  assert.equal(await status.textContent(), "");

  await page.evaluate(() => {
    showDialog("settings");
    announce("Workspace notice received during a dialog");
  });
  await page.clock.runFor(6000);
  assert.equal(await status.textContent(), "Workspace notice received during a dialog");
  await page.evaluate(() => byId("settings").close());
  await page.clock.runFor(4400);
  assert.equal(await status.textContent(), "Workspace notice received during a dialog");
  await page.clock.runFor(900);
  assert.equal(await status.textContent(), "");

  await page.evaluate(() => {
    showDialog("settings");
    announce("Persistent workspace error", true);
    byId("settings").close();
  });
  await page.clock.runFor(6000);
  assert.equal(await status.textContent(), "Persistent workspace error");
});

test("a pending Widget action blocks duplicate activation and leaves Agent Board in control", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    await page.addInitScript(() => {
      const observe = ResizeObserver.prototype.observe;
      ResizeObserver.prototype.observe = function (target, options) {
        if (target.id === "workbench-footer") {
          window.resumeFooterObservation = () => observe.call(this, target, options);
          return;
        }
        observe.call(this, target, options);
      };
    });
    state.settings.document.widgets = [
      { id: "worktree", name: "Worktree", action: "diff", label: "View diff" },
      { id: "checks", name: "Checks", action: "test", label: "Run tests" },
    ].map(({ id, name, action, label }) => ({
      id, name, pinned: true, definition: {
        sources: [], rules: [], actions: [{ id: action, label, kind: "diff" }],
        display: { elements: [{ kind: "label", text: name }, { kind: "button", action }] },
      },
    }));
    await page.route("**/api/v2/actions/widget.activate", async (route) => {
      const response = await route.fetch();
      await held;
      await route.fulfill({ response });
    });
  }, { deviceScaleFactor: 1.5 });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 1280, height: 720 });
  const strip = page.getByRole("region", { name: "Pinned widgets" });
  const action = strip.getByRole("button", { name: "View diff", exact: true });
  await action.press("Enter");
  await poll(() => calls.filter(({ request }) => request.action === "widget.activate").length === 1);
  const progress = page.getByRole("status").filter({ hasText: "Running widget action…" });
  assert.equal(await action.getAttribute("aria-disabled"), "true");
  assert(await action.evaluate((node) => node === document.activeElement));
  await progress.waitFor();
  assert.equal(await strip.getByRole("button", { name: "Run tests", exact: true }).getAttribute("aria-disabled"), "true");
  assert(await strip.getByRole("button", { name: "Details for Worktree", exact: true }).isEnabled());
  const pendingBounds = await progress.boundingBox();
  const footerBounds = await page.locator("#workbench-footer").boundingBox();
  assert(pendingBounds.y + pendingBounds.height <= footerBounds.y, "progress should clear the widget footer");
  await page.evaluate(() => window.resumeFooterObservation());
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-widget-action-pending.png") });
  await page.evaluate(() => announce("A remote workspace action returned a long error message. ".repeat(5), true));
  const status = page.getByTestId("workbench-status");
  for (const width of [320, 743, 744, 780, 781, 1440]) {
    await page.setViewportSize({ width, height: 420 });
    await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    const [notice, running] = await Promise.all([status.boundingBox(), progress.boundingBox()]);
    assert(running.y + running.height + 3 <= notice.y, "notices overlap at " + width + " px");
    assert(notice.x >= 0 && notice.x + notice.width <= width);
    assert(running.y >= 0 && notice.y + notice.height <= 420);
  }
  await page.evaluate(() => announce(""));
  await page.setViewportSize({ width: 1100, height: 800 });
  await action.press("Enter");
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  assert.equal(calls.filter(({ request }) => request.action === "widget.activate").length, 1);
  await progress.waitFor({ state: "hidden" });
  const response = page.waitForResponse((response) => response.url().endsWith("/widget.activate"));
  release();
  await afterBrowserReply(page, await response);
  assert(await page.getByRole("region", { name: "Agent Board", exact: true }).isVisible());
  assert(!await page.getByRole("dialog", { name: "Widget output" }).isVisible());
  await page.locator("#workspace-views").getByRole("button", { name: "Terminals", exact: true }).click();
  assert.equal(await action.getAttribute("aria-disabled"), null);
});

test("a pending Widget action leaves a newly selected Settings widget in view", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    state.settings.document.widgets = ["Alpha", "Beta"].map((name) => ({
      id: name.toLowerCase(), name, pinned: false, definition: {
        sources: [], rules: [], actions: [{ id: "check", label: "Check " + name, kind: "diff" }],
        display: { elements: [{ kind: "button", action: "check" }] },
      },
    }));
    await page.route("**/api/v2/actions/widget.activate", async (route) => {
      const response = await route.fetch();
      await held;
      await route.fulfill({ response });
    });
  });
  const open = page.getByRole("button", { name: "Workspace settings", exact: true });
  await open.click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  const alpha = settings.getByRole("button", { name: "Check Alpha" });
  await alpha.press("Enter");
  await poll(() => calls.some(({ request }) => request.action === "widget.activate"));
  const progress = settings.getByRole("status").filter({ hasText: "Running widget action…" });
  await progress.waitFor();
  await settings.getByRole("button", { name: "Beta", exact: true }).click();
  await progress.waitFor({ state: "hidden" });
  const result = page.waitForResponse((response) => response.url().endsWith("/widget.activate"));
  release();
  await afterBrowserReply(page, await result);
  assert(await settings.getByRole("button", { name: "Check Beta" }).isEnabled());
  assert(!await page.getByRole("dialog", { name: "Widget output" }).isVisible());
});

for (const outcome of ["output", "pane", "failure"]) {
  test(`a delayed widget ${outcome} cannot take over newer Settings`, async (t) => {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    const second = { ...userWorkspace, id: "77777777-7777-4777-8777-777777777777", name: "Other workspace", panes: [] };
    const { page, calls } = await start(t, userWorkspace, async (page, state) => {
      state.workspaces = [userWorkspace, second];
      state.settings.document.widgets = [{
        id: "fixture", name: "First check", pinned: true, definition: {
          sources: [], rules: [], actions: [{ id: "check", label: "Check first worktree", kind: "diff" }],
          display: { elements: [{ kind: "button", action: "check" }] },
        },
      }];
      await page.route("**/api/v2/actions/widget.activate", async (route) => {
        const response = await route.fetch();
        await held;
        if (outcome === "failure") {
          await route.fulfill({ status: 400, json: { error: { code: "invalid_request", message: "Old widget failed." } } });
        } else if (outcome === "pane") {
          await route.fulfill({ response, json: { result: rpc("WidgetAction", { Pane: spawnedPane }), cursor: fixture.cursor } });
        } else {
          await route.fulfill({ response });
        }
      });
    });
    const open = page.getByRole("button", { name: "Workspace settings", exact: true });
    const settings = page.getByRole("dialog", { name: "Workspace settings" });
    await page.setViewportSize({ width: 1440, height: 900 });
    if (outcome === "failure") {
      await open.click();
      await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
      await settings.getByRole("button", { name: "Check first worktree" }).click();
      await settings.getByRole("button", { name: "Close", exact: true }).click();
    } else {
      await page.getByRole("region", { name: "Pinned widgets" }).getByRole("button", { name: "Check first worktree" }).click();
      await page.getByTestId("workspace-" + second.id).click();
      await page.getByRole("heading", { name: second.name, exact: true }).waitFor();
    }
    await poll(() => calls.some(({ request }) => request.action === "widget.activate" && request.workspace_id === fixture.workspace));
    await open.click();
    await settings.getByLabel("Workspace name").fill("Keep these edits");
    const delayed = page.waitForResponse((response) => response.url().endsWith("/widget.activate"));
    release();
    await afterBrowserReply(page, await delayed);
    assert(await settings.isVisible());
    assert.equal(await settings.getByLabel("Workspace name").inputValue(), "Keep these edits");
    assert.equal(await settings.locator("#settings-status").textContent(), "");
    assert(!await page.getByRole("dialog", { name: "Widget output" }).isVisible());
  });
}

test("a widget pane result selects the new pane in the initiating Settings view", async (t) => {
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    state.settings.document.widgets = [{
      id: "fixture", name: "Launch check", definition: {
        sources: [], rules: [],
        actions: [{ id: "check", label: "Start check", kind: "diff" }],
        display: { primary_action: "check" },
      },
    }];
    await page.route("**/api/v2/actions/widget.activate", async (route) => {
      const response = await route.fetch();
      const pane = { ...userWorkspace.panes[1], id: spawnedPane };
      state.workspace = { ...state.workspace, panes: [...state.workspace.panes, pane] };
      await route.fulfill({ response, json: { result: rpc("WidgetAction", { RunnerStarted: pane }), cursor: fixture.cursor } });
    });
  });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "Start check" }).click();
  await settings.waitFor({ state: "hidden" });
  await page.getByTestId("terminal-output").getByText("Started runner output", { exact: false }).waitFor();
  assert.equal(calls.find(({ request }) => request.action === "widget.activate").request.action_id, null);
  assert(calls.some(({ request }) => request.action === "terminal.updates" && request.pane_id === spawnedPane));
});

test("pinned widget errors and a successful retry use notices while retaining focus", async (t) => {
  let replies = 0;
  const { page } = await start(t, userWorkspace, async (page, state) => {
    state.settings.document.widgets = [{
      id: "fixture", name: "Check worktree", pinned: true, definition: {
        sources: [], rules: [], actions: [{ id: "check", label: "Check worktree", kind: "diff" }],
        display: { primary_action: "check" },
      },
    }];
    await page.route("**/api/v2/actions/widget.activate", async (route) => {
      const response = await route.fetch();
      if (++replies === 1) {
        await route.fulfill({ status: 400, json: { error: { code: "invalid_request", message: "Failed to check." } } });
      } else if (replies === 2) {
        const payload = await response.json();
        payload.result = rpc("WidgetAction", { Output: { label: "Checks failed", level: "error", details: [] } });
        await route.fulfill({ response, json: payload });
      } else {
        await route.fulfill({ response });
      }
    });
  });
  await page.setViewportSize({ width: 320, height: 190 });
  const trigger = page.getByRole("region", { name: "Pinned widgets" }).getByRole("button", { name: "Check worktree" });
  const notice = page.getByTestId("workbench-status");
  const result = page.getByRole("dialog", { name: "Widget output" });
  for (const [label, level] of [["Failed to check.", "error"], ["Error · Checks failed", "error"], ["OK · Action performed", "ok"]]) {
    await trigger.press("Enter");
    await notice.getByText(label, { exact: level === "ok" || label.startsWith("Error ·") }).waitFor();
    assert.equal(await notice.getAttribute("data-widget-level"), level);
    assert(await trigger.evaluate((node) => node === document.activeElement));
    assert(!await result.isVisible());
  }
});

test("a narrow pinned widget retry stays clear of its outcome notice", async (t) => {
  const action = "Verify checkout";
  const failure = "Could not check the repository because the working directory is no longer available.";
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    state.settings.document.widgets = [{
      id: "release", name: action, pinned: true,
      definition: {
        sources: [], rules: [], actions: [{ id: "verify", label: action, kind: "diff" }],
        display: { style: "button", primary_action: "verify" },
      },
    }];
    await page.route("**/api/v2/actions/widget.activate", async (route) => {
      const response = await route.fetch();
      await route.fulfill({ response, json: {
        cursor: fixture.cursor, result: rpc("WidgetAction", { Output: { label: failure, level: "error", details: [] } }),
      } });
    });
  }, { hasTouch: true });
  const trigger = page.getByRole("region", { name: "Pinned widgets" }).getByRole("button", { name: action, exact: true });
  const notice = page.getByTestId("workbench-status").getByText("Error · " + failure, { exact: true });
  await trigger.tap();
  await notice.waitFor();
  const [actionBounds, noticeBounds] = await Promise.all([trigger.boundingBox(), notice.boundingBox()]);
  assert(noticeBounds.y + noticeBounds.height <= actionBounds.y, "the notice should leave the retry control visible");
  await trigger.tap();
  await poll(() => calls.filter(({ request }) => request.action === "widget.activate").length === 2);
});

test("A workspace modal keeps the mobile page at its original scroll position", async (t) => {
  const { page } = await start(t, userWorkspace, undefined, { ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.setViewportSize({ width: 400, height: 460 });
  const trigger = page.getByRole("button", { name: "Workspace settings", exact: true });
  await trigger.waitFor();
  const background = () => page.evaluate(() => ({
    offset: document.scrollingElement.scrollTop,
    gutter: innerWidth - document.documentElement.clientWidth,
    terminalWidth: document.querySelector(".terminal-viewport").clientWidth,
  }));
  await page.evaluate(() => window.scrollTo(0, 80));
  const behind = page.locator(".layout");
  const thumb = (area) => area.evaluate((node) =>
    getComputedStyle(node).getPropertyValue("--scrollbar-thumb").trim());
  const before = await background();
  const originalThumb = await thumb(behind);
  assert(before.offset > 0 && before.gutter > 0, "the fixture has a scrollable page behind the dialog");
  assert.notEqual(originalThumb, "transparent");
  await trigger.evaluate((button) => button.focus({ preventScroll: true }));
  await page.keyboard.press("Enter");
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.waitFor();
  await page.mouse.move(2, 2);
  await page.mouse.wheel(0, -180);
  await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  const locked = await background();
  assert.equal(locked.offset, before.offset, "a wheel gesture outside the dialog keeps the page still");
  assert.equal(locked.terminalWidth, before.terminalWidth, "the terminal keeps its width behind a modal");
  assert.equal(await page.evaluate(() => getComputedStyle(document.documentElement).overflowY), "hidden");
  assert.equal(await thumb(behind), "transparent", "scrollbars behind the modal are hidden");
  assert.equal(await thumb(settings), originalThumb, "the modal keeps the active scrollbar colors");

  await page.keyboard.press("Escape");
  await settings.waitFor({ state: "hidden" });
  assert(await trigger.evaluate((button) => button === document.activeElement));
  assert.deepEqual(await background(), before);
  assert.equal(await thumb(behind), originalThumb);
  await page.mouse.wheel(0, -180);
  await page.waitForFunction(() => document.scrollingElement.scrollTop === 0);

  const afterLayout = () => page.evaluate(() =>
    new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  await trigger.click();
  await settings.waitFor();
  await page.setViewportSize({ width: 1000, height: 800 });
  await afterLayout();
  const wideWhileOpen = await background();
  await page.keyboard.press("Escape");
  await settings.waitFor({ state: "hidden" });
  const wide = await background();
  assert.equal(wide.gutter, 0);
  assert.equal(wideWhileOpen.terminalWidth, wide.terminalWidth,
    "resizing to a wide viewport removes the compact gutter while the modal stays open");

  await trigger.click();
  await settings.waitFor();
  assert.deepEqual(await background(), wide, "a page without a scrollbar keeps its full width");
  await page.setViewportSize({ width: 400, height: 460 });
  await afterLayout();
  assert.equal((await background()).terminalWidth, before.terminalWidth,
    "resizing to a compact viewport preserves the gutter while the modal stays open");
  await page.keyboard.press("Escape");
  await settings.waitFor({ state: "hidden" });
});

test("Custom widgets scroll to later choices and open the selected editor", async (t) => {
  const names = ["Worktree", "Checks", "Health API", "Release checklist", "Validate config",
    "Dependency audit", "Static analysis", "Deployment readiness"];
  const { page } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.widgets = names.map((name, index) => ({
      id: "widget-" + index, name, pinned: index === 0, definition: { sources: [], rules: [], actions: [], display: {} },
    }));
  }, { deviceScaleFactor: 1.5, ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.setViewportSize({ width: 960, height: 480 });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  const picker = settings.getByRole("group", { name: "Choose widget" });
  assert.deepEqual(await picker.getByRole("button").allTextContents(), names);
  const close = settings.getByRole("button", { name: "Close", exact: true });
  const scroll = () => settings.locator("#settings-content").evaluate((node) => node.scrollTop);
  const before = await scroll();
  await close.press("PageDown");
  assert(await scroll() > before, "Page Down scrolls the chooser from the header");

  await page.setViewportSize({ width: 400, height: 640 });
  const [first, second] = await Promise.all([picker.getByRole("button").nth(0).boundingBox(),
    picker.getByRole("button").nth(1).boundingBox()]);
  assert.equal(first.x, second.x);
  assert(first.y + first.height <= second.y);
  const last = picker.getByRole("button", { name: names.at(-1), exact: true });
  await last.press("Enter");
  assert.equal(await last.getAttribute("aria-current"), "true");
  assert(await last.evaluate((node) => node === document.activeElement));
  assert(await scroll() > 0, "the compact chooser scrolls inside its settings pane");
  assert.equal(await settings.evaluate((node) => node.scrollTop), 0);
  assert(await settings.getByRole("button", { name: "Custom widgets", exact: true })
    .evaluate((node) => {
      const rect = node.getBoundingClientRect();
      return node.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
    }), "the section controls are reachable after scrolling the chooser");
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.mouse.move(0, 0);
    await page.screenshot({ path: join(capture, "browser-widget-chooser-scroll.png") });
    await page.setViewportSize({ width: 816, height: 568 });
    await picker.getByRole("button", { name: "Worktree", exact: true }).click();
    await settings.getByRole("button", { name: "Remove widget", exact: true }).scrollIntoViewIfNeeded();
    await page.mouse.move(0, 0);
    await settings.screenshot({ path: join(capture, "browser-widget-management-actions.png") });
    await page.setViewportSize({ width: 400, height: 640 });
    await last.press("Enter");
  }
  await settings.getByRole("button", { name: "Edit widget", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "Edit widget", exact: true });
  assert.equal(await editor.getByRole("textbox", { name: "Widget name", exact: true }).inputValue(), names.at(-1));
});

test("short widget Settings can swipe from the report back to navigation", async (t) => {
  const name = "Validate config";
  const { page } = await start(t, userWorkspace, async (page, state) => {
    const actions = Array.from({ length: 12 }, (_, index) => ({
      id: "inspect-" + (index + 1), label: "Inspect change " + (index + 1), kind: "diff",
    }));
    state.settings.document.widgets = [{
      id: "validate", name, pinned: true,
      definition: {
        sources: [], rules: [],
        actions: [{ id: "validate", label: name, kind: "diff" }, ...actions],
        display: { style: "button", primary_action: "validate" },
      },
    }];
    await page.route("**/api/v2/actions/widget.results", (route) => route.fulfill({ json: {
      cursor: fixture.cursor, result: rpc("WidgetResults", [{ id: "validate", result: {
        label: "Configuration needs review", level: "error", details: [["Check", "Config paths"]],
      } }]),
    } }));
  }, { hasTouch: true, ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.setViewportSize({ width: 320, height: 262 });
  await page.getByRole("region", { name: "Pinned widgets" }).getByRole("button", { name: "Details for " + name }).tap();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByText("Other declared actions", { exact: true }).tap();
  await settings.getByRole("button", { name: "Inspect change 12", exact: true }).waitFor();
  const preferences = settings.getByRole("button", { name: "Preferences", exact: true });
  const hitPoint = () => preferences.evaluate((node) => {
    const bounds = node.getBoundingClientRect();
    const x = bounds.x + bounds.width / 2;
    const y = bounds.y + bounds.height / 2;
    return node.contains(document.elementFromPoint(x, y)) ? { x, y } : null;
  });
  assert.equal(await hitPoint(), null);
  const background = await page.evaluate(() => window.scrollY);
  const cdp = await page.context().newCDPSession(page);
  let point;
  for (let swipe = 0; swipe < 6 && !point; swipe++) {
    const { x, y, distance } = await settings.evaluate((dialog) => {
      const body = dialog.querySelector("#settings-content").getBoundingClientRect();
      const y = Math.round(Math.max(body.top, dialog.querySelector("header").getBoundingClientRect().bottom) + 20);
      return { x: Math.round(body.left + 40), y, distance: Math.min(96, Math.round(dialog.getBoundingClientRect().bottom - y - 8)) };
    });
    await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y }] });
    for (let step = 1; step <= 8; step++) {
      await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x, y: y + Math.round(distance * step / 8) }] });
    }
    await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    // Let Chromium finish the swipe before measuring the next hit target.
    await page.waitForTimeout(140);
    point = await hitPoint();
  }
  assert(point, "swiping from the report should reveal Preferences without programmatic scrolling");
  assert.equal(await page.evaluate(() => window.scrollY), background);
  await preferences.tap();
  await settings.getByRole("heading", { name: "Preferences", exact: true }).waitFor();
  assert.equal(await preferences.getAttribute("aria-current"), "true");
});

for (const scrollAway of [false, true]) {
  const description = scrollAway
    ? "short widget Settings preserves deliberate scrolling during a widget action"
    : "short widget Settings shows pending and completed action feedback after a tap";
  test(description, async (t) => {
    const name = "Release verification";
    const action = "Verify checkout";
    const { page, calls } = await start(t, userWorkspace, async (page, state) => {
      state.settings.document.widgets = [{
        id: "release", name, pinned: true,
        definition: {
          sources: [], rules: [], actions: [{ id: "verify", label: action, kind: "diff" }],
          display: { style: "button", primary_action: "verify" },
        },
      }];
      await page.route("**/api/v2/actions/widget.results", (route) => route.fulfill({ json: {
        cursor: fixture.cursor, result: rpc("WidgetResults", [{ id: "release", result: {
          label: "Ready", level: "ok", details: [["Check", "Configuration path"]],
        } }]),
      } }));
    }, { hasTouch: true, ignoreDefaultArgs: ["--hide-scrollbars"] });
    await page.setViewportSize({ width: 320, height: 262 });
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    await page.route("**/api/v2/actions/widget.activate", async (route) => {
      const response = await route.fetch();
      await held;
      await route.fulfill({ response, json: {
        cursor: fixture.cursor, result: rpc("WidgetAction", { Output: {
          label: "Repository verification complete", level: "ok",
          details: [["Working tree", "Clean"], ["Branch", "main"], ["Pending changes", "None"]],
        } }),
      } });
    }, { times: 1 });
    const inViewport = (locator) => locator.evaluate((node) => {
      const text = document.createRange();
      text.selectNodeContents(node);
      return [...text.getClientRects()].some(({ x, y, width, height }) =>
        width > 0 && height > 0 && node.contains(document.elementFromPoint(x + width / 2, y + height / 2)));
    });
    await page.getByRole("region", { name: "Pinned widgets" }).getByRole("button", { name: "Details for " + name }).tap();
    const settings = page.getByRole("dialog", { name: "Workspace settings" });
    const trigger = settings.getByRole("article").getByRole("button", { name: action, exact: true });
    await trigger.tap();
    await poll(() => calls.some(({ request }) => request.action === "widget.activate"));
    const progress = settings.getByText("Running widget action…", { exact: true });
    await progress.waitFor();
    assert(await inViewport(progress), "pending feedback should be visible without scrolling");
    assert(await trigger.evaluate((node) => node === document.activeElement));
    if (scrollAway) {
      await page.keyboard.press("Home");
      assert.equal(await settings.locator("#settings-content").evaluate((node) => node.scrollTop), 0);
      assert(await trigger.evaluate((node) => node === document.activeElement));
    }
    release();
    const status = settings.getByText("OK · Repository verification complete", { exact: true });
    await status.waitFor();
    await progress.waitFor({ state: "hidden" });
    if (scrollAway) {
      assert.equal(await settings.locator("#settings-content").evaluate((node) => node.scrollTop), 0);
      assert.equal(await settings.evaluate((node) => node.scrollTop), 0);
    } else {
      assert(await inViewport(status), "completed feedback should be visible without scrolling");
      const heading = settings.getByRole("heading", { name: "Action output", exact: true });
      assert(await inViewport(heading), "the inline output should start within the viewport");
    }
    assert(await trigger.evaluate((node) => node === document.activeElement));
    assert(await settings.getByText("Clean", { exact: true }).isVisible());
  });
}

test("widget details scroll to the final declared action", async (t) => {
  const name = "Validate config";
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    const inspection = Array.from({ length: 12 }, (_, index) => {
      const number = String(index + 1).padStart(2, "0");
      return { id: "inspect-" + number, label: "Inspect change " + number, kind: "diff" };
    });
    state.settings.document.widgets = [{
      id: "validate", name, pinned: true,
      definition: {
        sources: [], rules: [],
        actions: [{ id: "validate", label: name, kind: "diff" }, ...inspection],
        display: { style: "button", primary_action: "validate" },
      },
    }];
    await page.route("**/api/v2/actions/widget.results", (route) => route.fulfill({ json: {
      cursor: fixture.cursor, result: rpc("WidgetResults", [{ id: "validate", result: {
        label: "Configuration needs review", level: "error", details: [["Check", "Config paths"]],
      } }]),
    } }));
  }, { deviceScaleFactor: 1.5, ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 640, height: 480 });
  const pinned = page.getByRole("region", { name: "Pinned widgets" });
  await pinned.getByRole("button", { name: "Details for " + name }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const readings = settings.locator(".widget-result details");
  await readings.locator("summary").waitFor();
  if (await readings.getAttribute("open") !== null) await readings.locator("summary").press("Enter");
  const disclosure = settings.getByText("Other declared actions", { exact: true });
  await disclosure.press("Enter");
  const top = () => settings.locator("#settings-content").evaluate((node) => node.scrollTop);
  const initial = await top();
  const outerTop = await settings.evaluate((node) => node.scrollTop);
  await disclosure.press("PageDown");
  assert(await top() > initial);
  assert.equal(await settings.evaluate((node) => node.scrollTop), outerTop);
  const actions = settings.getByRole("button", { name: /^Inspect change / });
  assert.equal(await actions.count(), 12);
  const last = actions.last();
  await last.focus();
  assert.equal(await last.textContent(), "Inspect change 12");
  assert(await last.evaluate((node) => {
    const scroll = [node.closest("dialog"), node.closest("#settings-content")];
    return node === document.activeElement && scroll.some((parent) => parent?.scrollTop > 0);
  }));
  const close = settings.getByRole("button", { name: "Close", exact: true });
  const closeReachable = () => close.evaluate((node) => {
    const rect = node.getBoundingClientRect();
    const header = node.parentElement.getBoundingClientRect();
    const modal = node.closest("dialog").getBoundingClientRect();
    const hit = document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2);
    return Math.abs(header.top - modal.top) <= 2 && rect.bottom <= modal.bottom && node.contains(hit);
  });
  assert(await closeReachable(), "Close stays reachable at the end of the action list");
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-widget-action-list-scroll.png") });
  await page.setViewportSize({ width: 320, height: 400 });
  await last.scrollIntoViewIfNeeded();
  assert(await closeReachable(), "Close stays reachable on a phone");

  await page.setViewportSize({ width: 320, height: 240 });
  await close.evaluate((button) => button.focus({ preventScroll: true }));
  await settings.evaluate((dialog) => {
    dialog.scrollTop = 0;
    const content = dialog.querySelector("#settings-content");
    content.scrollTop = content.scrollHeight;
  });
  await page.keyboard.press("PageDown");
  assert(await settings.evaluate((dialog) => dialog.scrollTop > 0),
    "a short dialog scrolls when the pane reaches the end");
  assert(await closeReachable(), "Close stays reachable during short-dialog scrolling");
  const positions = () => settings.evaluate((dialog) =>
    [dialog, dialog.querySelector("#settings-content")].map((area) => ({
      offset: area.scrollTop, end: area.scrollHeight - area.clientHeight,
    })));
  await page.keyboard.press("Home");
  assert((await positions()).every(({ offset }) => offset === 0), "Home returns both scroll areas to the start");
  await page.keyboard.press("End");
  assert((await positions()).every(({ offset, end }) => Math.abs(offset - end) < 2),
    "End reaches the bottom of both scroll areas");
  await last.press("Enter");
  await settings.getByText("OK · Declared action performed", { exact: true }).waitFor();
  const invocation = calls.find(({ request }) => request.action === "widget.invoke").request;
  assert.equal(invocation.widget, "validate");
  assert.equal(invocation.action_id, "inspect-12");
});

test("template instantiation keeps the reference and separates displayed and other widget actions", async (t) => {
  const { page, calls, state } = await start(t, userWorkspace, undefined, {
    deviceScaleFactor: 1.5, ignoreDefaultArgs: ["--hide-scrollbars"],
  });
  state.library.templates = [{
    id: "health", name: "Team health", definition: {
      sources: [], rules: [],
      actions: [{ id: "visible", label: "Show result", kind: "diff" }, { id: "other", label: "Open other result", kind: "diff" }],
      display: { primary_action: "visible", summary: [], details: [], elements: [
        { kind: "label", text: "First element" }, { kind: "button", action: "visible" }, { kind: "label", text: "Last element" },
      ] },
    },
  }];
  await page.getByRole("heading", { name: userWorkspace.name }).waitFor();
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByRole("button", { name: "Templates", exact: true }).click();
  await settings.getByRole("button", { name: "Use template" }).click();
  await settings.getByText("Template added to the workspace.").waitFor();
  await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
  await settings.getByRole("button", { name: "Pin to bar", exact: true }).click();
  await settings.getByText("Widget pinned.").waitFor();
  await settings.getByText("Other declared actions").click();
  const result = page.getByRole("dialog", { name: "Widget output" });
  const declared = settings.getByRole("button", { name: "Open other result", exact: true });
  await declared.focus();
  const edited = state.settings.document.widgets[0];
  await page.route("**/api/v2/actions/widget.results", (route) => route.fulfill({ json: {
    cursor: fixture.cursor, result: rpc("WidgetResults", [{ id: edited.id, result: {
      label: "Updated widget status", level: "ok", details: [],
    } }]),
  } }), { times: 1 });
  await page.evaluate(() => refreshWorkspaceSurface(workspaceId, true));
  await settings.getByText("OK · Updated widget status", { exact: true }).waitFor();
  assert(await declared.isVisible());
  assert(await declared.evaluate((node) => node === document.activeElement));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await settings.screenshot({ path: join(capture, "browser-widget-actions-refreshed.png") });
  await declared.press("Enter");
  await settings.getByText("OK · Declared action performed", { exact: true }).waitFor();
  assert(!await result.isVisible());
  assert(await declared.evaluate((node) => node === document.activeElement));
  await page.route("**/api/v2/actions/widget.invoke", async (route) => {
    const response = await route.fetch();
    const payload = await response.json();
    payload.result = rpc("WidgetAction", {
      Output: { label: "Checked changes", level: "warn", details: [["Output", "First line\nSecond line"]] },
    });
    await route.fulfill({ response, json: payload });
  }, { times: 1 });
  await declared.press("Enter");
  const inlineOutput = settings.getByRole("region", { name: "Action output", exact: true });
  await settings.getByRole("status").getByText("Warning · Checked changes", { exact: true }).waitFor();
  assert.equal(await inlineOutput.locator("pre").textContent(), "First line\nSecond line");
  assert(await declared.evaluate((node) => node === document.activeElement));
  assert(!await result.isVisible());

  await page.evaluate(() => refreshWorkspaceSurface(workspaceId, true));
  await settings.getByText("OK · Healthy", { exact: true }).waitFor();
  assert.equal(await inlineOutput.locator("pre").textContent(), "First line\nSecond line");
  const refresh = settings.getByRole("button", { name: "Refresh result" });
  await page.route("**/api/v2/actions/widget.refresh", (route) => route.fulfill({ json: {
    cursor: fixture.cursor, result: rpc("WidgetResults", []),
  } }), { times: 1 });
  await refresh.press("Enter");
  await settings.getByText("The widget returned no result. Refresh again to retry.", { exact: true }).waitFor();
  assert.equal(await inlineOutput.locator("pre").textContent(), "First line\nSecond line");
  assert(await refresh.evaluate((node) => node === document.activeElement));

  await refresh.press("Enter");
  await settings.getByText("Widget result refreshed.", { exact: true }).waitFor();
  await settings.getByText("OK · Checks just refreshed", { exact: true }).waitFor();
  assert(!await inlineOutput.isVisible());
  assert(!await settings.getByText("Warning · Checked changes", { exact: true }).isVisible());
  assert(await refresh.evaluate((node) => node === document.activeElement));
  await settings.getByRole("button", { name: "Close", exact: true }).click();
  await page.setViewportSize({ width: 1100, height: 720 });
  const pinned = page.getByRole("region", { name: "Pinned widgets" });
  const text = await pinned.textContent();
  assert(text.indexOf("First element") < text.indexOf("Show result"));
  assert(text.indexOf("Show result") < text.indexOf("Last element"));
  const patch = "diff --git a/service.py b/service.py\n\n- pending\n+ verified\n+# " +
    "Verify the readiness endpoint and check the response status. ".repeat(22) + "End of check.";
  await page.route("**/api/v2/actions/widget.activate", async (route) => {
    const response = await route.fetch();
    const payload = await response.json();
    payload.result = rpc("WidgetAction", {
      Output: { label: "Action performed", level: "ok", details: [["Output", patch], ["Untracked files", "notes.txt"]] },
    });
    await route.fulfill({ response, json: payload });
  }, { times: 1 });
  const action = pinned.getByRole("button", { name: "Show result" });
  const originalAction = await action.elementHandle();
  await action.click();
  const resultStatus = result.getByText("OK · Action performed", { exact: true });
  await resultStatus.waitFor();
  await result.getByRole("heading", { name: "Output", exact: true }).waitFor();
  const console = result.locator("pre[aria-labelledby]");
  assert.equal(await result.getByRole("heading", { name: "Widget output", exact: true }).getAttribute("data-icon"), "output");
  assert.equal(await result.getByRole("button", { name: "Close", exact: true }).count(), 1);
  assert.equal(await console.textContent(), patch);
  assert.equal(await console.getAttribute("tabindex"), "0");
  assert(await console.evaluate((node) => node.scrollWidth <= node.clientWidth));
  assert.deepEqual(await result.locator(".output-metadata > *").allTextContents(), ["Untracked files", "notes.txt"]);
  const changedWidget = state.settings.document.widgets[0];
  await page.route("**/api/v2/actions/widget.results", (route) => route.fulfill({ json: {
    cursor: fixture.cursor, result: rpc("WidgetResults", [{ id: changedWidget.id, result: {
      label: "Updated while output is open", level: "ok", details: [],
    } }]),
  } }));
  await page.evaluate(() => refreshWorkspaceSurface(workspaceId, true));
  assert(!(await originalAction.evaluate((node) => node.isConnected)));
  const closeOutput = result.getByRole("button", { name: "Close", exact: true });
  if (capture) {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.setViewportSize({ width: 640, height: 480 });
    await closeOutput.press("End");
    await page.screenshot({ path: join(capture, "browser-widget-output-scroll.png") });
  }
  await page.setViewportSize({ width: 320, height: 190 });
  const outputBody = result.locator(".tool-output-content");
  await closeOutput.press("Home");
  assert(await closeOutput.evaluate((node) => {
    const rect = node.getBoundingClientRect();
    const style = getComputedStyle(node);
    const underline = getComputedStyle(node, "::after");
    return Math.min(rect.width, rect.height) >= 44 && node.matches(":focus-visible") &&
      underline.width === "10px" && style.outlineStyle === "none" && style.borderTopWidth === "0px";
  }));
  const [statusBefore, outputBounds, closeBefore] = await Promise.all([
    resultStatus.boundingBox(), outputBody.boundingBox(), closeOutput.boundingBox(),
  ]);
  assert(statusBefore.y + statusBefore.height <= outputBounds.y, "status belongs above the scrolling output");
  assert(outputBounds.height >= 44, "the short dialog should still show at least two lines of output");
  assert(await outputBody.evaluate((body) => body.offsetWidth > body.clientWidth));
  await closeOutput.press("End");
  assert(await outputBody.evaluate((body) => body.scrollHeight - body.clientHeight - body.scrollTop < 1));
  assert.deepEqual(await resultStatus.boundingBox(), statusBefore);
  assert.deepEqual(await closeOutput.boundingBox(), closeBefore);
  await closeOutput.press("Home");
  assert.equal(await outputBody.evaluate((body) => body.scrollTop), 0);
  await closeOutput.press("ArrowDown");
  assert.equal(await outputBody.evaluate((body) => body.scrollTop), 22);
  await closeOutput.press("ArrowUp");
  assert.equal(await outputBody.evaluate((body) => body.scrollTop), 0);
  await closeOutput.press("PageDown");
  assert(await outputBody.evaluate((body) => body.scrollTop > 0));
  assert(await closeOutput.evaluate((node) => node === document.activeElement));
  await result.getByRole("button", { name: "Close", exact: true }).click();
  await page.waitForFunction(() => {
    const active = document.activeElement;
    return active?.matches("#pinned-widgets .widget-strip-compact") &&
      active.getAttribute("aria-label") === "Details for Team health";
  });
  await page.setViewportSize({ width: 1100, height: 720 });
  await page.route("**/api/v2/actions/widget.activate", (route) => route.fulfill({ json: {
    result: rpc("WidgetAction", { OpenUrl: "https://example.test/report" }), cursor: fixture.cursor,
  } }), { times: 1 });
  await action.press("Enter");
  await result.getByRole("link", { name: "Open https://example.test/report" }).waitFor();
  assert.equal(await resultStatus.count(), 0, "a link action must not inherit the previous result status");
  await closeOutput.press("Enter");
  const { widget } = calls.find(({ request }) => request.action === "widget.create").request;
  assert.equal(widget.template, "health");
  const direct = calls.find(({ request }) => request.action === "widget.invoke").request;
  const { cols, rows, ...activation } = calls.find(({ request }) => request.action === "widget.activate").request;
  assert.deepEqual(direct, {
    action: "widget.invoke", workspace_id: fixture.workspace, widget: widget.id, revision: 5, action_id: "other",
  });
  assert.deepEqual(activation, { ...direct, action: "widget.activate", action_id: "visible" });
  assert(Number.isInteger(cols) && Number.isInteger(rows));
});

test("pane widget settings keep Cargo shortcuts reachable and save visibility by keyboard", async (t) => {
  const workspace = { ...userWorkspace, project: { ...userWorkspace.project, tools: ["Cargo"] } };
  const { page, state } = await start(t, workspace);
  const opener = page.getByRole("button", { name: "Workspace settings", exact: true });
  const dialog = page.getByRole("dialog", { name: "Workspace settings" });
  const selectPane = dialog.getByRole("button", { name: "Pane widgets", exact: true });
  const settings = dialog.getByRole("group", { name: "Cargo shortcuts" });
  await page.setViewportSize({ width: 320, height: 720 });
  await opener.click();
  await selectPane.click();
  const test = settings.getByRole("checkbox", { name: "Show Cargo Test", exact: true });
  const check = settings.getByRole("checkbox", { name: "Show Cargo Check", exact: true });
  await test.waitFor({ timeout: 5000 });
  assert((await test.locator("..").boundingBox()).height >= 44);
  assert((await test.boundingBox()).y < (await dialog.getByLabel("Enabled").first().boundingBox()).y);
  assert(await test.isChecked());
  assert(await check.isChecked());
  await test.press("Space");
  assert.equal(await test.isChecked(), false);
  await dialog.getByRole("button", { name: "Save shared settings" }).press("Enter");
  await dialog.getByText("Shared settings saved.").waitFor();
  assert.equal(state.settings.document.pane_widgets.hide_cargo_test, true);
  assert.equal(state.settings.document.pane_widgets.hide_cargo_check, false);
  await dialog.getByRole("button", { name: "Close", exact: true }).click();
  const footer = page.locator("#workbench-footer");
  assert.equal(await footer.getByRole("button", { name: "Cargo Test", exact: true }).count(), 0);
  assert(await footer.getByRole("button", { name: "Cargo Check", exact: true }).isVisible());
  await opener.click();
  await selectPane.click();
  assert.equal(await test.isChecked(), false);
  assert(await check.isChecked());
});

test("Workspace and Pane widgets keep Save and conflict recovery visible on a phone", async (t) => {
  const { page, state } = await start(t);
  await page.setViewportSize({ width: 320, height: 420 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const footer = settings.locator("#settings-actions");
  const save = footer.getByRole("button", { name: "Save shared settings" });
  const buttonIsReachable = (button) => button.evaluate((node) => {
    const { x, y, width, height } = node.getBoundingClientRect();
    return y >= 0 && y + height <= innerHeight &&
      node.contains(document.elementFromPoint(x + width / 2, y + height / 2));
  });

  await save.waitFor();
  await settings.evaluate((dialog) => { dialog.scrollTop = 0; });
  assert(await buttonIsReachable(save), "Workspace Save should be visible before scrolling");
  const pane = settings.getByRole("button", { name: "Pane widgets", exact: true });
  await pane.click();
  await settings.evaluate((dialog) => { dialog.scrollTop = 0; });
  assert(await buttonIsReachable(save), "Pane widgets Save should be visible before scrolling");

  const runner = settings.getByRole("group", { name: "Runner", exact: true });
  const label = runner.getByRole("textbox", { name: "Label", exact: true });
  await label.focus();
  assert(await label.evaluate((node) => node.getBoundingClientRect().bottom <=
    document.getElementById("settings-actions").getBoundingClientRect().top + 1));
  await label.fill("My runner");

  state.settingsConflict = true;
  await save.press("Enter");
  await footer.getByRole("status").getByText("Workspace settings changed", { exact: false }).waitFor();
  const recover = footer.getByRole("button", { name: "Load current settings", exact: true });
  assert(await buttonIsReachable(recover));
  assert.equal(await label.inputValue(), "My runner");
  await page.waitForFunction(() => document.activeElement === document.getElementById("load-settings-current"));
  assert(await save.isDisabled());
  await recover.press("Enter");
  assert(await pane.evaluate((node) => node === document.activeElement));
  assert.equal(await label.inputValue(), "");
  assert(await save.isEnabled());
  await save.press("Enter");
  await footer.getByRole("status").getByText("Shared settings saved.", { exact: true }).waitFor();
  assert(await save.evaluate((node) => node === document.activeElement));
  assert(await buttonIsReachable(save));

  await page.setViewportSize({ width: 320, height: 280 });
  await label.scrollIntoViewIfNeeded();
  await label.focus();
  assert(await buttonIsReachable(label));
  await save.scrollIntoViewIfNeeded();
  assert(await buttonIsReachable(save));
});

test("a delayed Settings save conflict preserves newer keyboard focus and the draft", async (t) => {
  const { page, state, calls } = await start(t);
  await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const name = settings.getByRole("textbox", { name: "Workspace name", exact: true });
  const save = settings.getByRole("button", { name: "Save shared settings", exact: true });
  const recover = settings.getByRole("button", { name: "Load current settings", exact: true });
  let release;
  let entered;
  const held = new Promise((resolve) => { release = resolve; });
  const began = new Promise((resolve) => { entered = resolve; });
  t.after(release);
  state.settingsConflict = true;
  await page.route("**/api/v2/actions/settings.update", async (route) => {
    entered();
    await held;
    await route.continue();
  }, { times: 1 });
  await name.fill("Keep this draft");
  await save.press("Enter");
  await began;
  await name.focus();
  release();
  await recover.waitFor();
  await page.waitForFunction(() => !document.getElementById("settings").dataset.busy);
  assert(await name.evaluate((node) => node === document.activeElement));
  assert.equal(await name.inputValue(), "Keep this draft");
  assert(await save.isDisabled());
  await name.press("Control+s");
  assert.equal(calls.filter(({ request }) => request.action === "settings.update").length, 1);
});

test("pane widget settings offer desktop presets and preserve custom values", async (t) => {
  const { page, state } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.pane_widgets = {
      service: { preset: "custom", show_warnings: true },
      runner: { preset: "cargo-test" },
    };
  });
  const opener = page.getByRole("button", { name: "Workspace settings", exact: true });
  const dialog = page.getByRole("dialog", { name: "Workspace settings" });
  await page.setViewportSize({ width: 1100, height: 800 });
  await opener.click();
  await dialog.getByRole("button", { name: "Pane widgets", exact: true }).click();
  const service = dialog.getByRole("group", { name: "Service", exact: true });
  const runner = dialog.getByRole("group", { name: "Runner", exact: true });
  const servicePreset = service.getByRole("combobox", { name: "Preset", exact: true });
  const runnerPreset = runner.getByRole("combobox", { name: "Preset", exact: true });
  const custom = service.getByRole("textbox", { name: "Custom preset", exact: true });

  assert.equal(await custom.inputValue(), "custom");
  assert.deepEqual(await servicePreset.locator("option").allTextContents(), ["Project default", "Service", "Command", "Custom"]);
  assert.deepEqual(await runnerPreset.locator("option").allTextContents(), ["Project default", "Cargo Test", "Cargo Check", "Command", "Custom"]);
  assert.equal(await runnerPreset.inputValue(), "cargo-test");
  const enabled = runner.getByRole("combobox", { name: "Enabled", exact: true });
  assert.equal((await runnerPreset.boundingBox()).y, (await enabled.boundingBox()).y);
  const duration = runner.getByRole("combobox", { name: "Show duration", exact: true });
  const warnings = runner.getByRole("combobox", { name: "Show warnings", exact: true });
  assert.equal((await duration.boundingBox()).y, (await warnings.boundingBox()).y);

  await custom.fill("my-service");
  await servicePreset.selectOption("service");
  assert.equal(await custom.count(), 0);
  await servicePreset.selectOption({ label: "Custom" });
  assert.equal(await custom.inputValue(), "my-service");
  await runnerPreset.selectOption({ label: "Cargo Check" });
  await enabled.selectOption("false");
  await duration.selectOption("false");
  await page.setViewportSize({ width: 320, height: 720 });
  assert((await runnerPreset.boundingBox()).y > (await enabled.boundingBox()).y);
  assert((await warnings.boundingBox()).y > (await duration.boundingBox()).y);
  await dialog.getByRole("button", { name: "Save shared settings" }).press("Enter");
  await dialog.getByText("Shared settings saved.").waitFor();
  assert.equal(state.settings.document.pane_widgets.service.preset, "my-service");
  assert.equal(state.settings.document.pane_widgets.service.show_warnings, true);
  assert.equal(state.settings.document.pane_widgets.runner.preset, "cargo-check");
  assert.equal(state.settings.document.pane_widgets.runner_enabled, false);
  assert.equal(state.settings.document.pane_widgets.runner.show_duration, false);
  assert.equal(await servicePreset.inputValue(), "custom");
  assert.equal(await custom.inputValue(), "my-service");

  await runnerPreset.selectOption({ label: "Project default" });
  await dialog.getByRole("button", { name: "Save shared settings" }).press("Enter");
  await poll(() => state.settings.document.pane_widgets.runner.preset === null);
  assert.equal(state.settings.document.pane_widgets.runner_enabled, false);
});

test("Pane widgets can remove a widget in the draft while Hide preserves its settings", async (t) => {
  const { page, state, calls } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.pane_widgets = {
      service: { preset: "my-service", label: "Preview server", show_duration: false, show_warnings: true },
      runner: { preset: "cargo-check", label: "Checks" },
      hide_cargo_test: true,
    };
  });
  const opener = page.getByRole("button", { name: "Workspace settings", exact: true });
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const pane = settings.getByRole("button", { name: "Pane widgets", exact: true });
  const service = settings.getByRole("group", { name: "Service", exact: true });
  const remove = service.getByRole("button", { name: "Remove service widget", exact: true });
  const add = service.getByRole("button", { name: "Add service widget", exact: true });
  const enabled = service.getByRole("combobox", { name: "Enabled", exact: true });
  const preset = service.getByRole("combobox", { name: "Preset", exact: true });
  const custom = service.getByRole("textbox", { name: "Custom preset", exact: true });
  await page.setViewportSize({ width: 320, height: 720 });
  await opener.click();
  await pane.click();
  assert.equal((await remove.boundingBox()).height, 29);
  await page.setViewportSize({ width: 1100, height: 800 });
  assert.equal((await remove.boundingBox()).height, 29);
  await page.setViewportSize({ width: 320, height: 720 });

  await enabled.selectOption("false");
  assert.equal(await custom.inputValue(), "my-service");
  assert.equal(await add.getAttribute("data-icon"), "add");
  await add.press("Enter");
  assert.equal(await enabled.inputValue(), "true");
  assert.equal(await custom.inputValue(), "my-service");

  assert.equal(await remove.getAttribute("data-icon"), "close");
  await remove.press("Enter");
  assert(await add.evaluate((node) => document.activeElement === node));
  assert.equal(await enabled.inputValue(), "false");
  assert.equal(await preset.inputValue(), "");
  assert.equal(await service.getByRole("textbox", { name: "Label", exact: true }).inputValue(), "");
  assert.equal(await service.getByRole("combobox", { name: "Show duration", exact: true }).inputValue(), "default");
  assert.equal(await service.getByRole("combobox", { name: "Show warnings", exact: true }).inputValue(), "default");
  await preset.selectOption({ label: "Custom" });
  assert.equal(await custom.inputValue(), "");
  await settings.getByRole("button", { name: "Cancel", exact: true }).click();
  assert.equal(calls.filter(({ request }) => request.action === "settings.update").length, 0);

  await opener.click();
  await pane.click();
  assert.equal(await custom.inputValue(), "my-service");
  await remove.press("Enter");
  state.settingsConflict = true;
  const save = settings.getByRole("button", { name: "Save shared settings" });
  await save.press("Enter");
  const loadCurrent = settings.getByRole("button", { name: "Load current settings", exact: true });
  await loadCurrent.waitFor();
  assert.equal(await enabled.inputValue(), "false");
  assert.equal(await preset.inputValue(), "");
  assert.equal(state.settings.document.pane_widgets.service.preset, "my-service");

  await loadCurrent.click();
  assert.equal(await custom.inputValue(), "my-service");
  await remove.press("Enter");
  await save.press("Enter");
  await settings.getByText("Shared settings saved.").waitFor();
  const saved = state.settings.document.pane_widgets;
  assert.equal(saved.service_enabled, false);
  assert.deepEqual(saved.service, { preset: null, label: null, show_duration: null, show_warnings: null });
  assert.equal(saved.runner.preset, "cargo-check");
  assert.equal(saved.runner.label, "Checks");
  assert.equal(saved.hide_cargo_test, true);
});

test("removing an automatic Runner saves Hide when no pane widget settings exist", async (t) => {
  const { page, state } = await start(t);
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  await settings.getByRole("button", { name: "Pane widgets", exact: true }).click();
  const runner = settings.getByRole("group", { name: "Runner", exact: true });
  const remove = runner.getByRole("button", { name: "Remove runner widget", exact: true });
  await remove.waitFor();
  state.workspace = { ...userWorkspace, panes: userWorkspace.panes.filter((pane) => pane.role !== "runner") };
  await page.evaluate(() => refreshWorkspace(true));
  await runner.getByRole("button", { name: "Add runner widget", exact: true }).waitFor();
  state.workspace = userWorkspace;
  await page.evaluate(() => refreshWorkspace(true));
  await remove.press("Enter");
  await settings.getByRole("button", { name: "Save shared settings" }).press("Enter");
  await settings.getByText("Shared settings saved.").waitFor();
  assert.equal(state.settings.document.pane_widgets?.runner_enabled, false);
  assert.equal(state.settings.document.pane_widgets?.service_enabled, null);
});

test("focused pane summaries apply saved presets, manifest defaults and current status", async (t) => {
  const workspace = {
    ...userWorkspace,
    manifest: {
      runner_command: ["/usr/bin/cargo", "+stable", "test"],
      runner_widget: { show_duration: false },
      service_widget: { label: "Preview server", show_duration: true },
    },
    bound_ports: [{ host_port: 3141 }],
    panes: [
      ...userWorkspace.panes.map((pane) => pane.role === "runner" ? { ...pane, status: "busy" } : pane),
      { ...userWorkspace.panes[1], id: spawnedPane, role: "service", status: "busy" },
    ],
  };
  const { page, state } = await start(t, workspace, (_, state) => {
    state.paneInsights = new Map([
      [secondPane, { phase: "Testing", passed: 3, failed: 0, warnings: 2, elapsed_secs: 7 }],
      [spawnedPane, { phase: "Running", elapsed_secs: 4 }],
    ]);
  });
  const tabs = page.locator("#terminals");
  const summary = page.locator("#pane-widget-summary");
  const status = summary.locator(".widget-status-line");
  await tabs.getByRole("button", { name: "Runner", exact: true }).click();
  await status.getByText("Workspace tests · Testing · 3 passed", { exact: true }).waitFor();
  await summary.getByText("Run details", { exact: true }).press("Enter");
  await summary.getByText("2 warnings", { exact: true }).waitFor();

  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  await settings.getByRole("button", { name: "Pane widgets", exact: true }).click();
  const runner = settings.getByRole("group", { name: "Runner", exact: true });
  await runner.getByRole("combobox", { name: "Preset" }).selectOption("command");
  await runner.getByRole("combobox", { name: "Show duration" }).selectOption("true");
  await settings.getByRole("button", { name: "Save shared settings" }).press("Enter");
  await settings.getByText("Shared settings saved.").waitFor();
  await settings.getByRole("button", { name: "Close", exact: true }).click();
  await status.getByText("Runner · Running · 7s", { exact: true }).waitFor();
  await summary.getByText("3 passed · 2 warnings", { exact: true }).waitFor();

  state.workspace = {
    ...workspace,
    panes: workspace.panes.map((pane) => pane.id === secondPane
      ? { ...pane, status: { exited: { code: 9 } } } : pane),
  };
  await page.evaluate(() => refreshWorkspace(true));
  await status.getByText("Runner · Failed · 7s", { exact: true }).waitFor();
  assert.equal(await status.getAttribute("data-level"), "error");

  state.workspace.panes[1] = {
    ...state.workspace.panes[1], status: { exited: { code: null } }, last_exit_code: 9,
  };
  await page.evaluate(() => refreshWorkspace(true));
  await status.getByText("Runner · Stopped · 7s", { exact: true }).waitFor();
  assert.equal(await status.getAttribute("data-level"), "info");

  await tabs.getByRole("button", { name: "Service", exact: true }).click();
  await status.getByText("Preview server · Running · workspace :3141 · 4s", { exact: true }).waitFor();
  await tabs.getByRole("button", { name: "Agent", exact: true }).click();
  assert.equal(await summary.isVisible(), false);
});

test("an unconfigured Runner failure does not repeat below the terminal tab", async (t) => {
  const { page, state } = await start(t);
  const tab = page.getByTestId("terminal-" + secondPane);
  const summary = page.locator("#pane-widget-summary");
  await tab.click();
  await summary.getByText("Runner · Idle", { exact: true }).waitFor();
  state.workspace = {
    ...state.workspace,
    panes: state.workspace.panes.map((pane) => pane.id === secondPane
      ? { ...pane, status: { exited: { code: 9 } } } : pane),
  };
  await page.evaluate(() => refreshWorkspace(true));
  assert.equal(await tab.getAttribute("data-exit"), "failed");
  assert.equal(await summary.isVisible(), false);
});

test("Cargo footer shortcuts launch and select a runner in the current workspace", async (t) => {
  const workspace = { ...userWorkspace, project: { ...userWorkspace.project, tools: ["Cargo"] } };
  const { page, calls } = await start(t, workspace, (_, state) => {
    state.settings.document.widgets = [{
      id: "worktree", name: "Check worktree", pinned: true,
      definition: {
        sources: [], rules: [], actions: [{ id: "run", label: "Check worktree", kind: "diff" }],
        display: { style: "button", primary_action: "run" },
      },
    }];
  });
  const footer = page.locator("#workbench-footer");
  const cargo = footer.getByRole("group", { name: "Cargo shortcuts" });
  const test = cargo.getByRole("button", { name: "Cargo Test", exact: true });
  await test.waitFor();
  assert((await test.boundingBox()).height >= 44);
  await page.setViewportSize({ width: 1440, height: 900 });
  const pinned = footer.getByRole("region", { name: "Pinned widgets" });
  const widget = pinned.getByRole("button", { name: "Check worktree" });
  await widget.waitFor();
  const footerBounds = await footer.boundingBox();
  assert.deepEqual([footerBounds.x, footerBounds.width, footerBounds.height], [0, 1440, 34]);
  const cargoBounds = await cargo.boundingBox();
  assert((await pinned.boundingBox()).x >= cargoBounds.x + cargoBounds.width);
  await cargo.getByRole("button", { name: "Cargo Check", exact: true }).press("Enter");
  await page.getByTestId("terminal-output").getByText("Started runner output", { exact: false }).waitFor();
  const { cols, rows, ...spawn } = calls.find(({ request }) => request.action === "terminal.spawn").request;
  assert.deepEqual(spawn, {
    action: "terminal.spawn", workspace_id: workspace.id, role: "runner", command: ["cargo", "check"], shell: null, env: {},
  });
  assert(Number.isInteger(cols) && Number.isInteger(rows));
});

test("a delayed Cargo failure cannot replace the feedback for a newer shortcut", async (t) => {
  const workspace = { ...userWorkspace, project: { ...userWorkspace.project, tools: ["Cargo"] } };
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let waiting = false;
  const { page } = await start(t, workspace, async (page) => {
    await page.route("**/api/v2/actions/terminal.spawn", async (route) => {
      if (route.request().postDataJSON().request.command[1] !== "test") {
        await route.continue();
        return;
      }
      waiting = true;
      await held;
      await route.fulfill({
        status: 500, headers: { "x-fixture-held": "cargo" },
        json: { error: { code: "io_error", message: "Earlier Cargo Test failed." } },
      });
    });
  });
  const test = page.getByRole("button", { name: "Cargo Test", exact: true });
  await test.press("Enter");
  await poll(() => waiting);
  assert.equal(await test.getAttribute("aria-disabled"), "true");
  assert(await test.evaluate((node) => node === document.activeElement));
  await page.getByRole("button", { name: "Cargo Check", exact: true }).press("Enter");
  const notice = page.getByTestId("workbench-status");
  await notice.getByText("Cargo Check started.", { exact: true }).waitFor();
  const late = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "cargo");
  release();
  await afterBrowserReply(page, await late);
  assert.equal(await notice.textContent(), "Cargo Check started.");
  assert.equal(await test.getAttribute("aria-disabled"), null);
});

for (const kind of ["Cargo", "saved"]) {
  test(`a delayed ${kind} runner launch preserves newer browser navigation and Find`, async (t) => {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    const keep = kind === "Cargo" ? secondPane : fixture.pane;
    const launched = kind === "Cargo" ? spawnedPane : secondPane;
    const action = kind === "Cargo" ? "terminal.spawn" : "setup.launch_runner";
    const workspace = {
      ...userWorkspace, project: { ...userWorkspace.project, tools: ["Cargo"] },
      panes: kind === "Cargo" ? userWorkspace.panes : userWorkspace.panes.slice(0, 1),
      setup: [{ id: "tests", name: "Unit tests", role: "runner", argv: ["test", "--unit"] }],
    };
    const { page, calls } = await start(t, workspace, async (page) => {
      await page.route("**/api/v2/actions/" + action, async (route) => {
        const response = await route.fetch();
        await held;
        await route.fulfill({ response });
      });
    });
    await page.setViewportSize({ width: 1440, height: 900 });
    if (kind === "Cargo") {
      await page.getByRole("button", { name: "Cargo Check", exact: true }).click();
    } else {
      await page.getByRole("button", { name: "Workspace actions" }).click();
      await page.getByRole("button", { name: "Run saved tests", exact: true }).click();
    }
    await poll(() => calls.some(({ request }) => request.action === action));
    if (kind === "Cargo") await page.getByTestId("terminal-" + keep).click();
    await page.getByRole("button", { name: "Find", exact: true }).click();
    const find = page.getByLabel("Find terminal text");
    await find.fill("Preserve my query");
    const refreshed = page.waitForResponse((response) => response.url().endsWith("/workspace.state"));
    release();
    await afterBrowserReply(page, await refreshed);
    await page.getByTestId("terminal-" + launched).waitFor();
    assert.equal(await find.inputValue(), "Preserve my query");
    assert.equal(await page.getByTestId("terminal-" + keep).getAttribute("aria-current"), "true");
    assert(await find.evaluate((input) => document.activeElement === input));
  });
}

test("saved runner launch requires a fresh selection after the command changes", async (t) => {
  const runner = { id: "tests", name: "Unit tests", role: "runner", argv: ["test", "--unit"] };
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.slice(0, 1), setup: [runner] };
  const { page, calls, state } = await start(t, workspace);
  const actions = page.getByRole("button", { name: "Workspace actions" });
  const launch = page.getByRole("button", { name: "Run saved tests", exact: true });
  await actions.press("Enter");
  await launch.waitFor();
  const edited = { ...runner, argv: ["test", "--all"] };
  state.workspace = { ...state.workspace, setup: [edited] };
  await page.evaluate(() => refreshWorkspace(true));
  await launch.press("Enter");
  await page.getByText("This saved runner changed. Open Launch again.", { exact: true }).waitFor();
  assert(!calls.some(({ request }) => ["setup.launch_runner", "terminal.spawn"].includes(request.action)));
  await actions.press("Enter");
  await launch.press("Enter");
  await page.getByText("Saved tests started.", { exact: true }).waitFor();
  const requests = calls.filter(({ request }) => request.action === "setup.launch_runner");
  assert.deepEqual(requests.map(({ request }) => request.expected), [edited]);
});

test("saved runner launch requires a fresh selection after returning to a workspace", async (t) => {
  const runner = { id: "tests", name: "Unit tests", role: "runner", argv: ["test", "--unit"] };
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.slice(0, 1), setup: [runner] };
  const other = { ...userWorkspace, id: "11111111-2222-4333-8444-555555555555", name: "Other project", panes: [] };
  const { page, calls } = await start(t, workspace, (_, state) => {
    state.workspaces = [workspace, other];
  });
  const launch = page.getByRole("button", { name: "Run saved tests", exact: true });
  await page.getByRole("button", { name: "Workspace actions" }).press("Enter");
  await launch.waitFor();
  await page.evaluate(async ({ first, second }) => {
    await chooseWorkspace(second);
    await chooseWorkspace(first);
  }, { first: workspace.id, second: other.id });
  await launch.press("Enter");
  await page.getByText("The workspace changed. Open Launch again.", { exact: true }).waitFor();
  assert(!calls.some(({ request }) => ["setup.launch_runner", "terminal.spawn"].includes(request.action)));
});

test("Agent Board lists participants and removes them after rejection or cancellation", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, calls, state } = await start(t, workspace);
  setupAttentionFixture(state);
  const rejected = "88888888-8888-4888-8888-888888888888";
  const canceled = "99999999-9999-4999-8999-999999999999";
  const task = { from: "lead", to: "worker", done_when: "", artifacts: [], claimed: false };
  state.board.orchestrator = "lead";
  state.board.participants = [{ name: "lead", pane: fixture.pane, online: true }];
  state.agentList = [...state.board.participants, { name: "worker", pane: secondPane, online: true }];
  state.board.proposals = [{ ...task, id: rejected, goal: "Review notes" }];
  state.board.tasks = [
    { ...task, id: canceled, goal: "Collect notes" },
    { ...task, id: "aaaa8888-8888-4888-8888-888888888888", to: "lead", goal: "Lead review" },
  ];

  await page.setViewportSize({ width: 375, height: 800 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const goalPlan = board.getByRole("region", { name: "Goal plan", exact: true });
  await board.getByRole("button", { name: "Review revision", exact: true }).click();
  await goalPlan.getByRole("button", { name: "Hide plan details", exact: true }).waitFor();
  await board.getByRole("button", { name: "Participants", exact: true }).click();
  const remove = board.getByRole("button", { name: "Remove participant worker" });
  await remove.waitFor();
  assert(await remove.isDisabled());
  const workerActions = board.locator('[data-focus-group="worker"] .controls button');
  for (const [width, columns] of [[320, 2], [1440, 5]]) {
    await page.setViewportSize({ width, height: 900 });
    for (const policy of await board.locator(".board-policy-choices button").all()) {
      const { width: policyWidth, height } = await policy.boundingBox();
      assert.equal(policyWidth, 136);
      assert.equal(height, 29);
    }
    const buttons = await workerActions.evaluateAll((nodes) => nodes.map((node) => {
      const { x, y, width, height } = node.getBoundingClientRect();
      return { x, y, width, height, icon: node.dataset.icon };
    }));
    assert.equal(buttons.length, 5);
    assert.deepEqual(buttons.map(({ icon }) => icon), ["chevron-right", "tasks", "check", "launch", "close"]);
    for (const [index, button] of buttons.entries()) {
      assert(button.width >= (width === 320 ? 132 : 140) && button.width <= 152, `action width at ${width}: ${button.width}`);
      assert.equal(button.x, buttons[index % columns].x);
      assert.equal(button.y, buttons[index - index % columns].y);
      if (index >= columns) assert(button.y > buttons[index - columns].y);
      assert.equal(button.height, 29);
    }
    const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
    if (capture && width === 320) await board.screenshot({ path: join(capture, "browser-agent-participant-actions-phone.png") });
  }
  await page.setViewportSize({ width: 375, height: 800 });
  const workerTasks = board.getByRole("button", { name: "Tasks · 1 for worker" });
  assert.equal(await workerTasks.textContent(), "Tasks · 1");
  await workerTasks.press("Enter");
  const filter = board.getByLabel("Standalone tasks for");
  assert(await filter.isVisible());
  const [filterRect, captionRect] = await Promise.all([
    filter.boundingBox(), board.locator(".board-task-filter label").boundingBox(),
  ]);
  assert(filterRect.width <= 316 && filterRect.width >= 250);
  assert.equal(filterRect.height, 34);
  assert(captionRect.x > filterRect.x && captionRect.x + captionRect.width < filterRect.x + filterRect.width / 2);
  const indicator = () => filter.evaluate((node) => {
    const icon = getComputedStyle(node.parentElement, "::after");
    return [icon.height, icon.maskImage.includes("/workbench-icons/chevron-down.svg"), icon.pointerEvents];
  });
  assert.deepEqual(await indicator(), ["14px", true, "none"]);
  await page.emulateMedia({ forcedColors: "active" });
  assert.equal(await filter.evaluate((node) => getComputedStyle(node).appearance), "auto");
  assert(!(await indicator())[1]);
  await page.emulateMedia({ forcedColors: "none" });
  assert.equal(await filter.inputValue(), "worker");
  assert(await filter.evaluate((node) => node === document.activeElement));
  const leadTask = board.getByRole("button", { name: "Lead review", exact: true });
  assert.equal(await leadTask.count(), 0);
  await filter.selectOption("");
  await leadTask.waitFor();
  await page.setViewportSize({ width: 1440, height: 900 });
  await leadTask.click();
  const details = board.getByRole("region", { name: "Task details", exact: true });
  await details.getByRole("heading", { name: "Lead review", exact: true }).waitFor();
  await filter.focus();
  await filter.selectOption("worker");
  await details.waitFor({ state: "hidden" });
  assert(await filter.evaluate((node) => node === document.activeElement));
  assert.equal(await leadTask.count(), 0);
  const screenshot = screenshotPath("browser-agent-board-task-filter.png");
  if (screenshot) {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.screenshot({ path: screenshot });
    await page.emulateMedia({ colorScheme: null });
  }
  await page.setViewportSize({ width: 320, height: 800 });
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  assert.equal((await filter.boundingBox()).height, 44);
  assert.deepEqual(await indicator(), ["14px", true, "none"]);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: false });
  await cdp.detach();
  await page.setViewportSize({ width: 375, height: 800 });
  await filter.selectOption("worker");
  await reviewTask(page, board, "Review notes").click();
  await board.getByRole("button", { name: "Reject task", exact: true }).click();
  await board.getByText("Task rejected.").waitFor();
  await board.getByRole("heading", { name: "Review notes" }).waitFor({ state: "hidden" });
  await board.getByRole("button", { name: "Collect notes", exact: true }).click();
  await page.setViewportSize({ width: 1440, height: 900 });
  await board.getByRole("button", { name: "Cancel task", exact: true }).click();
  const cancel = board.getByRole("region", { name: "Cancel task", exact: true });
  await cancel.getByText(/terminal process can continue/i).waitFor();
  assert(await board.locator("#board-task-list").isVisible());
  await cancel.getByRole("button", { name: "Confirm cancellation", exact: true }).click();
  await board.getByText("Task canceled.").waitFor();
  await board.getByRole("button", { name: "Collect notes", exact: true }).waitFor({ state: "hidden" });
  await board.getByRole("button", { name: "Participants", exact: true }).click();
  const reason = "Close the active goal before removing this participant.";
  await remove.waitFor();
  assert(await remove.isDisabled());
  assert.equal(await remove.evaluate((node) =>
    document.getElementById(node.getAttribute("aria-describedby"))?.textContent), reason);
  assert(!calls.some(({ request }) => request.action === "agent.leave"));
  const blockerScreenshot = screenshotPath("browser-agent-participant-blocker.png");
  if (blockerScreenshot) await board.screenshot({ path: blockerScreenshot });
  const activeGoal = state.plans.active;
  state.plans.active = null;
  await board.getByRole("button", { name: "Refresh board", exact: true }).click();
  await board.getByText(reason, { exact: true }).first().waitFor({ state: "hidden" });
  await page.setViewportSize({ width: 320, height: 900 });
  await remove.focus();
  assert(await remove.evaluate((node) => node === document.activeElement));
  const refreshFromEvents = () => page.evaluate(() => document.dispatchEvent(
    new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
  state.plans.active = activeGoal;
  await refreshFromEvents();
  await board.getByText(reason, { exact: true }).first().waitFor();
  const participantsTab = board.getByRole("button", { name: "Participants", exact: true });
  assert(await participantsTab.evaluate((node) => node === document.activeElement));
  const removalScreenshot = screenshotPath("browser-agent-participant-removal-focus.png");
  if (removalScreenshot) await board.screenshot({ path: removalScreenshot });
  state.plans.active = null;
  await refreshFromEvents();
  await board.getByText(reason, { exact: true }).first().waitFor({ state: "hidden" });
  await remove.click();
  await board.getByText("Participant removed.").waitFor();
  await board.getByRole("heading", { name: "worker" }).waitFor({ state: "hidden" });

  const refresh = board.getByRole("button", { name: "Refresh participants", exact: true });
  await refresh.press("Enter");
  await board.getByText("Participants refreshed.", { exact: true }).waitFor();
  const lists = calls.filter(({ request }) => request.action === "agent.list");
  assert(lists.length >= 2);
  const rosterRequest = { action: "agent.list", workspace_id: fixture.workspace };
  assert.deepEqual(lists[0].request, rosterRequest);
  assert.deepEqual(lists.at(-1).request, rosterRequest);
  assert.deepEqual(calls.filter(({ request }) => ["agent.reject", "agent.cancel", "agent.leave"].includes(request.action)).map(({ request }) => request), [
    { action: "agent.reject", workspace_id: fixture.workspace, task: rejected },
    { action: "agent.cancel", workspace_id: fixture.workspace, from: "lead", task: canceled },
    { action: "agent.leave", workspace_id: fixture.workspace, name: "worker" },
  ]);
});

test("Agent Board reconnects a claimed assignment and confirms cancellation before drafting a replacement", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, calls, state } = await start(t, workspace);
  const longReference = "report," + "field".repeat(45) + ".log";
  const task = {
    id: "88888888-8888-4888-8888-888888888888", from: "lead", to: "worker",
    goal: "Recover the old assignment", done_when: "Save the log",
    artifacts: [" report.log ", "reports/line\r\nnotes.log", longReference], claimed: true,
  };
  state.board.orchestrator = "lead";
  state.board.participants = [
    { name: "lead", pane: fixture.pane, online: true },
    { name: "worker", pane: replacementPane, online: false },
  ];
  state.board.tasks = [task];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Participants", exact: true }).click();
  await board.getByRole("button", { name: "Reconnect participant · worker", exact: true }).click();
  const reconnect = board.getByRole("region", { name: "Reconnect participant", exact: true });
  await assertResponsiveBoardFields(page, reconnect, ["Replacement Agent terminal"]);
  await reconnect.getByLabel("Replacement Agent terminal").selectOption(secondPane);
  await reconnect.getByRole("button", { name: "Reconnect participant", exact: true }).click();
  await board.getByText("Participant reconnected.", { exact: true }).waitFor();
  await board.getByRole("button", { name: "Tasks", exact: true }).click();
  await board.getByRole("button", { name: task.goal, exact: true }).click();
  await board.getByRole("button", { name: "Report result", exact: true }).click();
  const report = board.getByRole("region", { name: "Report result", exact: true });
  await report.getByRole("radio", { name: "Blocked", exact: true }).check();
  await report.getByLabel("Result").fill("Needs maintainer input");
  await report.getByRole("button", { name: "Save task outcome" }).click();
  await board.getByText("Task finished.", { exact: true }).waitFor();
  assert(calls.some(({ request }) => request.action === "agent.finish" && request.task === task.id && request.outcome === "blocked"));

  state.workspace = { ...workspace, panes: workspace.panes.filter(({ id }) => id !== secondPane) };
  state.board.tasks = [{ ...task, id: "99999999-9999-4999-8999-999999999999", goal: "Redispatch offline" }];
  await board.getByRole("button", { name: "Refresh board", exact: true }).click();
  await board.getByRole("button", { name: "Redispatch offline", exact: true }).click();
  await board.getByRole("button", { name: "Cancel task", exact: true }).waitFor();
  await board.getByRole("button", { name: "Cancel and redispatch", exact: true }).click();
  const cancel = board.getByRole("region", { name: "Cancel and redispatch", exact: true });
  await cancel.getByText(/terminal process can continue/i).waitFor();
  const cancelBrief = cancel.locator(".board-brief");
  assert.deepEqual(await cancelBrief.getByRole("listitem").allTextContents(), task.artifacts);
  assert(await cancelBrief.evaluate((node) => node.scrollWidth <= node.clientWidth));
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  assert(!calls.some(({ request }) => request.action === "agent.cancel"));
  let failNextBoard = false;
  state.agentBeforeRequest = (request) => {
    if (failNextBoard && request.action === "agent.board") {
      failNextBoard = false;
      return "Fixture refresh failure";
    }
  };
  state.agentAfterRequest = (request) => {
    if (request.action === "agent.cancel") failNextBoard = true;
  };
  await cancel.getByRole("button", { name: "Confirm cancellation", exact: true }).click();
  await board.getByText(/Task canceled. The board could not refresh/).waitFor();
  assert.equal(state.board.tasks.length, 0);
  const draft = board.getByRole("region", { name: "Propose task", exact: true });
  assert.equal(await draft.getByLabel("Goal").inputValue(), "Redispatch offline");
  assert.equal(await draft.getByLabel("Done when").inputValue(), task.done_when);
  assert.equal(await draft.getByLabel(/Artifact references/).inputValue(), ` report.log \nreports/line\nnotes.log\n${longReference}`);
  assert.equal(await draft.getByLabel("Recipient").inputValue(), "");
  await draft.getByLabel("Recipient").selectOption("lead");
  await draft.getByRole("button", { name: "Propose task", exact: true }).click();
  await draft.getByText(/Refresh board and check the latest state/).waitFor();
  assert(!calls.some(({ request }) => request.action === "agent.dispatch"));

  state.board.mode = "auto_start";
  await board.getByRole("button", { name: "Refresh board", exact: true }).click();
  const direct = board.getByRole("region", { name: "Dispatch task", exact: true });
  await direct.getByText(/queues work for the recipient to claim/).waitFor();
  await direct.getByRole("button", { name: "Dispatch task", exact: true }).click();
  await direct.getByText(/approval policy changed/).waitFor();
  assert.equal(await direct.getByLabel("Goal").inputValue(), "Redispatch offline");
  await direct.getByRole("button", { name: "Dispatch task", exact: true }).click();
  await board.getByText(/Task dispatched. The recipient can now claim it/).waitFor();
  assert.equal(calls.filter(({ request }) => request.action === "agent.cancel").length, 1);
  assert.equal(state.board.tasks[0].claimed, false);
  assert.deepEqual(state.board.tasks[0].artifacts, task.artifacts);
});

for (const [prior, current, priorLabel, currentLabel] of [
  ["require_approval", "auto_start", "Propose task", "Dispatch task"],
  ["auto_start", "require_approval", "Dispatch task", "Propose task"],
]) {
  test(`Agent Board checked dispatch preserves the draft when policy changes from ${prior}`, async (t) => {
    const { page, state, calls } = await start(t);
    state.checkedDispatch = true;
    state.board.mode = prior;
    state.board.orchestrator = "lead";
    state.board.participants = [{ name: "lead", pane: fixture.pane, online: true }];
    let changeMode = true;
    state.agentBeforeRequest = ({ action }) => {
      if (changeMode && (action === "agent.dispatch" || action === "agent.dispatch_checked")) {
        state.board.mode = current;
        changeMode = false;
      }
    };

    await page.getByRole("button", { name: "Agent Board", exact: true }).click();
    const board = page.getByRole("region", { name: "Agent Board", exact: true });
    await board.getByRole("button", { name: priorLabel, exact: true }).click();
    const draft = board.locator("#board-operation");
    await draft.getByLabel("Recipient").selectOption("lead");
    await draft.getByLabel("Goal", { exact: true }).fill("Inspect the reviewed change");
    await draft.getByLabel("Done when").fill("Record the result");
    await draft.getByRole("button", { name: priorLabel, exact: true }).click();
    await draft.getByText("The approval policy changed. Review the draft and submit again.", { exact: true }).waitFor({ timeout: 3000 });
    const retry = draft.getByRole("button", { name: currentLabel, exact: true });
    await retry.waitFor();
    assert.equal(await draft.getByLabel("Goal", { exact: true }).inputValue(), "Inspect the reviewed change");
    assert.equal(await draft.getByLabel("Done when").inputValue(), "Record the result");
    assert.equal(await draft.getByLabel("Recipient").inputValue(), "lead");
    assert.equal(state.board.tasks.length + state.board.proposals.length, 0);

    await retry.click();
    await draft.waitFor({ state: "hidden", timeout: 3000 });
    assert.equal(state.board[current === "auto_start" ? "tasks" : "proposals"].length, 1);
    const dispatches = calls.map(({ request }) => request).filter(({ action }) => action.startsWith("agent.dispatch"));
    assert.deepEqual(dispatches.map(({ action, expected_mode }) => [action, expected_mode]), [
      ["agent.dispatch_checked", prior], ["agent.dispatch_checked", current],
    ]);
  });
}

test("Agent Board uses the shared workspace and fills its task area", async (t) => {
  const { page, state } = await start(t, userWorkspace);
  state.board.tasks = [{
    id: "88888888-8888-4888-8888-888888888888", from: "lead", to: "reviewer",
    goal: "Queue an assignment", done_when: "Check the output", artifacts: [], claimed: false,
  }];
  await page.setViewportSize({ width: 1680, height: 900 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  assert(await page.locator(".topbar").isVisible());
  assert(await page.getByRole("navigation", { name: "Workspaces", exact: true }).isVisible());
  const views = page.getByRole("navigation", { name: "Workspace views" });
  assert.equal(await views.getByRole("button", { name: "Agent Board", exact: true }).getAttribute("aria-current"), "page");
  const [workbench, surface] = await Promise.all([page.locator("#workbench").boundingBox(), board.boundingBox()]);
  assert(surface.width > workbench.width - 32);
  assert(surface.y + surface.height >= workbench.y + workbench.height - 16);
  const lanes = board.locator(".board-task-group");
  await lanes.last().waitFor();
  const bounds = await lanes.evaluateAll((nodes) => nodes.map((node) => node.getBoundingClientRect().toJSON()));
  assert(bounds.every(({ height, y }) => height >= 120 && y === bounds[0].y));
  assert.equal(bounds.length, 2);
  assert((await lanes.first().textContent()).includes("Queue an assignment"));
  await page.setViewportSize({ width: 375, height: 640 });
  const rail = page.getByRole("button", { name: "Workspaces", exact: true });
  await page.waitForFunction(() => document.getElementById("toggle-workspaces").getAttribute("aria-expanded") === "false");
  await rail.click();
  await rail.press("Escape");
  assert(await board.isVisible());
  assert(await page.getByRole("navigation", { name: "Workspaces", exact: true }).isVisible());
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await views.getByRole("button", { name: "Terminals", exact: true }).click();
  assert(await board.isHidden());
  assert.equal(await views.getByRole("button", { name: "Terminals", exact: true }).getAttribute("aria-current"), "page");
});

test("Agent Board sizes its inspector within the shared workspace", async (t) => {
  const { page, state, errors } = await start(t, userWorkspace, (_, state) => {
    state.settings.document.widgets = [{
      id: "board-health", name: "Board health", pinned: true,
      definition: { sources: [], display: { style: "badge" }, rules: [], actions: [] },
    }];
  });
  const proposal = {
    id: "88888888-8888-4888-8888-888888888888", from: "lead", to: "lead",
    goal: "Review the readiness probe", done_when: "Confirm the outcome", artifacts: [], claimed: false,
  };
  state.board.orchestrator = "lead";
  state.board.participants = [{ name: "lead", pane: fixture.pane, online: true }];
  state.board.proposals = [proposal];
  await page.setViewportSize({ width: 1440, height: 900 });
  const terminal = page.getByRole("textbox", { name: "Interactive terminal" });
  const widgets = page.locator("#pinned-widgets");
  await widgets.waitFor();
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const heading = board.getByRole("heading", { name: "Agent Board", exact: true });
  await heading.waitFor();
  assert(await heading.evaluate((node) => node === document.activeElement));
  const stylesheets = await page.evaluate(() => Array.from(document.styleSheets)
    .filter((sheet) => sheet.href).map((sheet) => new URL(sheet.href).pathname));
  assert(stylesheets.includes("/workbench.css"));
  assert(stylesheets.indexOf("/workbench-agent-board.css") > stylesheets.indexOf("/workbench.css"));
  // The workspace rail and header remain visible while terminal-specific surfaces are hidden.
  for (const selector of [".topbar", ".rail"]) assert(await page.locator(selector).isVisible());
  for (const selector of ["#pinned-widgets", "#terminals-view"]) assert(await page.locator(selector).isHidden());
  const viewTabs = page.getByRole("navigation", { name: "Workspace views" });
  const terminals = viewTabs.getByRole("button", { name: "Terminals", exact: true });
  assert((await terminals.boundingBox()).y < (await heading.boundingBox()).y);
  assert.equal(await viewTabs.getByRole("button", { name: "Agent Board", exact: true }).getAttribute("aria-current"), "page");
  for (const name of ["Propose task", "New goal"]) {
    const action = board.getByRole("button", { name, exact: true });
    await action.waitFor();
    const { width, height } = await action.boundingBox();
    assert.deepEqual([width, height], [130, 29]);
  }
  const inspect = reviewTask(page, board, proposal.goal);
  await inspect.click();
  const details = board.getByRole("region", { name: "Task details", exact: true });
  const split = async () => {
    const [list, panel] = await Promise.all([page.locator("#board-destinations").boundingBox(), details.boundingBox()]);
    assert(list);
    assert(Math.abs(panel.x - list.x - list.width - 24) < 1);
    assert(Math.abs(list.width / (list.width + panel.width) - .53) < .005);
  };
  await split();
  assert.equal(await inspect.getAttribute("aria-current"), "true");
  await page.setViewportSize({ width: 1060, height: 720 });
  assert(await inspect.isHidden());
  await page.getByRole("button", { name: "Workspaces", exact: true }).click();
  await split();
  await page.getByRole("button", { name: "Workspaces", exact: true }).click();
  assert(await inspect.isHidden());
  await details.getByRole("button", { name: "Back to Tasks", exact: true }).focus();
  await page.keyboard.press("Escape");
  assert(await inspect.evaluate((node) => node === document.activeElement));
  const tabs = board.locator("#board-sections button");
  for (const width of [320, 375, 420]) {
    await page.setViewportSize({ width, height: 720 });
    const buttons = await tabs.evaluateAll((nodes) => nodes.map((node) => {
      const text = document.createRange();
      text.selectNodeContents(node);
      return { bounds: node.getBoundingClientRect().toJSON(), text: text.getClientRects().length };
    }));
    assert.equal(buttons.length, 4);
    for (const { bounds, text } of buttons) {
      assert.equal(bounds.y, buttons[0].bounds.y);
      assert.equal(text, 1);
    }
    if (width <= 400) assert(buttons[1].bounds.width > buttons[0].bounds.width);
  }
  await page.keyboard.press("Escape");
  assert(await terminal.evaluate((node) => node === document.activeElement));
  assert(await page.locator(".topbar").isVisible());
  await widgets.waitFor();
  assert.deepEqual(errors, []);
});

test("Agent Board opens Goals and returns to the task list", async (t) => {
  const { page, state, calls } = await start(t, userWorkspace, undefined, { deviceScaleFactor: 1.5 });
  state.board.orchestrator = "lead";
  state.board.participants = [{ name: "lead", pane: fixture.pane, online: true }];
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 320, height: 780 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const plans = board.getByRole("button", { name: "Goals", exact: true });
  const filter = board.getByLabel("Standalone tasks for");
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  const goal = board.getByRole("button", { name: "New goal", exact: true });
  await goal.waitFor();
  const assertPlanGap = async () => {
    const [plansBox, sectionBox] = await Promise.all([plans.boundingBox(), board.locator("#board-standalone-heading").boundingBox()]);
    assert.equal(sectionBox.y - plansBox.y - plansBox.height, 8);
  };
  await assertPlanGap();
  await page.setViewportSize({ width: 940, height: 780 });
  await page.waitForFunction(() =>
    document.getElementById("reload-board").previousElementSibling?.id === "board-heading");
  await assertPlanGap();
  await page.setViewportSize({ width: 320, height: 780 });
  // Refresh moves between the heading and toolbar in the media-query change handler.
  await page.waitForFunction(() =>
    document.getElementById("reload-board").parentElement?.id === "board-header-actions");
  const actions = board.locator("#board-header-actions button:visible");
  const assertHeaderActions = async (targetHeight) => {
    const geometry = await actions.evaluateAll((buttons) => buttons.map((button) => {
      const rect = button.getBoundingClientRect();
      const range = document.createRange();
      range.selectNodeContents(button);
      const face = getComputedStyle(button, "::after");
      const faceHeight = face.content === "none" ? rect.height :
        parseFloat(face.height) + parseFloat(face.borderTopWidth) + parseFloat(face.borderBottomWidth);
      return { top: rect.top, right: rect.right, width: rect.width, height: rect.height, faceHeight,
        text: range.getClientRects().length };
    }));
    assert.equal(geometry.length, 3);
    assert(geometry.every(({ top, right, height, faceHeight }) => top === geometry[0].top &&
      right <= 312 && height === targetHeight && faceHeight === 29), JSON.stringify(geometry));
    assert(geometry.slice(1).every(({ text, width }) =>
      text === 1 && width >= 110 && Math.abs(width - geometry[1].width) < 1));
  };
  await assertHeaderActions(29);
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  await assertHeaderActions(44);
  if (capture) {
    await page.mouse.move(0, 0);
    await page.screenshot({ path: join(capture, "browser-agent-board-header-phone.png") });
  }
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: false });
  await cdp.detach();
  await plans.focus();
  await page.keyboard.press("Enter");
  await board.getByText("No goals yet.", { exact: true }).waitFor();
  await board.getByRole("heading", { name: "Goals", exact: true }).waitFor();
  const back = board.getByRole("button", { name: "Back to tasks", exact: true });
  assert.equal(await back.evaluate((node) => node === document.activeElement), true);
  assert.equal(await filter.isVisible(), false);
  assert(await board.getByRole("button", { name: "Participants", exact: true }).isVisible());
  const planRefresh = board.getByRole("button", { name: "Refresh board", exact: true });
  await planRefresh.press("Tab");
  await page.keyboard.press("Shift+Tab");
  const tooltip = planRefresh.locator(".board-refresh-tooltip");
  await tooltip.waitFor();
  assert(await tooltip.evaluate((node) => {
    const text = document.createRange();
    text.selectNodeContents(node);
    const bounds = node.getBoundingClientRect();
    const workbench = node.closest("main").getBoundingClientRect();
    return bounds.left >= workbench.left && bounds.right <= workbench.right &&
      text.getBoundingClientRect().right <= bounds.right;
  }));
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  if (capture) {
    await page.setViewportSize({ width: 960, height: 600 });
    await page.screenshot({ path: join(capture, "browser-agent-board-plans-empty.png") });
    let releasePlanRead;
    const planRead = new Promise((resolve) => { releasePlanRead = resolve; });
    t.after(releasePlanRead);
    state.afterPlanRead = () => planRead;
    await board.getByRole("button", { name: "Refresh board", exact: true })
      .evaluate((button) => button.click());
    await board.getByText("Refreshing board…", { exact: true }).waitFor();
    assert.equal(await board.getByText("Board refreshed.", { exact: true }).count(), 0);
    releasePlanRead();
    state.afterPlanRead = null;
    await board.getByText("Board refreshed.", { exact: true }).waitFor();
    await page.screenshot({ path: join(capture, "browser-agent-board-plans-feedback.png") });
    await page.setViewportSize({ width: 320, height: 780 });
  }

  state.plans.history = Array.from({ length: 16 }, (_, index) => ({
    id: "88888888-8888-4888-8888-" + String(index).padStart(12, "0"), lead: "lead", team: [],
    goal: "Verify rollout " + (index + 1), status: "completed", revision: 1, tasks: [],
  }));
  const refresh = board.getByRole("button", { name: "Refresh board", exact: true });
  await refresh.click();
  const last = board.getByRole("heading", { name: "Verify rollout 16", exact: true });
  await last.scrollIntoViewIfNeeded();
  const viewport = board.locator("#board-destinations");
  assert(await viewport.evaluate((node) => node.scrollTop > 0));
  const frame = await viewport.boundingBox();
  const backBounds = await back.boundingBox();
  assert(backBounds.y >= frame.y && backBounds.y + backBounds.height <= frame.y + frame.height);
  await page.keyboard.press("Escape");
  assert.equal(await back.count(), 0);
  assert.equal(await plans.evaluate((node) => node === document.activeElement), true);
  assert(await filter.isVisible());
  assert(await board.getByRole("button", { name: "Plan history", exact: true }).isVisible());

  state.board.tasks = [{
    id: "99999999-9999-4999-8999-999999999999", from: "lead", to: "lead",
    goal: "Review evidence", done_when: "Rollout is verified", artifacts: [], claimed: false,
  }];
  let releaseClaim;
  const claimPending = new Promise((resolve) => { releaseClaim = resolve; });
  t.after(() => releaseClaim());
  state.agentAfterRequest = ({ action }) => action === "agent.claim" ? claimPending : undefined;
  await refresh.click();
  await board.getByRole("button", { name: "Claim next · lead", exact: true }).click();
  await poll(() => calls.some(({ request }) => request.action === "agent.claim"));
  await plans.click();
  releaseClaim();
  await board.getByText("Claimed Review evidence.", { exact: true }).waitFor();
  await page.waitForFunction(() => !document.getElementById("board-operation-submit").hasAttribute("aria-disabled"));
  assert.equal(await back.evaluate((node) => node === document.activeElement), true);
  assert.equal(await board.getByRole("region", { name: "Task details", exact: true }).isVisible(), false);
});

test("New goal scrolls its long fields from the fixed Back action", async (t) => {
  const { page } = await start(t, userWorkspace, (_, state) => {
    state.board.orchestrator = "lead";
    state.board.participants = [
      { name: "lead", pane: fixture.pane, online: true },
      ...Array.from({ length: 28 }, (_, index) => ({
        name: `Teammate ${index + 1}`,
        pane: "44444444-4444-4444-8444-" + String(index + 1).padStart(12, "0"),
        online: true,
      })),
    ];
  });
  await page.setViewportSize({ width: 960, height: 480 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "New goal", exact: true }).click();
  const draft = board.getByRole("region", { name: "New goal", exact: true });
  const fields = draft.locator("#board-operation-fields");
  const back = draft.locator("#board-operation-back");
  const offset = () => fields.evaluate((node) => node.scrollTop);
  assert(await fields.evaluate((node) => node.scrollHeight > 2 * node.clientHeight));
  await back.press("PageDown");
  assert(await offset() > 0);
  await back.press("End");
  assert(await fields.evaluate((node) => node.scrollTop + node.clientHeight >= node.scrollHeight - 1));
  await back.press("Home");
  assert.equal(await offset(), 0);
  assert(await back.evaluate((node) => node === document.activeElement));
  const goal = draft.locator("#plan-goal");
  await goal.fill("Review the release");
  await goal.press("Home");
  assert.equal(await goal.evaluate((node) => node.selectionStart), 0);
  await goal.press("End");
  assert.equal(await goal.evaluate((node) => node.selectionStart), "Review the release".length);
  assert.equal(await offset(), 0);
});

test("Agent Board goal drafts show the selection while editing in place", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page } = await start(t, workspace, (_, state) => {
    state.board.orchestrator = "lead";
    state.board.participants = [
      { name: "lead", pane: fixture.pane, online: true },
      { name: "reviewer", pane: secondPane, online: true },
    ];
    const task = (index, goal, to, claimed = false) => ({
      id: "88888888-8888-4888-8888-" + String(index).padStart(12, "0"),
      from: "lead", to, goal, done_when: "Check the release.", artifacts: [], claimed,
    });
    state.board.proposals = [
      task(1, "Check the release notes", "lead"),
      task(2, "Review deployment notes", "reviewer"),
      task(3, "Review deployment notes", "lead"),
      task(4, "Review the full release log", "reviewer"),
    ];
    state.board.tasks = [
      task(5, "Check service restart handling", "reviewer"),
      task(6, "Review the readiness endpoint", "reviewer", true),
    ];
  }, { deviceScaleFactor: 1.5 });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 960, height: 600 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "New goal", exact: true }).click();
  const draft = board.getByRole("region", { name: "New goal", exact: true });
  const teammate = draft.getByRole("checkbox", { name: "reviewer", exact: true });
  assert(await teammate.isChecked());
  const indicator = () => teammate.evaluate((node) => {
    const style = getComputedStyle(node);
    const check = getComputedStyle(node, "::before");
    return {
      appearance: style.appearance, size: [node.offsetWidth, node.offsetHeight],
      outline: style.outlineStyle, check: check.maskImage.includes("/workbench-icons/check.svg"),
      border: style.borderColor, fill: style.backgroundColor,
    };
  });
  const selected = await indicator();
  assert.equal(selected.appearance, "none");
  assert.deepEqual(selected.size, [14, 14]);
  assert(selected.check && selected.border !== selected.fill);
  await teammate.press("Space");
  assert(!(await teammate.isChecked()));
  assert.equal((await indicator()).outline, "none");
  assert(await teammate.evaluate((node) => getComputedStyle(node.parentElement).textDecorationLine === "underline"));
  await teammate.press("Space");
  assert(await teammate.isChecked());
  await page.emulateMedia({ forcedColors: "active" });
  assert.equal((await indicator()).appearance, "auto");
  await page.emulateMedia({ forcedColors: "none" });
  const goal = draft.getByLabel("Goal", { exact: true });
  const backButton = draft.getByRole("button", { name: "Back", exact: true });
  const title = draft.getByRole("heading", { name: "New goal", exact: true });
  const createButton = draft.getByRole("button", { name: "Create goal", exact: true });
  for (const [control, icon] of [[backButton, "chevron-left"], [title, "add"], [createButton, "add"]]) {
    assert(await control.evaluate((node, id) =>
      getComputedStyle(node, "::before").maskImage.includes(`/workbench-icons/${id}.svg`), icon));
  }
  const [back, heading, create] = await Promise.all([
    backButton.boundingBox(), title.boundingBox(), createButton.boundingBox(),
  ]);
  assert(Math.abs(back.y - heading.y) < 14, "Back should stay beside the draft heading");
  const draftBox = await draft.boundingBox();
  assert(draftBox.y + draftBox.height - create.y - create.height <= 20, "Create goal should sit at the bottom of the draft");
  assert(create.y + create.height <= 600);
  const goalLabel = await draft.locator('label[for="plan-goal"]').boundingBox();
  const goalField = await goal.boundingBox();
  assert.equal(goalLabel.y, goalField.y, "Goal caption and input should share a row");
  const lead = draft.getByLabel("Lead", { exact: true });
  assert.deepEqual([goalField.height, (await lead.boundingBox()).height], [34, 34]);
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  assert.deepEqual([(await goal.boundingBox()).height, (await lead.boundingBox()).height], [44, 44]);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: false });
  await cdp.detach();
  await goal.fill("Review the platform build");
  await goal.press("Home");
  for (let i = 0; i < 6; i++) await goal.press("Shift+ArrowRight");
  assert.deepEqual(await goal.evaluate((node) => [node.selectionStart, node.selectionEnd]), [0, 6]);
  const screenshot = screenshotPath("browser-agent-board-draft-selection.png");
  if (screenshot) await draft.screenshot({ path: screenshot });
  await page.keyboard.insertText("Verify");
  assert.equal(await goal.inputValue(), "Verify the platform build");

  const notice = page.getByTestId("workbench-status");
  await notice.evaluate((node) => { node.textContent = "Workspace settings saved."; });
  const noticeBounds = await notice.boundingBox();
  assert(noticeBounds.y + noticeBounds.height <= create.y, "Notices should clear Create goal");
  await notice.evaluate((node) => { node.textContent = ""; });

  await page.setViewportSize({ width: 960, height: 220 });
  const taskList = board.locator("#board-destinations");
  const taskScroll = await taskList.evaluate((node) => node.scrollTop);
  const fields = draft.locator("#board-operation-fields");
  await draft.getByRole("checkbox", { name: "reviewer", exact: true }).scrollIntoViewIfNeeded();
  assert(await fields.evaluate((node) => node.scrollTop > 0));
  assert.equal(await taskList.evaluate((node) => node.scrollTop), taskScroll);
  const footer = await draft.getByRole("button", { name: "Create goal", exact: true }).boundingBox();
  assert(footer.y + footer.height <= 220);

  await page.setViewportSize({ width: 320, height: 240 });
  await draft.getByRole("checkbox", { name: "reviewer", exact: true }).scrollIntoViewIfNeeded();
  const mobileBack = await draft.getByRole("button", { name: "Back", exact: true }).boundingBox();
  assert(mobileBack.height === 29 && mobileBack.y >= 0 && mobileBack.y + mobileBack.height <= 240);

  await page.setViewportSize({ width: 1200, height: 600 });
  await board.getByRole("button", { name: "Goals", exact: true }).click();
  assert.equal(await goal.inputValue(), "Verify the platform build");
  const plansBack = board.getByRole("button", { name: "Back to tasks", exact: true });
  await plansBack.click();
  assert.equal(await goal.inputValue(), "Verify the platform build");
  await board.getByRole("button", { name: "Goals", exact: true }).click();
  await page.keyboard.press("Escape");
  assert.equal(await draft.isVisible(), false);
  assert.equal(await plansBack.evaluate((node) => node === document.activeElement), true);
});

test("Agent Board scrolls the task list independently of its inspector", async (t) => {
  const { page, state } = await start(t, userWorkspace, undefined, { ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.emulateMedia({ colorScheme: "dark" });
  state.board.proposals = Array.from({ length: 18 }, (_, i) => ({
    id: "88888888-8888-4888-8888-" + String(i).padStart(12, "0"), from: "lead", to: "reviewer",
    goal: "Review change " + (i + 1), done_when: "Check the release." + " Check the log.".repeat(80),
    artifacts: [], claimed: false,
  }));
  await page.setViewportSize({ width: 375, height: 480 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const list = board.locator("#board-destinations");
  const last = reviewTask(page, list, "Review change 18");
  await last.scrollIntoViewIfNeeded();
  assert(await list.evaluate((node) => node.scrollTop > 0));
  assert.equal(await list.getByRole("button", { name: /^(Previous|Next)$/ }).count(), 0);
  await page.setViewportSize({ width: 1200, height: 620 });
  await last.scrollIntoViewIfNeeded();
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-agent-board-list-scroll.png") });
  await last.click();
  const inspector = board.getByRole("region", { name: "Task details", exact: true });
  const before = await list.evaluate((node) => node.scrollTop);
  await inspector.getByRole("button", { name: "Approve task", exact: true }).scrollIntoViewIfNeeded();
  assert(await inspector.evaluate((node) => node.scrollTop > 0));
  assert.equal(await list.evaluate((node) => node.scrollTop), before);
  const inspectorOffset = await inspector.evaluate((node) => node.scrollTop);
  await board.getByRole("button", { name: "Refresh board", exact: true }).press("Home");
  assert.equal(await list.evaluate((node) => node.scrollTop), 0);
  assert.equal(await inspector.evaluate((node) => node.scrollTop), inspectorOffset);
  await inspector.getByRole("button", { name: "Back to Tasks", exact: true }).click();
  assert(await last.evaluate((node) => node === document.activeElement));
});

test("Agent Board keeps Back visible while reading a long task brief", async (t) => {
  const { page, state } = await start(t, userWorkspace, undefined,
    { deviceScaleFactor: 1.5, ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.emulateMedia({ colorScheme: "dark" });
  const task = {
    id: "88888888-8888-4888-8888-888888888888", from: "lead", to: "reviewer",
    goal: "Review the full release log", done_when: "Check each deployment note in the release log. ".repeat(35),
    artifacts: ["tests/report.txt"], claimed: false,
  };
  state.board.participants = ["lead", "reviewer"].map((name, i) => ({
    name, pane: i ? secondPane : fixture.pane, online: true,
  }));
  state.board.orchestrator = "lead";
  state.board.proposals = [task];
  await page.setViewportSize({ width: 376, height: 480 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const opener = reviewTask(page, board, task.goal);
  await opener.waitFor();
  const refresh = board.getByRole("button", { name: "Refresh board", exact: true });
  assert.equal((await refresh.innerText()).trim(), "", "compact Refresh uses the icon");
  assert.equal(await refresh.getAttribute("title"), "Refresh board");
  await refresh.press("Tab");
  await page.keyboard.press("Shift+Tab");
  assert(await refresh.evaluate((button) => button.matches(":focus-visible")));
  await refresh.locator(".board-refresh-tooltip").waitFor();
  await refresh.click();
  await board.getByText("Board refreshed.", { exact: true }).waitFor();
  await opener.click();
  const actionCenters = await board.locator("#board-header-actions button:visible").evaluateAll((buttons) =>
    buttons.map((button) => {
      const bounds = button.getBoundingClientRect();
      return bounds.y + bounds.height / 2;
    }));
  assert.equal(actionCenters.length, 3);
  assert(Math.max(...actionCenters) - Math.min(...actionCenters) < 1, "compact board actions share one line when they fit");
  const details = board.getByRole("region", { name: "Task details", exact: true });
  const criteria = details.locator("dd").filter({ hasText: "Check each deployment note" });
  const verifyBriefWrapping = async () => {
    const textEdges = await criteria.evaluate((definition) => {
      const range = document.createRange();
      range.selectNodeContents(definition);
      const fragments = [...range.getClientRects()];
      const first = fragments[0];
      // Preserved whitespace can produce several fragments on the same line.
      const second = fragments.find((fragment) => fragment.top > first.top + 1);
      return {
        label: definition.previousElementSibling.getBoundingClientRect().left,
        first: first.left,
        second: second?.left,
        visibleWidth: definition.closest("dl").clientWidth,
      };
    });
    assert(textEdges.first > textEdges.label + 30);
    assert(Math.abs(textEdges.second - textEdges.label) < 1,
      `continuation lines use the full brief width (${JSON.stringify(textEdges)})`);
    assert(textEdges.visibleWidth > 290);
  };
  await verifyBriefWrapping();
  await refresh.focus();
  await page.setViewportSize({ width: 1320, height: 680 });
  await page.waitForFunction(() => document.getElementById("reload-board").previousElementSibling?.id === "board-heading");
  assert(await refresh.evaluate((button) => button === document.activeElement));
  assert.equal((await refresh.innerText()).trim(), "");
  const titleBounds = await board.getByRole("heading", { name: "Agent Board", exact: true }).boundingBox();
  const refreshBounds = await refresh.boundingBox();
  assert.equal(refreshBounds.width, 36);
  assert(Math.abs(refreshBounds.x - titleBounds.x - titleBounds.width - 8) < 1);
  assert(Math.abs(refreshBounds.y - titleBounds.y + (refreshBounds.height - titleBounds.height) / 2) < 1);
  await verifyBriefWrapping();
  const reviewImage = screenshotPath("browser-agent-board-inspector-toolbar.png");
  if (reviewImage) await details.screenshot({ path: reviewImage });
  await page.setViewportSize({ width: 376, height: 480 });
  assert(await details.getByRole("listitem").filter({ hasText: "tests/report.txt" }).isVisible());
  const back = details.getByRole("button", { name: "Back to Tasks", exact: true });
  const approve = details.getByRole("button", { name: "Approve task", exact: true });
  const reject = details.getByRole("button", { name: "Reject task", exact: true });
  const cancel = details.getByRole("button", { name: "Cancel task", exact: true });
  const redispatch = details.getByRole("button", { name: "Cancel and redispatch", exact: true });
  const assertActionRows = async (targetHeight) => {
    const [left, right, cancelBox, redispatchBox] = await Promise.all(
      [approve, reject, cancel, redispatch].map((control) => control.boundingBox()));
    assert.equal(left.y, right.y);
    assert(left.x < right.x && right.y < cancelBox.y && cancelBox.y < redispatchBox.y);
    assert.equal(cancelBox.x, left.x);
    assert.equal(redispatchBox.x, left.x);
    assert.equal(cancelBox.width, right.x + right.width - left.x);
    assert.equal(redispatchBox.width, cancelBox.width);
    assert([left, right, cancelBox, redispatchBox].every((box) => box.height === targetHeight));
  };
  await page.setViewportSize({ width: 320, height: 480 });
  await assertActionRows(29);
  assert.equal(await redispatch.getAttribute("data-icon"), "forward");
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  await assertActionRows(44);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: false });
  await cdp.detach();
  await page.setViewportSize({ width: 376, height: 480 });
  assert((await approve.boundingBox()).y > 480);
  assert(await page.evaluate(() => {
    const pageBounds = document.scrollingElement;
    return pageBounds.scrollHeight === pageBounds.clientHeight;
  }), "the inspector should use only one scrollbar when its header fits");
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  const backTop = (await back.boundingBox()).y;
  await refresh.press("End");
  assert(await details.evaluate((node) => node.scrollHeight - node.clientHeight - node.scrollTop < 1));
  assert(await refresh.evaluate((button) => button === document.activeElement));
  assert.equal((await back.boundingBox()).y, backTop);
  await refresh.press("Home");
  assert.equal(await details.evaluate((node) => node.scrollTop), 0);
  const inlineBounds = await details.boundingBox();
  await page.mouse.move(inlineBounds.x + inlineBounds.width / 2, inlineBounds.y + 110);
  await page.mouse.wheel(0, 24);
  await page.waitForFunction(() => document.getElementById("board-detail").scrollTop > 0);
  assert.equal(await details.evaluate((node) => node.scrollTop), 24);
  assert.equal((await back.boundingBox()).y, backTop);
  if (capture) await page.screenshot({ path: join(capture, "browser-agent-board-inspector-partial.png") });
  await back.focus();
  await page.keyboard.press("End");
  assert(await details.evaluate((node) => node.scrollHeight - node.clientHeight - node.scrollTop < 1));
  assert(await back.evaluate((node) => node === document.activeElement));
  const bounds = await back.boundingBox();
  assert(bounds.y >= 0 && bounds.y + bounds.height <= 480);
  assert(await back.evaluate((node) => {
    const rect = node.getBoundingClientRect();
    return node.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
  }));
  if (capture) await page.screenshot({ path: join(capture, "browser-agent-board-inspector-back.png") });
  await back.click();
  await details.waitFor({ state: "hidden" });
  assert(await opener.evaluate((node) => node === document.activeElement));
  await opener.click();
  const navigation = board.getByRole("navigation", { name: "Agent Board destinations", exact: true });
  const participants = navigation.getByRole("button", { name: "Participants", exact: true });
  assert(await participants.isVisible());
  await participants.click();
  await details.waitFor({ state: "hidden" });
  assert.equal(await participants.getAttribute("aria-current"), "true");
  assert(await participants.evaluate((node) => node === document.activeElement));

  await navigation.getByRole("button", { name: "Tasks", exact: true }).click();
  for (const [width, height] of [[376, 194], [744, 320]]) {
    await page.setViewportSize({ width, height });
    await opener.click();
    await back.scrollIntoViewIfNeeded();
    const shortBack = await back.boundingBox();
    assert(shortBack.y >= 0 && shortBack.y + shortBack.height <= height);
    assert(await back.evaluate((node) => {
      const { x, y, width, height } = node.getBoundingClientRect();
      return node.contains(document.elementFromPoint(x + width / 2, y + height / 2));
    }), `Back remains clickable at ${width}×${height}`);
    await back.click();
    await details.waitFor({ state: "hidden" });
  }
});

test("Agent Board task rows identify recipients when goals match", async (t) => {
  const { page, state } = await start(t);
  await page.emulateMedia({ colorScheme: "dark" });
  const goal = "Review deployment notes";
  const participants = ["reviewer", "lead"];
  state.board.participants = participants.map((name, i) => ({
    name, pane: i ? secondPane : fixture.pane, online: true,
  }));
  state.board.orchestrator = "lead";
  state.board.tasks = participants.map((to, i) => ({
    id: i ? "88888888-8888-4888-8888-888888888888" : "99999999-9999-4999-8999-999999999999",
    from: "lead", to, goal, done_when: "Check " + to + " notes", artifacts: [], claimed: false,
  }));
  await page.setViewportSize({ width: 320, height: 900 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const taskList = board.locator("#board-task-list");
  const cards = taskList.locator(".board-task-card");
  await cards.last().waitFor();
  assert.equal(await cards.count(), participants.length);
  for (const [i, name] of participants.entries()) {
    const card = cards.nth(i);
    const row = card.getByRole("button", { name: goal, exact: true });
    const recipient = card.getByText("To " + name, { exact: true });
    const [bounds, title, metadata] = await Promise.all([
      row.boundingBox(), row.getByText(goal, { exact: true }).boundingBox(), recipient.boundingBox(),
    ]);
    assert(bounds && title && metadata && metadata.width > 10);
    assert(title.y + title.height < metadata.y);
    assert(metadata.x > bounds.x && metadata.x + metadata.width <= Math.min(320, bounds.x + bounds.width));
    assert(metadata.y >= bounds.y && metadata.y + metadata.height <= bounds.y + bounds.height);
    assert.equal(await row.evaluate((node) =>
      document.getElementById(node.getAttribute("aria-describedby"))?.textContent), "To " + name);
  }
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.setViewportSize({ width: 1440, height: 800 });
    await board.screenshot({ path: join(capture, "browser-agent-board-task-recipients.png") });
    await page.setViewportSize({ width: 320, height: 900 });
  }
  await cards.last().getByRole("button", { name: goal, exact: true }).press("Enter");
  const details = board.getByRole("region", { name: "Task details", exact: true });
  await details.getByText("Check lead notes", { exact: true }).waitFor();
  await page.keyboard.press("Escape");
  assert(await cards.last().getByRole("button", { name: goal, exact: true }).evaluate((node) =>
    node === document.activeElement));
});

test("Agent Board keeps focus across changes and rejects stale approval and cancellation", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, calls, state } = await start(t, workspace);
  const task = {
    id: "88888888-8888-4888-8888-888888888888", from: "lead", to: "reviewer",
    goal: "Pending remote decision", done_when: "Confirm the outcome", artifacts: [], claimed: false,
  };
  state.board.orchestrator = "lead";
  state.board.participants = [
    { name: "lead", pane: fixture.pane, online: true },
    { name: "reviewer", pane: secondPane, online: true },
  ];
  state.board.proposals = [task];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const inspect = reviewTask(page, board, task.goal);
  await inspect.focus();
  state.board.proposals.push({ ...task, id: "99999999-9999-4999-8999-999999999999", goal: "A new proposal" });
  await page.evaluate(() => document.dispatchEvent(new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
  await reviewTask(page, board, "A new proposal").waitFor();
  assert(await inspect.evaluate((node) => node === document.activeElement));
  const retained = state.board.proposals.pop();
  await reviewTask(page, board, "A new proposal").focus();
  await page.evaluate(() => document.dispatchEvent(new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
  await reviewTask(page, board, "A new proposal").waitFor({ state: "hidden" });
  assert(await inspect.evaluate((node) => node === document.activeElement));
  state.board.proposals.push(retained);
  await page.evaluate(() => document.dispatchEvent(new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
  await reviewTask(page, board, "A new proposal").waitFor();
  await inspect.focus();
  await page.keyboard.press("Enter");
  const details = board.getByRole("region", { name: "Task details", exact: true });
  await details.getByText("Confirm the outcome").waitFor();
  state.board.participants[1].online = false;
  await page.evaluate(() => document.dispatchEvent(new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
  await details.getByText(/recipient is offline/).waitFor();
  assert.equal(await page.evaluate(() => document.activeElement.textContent), task.goal);
  const redispatch = details.getByRole("button", { name: "Cancel and redispatch", exact: true });
  await redispatch.focus();
  state.board.participants[1].online = true;
  await page.evaluate(() => document.dispatchEvent(new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
  await redispatch.waitFor({ state: "hidden" });
  const back = details.getByRole("button", { name: "Back to Tasks", exact: true });
  assert(await back.evaluate((node) => node === document.activeElement));
  await details.getByRole("button", { name: "Cancel task", exact: true }).waitFor();
  assert(await inspect.isHidden());
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await page.setViewportSize({ width: 1440, height: 720 });
  assert(await inspect.isVisible());
  const [card, panel] = await Promise.all([inspect.boundingBox(), details.boundingBox()]);
  assert(card.x < panel.x, "wide task details share the row with the list");
  await page.keyboard.press("Escape");
  assert(await inspect.evaluate((node) => node === document.activeElement));
  await inspect.click();
  state.agentBeforeRequest = (request) => {
    if (request.action === "agent.approve") state.board.proposals = state.board.proposals.filter(({ id }) => id !== task.id);
  };
  await details.getByRole("button", { name: "Approve task", exact: true }).click();
  await board.getByText(/no pending task proposal/i).waitFor();
  await details.getByText("This task is no longer active.").waitFor();
  await page.keyboard.press("Escape");
  const other = reviewTask(page, board, "A new proposal");
  await other.click();
  await details.getByRole("button", { name: "Cancel task", exact: true }).click();
  state.board.proposals = [];
  await board.getByRole("button", { name: "Confirm cancellation", exact: true }).click();
  await board.getByText("The task changed. Review its current details before canceling.").waitFor();
  await board.getByText("Canceling task…", { exact: true }).waitFor({ state: "hidden" });
  assert(!calls.some(({ request }) => request.action === "agent.cancel"));
});

test("Agent Board manual refresh preserves focus and coalesces repeated activation", async (t) => {
  const { page, state, calls } = await start(t);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const refresh = board.getByRole("button", { name: "Refresh board", exact: true });
  await board.getByText("Loading Agent Board…", { exact: true }).waitFor({ state: "hidden" });
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  state.agentAfterRequest = (request) => request.action === "agent.board" ? held : undefined;
  const reads = () => calls.filter(({ request }) => request.action === "agent.board").length;
  const initialReads = reads();
  assert.equal((await refresh.boundingBox()).height, 29);
  await refresh.press("Enter");
  await board.getByText("Refreshing board…", { exact: true }).waitFor();
  await poll(() => reads() > initialReads);
  assert.equal(await refresh.getAttribute("aria-disabled"), "true");
  const feedback = board.locator("#board-status");
  assert.equal(await feedback.getAttribute("aria-live"), "polite");
  assert(await refresh.evaluate((button) => {
    button.click();
    return button === document.activeElement;
  }));
  release();
  await board.getByText("Board refreshed.", { exact: true }).waitFor();
  assert.equal(await refresh.getAttribute("aria-disabled"), null);
  assert.equal(reads(), initialReads + 1);
  assert(await refresh.evaluate((button) => button === document.activeElement));
  state.agentBeforeRequest = (request) => request.action === "agent.board" ? "Board unavailable" : undefined;
  await refresh.press("Enter");
  await board.getByText(/^Could not refresh board\./).waitFor();
  assert.equal(await feedback.getAttribute("aria-live"), "assertive");
  assert.equal(await refresh.getAttribute("aria-disabled"), null);
  state.agentBeforeRequest = null;
  await refresh.press("Enter");
  await board.getByText("Board refreshed.", { exact: true }).waitFor();
});

test("Agent Board refreshes Participants independently when the board read fails", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, state, calls } = await start(t, workspace, undefined, { deviceScaleFactor: 1.5 });
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  state.agentBeforeRequest = ({ action }) => {
    if (action === "agent.board") return "Fixture board unavailable";
    if (action === "agent.list") return held;
  };
  state.board.orchestrator = "lead";
  state.board.participants = [
    { name: "lead", pane: fixture.pane, online: true },
    { name: "reviewer", pane: secondPane, online: true },
  ];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const boardFailure = board.getByText("Fixture board unavailable", { exact: true });
  await boardFailure.waitFor();
  await board.getByRole("button", { name: "Participants", exact: true }).click();
  const participants = board.getByRole("region", { name: "Participants", exact: true });
  const refresh = participants.getByRole("button", { name: "Refresh participants", exact: true });
  await refresh.waitFor({ timeout: 3000 });
  assert(await refresh.evaluate((node) =>
    getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/refresh.svg")));
  assert.equal((await refresh.boundingBox()).width, 44);
  await page.setViewportSize({ width: 816, height: 493 });
  assert.equal((await refresh.boundingBox()).width, 36);
  const actions = (action) => calls.filter(({ request }) => request.action === action).map(({ request }) => request);
  const boardReads = actions("agent.board").length;
  const status = participants.getByRole("status");
  await refresh.press("Enter");
  await status.getByText("Refreshing participants…", { exact: true }).waitFor();
  assert.equal(await refresh.getAttribute("aria-disabled"), "true");
  await refresh.evaluate((button) => button.click());
  await poll(() => actions("agent.list").length === 1);
  release("Fixture roster unavailable");
  await status.getByText(/Fixture roster unavailable/).waitFor();
  assert.equal(await refresh.getAttribute("aria-disabled"), null);
  assert(await refresh.evaluate((button) => button === document.activeElement));

  state.agentBeforeRequest = ({ action }) => action === "agent.board" ? "Fixture board unavailable" : undefined;
  await refresh.press("Enter");
  await status.getByText("Participants refreshed.", { exact: true }).waitFor();
  await participants.getByRole("heading", { name: "lead", exact: true }).waitFor();
  await participants.getByRole("heading", { name: "reviewer", exact: true }).waitFor();
  await participants.getByText("Online · Orchestrator", { exact: true }).waitFor();
  assert(await boardFailure.isVisible());
  assert.equal(await participants.getByRole("group", { name: "Approval policy", exact: true }).count(), 0);
  assert.equal(await participants.getByRole("button", { name: /^Register participant/ }).count(), 0);
  assert(await refresh.evaluate((button) => button === document.activeElement));
  assert.deepEqual(actions("agent.list"), [
    { action: "agent.list", workspace_id: fixture.workspace },
    { action: "agent.list", workspace_id: fixture.workspace },
  ]);
  assert.equal(actions("agent.board").length, boardReads);
  const tooltip = await refresh.locator(".board-refresh-tooltip").boundingBox();
  assert(tooltip.y + tooltip.height <= (await status.boundingBox()).y);
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.mouse.move(0, 0);
    await page.screenshot({ path: join(capture, "browser-agent-board-participants-refresh.png") });
  }
  state.agentBeforeRequest = undefined;
  await board.getByRole("button", { name: "Refresh board", exact: true }).click();
  await participants.getByRole("group", { name: "Approval policy", exact: true }).waitFor();
  await boardFailure.waitFor({ state: "hidden" });
  assert.equal(await participants.getByRole("button", { name: /^Register participant/ }).count(), 0);
});

test("Agent Board Tasks refresh reports whether its goal plans were refreshed", async (t) => {
  const { page, state } = await start(t);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const plans = board.getByRole("button", { name: "Goals", exact: true });
  await plans.waitFor();
  const refresh = board.getByRole("button", { name: "Refresh board", exact: true });
  const feedback = board.locator("#board-status");
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  state.afterPlanRead = () => held;
  await refresh.press("Enter");
  await page.waitForFunction(() => window.boardView.planRead && !window.boardView.read);
  assert.equal(await refresh.getAttribute("aria-disabled"), "true");
  assert.equal(await feedback.textContent(), "Refreshing board…");
  release();
  await feedback.getByText("Board refreshed.", { exact: true }).waitFor();
  state.afterPlanRead = null;
  state.planReadError = "Goal plan read failed";
  await refresh.press("Enter");
  await feedback.getByText("Tasks refreshed. Could not refresh goal plans.", { exact: true }).waitFor();
  assert(await plans.isVisible());
  assert.equal(await refresh.getAttribute("aria-disabled"), null);
  assert(await refresh.evaluate((button) => button === document.activeElement));
  state.planReadError = "";
  await page.evaluate(() => document.dispatchEvent(new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
  await board.getByText("Could not refresh goal plans · Goal plan read failed", { exact: true })
    .waitFor({ state: "hidden" });
  assert.equal(await feedback.textContent(), "");
  await refresh.press("Enter");
  await feedback.getByText("Board refreshed.", { exact: true }).waitFor();
});

test("Agent Board clears a stale read error when the live board recovers", async (t) => {
  const { page, state } = await start(t);
  state.agentBeforeRequest = ({ action }) => action === "agent.board" ? "Agent Board read failed" : undefined;
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const feedback = board.locator("#board-status");
  await feedback.getByText("Agent Board read failed", { exact: true }).waitFor();
  state.agentBeforeRequest = null;
  await page.evaluate(() => document.dispatchEvent(new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
  await board.getByText("No orchestrator selected", { exact: true }).waitFor();
  assert.equal(await feedback.textContent(), "");
});

test("Agent Board section tabs scroll long Inbox and Activity lists with the keyboard", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, state } = await start(t, workspace,
    (page) => page.emulateMedia({ colorScheme: "dark" }), { ignoreDefaultArgs: ["--hide-scrollbars"] });
  state.board.orchestrator = "lead";
  state.board.participants = [
    { name: "worker", pane: fixture.pane, online: true },
    { name: "lead", pane: secondPane, online: true },
  ];
  state.board.recent = [
    { sequence: 1, kind: "joined", name: "lead" },
    { sequence: 2, kind: "joined", name: "worker" },
    { sequence: 3, kind: "orchestrator_selected", name: "lead" },
    ...Array.from({ length: 48 }, (_, index) => ({
      sequence: index + 4, kind: "message", from: "lead", to: "worker",
      text: "Scroll fixture message " + (index + 1),
    })),
  ];
  await page.setViewportSize({ width: 376, height: 610 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const list = board.locator("#board-destinations");
  for (const [section, listId, viewport] of [
    ["Inbox", "#inbox-list", { width: 376, height: 610 }],
    ["Activity", "#board-timeline-list", { width: 1120, height: 690 }],
  ]) {
    await page.setViewportSize(viewport);
    const tab = board.getByRole("navigation", { name: "Agent Board destinations" })
      .getByRole("button", { name: section, exact: true });
    await tab.press("Enter");
    await board.locator(listId).getByText(/Scroll fixture message 48/).waitFor();
    assert(await list.evaluate((area) => area.scrollHeight > 2 * area.clientHeight));
    await page.keyboard.press("PageDown");
    assert(await list.evaluate((area) => area.scrollTop > 0), section + " scrolls from the tab");
    await page.keyboard.press("End");
    assert(await list.evaluate((area) => area.scrollHeight - area.clientHeight - area.scrollTop < 1));
    await page.keyboard.press("PageUp");
    assert(await list.evaluate((area) => area.scrollTop > 0 && area.scrollHeight - area.clientHeight - area.scrollTop > 0));
    await page.keyboard.press("Home");
    assert.equal(await list.evaluate((area) => area.scrollTop), 0);
    assert(await tab.evaluate((node) => node === document.activeElement));
    const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
    if (capture) {
      await page.keyboard.press("End");
      await page.screenshot({ path: join(capture, "browser-board-keyboard-" + section.toLowerCase() + ".png") });
    }
  }
});

test("Agent Board Activity uses the shared event labels", async (t) => {
  const cases = require("./fixtures/agent-board-activity.json");
  const { page, state } = await start(t, userWorkspace,
    (page) => page.emulateMedia({ colorScheme: "dark" }));
  state.board.recent = cases.map(({ event }) => event);
  await page.setViewportSize({ width: 940, height: 720 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Activity", exact: true }).press("Enter");
  const list = board.locator("#board-timeline-list");
  const result = list.getByRole("button", { name: "Blocked · reviewer · Check release notes", exact: true });
  await result.waitFor();
  assert.deepEqual(await result.evaluate((node) => {
    const style = getComputedStyle(node);
    const icon = getComputedStyle(node, "::before");
    return {
      alignment: style.justifyContent, height: node.offsetHeight, iconHeight: icon.height,
      icon: icon.maskImage.includes("/workbench-icons/chevron-right.svg"),
    };
  }), { alignment: "flex-start", height: 29, iconHeight: "14px", icon: true });
  const labels = await list.getByRole("listitem").evaluateAll((items) => items.map((item) =>
    (item.querySelector("button") ?? item).textContent));
  assert.deepEqual(labels, cases.map(({ label }) => label).reverse());
  await list.getByText("Suite failed", { exact: true }).waitFor();
  const screenshot = screenshotPath("browser-board-activity-labels.png");
  if (screenshot) await page.screenshot({ path: screenshot });

  await page.setViewportSize({ width: 320, height: 720 });
  const name = "a".repeat(64);
  state.board.recent = [...state.board.recent, { ...cases.at(-1).event, sequence: 13, name }];
  await board.getByRole("button", { name: "Refresh board", exact: true }).press("Enter");
  const longResult = list.getByRole("button", { name: `Blocked · ${name} · Check release notes`, exact: true });
  assert.deepEqual(await longResult.evaluate((node) => {
    const caption = node.querySelector("span");
    const board = node.closest("#agent-board");
    return {
      height: node.offsetHeight,
      fitsBoard: node.getBoundingClientRect().right <= board.getBoundingClientRect().right,
      clipped: caption.scrollWidth > caption.clientWidth,
      overflow: getComputedStyle(caption).textOverflow,
    };
  }), { height: 29, fitsBoard: true, clipped: true, overflow: "ellipsis" });
});

test("board_activity_filters keeps retained results and resolves captured task titles", async (t) => {
  const cases = require("./fixtures/agent-board-activity.json");
  const { page, state } = await start(t);
  const expired = {
    ...cases.at(-1).event, sequence: 13, task: "abcdef12-0000-4000-8000-000000000002",
    name: "observer", result: "Older blocked result",
  };
  state.board.recent = [...cases.map(({ event }) => event), expired];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Activity", exact: true }).press("Enter");
  const activity = board.getByRole("region", { name: "Activity", exact: true });
  const list = activity.locator("#board-timeline-list");
  await list.getByText("Suite failed", { exact: true }).waitFor();
  const category = activity.getByRole("group", { name: "Activity type" });
  assert.equal(await category.getByRole("button", { name: "All", exact: true }).getAttribute("aria-pressed"), "true");
  await category.getByRole("button", { name: "Messages", exact: true }).press("Enter");
  assert.deepEqual(await list.getByRole("listitem").allTextContents(), ["reviewer → lead · Build log attached"]);
  await category.getByRole("button", { name: "Results", exact: true }).press("Enter");
  const participant = activity.getByRole("combobox", { name: "Activity participant", exact: true });
  await participant.selectOption("reviewer");
  assert.equal(await list.getByRole("listitem").count(), 1);
  await list.getByRole("button", { name: /Blocked.*Check release notes/ }).waitFor();
  await participant.selectOption("observer");
  await list.getByRole("button", { name: /Blocked.*observer/ }).press("Enter");
  const detail = board.getByRole("region", { name: "Result details", exact: true });
  await detail.getByText("Task " + expired.task, { exact: true }).waitFor();
  await detail.getByRole("button", { name: "Create follow-up", exact: true }).waitFor();
  await detail.getByRole("button", { name: "Back to Activity", exact: true }).press("Enter");
  await category.getByRole("button", { name: "Messages", exact: true }).press("Enter");
  await activity.getByRole("status").getByText("No events match these filters.").waitFor();
  await participant.selectOption("");
  await category.getByRole("button", { name: "All", exact: true }).press("Enter");
  assert.equal(await list.getByRole("listitem").count(), cases.length + 1);
});

test("Agent Board Activity distinguishes loading, failure, and an empty result", async (t) => {
  const { page, state } = await start(t);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const refresh = board.getByRole("button", { name: "Refresh board", exact: true });
  await board.getByText("Loading Agent Board…", { exact: true }).waitFor({ state: "hidden" });
  let release;
  let entered;
  const held = new Promise((resolve) => { release = resolve; });
  const started = new Promise((resolve) => { entered = resolve; });
  t.after(release);
  state.agentBeforeRequest = (request) => {
    if (request.action !== "agent.timeline") return;
    entered();
    return held;
  };
  await board.getByRole("button", { name: "Activity", exact: true }).click();
  await started;
  const status = board.locator("#timeline-status");
  const refreshActivity = board.getByRole("button", { name: "Check for new events", exact: true });
  assert.equal(await refreshActivity.getAttribute("data-icon"), "refresh");
  await page.setViewportSize({ width: 1120, height: 720 });
  assert.equal((await refreshActivity.boundingBox()).width, 36);
  assert.equal((await refreshActivity.boundingBox()).height, 29);
  assert.equal((await refreshActivity.innerText()).trim(), "");
  assert.equal(await refreshActivity.getAttribute("title"), "Check for new events");
  await page.setViewportSize({ width: 400, height: 620 });
  assert.equal((await refreshActivity.boundingBox()).width, 44);
  await refreshActivity.press("ArrowRight");
  await refreshActivity.locator(".board-refresh-tooltip").waitFor();
  assert(await refreshActivity.evaluate((node) => node === document.activeElement));
  await page.setViewportSize({ width: 1120, height: 720 });
  assert.equal(await status.textContent(), "Loading activity…");
  await refresh.press("Enter");
  await board.getByText("Refreshing board…", { exact: true }).waitFor();
  assert.equal(await refresh.getAttribute("aria-disabled"), "true");
  assert(!await board.getByText("Board refreshed.", { exact: true }).count());
  release("Fixture activity unavailable");
  await status.getByText("Fixture activity unavailable", { exact: true }).waitFor();
  await board.getByText("Could not refresh activity.", { exact: true }).waitFor();
  assert.equal(await refresh.getAttribute("aria-disabled"), null);
  assert(await refresh.evaluate((button) => button === document.activeElement));
  state.agentBeforeRequest = null;
  await refreshActivity.press("Enter");
  await status.getByText("The Agent Board has no recorded activity.", { exact: true }).waitFor();
  assert.equal(await board.locator("#board-status").textContent(), "");
  await refresh.press("Enter");
  await board.getByText("Board refreshed.", { exact: true }).waitFor();
  await status.getByText("The Agent Board has no recorded activity.", { exact: true }).waitFor();

  state.board.recent = [{ sequence: 12, kind: "message", from: "lead", to: "builder", text: "Checks recorded" }];
  await refresh.press("Enter");
  await board.getByText("Board refreshed.", { exact: true }).waitFor();
  const retained = board.locator("#board-timeline-list").getByText(/Checks recorded/);
  await retained.waitFor();
  state.agentBeforeRequest = (request) => request.action === "agent.timeline" ? "Activity refresh unavailable" : undefined;
  await refresh.press("Enter");
  await board.getByText("Could not refresh activity.", { exact: true }).waitFor();
  assert(await retained.isVisible());
  assert.equal(await status.textContent(), "Activity refresh unavailable");
  assert.notEqual(await status.getAttribute("data-error"), null);
  await page.setViewportSize({ width: 320, height: 720 });
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await board.screenshot({ path: join(capture, "browser-agent-board-activity-retry.png") });
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  assert(await page.evaluate(() => matchMedia("(pointer: coarse)").matches));
  assert.deepEqual(await refreshActivity.evaluate((node) => {
    const rect = node.getBoundingClientRect();
    const face = getComputedStyle(node, "::after");
    return [rect.width, rect.height, parseFloat(face.height) +
      parseFloat(face.borderTopWidth) + parseFloat(face.borderBottomWidth)];
  }), [44, 44, 29]);
});

test("a short Agent Board Inbox keeps the shared terminal action reachable by touch", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, state } = await start(t, workspace, undefined, { hasTouch: true });
  const reviewer = "reviewer-testing-subproject-west";
  const recipient = "reviewer-testing-subproject-east";
  state.board.orchestrator = reviewer;
  state.board.participants = [
    { name: reviewer, pane: fixture.pane, online: true },
    { name: recipient, pane: secondPane, online: true },
  ];
  state.board.recent = Array.from({ length: 18 }, (_, index) => ({
    sequence: index + 1, kind: "message", from: reviewer, to: recipient, text: "Report " + index + " " + "Abc".repeat(60),
  }));
  await page.setViewportSize({ width: 320, height: 262 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).tap();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Inbox", exact: true }).tap();
  const inbox = board.getByRole("region", { name: "Inbox", exact: true });
  await inbox.getByRole("button", { name: "Open inbox · " + recipient, exact: true }).tap();
  const message = inbox.getByText(/^Report 17 /).first();
  await message.waitFor();
  await message.scrollIntoViewIfNeeded();
  assert(await board.locator("#board-destinations").evaluate((node) => node.scrollTop > 0));
  const back = page.getByRole("navigation", { name: "Workspace views" })
    .getByRole("button", { name: "Terminals", exact: true });
  assert(await back.evaluate((node) => {
    const rect = node.getBoundingClientRect();
    return rect.top >= 0 && rect.bottom <= innerHeight &&
      node.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
  }));
  await back.tap();
  await board.waitFor({ state: "hidden" });
});

test("Agent Board opening an Inbox reveals the thread below a long roster", async (t) => {
  const { page, state } = await start(t, userWorkspace, undefined, { deviceScaleFactor: 1.5 });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.evaluate((workspace) => localStorage.setItem("daedalus.browser.inbox." + workspace, "reviewer"), fixture.workspace);
  state.board.orchestrator = "lead";
  const members = ["lead", ...Array.from({ length: 23 }, (_, index) => "member-" + String(index + 1).padStart(2, "0")), "reviewer"];
  state.board.participants = members.map((name) => ({
    name, pane: fixture.pane, online: true,
  }));
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Inbox", exact: true }).press("Enter");
  const inbox = board.getByRole("region", { name: "Inbox", exact: true });
  await inbox.getByRole("heading", { name: "Inbox for reviewer", exact: true }).waitFor();
  const choice = inbox.getByRole("button", { name: "Open inbox · lead", exact: true });
  const inboxRefresh = inbox.getByRole("button", { name: "Refresh inbox", exact: true });
  const boardRefresh = board.getByRole("button", { name: "Refresh board", exact: true });
  await choice.press("Enter");
  const heading = inbox.getByRole("heading", { name: "Inbox for lead", exact: true });
  const status = inbox.getByRole("status");
  await status.getByText("No messages or tasks in this inbox.").waitFor();
  assert(await heading.evaluate((node) => {
    const scrollport = node.closest("#board-destinations").getBoundingClientRect();
    const { top, bottom } = node.parentElement.getBoundingClientRect();
    return node === document.activeElement && getComputedStyle(node).outlineStyle === "none" &&
      top >= scrollport.top - 1 && bottom <= scrollport.bottom;
  }));
  assert.equal(await choice.getAttribute("aria-current"), "true");
  assert.equal((await choice.boundingBox()).height, 29);
  assert.equal((await inboxRefresh.boundingBox()).height, 29);
  const refreshBox = await boardRefresh.boundingBox();
  assert.equal(refreshBox.height, 29);
  assert.equal(refreshBox.x, await board.evaluate((node) => {
    const style = getComputedStyle(node);
    return node.getBoundingClientRect().x + parseFloat(style.borderLeftWidth) + parseFloat(style.paddingLeft);
  }));
  assert(await status.evaluate((node) => node.getBoundingClientRect().bottom <=
    node.closest("#board-destinations").getBoundingClientRect().bottom));
  assert(await board.getByRole("heading", { name: "Agent Board", exact: true })
    .evaluate((node) => node.getBoundingClientRect().top >= 0));
  await page.keyboard.press("Tab");
  assert(await inboxRefresh.evaluate((node) => {
    const style = getComputedStyle(node);
    return node === document.activeElement && style.outlineStyle === "none" && style.boxShadow.includes("0px -2px");
  }));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-agent-board-inbox-reveal.png") });
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  assert(await page.evaluate(() => matchMedia("(pointer: coarse)").matches));
  for (const control of [choice, inboxRefresh, boardRefresh]) {
    assert(await control.evaluate((node) => {
      const face = getComputedStyle(node, "::after");
      const faceHeight = parseFloat(face.height) + parseFloat(face.borderTopWidth) + parseFloat(face.borderBottomWidth);
      return faceHeight === 29 && node.getBoundingClientRect().height >= 44;
    }));
  }
});

test("Agent Board Inbox shows retry feedback beside the cached thread", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, state, calls } = await start(t, workspace, (page) => page.emulateMedia({ colorScheme: "dark" }));
  await page.setViewportSize({ width: 320, height: 640 });
  state.board.orchestrator = "lead";
  state.board.participants = [
    { name: "builder", pane: fixture.pane, online: true },
    { name: "lead", pane: secondPane, online: true },
  ];
  state.board.recent = [
    { sequence: 1, kind: "message", from: "lead", to: "builder", text: "The build is ready." },
  ];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const destinations = board.getByRole("navigation", { name: "Agent Board destinations" });
  assert.deepEqual(await destinations.getByRole("button").allTextContents(), ["Tasks", "Participants", "Inbox", "Activity"]);
  assert(await destinations.getByRole("button").evaluateAll((buttons) => buttons.every((button) => {
    const range = document.createRange();
    range.selectNodeContents(button);
    const text = range.getBoundingClientRect();
    const bounds = button.getBoundingClientRect();
    const icon = getComputedStyle(button, "::before");
    return text.width > 0 && text.left >= bounds.left && text.right <= bounds.right && icon.height === "10px";
  })), "the compact tab buttons contain the complete label and compact icon");
  await board.getByRole("button", { name: "Inbox", exact: true }).press("Enter");
  const inbox = board.getByRole("region", { name: "Inbox", exact: true });
  const status = inbox.getByRole("status");
  const refresh = inbox.getByRole("button", { name: "Refresh inbox", exact: true });
  const message = inbox.getByText("The build is ready.", { exact: true });
  await message.waitFor();
  assert.deepEqual(await message.evaluate((body) => {
    const row = body.closest("li");
    const author = row.querySelector(".inbox-message-author");
    const metrics = author.getBoundingClientRect();
    const text = body.getBoundingClientRect();
    const bounds = row.getBoundingClientRect();
    const margin = parseFloat(getComputedStyle(row).marginBlockEnd);
    return { top: metrics.top - bounds.top, gap: text.top - metrics.bottom,
      inset: text.left - bounds.left, pitch: bounds.height + margin };
  }), { top: 4, gap: 4, inset: 9, pitch: 42 });
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(() => release());
  state.agentBeforeRequest = ({ action }) => action === "agent.inbox" ? held : undefined;
  const count = () => calls.filter(({ request }) => request.action === "agent.inbox").length;
  const previous = count();
  await refresh.press("Enter");
  await poll(() => count() === previous + 1);
  await status.getByText("Loading inbox…", { exact: true }).waitFor();
  await refresh.press("Enter");
  assert.equal(count(), previous + 1);
  assert(await message.isVisible());

  release("Fixture inbox unavailable.");
  await status.getByText("Could not refresh inbox. Fixture inbox unavailable.", { exact: true }).waitFor();
  assert.equal(await status.getAttribute("data-error"), "");
  assert.equal(await board.locator("#board-status").getByText("Fixture inbox unavailable.").count(), 0);
  assert(await message.isVisible());
  assert(await refresh.evaluate((node) => node === document.activeElement));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.mouse.move(0, 0);
    await page.screenshot({ path: join(capture, "browser-inbox-refresh-failed.png") });
  }

  state.agentBeforeRequest = null;
  state.board.recent.push({ sequence: 2, kind: "message", from: "lead", to: "builder", text: "Please review the log." });
  await refresh.press("Enter");
  await inbox.getByText("Please review the log.", { exact: true }).waitFor();
  await status.getByText("2 messages", { exact: true }).waitFor();
  assert.equal(await status.getAttribute("data-error"), null);
  assert(await message.isVisible());
  assert(await refresh.evaluate((node) => node === document.activeElement));

  const inboxImage = screenshotPath("browser-inbox.png");
  if (inboxImage) await page.screenshot({ path: inboxImage });

  const formatted = "Review the build output before handing the verification back to the lead.\n\n" +
    "  Run the smoke checks and share the output.\n" + "W".repeat(72);
  state.board.recent.push({ sequence: 3, kind: "message", from: "lead", to: "builder", text: formatted });
  await refresh.press("Enter");
  await status.getByText("3 messages", { exact: true }).waitFor();
  const wrapped = inbox.locator(".inbox-message-body").first();
  assert.equal(await wrapped.textContent(), formatted);
  assert(await wrapped.evaluate((body) => {
    const { whiteSpace, lineHeight } = getComputedStyle(body);
    return whiteSpace === "pre-wrap" &&
      body.clientHeight > 4 * parseFloat(lineHeight) && body.scrollWidth <= body.clientWidth;
  }));
  if (capture) {
    await page.setViewportSize({ width: 376, height: 700 });
    await wrapped.scrollIntoViewIfNeeded();
    await page.screenshot({ path: join(capture, "browser-inbox-message-wrap.png") });
  }
});

test("Agent Board Inbox follows roster changes at phone width", async (t) => {
  const { page, state, calls } = await start(t);
  const preference = "daedalus.browser.inbox." + fixture.workspace;
  await page.evaluate((key) => localStorage.setItem(key, "former"), preference);
  let releaseBoard;
  const pendingBoard = new Promise((resolve) => { releaseBoard = resolve; });
  t.after(releaseBoard);
  state.agentBeforeRequest = (request) => request.action === "agent.board" ? pendingBoard : undefined;
  const lead = { name: "lead", pane: fixture.pane, online: true };
  const worker = { name: "worker", pane: secondPane, online: false };
  const other = { name: "other", pane: replacementPane, online: false };
  state.board.participants = [lead, worker, other];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const tab = board.getByRole("button", { name: "Inbox", exact: true });
  const inbox = board.getByRole("region", { name: "Inbox", exact: true });
  await tab.press("Enter");
  releaseBoard();
  await board.getByRole("heading", { name: "Inbox for lead" }).waitFor();
  await poll(() => calls.some(({ request }) => request.action === "agent.inbox" && request.name === "lead"));
  assert(!calls.some(({ request }) => request.action === "agent.inbox" && request.name === "former"));
  assert.equal(await page.evaluate((key) => localStorage.getItem(key), preference), "");
  assert(await tab.evaluate((node) => node === document.activeElement));
  const leadChoice = board.getByRole("button", { name: "Open inbox · lead", exact: true });
  await board.getByRole("button", { name: "Open inbox · other", exact: true }).focus();
  state.board.participants = [lead, worker];
  await refreshAttentionFixture(page);
  await board.getByRole("button", { name: "Open inbox · other", exact: true }).waitFor({ state: "detached" });
  assert(await leadChoice.evaluate((node) => node === document.activeElement));
  state.board.participants = [worker];
  await refreshAttentionFixture(page);
  await board.getByRole("heading", { name: "Inbox for worker" }).waitFor();
  await poll(() => calls.some(({ request }) => request.action === "agent.inbox" && request.name === "worker"));
  const fallback = board.getByRole("button", { name: "Open inbox · worker", exact: true });
  assert.equal(await fallback.getAttribute("aria-current"), "true");
  assert(await fallback.evaluate((node) => node === document.activeElement));
  await board.getByRole("button", { name: "Refresh inbox", exact: true }).focus();
  state.board.participants = [];
  await refreshAttentionFixture(page);
  await inbox.getByText("No participants are registered.", { exact: true }).waitFor();
  assert.equal(await board.getByRole("heading", { name: "Inbox for worker" }).count(), 0);
  assert(await tab.evaluate((node) => node === document.activeElement));
});

test("Agent Board scopes late Inbox and mutation replies across participants and workspaces", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, calls, state } = await start(t, workspace);
  const nextWorkspace = { ...workspace, id: "77777777-7777-4777-8777-777777777777", name: "Other workspace", panes: [] };
  state.workspaces = [workspace, nextWorkspace];
  state.board.orchestrator = "lead";
  state.board.participants = [
    { name: "lead", pane: fixture.pane, online: true },
    { name: "worker", pane: secondPane, online: true },
  ];
  state.board.recent = [
    { sequence: 1, kind: "message", from: "worker", to: "lead", text: "Lead only" },
    { sequence: 2, kind: "message", from: "lead", to: "worker", text: "Worker only" },
  ];
  state.agentBoards.set(nextWorkspace.id, { mode: "require_approval", orchestrator: null, participants: [], proposals: [], tasks: [], recent: [] });
  let releaseInbox;
  const inboxPending = new Promise((resolve) => { releaseInbox = resolve; });
  let releaseWrite;
  const writePending = new Promise((resolve) => { releaseWrite = resolve; });
  t.after(() => { releaseInbox(); releaseWrite(); });
  state.agentAfterRequest = async (request) => {
    if (request.action === "agent.inbox" && request.name === "lead") await inboxPending;
    if (request.action === "agent.dispatch") await writePending;
  };
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Inbox", exact: true }).click();
  await board.getByRole("heading", { name: "Inbox for lead", exact: true }).waitFor();
  await board.getByText("Loading inbox…", { exact: true }).waitFor();
  const recipient = board.getByRole("region", { name: "Inbox", exact: true })
    .getByRole("button", { name: "Open inbox · worker", exact: true });
  await recipient.press("Enter");
  await board.getByText(/Worker only/).waitFor();
  const leadResponse = page.waitForResponse((response) => response.url().endsWith("/agent.inbox") &&
    response.request().postDataJSON()?.request.name === "lead");
  releaseInbox();
  await leadResponse;
  assert.equal(await recipient.getAttribute("aria-current"), "true");
  // Opening the inbox moves keyboard focus to the thread heading.
  assert(await board.getByRole("heading", { name: "Inbox for worker", exact: true })
    .evaluate((node) => node === document.activeElement));
  assert.equal(await board.getByText(/Lead only/).count(), 0);

  await board.getByRole("button", { name: "Propose task", exact: true }).click();
  const draft = board.getByRole("region", { name: "Propose task", exact: true });
  await draft.getByLabel("Recipient").selectOption("worker");
  await draft.getByLabel("Goal").fill("Pending from previous workspace");
  await draft.getByLabel("Done when").fill("Confirm response");
  await draft.getByRole("button", { name: "Propose task", exact: true }).click();
  await poll(() => calls.some(({ request }) => request.action === "agent.dispatch"));
  const workspaceRow = page.getByTestId("workspace-" + nextWorkspace.id);
  const controls = board.getByRole("button", { name: "Board controls", exact: true });
  assert.equal(await controls.getAttribute("aria-expanded"), "false");
  const railToggle = page.getByRole("button", { name: "Workspaces", exact: true });
  if (await railToggle.getAttribute("aria-expanded") === "false") await railToggle.click();
  await page.evaluate(() => refreshWorkspace(true));
  await workspaceRow.waitFor();
  await workspaceRow.click();
  await page.waitForFunction((name) => document.getElementById("workspace-name").textContent === name, "Other workspace");
  assert.equal(await board.getByRole("button", { name: "Tasks", exact: true }).getAttribute("aria-current"), "true");
  const writeResponse = page.waitForResponse((response) => response.url().endsWith("/agent.dispatch"));
  releaseWrite();
  await writeResponse;
  assert.equal(await board.getByText("Task proposed for approval.", { exact: true }).count(), 0);
  await page.getByTestId("workspace-" + workspace.id).click();
  await board.getByText(/Worker only/).waitFor();
  assert.equal(await recipient.getAttribute("aria-current"), "true");
});

test("Agent Board offers a direct action for each setup stage", async (t) => {
  const { page, state } = await start(t, userWorkspace, (page) => page.emulateMedia({ colorScheme: "dark" }));
  await page.setViewportSize({ width: 320, height: 640 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const guidance = board.getByText("Register an open Agent terminal in Participants.", { exact: true });
  await guidance.waitFor();
  const context = board.locator("#board-context");
  assert(await context.evaluate((node) => {
    const lead = node.querySelector("#board-lead");
    const approval = node.querySelector("#board-approval");
    const row = lead.getBoundingClientRect();
    const policy = approval.getBoundingClientRect();
    return row.height <= parseFloat(getComputedStyle(lead).lineHeight) + 1 && row.right <= policy.left;
  }), "the phone-width context fits the unassigned status beside the approval mode");
  const filter = board.getByLabel("Standalone tasks for", { exact: true });
  assert.equal(await filter.isVisible(), false);
  const setup = board.getByRole("button", { name: "Register a terminal", exact: true });
  const copy = await guidance.boundingBox();
  const button = await setup.boundingBox();
  assert.equal(button.x, copy.x);
  assert.equal(button.height, 29);
  assert(button.y >= copy.y + copy.height);
  const captures = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (captures) await page.screenshot({ path: join(captures, "browser-board-setup.png") });
  await setup.press("Enter");
  const participants = board.getByRole("button", { name: "Participants", exact: true });
  const registration = board.getByRole("region", { name: "Register participant", exact: true });
  await registration.waitFor();
  await registration.getByLabel("Agent terminal").waitFor();
  assert.equal(await registration.getByLabel("Agent terminal").inputValue(), fixture.pane);
  await page.keyboard.press("Escape");
  assert.equal(await participants.getAttribute("aria-current"), "true");
  assert.equal(await setup.isVisible(), false);
  const register = board.getByRole("button", { name: /^Register participant · / });
  await register.waitFor();
  await board.getByText("No participants are registered.", { exact: true }).waitFor();
  assert.equal(await board.getByText("Start an Agent terminal to register a participant.").isVisible(), false);
  if (captures) await page.screenshot({ path: join(captures, "browser-board-start-registration.png") });

  state.board.participants = [{ name: "builder", pane: fixture.pane, online: true }];
  await board.getByRole("button", { name: "Refresh board", exact: true }).click();
  await board.getByRole("heading", { name: "builder", exact: true }).waitFor();
  await board.getByRole("button", { name: "Tasks", exact: true }).click();
  await board.getByText("Select an online orchestrator in Participants.", { exact: true }).waitFor();
  const choose = board.getByRole("button", { name: "Choose an orchestrator", exact: true });
  await choose.press("Enter");
  const lead = board.getByRole("button", { name: "Set orchestrator · builder", exact: true });
  assert(await lead.evaluate((node) => node === document.activeElement));
  await board.getByRole("button", { name: "Tasks", exact: true }).click();
  await choose.focus();
  state.board.orchestrator = "builder";
  await page.evaluate(() => refreshBoard(boardView, true));
  assert.equal(await choose.isVisible(), false);
  assert(await board.getByRole("button", { name: "Tasks", exact: true }).evaluate((node) => node === document.activeElement));

  state.workspace = { ...userWorkspace, panes: userWorkspace.panes.filter(({ role }) => role !== "agent") };
  state.board.participants[0].online = false;
  await page.evaluate(() => refreshWorkspace(true));
  await page.evaluate(() => refreshBoard(boardView, true));
  await board.getByRole("button", { name: "Reconnect a participant", exact: true }).press("Enter");
  const reconnect = board.getByRole("button", { name: "Reconnect participant · builder", exact: true });
  assert(await reconnect.evaluate((node) => node === document.activeElement));
  await board.getByRole("button", { name: "Tasks", exact: true }).click();

  state.board = emptyAgentBoard();
  await page.evaluate(() => refreshBoard(boardView, true));
  await board.getByText("Open an Agent terminal, then register it in Participants.", { exact: true }).waitFor();
  const startAgent = board.getByRole("button", { name: "Open an Agent", exact: true });
  await startAgent.press("Enter");
  const launch = page.locator("#pane-dialog");
  await launch.waitFor();
  assert.equal(await launch.locator("#pane-role").inputValue(), "agent");
  assert(await launch.locator("#pane-role").isDisabled());
  await page.keyboard.press("Escape");
  assert(await startAgent.evaluate((node) => node === document.activeElement));
  await startAgent.press("Enter");
  await launch.locator("button[type=submit]").click();
  await launch.waitFor({ state: "hidden" });
  await page.waitForFunction((id) => document.getElementById("pane-id").textContent === id, spawnedPane);
  await page.getByRole("button", { name: "Terminals", exact: true }).click();
  assert.equal(await page.getByTestId("terminal-" + spawnedPane).getAttribute("aria-current"), "true");
});

test("Agent Board Escape cancels a trusted IME composition without closing a task draft", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, state } = await start(t, workspace);
  state.board.orchestrator = "lead";
  state.board.participants = [
    { name: "lead", pane: fixture.pane, online: true },
    { name: "builder", pane: secondPane, online: true },
  ];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Propose task", exact: true }).click();
  const draft = board.getByRole("region", { name: "Propose task", exact: true });
  const goal = draft.getByLabel("Goal", { exact: true });
  await goal.fill("Keep this proposal");
  await goal.press("End");
  await goal.evaluate((node) => {
    node.addEventListener("keydown", (event) => {
      if (event.key === "Escape") node.dataset.composingEscape = String(event.isTrusted && event.isComposing);
    });
  });
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Input.imeSetComposition", { text: "漢", selectionStart: 1, selectionEnd: 1 });
  await page.keyboard.press("Escape");
  assert(await draft.isVisible());
  assert.equal(await goal.getAttribute("data-composing-escape"), "true");
  await cdp.send("Input.imeSetComposition", { text: "", selectionStart: 0, selectionEnd: 0 });
  assert.equal(await goal.inputValue(), "Keep this proposal");
  assert(await goal.evaluate((node) => node === document.activeElement));
  await page.keyboard.press("Escape");
  await draft.waitFor({ state: "hidden" });
});

test("Agent Board task creation follows orchestrator availability without losing a draft", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, state, calls } = await start(t, workspace);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const entry = board.getByRole("button", { name: "Propose task", exact: true });
  const tasks = board.getByRole("button", { name: "Tasks", exact: true });
  await board.getByText("No orchestrator selected", { exact: true }).waitFor();
  assert.equal(await entry.isVisible(), false);

  const member = { name: "lead", pane: fixture.pane, online: true };
  state.board.orchestrator = member.name;
  state.board.participants = [member, { name: "builder", pane: secondPane, online: true }];
  const refresh = () => page.evaluate(() => refreshBoard(boardView, true));
  await refresh();
  await entry.focus();
  member.online = false;
  await refresh();
  assert.equal(await entry.isVisible(), false);
  assert(await tasks.evaluate((node) => node === document.activeElement));
  member.online = true;
  await refresh();
  await entry.press("Enter");
  const draft = board.getByRole("region", { name: "Propose task", exact: true });
  await draft.getByLabel("Recipient").selectOption("builder");
  const goal = draft.getByLabel("Goal", { exact: true });
  await goal.fill("Keep this proposal");
  await draft.getByLabel("Done when").fill("Capture the result");
  member.online = false;
  await refresh();
  await draft.getByRole("button", { name: "Propose task", exact: true }).click();
  await draft.getByText("Select an online orchestrator before submitting.", { exact: true }).waitFor();
  assert.equal(await goal.inputValue(), "Keep this proposal");
  assert(!calls.some(({ request }) => request.action.startsWith("agent.dispatch")));
  await draft.getByRole("button", { name: "Back", exact: true }).click();
  assert.equal(await entry.isVisible(), false);
  assert(await tasks.evaluate((node) => node === document.activeElement));
});

test("Agent Board can switch again while a workspace is still loading", async (t) => {
  const source = { ...userWorkspace, name: "Orbit" };
  const { page, calls, state } = await start(t, source, undefined, { deviceScaleFactor: 1.5 });
  await page.setViewportSize({ width: 960, height: 600 });
  const slow = { ...userWorkspace, id: "77777777-7777-4777-8777-777777777777", name: "Staging workspace", panes: [] };
  const next = { ...userWorkspace, id: "88888888-8888-4888-8888-888888888888", name: "Release workspace", panes: [] };
  const runner = { ...source.panes[1], id: replacementPane, workspace_id: next.id, session_name: "Release runner" };
  next.panes = [
    { ...runner, id: installerPane, role: "agent", session_name: "Shell" },
    { ...runner, id: spawnedPane, role: "service", session_name: "Release service" }, runner,
  ];
  state.workspaces = [source, slow, next];
  await page.evaluate(({ workspace, pane }) => {
    localStorage.setItem("daedalus.browser.pane." + workspace, pane);
  }, { workspace: next.id, pane: runner.id });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.evaluate(() => refreshWorkspace(true));
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let pending = false;
  await page.route("**/api/v2/actions/workspace.state", async (route) => {
    if (route.request().postDataJSON().request.workspace_id !== slow.id) return route.continue();
    const response = await route.fetch();
    pending = true;
    await held;
    await route.fulfill({ response });
  });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const nextRow = page.getByTestId("workspace-" + next.id);
  await page.getByTestId("workspace-" + slow.id).click();
  await poll(() => pending);
  await board.getByRole("status").getByText("Switching workspace…", { exact: true }).waitFor();
  assert.equal(await board.getByRole("button", { name: "Tasks", exact: true }).isVisible(), false);
  assert.equal(await board.getByRole("button", { name: "Refresh board", exact: true }).isVisible(), false);
  await nextRow.click();
  const scope = page.locator("#workspace-name");
  await page.waitForFunction((name) => document.getElementById("workspace-name").textContent === name, next.name);
  const delayed = page.waitForResponse((response) => response.url().endsWith("/workspace.state") &&
    response.request().postDataJSON().request.workspace_id === slow.id);
  release();
  await afterBrowserReply(page, await delayed);
  assert.equal(await scope.textContent(), next.name);
  assert.equal(await nextRow.getAttribute("aria-current"), "true");
  assert(await nextRow.evaluate((node) => node === document.activeElement));
  await poll(() => calls.some(({ request }) => request.action === "agent.board" && request.workspace_id === next.id));
  await page.waitForFunction(() => document.getElementById("board-status").textContent === "");
  await board.getByText("Register an open Agent terminal in Participants.", { exact: true }).waitFor();
  const proposal = board.getByRole("button", { name: "Propose task", exact: true });
  assert.equal(await proposal.isVisible(), false);
  const captures = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (captures) await page.screenshot({ path: join(captures, "browser-agent-board-workspace.png") });
  state.agentBoards.set(next.id, {
    ...emptyAgentBoard(), orchestrator: "lead", participants: [{ name: "lead", pane: installerPane, online: true }],
  });
  await board.getByRole("button", { name: "Refresh board", exact: true }).evaluate((button) => button.click());
  await board.getByText("Board refreshed.", { exact: true }).waitFor();
  await board.getByText("Orchestrator · lead · Online", { exact: true }).waitFor();
  await proposal.waitFor();
  if (captures) await page.screenshot({ path: join(captures, "browser-agent-board-orchestrator.png") });
  await page.locator("#workspace-views").getByRole("button", { name: "Terminals", exact: true }).click();
  await page.getByRole("heading", { name: next.name, exact: true }).waitFor();
  const runnerTab = page.getByTestId("terminal-" + runner.id);
  assert.equal(await runnerTab.getAttribute("aria-current"), "true");
  await page.locator("#screen").getByText("Replacement output", { exact: true }).waitFor();
  assert(await page.locator("#terminal-capture").evaluate((node) => node === document.activeElement));
});

test("Agent Board shows cancellation progress and the resulting Activity entry", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, calls, state } = await start(t, workspace, undefined, { deviceScaleFactor: 1.5 });
  await page.setViewportSize({ width: 960, height: 600 });
  await page.emulateMedia({ colorScheme: "dark" });
  state.board.mode = "auto_start";
  state.board.orchestrator = "lead";
  state.board.participants = [
    { name: "lead", pane: fixture.pane, online: true },
    { name: "reviewer", pane: secondPane, online: true },
  ];
  state.board.tasks = [{
    id: "88888888-8888-4888-8888-888888888888", from: "lead", to: "reviewer",
    goal: "Check service restart handling", done_when: "The readiness check recovers after restart",
    artifacts: [], claimed: false,
  }];
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  state.agentAfterRequest = ({ action }) => action === "agent.cancel" ? held : undefined;
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Check service restart handling", exact: true }).click();
  await board.getByRole("button", { name: "Cancel task", exact: true }).click();
  await board.getByRole("button", { name: "Confirm cancellation", exact: true }).click();
  await poll(() => calls.some(({ request }) => request.action === "agent.cancel"));
  await board.getByText("Canceling task…", { exact: true }).waitFor();
  assert(await board.locator("#board-status").evaluate((node) => !node.closest('[aria-busy="true"]')));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-agent-board-cancel-pending.png") });
  const activity = board.getByRole("button", { name: "Activity", exact: true });
  const pendingTarget = await activity.boundingBox();
  release();
  await board.getByText("Task canceled.", { exact: true }).waitFor();
  assert.deepEqual(await activity.boundingBox(), pendingTarget);
  await page.mouse.click(pendingTarget.x + pendingTarget.width / 2, pendingTarget.y + pendingTarget.height / 2);
  await board.getByText("Task cancelled · lead → reviewer", { exact: true }).waitFor();
  if (capture) await page.screenshot({ path: join(capture, "browser-agent-board-cancel-activity.png") });
});

test("Agent Board keeps a newer draft when an earlier cancellation or claim is confirmed", async (t) => {
  const { page, calls, state } = await start(t);
  const task = {
    id: "88888888-8888-4888-8888-888888888888", from: "lead", to: "offline",
    goal: "Cancel the offline assignment", done_when: "Preserve the report", artifacts: [], claimed: true,
  };
  state.board.orchestrator = "lead";
  state.board.participants = [
    { name: "lead", pane: fixture.pane, online: true },
    { name: "offline", pane: replacementPane, online: false },
  ];
  state.board.tasks = [task, {
    ...task, id: "99999999-9999-4999-8999-999999999999", goal: "Queued assignment", to: "lead", claimed: false,
  }];
  let releaseCancel;
  let releaseClaim;
  const canceled = new Promise((resolve) => { releaseCancel = resolve; });
  const claimed = new Promise((resolve) => { releaseClaim = resolve; });
  t.after(() => { releaseCancel(); releaseClaim(); });
  state.agentAfterRequest = async ({ action }) => {
    if (action === "agent.cancel") await canceled;
    if (action === "agent.claim") await claimed;
  };

  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: task.goal, exact: true }).click();
  await board.getByRole("button", { name: "Cancel and redispatch", exact: true }).click();
  await board.getByRole("button", { name: "Confirm cancellation", exact: true }).click();
  await poll(() => calls.some(({ request }) => request.action === "agent.cancel"));
  await board.getByRole("button", { name: "Activity", exact: true }).click();
  await board.getByRole("button", { name: "Propose task", exact: true }).click();
  const draft = board.getByRole("region", { name: "Propose task", exact: true });
  const goal = draft.getByLabel("Goal");
  await goal.fill("Keep my latest draft");
  releaseCancel();
  await board.getByText("Task canceled.", { exact: true }).waitFor();
  assert.equal(await goal.inputValue(), "Keep my latest draft");
  await page.waitForFunction(() => !document.getElementById("board-operation-submit").hasAttribute("aria-disabled"));

  await draft.getByRole("button", { name: "Back", exact: true }).click();
  await board.getByRole("button", { name: "Tasks", exact: true }).click();
  await board.getByRole("button", { name: "Claim next · lead", exact: true }).click();
  await poll(() => calls.some(({ request }) => request.action === "agent.claim"));
  await board.getByRole("button", { name: "Propose task", exact: true }).click();
  await goal.fill("Keep the draft during claim");
  releaseClaim();
  await board.getByText("Claimed Queued assignment.", { exact: true }).waitFor();
  await page.waitForFunction(() => !document.getElementById("board-operation-submit").hasAttribute("aria-disabled"));
  assert.equal(await goal.inputValue(), "Keep the draft during claim");
});

test("Agent Board Activity retains a blocked result after the original brief expires", async (t) => {
  const { page, state } = await start(t);
  const id = "88888888-8888-4888-8888-888888888888";
  const result = "Awaiting access\nApproval is required for the next step.";
  state.board.recent = [{ sequence: 513, kind: "task_finished", name: "worker", task: id, outcome: "blocked", result }];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Activity", exact: true }).click();
  await board.getByText(/Earlier events have expired/).waitFor();
  const tabHeights = await board.locator("#board-sections button").evaluateAll((buttons) =>
    buttons.map((control) => control.getBoundingClientRect().height));
  assert(tabHeights.every((height) => height === tabHeights[0]));
  const outcome = board.getByRole("button", { name: "Blocked · worker · Task " + id, exact: true });
  await outcome.waitFor();
  assert(!(await board.getByText(/Approval is required for the next step/).isVisible()));
  await outcome.press("Enter");
  const details = board.getByRole("region", { name: "Result details", exact: true });
  await details.getByText("Task " + id, { exact: true }).waitFor();
  const resultBody = details.getByText(result, { exact: true });
  assert(await resultBody.isVisible());
  assert.deepEqual(await resultBody.evaluate((node) => {
    const style = getComputedStyle(node);
    return [style.fontSize, style.lineHeight, style.whiteSpace];
  }), ["13px", "18px", "pre-wrap"]);
  for (const [label, icon] of [["Back to Activity", "chevron-left"], ["Create follow-up", "forward"]]) {
    const action = details.getByRole("button", { name: label, exact: true });
    assert.deepEqual(await action.evaluate((node, id) => [node.offsetHeight,
      getComputedStyle(node, "::before").height,
      getComputedStyle(node, "::before").maskImage.includes(`/workbench-icons/${id}.svg`)], icon),
    [29, "14px", true]);
  }
  assert(!(await board.locator("#board-timeline-list").isVisible()));
  await page.keyboard.press("Escape");
  assert(await outcome.evaluate((node) => node === document.activeElement));
  await page.setViewportSize({ width: 1440, height: 900 });
  await outcome.press("Enter");
  assert(await board.locator("#board-timeline-list").isVisible());
  assert.equal(await outcome.getAttribute("aria-current"), "true");
  const screenshot = screenshotPath("browser-agent-board-result-details.png");
  if (screenshot) await details.screenshot({ path: screenshot });
  const followupAction = details.getByRole("button", { name: "Create follow-up", exact: true });
  await followupAction.press("Enter");
  const draft = board.getByRole("region", { name: "Propose task", exact: true });
  assert(!(await board.locator("#board-timeline-list").isVisible()));
  await draft.getByText(/Awaiting access/).waitFor();
  const navigation = board.getByRole("navigation", { name: "Agent Board destinations", exact: true });
  assert(!(await navigation.isVisible()), "the draft opens without competing board navigation");
  const controls = board.getByRole("button", { name: "Board controls", exact: true });
  assert.equal(await controls.getAttribute("aria-expanded"), "false");
  assert.equal(await draft.getByLabel("Goal").inputValue(), "");
  const valueLeft = async (label) => (await draft.getByLabel(label).boundingBox()).x;
  const recipientColumn = await valueLeft("Recipient");
  for (const label of ["Goal", "Done when", /Artifact references/]) {
    assert.equal(await valueLeft(label), recipientColumn);
  }

  const draftHeading = draft.getByRole("heading", { name: "Propose task", exact: true });
  const submit = draft.getByRole("button", { name: "Propose task", exact: true });
  const back = draft.getByRole("button", { name: "Back", exact: true });
  const isReachable = (control) => control.evaluate((node) => {
    const rect = node.getBoundingClientRect();
    return rect.top >= 0 && rect.bottom <= innerHeight &&
      node.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
  });
  const footer = draft.locator(".board-operation-footer");
  const main = page.locator("main");
  const viewport = await main.boundingBox();
  const footerBounds = await footer.boundingBox();
  const tailGap = viewport.y + viewport.height - footerBounds.y - footerBounds.height;
  assert(tailGap >= 0 && tailGap <= 38, "a short wide draft pins its footer inside the Workbench bottom edge");
  assert(await main.evaluate((node) => node.scrollHeight <= node.clientHeight + 1));
  assert(await isReachable(submit));
  assert(await isReachable(back));
  const notice = page.locator("#workbench-notices #status");
  const priorNotice = await notice.evaluate((node) => {
    const prior = node.textContent;
    node.textContent = "A workbench notice";
    return prior;
  });
  const noticeBounds = await notice.boundingBox();
  assert(noticeBounds.y + noticeBounds.height <= (await submit.boundingBox()).y,
    "workbench notices leave the pinned actions visible");
  await notice.evaluate((node, text) => { node.textContent = text; }, priorNotice);
  for (const width of [1100, 320]) {
    await page.setViewportSize({ width, height: 360 });
    await draftHeading.scrollIntoViewIfNeeded();
    assert(await isReachable(submit), `proposal action is visible at ${width}px`);
    assert(await isReachable(back), `Back is visible at ${width}px`);
    if (width === 1100) {
      assert(await main.evaluate((node) => node.scrollHeight > node.clientHeight));
    }
    const artifacts = draft.getByLabel(/Artifact references/);
    await artifacts.focus();
    assert(await isReachable(submit), `proposal action stays visible after moving focus at ${width}px`);
    assert(await isReachable(artifacts), `the focused artifact field is not covered at ${width}px`);
    await page.keyboard.press("Tab");
    assert(await back.evaluate((node) => node === document.activeElement));
    await page.keyboard.press("Tab");
    assert(await submit.evaluate((node) => node === document.activeElement));
  }

  await draft.getByLabel("Goal").fill("Restore access");
  await controls.press("Enter");
  await navigation.waitFor();
  assert.equal(await controls.getAttribute("aria-expanded"), "true");
  const boardTitle = board.getByRole("heading", { name: "Agent Board", exact: true });
  assert((await boardTitle.boundingBox()).height < 30, "the phone title stays on one line");
  const controlBounds = await controls.boundingBox();
  assert.deepEqual([controlBounds.width, controlBounds.height], [36, 29]);
  await board.getByRole("button", { name: "Refresh board", exact: true }).click();
  assert.equal(await draft.getByLabel("Goal").inputValue(), "Restore access");
  await controls.press("Enter");
  assert(!(await navigation.isVisible()));
  assert(await controls.evaluate((node) => node === document.activeElement));
  await page.keyboard.press("Escape");
  await details.waitFor();
  await navigation.waitFor();
  assert(!(await controls.isVisible()));
  assert(await followupAction.evaluate((node) => node === document.activeElement));
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
});

test("opening for later preserves host environment and the default terminals can start afterward", async (t) => {
  const { page, calls } = await start(t, null);
  await page.getByRole("button", { name: "New workspace" }).click();
  const create = page.getByRole("dialog", { name: "New workspace" });
  await create.getByLabel("Name (optional)", { exact: true }).fill("Deferred setup");
  await create.getByLabel("Directory on daemon host").fill("/fixture/deferred");
  await create.getByText("Advanced workspace options").click();
  await create.getByLabel("Environment on daemon host", { exact: false }).fill("MODE=review\nLABEL=one two");
  await create.getByRole("button", { name: "Open and set up later" }).click();
  await page.getByRole("heading", { name: "Deferred setup" }).waitFor();
  await page.getByRole("button", { name: "Workspace actions" }).click();
  await page.getByRole("button", { name: "Start default terminals" }).click();
  await page.getByText("Default terminals ready.").waitFor();
  await page.getByRole("button", { name: "Agent", exact: true }).waitFor();
  assert.deepEqual(calls.find(({ request }) => request.action === "workspace.create").request, {
    action: "workspace.create", name: "Deferred setup", root_dir: "/fixture/deferred",
    env: { MODE: "review", LABEL: "one two" },
  });
  assert.deepEqual(calls.find(({ request }) => request.action === "workspace.provision").request, {
    action: "workspace.provision", workspace_id: fixture.workspace,
    options: { agent: "shell", cols: 120, rows: 40, launch_project_commands: false },
  });
});

test("Workspace actions and sessions keep order and target the exact saved setup and terminal", async (t) => {
  const setup = [
    { id: "agent-a", name: "Coding Agent", role: "agent", argv: ["codex"] },
    { id: "service-a", name: "Web Service", role: "service", argv: ["serve", "one two"] },
  ];
  const workspace = { ...userWorkspace, setup, panes: [
    { ...userWorkspace.panes[0], session_name: "Review partner" },
    { ...userWorkspace.panes[1], session_name: "Unit tests", has_failure_trace: true },
  ], manifest: { actions: [{ id: "format", label: "Format sources", target: "agent", command: "format" }] } };
  let closed;
  const { page, calls } = await start(t, workspace, async (page, state) => {
    await page.route("**/api/v2/actions/terminal.close", async (route) => {
      closed = route.request().postDataJSON().request;
      state.workspace.panes = state.workspace.panes.filter(({ id }) => id !== closed.pane_id);
      await route.fulfill({ json: { cursor: fixture.cursor, result: { type: "rpc", value: "Ok" } } });
    });
  });
  await page.setViewportSize({ width: 320, height: 420 });
  const launch = page.getByRole("button", { name: "Launch and workspace actions", exact: true });
  const menu = page.getByRole("dialog", { name: "Workspace actions", exact: true });
  const sessions = page.getByRole("dialog", { name: "Workspace sessions", exact: true });
  const open = menu.getByRole("button", { name: "Launch or stop sessions", exact: true });
  const isFocused = (node) => node === document.activeElement;
  await launch.press("Enter");
  await open.waitFor();
  assert(await menu.getByRole("heading").evaluate((heading) => {
    const header = heading.parentElement;
    const hint = header.nextElementSibling;
    return getComputedStyle(header).borderBottomWidth === "1px" &&
      getComputedStyle(hint).borderBottomWidth === "0px";
  }), "The shortcut hint belongs below the title divider.");
  assert(await open.evaluate(isFocused));
  assert.deepEqual((await menu.locator("#workspace-menu-content").getByRole("button").allTextContents()).slice(0, 3),
    ["Launch or stop sessions", "Project actions", "Workspace settings"]);
  await open.press("End");
  assert(await menu.getByRole("button", { name: "Close workspace", exact: true }).evaluate(isFocused));
  await page.keyboard.press("Home");
  await page.keyboard.press("Enter");
  const choices = sessions.getByRole("group", { name: "Session choices" });
  assert.deepEqual(await choices.getByRole("button").allTextContents(), [
    "Launch Coding Agent · agent", "Launch Web Service · service", "Stop Review partner", "Stop Unit tests", "View failure · Unit tests",
  ]);
  assert(await sessions.evaluate((node) => node.scrollWidth <= node.clientWidth));
  const first = choices.getByRole("button", { name: "Launch Coding Agent · agent", exact: true });
  assert((await first.boundingBox()).height >= 44 && await first.evaluate(isFocused));
  await page.keyboard.press("Escape");
  await menu.waitFor();
  assert(await open.evaluate(isFocused));
  const project = menu.getByRole("button", { name: "Project actions", exact: true });
  await project.press("Enter");
  await page.getByRole("dialog", { name: "Project actions", exact: true }).waitFor();
  await page.keyboard.press("Escape");
  await menu.waitFor();
  assert(await project.evaluate(isFocused));
  await open.press("Enter");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await page.getByText("Terminal started.", { exact: true }).waitFor();
  const spawn = calls.find(({ request }) => request.action === "setup.launch_assignment").request;
  assert.deepEqual([spawn.workspace_id, spawn.expected], [fixture.workspace, setup[1]]);
  await page.getByTestId("terminal-" + spawnedPane).getByText("Web Service", { exact: true }).waitFor();

  await launch.press("Enter");
  await open.press("Enter");
  await choices.getByRole("button", { name: "View failure · Unit tests", exact: true }).press("Enter");
  const failure = page.getByRole("dialog", { name: "Runner failure", exact: true });
  await failure.getByText("Expected marker was absent").waitFor();
  await page.keyboard.press("Escape");
  await launch.press("Enter");
  await open.press("Enter");
  await choices.getByRole("button", { name: "Stop Unit tests", exact: true }).press("Enter");
  const close = page.getByRole("dialog", { name: "Close terminal?", exact: true });
  await close.locator("#close-pane-target").getByText("Unit tests", { exact: true }).waitFor();
  assert.equal(closed, undefined);
  await close.getByRole("button", { name: "Close terminal", exact: true }).click();
  await close.waitFor({ state: "hidden" });
  assert.equal(closed.pane_id, secondPane);
});

test("Workspace actions rechecks the exact manifest command and workspace before continuing", async (t) => {
  const action = { id: "format", label: "Format sources", target: "agent", command: "format", shortcut: "F8" };
  const workspace = { ...userWorkspace, manifest: { actions: [action] } };
  const other = { ...userWorkspace, id: "11111111-2222-4333-8444-555555555555", name: "Other project" };
  const { page, calls, state } = await start(t, workspace, (_, state) => { state.workspaces = [workspace, other]; });
  const launch = page.getByRole("button", { name: "Launch and workspace actions", exact: true });
  const menu = page.getByRole("dialog", { name: "Workspace actions", exact: true });
  await launch.press("Enter");
  await menu.getByRole("button", { name: "Project actions", exact: true }).press("Enter");
  state.workspace = { ...workspace, manifest: { actions: [{ ...action, shortcut: "F9" }] } };
  state.workspaces = [state.workspace, other];
  await page.evaluate(() => refreshWorkspace(true));
  await page.getByRole("button", { name: "Format sources", exact: true }).press("Enter");
  await page.getByText("This project action changed. Open Launch again.", { exact: true }).waitFor();
  assert(!calls.some(({ request }) => request.action === "workspace.run_manifest_action"));
  await launch.press("Enter");
  await page.evaluate(async (id) => chooseWorkspace(id), other.id);
  await menu.getByRole("button", { name: "Workspace settings", exact: true }).press("Enter");
  await page.getByText("The workspace changed. Open Launch again.", { exact: true }).waitFor();
  assert(!await page.getByRole("dialog", { name: "Workspace settings", exact: true }).isVisible());
});

test("saved runners picker scrolls and launches the exact keyboard or pointer choice", async (t) => {
  const runners = ["Unit tests", "Integration tests", ...Array.from({ length: 10 }, (_, index) => "Other checks " + (index + 1))]
    .map((name, index) => ({ id: "runner-" + index, name, role: "runner", argv: ["test", "--set", String(index)] }));
  const panes = [userWorkspace.panes[0], { ...userWorkspace.panes[1], id: replacementPane }];
  const { page, calls } = await start(t, { ...userWorkspace, panes, setup: runners }, (page) => page.emulateMedia({ colorScheme: "light" }));
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  await page.setViewportSize({ width: 320, height: 420 });
  const launcher = page.getByRole("button", { name: "Launch and workspace actions", exact: true });
  const menu = page.getByRole("dialog", { name: "Workspace actions" });
  const chooser = menu.getByRole("button", { name: "Run saved tests", exact: true });
  const picker = page.getByRole("dialog", { name: "Saved runners", exact: true });
  const list = picker.locator("#saved-runner-options");
  const first = picker.getByRole("button", { name: "Unit tests", exact: true });
  const second = picker.getByRole("button", { name: "Integration tests", exact: true });
  const last = picker.getByRole("button", { name: "Other checks 10", exact: true });
  const close = picker.getByRole("button", { name: "Close", exact: true });
  const focused = (node) => node === document.activeElement;
  const requests = () => calls.filter(({ request }) => request.action === "setup.launch_runner");
  await launcher.press("Enter");
  await chooser.press("Enter");
  await menu.waitFor({ state: "hidden" });
  await picker.waitFor();
  assert(await first.evaluate(focused));
  assert((await first.boundingBox()).height >= 44 && (await close.boundingBox()).height >= 44);
  await first.press("ArrowDown");
  assert(await second.evaluate(focused));
  assert.deepEqual(await second.evaluate((node) => {
    const style = getComputedStyle(node);
    return [style.borderInlineStartWidth, style.borderInlineStartColor, style.outlineStyle];
  }), ["2px", "rgb(0, 116, 74)", "none"]);
  await page.emulateMedia({ forcedColors: "active" });
  assert(await second.evaluate((node) => getComputedStyle(node).borderInlineStartColor !== "rgba(0, 0, 0, 0)"));
  await page.emulateMedia({ forcedColors: "none" });
  await second.press("End");
  assert(await last.evaluate(focused));
  assert(await list.evaluate((node) => node.scrollTop > 0));
  await last.press("Home");
  assert(await first.evaluate(focused));
  const bounds = await list.boundingBox();
  await page.mouse.move(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2);
  await page.mouse.wheel(0, 400);
  await page.waitForFunction(() => document.getElementById("saved-runner-options").scrollTop > 0);
  assert(await close.evaluate((node) => {
    const rect = node.getBoundingClientRect();
    return node.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
  }));
  assert(await picker.evaluate((node) => node.scrollWidth <= node.clientWidth));
  await page.keyboard.press("Escape");
  await menu.waitFor();
  assert(await chooser.evaluate(focused));
  assert.deepEqual(requests(), []);

  await chooser.press("Enter");
  await first.press("ArrowDown");
  await second.press("Enter");
  await page.getByText("Saved tests started.").waitFor();
  assert.equal(requests().length, 1);
  assert.deepEqual(requests()[0].request.expected, runners[1]);
  assert.equal(requests()[0].request.workspace_id, fixture.workspace);
  const launched = page.getByTestId("terminal-" + secondPane);
  await launched.getByText("Runner 2", { exact: true }).waitFor();
  assert.equal(await launched.getAttribute("aria-current"), "true");

  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: false });
  await page.setViewportSize({ width: 1280, height: 800 });
  const commands = page.getByRole("button", { name: "Search commands", exact: true });
  await commands.press("Enter");
  const commandPalette = page.getByRole("dialog", { name: "Command palette" });
  await commandPalette.getByRole("button", { name: "Run saved tests", exact: true }).click();
  assert.equal((await picker.boundingBox()).width, 380);
  assert.equal((await first.boundingBox()).height, 29);
  await page.keyboard.press("Escape");
  await picker.waitFor({ state: "hidden" });
  await page.waitForFunction(() => document.activeElement?.id === "open-commands");
  assert.equal(requests().length, 1);
  await commands.press("Enter");
  await commandPalette.getByRole("button", { name: "Run saved tests", exact: true }).click();
  await first.click();
  await poll(() => requests().length === 2);
  assert.deepEqual(requests()[1].request.expected, runners[0]);
});

test("review launches an installer and workspace actions launch a saved runner and send a manifest action", async (t) => {
  const runner = { id: "tests", name: "Unit tests", role: "runner", argv: ["test", "--unit"] };
  const workspace = {
    ...userWorkspace, panes: userWorkspace.panes.slice(0, 1), setup: [runner],
    manifest: { actions: [{ id: "format", label: "Format sources", target: "agent", command: "format" }] },
  };
  const { page, calls, state } = await start(t, workspace);
  state.inspection = { ...inspection, dependency_install: ["sh", "-c", "install fixture"] };
  const actions = page.getByRole("button", { name: "Workspace actions" });
  await page.setViewportSize({ width: 1200, height: 820 });
  await actions.click();
  const menu = page.getByRole("dialog", { name: "Workspace actions" });
  const savedRunner = menu.getByRole("button", { name: "Run saved tests", exact: true });
  await savedRunner.waitFor();
  assert.equal((await menu.boundingBox()).width, 380);
  assert.equal((await savedRunner.boundingBox()).height, 29);
  await savedRunner.press("Enter");
  await page.getByText("Saved tests started.").waitFor();
  await page.getByRole("button", { name: "Runner", exact: true }).waitFor();
  await actions.click();
  await menu.getByRole("button", { name: "Project actions", exact: true }).click();
  await page.getByRole("button", { name: "Format sources" }).click();
  await page.getByText("Project action sent to its terminal.").waitFor();
  await actions.click();
  await page.getByRole("button", { name: "Review saved setup" }).click();
  const review = page.getByRole("dialog", { name: "Review setup" });
  await review.getByRole("button", { name: "Install project dependencies", exact: false }).click();
  await review.getByText("Installer started in a terminal.", { exact: false }).waitFor();
  await review.getByRole("button", { name: "Cancel", exact: true }).click();
  await page.getByTestId("terminal-output").getByText("Installer output", { exact: false }).waitFor();

  const saved = calls.find(({ request }) => request.action === "setup.launch_runner").request;
  assert.equal(saved.workspace_id, fixture.workspace);
  assert.deepEqual(saved.expected, runner);
  assert(Number.isInteger(saved.cols) && Number.isInteger(saved.rows));
  assert.deepEqual(calls.find(({ request }) => request.action === "workspace.run_manifest_action").request, {
    action: "workspace.run_manifest_action", workspace_id: fixture.workspace, action_id: "format",
  });
  assert.deepEqual(calls.find(({ request }) => request.action === "setup.install").request, {
    action: "setup.install", workspace_id: fixture.workspace, argv: ["sh", "-c", "install fixture"], cols: 120, rows: 40,
  });
});

test("terminal launch, actions, and close use compact picker and confirmation chrome", async (t) => {
  const { page, calls } = await start(t);
  await page.setViewportSize({ width: 1440, height: 900 });
  const add = page.getByRole("button", { name: "Add terminal", exact: true });
  await add.press("Enter");
  const launch = page.getByRole("dialog", { name: "Add terminal" });
  assert.equal((await launch.boundingBox()).width, 380);
  const presets = launch.getByRole("listbox", { name: "Launch preset" });
  assert.equal(await presets.inputValue(), "shell");
  await presets.selectOption("custom");
  await launch.getByLabel("Executable").fill("test");
  await launch.getByText("Advanced launch options").click();
  await launch.getByLabel("Shell path on daemon host").waitFor();
  await page.keyboard.press("Escape");
  assert(await add.evaluate((node) => node === document.activeElement));

  const tools = page.getByRole("button", { name: "Terminal actions" });
  await tools.press("Enter");
  const menu = page.getByRole("dialog", { name: "Terminal actions" });
  assert.equal((await menu.boundingBox()).width, 380);
  await menu.getByRole("button", { name: "Close terminal", exact: true }).press("Enter");
  const confirm = page.getByRole("dialog", { name: "Close terminal?" });
  assert.deepEqual(await confirm.evaluate((node) => [node.offsetWidth, node.offsetHeight]), [440, 272]);
  const cancel = confirm.getByRole("button", { name: "Cancel" });
  assert(await cancel.evaluate((node) => node === document.activeElement));
  assert.deepEqual(await cancel.evaluate((node) => {
    const style = getComputedStyle(node);
    return [style.outlineStyle, style.boxShadow, style.borderTopColor];
  }), ["none", "rgb(73, 89, 93) 0px -2px 0px 0px inset", "rgb(129, 143, 152)"]);

  await page.setViewportSize({ width: 320, height: 640 });
  assert((await confirm.boundingBox()).width <= 296);
  assert((await cancel.boundingBox()).height >= 44);
  const heading = confirm.getByRole("heading", { name: "Close terminal?" });
  assert.deepEqual(await heading.evaluate((node) => {
    const row = node.getBoundingClientRect();
    const dialog = node.closest("dialog").getBoundingClientRect();
    const style = getComputedStyle(node);
    return [
      row.left - dialog.left + parseFloat(style.paddingLeft),
      row.height, style.alignItems, style.columnGap, getComputedStyle(node, "::before").height,
    ];
  }), [13, 38, "center", "7px", "14px"]);
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.screenshot({ path: join(capture, "browser-confirmation-header-compact.png") });
  }
  await page.keyboard.press("Escape");
  assert(await tools.evaluate((node) => node === document.activeElement));
  assert(!calls.some(({ request }) => ["terminal.spawn", "terminal.close"].includes(request.action)));
});

test("workspace tools use compact modal chrome and keep touch controls reachable", async (t) => {
  const { page } = await start(t);
  await page.setViewportSize({ width: 1440, height: 900 });
  const terminalTools = page.getByRole("button", { name: "Terminal actions", exact: true });
  await terminalTools.click();
  const tools = page.getByRole("dialog", { name: "Terminal actions" });
  assert.equal(await tools.getByRole("button", { name: "Preview workspace PNG", exact: true }).count(), 0);
  await page.keyboard.press("Escape");
  await poll(() => terminalTools.evaluate((node) => node === document.activeElement));

  await page.getByRole("button", { name: "Activity", exact: true }).click();
  const journal = page.getByRole("dialog", { name: "Workspace activity" });
  assert.equal(await journal.getByRole("heading").evaluate((node) => getComputedStyle(node).fontWeight), "400");
  const refresh = journal.getByRole("button", { name: "Check for new activity", exact: true });
  assert.equal(await refresh.innerText(), "");
  assert.equal(await refresh.getAttribute("data-icon"), "refresh");

  await page.setViewportSize({ width: 320, height: 720 });
  assert((await journal.boundingBox()).width <= 296);
  assert((await journal.getByRole("button", { name: "Close", exact: true }).boundingBox()).height >= 44);
  const refreshBounds = await refresh.boundingBox();
  assert(refreshBounds.width >= 44 && refreshBounds.height >= 44);
  assert(await journal.evaluate((node) => node.scrollWidth <= node.clientWidth));
});

test("Add agent follows the Agent header and launches only an Agent", async (t) => {
  const [agent, runner] = userWorkspace.panes;
  const workspace = { ...userWorkspace, setup: [
    { id: "agent-setup", name: "Review agent", role: "agent", argv: ["codex"] },
    { id: "runner-setup", name: "Build checks", role: "runner", argv: ["make", "check"] },
  ] };
  const { page, state, calls } = await start(t, workspace);
  const add = page.getByRole("button", { name: "Add agent", exact: true });
  const dialog = page.getByRole("dialog", { name: "Add agent", exact: true });
  await add.press("Enter");
  assert.equal(await dialog.getByLabel("Role").inputValue(), "agent");
  assert(await dialog.getByLabel("Role").isDisabled());
  assert(await dialog.getByRole("option", { name: "Review agent · Saved" }).count());
  assert.equal(await dialog.getByRole("option", { name: "Build checks · Saved" }).count(), 0);
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => document.activeElement?.id === "terminal-add-agent");
  assert(!calls.some(({ request }) => request.action === "terminal.spawn"));
  assert.equal(await page.locator("#pane-id").textContent(), agent.id);

  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  await page.getByTestId("terminal-" + runner.id).press("Enter");
  const agentSlot = page.getByRole("region", { name: "Agent terminal", exact: true });
  assert.equal(await agentSlot.getByRole("button", { name: "Add agent", exact: true }).count(), 1);
  await add.press("Enter");
  state.workspace = { ...workspace, panes: [runner] };
  await page.evaluate(() => refreshWorkspace(true));
  await page.locator('.split-empty[data-slot="agent"]').waitFor();
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => document.activeElement?.id === "terminal-add-agent");
  assert.equal(await agentSlot.getByRole("button", { name: "Focus Agent terminal" }).count(), 0);
  await page.setViewportSize({ width: 320, height: 720 });
  const bounds = await add.boundingBox();
  assert(bounds.width >= 44 && bounds.height >= 44);
  assert.equal((await add.getByText("Add agent", { exact: true }).boundingBox()).height, 29);
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await add.press("Enter");
  assert.equal(await page.locator("#pane-id").textContent(), runner.id);
  await dialog.getByRole("button", { name: "Start terminal", exact: true }).press("Enter");
  await page.getByText("Terminal started.", { exact: true }).waitFor();
  const launch = calls.find(({ request }) => request.action === "terminal.spawn");
  assert.equal(launch.request.role, "agent");
  assert.equal(launch.request.workspace_id, workspace.id);
});

test("terminal controls spawn and replace panes, load a snapshot and render workspace PNG pixels", async (t) => {
  const { page, calls } = await start(t, userWorkspace, async (page, state) => {
    state.snapshotFallback = true;
    await page.route("**/api/v2/actions/terminal.updates", async (route) => {
      const response = await route.fetch();
      if (route.request().postDataJSON().request.pane_id !== replacementPane) return route.fulfill({ response });
      const body = await response.json();
      const grid = body.result.value.snapshot;
      if (grid) grid.rows_data[2] = row("reports/plot.png", 2, 14);
      await route.fulfill({ response, json: body });
    });
  });
  const output = page.getByTestId("terminal-output");
  await output.getByText("Fallback snapshot", { exact: false }).waitFor();
  await page.getByRole("button", { name: "Add terminal", exact: true }).click();
  let terminal = page.getByRole("dialog", { name: "Add terminal" });
  await terminal.getByLabel("Role").selectOption("runner");
  await terminal.getByLabel("Launch preset").selectOption("custom");
  await terminal.getByLabel("Executable").fill("test");
  await terminal.getByLabel("Arguments, one per line").fill("--pattern\none two");
  await terminal.getByText("Advanced launch options").click();
  await terminal.getByLabel("Shell path on daemon host").fill("/bin/sh");
  await terminal.getByLabel("Environment, NAME=value per line").fill("MODE=review");
  const screenshot = screenshotPath("browser-custom-terminal.png");
  if (screenshot) await terminal.screenshot({ path: screenshot });
  await terminal.getByRole("button", { name: "Start terminal" }).click();
  await page.getByText("Terminal started.").waitFor();
  await output.getByText("Started runner output", { exact: false }).waitFor();
  await page.getByRole("button", { name: "Agent", exact: true }).click();
  const tools = page.getByRole("button", { name: "Terminal actions" });
  await tools.click();
  const actionsImage = screenshotPath("browser-terminal-actions.png");
  if (actionsImage) await page.getByRole("dialog", { name: "Terminal actions" }).screenshot({ path: actionsImage });
  await page.getByRole("button", { name: "Replace agent", exact: true }).click();
  terminal = page.getByRole("dialog", { name: "Replace agent" });
  await terminal.getByLabel("Launch preset").selectOption("claude");
  await terminal.getByRole("button", { name: "Start terminal" }).click();
  await page.getByText("Agent replaced.").waitFor();
  await output.getByText("Replacement output", { exact: false }).waitFor();
  await page.getByRole("button", { name: "Find", exact: true }).click();
  const link = output.getByRole("link", { name: "reports/plot.png", exact: true });
  await link.press("Enter");
  const preview = page.locator("#terminal-area").getByRole("region", { name: "Image preview", exact: true });
  const canvas = preview.getByRole("img", { name: "Image from the workspace" });
  await canvas.waitFor();
  assert.equal(await page.locator("#toggle-search").getAttribute("aria-expanded"), "false");
  assert.deepEqual(await canvas.evaluate((node) => Array.from(node.getContext("2d").getImageData(0, 0, 1, 1).data)),
    [17, 93, 185, 255]);
  const closePreview = page.getByRole("navigation", { name: "Terminals", exact: true }).getByRole("button", { name: "Close image preview", exact: true });
  assert(await closePreview.evaluate((node) => node === document.activeElement));
  await closePreview.press("Escape");
  await preview.waitFor({ state: "hidden" });
  assert(await link.evaluate((node) => node === document.activeElement));

  for (const action of ["terminal.spawn", "terminal.replace_agent"]) {
    const { workspace_id, cols, rows, ...fields } = calls.find(({ request }) => request.action === action).request;
    assert.equal(workspace_id, fixture.workspace);
    assert(Number.isInteger(cols) && Number.isInteger(rows));
    assert.deepEqual(fields, action === "terminal.spawn" ? {
      action, role: "runner", command: ["test", "--pattern", "one two"], shell: "/bin/sh", env: { MODE: "review" },
    } : { action, old_pane_id: fixture.pane, command: ["claude"] });
  }
  assert.deepEqual(calls.find(({ request }) => request.action === "terminal.snapshot").request,
    { action: "terminal.snapshot", pane_id: fixture.pane });
  assert.deepEqual(calls.find(({ request }) => request.action === "terminal.preview_image").request,
    { action: "terminal.preview_image", workspace_id: fixture.workspace, path: "reports/plot.png" });
});

test("clicking a wrapped PNG path previews it in the web workbench", async (t) => {
  const { page, calls } = await start(t, userWorkspace, async (page) => {
    await page.route("**/api/v2/actions/terminal.updates", async (route) => {
      const request = route.request().postDataJSON().request;
      const response = await route.fetch();
      if (request.after != null) return route.fulfill({ response });
      const body = await response.json();
      body.result.value.snapshot.rows_data.splice(0, 2,
        { ...row("reports/  ", 0, 12), wraps: true, wrap_column: 8 },
        row("build.PNG", 1, 13));
      body.result.value.snapshot.rows_data[2] = {
        ...row("Build report", 2, 14),
        links: [{ start: 0, end: 12, url: "file:///workspace/Build%20report.png" }],
      };
      await route.fulfill({ response, json: body });
    });
  });
  await page.setViewportSize({ width: 320, height: 400 });
  const link = page.getByTestId("terminal-output").getByRole("link", { name: "build.PNG", exact: true });
  await link.press("Enter");
  await page.getByRole("img", { name: "Image from the workspace", exact: true }).waitFor();
  assert((await page.locator("#image-peek").boundingBox()).height >= 120);
  assert.equal(await page.locator("dialog[open]").count(), 0);
  assert.equal(calls.find(({ request }) => request.action === "terminal.preview_image").request.path, "reports/build.PNG");
  const tabs = page.getByRole("navigation", { name: "Terminals", exact: true });
  const imageTab = tabs.getByRole("button", { name: "build.PNG", exact: true });
  assert.equal(await imageTab.getAttribute("aria-current"), "true");
  assert(await imageTab.evaluate((node) => {
    const glyph = getComputedStyle(node, "::before");
    return glyph.width === "14px" && glyph.maskImage.includes("/workbench-icons/image.svg");
  }));
  assert((await page.request.get(new URL("/workbench-icons/image.svg", page.url()).href)).ok());
  await tabs.getByRole("button", { name: "Agent", exact: true }).press("Enter");
  await page.getByRole("region", { name: "Image preview", exact: true }).waitFor({ state: "hidden" });
  await link.waitFor();
  await page.getByRole("button", { name: "Find", exact: true }).press("Enter");
  await imageTab.press("Enter");
  assert(await imageTab.evaluate((node) => node === document.activeElement));
  await page.getByRole("img", { name: "Image from the workspace", exact: true }).waitFor();
  assert.equal(calls.filter(({ request }) => request.action === "terminal.preview_image").length, 1);
  await page.getByRole("button", { name: "Close image preview" }).click();
  assert(await link.evaluate((node) => node === document.activeElement));
  const labeled = page.getByRole("link", { name: "Build report", exact: true });
  await labeled.press("Enter");
  await page.getByRole("img", { name: "Image from the workspace", exact: true }).waitFor();
  assert.equal(calls.filter(({ request }) => request.action === "terminal.preview_image").at(-1).request.path,
    "/workspace/Build report.png");
});

test("external terminal removal moves focus from an output link to the replacement tab", async (t) => {
  const { page, state, calls } = await start(t, structuredClone(userWorkspace), (_, state) => {
    state.copyRows = [row("reports/plot.png", 0, 12)];
  });
  const tabs = page.getByRole("navigation", { name: "Terminals", exact: true });
  const agent = tabs.getByTestId("terminal-" + fixture.pane);
  const runner = tabs.getByTestId("terminal-" + secondPane);
  const link = page.locator('#screen a[data-preview-image="reports/plot.png"]').first();
  await link.focus();
  assert.equal(await agent.getAttribute("aria-current"), "true");
  assert(await link.evaluate((node) => node === document.activeElement));
  state.workspace.panes = state.workspace.panes.filter(({ id }) => id !== fixture.pane);
  state.eventGap = true;
  await agent.waitFor({ state: "detached" });
  assert.equal(await runner.getAttribute("aria-current"), "true");
  assert(await runner.evaluate((node) => node === document.activeElement));
  await page.keyboard.press("a");
  assert(!calls.some(({ request }) => request.action === "terminal.input"));
});

test("the close command dismisses the selected image without offering to stop its terminal", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.copyRows = [row("reports/plot.png", 0, 12)];
  });
  const link = page.locator('#screen a[data-preview-image="reports/plot.png"]').first();
  await link.press("Enter");
  const preview = page.getByRole("region", { name: "Image preview", exact: true });
  await preview.waitFor();
  const closeFromPalette = async () => {
    await page.getByRole("button", { name: "Search commands", exact: true }).press("Enter");
    const palette = page.getByRole("dialog", { name: "Command palette" });
    const query = palette.getByRole("searchbox", { name: "Search commands" });
    await query.fill("Close terminal");
    await palette.getByRole("button", { name: "Close terminal", exact: true }).press("Enter");
  };
  const confirmation = page.getByRole("dialog", { name: "Close terminal?" });
  await closeFromPalette();
  assert(!await confirmation.isVisible());
  await preview.waitFor({ state: "hidden" });
  assert(await link.evaluate((node) => node === document.activeElement));
  assert(!calls.some(({ request }) => request.action === "terminal.close"));
  await link.press("Enter");
  await preview.waitFor();
  await page.keyboard.press("Control+Shift+X");
  await preview.waitFor({ state: "hidden" });
  assert(!await confirmation.isVisible());
  assert(await link.evaluate((node) => node === document.activeElement));
  await closeFromPalette();
  await confirmation.waitFor();
  assert(!calls.some(({ request }) => request.action === "terminal.close"));
  await confirmation.getByRole("button", { name: "Cancel", exact: true }).click();
});

test("selecting a PNG path does not open a preview or expose a path entry form", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (_, state) => {
    state.copyRows = [row("reports/plot.png", 0, 12)];
  });
  await page.locator('#screen a[data-preview-image="reports/plot.png"]').first().waitFor();
  await selectTerminalRange(page, "#screen", [0, 0], [0, 16], true);
  assert(!calls.some(({ request }) => request.action === "terminal.preview_image"));
  assert.equal(await page.getByLabel("PNG path in the workspace").count(), 0);
  assert.equal(await page.locator("#image-peek").isVisible(), false);
});

test("a delayed PNG link cannot replace a newer Find session", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  let received = false;
  const { page } = await start(t, userWorkspace, async (page, state) => {
    state.copyRows = [row("reports/plot.png", 0, 12)];
    await page.route("**/api/v2/actions/terminal.preview_image", async (route) => {
      const response = await route.fetch();
      received = true;
      await held;
      await route.fulfill({ response });
    });
  });
  const output = page.locator('#screen a[data-preview-image="reports/plot.png"]').first();
  await output.waitFor();
  await output.press("Enter");
  await poll(() => received);
  const find = page.getByRole("button", { name: "Find", exact: true });
  await find.click();
  const reply = page.waitForResponse((response) => response.url().endsWith("/terminal.preview_image"));
  release();
  await afterBrowserReply(page, await reply);
  assert.equal(await find.getAttribute("aria-expanded"), "true");
  assert(await page.getByRole("searchbox", { name: "Find terminal text" }).evaluate(node => node === document.activeElement));
  assert.equal(await page.locator("#image-peek").isVisible(), false);
});

test("tall PNG previews stay inside the active Split pane at desktop and phone widths", async (t) => {
  const { page } = await start(t, userWorkspace, async (page, state) => {
    state.settings.document.layout = { split_view: true, splits: { right_row: 850, upper: 450, lower: 850 } };
    state.copyRows = [row("tall.png", 0, 12)];
    await page.route("**/api/v2/actions/terminal.preview_image", async (route) => {
      const response = await route.fetch();
      const reply = await response.json();
      reply.result.value.ImagePreview = {
        width: 40, height: 100, rgba: Array(4000).fill([25, 136, 117, 255]).flat(),
      };
      await route.fulfill({ response, json: reply });
    });
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  const passive = page.getByRole("region", { name: "Runner terminal", exact: true });
  await passive.getByRole("link", { name: "tall.png", exact: true }).click();
  const preview = page.getByRole("region", { name: "Image preview", exact: true });
  await preview.waitFor();
  const fits = () => preview.evaluate((node) => {
    const panel = node.getBoundingClientRect();
    const area = node.closest("#terminal-area")?.getBoundingClientRect();
    return !!area && panel.top >= area.top && panel.bottom <= area.bottom + 1 && panel.right <= area.right;
  });
  assert(await fits());
  assert.equal(await page.locator("#pane-id").textContent(), secondPane);
  const image = preview.locator("#image-preview");
  const screenshot = screenshotPath("browser-compact-split-image-preview.png");
  for (const height of [262, 420, 640]) {
    await page.setViewportSize({ width: 320, height });
    assert(await fits());
    assert((await image.boundingBox()).height >= 60,
      `the decoded image must have visible height in the stacked pane at 320×${height}`);
    if (screenshot && height === 420) {
      await preview.scrollIntoViewIfNeeded();
      await page.screenshot({ path: screenshot });
    }
  }
  assert.equal(await page.locator("dialog[open]").count(), 0);
  const close = page.getByRole("navigation", { name: "Terminals", exact: true }).getByRole("button", { name: "Close image preview", exact: true });
  assert((await close.boundingBox()).height >= 44);
  await close.press("Escape");
  await preview.waitFor({ state: "hidden" });
  assert(await page.locator('#screen a[data-preview-image="tall.png"]').first()
    .evaluate((node) => node === document.activeElement));
});

for (const selection of ["current", "other"]) {
  test(`a delayed PNG preview cannot replace the ${selection} terminal tab`, async (t) => {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    let received = false;
    const { page } = await start(t, userWorkspace, async (page, state) => {
      state.copyRows = [row("reports/plot.png", 0, 12)];
      await page.route("**/api/v2/actions/terminal.preview_image", async (route) => {
        const response = await route.fetch();
        received = true;
        await held;
        await route.fulfill({ response });
      });
    });
    await page.locator('#screen a[data-preview-image="reports/plot.png"]').first().press("Enter");
    await poll(() => received);
    const tabs = page.getByRole("navigation", { name: "Terminals", exact: true });
    await tabs.getByRole("button", { name: selection === "current" ? "Agent" : "Runner", exact: true }).press("Enter");
    const reply = page.waitForResponse((response) => response.url().endsWith("/terminal.preview_image"));
    release();
    await afterBrowserReply(page, await reply);
    assert(!(await page.locator("#image-peek").isVisible()));
  });
}

for (const replace of [false, true]) {
  test(`${replace ? "Replace agent" : "Add terminal"} preserves a tab chosen during its membership refresh`, async (t) => {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    const { page } = await start(t, structuredClone(userWorkspace));
    let committed = false;
    let pending = false;
    await page.route(`**/api/v2/actions/${replace ? "terminal.replace_agent" : "terminal.spawn"}`, async (route) => {
      const response = await route.fetch();
      committed = true;
      await route.fulfill({ response });
    }, { times: 1 });
    await page.route("**/api/v2/actions/workspace.state", async (route) => {
      if (!committed || pending) return route.continue();
      pending = true;
      const response = await route.fetch();
      await held;
      await route.fulfill({ response, headers: { ...response.headers(), "x-fixture-held": "true" } });
    });
    try {
      if (replace) {
        await page.getByRole("button", { name: "Terminal actions" }).click();
        await page.getByRole("button", { name: "Replace agent", exact: true }).click();
      } else await page.getByRole("button", { name: "Add terminal", exact: true }).click();
      const dialog = page.getByRole("dialog", { name: replace ? "Replace agent" : "Add terminal" });
      await dialog.getByRole("button", { name: "Start terminal" }).click();
      await dialog.waitFor({ state: "hidden" });
      await poll(() => pending);
      const runner = page.getByTestId("terminal-" + secondPane);
      await runner.click();
      const delayed = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
      release();
      await afterBrowserReply(page, await delayed);
      await page.getByText(replace ? "Agent replaced." : "Terminal started.").waitFor();
      assert.equal(await runner.getAttribute("aria-current"), "true");
      await page.getByTestId("terminal-" + (replace ? replacementPane : spawnedPane)).waitFor();
    } finally {
      release();
      await page.unrouteAll({ behavior: "wait" });
    }
  });
}

for (const [label, initial, changed, action] of [
  ["Interrupt process", fixture.pane, secondPane, "terminal.send_bytes"],
  ["Inspect runner failure", secondPane, fixture.pane, "terminal.failure_trace"],
]) {
  test(`a stale Terminal actions menu cannot activate ${label} after a pane change`, async (t) => {
    const { page, calls } = await start(t);
    await page.getByTestId("terminal-" + initial).click();
    await page.getByRole("button", { name: "Terminal actions" }).click();
    const menu = page.getByRole("dialog", { name: "Terminal actions" });
    await menu.waitFor();
    await page.evaluate((pane) => setPane(pane), changed);
    await menu.getByRole("button", { name: label, exact: true }).press("Enter");
    await page.getByText("The terminal selection changed. Open Terminal actions again.", { exact: true }).waitFor();
    assert(!await menu.isVisible());
    assert(!await page.getByRole("dialog", { name: "Runner failure" }).isVisible());
    assert(!calls.some(({ request }) => request.action === action));
  });
}

test("terminal dialogs reject changed saved choices until the assignment is reviewed again", async (t) => {
  const original = { id: "saved-agent", name: "Reviewed agent", role: "agent", argv: ["codex", "--old"] };
  const { page, calls, state } = await start(t, { ...userWorkspace, setup: [original] });
  const writes = (action) => calls.filter(({ request }) => request.action === action).map(({ request }) => request);
  async function publish(assignment) {
    state.workspace = { ...state.workspace, setup: [assignment] };
    await page.evaluate(() => window.refreshWorkspace(true));
  }
  async function reopen(replace) {
    if (replace) {
      await page.getByRole("button", { name: "Terminal actions" }).click();
      await page.getByRole("button", { name: "Replace agent", exact: true }).click();
    } else {
      await page.getByRole("button", { name: "Add terminal", exact: true }).click();
    }
    return page.getByRole("dialog", { name: replace ? "Replace agent" : "Add terminal" });
  }

  for (const replace of [false, true]) {
    const action = replace ? "terminal.replace_agent" : "setup.launch_assignment";
    await publish(original);
    if (replace) await page.getByRole("button", { name: "Agent", exact: true }).click();
    let dialog = await reopen(replace);
    await dialog.getByLabel("Launch preset").selectOption({ label: "Reviewed agent · Saved" });
    const updated = { ...original, name: "Changed terminal", role: "service", argv: ["node", "serve"] };
    await publish(updated);
    await dialog.getByRole("button", { name: "Start terminal" }).click();
    await dialog.getByText("This saved assignment changed. Reopen the terminal dialog.").waitFor();
    assert.deepEqual(writes(action), []);
    await dialog.getByRole("button", { name: "Cancel" }).click();

    const reviewed = replace ? { ...updated, role: "agent" } : updated;
    await publish(reviewed);
    dialog = await reopen(replace);
    await dialog.getByLabel("Launch preset").selectOption({ label: "Changed terminal · Saved" });
    await dialog.getByRole("button", { name: "Start terminal" }).click();
    await dialog.waitFor({ state: "hidden" });
    if (replace) assert.deepEqual(writes(action).map(({ command }) => command), [reviewed.argv]);
    else {
      assert.deepEqual(writes(action).map(({ expected }) => expected), [reviewed]);
      assert.deepEqual(writes("terminal.spawn"), []);
    }
  }
});

test("saved Add terminal preserves an explicit shell and environment override", async (t) => {
  const saved = { id: "watcher", name: "API watcher", role: "service", argv: ["serve", "one two"] };
  const { page, calls } = await start(t, { ...userWorkspace, setup: [saved] });
  await page.getByRole("button", { name: "Add terminal", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Add terminal", exact: true });
  await dialog.getByLabel("Launch preset").selectOption("saved:" + saved.id);
  await dialog.getByText("Advanced launch options").click();
  await dialog.getByLabel("Shell path on daemon host").fill("/bin/sh");
  await dialog.getByLabel("Environment, NAME=value per line").fill("MODE=watch");
  await dialog.getByRole("button", { name: "Start terminal", exact: true }).click();
  await dialog.waitFor({ state: "hidden" });
  const writes = calls.filter(({ request }) => ["terminal.spawn", "setup.launch_assignment"].includes(request.action));
  assert.equal(writes.length, 1);
  const { action, role, command, shell, env } = writes[0].request;
  assert.deepEqual({ action, role, command, shell, env }, {
    action: "terminal.spawn", role: "service", command: saved.argv, shell: "/bin/sh", env: { MODE: "watch" },
  });
});

for (const scenario of ["manual refresh and unrelated results", "new definitions", "a reselected workspace"]) {
  test(`a stale automatic widget result preserves ${scenario}`, async (t) => {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    let reads = 0;
    const second = { ...userWorkspace, id: "77777777-7777-4777-8777-777777777777", name: "Other workspace", panes: [] };
    const { page, calls } = await start(t, userWorkspace, async (page, state) => {
      if (scenario === "a reselected workspace") state.workspaces = [userWorkspace, second];
      const definition = { sources: [], actions: [], rules: [], display: { elements: [] } };
      state.settings.document.widgets = [
        { id: "health", name: "Health", pinned: true, definition },
        { id: "quality", name: "Quality", pinned: true, definition },
      ];
      await page.route("**/api/v2/actions/widget.results", async (route) => {
        const sequence = ++reads;
        const response = await route.fetch();
        const body = await response.json();
        body.result.value.WidgetResults = body.result.value.WidgetResults.map(({ id, result }) => ({
          id,
          result: { ...result, label: sequence === 1 ? (id === "health" ? "Old health" : "Cached quality") : "Current automatic result" },
        }));
        if (sequence === 1) await held;
        await route.fulfill({ response, headers: { "x-fixture-read": String(sequence) }, json: body });
      });
    });
    await poll(() => reads === 1 && calls.some(({ request }) => request.action === "widget.results"));
    if (scenario === "a reselected workspace") {
      await page.getByTestId("workspace-" + second.id).click();
      await page.getByRole("heading", { name: second.name, exact: true }).waitFor();
      await page.getByTestId("workspace-" + fixture.workspace).click();
      await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
    }
    await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
    const settings = page.getByRole("dialog", { name: "Workspace settings" });
    await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
    const cards = settings.getByRole("region", { name: "Workspace widgets" }).getByRole("article");
    const health = cards.filter({ has: page.getByRole("heading", { name: "Health", exact: true }) });
    const fresh = scenario === "manual refresh and unrelated results" ? "Checks just refreshed" : "Current automatic result";
    if (scenario === "new definitions") {
      await health.getByRole("button", { name: "Edit widget" }).click();
      const editor = page.getByRole("dialog", { name: "Edit widget" });
      await editor.getByLabel("Widget name").fill("Build health");
      await editor.getByRole("button", { name: "Save widget" }).click();
      await settings.getByText("Widget saved.").waitFor();
      await settings.getByRole("button", { name: "Refresh widget list" }).click();
    } else if (scenario === "manual refresh and unrelated results") {
      await health.getByRole("button", { name: "Refresh result" }).click();
    }
    await settings.getByText(fresh, { exact: false }).first().waitFor();
    const delayed = page.waitForResponse((response) => response.headers()["x-fixture-read"] === "1");
    release();
    await afterBrowserReply(page, await delayed);
    const currentHealth = cards.filter({ has: page.getByRole("heading", { name: scenario === "new definitions" ? "Build health" : "Health", exact: true }) });
    assert.match(await currentHealth.textContent(), new RegExp(fresh));
    assert(!await settings.getByText("Old health", { exact: false }).count());
    const pinned = page.getByRole("region", { name: "Pinned widgets", includeHidden: true });
    assert.match(await pinned.textContent(), new RegExp(fresh));
    if (scenario === "manual refresh and unrelated results") {
      await settings.getByRole("group", { name: "Choose widget" })
        .getByRole("button", { name: "Quality", exact: true }).click();
      const quality = cards.filter({ has: page.getByRole("heading", { name: "Quality", exact: true }) });
      assert.match(await quality.textContent(), /Cached quality/);
    }
  });
}

for (const change of ["close", "change section"]) {
  test(`Save as template cannot open an editor after ${change === "close" ? "closing Settings" : "changing Settings section"}`, async (t) => {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    let pending = false;
    const { page } = await start(t, userWorkspace, async (page, state) => {
      state.settings.document.widgets = [{ id: "health", name: "Health", pinned: false, definition: {
        sources: [], rules: [], actions: [], display: { elements: [] },
      } }];
      await page.route("**/api/v2/actions/widget.template.list", async (route) => {
        const response = await route.fetch();
        pending = true;
        await held;
        await route.fulfill({ response, headers: { ...response.headers(), "x-fixture-held": "true" } });
      }, { times: 1 });
    });
    await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
    const settings = page.getByRole("dialog", { name: "Workspace settings" });
    await settings.getByRole("button", { name: "Custom widgets", exact: true }).click();
    await settings.getByRole("button", { name: "Save as template" }).click();
    await poll(() => pending);
    await settings.getByRole("button", { name: change === "close" ? "Close" : "Preferences", exact: true }).click();
    const late = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
    release();
    await afterBrowserReply(page, await late);
    assert(!await page.locator("#widget-editor").evaluate((node) => node.open));
    if (change !== "close") assert(await settings.isVisible());
  });
}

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
    "Edit widget", "Duplicate", "Pin to bar", "Move earlier", "Move later", "Remove widget",
  ]);
  const positions = await management.getByRole("button").evaluateAll((buttons) =>
    buttons.map((button) => {
      const { x, y } = button.getBoundingClientRect();
      return { x, y };
    }));
  for (let first = 0; first < positions.length; first += 3) {
    const [left, middle, right] = positions.slice(first, first + 3);
    assert(left.x < middle.x && middle.x < right.x);
    assert.equal(left.y, middle.y);
    assert.equal(middle.y, right.y);
  }
  assert(positions[0].y < positions[3].y);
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

test("Workspace Activity keeps keyboard focus on the same recorded output during refresh", async (t) => {
  const { page, state } = await start(t);
  const open = page.getByRole("button", { name: "Activity", exact: true });
  const activity = page.getByRole("dialog", { name: "Workspace activity" });
  await open.press("Enter");
  await activity.getByText("This workspace has no recorded activity.", { exact: true }).waitFor();
  const refresh = activity.getByRole("button", { name: "Check for new activity", exact: true });
  recordFixtureActivity(state, fixture.workspace, fixtureAgentOutput(fixture.pane, 12));
  await refresh.press("Enter");
  const output = activity.getByRole("button", { name: "View recorded output", exact: true });
  await output.waitFor();
  let release;
  let received = false;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  recordFixtureActivity(state, fixture.workspace, fixtureAgentOutput(fixture.pane, 13));
  recordFixtureActivity(state, fixture.workspace, { Ports: { bound: 4 } });
  await page.route("**/api/v2/actions/workspace.activity", async (route) => {
    const response = await route.fetch();
    received = true;
    await held;
    await route.fulfill({ response });
  }, { times: 1 });
  await refresh.press("Enter");
  await poll(() => received);
  for (let hop = 0; hop < 6 && !await output.evaluate((node) => document.activeElement === node); hop++) {
    await page.keyboard.press("Tab");
  }
  assert(await output.evaluate((node) => document.activeElement === node && node.matches(":focus-visible")));
  release();
  await activity.getByText(/Bound ports · 4/).waitFor();
  assert.equal(await output.count(), 2);
  assert(await output.nth(1).evaluate((node) => document.activeElement === node));
  await page.keyboard.press("Enter");
  await activity.waitFor({ state: "hidden" });
  assert.equal(await page.locator("#pane-id").textContent(), fixture.pane);
});

test("a workbench notice leaves the short Agent Board draft actions visible", async (t) => {
  const { page } = await start(t, userWorkspace, async (page, state) => {
    state.board.orchestrator = "worker";
    state.board.participants = [{ name: "worker", pane: fixture.pane, online: true }];
    await page.addInitScript(() => {
      Object.defineProperty(navigator, "clipboard", {
        value: { readText: () => Promise.reject(new DOMException("Permission denied", "NotAllowedError")) },
      });
    });
  }, { hasTouch: true });
  await page.setViewportSize({ width: 320, height: 262 });
  await page.getByRole("button", { name: "Terminal actions", exact: true }).tap();
  const menu = page.getByRole("dialog", { name: "Terminal actions", exact: true });
  await menu.getByRole("button", { name: "Paste from clipboard", exact: true }).tap();
  const notice = page.getByTestId("workbench-status");
  await notice.getByText(/^Clipboard access was denied/).waitFor();
  await page.getByRole("button", { name: "Agent Board", exact: true }).tap();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Propose task", exact: true }).tap();
  const draft = board.getByRole("region", { name: "Propose task", exact: true });
  const submit = draft.getByRole("button", { name: "Propose task", exact: true });
  await submit.waitFor();
  const footer = await draft.locator(".board-operation-footer").boundingBox();
  const noticeBox = await notice.boundingBox();
  assert(noticeBox.y + noticeBox.height <= footer.y, "the notice leaves both draft actions visible");
  await draft.getByRole("button", { name: "Back", exact: true }).tap();
  await draft.waitFor({ state: "hidden" });
});

test("Workspace Activity restores focus when the recorded terminal is removed", async (t) => {
  const { page, state } = await start(t);
  await page.getByRole("button", { name: "Activity", exact: true }).press("Enter");
  const activity = page.getByRole("dialog", { name: "Workspace activity" });
  await activity.getByText("This workspace has no recorded activity.", { exact: true }).waitFor();
  const refresh = activity.getByRole("button", { name: "Check for new activity", exact: true });
  recordFixtureActivity(state, fixture.workspace, fixtureAgentOutput());
  await refresh.press("Enter");
  const output = activity.getByRole("button", { name: "View recorded output", exact: true });
  await output.focus();
  state.workspace = { ...state.workspace, panes: state.workspace.panes.filter(({ id }) => id !== fixture.pane) };
  await page.evaluate(() => refreshWorkspace(true));
  await output.waitFor({ state: "hidden" });
  const history = activity.getByRole("list", { name: "Activity history" });
  assert(await history.evaluate((node) => document.activeElement === node && node.tabIndex === 0));
  await history.getByText(/Agent output · Row 13/).waitFor();
  state.activity.set(fixture.workspace, []);
  let release;
  let received = false;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  await page.route("**/api/v2/actions/workspace.activity", async (route) => {
    const response = await route.fetch();
    received = true;
    await held;
    await route.fulfill({ response });
  }, { times: 1 });
  await refresh.press("Enter");
  await poll(() => received);
  await history.focus();
  release();
  await activity.getByText(/Earlier activity is no longer available/).waitFor();
  assert(await refresh.evaluate((node) => document.activeElement === node));
  assert(!(await history.isVisible()));
});

test("compact Sharing opens with its heading and source in view", async (t) => {
  const { page } = await start(t, userWorkspace, undefined, { hasTouch: true });
  const opener = page.getByRole("button", { name: "Sharing", exact: true });
  const settings = page.getByRole("dialog", { name: "Workspace settings", exact: true });
  const heading = settings.getByRole("heading", { name: "Workspace sharing", exact: true });
  const source = settings.getByRole("radio", { name: "Local TOML file", exact: true });
  for (const height of [262, 720]) {
    await page.setViewportSize({ width: 320, height });
    await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
    await opener.tap();
    assert(await heading.evaluate((node) => {
      const dialog = node.closest("dialog");
      const header = dialog.querySelector(":scope > header");
      const bounds = node.getBoundingClientRect();
      return document.activeElement === node && bounds.top >= header.getBoundingClientRect().bottom &&
        bounds.bottom <= dialog.getBoundingClientRect().bottom;
    }), "Sharing opens with its focused heading inside the dialog at " + height + "px");
    assert(await source.evaluate((node) => {
      const rect = node.getBoundingClientRect();
      const target = document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2);
      return node === target;
    }), "the import source is usable without scrolling");
    await page.keyboard.press("Escape");
    await settings.waitFor({ state: "hidden" });
  }
});

test("browser Preferences accepts an exact terminal font size and keeps the slider usable", async (t) => {
  const { page } = await start(t, userWorkspace, undefined, { hasTouch: true });
  await page.setViewportSize({ width: 320, height: 262 });
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  const openPreferences = async () => {
    await page.getByRole("button", { name: "Workspace settings", exact: true }).press("Enter");
    await settings.getByRole("button", { name: "Preferences", exact: true }).press("Enter");
  };
  const exact = settings.getByRole("spinbutton", { name: "Exact terminal font size" });
  const slider = settings.getByRole("slider", { name: "Terminal font size" });
  const fontSize = () => page.evaluate(() => getComputedStyle(document.getElementById("terminal-measure")).fontSize);
  await openPreferences();
  assert.equal(await exact.count(), 1);
  await exact.fill("16.25");
  await exact.press("Enter");
  assert.equal(await fontSize(), "16.25px");
  assert.equal(await exact.inputValue(), "16.25");
  assert(await exact.evaluate((input) => input === document.activeElement));
  await exact.fill("35");
  await exact.press("Enter");
  assert.equal(await fontSize(), "16.25px");
  assert(await exact.evaluate((input) => input.validity.rangeOverflow));
  await page.reload();
  await openPreferences();
  assert.equal(await exact.inputValue(), "16.25");
  assert.equal(await fontSize(), "16.25px");
  await slider.press("End");
  assert.equal(await exact.inputValue(), "32");
  assert.equal(await fontSize(), "32px");
});

test("browser Preferences offers the desktop theme palettes and keeps the standard theme switch", async (t) => {
  const { page } = await start(t);
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).press("Enter");
  await settings.getByRole("button", { name: "Preferences", exact: true }).press("Enter");
  const theme = settings.getByRole("combobox", { name: "Theme", exact: true });
  const appearance = () => page.evaluate(() => {
    const css = getComputedStyle(document.documentElement);
    return [css.colorScheme, css.getPropertyValue("--base").trim(), css.getPropertyValue("--ansi-1").trim()];
  });
  const cases = [
    ["catppuccin-mocha", "dark", "#11111b", "#f38ba8"],
    ["tokyo-night", "dark", "#16161e", "#f7768e"],
    ["gruvbox-dark", "dark", "#1d2021", "#cc241d"],
    ["solarized-light", "light", "#e6dfcb", "#dc322f"],
  ];
  for (const [name, ...colors] of cases) {
    assert.equal(await theme.locator('option[value="' + name + '"]').count(), 1);
    await theme.selectOption(name);
    assert.deepEqual(await appearance(), colors);
    assert(await page.locator(".rail").evaluate((rail) => {
      const css = getComputedStyle(rail);
      return css.getPropertyValue("--workspace-selection") === css.getPropertyValue("--tint");
    }));
  }
  await page.emulateMedia({ colorScheme: "dark" });
  await page.reload();
  await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
  assert.deepEqual(await appearance(), cases.at(-1).slice(1));
  await page.getByRole("button", { name: "Switch to dark theme", exact: true }).press("Enter");
  assert.deepEqual(await appearance(), ["dark", "#08090b", "#f48e86"]);
});

test("keyboard activation keeps a Settings navigation button visible on a short screen", async (t) => {
  const { page } = await start(t, userWorkspace, undefined, { hasTouch: true });
  await page.setViewportSize({ width: 320, height: 262 });
  await page.getByRole("button", { name: "Workspace settings", exact: true }).press("Enter");
  const dialog = page.getByRole("dialog", { name: "Workspace settings", exact: true });
  await dialog.getByLabel("Workspace name", { exact: true }).waitFor();
  const rail = dialog.getByRole("navigation", { name: "Settings sections", exact: true });
  const button = rail.getByRole("button", { name: "Templates", exact: true });
  await rail.getByRole("button", { name: "Workspace", exact: true }).press("Tab");
  for (let hop = 0; hop < 14 && !await button.evaluate((node) => document.activeElement === node); hop++) {
    await page.keyboard.press("Tab");
  }
  const visibleFocus = () => button.evaluate((node) => {
    const settings = node.closest("dialog");
    const header = settings.querySelector(":scope > header");
    const bounds = node.getBoundingClientRect();
    const hit = document.elementFromPoint(bounds.left + bounds.width / 2, bounds.top + bounds.height / 2);
    return node === document.activeElement && node.matches(":focus-visible") && node.contains(hit) &&
      bounds.top >= header.getBoundingClientRect().bottom && bounds.bottom <= settings.getBoundingClientRect().bottom;
  });
  assert(await visibleFocus());
  await page.keyboard.press("Enter");
  assert.equal(await button.getAttribute("aria-current"), "true");
  assert(await visibleFocus(), "the active Settings destination and its focus underline stay visible");
});
