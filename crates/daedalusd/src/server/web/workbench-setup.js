import { readBrowserPreference } from "./workbench-browser-preferences.js";
import {
  button, byId, element, labeledInput, on, stableList, storageGet, storageSet,
} from "./workbench-ui.js";
import {
  actionRpc, announce, captureTerminalNavigation, chooseWorkspace, distinctWorkspacePath, errorLabels, execute,
  inDialog, paneSummary, parseEnvironment, refreshWorkspace, roleLabels, rpc, session, setPane, showDialog,
  swapDialog, terminalSize,
} from "./workbench.js";

const reviewLabels = { agent: "Coding agent", service: "Development server", runner: "Tests" };
const initialSize = { cols: 120, rows: 40 };
function provisionOptions(agent = "shell", launchProjectCommands = false) {
  return { agent, ...initialSize, launch_project_commands: launchProjectCommands };
}
function reportProvision(result, success) {
  const failed = result.outcomes.filter(({ state }) => state === "failed");
  const fallback = result.outcomes.filter(({ state }) => state === "started_fallback_shell");
  if (failed.length) announce("Could not start " + failed.map(({ role }) => roleLabels[role]).join(", ") + ". Use Start default terminals to retry.", true);
  else if (fallback.length) announce(success + " A shell was started for " + fallback.map(({ role }) => roleLabels[role]).join(", ") + ".");
  else announce(success);
}

function setupInspection(root, executables) {
  return execute("setup.inspect", { root_dir: root, executables }).then((result) => rpc(result, "SetupInspection"));
}

function matchesSavedAssignment(current, reviewed) {
  return Boolean(current && reviewed && current.id === reviewed.id && current.name === reviewed.name &&
    current.role === reviewed.role && current.argv.length === reviewed.argv.length &&
    current.argv.every((arg, index) => arg === reviewed.argv[index]));
}

async function launchSavedRunner(target, generation, assignment) {
  if (session.activeWorkspace?.id !== target || session.workspaceId !== target || session.workspaceGeneration !== generation) {
    announce("The workspace changed. Open Launch again.", true);
    return;
  }
  const current = session.activeWorkspace.setup?.find(({ id }) => id === assignment.id);
  if (current?.role !== "runner" || !matchesSavedAssignment(current, assignment)) {
    announce("This saved runner changed. Open Launch again.", true);
    return;
  }
  const canSelect = captureTerminalNavigation(target);
  try {
    const pane = await actionRpc("setup.launch_runner", {
      workspace_id: target, expected: assignment, ...terminalSize(),
    }, "PaneSpawned");
    await refreshWorkspace(true);
    if (canSelect() && paneSummary(pane.id)) setPane(pane.id);
    announce("Saved tests started.");
  } catch (error) {
    announce(error.message, true);
  }
}

let recentProjectsOpening = 0;
async function askWorkspace() {
  const dialog = byId("create-workspace");
  if (dialog.open) return;
  byId("create-status").textContent = "";
  byId("new-agent").value = readBrowserPreference("default-agent") || "shell";
  showDialog("create-workspace");
  await listRecentProjects();
}
function recentProjectAge(lastUsed, now) {
  const timestamp = Number(lastUsed);
  if (lastUsed == null || !Number.isFinite(timestamp)) return "";
  const age = Math.max(0, now - timestamp);
  const count = (seconds, unit) => {
    const value = Math.floor(age / seconds);
    return value + " " + unit + (value === 1 ? "" : "s") + " ago";
  };
  if (age < 60) return "just now";
  if (age < 3600) return count(60, "minute");
  if (age < 86400) return count(3600, "hour");
  if (age < 172800) return "yesterday";
  return count(86400, "day");
}

function recentProjectRow(project, now, otherPaths) {
  const { name, root_dir: root, last_used: lastUsed, has_setup: saved } = project;
  const label = name + (saved ? " · Open saved setup" : "");
  const age = recentProjectAge(lastUsed, now);
  const node = button("", (event) => openRecentProject(project, event.currentTarget));
  node.className = "recent-project";
  const duplicate = otherPaths.length > 0;
  node.classList.toggle("recent-project-duplicate", duplicate);
  node.classList.toggle("recent-project-saved", saved);
  node.title = root;
  node.dataset.focusKey = root;
  node.setAttribute("aria-label", label);
  node.setAttribute("aria-description", age ? root + " · " + age : root);

  const nameText = element("span", duplicate ? name : label);
  nameText.className = "recent-project-name";
  const path = element("span");
  path.className = "recent-project-path";
  const isolatedPath = element("bdi", duplicate ? distinctWorkspacePath(root, otherPaths) : root);
  path.append(isolatedPath);
  const time = element("span", age);
  time.className = "recent-project-age";
  node.append(nameText, path, time);
  return node;
}

function openRecentProject({ name, root_dir: root, has_setup: saved }, trigger) {
  if (saved) {
    void inDialog("create-workspace", "create-status", trigger, async () => {
      const inspection = await setupInspection(root, setupTools);
      const entries = rpc(await execute("workspace.list"), "Workspaces");
      const opened = entries.find(({ root_dir: directory }) => directory === root) ?? await createManual(name, root);
      const workspace = rpc(await execute("workspace.state", { workspace_id: opened.id }), "WorkspaceResolved");
      await chooseWorkspace(workspace.id);
      startReview({ workspace, name, root, preset: byId("new-agent").value, inspection, from: "create-workspace" });
    }, "Checking project on the daemon host…");
    return;
  }
  byId("new-name").value = name;
  byId("new-directory").value = root;
  byId("submit-create").focus();
}

async function listRecentProjects() {
  const dialog = byId("create-workspace");
  const opening = ++recentProjectsOpening;
  const isCurrent = () => dialog.open && recentProjectsOpening === opening;
  const recent = byId("recent-projects");
  const list = byId("recent-list");
  const status = byId("recent-status");
  const retry = byId("retry-recent");
  if (document.activeElement === retry) byId("new-directory").focus({ preventScroll: true });
  retry.hidden = true;
  recent.hidden = false;
  status.textContent = "Loading recent projects…";
  try {
    const projects = rpc(await execute("workspace.recent"), "RecentProjects");
    if (!isCurrent()) return;
    const now = Math.floor(Date.now() / 1000);
    const signature = JSON.stringify(projects.map((project) => [project, recentProjectAge(project.last_used, now)]));
    stableList(list, signature, () => projects.map((project) => {
      const otherPaths = projects.filter(({ name, root_dir: root }) => name === project.name && root !== project.root_dir)
        .map(({ root_dir: root }) => root);
      return recentProjectRow(project, now, otherPaths);
    }), "button", byId("new-directory"));
    status.textContent = "";
    recent.hidden = projects.length === 0;
  } catch {
    if (isCurrent()) {
      status.textContent = "Could not load recent projects.";
      retry.hidden = false;
    }
  }
}

on("retry-recent", "click", () => void listRecentProjects());

on("recent-list", "keydown", (event) => {
  if (!["ArrowUp", "ArrowDown"].includes(event.key) || !event.target.matches("button")) return;
  event.preventDefault();
  const next = event.key === "ArrowUp" ? event.target.previousElementSibling : event.target.nextElementSibling;
  next?.focus();
});

let review;
const setupTools = ["codex", "claude", "agy", "sh", "cmd", "npm", "node", "brew"];
function defaultAssignments(inspection, preset) {
  const suggestions = new Map(inspection.commands);
  const defaultShell = !suggestions.has("agent") && preset === "shell";
  if (!suggestions.has("agent")) suggestions.set("agent", [preset]);
  return ["agent", "service", "runner"].flatMap((role) => suggestions.has(role)
    ? [{ id: defaultShell && role === "agent" ? "manifest-agent" : "setup-" + role, name: reviewLabels[role], role, argv: suggestions.get(role) }]
    : []);
}
function currentReviewBaseline(workspace) {
  return { assignments: workspace?.setup ?? null };
}
function startReview({ workspace, name, root, preset, inspection, from }) {
  const baseline = currentReviewBaseline(workspace);
  review = { workspace, name, root, inspection, preset, baseline, conflict: null, failed: [], from,
    opening: !workspace, fieldSequence: 0 };
  const context = byId("review-context");
  const folder = element("span", root);
  folder.className = "mono";
  context.replaceChildren("Daemon host " + inspection.host + " · " + name + " · ", folder);
  byId("review-command-details").open = false;
  byId("review-status").textContent = "";
  byId("review-back").hidden = from !== "create-workspace" || Boolean(workspace);
  byId("load-baseline").hidden = true;
  setReviewOutcomes([]);
  populateReview(baseline.assignments ?? defaultAssignments(inspection, preset));
  if (from) swapDialog(from, "setup-review");
  else showDialog("setup-review");
}
function populateReview(assignments) {
  byId("review-fields").replaceChildren();
  byId("review-choices").replaceChildren();
  assignments.forEach((assignment) => addAssignment(assignment, assignment.role === "agent"));
  byId("launch-saved").hidden = !review.baseline.assignments?.length;
  updateSetupTools();
}

function assignmentFieldValue(input, saved = "", edited = (value) => value) {
  input.value = saved;
  let changed = false;
  input.addEventListener("input", () => { changed = true; });
  // HTML form controls can normalize line breaks when displaying a saved value.
  return {
    read: () => changed ? edited(input.value) : saved,
    set: (value) => {
      input.value = value;
      changed = true;
    },
  };
}

function presetEditorField(parent, label, id, input) {
  const field = element("div");
  field.className = "assignment-field";
  parent.append(field);
  return labeledInput(field, label, id, input);
}

function assignmentArguments(parent, id, label, values = [], { onChange, compact = false } = {}) {
  const list = element("div");
  list.className = "assignment-arguments";
  const rows = [];
  let sequence = 0;
  const add = button("Add argument", () => {
    append("").focus();
    updateLabels();
    onChange?.();
  }, undefined, "add");
  function updateLabels() {
    rows.forEach((row, index) => {
      row.label.textContent = label() + (index + 1);
      row.remove.setAttribute("aria-label", "Remove " + row.label.textContent.toLowerCase());
      if (compact) row.remove.title = row.remove.getAttribute("aria-label");
    });
  }
  function append(value) {
    const row = element("div");
    row.className = "assignment-argument";
    const input = element("textarea");
    input.rows = 1;
    const { read } = assignmentFieldValue(input, value);
    if (onChange) input.addEventListener("input", onChange);
    const field = compact ? presetEditorField : labeledInput;
    const [rowLabel] = field(row, "", id + "-argument-" + ++sequence, input);
    const remove = button(compact ? "" : "Remove", () => {
      const index = rows.findIndex((entry) => entry.input === input);
      rows.splice(index, 1);
      row.remove();
      (rows[index]?.input ?? rows.at(-1)?.input ?? add).focus();
      updateLabels();
      onChange?.();
    }, undefined, "close");
    if (compact) remove.classList.add("dialog-icon-only");
    row.append(remove);
    list.append(row);
    rows.push({ input, label: rowLabel, remove, read });
    return input;
  }
  values.forEach(append);
  updateLabels();
  parent.append(list, add);
  return { updateLabels, read: () => rows.map(({ read }) => read()) };
}

function addAssignment(assignment = {}, launch = false) {
  const fieldId = "assignment-" + ++review.fieldSequence;
  const field = element("fieldset");
  Object.assign(field.dataset, { id: assignment.id ?? crypto.randomUUID() });
  field.className = "assignment";
  const role = element("select");
  for (const [value, label] of Object.entries(reviewLabels)) role.add(new Option(label, value));
  role.value = assignment.role ?? "runner";

  const legend = element("legend");
  const legendName = element("span", reviewLabels[role.value]);
  legendName.id = fieldId + "-legend";
  legend.append(legendName);
  field.setAttribute("aria-labelledby", legendName.id);
  const title = element("input");
  title.required = true;
  title.value = assignment.name ?? "New assignment";
  const executable = element("input");
  executable.required = true;
  const { read: readExecutable } = assignmentFieldValue(executable, assignment.argv?.[0], (value) => value.trim());
  const start = element("input");
  start.type = "checkbox";
  start.checked = launch;

  const command = element("div");
  command.className = "review-assignment-command";
  const executableEditor = reviewAssignmentField("Executable", fieldId + "-exe", executable);
  command.append(executableEditor);
  const choice = element("div");
  choice.className = "review-choice";
  const roleName = element("strong");
  const availability = element("span");
  availability.className = "assignment-status";
  availability.id = fieldId + "-status";
  start.setAttribute("aria-describedby", availability.id);
  const summary = element("div");
  summary.append(roleName, availability);
  const check = element("label");
  check.className = "checkbox";
  check.append(start, element("span", "Start"));
  choice.append(summary, check);
  start.addEventListener("change", updateReviewLaunchLabel);

  const identity = element("div");
  identity.className = "review-assignment-identity";
  const roleEditor = reviewAssignmentField("Role", fieldId + "-role", role);
  const titleEditor = reviewAssignmentField("Name", fieldId + "-name", title);
  identity.append(roleEditor, titleEditor);

  const argumentsEditor = element("div");
  argumentsEditor.className = "review-assignment-arguments";
  const args = assignmentArguments(argumentsEditor, fieldId, () => reviewLabels[role.value] + " argument ",
    assignment.argv?.slice(1), { onChange: updateSetupTools });
  const remove = button("Remove", () => {
    field.remove();
    choice.remove();
    byId("add-assignment").focus();
    updateSetupTools();
  }, undefined, "close");
  argumentsEditor.append(remove);
  field.append(legend, command, identity, argumentsEditor);
  function updateRole() {
    const label = reviewLabels[role.value];
    legendName.textContent = label;
    roleName.textContent = label;
    role.setAttribute("aria-label", label + " role");
    title.setAttribute("aria-label", label + " assignment name");
    executable.setAttribute("aria-label", label + " executable");
    args.updateLabels();
    start.setAttribute("aria-label", "Start " + label.toLowerCase());
  }
  role.addEventListener("change", () => {
    updateRole();
    updateSetupTools();
  });
  executable.addEventListener("input", updateSetupTools);
  field.inputs = { title, role, readExecutable, args, start, availability };
  updateRole();
  byId("review-choices").append(choice);
  byId("review-fields").append(field);
  return title;
}

function reviewAssignmentField(label, id, input) {
  const editor = element("div");
  editor.className = "workspace-composer-field";
  labeledInput(editor, label, id, input);
  return editor;
}

function readAssignments() {
  return [...byId("review-fields").children].map((field) => {
    const { title, role, readExecutable, args, start } = field.inputs;
    return {
      assignment: { id: field.dataset.id, name: title.value.trim(), role: role.value, argv: [readExecutable(), ...args.read()] },
      launch: start.checked,
    };
  });
}

function updateReviewLaunchLabel() {
  const count = readAssignments().filter(({ launch }) => launch).length;
  const verb = review.opening ? "Open" : "Save";
  const starts = "Start " + count + (count === 1 ? " terminal" : " terminals");
  const label = count ? verb + " and " + starts.toLowerCase() : verb + " without starting terminals";
  const primary = byId("save-and-launch");
  primary.setAttribute("aria-label", label);
  primary.querySelector(".review-action-full").textContent = label;
  primary.querySelector(".review-action-compact").textContent = count ? starts : verb + " only";
}

const installers = {
  codex: ["npm", "install", "-g", "@openai/codex"],
  claude: ["npm", "install", "-g", "@anthropic-ai/claude-code"],
  node: ["brew", "install", "node"],
  npm: ["brew", "install", "node"],
};
const guides = {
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

function updateSetupTools() {
  if (!review) return;
  const available = new Set(review.inspection.available);
  const missing = new Set();
  const configuredRoles = new Set();
  const checked = new Set(review.checked ?? [...setupTools, ...review.inspection.commands.map(([, argv]) => argv[0])]);
  for (const field of byId("review-fields").children) {
    const { readExecutable, availability } = field.inputs;
    configuredRoles.add(field.inputs.role.value);
    const name = readExecutable();
    const defaultShell = name === "shell" && /^manifest-agent-*$/.test(field.dataset.id) && field.inputs.role.value === "agent" && !field.inputs.args.read().length;
    availability.textContent = !name ? "Enter executable" : defaultShell ? "Default shell" : available.has(name) ? "Installed" : checked.has(name) ? "Missing" : "Needs check";
    availability.dataset.attention = String(!name || (!defaultShell && !available.has(name)));
    if (name && !defaultShell && checked.has(name) && !available.has(name)) missing.add(name);
  }
  const choices = byId("review-choices");
  choices.querySelectorAll(".review-choice-optional").forEach((choice) => choice.remove());
  for (const [role, label] of Object.entries(reviewLabels)) {
    if (configuredRoles.has(role)) continue;
    const choice = element("div");
    choice.className = "review-choice review-choice-optional";
    const summary = element("div");
    const availability = element("span", "Optional");
    availability.className = "assignment-status";
    summary.append(element("strong", label), availability);
    choice.append(summary);
    choices.append(choice);
  }
  const items = [];
  const dependencies = review.inspection.dependency_install;
  if (dependencies && available.has(dependencies[0])) {
    items.push(installButton("Install project dependencies", dependencies));
  }
  for (const tool of missing) {
    const command = Object.hasOwn(installers, tool) && installers[tool];
    if (command && available.has(command[0]) && (command[0] !== "brew" || review.inspection.platform === "macos")) {
      items.push(installButton("Install " + tool, command));
    }
    if (Object.hasOwn(guides, tool)) {
      const link = element("a", "Official " + tool + " setup guide");
      link.href = guides[tool];
      link.target = "_blank";
      link.rel = "noopener noreferrer";
      items.push(element("p"));
      items.at(-1).append(link);
    }
  }
  byId("setup-installers").replaceChildren(...items);
  updateReviewLaunchLabel();
}
function installButton(label, argv) {
  const node = button(label + " · " + argv.join(" "), () => {
    void inDialog("setup-review", "review-status", node, async () => {
      const workspace = await ensureReviewWorkspace(review);
      const pane = rpc(await execute("setup.install", { workspace_id: workspace.id, argv, ...initialSize }), "PaneSpawned");
      await chooseWorkspace(workspace.id);
      setPane(pane.id);
      byId("review-status").textContent = "Installer started in a terminal. Close this review to see its output, then review saved setup and check again.";
    });
  }, "setup.install", "launch");
  return node;
}

function createManual(name, root) {
  return execute("workspace.create_manual", { name, root_dir: root }).then((result) => rpc(result, "WorkspaceCreated"));
}
async function ensureReviewWorkspace(target) {
  if (!target.workspace) {
    target.workspace = await createManual(target.name, target.root);
    await chooseWorkspace(target.workspace.id);
  }
  return target.workspace;
}

function submitWorkspace(trigger) {
  if (!trigger.form.reportValidity()) return;
  void inDialog("create-workspace", "create-status", trigger, async () => {
    const root = byId("new-directory").value.trim();
    const folderName = root.replace(/[\\/]+$/, "").split(/[\\/]/).at(-1);
    const name = byId("new-name").value.trim() || (folderName && folderName !== "." ? folderName : "Workspace");
    const preset = byId("new-agent").value;
    if (!root) throw new Error("Enter the workspace folder.");
    if (trigger.id === "create-empty") {
      const workspace = await createManual(name, root);
      byId("create-workspace").close();
      await chooseWorkspace(workspace.id);
    } else if (trigger.id === "create-pending") {
      const env = parseEnvironment(byId("workspace-env").value);
      const workspace = rpc(await execute("workspace.create", { name, root_dir: root, env }), "WorkspaceCreated");
      byId("workspace-env").value = "";
      byId("create-workspace").close();
      await chooseWorkspace(workspace.id);
    } else if (trigger.id === "create-defaults") {
      const options = provisionOptions(preset);
      const result = await execute("workspace.create_and_provision", { name, root_dir: root, options });
      storageSet(sessionStorage, "daedalus.provision." + result.workspace_id, JSON.stringify(options));
      byId("create-workspace").close();
      await chooseWorkspace(result.workspace_id);
      reportProvision(result, "Workspace opened.");
    } else {
      const inspection = await setupInspection(root, setupTools);
      startReview({ name, root, preset, inspection, from: "create-workspace" });
    }
  }, trigger.id === "submit-create" ? "Checking project on the daemon host…" : "Creating workspace…");
}
on("new-workspace", "click", () => void askWorkspace());
on("workspace-form", "submit", (event) => {
  event.preventDefault();
  submitWorkspace(byId("submit-create"));
});
for (const id of ["create-pending", "create-defaults", "create-empty"]) {
  on(id, "click", (event) => submitWorkspace(event.currentTarget));
}
on("review-back", "click", () => {
  if (!byId("setup-review").dataset.busy && review?.from === "create-workspace" && !review.workspace) {
    swapDialog("setup-review", "create-workspace");
    void listRecentProjects();
  }
});
on("add-assignment", "click", () => { addAssignment().focus(); updateSetupTools(); });
on("check-tools", "click", (event) => {
  void inDialog("setup-review", "review-status", event.currentTarget, async () => {
    const tools = [...new Set([...setupTools, ...readAssignments().map(({ assignment }) => assignment.argv[0]).filter(Boolean)])];
    review.inspection = await setupInspection(review.root, tools);
    review.checked = tools;
    updateSetupTools();
    byId("review-status").textContent = "Executable availability updated.";
  });
});

function setReviewOutcomes(outcomes) {
  const list = byId("launch-outcomes");
  list.replaceChildren(...outcomes.map(({ role, pane, error_code: code }) =>
    element("li", reviewLabels[role] + " · " + (pane ? "Running" : errorLabels[code] ?? code ?? "Launch failed"))));
  list.hidden = !outcomes.length;
  byId("retry-launches").hidden = !outcomes.some(({ pane }) => !pane);
}
function hideStaleControls() {
  byId("load-baseline").hidden = true;
  byId("save-and-launch").disabled = false;
  byId("launch-saved").hidden = !review.baseline.assignments?.length;
}
on("load-baseline", "click", () => {
  if (!review.conflict) return;
  review.baseline = review.conflict;
  review.conflict = null;
  review.failed = [];
  setReviewOutcomes([]);
  populateReview(review.baseline.assignments ?? defaultAssignments(review.inspection, review.preset));
  hideStaleControls();
  byId("review-status").textContent = "Current setup loaded. Review the commands and select which to start.";
  (byId("review-choices").querySelector("input") ?? byId("review-command-details").querySelector("summary")).focus();
});

async function launchReviewed(action, assignments, launch) {
  const target = review;
  if (target.conflict) {
    byId("review-status").textContent = "Load the current setup before saving again.";
    return;
  }
  const workspace = await ensureReviewWorkspace(target);
  byId("review-back").hidden = true;
  const result = await execute(action, {
    workspace_id: workspace.id, expected: target.baseline, ...(assignments ? { assignments } : {}), launch, ...initialSize,
  });
  target.failed = [];
  setReviewOutcomes([]);
  await refreshWorkspace(true);
  if (!result.committed) {
    target.conflict = result.baseline;
    byId("load-baseline").hidden = false;
    byId("load-baseline").focus();
    byId("review-status").textContent = "Setup changed since you reviewed it. Load the current setup and review again.";
    return;
  }
  target.baseline = result.baseline;
  target.failed = result.outcomes.filter(({ pane }) => !pane).map(({ assignment_id: id }) => id);
  if (target.failed.length) {
    setReviewOutcomes(result.outcomes);
    byId("review-status").textContent = "Setup saved. Retry failed launches or edit the assignments before saving again.";
    byId("retry-launches").focus();
    return;
  }
  byId("setup-review").close();
  announce(launch.length ? "Terminal setup started." : "Terminal setup saved.");
}
function submitReviewedSetup(trigger, pendingMessage, run) {
  return inDialog("setup-review", "review-status", trigger, async () => {
    const draft = byId("review-draft");
    const status = byId("review-status");
    const previous = draft.contains(document.activeElement) ? document.activeElement : null;
    if (previous) status.focus({ preventScroll: true });
    draft.inert = true;
    try {
      await run();
    } finally {
      draft.inert = false;
      if (previous?.isConnected && byId("setup-review").open && document.activeElement === status) {
        previous.focus({ preventScroll: true });
      }
    }
  }, pendingMessage);
}

byId("review-form").addEventListener("invalid", (event) => {
  const details = byId("review-command-details");
  if (details.contains(event.target)) details.open = true;
}, { capture: true });

on("review-form", "submit", (event) => {
  event.preventDefault();
  void submitReviewedSetup(event.submitter, "Saving terminal setup…", async () => {
    const rows = readAssignments();
    await launchReviewed("setup.save_and_launch", rows.map(({ assignment }) => assignment),
      rows.filter(({ launch }) => launch).map(({ assignment }) => assignment.id));
  });
});
on("launch-saved", "click", (event) => {
  void submitReviewedSetup(event.currentTarget, "Starting selected terminals…", () => {
    const saved = new Set((review.baseline.assignments ?? []).map(({ id }) => id));
    const launch = readAssignments().filter(({ launch, assignment }) => launch && saved.has(assignment.id))
      .map(({ assignment }) => assignment.id);
    if (!launch.length) throw new Error("Select at least one saved assignment to launch.");
    return launchReviewed("setup.launch_reviewed", null, launch);
  });
});
on("retry-launches", "click", (event) => {
  void submitReviewedSetup(event.currentTarget, "Retrying failed launches…", () =>
    launchReviewed("setup.launch_reviewed", null, review.failed));
});

on("open-setup", "click", async (event) => {
  const control = event.currentTarget;
  const workspace = session.activeWorkspace;
  if (!workspace || control.disabled) return;
  control.disabled = true;
  try {
    const inspection = await setupInspection(workspace.root_dir, [...new Set([...setupTools, ...(workspace.setup ?? []).map(({ argv }) => argv[0])])]);
    if (session.workspaceId === workspace.id && byId("workspace-menu").open) {
      startReview({ workspace, name: workspace.name, root: workspace.root_dir, preset: "shell", inspection, from: "workspace-menu" });
    }
  } catch (error) { announce(error.message, true); }
  finally { control.disabled = false; }
});
on("provision", "click", async (event) => {
  const workspace = session.activeWorkspace;
  if (!workspace) return;
  const control = event.currentTarget;
  control.disabled = true;
  byId("workspace-menu").close();
  try {
    const rawOptions = storageGet(sessionStorage, "daedalus.provision." + workspace.id);
    const options = rawOptions ? JSON.parse(rawOptions) : provisionOptions();
    const result = await execute("workspace.provision", { workspace_id: workspace.id, options });
    await refreshWorkspace(true);
    reportProvision(result, "Default terminals ready.");
  } catch (error) { announce(error.message, true); }
  finally { control.disabled = false; }
});

export {
  askWorkspace, assignmentArguments, assignmentFieldValue, createManual, launchSavedRunner,
  matchesSavedAssignment, presetEditorField, provisionOptions, reportProvision,
};
