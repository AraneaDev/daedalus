use super::DaedalusApp;
use daedalus_proto::{PaneId, PaneStatus, WorkspaceId};

#[derive(Default)]
pub(super) struct SetupInstaller {
    pane: Option<PaneId>,
    awaiting_snapshot: bool,
    navigation: Option<u64>,
    pub(super) review_available: bool,
    pub(super) feedback: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
enum InstallerRecovery {
    Resume(WorkspaceId, PaneId),
    Finished(PaneId, Option<i32>),
}

impl SetupInstaller {
    pub(super) fn is_running(&self) -> bool {
        self.pane.is_some()
    }

    pub(super) fn wait_for_snapshot(&mut self) -> bool {
        self.awaiting_snapshot = self.is_running();
        self.awaiting_snapshot
    }

    fn reconnect(
        &mut self,
        workspace: Option<WorkspaceId>,
        status: impl FnOnce(WorkspaceId, PaneId) -> Option<PaneStatus>,
    ) -> Option<InstallerRecovery> {
        if !std::mem::take(&mut self.awaiting_snapshot) {
            return None;
        }
        let (workspace, pane) = workspace.zip(self.pane)?;
        Some(match status(workspace, pane) {
            Some(PaneStatus::Exited { code }) => InstallerRecovery::Finished(pane, code),
            None => InstallerRecovery::Finished(pane, None),
            Some(_) => InstallerRecovery::Resume(workspace, pane),
        })
    }

    fn finish(&mut self, pane: PaneId, code: Option<i32>) -> bool {
        if self.awaiting_snapshot || self.pane != Some(pane) {
            return false;
        }
        self.pane = None;
        self.feedback = Some(match code {
            Some(0) => "Installer finished. Tool availability refreshed.".into(),
            Some(code) => format!("Installer exited {code}. See Setup installer for its output."),
            None => "Setup terminal closed. Tool availability refreshed.".into(),
        });
        true
    }
}

impl DaedalusApp {
    pub(crate) fn resume_setup_installer_review(&mut self, id: WorkspaceId) {
        if self.setup.workspace_id() == Some(id)
            && !self.state.setup_review.busy
            && self.state.active_overlay().is_none()
            && !daedalus_ui::agent_board::is_visible(&self.state)
            && std::mem::take(&mut self.setup.installer.review_available)
        {
            self.state.setup_review.open = true;
            self.request_redraw();
        }
    }

    pub(crate) fn setup_installer_is_running(&self) -> bool {
        self.setup.installer.is_running()
    }

    pub(crate) fn setup_installer_started(&mut self, id: WorkspaceId, pane: PaneId) {
        let Some(current) = self.finish_setup_mutation(id) else {
            return;
        };
        self.setup.installer.pane = Some(pane);
        self.state.setup_review.open = false;
        if let Some(p) = self.state.panes.get(&pane) {
            let role = p.summary.role;
            let status = p.summary.status;
            self.state
                .session_names
                .insert(pane, "Setup installer".into());
            self.setup.installer.navigation = if current {
                self.state.select_session(id, role, pane);
                Some(self.state.terminal_navigation())
            } else {
                None
            };
            if let PaneStatus::Exited { code } = status {
                self.setup_installer_finished(pane, code);
            }
        }
        self.schedule_resize_flush();
    }

    pub(crate) fn reconcile_setup_installer(&mut self, previous_navigation: u64) {
        let workspace_id = self.setup.workspace_id();
        let recovery = self
            .setup
            .installer
            .reconnect(workspace_id, |workspace, pane| {
                self.state
                    .panes
                    .get(&pane)
                    .filter(|p| p.summary.workspace_id == workspace)
                    .map(|p| p.summary.status)
            });
        match recovery {
            Some(InstallerRecovery::Resume(_, pane)) => {
                self.state
                    .session_names
                    .insert(pane, "Setup installer".into());
            }
            Some(InstallerRecovery::Finished(pane, code)) => {
                // Losing the installer during reconnect invalidates pending input.
                // Keep its review current only if the user had not navigated away.
                if self.setup.installer.navigation == Some(previous_navigation)
                    && self.state.active_workspace_id == workspace_id
                    && !self.state.panes.contains_key(&pane)
                {
                    self.setup.installer.navigation = Some(self.state.terminal_navigation());
                }
                self.setup_installer_finished(pane, code)
            }
            None => {}
        }
    }

    pub(crate) fn setup_installer_finished(&mut self, pane: PaneId, code: Option<i32>) {
        if !self.setup.installer.finish(pane, code) {
            return;
        }
        let workspace = self.setup.workspace_id();
        let current = workspace
            .zip(self.setup.installer.navigation.take())
            .is_some_and(|(id, navigation)| self.state.launch_selection_is_current(id, navigation))
            && self.state.active_overlay().is_none()
            && !daedalus_ui::agent_board::is_visible(&self.state);
        self.state.setup_review.open = current;
        self.setup.installer.review_available = !current && workspace.is_some();
        self.check_setup_review();
        if self.setup.review_check.is_none()
            && let Some(status) = &self.setup.installer.feedback
        {
            self.state.setup_review.feedback =
                format!("{status} {}", self.state.setup_review.feedback);
        }
        if !current
            && let Some(workspace) = self
                .state
                .workspaces
                .iter()
                .find(|ws| Some(ws.id) == workspace)
        {
            self.show_toast(
                format!(
                    "Select {} to review the setup installer result.",
                    workspace.name
                ),
                false,
            );
        }
        self.request_redraw();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installer_reconnect_resumes_or_completes_exactly_once() {
        let workspace = WorkspaceId::new();
        let pane = PaneId::new();
        for (status, expected) in [
            (
                Some(PaneStatus::Busy),
                InstallerRecovery::Resume(workspace, pane),
            ),
            (
                Some(PaneStatus::Exited { code: Some(7) }),
                InstallerRecovery::Finished(pane, Some(7)),
            ),
            (None, InstallerRecovery::Finished(pane, None)),
        ] {
            let mut installer = SetupInstaller {
                pane: Some(pane),
                ..Default::default()
            };
            assert!(installer.wait_for_snapshot());
            assert_eq!(installer.pane, Some(pane));
            assert!(!installer.finish(pane, None));
            assert_eq!(
                installer.reconnect(Some(workspace), |w, p| {
                    assert_eq!((w, p), (workspace, pane));
                    status
                }),
                Some(expected)
            );
            assert_eq!(
                installer.reconnect(Some(workspace), |_, _| unreachable!()),
                None
            );
            assert!(!installer.finish(PaneId::new(), None));
            assert!(installer.finish(pane, None));
            assert!(!installer.finish(pane, None));
        }
    }
}
