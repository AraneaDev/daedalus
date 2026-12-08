import { assignmentArguments, assignmentFieldValue } from "./workbench-assignment-fields.js";
import { initialSize, provisionOptions, reportProvision, setupInspection } from "./workbench-saved-launch.js";
import {
  button, byId, element, labeledInput, on, storageGet, storageSet,
} from "./workbench-ui.js";
import {
  announce, chooseWorkspace, errorLabels, execute, inDialog, parseEnvironment, refreshWorkspace, rpc, session,
  setPane, showDialog, swapDialog,
} from "./workbench.js";

const reviewLabels = { agent: "Coding agent", service: "Development server", runner: "Tests" };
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
  const installers = review.inspection.install_commands ?? {};
  const guides = review.inspection.guides ?? {};
  for (const tool of missing) {
    if (Object.hasOwn(installers, tool)) {
      items.push(installButton("Install " + tool, installers[tool]));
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
on("workspace-form", "submit", (event) => {
  event.preventDefault();
  submitWorkspace(byId("submit-create"));
});
for (const id of ["create-pending", "create-defaults", "create-empty"]) {
  on(id, "click", (event) => submitWorkspace(event.currentTarget));
}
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
    // Like the desktop app, start the saved setup when no launch choice was stored.
    const options = rawOptions ? JSON.parse(rawOptions) : provisionOptions("shell", true);
    const result = await execute("workspace.provision", { workspace_id: workspace.id, options });
    await refreshWorkspace(true);
    reportProvision(result, "Default terminals ready.");
  } catch (error) { announce(error.message, true); }
  finally { control.disabled = false; }
});

export {
  launchSavedRunner, matchesSavedAssignment, provisionOptions, reportProvision,
} from "./workbench-saved-launch.js";
export { createManual, review, setupTools, startReview };
