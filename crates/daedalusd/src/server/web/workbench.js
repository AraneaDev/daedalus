"use strict";

const byId = (id) => document.getElementById(id);
const workspaceList = byId("workspaces");
const terminalList = byId("terminals");
const terminalArea = byId("terminal-area");
const output = byId("screen");
const status = byId("status");
const searchResult = byId("search-result");
const commands = byId("commands");
const commandQuery = byId("command-query");
const commandResults = byId("command-results");
const confirmation = byId("confirm-close");
const workspaceForm = byId("create-workspace");
const provision = byId("provision");
const closeButton = byId("submit-close");
const themeButton = byId("theme");

function storageGet(storage, key) {
  try { return storage.getItem(key); } catch { return null; }
}

function storageSet(storage, key, value) {
  try { storage.setItem(key, value); } catch { /* The current view remains usable. */ }
}

const suppliedToken = location.hash.slice(1);
let token = storageGet(sessionStorage, "daedalus.web-token");
if (/^[0-9a-f]{32}$/.test(suppliedToken)) {
  token = suppliedToken;
  storageSet(sessionStorage, "daedalus.web-token", token);
  history.replaceState(null, "", location.pathname + location.search);
}

let workspaceId = new URLSearchParams(location.search).get("workspace");
let paneId = null;
let pendingClose = null;
let refreshing = false;
let refreshWaiters = [];
let viewGeneration = 0;
let searchGeneration = 0;
let workspaceSignature = null;
let paneSignature = null;
let previousMembership = null;
let eventCursor = 0;
let actionEvents = [];

function announce(message, isError = false) {
  if (status.textContent !== message) status.textContent = message;
  status.dataset.error = String(isError);
}

async function request(path, payload) {
  if (!token) throw new Error("Open the workbench link printed by the daemon to connect.");
  const headers = { Authorization: "Bearer " + token };
  const options = { headers, signal: AbortSignal.timeout(payload ? 120000 : 6000) };
  if (payload) {
    options.method = "POST";
    headers["Content-Type"] = "application/json";
    options.body = JSON.stringify(payload);
  }

  let response;
  try {
    response = await fetch(path, options);
  } catch {
    throw new Error(payload
      ? "The daemon did not confirm the action. Refresh to see whether it took effect."
      : "Cannot reach the daemon. Check that it is running, then refresh.");
  }
  const body = await response.json().catch(() => null);
  if (!response.ok || !body) throw new Error(body?.error?.message || "Unexpected response. Refresh and try again.");
  return body;
}

async function execute(action, fields) {
  const result = await request("/api/v1/actions/" + action, { action, ...fields });
  return result.result;
}

function updateUrl() {
  const url = new URL(location.href);
  if (workspaceId) url.searchParams.set("workspace", workspaceId);
  else url.searchParams.delete("workspace");
  history.replaceState(null, "", url);
}

function setPane(id) {
  if (paneId === id) return;
  paneId = id;
  searchGeneration += 1;
  output.textContent = "";
  searchResult.textContent = "";
  byId("terminal-input").value = "";
  byId("pane-id").textContent = id || "";
  terminalArea.hidden = !id;
  markCurrent(terminalList, id);
}

function chooseWorkspace(id) {
  if (workspaceId === id) return Promise.resolve();
  viewGeneration += 1;
  workspaceId = id;
  setPane(null);
  provision.hidden = true;
  byId("activity").hidden = true;
  previousMembership = null;
  markCurrent(workspaceList, id);
  updateUrl();
  return refresh();
}

function chooseTerminal(id) {
  if (paneId === id) return;
  viewGeneration += 1;
  setPane(id);
  void refresh();
}

function markCurrent(parent, active) {
  for (const button of parent.children) {
    if (button.dataset.id === active) button.setAttribute("aria-current", "true");
    else button.removeAttribute("aria-current");
  }
}

function renderButtons(parent, entries, select, active, prefix) {
  const signature = JSON.stringify(entries);
  const previous = prefix === "workspace" ? workspaceSignature : paneSignature;
  if (signature !== previous) {
    parent.replaceChildren();
    for (const [id, label] of entries) {
      const button = document.createElement("button");
      button.type = "button";
      button.textContent = label;
      button.dataset.id = id;
      button.dataset.testid = prefix + "-" + id;
      button.addEventListener("click", () => select(id));
      parent.append(button);
    }
    if (prefix === "workspace") workspaceSignature = signature;
    else paneSignature = signature;
  }
  markCurrent(parent, active);
}

async function refreshActivity(activeWorkspace) {
  try {
    const page = await request("/api/v1/events?after=" + eventCursor);
    eventCursor = page.cursor;
    actionEvents = [...(page.gap ? [] : actionEvents), ...page.events].slice(-256);
  } catch {
    return;
  }
  if (workspaceId !== activeWorkspace) return;

  const items = actionEvents.filter((event) => event.workspace_id === activeWorkspace).slice(-6).reverse();
  const list = byId("events");
  byId("activity").hidden = items.length === 0;
  const key = items.map((event) => event.cursor).join(",");
  if (key === list.dataset.cursor) return;
  list.dataset.cursor = key;
  list.replaceChildren();
  const labels = {
    "terminal.close": "Closed terminal",
    "terminal.input": "Sent terminal input",
    "workspace.create_and_provision": "Created workspace",
    "workspace.provision": "Started default terminals",
  };
  const origins = {
    daemon_rpc: "Daemon RPC",
    desktop_declared: "Desktop (declared)",
    cli_declared: "CLI (declared)",
    http: "HTTP",
  };
  for (const event of items) {
    const item = document.createElement("li");
    item.textContent = (labels[event.action] || event.action) + " · " + (origins[event.origin] || "Unknown");
    list.append(item);
  }
}

async function refresh() {
  if (refreshing) return new Promise((resolve) => refreshWaiters.push(resolve));
  refreshing = true;
  const generation = viewGeneration;
  try {
    const { workspaces } = await request("/api/v1/workspaces");
    if (viewGeneration !== generation) return;
    if (!workspaces.some(([id]) => id === workspaceId)) {
      workspaceId = workspaces[0]?.[0] ?? null;
      setPane(null);
      previousMembership = null;
      updateUrl();
    }
    renderButtons(workspaceList, workspaces, chooseWorkspace, workspaceId, "workspace");
    if (!workspaceId) {
      byId("workspace-name").textContent = "Workbench";
      byId("workspace-path").textContent = "";
      terminalArea.hidden = true;
      provision.hidden = true;
      byId("activity").hidden = true;
      announce("No open workspaces. Create a workspace to get started.");
      return;
    }

    const activeWorkspace = workspaceId;
    const { result: workspace } = await request("/api/v1/workspaces/" + activeWorkspace + "/state");
    if (viewGeneration !== generation) return;
    byId("workspace-name").textContent = workspace.name;
    byId("workspace-path").textContent = workspace.root_dir;
    provision.hidden = !workspace.provision_pending;
    if (!workspace.pane_ids.includes(paneId)) setPane(workspace.pane_ids[0] ?? null);
    const membership = workspace.pane_ids.join(",");
    if (previousMembership !== null && previousMembership !== membership) {
      announce("Terminal list was updated by the daemon.");
    } else if (previousMembership === null || status.dataset.error === "true") {
      announce("Connected to the daemon.");
    }
    previousMembership = membership;
    if (!paneId) {
      announce("This workspace has no open terminals.");
      await refreshActivity(activeWorkspace);
      return;
    }

    renderButtons(terminalList, workspace.pane_ids.map((id, i) => [id, "Terminal " + (i + 1)]),
      chooseTerminal, paneId, "terminal");
    const activePane = paneId;
    const snapshot = await execute("terminal.snapshot", { pane_id: activePane });
    if (paneId === activePane) {
      const text = snapshot.rows.join("\n");
      if (output.textContent !== text) output.textContent = text;
    }
    await refreshActivity(activeWorkspace);
  } catch (error) {
    if (viewGeneration === generation) announce(error.message, true);
  } finally {
    workspaceList.setAttribute("aria-busy", "false");
    refreshing = false;
    if (refreshWaiters.length) {
      const waiters = refreshWaiters;
      refreshWaiters = [];
      void refresh().then(() => waiters.forEach((resolve) => resolve()));
    }
  }
}

function askWorkspace() {
  byId("create-status").textContent = "";
  workspaceForm.showModal();
}

function options(agent, launchProjectCommands) {
  return { agent, cols: 120, rows: 40, launch_project_commands: launchProjectCommands };
}

function announceProvision(result, success) {
  const failed = result.outcomes.filter(({ state }) => state === "failed");
  const fallback = result.outcomes.filter(({ state }) => state === "started_fallback_shell");
  if (failed.length) announce("Could not start " + failed.map(({ role }) => role).join(", ") +
    ". Use Start default terminals to retry.", true);
  else if (fallback.length) announce(success + " Started shell fallback for " +
    fallback.map(({ role }) => role).join(", ") + ".");
  else announce(success);
}

byId("new-workspace").addEventListener("click", askWorkspace);
byId("cancel-create").addEventListener("click", () => workspaceForm.close());
byId("workspace-form").addEventListener("submit", async (event) => {
  event.preventDefault();
  const submit = byId("submit-create");
  if (submit.disabled) return;
  const agent = byId("new-agent").value;
  const launchProjectCommands = byId("launch-project-commands").checked;
  const name = byId("new-name");
  const directory = byId("new-directory");
  submit.disabled = true;
  byId("create-status").textContent = "";
  try {
    const result = await execute("workspace.create_and_provision", {
      name: name.value,
      root_dir: directory.value,
      options: options(agent, launchProjectCommands),
    });
    storageSet(sessionStorage, "daedalus.agent." + result.workspace_id, agent);
    storageSet(sessionStorage, "daedalus.project-commands." + result.workspace_id, String(launchProjectCommands));
    byId("launch-project-commands").checked = false;
    name.value = "";
    directory.value = "";
    workspaceForm.close();
    await chooseWorkspace(result.workspace_id);
    if (workspaceId === result.workspace_id) announceProvision(result, "Workspace created.");
  } catch (error) {
    byId("create-status").textContent = error.message;
  } finally {
    submit.disabled = false;
  }
});

provision.addEventListener("click", async () => {
  const target = workspaceId;
  if (!target || provision.disabled) return;
  provision.disabled = true;
  const agent = storageGet(sessionStorage, "daedalus.agent." + target) || "shell";
  const launchProjectCommands = storageGet(sessionStorage, "daedalus.project-commands." + target) === "true";
  try {
    const result = await execute("workspace.provision", { workspace_id: target, options: options(agent, launchProjectCommands) });
    if (workspaceId === target) {
      await refresh();
      announceProvision(result, "Default terminal setup complete.");
    }
  } catch (error) {
    announce(error.message, true);
  } finally {
    provision.disabled = false;
  }
});

byId("search-form").addEventListener("submit", async (event) => {
  event.preventDefault();
  const activePane = paneId;
  if (!activePane) return;
  const search = ++searchGeneration;
  searchResult.textContent = "Searching…";
  try {
    const result = await execute("terminal.search", {
      pane_id: activePane,
      query: byId("search").value,
      case_sensitive: byId("case-sensitive").checked,
    });
    if (searchGeneration !== search) return;
    const count = result.matches.length;
    const rows = result.matches.slice(0, 5).map(({ abs_row }) => abs_row + 1);
    searchResult.textContent = count ? count + (count === 1 ? " match · row " : " matches · rows ") + rows.join(", ") : "No matching terminal text.";
  } catch (error) {
    if (searchGeneration === search) searchResult.textContent = error.message;
  }
});

byId("terminal-input-form").addEventListener("submit", async (event) => {
  event.preventDefault();
  const target = paneId;
  const input = byId("terminal-input");
  const submit = byId("submit-input");
  if (!target || submit.disabled) return;
  const text = input.value;
  submit.disabled = true;
  try {
    await execute("terminal.input", { pane_id: target, text, submit: true });
    if (paneId === target && input.value === text) input.value = "";
    await refresh();
  } catch (error) {
    announce(error.message, true);
  } finally {
    submit.disabled = false;
  }
});

function askClose() {
  if (!paneId) return;
  pendingClose = paneId;
  confirmation.showModal();
}

byId("close-pane").addEventListener("click", askClose);
byId("cancel-close").addEventListener("click", () => confirmation.close());
closeButton.addEventListener("click", async () => {
  if (!pendingClose) return;
  const target = pendingClose;
  pendingClose = null;
  closeButton.disabled = true;
  confirmation.close();
  try {
    await execute("terminal.close", { pane_id: target });
    previousMembership = null;
    await refresh();
    if (terminalArea.hidden) byId("refresh").focus();
    else terminalList.querySelector('[aria-current="true"]')?.focus();
    announce("Terminal closed from this browser.");
  } catch (error) {
    announce(error.message, true);
  } finally {
    closeButton.disabled = false;
  }
});

function setTheme(theme) {
  document.documentElement.dataset.theme = theme;
  themeButton.textContent = theme === "light" ? "Dark theme" : "Light theme";
  storageSet(localStorage, "daedalus.theme", theme);
}

setTheme(storageGet(localStorage, "daedalus.theme") || (matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark"));
const toggleTheme = () => setTheme(document.documentElement.dataset.theme === "light" ? "dark" : "light");
themeButton.addEventListener("click", toggleTheme);
byId("refresh").addEventListener("click", () => { void refresh(); });

function renderCommands() {
  const query = commandQuery.value.toLowerCase().trim();
  const items = [
    ["New workspace", askWorkspace, true],
    ["Refresh workspace", () => { void refresh(); }, true],
    ["Change theme", toggleTheme, true],
    ["Find terminal text", () => byId("search").focus(), Boolean(paneId)],
    ["Send terminal input", () => byId("terminal-input").focus(), Boolean(paneId)],
    ["Close terminal", askClose, Boolean(paneId)],
  ];
  commandResults.replaceChildren();
  for (const [label, run, available] of items) {
    if (!available || !label.toLowerCase().includes(query)) continue;
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = label;
    button.dataset.testid = "command-" + label.toLowerCase().replaceAll(" ", "-");
    button.addEventListener("click", () => { commands.close(); run(); });
    commandResults.append(button);
  }
  if (!commandResults.children.length) commandResults.textContent = "No matching commands.";
}

function toggleCommands() {
  if (commands.open) {
    commands.close();
    return;
  }
  if (confirmation.open || workspaceForm.open) return;
  commandQuery.value = "";
  renderCommands();
  commands.showModal();
}

byId("open-commands").addEventListener("click", toggleCommands);
byId("dismiss-commands").addEventListener("click", () => commands.close());
commandQuery.addEventListener("input", renderCommands);
commands.addEventListener("keydown", (event) => {
  const results = [...commandResults.querySelectorAll("button")];
  if (!results.length) return;
  const index = results.indexOf(document.activeElement);
  if (event.key === "ArrowDown" || event.key === "ArrowUp") {
    event.preventDefault();
    const direction = event.key === "ArrowDown" ? 1 : -1;
    const next = index === -1 ? (direction === 1 ? 0 : results.length - 1) :
      (index + direction + results.length) % results.length;
    results[next].focus();
  } else if (event.key === "Enter" && document.activeElement === commandQuery) {
    event.preventDefault();
    results[0].click();
  }
});
document.addEventListener("keydown", (event) => {
  if (event.key.toLowerCase() === "k" && (event.ctrlKey || event.metaKey) && !event.altKey && !event.shiftKey) {
    event.preventDefault();
    if (!event.repeat) toggleCommands();
  }
});
document.addEventListener("visibilitychange", () => { if (!document.hidden) void refresh(); });
setInterval(() => { if (!document.hidden && !refreshing) void refresh(); }, 1750);
void refresh();
