use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::next_control_group;
use accesskit::NodeId;
use daedalus_proto::WorkspaceId;

/// Node ID bases for modal dialogs, keyed by the session that opened them.
#[derive(Default)]
pub(crate) struct ModalIds {
    close_modal: Option<(u64, NodeId)>,
    close_terminal: Option<(u64, NodeId)>,
    stop_workspace: Option<(u64, NodeId)>,
    release_notes: Option<(uuid::Uuid, NodeId)>,
    local_prompt: Option<(uuid::Uuid, NodeId)>,
    search: Option<(u64, NodeId)>,
    dividers: Option<(WorkspaceId, Vec<daedalus_ui::layout::Divider>, NodeId)>,
    worktree_session: u64,
    worktree_rows: HashMap<PathBuf, NodeId>,
}

impl ModalIds {
    pub(super) fn register_release_notes(
        &mut self,
        session: uuid::Uuid,
        serial: &mut u64,
    ) -> NodeId {
        if let Some(id) = self.release_notes_close(session) {
            return id;
        }
        let id = next_control_group(serial);
        self.release_notes = Some((session, id));
        id
    }

    pub(super) fn release_notes_close(&self, session: uuid::Uuid) -> Option<NodeId> {
        self.release_notes
            .filter(|(opened, _)| *opened == session)
            .map(|(_, id)| id)
    }

    pub(super) fn register_local_prompt(
        &mut self,
        approval: uuid::Uuid,
        serial: &mut u64,
    ) -> NodeId {
        if let Some(base) = self.local_prompt_base(approval) {
            return base;
        }
        let base = next_control_group(serial);
        self.local_prompt = Some((approval, base));
        base
    }

    pub(super) fn local_prompt_base(&self, approval: uuid::Uuid) -> Option<NodeId> {
        self.local_prompt
            .filter(|(current, _)| *current == approval)
            .map(|(_, base)| base)
    }

    pub(super) fn register_close_modal(&mut self, session: u64, serial: &mut u64) -> NodeId {
        if let Some(base) = self.close_modal_base(session) {
            return base;
        }
        let base = next_control_group(serial);
        self.close_modal = Some((session, base));
        base
    }

    pub(super) fn close_modal_base(&self, session: u64) -> Option<NodeId> {
        self.close_modal
            .filter(|(opened, _)| *opened == session)
            .map(|(_, base)| base)
    }

    pub(super) fn register_terminal_close(&mut self, session: u64, serial: &mut u64) -> NodeId {
        if let Some(base) = self.terminal_close_base(session) {
            return base;
        }
        let base = next_control_group(serial);
        self.close_terminal = Some((session, base));
        base
    }

    pub(super) fn terminal_close_base(&self, session: u64) -> Option<NodeId> {
        self.close_terminal
            .filter(|(opened, _)| *opened == session)
            .map(|(_, base)| base)
    }

    pub(super) fn register_stop_workspace(&mut self, session: u64, serial: &mut u64) -> NodeId {
        if let Some(base) = self.stop_workspace_base(session) {
            return base;
        }
        let base = next_control_group(serial);
        self.stop_workspace = Some((session, base));
        base
    }

    pub(super) fn stop_workspace_base(&self, session: u64) -> Option<NodeId> {
        self.stop_workspace
            .filter(|(opened, _)| *opened == session)
            .map(|(_, base)| base)
    }

    pub(super) fn register_dividers(
        &mut self,
        workspace: WorkspaceId,
        keys: Vec<daedalus_ui::layout::Divider>,
        serial: &mut u64,
    ) -> NodeId {
        if let Some(base) = self.divider_base(workspace, &keys) {
            return base;
        }
        let base = next_control_group(serial);
        self.dividers = Some((workspace, keys, base));
        base
    }

    pub(super) fn divider_base(
        &self,
        workspace: WorkspaceId,
        keys: &[daedalus_ui::layout::Divider],
    ) -> Option<NodeId> {
        self.dividers
            .as_ref()
            .filter(|(owner, current, _)| *owner == workspace && current == keys)
            .map(|(_, _, base)| *base)
    }

    pub(super) fn register_worktree(
        &mut self,
        session: u64,
        path: &Path,
        serial: &mut u64,
    ) -> NodeId {
        if self.worktree_session != session {
            self.worktree_rows.clear();
            self.worktree_session = session;
        }
        if let Some(id) = self.worktree_rows.get(path) {
            return *id;
        }
        let id = next_control_group(serial);
        self.worktree_rows.insert(path.to_owned(), id);
        id
    }

    pub(super) fn worktree_open_path(&self, session: u64, id: NodeId) -> Option<&Path> {
        if self.worktree_session != session {
            return None;
        }
        self.worktree_rows
            .iter()
            .find_map(|(path, node)| (*node == id).then_some(path.as_path()))
    }

    pub(super) fn register_search(&mut self, session: u64, serial: &mut u64) -> NodeId {
        if let Some(base) = self.search_base(session) {
            return base;
        }
        let base = next_control_group(serial);
        self.search = Some((session, base));
        base
    }

    pub(super) fn search_base(&self, session: u64) -> Option<NodeId> {
        self.search
            .filter(|(opened, _)| *opened == session)
            .map(|(_, base)| base)
    }
}
