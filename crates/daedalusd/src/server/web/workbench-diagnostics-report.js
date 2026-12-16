const actionLabels = {
  "automation.rule": "Updated automation rule", "automation.lifetime": "Updated helper lifetime",
  "workspace.create_manual": "Opened workspace", "workspace.create": "Opened workspace",
  "workspace.create_and_provision": "Created workspace",
  "workspace.close": "Closed workspace", "workspace.set_project_order": "Reordered projects",
  "workspace.stop": "Stopped workspace", "workspace.start": "Started workspace",
  "recovery.group": "Recovered terminals",
  "recovery.open": "Recovered terminal", "recovery.discard": "Discarded saved terminal",
  "recovery.history": "Changed terminal history recording", "recovery.clear": "Cleared saved terminal history",
  "workspace.provision": "Started default terminals",
  "worktree.create": "Opened worktree", "setup.save_and_launch": "Saved terminal setup",
  "setup.launch_assignment": "Started saved terminal",
  "setup.launch_reviewed": "Launched terminal assignments", "setup.launch_runner": "Started saved runner",
  "setup.install": "Started installer",
  "terminal.save_task_trees": "Changed task layout",
  "notification.show": "Requested a custom notification",
  "feedback.draft": "Prepared a feedback draft",
  "pane.view": "Changed a terminal view",
  "terminal.save_records": "Changed terminal records",
  "terminal.place_pane": "Moved a shell",
  "terminal.move_pane": "Moved a shell to another workspace",
  "terminal.save_tasks": "Changed terminal tasks", "terminal.new_shell": "Opened shell",
  "terminal.paste_image": "Pasted image path",
  "terminal.spawn": "Started terminal", "terminal.close": "Closed terminal",
  "terminal.set_pinned": "Changed terminal pin",
  "terminal.input": "Sent terminal input", "terminal.send_bytes": "Sent terminal input",
  "terminal.paste": "Pasted terminal input", "terminal.resize": "Resized terminal",
  "terminal.take_resize_ownership": "Took control of terminal size", "terminal.replace_agent": "Replaced agent",
  "terminal.forward_failure": "Forwarded failure", "workspace.run_manifest_action": "Ran project action",
  "settings.update": "Updated shared settings",
  "widget.create": "Added widget", "widget.update": "Updated widget", "widget.duplicate": "Duplicated widget",
  "widget.remove": "Removed widget", "widget.move": "Moved widget", "widget.pin": "Changed widget pin",
  "widget.refresh": "Refreshed widget", "widget.activate": "Ran widget action", "widget.invoke": "Ran widget action",
  "widget.template.update": "Updated widget templates",
  "sharing.apply_import": "Imported workspace settings", "sharing.apply_creation": "Created workspace from shared settings",
  "agent.join": "Registered participant", "agent.leave": "Removed participant",
  "agent.select_orchestrator": "Selected orchestrator", "agent.set_approval_mode": "Updated approval mode",
  "agent.dispatch": "Requested task", "agent.dispatch_checked": "Requested task",
  "agent.approve": "Approved task", "agent.reject": "Rejected task",
  "agent.claim": "Claimed task", "agent.finish": "Finished task", "agent.cancel": "Canceled task", "agent.send": "Sent agent message", "agent.set_nudges": "Changed agent nudges",
  "agent.plan.apply": "Updated goal plan",
  "team.start": "Started team", "team.stop": "Stopped team", "agent.start": "Started agent",
  "agent.request": "Requested agent", "agent.request.start": "Started requested agent",
  "agent.request.decline": "Declined agent request",
  "team.worktree.remove": "Removed team worktree",
  "team.worktree.remove_clean": "Removed clean team worktrees",
  "team.shape.save": "Saved team shape", "team.shape.delete": "Deleted team shape",
  "status.publish": "Published external status", "status.clear": "Cleared external status", "status.set_agent": "Updated agent state",
};
export const originLabels = {
  daemon_rpc: "Daemon RPC", desktop_declared: "Desktop (declared)", cli_declared: "CLI (declared)",
  http: "HTTP", human_authenticated: "Human (authenticated)",
  automation_authenticated: "Automation (authenticated)", daemon_background: "Daemon (background)",
  local_hook: "Local status hook",
};

export const persistenceDescriptions = {
  TemporarySnapshotRejected: "Workspace changes are temporary. Repair the rejected snapshot and restart the daemon.",
  Durable: "Workspace changes are saved.",
  NotConfigured: "Workspace persistence is not configured.",
};

export function recentWorkspaceActions(events, workspace) {
  return events.filter((event) => event.workspace_id === workspace).slice(-10).reverse();
}

export function activityLabel({ action, origin }) {
  return (actionLabels[action] ?? action) + " · " + (originLabels[origin] ?? "Unknown");
}

export function diagnosticsSections(session, state, events) {
  const sections = [];
  const sessionLines = [
    "Connection · Connected",
    Object.hasOwn(persistenceDescriptions, session.persistence_health)
      ? persistenceDescriptions[session.persistence_health] : "Workspace persistence health is unavailable.",
    "Session origin · " + (originLabels[session.origin] ?? "Unknown"),
    "Session ID · " + session.session_id,
  ];
  sections.push(["Daemon session", sessionLines, "activity"]);
  if (state) {
    const activityLines = recentWorkspaceActions(events, state.workspace.id).map(activityLabel);
    sections.push(["Recent workspace activity", activityLines.length ? activityLines : ["No workbench activity has been recorded."], "history"]);
  }
  if (state) {
    const { workspace, board } = state;
    sections.push(["Workspace", [
      [workspace.name, workspace.root_dir].filter(Boolean).join(" · "),
      "Workspace ID · " + workspace.id,
      "Workbench revision · " + state.workbench_revision,
      "Open terminals · " + workspace.panes.length,
      "Agent board · " + board.participants + " participants, " + board.proposals + " proposals, " + board.tasks + " tasks",
    ], "folder"]);
  }
  return sections;
}
