use super::*;
use daedalus_proto::actions_v2::{FinishedTerminal, TerminalRecords};

const LIMIT: usize = 64;
const KEEP_LIMIT: usize = 32;

fn valid_labels(labels: &[String]) -> bool {
    let mut seen = HashSet::new();
    labels.len() <= 8
        && labels.iter().all(|label| {
            valid_label(label)
                && label.chars().count() <= 40
                && label.trim() == label
                && !label.contains(',')
                && seen.insert(label.to_lowercase())
        })
}

fn trim_records(records: &mut TerminalRecords) {
    while records.finished.len() > LIMIT {
        let index = records
            .finished
            .iter()
            .position(|row| !row.kept)
            .unwrap_or(0);
        records.finished.remove(index);
    }
}

impl Recovery {
    pub(super) fn normalize_records(&mut self, owned: &HashSet<PaneId>) {
        self.observed_exits.retain(|id| owned.contains(id));
        let records = &mut self.records;
        let before = records.clone();
        records.labels.retain(|key, labels| {
            !labels.is_empty()
                && valid_labels(labels)
                && Uuid::parse_str(key)
                    .is_ok_and(|id| id.to_string() == *key && owned.contains(&PaneId(id)))
        });
        let mut seen = HashSet::new();
        let mut kept = 0;
        records.finished.retain_mut(|row| {
            if row.pane_id.0.is_nil()
                || !valid_labels(&row.labels)
                || row.alias.as_deref().is_some_and(|s| !valid_label(s))
                || !seen.insert(row.pane_id)
            {
                return false;
            }
            if row.kept {
                kept += 1;
                row.kept = kept <= KEEP_LIMIT;
            }
            true
        });
        trim_records(records);
        if *records != before {
            records.revision = records.revision.saturating_add(1);
        }
    }

    pub(super) fn remap_labels(&mut self, old: PaneId, new: Option<PaneId>) {
        self.observed_exits.remove(&old);
        if let Some(labels) = self.records.labels.remove(&old.to_string()) {
            if let Some(new) = new {
                self.records.labels.insert(new.to_string(), labels);
            }
            self.records.revision = self.records.revision.saturating_add(1);
        }
    }

    pub(crate) fn capture_exit(&mut self, pane: &crate::pane_actor::PaneHandle) {
        if let Some(PaneStatus::Exited { code }) = pane.exit_status() {
            self.finish_terminal(pane.id(), code);
        }
    }

    pub(crate) fn finish_terminal(&mut self, pane_id: PaneId, code: Option<i32>) -> bool {
        let Some(pane) = self.panes.iter().find(|p| p.id == pane_id) else {
            return false;
        };
        if !self.observed_exits.insert(pane_id)
            || self.records.finished.iter().any(|r| r.pane_id == pane_id)
        {
            return false;
        }
        let key = pane_id.to_string();
        self.records.finished.push(FinishedTerminal {
            pane_id,
            role: pane.role,
            code,
            alias: self.tasks.names.get(&key).cloned(),
            labels: self.records.labels.get(&key).cloned().unwrap_or_default(),
            kept: false,
        });
        trim_records(&mut self.records);
        self.records.revision = self.records.revision.saturating_add(1);
        true
    }
}

impl Registry {
    pub(crate) async fn observe_exit(&self, pane: PaneId, code: Option<i32>) {
        let Ok(handle) = self.get_pane(pane).await else {
            return;
        };
        let changed = self
            .workspaces
            .write()
            .await
            .get_mut(&handle.workspace_id())
            .is_some_and(|ws| ws.recovery.finish_terminal(pane, code));
        if changed {
            self.persist_state().await;
        }
    }

    pub(crate) async fn terminal_records(
        &self,
        id: WorkspaceId,
    ) -> Result<TerminalRecords, ProtoError> {
        Ok(self
            .workspaces
            .read()
            .await
            .get(&id)
            .ok_or(ProtoError::WorkspaceNotFound(id))?
            .recovery
            .records
            .clone())
    }

    pub(crate) async fn save_terminal_records(
        &self,
        id: WorkspaceId,
        revision: u64,
        pane: PaneId,
        labels: Option<Vec<String>>,
        kept: Option<bool>,
        remove: bool,
    ) -> Result<TerminalRecords, ProtoError> {
        let _lifecycle = self.lock_workspace_lifecycle(id).await?;
        let mut saved = TerminalRecords::default();
        self.edit_recovery(id, |recovery, live| {
            let records = &mut recovery.records;
            if records.revision != revision || revision == u64::MAX {
                return Err(ProtoError::InvalidRequest(
                    "Terminal records changed. Refresh and retry.".into(),
                ));
            }
            let index = records.finished.iter().position(|r| r.pane_id == pane);
            match (labels, kept, remove) {
                (Some(labels), None, false) => {
                    if !live.contains(&pane) && index.is_none() {
                        return Err(ProtoError::PaneNotFound(pane));
                    }
                    let existing = records
                        .labels
                        .get(&pane.to_string())
                        .or_else(|| index.map(|i| &records.finished[i].labels))
                        .map_or(&[][..], Vec::as_slice);
                    let labels = daedalus_proto::normalize_terminal_labels(&labels, existing)
                        .map_err(ProtoError::InvalidRequest)?;
                    if live.contains(&pane) {
                        if labels.is_empty() {
                            records.labels.remove(&pane.to_string());
                        } else {
                            records.labels.insert(pane.to_string(), labels.clone());
                        }
                    }
                    if let Some(i) = index {
                        records.finished[i].labels = labels;
                    }
                }
                (None, Some(value), false) => {
                    let i = index.ok_or(ProtoError::PaneNotFound(pane))?;
                    if value
                        && !records.finished[i].kept
                        && records.finished.iter().filter(|row| row.kept).count() >= KEEP_LIMIT
                    {
                        return Err(ProtoError::InvalidRequest(
                            "Release a kept record first. You can keep up to 32.".into(),
                        ));
                    }
                    records.finished[i].kept = value;
                }
                (None, None, true) => {
                    records
                        .finished
                        .remove(index.ok_or(ProtoError::PaneNotFound(pane))?);
                }
                _ => {
                    return Err(ProtoError::InvalidRequest(
                        "Choose one terminal record edit.".into(),
                    ));
                }
            }
            records.revision += 1;
            saved = records.clone();
            Ok(())
        })
        .await?;
        Ok(saved)
    }
}
