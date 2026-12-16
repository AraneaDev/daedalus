import { parseWorkbenchJson, stringifyWorkbenchJson } from "./workbench-json.js";

const knownReads = new Set([
  "automation.saved", "automation.status", "recovery.list", "workspace.list", "workspace.state", "workspace.inspect", "workspace.recent", "session.inspect",
  "client.sessions.list", "client.request.status",
  "worktree.list", "setup.inspect",
  "terminal.records",
  "terminal.task_trees", "terminal.tasks", "terminal.snapshot", "terminal.updates", "terminal.scrollback", "terminal.scrollback_at", "terminal.search",
  "terminal.failure_trace", "terminal.preview_image", "files.list", "files.preview", "changes.list", "changes.diff",
  "settings.get", "widget.preview", "widget.results", "widget.template.list", "widget.template.decode", "widget.template.encode",
  "sharing.preview_import", "sharing.resolve_import", "sharing.export", "sharing.preview_creation", "sharing.repo_status",
  "agent.list", "agent.board", "agent.inbox", "agent.peek_inbox", "agent.timeline", "agent.plan.get", "workspace.activity", "team.worktrees", "team.shapes",
]);

// Requests to the daemon. `reconcile(epoch, connection)` reads the daemon back after an
// unconfirmed action and resolves true when replaying the same request ID is safe.
export function createTransport({ session, sessionId, reconcile }) {
  let connectionGeneration = 0;

  function captureConnection() {
    return connectionGeneration;
  }

  function connectionReplyIsCurrent(connection, epoch) {
    return !epoch || connection === connectionGeneration || epoch === session.daemonEpoch;
  }

  function observeConnectionEpoch(connection, epoch) {
    if (!connectionReplyIsCurrent(connection, epoch)) return false;
    if (epoch && epoch !== session.daemonEpoch) {
      session.observeDaemonEpoch(epoch);
      connectionGeneration++;
      document.dispatchEvent(new Event("workbench:connection"));
    }
    return true;
  }

  async function request(path, payload, mutates = false) {
    if (!session.token) throw new Error("Open the workbench link printed by the daemon to connect.");
    const headers = { Authorization: "Bearer " + session.token };
    const readTimeout = path.startsWith("/api/v2/actions/changes.") ? 30000 : 6000;
    const options = { headers, signal: AbortSignal.timeout(mutates ? 120000 : readTimeout) };
    const workbenchData = /^\/api\/v2\/actions\/(?:terminal\.(?:save_)?(?:tasks|task_trees)$|settings\.|widget\.|sharing\.|workspace\.inspect$)/.test(path);
    if (payload) {
      options.method = "POST";
      headers["Content-Type"] = "application/json";
      options.body = workbenchData ? stringifyWorkbenchJson(payload) : JSON.stringify(payload);
      if (new TextEncoder().encode(options.body).length > 2 * 1024 * 1024) {
        throw new Error("This action exceeds the daemon’s 2 MiB request limit.");
      }
    }
    let response;
    try {
      response = await fetch(path, options);
    } catch {
      const error = new Error(mutates
        ? "The daemon did not confirm the action. Refresh to see whether it took effect."
        : "Cannot reach the daemon. Check that it is running, then refresh.");
      error.unconfirmed = mutates;
      throw error;
    }
    const readBody = workbenchData ? response.text().then(parseWorkbenchJson) : response.json();
    const body = await readBody.catch(() => null);
    if (!response.ok || !body) {
      const error = new Error(body?.error?.message || "Unexpected response. Refresh and try again.");
      error.code = body?.error?.code;
      error.unconfirmed = mutates && (!body || [502, 504].includes(response.status));
      throw error;
    }
    return body;
  }

  async function execute(action, fields = {}, { replayUnconfirmed = true, includeEpoch = false } = {}) {
    const mutates = !knownReads.has(action);
    const path = "/api/v2/actions/" + action;
    const payload = { request_id: mutates ? crypto.randomUUID() : null, session_id: sessionId, request: { action, ...fields } };
    const epoch = session.daemonEpoch;
    const connection = captureConnection();
    let reply;
    try {
      reply = await request(path, payload, mutates);
    } catch (error) {
      if (!replayUnconfirmed || !error.unconfirmed || !epoch) throw error;
      // Reconcile through read endpoints before replaying the same request ID.
      // A daemon restart loses the original deduplication record.
      let reconciled;
      try {
        reconciled = await reconcile(epoch, connection);
      } catch {
        throw error;
      }
      if (!reconciled) throw error;
      reply = await request(path, payload, mutates);
    }
    const value = reply.result.value;
    if (includeEpoch) return { value, epoch: reply.cursor?.epoch };
    if (!observeConnectionEpoch(connection, reply.cursor?.epoch)) {
      const error = new Error("The daemon connection changed. Refresh and try again.");
      error.unconfirmed = mutates;
      throw error;
    }
    return value;
  }

  function rpc(result, key) {
    if (result && Object.hasOwn(result, key)) return result[key];
    throw new Error("Unexpected response. Refresh and try again.");
  }

  const actionRpc = async (action, fields, key) => rpc(await execute(action, fields), key);

  return { actionRpc, captureConnection, connectionReplyIsCurrent, execute, observeConnectionEpoch, request, rpc };
}
