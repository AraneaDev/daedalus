"use strict";

let sharingTarget;
let sharingReview;
let sharingGeneration = 0;
function syncSharingControls() {
  const create = valueOf("sharing-target") === "new";
  const repository = document.querySelector('input[name="sharing-source"]:checked').value === "repo";
  byId("sharing-new-root").hidden = !create;
  byId("sharing-root").required = create;
  byId("sharing-file").hidden = repository;
  byId("sharing-file").labels[0].hidden = repository;
  byId("sharing-file").required = !repository;
  byId("sharing-linked-label").hidden = !repository;
  byId("sharing-preview").dataset.agentAction = create ? "sharing.preview_creation" : "sharing.preview_import";
}
function clearSharingReview() {
  sharingGeneration++;
  sharingReview = null;
  byId("sharing-review").hidden = true;
  byId("sharing-status").textContent = "";
  byId("sharing-conflicts").replaceChildren();
  byId("sharing-comparison").replaceChildren();
}
async function showSharing() {
  sharingTarget = workspaceId;
  byId("sharing-form").reset();
  byId("sharing-target").options[0].disabled = !sharingTarget;
  setValue("sharing-target", sharingTarget ? "current" : "new");
  byId("export-workspace").disabled = !sharingTarget;
  byId("export-workspace").title = sharingTarget ? "" : "Open a workspace to export its settings.";
  byId("sharing-repo-status").textContent = sharingTarget ? "Checking repository configuration…" : "";
  clearSharingReview();
  syncSharingControls();
  showDialog("sharing");
  if (sharingTarget) await refreshRepoStatus(sharingTarget);
}
async function refreshRepoStatus(target) {
  try {
    const status = await actionRpc("sharing.repo_status", { workspace_id: target }, "WorkspaceRepoStatus");
    if (sharingTarget !== target || !byId("sharing").open) return;
    byId("sharing-repo-status").textContent = status === null ? "No workspace TOML found in this repository." :
      status ? "Repository configuration is available to review." : "Repository configuration is up to date.";
  } catch {
    byId("sharing-repo-status").textContent = "Repository configuration status is unavailable.";
  }
}
on("open-sharing", "click", () => void showSharing());
on("sharing-form", "input", () => {
  clearSharingReview();
  syncSharingControls();
});
on("export-workspace", "click", (event) => {
  void inDialog("sharing", "sharing-status", event.currentTarget, async () => {
    if (!sharingTarget || sharingTarget !== workspaceId) throw new Error("Open Sharing in the workspace you want to export.");
    const text = await actionRpc("sharing.export", { workspace_id: sharingTarget }, "WorkbenchToml");
    downloadToml(text, "daedalus-workspace.toml");
  });
});
on("sharing-form", "submit", (event) => {
  event.preventDefault();
  const data = new FormData(event.currentTarget);
  clearSharingReview();
  const generation = sharingGeneration;
  void inDialog("sharing", "sharing-status", event.submitter, async () => {
    const repository = data.get("sharing-source") === "repo";
    const source = repository ? "Repo" : { Text: await readTomlFile(byId("sharing-file"), "Choose a workspace TOML file.") };
    const linked = repository && byId("sharing-linked").checked;
    const create = valueOf("sharing-target") === "new";
    let preview;
    if (create) {
      const root = valueOf("sharing-root").trim();
      if (!root) throw new Error("Enter the directory on the daemon host.");
      preview = await actionRpc("sharing.preview_creation", { root_dir: root, source, linked }, "WorkspaceCreationPreview");
    } else {
      if (!sharingTarget || sharingTarget !== workspaceId) throw new Error("Open Sharing in the workspace you want to update.");
      preview = await actionRpc("sharing.preview_import", { workspace_id: sharingTarget, source, linked }, "WorkspaceImportPreview");
    }
    if (generation !== sharingGeneration) return;
    sharingReview = { create, preview, choices: Object.create(null) };
    renderSharingReview();
    byId("sharing-review").querySelector("input:not(:disabled), button:not([hidden]):not(:disabled)")?.focus();
  });
});
function compareDocuments(current, proposed) {
  const columns = [];
  for (const [label, document] of [["Current", current], ["Proposed", proposed]]) {
    if (!document) continue;
    const item = element("div");
    item.append(element("h3", label));
    const content = element("pre", JSON.stringify(document, null, 2));
    content.tabIndex = 0;
    item.append(content);
    columns.push(item);
  }
  return columns;
}
function renderSharingReview() {
  const { create, preview, choices } = sharingReview;
  const conflicts = preview.conflicts ?? [];
  const target = create ? preview.incoming : preview.proposed;
  const commandCount = target.assignments?.length ?? 0;
  const widgetCount = target.widgets?.length ?? 0;
  byId("sharing-review").hidden = false;
  byId("sharing-summary").textContent =
    target.name + " · " + commandCount + (commandCount === 1 ? " launch assignment" : " launch assignments") +
    " · " + widgetCount + (widgetCount === 1 ? " widget" : " widgets") +
    (create ? " · " + preview.root_dir : "") + (preview.linked ? " · Linked to repository" : "");
  byId("sharing-comparison").replaceChildren(...compareDocuments(preview.current, target));
  byId("apply-sharing").disabled = Boolean(conflicts.length);
  byId("apply-sharing").dataset.agentAction = create ? "sharing.apply_creation" : "sharing.apply_import";
  byId("apply-sharing").textContent = create ? "Create reviewed workspace" : "Apply reviewed import";
  byId("resolve-sharing").hidden = conflicts.length === 0;
  byId("sharing-conflicts").replaceChildren(...conflicts.map((conflict, index) => {
    const field = element("fieldset");
    field.className = "import-conflict";
    field.append(element("legend", conflict.path));
    const base = element("details");
    base.append(element("summary", "Previous shared value"), element("pre", conflict.base ?? "No value"));
    field.append(base);
    for (const [value, label] of [["local", "Keep local"], ["incoming", "Use incoming"]]) {
      const radio = element("input");
      radio.type = "radio";
      radio.name = "conflict-choice-" + index;
      radio.value = value;
      radio.checked = choices[conflict.path] === value;
      radio.addEventListener("change", () => { choices[conflict.path] = value; });
      const option = element("label");
      option.className = "checkbox";
      option.append(radio, document.createTextNode(" " + label));
      field.append(option, element("pre", conflict[value] ?? "No value"));
    }
    return field;
  }));
  byId("sharing-status").textContent = conflicts.length ? "A choice is required for each conflict." :
    create ? "Review complete. Create the proposed workspace." : "Review complete. Apply the proposed workspace settings.";
}
function applyImportFields(review) {
  const { preview, choices } = review;
  if (preview.workspace_id !== workspaceId) throw new Error("The workspace changed. Preview the import again.");
  return {
    workspace_id: preview.workspace_id, revision: preview.revision, incoming: preview.incoming,
    linked: preview.linked, resolutions: choices,
  };
}
on("resolve-sharing", "click", (event) => {
  void inDialog("sharing", "sharing-status", event.currentTarget, async () => {
    const review = sharingReview;
    if (!review?.preview.conflicts.every(({ path }) => Object.hasOwn(review.choices, path))) {
      throw new Error("Choose a local or incoming value for each conflict.");
    }
    try {
      const resolved = await actionRpc("sharing.resolve_import", applyImportFields(review), "WorkspaceImportPreview");
      if (review !== sharingReview) return;
      review.preview = resolved;
      renderSharingReview();
      byId("apply-sharing").focus();
    } catch (error) {
      if (error.code === "invalid_request") {
        clearSharingReview();
        throw new Error("The workspace or repository changed. Preview the import again.");
      }
      throw error;
    }
  });
});
on("apply-sharing", "click", (event) => {
  void inDialog("sharing", "sharing-status", event.currentTarget, async () => {
    const review = sharingReview;
    if (!review || review.preview.conflicts?.length) throw new Error("Review the proposed changes before applying the import.");
    if (review.create) {
      try {
        const workspace = await actionRpc("sharing.apply_creation", { preview: review.preview }, "WorkbenchCreated");
        clearSharingReview();
        await chooseWorkspace(workspace.id);
        sharingTarget = workspace.id;
        byId("sharing-target").options[0].disabled = false;
        byId("export-workspace").disabled = false;
        byId("sharing-status").textContent = "Workspace created from the reviewed settings.";
      } catch (error) {
        if (error.code === "invalid_request") {
          clearSharingReview();
          throw new Error("Review the workspace and repository configuration again before creating it.");
        }
        throw error;
      }
      return;
    }
    let result;
    try {
      result = await execute("sharing.apply_import", {
        ...applyImportFields(review),
        expected_assignments: review.preview.current.assignments,
      });
    } catch (error) {
      if (error.code === "invalid_request" && review.preview.linked) {
        clearSharingReview();
        throw new Error("Repository configuration changed. Preview the import again.");
      }
      throw error;
    }
    if (result.WorkbenchConflict) {
      recordSettings(workspaceId, result.WorkbenchConflict);
      clearSharingReview();
      throw new Error("Workspace settings changed. Preview the import again.");
    }
    recordSettings(workspaceId, rpc(result, "Workbench"));
    clearSharingReview();
    await refreshWorkspace(true);
    byId("sharing-status").textContent = "Workspace settings imported.";
    if (sharingTarget) void refreshRepoStatus(sharingTarget);
  });
});

const boardTabs = ["tasks", "agents", "inbox", "timeline"];
const boardView = {
  workspace: null, state: null, section: "tasks", load: 0, lastRead: 0, operation: null, modeChanged: false,
  inbox: new Map(), inboxLoad: 0, timeline: { cursor: 0, events: [] }, timelineLoad: 0,
  plans: null, planError: "", expandedPlan: null, expandedTask: null, showPlanHistory: false, openPlanCli: null,
};
const agentRpc = (action, fields, target = boardView.workspace) =>
  actionRpc(action, { workspace_id: target, ...fields }, "AgentBus");
const boardStatus = (text) => { byId("board-status").textContent = text; };
function showAgentBoard() {
  if (!workspaceId) return;
  if (boardView.workspace !== workspaceId) {
    Object.assign(boardView, { expandedPlan: null, expandedTask: null, showPlanHistory: false, openPlanCli: null });
  }
  Object.assign(boardView, {
    workspace: workspaceId, state: null, plans: null, planError: "", operation: null, modeChanged: false, inbox: new Map(), timeline: { cursor: 0, events: [] },
  });
  boardView.load++;
  boardView.timelineLoad++;
  boardView.inboxLoad++;
  for (const id of ["board-task-list", "board-agent-list", "board-claim-controls", "inbox-tasks", "inbox-list", "board-timeline-list"]) {
    const list = byId(id);
    list.replaceChildren();
    delete list.dataset.signature;
  }
  renderPlanBoard();
  fillSelect(byId("inbox-participant"), []);
  byId("dispatch-task").disabled = true;
  byId("save-approval-mode").disabled = true;
  byId("send-agent-message").disabled = true;
  byId("refresh-inbox").disabled = true;
  boardStatus("Loading agent board…");
  showDialog("agent-board");
  const prior = readBrowserPreference("board-section." + workspaceId, "tasks");
  selectBoardSection(boardTabs.includes(prior) ? prior : "tasks");
  void refreshBoard(true);
}
on("open-board", "click", showAgentBoard);

function selectBoardSection(section) {
  boardView.section = section;
  writeBrowserPreference("board-section." + boardView.workspace, section);
  for (const name of boardTabs) byId("board-" + name).hidden = name !== section;
  for (const control of byId("board-sections").querySelectorAll("button")) {
    if (control.dataset.boardSection === section) control.setAttribute("aria-current", "true");
    else control.removeAttribute("aria-current");
  }
  if (section === "agents" && boardView.state) void readAgentList();
  if (section === "inbox" && boardView.state) void readInbox();
  if (section === "timeline") void readTimeline();
}
for (const control of byId("board-sections").querySelectorAll("button")) {
  control.addEventListener("click", () => selectBoardSection(control.dataset.boardSection));
}
async function refreshBoard(initial = false) {
  const target = boardView.workspace;
  const load = ++boardView.load;
  if (!target || target !== workspaceId) return;
  boardView.lastRead = Date.now();
  const current = () => boardView.workspace === target && boardView.load === load && target === workspaceId;
  await Promise.all([
    agentRpc("agent.board", {}, target).then((state) => {
      if (!current()) return;
      const changed = JSON.stringify(state) !== JSON.stringify(boardView.state);
      boardView.state = state;
      if (initial) boardStatus("");
      renderBoard();
      if (initial && boardView.section === "agents") void readAgentList();
      if (changed && boardView.section === "inbox" && byId("agent-board").open) void readInbox();
    }).catch((error) => {
      if (current() && byId("agent-board").open) boardStatus(error.message);
    }),
    planRpc("agent.plan.get", {}, target).then(({ board }) => {
      if (!current()) return;
      boardView.plans = board;
      boardView.planError = "";
      renderPlanBoard();
    }).catch((error) => {
      if (!current()) return;
      boardView.planError = error.message;
      renderPlanBoard();
    }),
  ]);
}
on("reload-board", "click", () => void refreshBoard(true));
async function readAgentList() {
  const target = boardView.workspace;
  const load = boardView.load;
  try {
    const { participants, orchestrator } = await agentRpc("agent.list", {}, target);
    if (target === boardView.workspace && load === boardView.load && boardView.state) {
      boardView.state = { ...boardView.state, participants, orchestrator };
      renderBoard();
    }
  } catch (error) { boardStatus(error.message); }
}

function boardWorkspace() {
  if (!boardView.workspace || boardView.workspace !== workspaceId) throw new Error("The workspace changed. Open its Agent Board again.");
  return boardView.workspace;
}
function onlineMembers() { return boardView.state?.participants.filter(({ online }) => online) ?? []; }
function orchestratorIsOnline() {
  return onlineMembers().some(({ name }) => name === boardView.state?.orchestrator);
}
function boardTaskIsActive(task, list = "tasks") {
  return boardView.state?.[list].some(({ id }) => id === task.id);
}
function boardMutation(action, fields, trigger, message) {
  void inDialog("agent-board", "board-status", trigger, async () => {
    const target = boardWorkspace();
    const result = await agentRpc(action, fields, target);
    await refreshBoard();
    boardStatus(typeof message === "function" ? message(result) : message);
  });
}

function taskCard(task, proposal, online) {
  const card = element("article");
  card.dataset.focusGroup = task.id;
  card.append(element("h3", task.goal));
  card.append(element("p", task.from + " → " + task.to + " · " + (proposal ? "Approval required" : task.claimed ? "Claimed" : "Ready to claim")));
  if (task.done_when) card.append(element("p", "Done when " + task.done_when));
  if (task.artifacts.length) {
    const list = element("ul");
    list.setAttribute("aria-label", "Expected artifacts");
    list.append(...task.artifacts.map((item) => element("li", item)));
    card.append(list);
  }
  const controls = element("div");
  controls.className = "controls";
  if (proposal) {
    controls.append(
      button("Approve task · " + task.goal, (event) => boardMutation("agent.approve", { task: task.id }, event.currentTarget, "Task approved."), "agent.approve"),
      button("Reject task · " + task.goal, (event) => boardMutation("agent.reject", { task: task.id }, event.currentTarget, "Task rejected."), "agent.reject"),
    );
  }
  if (task.claimed && online.has(task.to)) {
    controls.append(button("Finish task · " + task.goal, () => openFinishTask(task), "agent.finish"));
  }
  if (orchestratorIsOnline()) {
    controls.append(button("Cancel task · " + task.goal, (event) => boardMutation("agent.cancel", {
      from: boardView.state.orchestrator, task: task.id,
    }, event.currentTarget, "Task canceled."), "agent.cancel"));
  }
  if (controls.children.length) card.append(controls);
  return card;
}
function renderBoard() {
  const state = boardView.state;
  if (!state) return;
  const members = new Map(state.participants.map((participant) => [participant.name, participant]));
  const online = new Set(onlineMembers().map(({ name }) => name));
  const signature = JSON.stringify([state.mode, state.proposals, state.tasks, state.orchestrator, [...members]]);
  byId("dispatch-task").disabled = !orchestratorIsOnline() || online.size === 0;
  byId("dispatch-task").title = orchestratorIsOnline() ? "" : "Select an online orchestrator in Agents.";
  byId("board-approval").textContent = (state.mode === "require_approval" ? "Approval required" : "Auto-start enabled") +
    (state.orchestrator ? " · Orchestrator " + state.orchestrator : " · Select an orchestrator in Agents");
  const list = byId("board-task-list");
  stableList(list, signature, () => state.proposals.length || state.tasks.length
    ? [...state.proposals.map((task) => taskCard(task, true, online)), ...state.tasks.map((task) => taskCard(task, false, online))]
    : [element("p", "There are no proposed or active tasks.")]);
  stableList(byId("board-claim-controls"), signature, () => [...online].map((name) => {
    const claim = button("Claim next task · " + name, (event) => boardMutation("agent.claim", { name }, event.currentTarget,
      (reply) => reply.task ? "Claimed " + reply.task.goal + "." : "There is no approved task for " + name + "."), "agent.claim");
    claim.disabled = !state.tasks.some((task) => task.to === name && !task.claimed) ||
      state.tasks.some((task) => task.to === name && task.claimed);
    claim.title = claim.disabled ? "Claim an approved task when the participant has no task in progress." : "";
    return claim;
  }));
  renderMembers(state, online, signature);
}
function eligibleAgentPanes() {
  return activeWorkspace?.panes.filter(({ role, status }) => role === "agent" && typeof status === "string") ?? [];
}
function renderMembers(state, online, signature) {
  if (!boardView.modeChanged) setValue("board-approval-mode", state.mode);
  byId("save-approval-mode").disabled = !boardView.modeChanged;
  stableList(byId("board-agent-list"), signature, () => state.participants.length ? state.participants.map((agent) => {
    const card = element("article");
    card.append(element("h3", agent.name), element("p", (agent.online ? "Online" : "Offline") + (state.orchestrator === agent.name ? " · Orchestrator" : "")));
    const controls = element("div");
    controls.className = "controls";
    const choose = button("Make " + agent.name + " orchestrator", (event) =>
      boardMutation("agent.select_orchestrator", { name: agent.name }, event.currentTarget, "Orchestrator selected."), "agent.select_orchestrator");
    choose.disabled = !agent.online || state.orchestrator === agent.name;
    const jump = agentTerminalButton(agent);
    const leave = button("Remove participant " + agent.name, (event) =>
      boardMutation("agent.leave", { name: agent.name }, event.currentTarget, "Participant removed."), "agent.leave");
    leave.disabled = [...state.tasks, ...state.proposals].some(({ to }) => to === agent.name);
    leave.title = leave.disabled ? "Finish or cancel the participant’s tasks before removing them." : "";
    controls.append(choose, jump, leave);
    card.append(controls);
    return card;
  }) : [element("p", "No participant has joined this workspace.")]);
  const eligible = eligibleAgentPanes();
  fillSelect(byId("join-agent-pane"), eligible.map(({ id, launch_preset: preset }, index) => [id, (preset ?? "Agent") + " " + (index + 1)]));
  byId("join-agent").disabled = !eligible.length;
  byId("join-agent").title = eligible.length ? "" : "Start an agent terminal to register a participant.";
  const selected = readBrowserPreference("inbox." + boardView.workspace, "");
  fillSelect(byId("inbox-participant"), state.participants.map(({ name }) => [name, name]), selected);
  byId("refresh-inbox").disabled = !state.participants.length;
  byId("send-agent-message").disabled = !online.size;
}
function fillSelect(select, options, preferred = select.value) {
  const signature = JSON.stringify(options);
  if (select.dataset.options !== signature) {
    select.dataset.options = signature;
    select.replaceChildren(...options.map(([value, label]) => new Option(label, value)));
  }
  if (options.some(([value]) => value === preferred)) select.value = preferred;
}
on("board-approval-mode", "change", () => {
  boardView.modeChanged = valueOf("board-approval-mode") !== boardView.state?.mode;
  byId("save-approval-mode").disabled = !boardView.modeChanged;
});
on("save-approval-mode", "click", (event) => {
  const mode = valueOf("board-approval-mode");
  boardView.modeChanged = false;
  boardMutation("agent.set_approval_mode", { mode }, event.currentTarget, "Approval mode updated.");
});
on("agent-join-form", "submit", (event) => {
  event.preventDefault();
  const trigger = event.submitter;
  const name = valueOf("join-agent-name").trim();
  const pane = valueOf("join-agent-pane");
  void inDialog("agent-board", "board-status", trigger, async () => {
    if (!/^[A-Za-z0-9._-]{1,64}$/.test(name)) throw new Error("Use 1–64 letters, digits, dots, underscores, or hyphens.");
    if (!eligibleAgentPanes().some(({ id }) => id === pane)) throw new Error("Select an open agent terminal.");
    await agentRpc("agent.join", { name, pane }, boardWorkspace());
    setValue("join-agent-name", "");
    await refreshBoard();
    boardStatus("Participant registered.");
  });
});

function openBoardOperation(title, label, action, build, submit) {
  const fields = byId("board-operation-fields");
  fields.replaceChildren();
  build(fields);
  boardView.operation = { submit, returnTarget: document.activeElement };
  byId("board-operation-heading").textContent = title;
  byId("board-operation-submit").textContent = label;
  byId("board-operation-submit").dataset.agentAction = action;
  byId("board-operation-status").textContent = "";
  swapDialog("agent-board", "board-operation");
}
function requiredText(parent, id, label, maximum, multiline = false) {
  const input = multiline ? labeledArea(parent, id, label, "", 3) : textInput();
  if (!multiline) labeledInput(parent, label, id, input);
  input.required = true;
  input.maxLength = maximum;
  return input;
}
function requiredSelect(parent, id, label, options, preferred) {
  const select = selectOptions(options, preferred);
  select.required = true;
  labeledInput(parent, label, id, select);
  return select;
}

on("dispatch-task", "click", () => {
  if (!orchestratorIsOnline()) return;
  const from = boardView.state.orchestrator;
  const agents = onlineMembers().map(({ name }) => [name, name]);
  openBoardOperation("Dispatch work", "Dispatch task", "agent.dispatch", (fields) => {
    fields.append(element("p", "From " + from + " · " +
      (boardView.state.mode === "require_approval" ? "Approval required" : "Auto-start enabled")));
    requiredSelect(fields, "dispatch-recipient", "Recipient", agents, agents.find(([id]) => id !== from)?.[0]);
    requiredText(fields, "dispatch-goal", "Goal", 1024, true);
    requiredText(fields, "dispatch-done", "Done when", 1024, true);
    labeledArea(fields, "dispatch-artifacts", "Expected artifacts, one per line", "", 2);
  }, async (target) => {
    if (boardView.state.orchestrator !== from) throw new Error("The orchestrator changed. Reopen the dispatch form.");
    const result = await agentRpc("agent.dispatch", {
      from, to: valueOf("dispatch-recipient"), goal: valueOf("dispatch-goal").trim(), done_when: valueOf("dispatch-done").trim(),
      artifacts: argumentLines(valueOf("dispatch-artifacts")).map((line) => line.trim()).filter(Boolean),
    }, target);
    return result.kind === "proposed" ? "Task proposed for approval." : "Task dispatched.";
  });
});

function openFinishTask(task) {
  if (!task.claimed || !boardTaskIsActive(task)) return;
  openBoardOperation("Finish task", "Save task outcome", "agent.finish", (fields) => {
    fields.append(element("p", task.goal + " · " + task.to));
    requiredSelect(fields, "finish-outcome", "Outcome", [["completed", "Completed"], ["blocked", "Blocked"]]);
    requiredText(fields, "finish-result", "Result", 4096, true);
  }, async (target) => {
    if (!boardTaskIsActive(task)) throw new Error("This task is no longer active. Return to the board.");
    await agentRpc("agent.finish", {
      name: task.to, task: task.id, outcome: valueOf("finish-outcome"), result: valueOf("finish-result").trim(),
    }, target);
    return "Task finished.";
  });
}

on("send-agent-message", "click", () => {
  const online = onlineMembers().map(({ name }) => [name, name]);
  const all = boardView.state?.participants.map(({ name }) => [name, name]) ?? [];
  openBoardOperation("Send a message", "Send message", "agent.send", (fields) => {
    requiredSelect(fields, "message-from", "From", online, boardView.state.orchestrator);
    requiredSelect(fields, "message-recipient", "Recipient", all, valueOf("inbox-participant"));
    requiredText(fields, "message-text", "Message", 4096, true);
  }, async (target) => {
    await agentRpc("agent.send", {
      from: valueOf("message-from"), to: valueOf("message-recipient"), text: valueOf("message-text").trim(),
    }, target);
    return "Message sent.";
  });
});
function returnToAgentBoard(operation) {
  swapDialog("board-operation", "agent-board");
  const control = operation?.returnTarget;
  if (control?.isConnected && control.getClientRects().length && !control.disabled) {
    control.focus({ preventScroll: true });
  } else if (operation?.focus) {
    operation.focus();
  }
}
on("board-operation-back", "click", () => {
  if (!byId("board-operation").dataset.busy) returnToAgentBoard(boardView.operation);
});
on("board-operation", "cancel", (event) => {
  event.preventDefault();
  if (!byId("board-operation").dataset.busy) returnToAgentBoard(boardView.operation);
});
on("board-operation-form", "submit", (event) => {
  event.preventDefault();
  void inDialog("board-operation", "board-operation-status", event.submitter, async () => {
    const target = boardWorkspace();
    const operation = boardView.operation;
    if (!operation) return;
    const message = await operation.submit(target);
    await refreshBoard();
    returnToAgentBoard(operation);
    boardStatus(message);
    if (boardView.section === "inbox") void readInbox();
  });
});
function appendEventPage(prior, page, limit = 250) {
  const events = new Map((page.gap ? [] : prior.events).map((event) => [event.sequence, event]));
  for (const event of page.events) events.set(event.sequence, event);
  return { cursor: page.cursor, events: [...events.values()].slice(-limit) };
}
function describeAgentEvent(event) {
  switch (event.kind) {
    case "joined": return event.name + " joined";
    case "participant_left": return event.name + " left";
    case "orchestrator_selected": return event.name + " became orchestrator";
    case "approval_mode_changed": return event.mode === "require_approval" ? "Approval required" : "Auto-start enabled";
    case "task_proposed": return "Task proposed · " + event.task.goal + " → " + event.task.to;
    case "task_dispatched": return "Task dispatched · " + event.task.goal + " → " + event.task.to;
    case "task_claimed": return event.name + " claimed task " + event.task.slice(0, 8);
    case "task_finished": return event.name + " " + event.outcome + " task " + event.task.slice(0, 8) + " · " + event.result;
    case "task_rejected": return "Task rejected · " + event.to;
    case "task_cancelled": return "Task canceled · " + event.by;
    case "message": return event.from + " → " + event.to + " · " + event.text;
    default: return "Agent Board updated";
  }
}
async function readInbox() {
  const selected = valueOf("inbox-participant");
  const target = boardView.workspace;
  const load = ++boardView.inboxLoad;
  const prior = boardView.inbox.get(selected) ?? { cursor: 0, events: [] };
  if (!selected || target !== workspaceId) {
    byId("inbox-status").textContent = "Select a registered participant to open an inbox.";
    byId("inbox-list").replaceChildren();
    byId("inbox-tasks").replaceChildren();
    return;
  }
  try {
    const reply = await agentRpc("agent.inbox", { name: selected, after: prior.cursor }, target);
    if (load !== boardView.inboxLoad || selected !== valueOf("inbox-participant") || target !== boardView.workspace) return;
    const page = appendEventPage(prior, reply.messages);
    boardView.inbox.set(selected, page);
    byId("inbox-list").replaceChildren(...page.events.map((event) => element("li", describeAgentEvent(event))));
    byId("inbox-tasks").replaceChildren(...reply.tasks.map(({ goal, claimed }) => element("li", goal + " · " + (claimed ? "Claimed" : "Ready to claim"))));
    byId("inbox-status").textContent = reply.messages.gap ? "Earlier messages are no longer available. Showing the latest retained messages." :
      !page.events.length ? "This inbox has no messages." : page.events.length + (page.events.length === 1 ? " message" : " messages");
  } catch (error) {
    if (load === boardView.inboxLoad) byId("inbox-status").textContent = error.message;
  }
}
on("refresh-inbox", "click", () => void readInbox());
on("inbox-participant", "change", () => {
  writeBrowserPreference("inbox." + boardView.workspace, valueOf("inbox-participant"));
  void readInbox();
});
async function readTimeline() {
  const target = boardView.workspace;
  const load = ++boardView.timelineLoad;
  if (!target || target !== workspaceId) return;
  try {
    const { page } = await agentRpc("agent.timeline", { after: boardView.timeline.cursor }, target);
    if (load !== boardView.timelineLoad || target !== boardView.workspace) return;
    boardView.timeline = appendEventPage(boardView.timeline, page);
    byId("board-timeline-list").replaceChildren(...boardView.timeline.events.map((event) => element("li", describeAgentEvent(event))));
    byId("timeline-status").textContent = page.gap ? "Earlier events are no longer available. Showing the latest retained events." :
      !boardView.timeline.events.length ? "The Agent Board has no recorded events." : "";
  } catch (error) {
    if (load === boardView.timelineLoad) byId("timeline-status").textContent = error.message;
  }
}
on("refresh-timeline", "click", () => void readTimeline());

document.addEventListener("workbench:events", ({ detail }) => {
  if (!boardDialogOpen() || boardView.workspace !== workspaceId) return;
  const changed = detail.gap || detail.events.some(({ workspace_id: workspace, action }) => workspace === workspaceId && action.startsWith("agent."));
  if (changed) {
    void refreshBoard();
    if (boardView.section === "timeline") void readTimeline();
  }
});
document.addEventListener("workbench:workspace", () => {
  if (boardDialogOpen() && boardView.workspace === workspaceId && Date.now() - boardView.lastRead > 4500) {
    void refreshBoard();
  }
});

function boardDialogOpen() {
  return byId("agent-board").open || byId("board-operation").open;
}

function agentTerminalButton(agent) {
  const jump = button("Focus " + agent.name + " terminal", () => {
    if (!paneSummary(agent.pane)) return;
    byId("agent-board").close();
    setPane(agent.pane);
    focusTerminalCapture();
  }, "terminal.snapshot");
  jump.disabled = !agent.online || !paneSummary(agent.pane);
  return jump;
}

const planStatus = {
  waiting_for_plan: "Waiting for plan", awaiting_approval: "Awaiting approval", running: "In progress",
  completed: "Completed", cancelled: "Cancelled",
};
const planTaskStatus = {
  interrupted: "Interrupted", blocked: "Blocked", running: "In progress", ready: "Ready",
  waiting_on_prerequisites: "Waiting on prerequisites", waiting_for_assignee: "Waiting for assignee",
  waiting_for_writer: "Waiting for writer", done: "Done", cancelled: "Cancelled",
};
const planRpc = (action, fields, target = boardView.workspace) =>
  actionRpc(action, { workspace_id: target, ...fields }, "AgentPlan");

function planApply(command, target) {
  return planRpc("agent.plan.apply", { command }, target);
}

async function submitPlan(command, target) {
  try {
    await planApply(command, target);
  } catch (error) {
    await refreshBoard();
    throw error;
  }
}

function planText(label, value) {
  const row = element("div");
  row.append(element("dt", label), element("dd", value));
  return row;
}

function planTerminalRows(plan) {
  const people = element("ul");
  people.className = "plan-team";
  for (const name of new Set([plan.lead, ...plan.team])) {
    const agent = boardView.plans.participants.find((agent) => agent.name === name);
    const row = element("li");
    row.dataset.focusGroup = "plan-person-" + name;
    const role = name === plan.lead ? " · Lead" : "";
    row.append(element("span", name + role + " · " + (agent?.online ? "Online" : "Offline")));
    if (agent) row.append(agentTerminalButton(agent));
    people.append(row);
  }
  return people;
}

function planCli(plan) {
  const details = element("details");
  details.className = "plan-cli";
  details.open = boardView.openPlanCli === plan.id;
  details.addEventListener("toggle", () => {
    if (details.isConnected && details.open) boardView.openPlanCli = plan.id;
    else if (details.isConnected && boardView.openPlanCli === plan.id) boardView.openPlanCli = null;
  });
  const summary = element("summary", "Agent CLI");
  summary.dataset.focusKey = "agent-cli";
  details.append(summary);
  const claim = "claim " + plan.id + " ASSIGNEE";
  const report = "report " + plan.id + " TASK_ID ATTEMPT_ID ASSIGNEE ";
  const commands = [
    ["Lead checks the goal", "status"],
    ["Lead proposes tasks", "propose " + plan.id + " " + plan.revision + " " + plan.lead + " --file tasks.json"],
    ["Assignee claims ready work", claim],
    ["Assignee reports a result", report + "completed --file result.json"],
    ["Assignee reports a blocker", report + "blocked --file result.json"],
  ];
  const list = element("dl");
  for (const [label, command] of commands) {
    const entry = planText(label, "");
    entry.querySelector("dd").append(element("code", "daedalus-ctl agent plan " + command + " --workspace " + boardView.workspace));
    list.append(entry);
  }
  details.append(list);
  return details;
}

function appendPlanResult(parent, result) {
  parent.append(element("p", result.summary));
  if (!result.artifacts.length) return;
  const artifacts = element("ul");
  artifacts.setAttribute("aria-label", "Handoff artifacts");
  const labels = { git_commit: "Commit", workspace_path: "Path", test_summary: "Tests" };
  for (const { kind, value } of result.artifacts) {
    const item = element("li", (labels[kind] ?? kind) + " ");
    item.append(element("code", value));
    artifacts.append(item);
  }
  parent.append(artifacts);
}

function planTaskDetails(plan, task, active) {
  const { spec, attempts, recoveries, status } = task;
  const details = element("div");
  details.className = "plan-task-details";
  const facts = element("dl");
  const taskGoal = (id) => plan.tasks.find(({ spec }) => spec.id === id)?.spec.goal ?? id;
  facts.append(planText("Task ID", spec.id), planText("Done when", spec.done_when),
    planText("Prerequisites", spec.dependencies.map((id) => taskGoal(id) + " (" + id + ")").join(", ") || "None"));
  if (spec.expected_outputs.length) {
    const row = planText("Expected outputs", "");
    const list = element("ul");
    list.append(...spec.expected_outputs.map((output) => element("li", output)));
    row.querySelector("dd").append(list);
    facts.append(row);
  }
  details.append(facts);
  const handoffs = plan.tasks.filter(({ spec: prerequisite, status }) =>
    status === "done" && spec.dependencies.includes(prerequisite.id));
  if (handoffs.length) {
    details.append(element("h5", "Prerequisite results"));
    const results = element("ul");
    for (const prerequisite of handoffs) {
      const item = element("li");
      item.append(element("strong", prerequisite.spec.goal));
      const result = prerequisite.attempts.at(-1)?.result;
      if (result) appendPlanResult(item, result);
      results.append(item);
    }
    details.append(results);
  }
  if (attempts.length) {
    const log = element("ol");
    log.setAttribute("aria-label", "Attempt history");
    for (const [index, attempt] of attempts.entries()) {
      const row = element("li");
      const recovered = recoveries.filter(({ attempt_id }) => attempt_id === attempt.id);
      const outcome = attempt.outcome === "completed" ? "Done" : attempt.outcome === "blocked" ? "Blocked" :
        index < attempts.length - 1 || recovered.length ? "Interrupted" : planTaskStatus[status];
      row.append(element("strong", "Attempt " + (index + 1) + " · " + attempt.assignee + " · " + outcome));
      if (attempt.result) appendPlanResult(row, attempt.result);
      for (const recovery of recovered) {
        row.append(element("p", "Recovered for " + recovery.assignee + " · " + (originLabels[recovery.origin] ?? recovery.origin)));
      }
      log.append(row);
    }
    details.append(element("h5", "Attempt history"), log);
  }
  if (active && plan.status === "running" && ["blocked", "interrupted"].includes(status) && attempts.length) {
    const attempt = attempts.at(-1);
    const hold = spec.access === "write" && boardView.plans.write_holds.find(({ pane }) => pane === attempt.pane);
    if (hold) details.append(element("p", hold.can_confirm
      ? "The previous write terminal’s status is uncertain. Confirm that it stopped before recovering this task."
      : "Stop the previous write terminal or let it report a blocker before recovering this task."));
    const options = boardView.plans.participants.filter(({ name }) => plan.team.includes(name) || name === plan.lead);
    const controls = element("div");
    controls.className = "controls";
    const retry = button("Retry", () => openTaskRecovery(plan, task, attempt, [], hold), "agent.plan.apply");
    retry.disabled = (hold && !hold.can_confirm) || !options.some(({ name }) => name === spec.assignee);
    const others = options.filter(({ name }) => name !== spec.assignee);
    const reassign = button("Reassign", () => openTaskRecovery(plan, task, attempt, others, hold), "agent.plan.apply");
    reassign.disabled = (hold && !hold.can_confirm) || !others.length;
    controls.append(retry, reassign);
    details.append(controls);
  }
  return details;
}

function planTaskCard(plan, task, active, review = false) {
  const card = element("article");
  const key = plan.id + "/" + task.spec.id;
  card.dataset.focusGroup = key;
  card.append(element("h4", task.spec.goal));
  const meta = element("p");
  meta.className = "plan-meta";
  meta.append(document.createTextNode(task.spec.assignee + " · "),
    element("strong", task.spec.access === "write" ? "Write" : "Read-only"));
  card.append(meta);
  const open = boardView.expandedTask === key;
  if (!review) {
    const toggle = button(open ? "Hide details" : "Task details", () => {
      boardView.expandedTask = open ? null : key;
      renderPlanBoard();
    });
    toggle.setAttribute("aria-label", "Task details · " + task.spec.goal);
    toggle.setAttribute("aria-expanded", String(open));
    card.append(toggle);
  }
  if (open || review) card.append(planTaskDetails(plan, task, active));
  return card;
}

function planTaskGroups(plan, active, expanded) {
  const groups = element("div");
  groups.className = "plan-task-groups";
  const summary = element("ul");
  summary.className = "plan-counts";
  summary.setAttribute("aria-label", "Task progress");
  for (const [state, label] of Object.entries(planTaskStatus)) {
    const tasks = plan.tasks.filter(({ status }) => status === state);
    if (!tasks.length) continue;
    const title = label + " (" + tasks.length + ")";
    if (expanded) {
      const group = element("section");
      const cards = element("div");
      cards.className = "product-list";
      cards.append(...tasks.map((task) => planTaskCard(plan, task, active)));
      group.append(element("h3", title), cards);
      groups.append(group);
    } else summary.append(element("li", title));
  }
  return expanded ? groups : summary;
}

function renderPlan(plan, active) {
  const card = element("article");
  card.className = "plan-overview";
  card.dataset.focusGroup = plan.id;
  const open = boardView.expandedPlan === plan.id;
  const reviewing = active && plan.status === "awaiting_approval";
  const status = element("p", planStatus[plan.status]);
  status.className = "plan-status";
  card.append(element("h3", plan.goal), status);
  const team = plan.team.filter((name) => name !== plan.lead);
  if (!open) card.append(element("p", "Lead " + plan.lead + (team.length ? " · Team " + team.join(", ") : "")));
  if (plan.revision) card.append(element("p", "Revision " + plan.revision +
    (plan.approval ? " · Approved by " + (originLabels[plan.approval.origin] ?? plan.approval.origin) : "")));
  if (plan.feedback) card.append(element("p", "Feedback · " + plan.feedback));
  if (plan.cancellation_reason) card.append(element("p", "Reason · " + plan.cancellation_reason));
  if (active && plan.status === "waiting_for_plan") {
    const instruction = element("p");
    instruction.append(document.createTextNode("Lead checks the goal with "),
      element("code", "daedalus-ctl agent plan status --workspace " + boardView.workspace));
    card.append(instruction);
  }
  const expand = button(open ? "Hide plan details" : reviewing ? "Review revision " + plan.revision : "View plan details", () => {
    boardView.expandedPlan = open ? null : plan.id;
    renderPlanBoard();
  });
  expand.setAttribute("aria-expanded", String(open));
  expand.dataset.focusKey = "plan-details";
  if (!active) expand.setAttribute("aria-label", "Plan details · " + plan.goal);
  card.append(expand);
  if (open) {
    card.append(planTerminalRows(plan));
    if (reviewing) {
      const tasks = element("div");
      tasks.className = "product-list";
      tasks.append(...plan.tasks.map((task) => planTaskCard(plan, task, active, true)));
      card.append(tasks);
      const actions = element("div");
      actions.className = "controls";
      const update = { plan_id: plan.id, revision: plan.revision };
      const approve = button("Approve revision " + plan.revision, (event) => {
        void inDialog("agent-board", "board-status", event.currentTarget, async () => {
          await submitPlan({ kind: "approve", ...update }, boardWorkspace());
          await refreshBoard();
          boardStatus("Revision " + plan.revision + " approved.");
        });
      }, "agent.plan.apply");
      approve.className = "primary";
      actions.append(approve, button("Send back", () => {
        openPlanOperation("Send back revision " + plan.revision, "Send back", (fields) =>
          requiredText(fields, "plan-feedback", "Feedback", 2048, true),
        () => ({ kind: "send_back", ...update, note: valueOf("plan-feedback").trim() }), "Revision sent back to the lead.");
      }, "agent.plan.apply"));
      card.append(actions);
    } else if (plan.tasks.length) card.append(planTaskGroups(plan, active, true));
    if (active) {
      card.append(planCli(plan));
      card.append(button("Cancel plan", () => openPlanOperation("Cancel plan", "Cancel plan", (fields) => {
        fields.append(element("p", "Cancellation stops new claims. Use the terminal controls to stop any running processes."));
        requiredText(fields, "plan-cancel-reason", "Reason", 2048, true);
      }, () => ({ kind: "cancel", plan_id: plan.id, revision: plan.revision, reason: valueOf("plan-cancel-reason").trim() }),
      "Plan cancelled."), "agent.plan.apply"));
    }
  } else if (plan.tasks.length && !reviewing) card.append(planTaskGroups(plan, active, false));
  return card;
}

function renderPlanBoard() {
  const { plans, planError, expandedPlan, expandedTask, showPlanHistory } = boardView;
  const online = planOnlineMembers();
  const newGoal = byId("board-new-goal");
  newGoal.disabled = !plans || Boolean(planError) || Boolean(plans.active) || !online.length;
  byId("board-new-goal-status").textContent = planError ? "Goal plans are unavailable." : !plans ? "" : plans.active
    ? "This workspace already has an active goal." : !online.length ? "Register an online participant to start a goal." : "";
  stableList(byId("board-plan"), JSON.stringify([plans, planError, expandedPlan, expandedTask, showPlanHistory,
    activeWorkspace?.panes.map(({ id }) => id)]), () => {
    if (!plans) return [element("p", planError ? "Goal plans unavailable · " + planError : "Loading goal plan…")];
    const nodes = plans.active ? [renderPlan(plans.active, true)] : [];
    if (planError) nodes.unshift(element("p", "Could not refresh goal plans · " + planError));
    for (const hold of plans.write_holds) {
      const current = plans.active?.tasks.some(({ spec, attempts, status }) => spec.access === "write" &&
        ["running", "interrupted"].includes(status) && attempts.at(-1)?.pane === hold.pane);
      if (current) continue;
      const notice = element("div");
      notice.className = "plan-overview";
      notice.dataset.focusGroup = hold.pane;
      notice.append(element("p", hold.can_confirm
        ? "The previous write terminal’s status is uncertain. Confirm that it stopped to release new write tasks."
        : "A previous write terminal is still running. Stop it in the terminal controls to release new write tasks."));
      if (hold.can_confirm) notice.append(button("Confirm terminal stopped", () => {
        openPlanOperation("Confirm terminal stopped", "Confirm stopped", (fields) => {
          fields.append(element("p", "Confirm that the write process in terminal " + hold.pane + " has stopped."));
        }, () => ({ kind: "confirm_stopped", pane: hold.pane }), "Write hold released.");
      }, "agent.plan.apply"));
      nodes.push(notice);
    }
    if (plans.history.length) {
      const history = button(showPlanHistory ? "Hide plan history" : "Plan history", () => {
        boardView.showPlanHistory = !showPlanHistory;
        renderPlanBoard();
      });
      history.dataset.focusKey = "plan-history";
      history.setAttribute("aria-expanded", String(showPlanHistory));
      nodes.push(history);
      if (showPlanHistory) nodes.push(...plans.history.map((plan) => renderPlan(plan, false)));
    }
    return nodes;
  });
}

function planOnlineMembers() {
  return boardView.plans?.participants.filter(({ online }) => online) ?? [];
}

function openPlanOperation(title, label, build, command, message) {
  openBoardOperation(title, label, "agent.plan.apply", build, async (target) => {
    await submitPlan(command(), target);
    return message;
  });
  boardView.operation.focus = () => {
    const plan = byId("board-plan");
    (plan.querySelector("[data-focus-key='plan-details']") ?? byId("reload-board")).focus({ preventScroll: true });
  };
}

on("board-new-goal", "click", () => {
  const online = planOnlineMembers();
  if (!online.length || boardView.plans.active) return;
  const plan_id = crypto.randomUUID();
  const names = online.map(({ name }) => [name, name]);
  const preferred = boardView.plans.lead ?? boardView.state?.orchestrator;
  const teammates = [];
  let lead;
  openBoardOperation("New goal", "Create goal", "agent.plan.apply", (fields) => {
    requiredText(fields, "plan-goal", "Goal", 4096, true);
    lead = requiredSelect(fields, "plan-lead", "Lead", names, preferred);
    const team = element("fieldset");
    team.append(element("legend", "Teammates"));
    for (const [name] of names) {
      const label = element("label");
      label.className = "checkbox";
      const choice = element("input");
      choice.type = "checkbox";
      choice.value = name;
      teammates.push(choice);
      label.append(choice, document.createTextNode(" " + name));
      team.append(label);
    }
    const updateChoices = () => {
      for (const choice of teammates) {
        choice.disabled = choice.value === lead.value;
        choice.closest("label").hidden = choice.disabled;
      }
      team.hidden = teammates.length < 2;
    };
    lead.addEventListener("change", updateChoices);
    updateChoices();
    fields.append(team);
  }, async (target) => {
    const team = teammates.filter(({ checked, disabled }) => checked && !disabled).map(({ value }) => value);
    await submitPlan({ kind: "create", plan_id, goal: valueOf("plan-goal").trim(), lead: lead.value, team }, target);
    selectBoardSection("tasks");
    return "Goal submitted.";
  });
  boardView.operation.focus = () => byId("reload-board").focus({ preventScroll: true });
});

function openTaskRecovery(plan, task, attempt, alternatives, hold) {
  const reassign = alternatives.length > 0;
  const verb = reassign ? "Reassign" : "Retry";
  openPlanOperation(verb + " task", verb, (fields) => {
    fields.append(element("p", task.spec.goal));
    if (reassign) requiredSelect(fields, "plan-reassign", "New assignee",
      alternatives.map(({ name, online }) => [name, name + (online ? "" : " · Offline")]));
    if (hold?.can_confirm) {
      const label = element("label");
      label.className = "checkbox";
      const confirm = element("input");
      confirm.id = "plan-confirm-stopped";
      confirm.type = "checkbox";
      confirm.required = true;
      label.append(confirm, document.createTextNode(" I confirm the previous write terminal has stopped."));
      fields.append(label);
    }
  }, () => ({
    kind: "recover", plan_id: plan.id, task_id: task.spec.id, attempt_id: attempt.id,
    assignee: reassign ? valueOf("plan-reassign") : null,
    confirm_stopped: Boolean(byId("plan-confirm-stopped")?.checked),
  }), reassign ? "Task reassigned." : "Task returned to the claim queue.");
}

let statusTarget;
on("open-status-editor", "click", () => {
  statusTarget = workspaceId;
  byId("publish-status-form").reset();
  byId("status-editor-feedback").textContent = "";
  renderStatusEditor();
  swapDialog("workspace-menu", "status-editor");
});
function renderStatusEditor() {
  if (statusTarget !== workspaceId || !activeWorkspace) return;
  const eligible = eligibleAgentPanes();
  const select = byId("status-agent-pane");
  fillSelect(select, eligible.map(({ id, launch_preset: preset }, index) => [id, (preset ?? "Agent") + " " + (index + 1)]));
  byId("submit-agent-state").disabled = !eligible.length;
  const statuses = activeWorkspace.external_statuses;
  const parent = byId("clear-status-controls");
  stableList(parent, JSON.stringify(statuses), () => {
    const clear = (source, label) => button(label, (event) => {
      void inDialog("status-editor", "status-editor-feedback", event.currentTarget, async () => {
        if (statusTarget !== workspaceId) throw new Error("Open this form in the workspace that owns the status.");
        await execute("status.clear", { workspace_id: statusTarget, source });
        await refreshWorkspace(true);
        renderStatusEditor();
        byId("status-editor-feedback").textContent = "Status cleared.";
      });
    }, "status.clear");
    return statuses.length
      ? [...statuses.map(({ source, label }) => clear(source, "Clear " + label + " · " + source)), clear(null, "Clear all external statuses")]
      : [element("p", "No external status has been published.")];
  });
}
on("publish-status-form", "submit", (event) => {
  event.preventDefault();
  void inDialog("status-editor", "status-editor-feedback", event.submitter, async () => {
    if (statusTarget !== workspaceId) throw new Error("Open this form in the workspace that owns the status.");
    await execute("status.publish", {
      workspace_id: statusTarget, source: valueOf("external-status-source").trim(), level: valueOf("external-status-level"),
      label: valueOf("external-status-label").trim(), detail: valueOf("external-status-detail").trim() || null,
    });
    await refreshWorkspace(true);
    renderStatusEditor();
    byId("status-editor-feedback").textContent = "Status published.";
  });
});
on("agent-state-form", "submit", (event) => {
  event.preventDefault();
  void inDialog("status-editor", "status-editor-feedback", event.submitter, async () => {
    const pane = valueOf("status-agent-pane");
    if (statusTarget !== workspaceId || !eligibleAgentPanes().some(({ id }) => id === pane)) {
      throw new Error("Select an available agent terminal.");
    }
    await execute("status.set_agent", { pane_id: pane, state: valueOf("status-agent-state") });
    await refreshWorkspace(true);
    byId("status-editor-feedback").textContent = "Agent state updated.";
  });
});
document.addEventListener("workbench:workspace", () => {
  if (byId("status-editor").open) renderStatusEditor();
});

let journal;
let journalSelection;
function showJournal() {
  if (!workspaceId) return;
  journal = { workspace: workspaceId, cursor: null, entries: [], loading: false };
  byId("journal-list").replaceChildren();
  byId("journal-status").textContent = "Loading workspace activity…";
  showDialog("workspace-journal");
  void refreshJournal();
}
on("open-activity", "click", showJournal);
on("refresh-journal", "click", () => void refreshJournal());
async function refreshJournal() {
  const expected = journal;
  if (!expected || expected.workspace !== workspaceId || expected.loading) return;
  expected.loading = true;
  try {
    const page = await actionRpc("workspace.activity", { workspace_id: expected.workspace, after: expected.cursor }, "Activity");
    if (expected !== journal || expected.workspace !== workspaceId) return;
    expected.cursor = page.cursor;
    expected.entries = [...(page.gap ? [] : expected.entries), ...page.entries].slice(-250);
    byId("journal-list").replaceChildren(...expected.entries.slice().reverse().map(activityRow));
    byId("journal-status").textContent = page.gap ? "Earlier activity is no longer available. Showing the latest retained entries." :
      !expected.entries.length ? "This workspace has no recorded activity." : "";
  } catch (error) {
    if (expected === journal) byId("journal-status").textContent = error.message;
  } finally { expected.loading = false; }
}
function describeActivity(kind, data) {
  switch (kind) {
    case "AgentOutput": return "Agent output";
    case "Agent": return "Agent state · " + data.state.replaceAll("_", " ");
    case "Command": return roleLabels[data.role] + " command · exit " + data.exit_code;
    case "Exit": return roleLabels[data.role] + " exited" + (data.exit_code == null ? "" : " · exit " + data.exit_code);
    case "Ports": return "Bound ports · " + data.bound;
    case "Containers": return "Containers · " + data.total + " total, " + data.unhealthy + " unhealthy";
    case "Git": return "Git status changed";
    case "External": return "External status · " + data.level;
    case "ExternalCleared": return "External status cleared";
    default: return "Workspace updated";
  }
}
function activityRow(entry) {
  const [kind, data] = typeof entry.kind === "string" ? [entry.kind, {}] : Object.entries(entry.kind)[0];
  const item = element("li");
  const time = element("time", new Date(entry.at_ms).toLocaleString());
  time.dateTime = new Date(entry.at_ms).toISOString();
  item.append(time, document.createTextNode(" · " + describeActivity(kind, data)));
  if (data?.pane_id && paneSummary(data.pane_id)) {
    item.append(document.createTextNode(" "), button(kind === "AgentOutput" ? "View recorded output" : "Focus terminal", () => {
      byId("workspace-journal").close();
      journalSelection = kind === "AgentOutput" ? { target: data.pane_id, row: data.abs_row, history: data.history_generation } : null;
      setPane(data.pane_id);
      applyJournalSelection();
      focusTerminalCapture();
    }, "terminal.scrollback"));
  }
  return item;
}
function applyJournalSelection() {
  const selected = journalSelection;
  const grid = terminal.grid;
  if (!selected || !grid || selected.target !== paneId) return;
  journalSelection = null;
  if (selected.history !== grid.history_generation) {
    announce("The terminal no longer retains that output.", true);
    return;
  }
  const bottom = grid.rows_data.at(-1)?.abs_row;
  if (bottom == null || selected.row > bottom || bottom - selected.row >= grid.scrollback_len + grid.rows) {
    announce("The terminal no longer retains that output.", true);
    return;
  }
  if (grid.rows_data.some(({ abs_row }) => abs_row === selected.row)) followLive();
  else void showHistory(bottom - selected.row - Math.floor(grid.rows / 2));
}
document.addEventListener("workbench:grid", applyJournalSelection);
