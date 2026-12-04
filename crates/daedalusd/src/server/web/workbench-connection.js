import { storageGet, storageSet } from "./workbench-ui.js";

const suppliedToken = location.hash.slice(1);
let token = storageGet(sessionStorage, "daedalus.web-token");
if (/^[0-9a-f]{32}$/.test(suppliedToken)) {
  token = suppliedToken;
  storageSet(sessionStorage, "daedalus.web-token", token);
  history.replaceState(null, "", location.pathname + location.search);
}

const sessionId = crypto.randomUUID();

let daemonEpoch = null;
let connectionGeneration = 0;
let connectionCallbacks;

function startConnection(callbacks) {
  connectionCallbacks = callbacks;
}

function captureConnection() {
  return connectionGeneration;
}

function connectionReplyIsCurrent(connection, epoch) {
  return !epoch || connection === connectionGeneration || epoch === daemonEpoch;
}

function observeConnectionEpoch(connection, epoch) {
  if (!connectionReplyIsCurrent(connection, epoch)) return false;
  if (epoch && epoch !== daemonEpoch) {
    const previousEpoch = daemonEpoch;
    daemonEpoch = epoch;
    connectionGeneration++;
    if (previousEpoch) connectionCallbacks.onReconnect();
  }
  return true;
}

const knownReads = new Set([
  "workspace.list", "workspace.state", "workspace.inspect", "workspace.recent", "session.inspect",
  "worktree.list", "setup.inspect",
  "terminal.snapshot", "terminal.updates", "terminal.scrollback", "terminal.scrollback_at", "terminal.search",
  "terminal.failure_trace", "terminal.preview_image",
  "settings.get", "widget.preview", "widget.results", "widget.template.list", "widget.template.decode", "widget.template.encode",
  "sharing.preview_import", "sharing.resolve_import", "sharing.export", "sharing.preview_creation", "sharing.repo_status",
  "agent.list", "agent.board", "agent.inbox", "agent.timeline", "agent.plan.get", "workspace.activity",
]);

const workbenchJsonStrings = /"(?:[^"\\]|\\[\s\S])*"/g;
const workbenchJsonTokens = /"(?:[^"\\]|\\[\s\S])*"|-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?/g;

// Preserve integer tokens that Number cannot represent. Temporary marker strings
// are checked against the document so literal user strings keep their own type.
function parseWorkbenchJson(source) {
  const parsed = JSON.parse(source);
  if (!/\d{16}/.test(source)) return parsed;
  for (;;) {
    const marker = "\0" + crypto.randomUUID() + ":";
    let converted = false;
    let collision = false;
    const json = source.replace(workbenchJsonTokens, (token) => {
      if (token[0] === '"') {
        if (token.includes("\\") && JSON.parse(token).startsWith(marker)) collision = true;
      } else if (/^-?\d+$/.test(token) && !Number.isSafeInteger(Number(token))) {
        converted = true;
        return JSON.stringify(marker + token);
      }
      return token;
    });
    if (!converted) return parsed;
    if (!collision) return JSON.parse(json, (_, value) =>
      typeof value === "string" && value.startsWith(marker) ? BigInt(value.slice(marker.length)) : value);
  }
}

function stringifyWorkbenchJson(value, space) {
  for (;;) {
    const marker = "\0" + crypto.randomUUID() + ":";
    let converted = false;
    let collision = false;
    const json = JSON.stringify(value, (key, item) => {
      if (key.startsWith(marker) || (typeof item === "string" && item.startsWith(marker))) collision = true;
      if (typeof item !== "bigint") return item;
      converted = true;
      return marker + item;
    }, space);
    if (!converted) return json;
    if (!collision) {
      const prefix = JSON.stringify(marker).slice(0, -1);
      return json.replace(workbenchJsonStrings, (token) => token.startsWith(prefix) ? token.slice(prefix.length, -1) : token);
    }
  }
}

async function request(path, payload, mutates = false) {
  if (!token) throw new Error("Open the workbench link printed by the daemon to connect.");
  const headers = { Authorization: "Bearer " + token };
  const options = { headers, signal: AbortSignal.timeout(mutates ? 120000 : 6000) };
  const workbenchData = /^\/api\/v2\/actions\/(?:settings\.|widget\.|sharing\.|workspace\.inspect$)/.test(path);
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
  const epoch = daemonEpoch;
  const connection = captureConnection();
  let reply;
  try {
    reply = await request(path, payload, mutates);
  } catch (error) {
    if (!replayUnconfirmed || !error.unconfirmed || !epoch) throw error;
    // Reconcile through read endpoints before replaying the same request ID.
    // A daemon restart loses the original deduplication record.
    try {
      const page = await connectionCallbacks.refreshEvents();
      if (page.cursor.epoch !== epoch || !connectionReplyIsCurrent(connection, epoch)) throw error;
      if (!await connectionCallbacks.reconcileWorkspace(epoch) || !connectionReplyIsCurrent(connection, epoch)) throw error;
    } catch {
      throw error;
    }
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

export {
  actionRpc, captureConnection, connectionReplyIsCurrent, daemonEpoch, execute, observeConnectionEpoch, parseWorkbenchJson,
  request, rpc, sessionId, startConnection, stringifyWorkbenchJson, token,
};
