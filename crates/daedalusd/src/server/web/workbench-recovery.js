import { button, byId, element, on } from "./workbench-ui.js";
import {
  captureConnection, execute, paneSummary, refreshWorkspace, request, roleLabels, rpc, session,
  setPane, showDialog, showTerminalSurface, swapDialog, terminalSize,
} from "./workbench.js";

const dialog = byId("recovery");
const status = byId("recovery-status");
const content = byId("recovery-content");
let visit;

function current(view) {
  return dialog.open && visit === view && view.connection === captureConnection() &&
    view.generation === session.workspaceGeneration && view.workspace === session.workspaceId &&
    view.workspace === session.activeWorkspace?.id;
}

function forget() {
  visit = null;
  content.replaceChildren();
  status.textContent = "";
  byId("recovery-workspace").textContent = "";
}

on("recovery", "close", () => { if (!dialog.open) forget(); });
for (const event of ["workbench:connection", "workbench:workspace-pending", "workbench:workspace"]) {
  document.addEventListener(event, () => {
    if (visit && !current(visit)) {
      forget();
      dialog.close();
    }
  });
}

function actions(...buttons) {
  const row = element("div");
  row.className = "dialog-actions";
  row.append(...buttons);
  return row;
}

function choice(view, label, action, fields, warning) {
  const control = button(label, () => {
    if (!current(view) || !content.contains(control)) return;
    view.cancelPrompt?.();
    view.cancelPrompt = () => {
      prompt.replaceWith(control);
      view.cancelPrompt = null;
    };
    const cancel = button("Cancel", () => {
      if (!content.contains(cancel)) return;
      view.cancelPrompt();
      control.focus();
    });
    const confirm = button("Confirm", () => {
      if (content.contains(confirm)) void update(view, action, fields);
    }, action);
    const prompt = element("div");
    prompt.append(element("p", warning), actions(cancel, confirm));
    control.replaceWith(prompt);
    cancel.focus();
  }, action);
  return control;
}

function offer(view, entry, retains) {
  const section = element("section");
  const role = roleLabels[entry.role];
  const label = entry.name && entry.name !== role ? entry.name + " · " + role : role;
  const heading = element("h3", label + " · " + entry.pane_id.slice(0, 8));
  heading.title = entry.pane_id;
  section.setAttribute("aria-label", heading.textContent + " · " + entry.cwd);
  section.append(heading, element("p", entry.cwd));
  if (!entry.available) section.append(element("p", "Directory unavailable. Restore the directory and refresh to open this terminal."));
  if (entry.resume) section.append(element("p", entry.resume));
  if (entry.history) {
    const details = element("details");
    const text = element("pre", entry.history.trimEnd());
    text.tabIndex = 0;
    details.append(element("summary", "Saved history (read-only)"), text);
    section.append(details);
  }
  const pane_id = entry.pane_id;
  const controls = [];
  if (entry.available && view.supports.has("recovery.open")) {
    const history = retains ? "Previous output stays read-only." : "Opening erases saved history.";
    controls.push(choice(view, "Open fresh shell", "recovery.open", { pane_id, resume: false },
      "Open a fresh shell in " + entry.cwd + "? Previous commands and agents stay stopped." +
      (entry.history ? " " + history : "")));
    if (entry.resume) controls.push(choice(view, "Resume session", "recovery.open", { pane_id, resume: true },
      "Resume " + entry.resume + " in " + entry.cwd + "? Check the signed-in account." + (entry.history ? " " + history : "")));
  }
  if (view.supports.has("recovery.discard")) {
    controls.push(choice(view, "Discard", "recovery.discard", { pane_id }, "Discard this terminal and its saved history?"));
  }
  section.append(actions(...controls));
  return section;
}

function groupControls(view, state) {
  const { entries, tasks } = state;
  if (!tasks || !view.supports.has("recovery.group")) return [];
  const offers = new Map(entries.map((entry) => [entry.pane_id, entry]));
  const controls = [];
  for (const tab of tasks.tabs) {
    const selected = tab.panes.filter((id) => offers.has(id));
    if (!selected.length) continue;
    const review = button("Review task · " + tab.name, () => {
      if (!current(view) || !content.contains(review)) return;
      const cancel = button("Cancel", () => {
        if (!current(view) || !content.contains(cancel)) return;
        render(view, state);
        status.focus();
      });
      const confirm = button("Open task shells", () => {
        if (content.contains(confirm)) void update(view, "recovery.group", { selected });
      }, "recovery.group");
      view.cancelPrompt = null;
      content.replaceChildren(cancel, element("h3", tab.name));
      for (const id of selected) {
        const entry = offers.get(id);
        const label = [tasks.names[id], roleLabels[entry.role], entry.name, id.slice(0, 8),
          entry.cwd, tasks.parked.includes(id) && "Stays parked", !entry.available && "Directory unavailable"];
        content.append(element("p", label.filter(Boolean).join(" · ")));
      }
      content.append(element("p", "Fresh shells only. No tasks or agents will start."), element("p", state.reopened ?
        "Previous output stays read-only. Review each result before retrying." :
        "Opening a shell erases its saved history. Review each result before retrying."), confirm);
      cancel.focus();
    });
    controls.push(review);
  }
  return controls;
}

function render(view, state) {
  const { history_enabled, entries } = state;
  const recording = history_enabled ? "on" : "off";
  const controls = [button("Refresh", () => update(view), "recovery.list")];
  if (view.supports.has("recovery.history")) {
    controls.push(choice(view, history_enabled ? "Stop recording" : "Record history", "recovery.history",
      { enabled: !history_enabled }, history_enabled ? "Stop recording and remove saved history for this workspace?" :
        "Save terminal output on this daemon? It may include secrets. Anyone with workspace access may see it."));
  }
  if (view.supports.has("recovery.clear")) {
    controls.push(choice(view, "Clear history", "recovery.clear", {},
      "Remove saved history for this workspace? Already-open terminals will stop recording until relaunched."));
  }
  content.replaceChildren(element("p", "History recording is " + recording + ". Saved output may include secrets."),
    actions(...controls), element("p", entries.length ?
      "Opening a terminal uses its saved entry. Fresh shells start in the saved folder without running previous commands." :
      "No saved terminals."), ...groupControls(view, state), ...entries.map((entry) => offer(view, entry, state.reopened)));
  for (const [id, history] of Object.entries(state.reopened || {})) {
    const details = element("details");
    const text = element("pre", history);
    text.tabIndex = 0;
    const label = element("summary", "Previous output (read-only) · #" + id.slice(0, 8));
    label.title = id;
    details.append(label, text, element("hr"), element("p", "Terminal restarted"));
    content.append(details);
  }
}

// Fetch only on an explicit visit. Invalidate the entire displayed list before
// any write and read it again even if another viewer already used the offer.
async function update(view, action, fields) {
  if (!current(view) || view.pending) return;
  view.pending = true;
  view.cancelPrompt = null;
  content.replaceChildren();
  status.textContent = action ? "Updating recovery…" : "Loading recovery…";
  status.focus();
  const workspace_id = view.workspace;
  let outcome = "";
  let recovered;
  try {
    if (!view.supports) {
      const { actions } = await request("/api/v2/actions");
      if (!current(view)) return;
      view.supports = new Set(actions.filter(({ available }) => available !== false).map(({ id }) => id));
    }
    if (!view.supports.has("recovery.list")) throw new Error("This daemon does not support recovery.");
    if (action) {
      const group = action === "recovery.group";
      const open = action === "recovery.open" || group;
      try {
        const result = await execute(action, { workspace_id, ...fields, ...(open ? terminalSize() : {}) });
        if (!current(view)) return;
        if (open) {
          if (group) recovered = result;
          const pane = group ? null : rpc(result, "PaneSpawned");
          outcome = group ? result.map(({ pane_id, error }) =>
            "#" + pane_id.slice(0, 8) + " · " + (error || "Shell opened")).join("\n") : "Terminal opened.";
          await refreshWorkspace(true);
          if (!current(view)) return;
          if (pane && paneSummary(pane.id)) {
            showTerminalSurface();
            setPane(pane.id);
          }
        } else outcome = "Recovery updated.";
      } catch (error) {
        if (!current(view)) return;
        outcome = [outcome, error.message].filter(Boolean).join(" ");
      }
    }
    const state = await execute("recovery.list", { workspace_id });
    if (!current(view)) return;
    const visible = recovered?.find(({ pane }) => pane && paneSummary(pane.id) &&
      !state.tasks?.parked.includes(pane.id));
    if (visible) {
      showTerminalSurface();
      setPane(visible.pane.id);
    }
    render(view, state);
    status.textContent = outcome;
  } catch (error) {
    if (current(view)) status.textContent = [outcome, error.message].filter(Boolean).join(" ");
  } finally {
    view.pending = false;
  }
}

function openRecovery() {
  const workspace = session.activeWorkspace;
  if (!workspace || workspace.id !== session.workspaceId) return;
  if (byId("workspace-menu").open) swapDialog("workspace-menu", dialog.id);
  else showDialog(dialog.id);
  byId("recovery-workspace").textContent = workspace.name + " · " + workspace.root_dir;
  visit = { workspace: workspace.id, generation: session.workspaceGeneration, connection: captureConnection() };
  void update(visit);
}

on("empty-recovery", "click", openRecovery);
on("open-recovery", "click", openRecovery);
