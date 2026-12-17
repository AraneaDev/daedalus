# Daedalus v2 actions

Run `daedalus-ctl rpc list --version 2` for the complete action schemas.
Mutations require a UUID in the envelope's `request_id`.
Client-local operations also require the target `session_id` and return a private receipt.
Poll `client.request.status` with that receipt to read the outcome.
All successful replies include an event cursor.

| Action | Effect | Request fields | Result |
| --- | --- | --- | --- |
| `agent.approve` | Write | `task`, `workspace_id` | `AgentBus` |
| `agent.board` | Read | `workspace_id` | `AgentBus` |
| `agent.cancel` | Write | `from`, `task`, `workspace_id` | `AgentBus` |
| `agent.claim` | Write | `name`, `workspace_id` | `AgentBus` |
| `agent.dispatch` | Write | `artifacts`, `done_when`, `from`, `goal`, `to`, `workspace_id` | `AgentBus` |
| `agent.dispatch_checked` | Write | `artifacts`, `done_when`, `expected_mode`, `from`, `goal`, `to`, `workspace_id` | `AgentBus` |
| `agent.finish` | Write | `name`, `outcome`, `result`, `task`, `workspace_id` | `AgentBus` |
| `agent.inbox` | Read | `after`, `name`, `workspace_id` | `AgentBus` |
| `agent.join` | Write | `client` (optional), `deliver_brief` (optional), `model` (optional), `name`, `pane`, `workspace_id` | `AgentBus` |
| `agent.leave` | Write | `name`, `workspace_id` | `AgentBus` |
| `agent.list` | Read | `workspace_id` | `AgentBus` |
| `agent.peek_inbox` | Read | `pane`, `workspace_id` | `AgentBus` |
| `agent.plan.apply` | Write | `command`, `workspace_id` | `AgentPlan` |
| `agent.plan.get` | Read | `workspace_id` | `AgentPlan` |
| `agent.read_inbox` | Write | `name`, `workspace_id` | `AgentBus` |
| `agent.reject` | Write | `task`, `workspace_id` | `AgentBus` |
| `agent.request` | Write | `client`, `from`, `model` (optional), `reason`, `role`, `workspace_id` | `AgentBus` |
| `agent.request.decline` | Write | `reason` (optional), `request`, `workspace_id` | `AgentTeam` |
| `agent.request.start` | Write | `agent` (optional), `cols`, `request`, `rows`, `workspace_id` | `AgentTeam` |
| `agent.select_orchestrator` | Write | `name`, `workspace_id` | `AgentBus` |
| `agent.send` | Write | `from`, `text`, `to`, `workspace_id` | `AgentBus` |
| `agent.set_approval_mode` | Write | `mode`, `workspace_id` | `AgentBus` |
| `agent.set_nudges` | Write | `enabled`, `name`, `workspace_id` | `AgentBus` |
| `agent.start` | Write | `agents`, `cols`, `rows`, `workspace_id` | `AgentTeam` |
| `agent.timeline` | Read | `after`, `workspace_id` | `AgentBus` |
| `app.open_editor` | Write | `column` (optional), `line` (optional), `path` | `client_receipt` |
| `app.open_url` | Write | `url` | `client_receipt` |
| `automation.lifetime` | Write | `helper`, `stop_with_parent`, `workspace_id` | `automation` |
| `automation.rule` | Write | `rule`, `workspace_id` | `automation` |
| `automation.saved` | Read | `workspace_id` | `automation` |
| `automation.status` | Read | `workspace_id` | `automation` |
| `changes.commit_all` | Write | `confirmed`, `message`, `pane_id`, `revision`, `workspace_id` | `committed` |
| `changes.diff` | Read | `pane_id`, `path`, `revision`, `section`, `workspace_id` | `file_preview` |
| `changes.list` | Read | `pane_id`, `workspace_id` | `changes` |
| `client.request.status` | Read | `receipt` | `client_status` |
| `client.sessions.list` | Read | None | `client_sessions` |
| `clipboard.read_text` | Write | None | `client_receipt` |
| `clipboard.write_text` | Write | `text` | `client_receipt` |
| `feedback.draft` | Write | `origin`, `text` | `client_receipt` |
| `file.pick_open` | Write | `kind` | `client_receipt` |
| `file.pick_save` | Write | `basename`, `kind`, `text` | `client_receipt` |
| `files.list` | Read | `offset`, `pane_id`, `relative` (optional), `workspace_id` | `files` |
| `files.preview` | Read | `pane_id`, `relative`, `workspace_id` | `file_preview` |
| `notification.show` | Write | `body`, `corner` (optional), `event_id`, `sound` (optional), `title` | `client_receipt` |
| `pane.view` | Write | `pane_id`, `revision`, `workspace_id`, `zoom` (optional) | `client_receipt` |
| `recovery.clear` | Write | `workspace_id` | `Ok` |
| `recovery.discard` | Write | `pane_id`, `workspace_id` | `Ok` |
| `recovery.group` | Write | `cols`, `rows`, `selected`, `workspace_id` | `recovered` |
| `recovery.history` | Write | `enabled`, `workspace_id` | `Ok` |
| `recovery.list` | Read | `workspace_id` | `recovery` |
| `recovery.open` | Write | `cols`, `pane_id`, `resume`, `rows`, `workspace_id` | `PaneSpawned` |
| `session.inspect` | Read | None | `session` |
| `settings.get` | Read | `workspace_id` | `Workbench` |
| `settings.update` | Write | `document`, `revision`, `scope` (optional), `workspace_id` | `Workbench` or `WorkbenchConflict` |
| `setup.inspect` | Read | `executables`, `root_dir` | `SetupInspection` |
| `setup.install` | Write | `argv`, `cols`, `rows`, `workspace_id` | `PaneSpawned` |
| `setup.launch_assignment` | Write | `cols`, `expected`, `rows`, `workspace_id` | `PaneSpawned` |
| `setup.launch_reviewed` | Write | `cols`, `expected`, `launch`, `rows`, `workspace_id` | `setup` |
| `setup.launch_runner` | Write | `cols`, `expected`, `rows`, `workspace_id` | `PaneSpawned` |
| `setup.save_and_launch` | Write | `assignments`, `cols`, `expected`, `launch`, `rows`, `workspace_id` | `setup` |
| `sharing.apply_creation` | Write | `preview` | `WorkbenchCreated` |
| `sharing.apply_import` | Write | `expected_assignments`, `incoming`, `linked`, `resolutions`, `revision`, `workspace_id` | `Workbench` or `WorkbenchConflict` |
| `sharing.export` | Read | `workspace_id` | `WorkbenchToml` |
| `sharing.preview_creation` | Read | `linked`, `root_dir`, `source` | `WorkspaceCreationPreview` |
| `sharing.preview_import` | Read | `linked`, `source`, `workspace_id` | `WorkspaceImportPreview` |
| `sharing.repo_status` | Read | `workspace_id` | `WorkspaceRepoStatus` |
| `sharing.resolve_import` | Read | `incoming`, `linked`, `resolutions`, `revision`, `workspace_id` | `WorkspaceImportPreview` |
| `status.clear` | Write | `source` (optional), `workspace_id` | `Ok` |
| `status.publish` | Write | `detail` (optional), `label`, `level`, `source`, `workspace_id` | `Ok` |
| `status.set_agent` | Write | `pane_id`, `state` | `Ok` |
| `team.shape.delete` | Write | `name` | `AgentTeam` |
| `team.shape.save` | Write | `shape` | `AgentTeam` |
| `team.shapes` | Read | None | `AgentTeam` |
| `team.start` | Write | `agents`, `cols`, `extra_agents`, `goal` (optional), `name`, `rows`, `workspace_id` | `AgentTeam` |
| `team.stop` | Write | `workspace_id` | `AgentTeam` |
| `team.worktree.remove` | Write | `close_agent`, `confirm_unmerged`, `confirmed_changes`, `delete_branch`, `path`, `reviewed_worktree` (optional), `workspace_id` | `AgentTeam` |
| `team.worktree.remove_clean` | Write | `workspace_id` | `AgentTeam` |
| `team.worktrees` | Read | `workspace_id` | `AgentTeam` |
| `terminal.close` | Write | `pane_id` | `Ok` |
| `terminal.failure_trace` | Read | `pane_id` | `FailureTrace` |
| `terminal.forward_failure` | Write | `agent_pane_id`, `runner_pane_id` | `forwarded` |
| `terminal.input` | Write | `pane_id`, `submit`, `text` | `Ok` |
| `terminal.move_pane` | Write | `destination`, `destination_revision`, `pane_id`, `revision`, `workspace_id` | `task_trees` |
| `terminal.new_shell` | Write | `cols`, `cwd` (optional), `rows`, `sibling` (optional), `workspace_id` | `PaneSpawned` |
| `terminal.paste` | Write | `pane_id`, `text` | `Ok` |
| `terminal.paste_image` | Write | `pane_id`, `png`, `workspace_id` | `Ok` |
| `terminal.place_pane` | Write | `destination`, `pane_id`, `revision`, `workspace_id` | `pane_placed` |
| `terminal.preview_image` | Read | `path`, `workspace_id` | `ImagePreview` |
| `terminal.records` | Read | `workspace_id` | `records` |
| `terminal.replace_agent` | Write | `cols`, `command` (optional), `old_pane_id` (optional), `rows`, `workspace_id` | `PaneSpawned` |
| `terminal.resize` | Write | `cols`, `pane_id`, `rows` | `Ok` |
| `terminal.save_records` | Write | `kept` (optional), `labels` (optional), `pane_id`, `remove`, `revision`, `workspace_id` | `records` |
| `terminal.save_task_trees` | Write | `layout`, `workspace_id` | `task_trees` |
| `terminal.save_tasks` | Write | `tasks`, `workspace_id` | `tasks` |
| `terminal.scrollback` | Read | `count`, `offset_from_bottom`, `pane_id` | `ScrollbackRows` |
| `terminal.scrollback_at` | Read | `abs_row`, `count`, `history_generation`, `pane_id` | `ScrollbackAt` |
| `terminal.search` | Read | `case_sensitive`, `pane_id`, `query` | `SearchMatches` |
| `terminal.send_bytes` | Write | `data`, `pane_id` | `Ok` |
| `terminal.set_pinned` | Write | `pane_id`, `pinned`, `workspace_id` | `Ok` |
| `terminal.snapshot` | Read | `pane_id` | `Snapshot` |
| `terminal.spawn` | Write | `cols`, `command` (optional), `env`, `role`, `rows`, `shell` (optional), `workspace_id` | `PaneSpawned` |
| `terminal.take_resize_ownership` | Write | `pane_id` | `resize_owner` |
| `terminal.task_trees` | Read | `workspace_id` | `task_trees` |
| `terminal.tasks` | Read | `workspace_id` | `tasks` |
| `terminal.updates` | Read | `after` (optional), `pane_id` | `terminal` |
| `widget.activate` | Write | `action_id` (optional), `cols`, `revision`, `rows`, `widget`, `workspace_id` | `WidgetAction` |
| `widget.create` | Write | `revision`, `widget`, `workspace_id` | `Workbench` or `WorkbenchConflict` |
| `widget.duplicate` | Write | `new_id`, `revision`, `widget_id`, `workspace_id` | `Workbench` or `WorkbenchConflict` |
| `widget.invoke` | Write | `action_id`, `revision`, `widget`, `workspace_id` | `WidgetAction` |
| `widget.move` | Write | `position`, `revision`, `widget_id`, `workspace_id` | `Workbench` or `WorkbenchConflict` |
| `widget.pin` | Write | `pinned`, `revision`, `widget_id`, `workspace_id` | `Workbench` or `WorkbenchConflict` |
| `widget.preview` | Read | `definition`, `name`, `workspace_id` | `WidgetResult` |
| `widget.refresh` | Write | `widget`, `workspace_id` | `WidgetResults` |
| `widget.remove` | Write | `revision`, `widget_id`, `workspace_id` | `Workbench` or `WorkbenchConflict` |
| `widget.results` | Read | `workspace_id` | `WidgetResults` |
| `widget.template.decode` | Read | `text` | `WidgetTemplate` |
| `widget.template.encode` | Read | `template` | `WorkbenchToml` |
| `widget.template.list` | Read | None | `WidgetLibrary` |
| `widget.template.update` | Write | `revision`, `templates` | `WidgetLibrary` or `WidgetLibraryConflict` |
| `widget.update` | Write | `revision`, `widget`, `workspace_id` | `Workbench` or `WorkbenchConflict` |
| `workspace.activity` | Read | `after` (optional), `workspace_id` | `Activity` |
| `workspace.close` | Write | `compose_down`, `force_remove_worktree`, `remove_clean_team_worktrees`, `remove_worktree`, `reviewed_team_worktrees` (optional), `workspace_id` | `Ok` |
| `workspace.create` | Write | `env`, `name`, `root_dir` | `WorkspaceCreated` |
| `workspace.create_and_provision` | Write | `env` (optional), `name`, `options`, `root_dir` | `provisioned` |
| `workspace.create_manual` | Write | `name`, `root_dir` | `WorkspaceCreated` |
| `workspace.inspect` | Read | `workspace_id` | `workspace` |
| `workspace.list` | Read | None | `Workspaces` |
| `workspace.provision` | Write | `options`, `workspace_id` | `provisioned` |
| `workspace.recent` | Read | None | `RecentProjects` |
| `workspace.run_manifest_action` | Write | `action_id`, `workspace_id` | `Ok` |
| `workspace.set_project_order` | Write | `repositories` | `Ok` |
| `workspace.start` | Write | `options`, `workspace_id` | `provisioned` |
| `workspace.state` | Read | `workspace_id` | `WorkspaceResolved` |
| `workspace.stop` | Write | `workspace_id` | `Ok` |
| `worktree.create` | Write | `branch`, `intent`, `options`, `repo_dir` | `provisioned` |
| `worktree.list` | Read | `repo_dir` | `Worktrees` |
